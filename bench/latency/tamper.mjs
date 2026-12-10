// Trust checks for the harness. Not part of the timing. A tampered reasoner binary must not
// produce a passing check, and a forged reasoner answer must be refused by the verifier.
import { chmodSync, cpSync, mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { basename, dirname, join, resolve } from 'node:path';
import { pathToFileURL } from 'node:url';

const HERE = dirname(new URL(import.meta.url).pathname);
const REPO = resolve(HERE, '../..');
const PASS = join(HERE, 'fixtures', 'pass');

const TEXT = `@prefix ex: <https://example.test/root#> .
@prefix owl: <http://www.w3.org/2002/07/owl#> .
@prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .
ex:A a owl:Class ; rdfs:subClassOf ex:B . ex:B a owl:Class ; rdfs:subClassOf ex:C . ex:C a owl:Class .
ex:Unrelated a owl:Class . ex:x a ex:A .
`;

function flip(bytes) {
    const copy = Buffer.from(bytes);
    copy[copy.length - 1] ^= 0x01;
    return copy;
}

function reasonerInTree(root) {
    const modules = join(root, 'lib', 'node_modules');
    const candidates = [];
    try {
        for (const name of readdirSync(modules)) {
            const entry = join(modules, name);
            if (name.startsWith('@') && !name.includes('/')) {
                for (const child of readdirSync(entry)) {
                    candidates.push(join(entry, child));
                }
            } else {
                candidates.push(entry);
            }
        }
    } catch {
        return null;
    }
    function hostScore(entry) {
        return basename(entry).includes('linux-x64-gnu') ? 0 : 1;
    }
    const reasoners = candidates.filter((entry) => basename(entry).startsWith('reasoner-'));
    reasoners.sort((left, right) => hostScore(left) - hostScore(right));
    for (const entry of reasoners) {
        const binary = join(entry, 'bin', 'erden-reasoner');
        try {
            readFileSync(binary);
            return binary;
        } catch {
            /* a platform package without this host's binary */
        }
    }
    return null;
}

function workspaceReasoner() {
    const binary = join(REPO, 'reasoner', 'linux-x64-gnu', 'bin', 'erden-reasoner');
    try {
        readFileSync(binary);
        return binary;
    } catch {
        return null;
    }
}

function passingReport(stdout) {
    return stdout.toString('utf8').includes('"outcome":"passed"');
}

/**
 * Run `check` against a copy of the artifact whose reasoner bytes differ from the pin.
 * `run` executes argv and returns `{ status, stdout }`. The original tree is not modified.
 * When the artifact has no sidecar, the workspace reasoner is flipped and restored.
 */
export function assertBinaryRefused(command, run) {
    const executable = command[0];
    const install = dirname(dirname(executable));
    const sidecar = reasonerInTree(install);
    if (sidecar !== null) {
        const copyRoot = mkdtempSync(join(tmpdir(), 'erden-tamper-sea-'));
        try {
            cpSync(install, join(copyRoot, 'tree'), { recursive: true });
            const tree = join(copyRoot, 'tree');
            const copied = reasonerInTree(tree);
            if (copied === null) {
                throw new Error('the copied install has no reasoner to tamper with');
            }
            writeFileSync(copied, flip(readFileSync(copied)));
            chmodSync(copied, 0o755);
            const sample = run([join(tree, 'bin', basename(executable)), 'check', PASS, '--offline', '--json']);
            if (sample.status === 0 || passingReport(sample.stdout)) {
                throw new Error(`a tampered reasoner binary was accepted (exit ${String(sample.status)})`);
            }
            return 'sidecar';
        } finally {
            rmSync(copyRoot, { recursive: true, force: true });
        }
    }
    const binary = workspaceReasoner();
    if (binary === null) {
        throw new Error('no reasoner binary to tamper with (sidecar or reasoner/linux-x64-gnu/bin)');
    }
    const original = readFileSync(binary);
    try {
        writeFileSync(binary, flip(original));
        chmodSync(binary, 0o755);
        const sample = run([...command, 'check', PASS, '--offline', '--json']);
        if (sample.status === 0 || passingReport(sample.stdout)) {
            throw new Error(`a tampered reasoner binary was accepted (exit ${String(sample.status)})`);
        }
        return 'workspace';
    } finally {
        writeFileSync(binary, original);
        chmodSync(binary, 0o755);
    }
}

/** One forged reasoner answer (tool version changed, digests not rebound) must be refused. */
export async function assertResponseRefused() {
    const ontology = await import(pathToFileURL(join(REPO, 'packages/ontology/dist/index.js')).href);
    const protocol = await import(
        pathToFileURL(join(REPO, 'packages/ontology/node_modules/@erden/reasoner-protocol/dist/index.js')).href
    );
    const { Effect } = await import(
        pathToFileURL(join(REPO, 'packages/ontology/node_modules/effect/dist/index.js')).href
    );
    const owner = Object.freeze({
        canonicalIri: 'https://example.test/root',
        role: 'root',
        ownedIriPrefixes: Object.freeze(['https://example.test/root#']),
    });
    const descriptor = Object.freeze({
        id: 'source:root',
        owner,
        locator: 'root.ttl',
        baseIri: owner.canonicalIri,
        mediaType: 'text/turtle',
        provenance: Object.freeze({ _tag: 'Asserted' }),
    });
    const resources = Object.freeze({
        readBytes: () => Effect.succeed(new TextEncoder().encode(TEXT)),
        readText: () => Effect.succeed(TEXT),
        listFiles: () => Effect.succeed([]),
    });
    const assembled = await Effect.runPromise(ontology.assembleOntology(resources, [descriptor]));
    const process = Object.freeze({
        run: (request) =>
            ontology.nodeReasonerProcessPort.run(request).pipe(
                Effect.map((output) => {
                    const parsed = JSON.parse(Buffer.from(output.stdout).toString('utf8'));
                    const forged = protocol.stringifyCanonicalJson(
                        protocol.normalizeReasonerResponse({
                            ...parsed,
                            tool: { ...parsed.tool, version: `${String(parsed.tool.version)}-forged` },
                        }),
                    );
                    return { ...output, stdout: Buffer.from(forged) };
                }),
            ),
    });
    const result = await Effect.runPromise(Effect.result(ontology.decideAssembledOntology(assembled, { process })));
    if (result._tag === 'Success') {
        throw new Error('a forged reasoner answer was accepted');
    }
    const code = String(result.failure?.code ?? '');
    if (!code.includes('UNTRUSTED') && !code.includes('NONCANONICAL') && code !== 'UNTRUSTED_RESPONSE') {
        throw new Error(`a forged reasoner answer failed as ${code || 'an unexpected error'}, not as untrusted`);
    }
    return code;
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
    const code = await assertResponseRefused();
    process.stdout.write(`tamper_response: ${code}\n`);
}
