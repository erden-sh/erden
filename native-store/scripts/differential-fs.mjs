#!/usr/bin/env node
// Live filesystem differential of native-store against packages/project: each case builds a store with the
// TypeScript implementation under one scratch path, applies a hostile mutation, then runs the same operation with
// the TypeScript and with the Rust probe (examples/store_probe.rs) on that same path and compares the results.
// Read-only operations see the very same tree; mutating ones (prune) run on two copies restored from one snapshot at
// the same path, so absolute paths and digests agree.
//
//   cargo build --example store_probe   # from native-store/
//   node native-store/scripts/differential-fs.mjs [--probe <path>] [--filter <substring>] [--keep]
//
// It writes only under $TMPDIR (default /tmp); it never touches the real Erden store.

import { spawnSync } from 'node:child_process';
import { promises as fs, constants } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';

const here = dirname(fileURLToPath(import.meta.url));
const crateRoot = resolve(here, '..');
const repoRoot = resolve(crateRoot, '..');
const contracts = await import(pathToFileURL(join(repoRoot, 'packages/contracts/dist/index.js')).href);
const packageFormat = await import(pathToFileURL(join(repoRoot, 'packages/package-format/dist/index.js')).href);
const project = await import(pathToFileURL(join(repoRoot, 'packages/project/dist/index.js')).href);
const { Effect, Exit } = await import(
    pathToFileURL(join(repoRoot, 'packages/project/node_modules/effect/dist/index.js')).href
);

const args = process.argv.slice(2);
const option = (name) => {
    const index = args.indexOf(name);
    return index === -1 ? undefined : args[index + 1];
};
const probe = resolve(option('--probe') ?? join(crateRoot, 'target/debug/examples/store_probe'));
const filter = option('--filter');
const keep = args.includes('--keep');

const service = project.makeLocalPackageStore();
const digest = (character) => character.repeat(64);
const TOOLCHAIN = {
    validator: { version: '1.0.0', sha256: digest('a') },
    reasoner: { version: '1.0.0', sha256: digest('b') },
};
const A = 'https://example.test/a';
const B = 'https://example.test/b';

function encodedPackages() {
    const b = packageFormat.encodePackage({
        canonicalIri: B,
        version: '1.0.0',
        dependencies: [],
        validator: TOOLCHAIN.validator,
        reasoner: TOOLCHAIN.reasoner,
        files: [{ path: 'b.ttl', bytes: '<urn:b> <urn:p> <urn:o> .\n', executable: false }],
    });
    const edge = { requested: '^1.0.0', canonicalIri: B, version: '1.0.0', archiveSha256: b.archiveSha256 };
    const a = packageFormat.encodePackage({
        canonicalIri: A,
        version: '1.0.0',
        dependencies: [edge],
        validator: TOOLCHAIN.validator,
        reasoner: TOOLCHAIN.reasoner,
        files: [
            { path: 'ontology/a.ttl', bytes: '<urn:a> <urn:p> <urn:o> .\n', executable: false },
            { path: 'bin/check', bytes: '#!/bin/sh\nexit 0\n', executable: true },
        ],
    });
    return { a, b, edge };
}

function lockFor(packages, rootAlias = '@example/root') {
    const { a, b, edge } = packages;
    const root = { canonicalIri: 'https://example.test/root', alias: rootAlias };
    return contracts.decodeLockfileValue({
        lockfileVersion: 1,
        registryOrigin: 'https://registry.example',
        manifestDependencySha256: contracts.manifestDependencyProjectionSha256({
            ...root,
            registryOrigin: 'https://registry.example',
            dependencies: { '@example/a': '^1.0.0' },
        }),
        root,
        directDependencies: [
            { identifier: '@example/a', requested: '^1.0.0', canonicalIri: A, version: '1.0.0', archiveSha256: a.archiveSha256 },
        ],
        aliasMappings: [{ alias: '@example/a', canonicalIri: A }],
        packages: [
            { canonicalIri: A, version: '1.0.0', archiveSha256: a.archiveSha256, dependencies: [edge] },
            { canonicalIri: B, version: '1.0.0', archiveSha256: b.archiveSha256, dependencies: [] },
        ],
        toolchain: TOOLCHAIN,
        counts: { directDependencies: 1, aliasMappings: 1, packages: 2, edges: 1 },
    });
}

async function run(effect) {
    const exit = await Effect.runPromiseExit(effect);
    if (Exit.isSuccess(exit)) {
        return { ok: exit.value };
    }
    const error = exit.cause.reasons?.find((reason) => reason._tag === 'Fail')?.error;
    if (error !== undefined && typeof error.code === 'string') {
        return { error: { code: error.code, message: error.message } };
    }
    return { error: { code: 'defect', message: String(exit.cause) } };
}

async function must(effect) {
    const result = await run(effect);
    if (result.error) {
        throw new Error(`fixture step failed: ${JSON.stringify(result.error)}`);
    }
    return result.ok;
}

// Builds a store with both packages and one registered project; returns the paths a mutation needs.
async function buildStore(base, { registrations = 1 } = {}) {
    const storeRoot = join(base, 'store');
    const packages = encodedPackages();
    const lock = lockFor(packages);
    for (const encoded of [packages.b, packages.a]) {
        const expected = lock.packages.find((node) => node.archiveSha256 === encoded.archiveSha256);
        await must(service.put({ storeRoot, expected, toolchain: lock.toolchain, archive: encoded.archiveBytes }));
    }
    const projects = [];
    for (let index = 0; index < registrations; index += 1) {
        const projectRoot = join(base, `project-${index}`);
        await fs.mkdir(projectRoot, { recursive: true });
        const manifestPath = join(projectRoot, 'erden.json');
        await fs.writeFile(manifestPath, '{}\n');
        const refreshed = await must(
            service.refreshProjectReference({ storeRoot, projectRoot, manifestPath, manifestSha256: digest('c'), lock }),
        );
        projects.push({ projectRoot, manifestPath, ...refreshed });
    }
    return {
        storeRoot,
        objects: join(storeRoot, 'objects'),
        registrations: join(storeRoot, 'registrations'),
        a: join(storeRoot, 'objects', packages.a.archiveSha256),
        b: join(storeRoot, 'objects', packages.b.archiveSha256),
        aSha: packages.a.archiveSha256,
        bSha: packages.b.archiveSha256,
        lock,
        packages,
        projects,
    };
}

async function writable(path, action) {
    const stat = await fs.lstat(path);
    await fs.chmod(path, stat.mode | 0o200);
    try {
        await action();
    } finally {
        await fs.chmod(path, stat.mode & 0o7777);
    }
}

async function overwrite(path, bytes) {
    await writable(dirname(path), async () => {
        await writable(path, async () => {
            await fs.writeFile(path, bytes);
        });
    });
}

async function registrationFile(store) {
    const names = (await fs.readdir(store.registrations)).filter((name) => /^[0-9a-f]{64}\.[0-9a-f]{64}\.json$/u.test(name));
    return join(store.registrations, names[0]);
}

const TOKEN = '0123456789abcdef-0123';

// Each case: a name and a function from the scratch base directory to the operation request.
const inspectCases = [
    ['missing store', async (base) => ({ storeRoot: join(base, 'nothing') })],
    ['clean store', async (base) => (await buildStore(base)).storeRoot],
    ['two projects', async (base) => (await buildStore(base, { registrations: 2 })).storeRoot],
    [
        'superseded generation',
        async (base) => {
            const store = await buildStore(base);
            const [first] = store.projects;
            const lock = lockFor(store.packages, '@example/renamed');
            await must(
                service.refreshProjectReference({
                    storeRoot: store.storeRoot,
                    projectRoot: first.projectRoot,
                    manifestPath: first.manifestPath,
                    manifestSha256: digest('d'),
                    lock,
                }),
            );
            return store.storeRoot;
        },
    ],
    [
        'project root deleted',
        async (base) => {
            const store = await buildStore(base);
            await fs.rm(store.projects[0].projectRoot, { recursive: true });
            return store.storeRoot;
        },
    ],
    [
        'project root replaced by a file',
        async (base) => {
            const store = await buildStore(base);
            await fs.rm(store.projects[0].projectRoot, { recursive: true });
            await fs.writeFile(store.projects[0].projectRoot, 'x');
            return store.storeRoot;
        },
    ],
    [
        'tampered package file',
        async (base) => {
            const store = await buildStore(base);
            await overwrite(join(store.a, 'package', 'ontology', 'a.ttl'), '<urn:x> <urn:p> <urn:o> .\n');
            return store.storeRoot;
        },
    ],
    [
        'same-size tampered package file',
        async (base) => {
            const store = await buildStore(base);
            await overwrite(join(store.b, 'package', 'b.ttl'), '<urn:c> <urn:p> <urn:o> .\n');
            return store.storeRoot;
        },
    ],
    [
        'tampered object marker',
        async (base) => {
            const store = await buildStore(base);
            const path = join(store.a, 'object.json');
            const text = await fs.readFile(path, 'utf8');
            await overwrite(path, text.replace('"1.0.0"', '"1.0.1"'));
            return store.storeRoot;
        },
    ],
    [
        'noncanonical object marker',
        async (base) => {
            const store = await buildStore(base);
            const path = join(store.a, 'object.json');
            const text = await fs.readFile(path, 'utf8');
            await overwrite(path, text.replace('{\n  "format"', '{\n "format"'));
            return store.storeRoot;
        },
    ],
    [
        'truncated archive',
        async (base) => {
            const store = await buildStore(base);
            const path = join(store.a, 'archive.erdenpkg');
            const bytes = await fs.readFile(path);
            await overwrite(path, bytes.subarray(0, bytes.length - 1));
            return store.storeRoot;
        },
    ],
    [
        'extra package file',
        async (base) => {
            const store = await buildStore(base);
            await writable(join(store.a, 'package'), async () => fs.writeFile(join(store.a, 'package', 'extra.ttl'), 'x'));
            return store.storeRoot;
        },
    ],
    [
        'extra object entry',
        async (base) => {
            const store = await buildStore(base);
            await writable(store.a, async () => fs.writeFile(join(store.a, 'extra'), 'x'));
            return store.storeRoot;
        },
    ],
    [
        'symlinked package file',
        async (base) => {
            const store = await buildStore(base);
            const path = join(store.b, 'package', 'b.ttl');
            await writable(join(store.b, 'package'), async () => {
                await fs.rm(path);
                await fs.symlink(join(base, 'elsewhere'), path);
            });
            await fs.writeFile(join(base, 'elsewhere'), '<urn:b> <urn:p> <urn:o> .\n');
            return store.storeRoot;
        },
    ],
    [
        'symlinked object directory',
        async (base) => {
            const store = await buildStore(base);
            await writable(store.objects, async () => {
                await fs.chmod(store.b, 0o755);
                await fs.rename(store.b, join(base, 'moved-b'));
                await fs.chmod(join(base, 'moved-b'), 0o555);
                await fs.symlink(join(base, 'moved-b'), store.b);
            });
            return store.storeRoot;
        },
    ],
    [
        'archive mode 0644',
        async (base) => {
            const store = await buildStore(base);
            await fs.chmod(join(store.a, 'archive.erdenpkg'), 0o644);
            return store.storeRoot;
        },
    ],
    [
        'package file mode 0555',
        async (base) => {
            const store = await buildStore(base);
            await fs.chmod(join(store.b, 'package', 'b.ttl'), 0o555);
            return store.storeRoot;
        },
    ],
    [
        'object directory mode 0755',
        async (base) => {
            const store = await buildStore(base);
            await fs.chmod(store.a, 0o755);
            return store.storeRoot;
        },
    ],
    [
        'package directory mode 0755',
        async (base) => {
            const store = await buildStore(base);
            await fs.chmod(join(store.a, 'package', 'ontology'), 0o755);
            return store.storeRoot;
        },
    ],
    [
        'busy object stage beside final',
        async (base) => {
            const store = await buildStore(base);
            await fs.mkdir(join(store.objects, `.${store.aSha}.stage-${TOKEN}`));
            return store.storeRoot;
        },
    ],
    [
        'busy object prune without final',
        async (base) => {
            const store = await buildStore(base);
            await fs.mkdir(join(store.objects, `.${digest('e')}.prune-${TOKEN}`));
            return store.storeRoot;
        },
    ],
    [
        'object backup residue',
        async (base) => {
            const store = await buildStore(base);
            await fs.mkdir(join(store.objects, `.${store.bSha}.backup-${TOKEN}`));
            return store.storeRoot;
        },
    ],
    [
        'short token residue',
        async (base) => {
            const store = await buildStore(base);
            await fs.mkdir(join(store.objects, `.${store.bSha}.stage-short`));
            return store.storeRoot;
        },
    ],
    [
        'unknown object entry',
        async (base) => {
            const store = await buildStore(base);
            await fs.writeFile(join(store.objects, 'README'), 'x');
            return store.storeRoot;
        },
    ],
    [
        'uppercase object digest',
        async (base) => {
            const store = await buildStore(base);
            await fs.mkdir(join(store.objects, digest('E')));
            return store.storeRoot;
        },
    ],
    [
        'empty object directory',
        async (base) => {
            const store = await buildStore(base);
            await fs.mkdir(join(store.objects, digest('e')), { mode: 0o555 });
            return store.storeRoot;
        },
    ],
    [
        'object entry that is a file',
        async (base) => {
            const store = await buildStore(base);
            await fs.writeFile(join(store.objects, digest('e')), 'x');
            return store.storeRoot;
        },
    ],
    [
        'unknown store root entry',
        async (base) => {
            const store = await buildStore(base);
            await fs.writeFile(join(store.storeRoot, 'notes.txt'), 'x');
            return store.storeRoot;
        },
    ],
    [
        'portable objects collision',
        async (base) => {
            const store = await buildStore(base);
            await fs.mkdir(join(store.storeRoot, 'Objects'));
            return store.storeRoot;
        },
    ],
    [
        'admin stage residue',
        async (base) => {
            const store = await buildStore(base);
            await fs.writeFile(join(store.storeRoot, `.erden.store-admin.stage-${TOKEN}.json`), '{}');
            return store.storeRoot;
        },
    ],
    [
        'admin marker registration',
        async (base) => {
            const store = await buildStore(base);
            const id = digest('1');
            const generation = digest('2');
            const marker = {
                format: 'erden.store-admin-transaction/v1',
                kind: 'registration',
                token: TOKEN,
                stageName: `.${id}.${generation}.stage-${TOKEN}.json`,
                finalName: `${id}.${generation}.json`,
                registrationId: id,
                generationSha256: generation,
                stageIdentity: { dev: '1', ino: '2', mode: '33060', size: '10', mtimeNs: '-5', ctimeNs: '7', kind: 'file' },
            };
            await fs.writeFile(join(store.storeRoot, '.erden.store-admin.transaction.json'), `${JSON.stringify(marker, null, 2)}\n`);
            return store.storeRoot;
        },
    ],
    [
        'admin marker with a bad stage name',
        async (base) => {
            const store = await buildStore(base);
            const id = digest('1');
            const marker = {
                format: 'erden.store-admin-transaction/v1',
                kind: 'registration',
                token: TOKEN,
                stageName: `.${id}.stage.json`,
                finalName: `${id}.${id}.json`,
                registrationId: id,
                generationSha256: id,
                stageIdentity: { dev: '1', ino: '2', mode: '33060', size: '10', mtimeNs: '5', ctimeNs: '7', kind: 'file' },
            };
            await fs.writeFile(join(store.storeRoot, '.erden.store-admin.transaction.json'), `${JSON.stringify(marker, null, 2)}\n`);
            return store.storeRoot;
        },
    ],
    [
        'admin marker noncanonical',
        async (base) => {
            const store = await buildStore(base);
            await fs.writeFile(join(store.storeRoot, '.erden.store-admin.transaction.json'), '{"kind":"prune"}\n');
            return store.storeRoot;
        },
    ],
    [
        'admin marker prune shape',
        async (base) => {
            const store = await buildStore(base);
            await fs.writeFile(join(store.storeRoot, '.erden.store-admin.transaction.json'), '{\n  "kind": "prune"\n}\n');
            return store.storeRoot;
        },
    ],
    [
        'admin marker is a directory',
        async (base) => {
            const store = await buildStore(base);
            await fs.mkdir(join(store.storeRoot, '.erden.store-admin.transaction.json'));
            return store.storeRoot;
        },
    ],
    [
        'tampered registration',
        async (base) => {
            const store = await buildStore(base);
            const path = await registrationFile(store);
            const text = await fs.readFile(path, 'utf8');
            await overwrite(path, text.replace('@example/root', '@example/rooT'));
            return store.storeRoot;
        },
    ],
    [
        'registration mode 0644',
        async (base) => {
            const store = await buildStore(base);
            await fs.chmod(await registrationFile(store), 0o644);
            return store.storeRoot;
        },
    ],
    [
        'registration renamed to another generation',
        async (base) => {
            const store = await buildStore(base);
            const path = await registrationFile(store);
            const id = path.split('/').at(-1).slice(0, 64);
            await fs.rename(path, join(store.registrations, `${id}.${digest('f')}.json`));
            return store.storeRoot;
        },
    ],
    [
        'busy registration stage',
        async (base) => {
            const store = await buildStore(base);
            await fs.writeFile(join(store.registrations, `.${digest('3')}.${digest('4')}.stage-${TOKEN}.json`), 'x');
            return store.storeRoot;
        },
    ],
    [
        'busy registration prune',
        async (base) => {
            const store = await buildStore(base);
            await fs.writeFile(join(store.registrations, `.${digest('3')}.${digest('4')}.prune-${TOKEN}.json`), 'x');
            return store.storeRoot;
        },
    ],
    [
        'unknown registration entry',
        async (base) => {
            const store = await buildStore(base);
            await fs.writeFile(join(store.registrations, 'stray.json'), 'x');
            return store.storeRoot;
        },
    ],
    [
        'portable registration collision',
        async (base) => {
            const store = await buildStore(base);
            const path = await registrationFile(store);
            await fs.writeFile(join(store.registrations, path.split('/').at(-1).toUpperCase()), 'x');
            return store.storeRoot;
        },
    ],
    [
        'registration that is a directory',
        async (base) => {
            const store = await buildStore(base);
            await fs.mkdir(join(store.registrations, `${digest('5')}.${digest('6')}.json`));
            return store.storeRoot;
        },
    ],
    [
        'store root mode 0755',
        async (base) => {
            const store = await buildStore(base);
            await fs.chmod(store.storeRoot, 0o755);
            return store.storeRoot;
        },
    ],
    [
        'objects mode 0755',
        async (base) => {
            const store = await buildStore(base);
            await fs.chmod(store.objects, 0o755);
            return store.storeRoot;
        },
    ],
    [
        'store root is a file',
        async (base) => {
            await fs.writeFile(join(base, 'store'), 'x');
            return join(base, 'store');
        },
    ],
    [
        'store root behind a symlink',
        async (base) => {
            const store = await buildStore(join(base, 'real'));
            await fs.symlink(join(base, 'real'), join(base, 'link'));
            return join(base, 'link', 'store');
        },
    ],
    [
        'store root itself a symlink',
        async (base) => {
            const store = await buildStore(join(base, 'real'));
            await fs.symlink(store.storeRoot, join(base, 'store'));
            return join(base, 'store');
        },
    ],
    [
        'empty store directory',
        async (base) => {
            await fs.mkdir(join(base, 'store'), { mode: 0o700 });
            return join(base, 'store');
        },
    ],
    [
        'relative store root',
        async () => 'relative/store',
    ],
    [
        'store root with dot segments',
        async (base) => {
            const store = await buildStore(base);
            return `${base}/project-0/../store/`;
        },
    ],
    [
        'unreadable objects directory',
        async (base) => {
            const store = await buildStore(base);
            await fs.chmod(store.objects, 0o000);
            return store.storeRoot;
        },
    ],
];

function sortKeys(value) {
    if (Array.isArray(value)) {
        return value.map(sortKeys);
    }
    if (value !== null && typeof value === 'object') {
        return Object.fromEntries(
            Object.keys(value)
                .sort()
                .map((key) => [key, sortKeys(value[key])]),
        );
    }
    return value;
}

function runProbe(request) {
    const child = spawnSync(probe, [], { input: JSON.stringify(request), encoding: 'utf8' });
    if (child.status !== 0) {
        return { error: { code: 'probe-crash', message: child.stderr.trim().split('\n').slice(-3).join(' | ') } };
    }
    return JSON.parse(child.stdout);
}

async function removeTree(path) {
    // Store trees are read-only; give the owner write and search access back before removing.
    const walk = async (current) => {
        let stat;
        try {
            stat = await fs.lstat(current);
        } catch {
            return;
        }
        if (stat.isDirectory()) {
            await fs.chmod(current, 0o700);
            for (const name of await fs.readdir(current)) {
                await walk(join(current, name));
            }
        }
    };
    await walk(path);
    await fs.rm(path, { recursive: true, force: true });
}

if (process.getuid?.() === 0) {
    console.error('differential-fs: run as a regular user; root bypasses the mode checks this harness covers');
    process.exit(2);
}
await fs.access(probe, constants.X_OK);
const scratch = await fs.mkdtemp(join(process.env.TMPDIR ?? tmpdir(), 'erden-store-diff-'));
let failures = 0;
let total = 0;
try {
for (const [name, build] of inspectCases) {
    if (filter && !name.includes(filter)) {
        continue;
    }
    total += 1;
    const base = join(scratch, `case-${total}`);
    await fs.mkdir(base, { recursive: true });
    const built = await build(base);
    const storeRoot = typeof built === 'string' ? built : built.storeRoot;
    const expected = await run(service.inspectStoreIndex({ storeRoot }));
    const actual = runProbe({ op: 'inspectStoreIndex', storeRoot });
    const left = JSON.stringify(sortKeys(expected));
    const right = JSON.stringify(sortKeys(actual));
    if (left === right) {
        const summary = expected.error
            ? expected.error.code
            : `${expected.ok.store}/${expected.ok.transaction} objects=${expected.ok.objects.map((o) => o.status).join(',')}` +
              ` registrations=${expected.ok.registrations.length} corrupt=${expected.ok.corruptRegistrationIds.length}` +
              ` busy=${expected.ok.busyRegistrationIds.length}`;
        console.log(`ok   inspect: ${name} -> ${summary}`);
    } else {
        failures += 1;
        console.log(`FAIL inspect: ${name}\n  ts:   ${left.slice(0, 600)}\n  rust: ${right.slice(0, 600)}`);
    }
}
} finally {
    if (!keep) {
        await removeTree(scratch);
    }
}
console.log(`${total - failures}/${total} cases agree`);
process.exit(failures === 0 ? 0 : 1);
