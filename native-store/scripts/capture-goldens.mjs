#!/usr/bin/env node
// Captures the static differential goldens of native-store from the TypeScript packages (packages/contracts and
// packages/project): the lock codec, the dependency projection and the store path rules.
//
//   node native-store/scripts/capture-goldens.mjs          # rewrite tests/goldens/*.json
//   node native-store/scripts/capture-goldens.mjs --check  # regenerate in memory, fail if a golden differs
//
// It needs the packages' dist (`pnpm run build:runtime`). Filesystem cases (store status, prune, installed closures)
// cannot be static goldens, since a store records absolute paths and their digests; scripts/differential-fs.mjs runs
// those live against both implementations on the same path.

import { readFileSync, writeFileSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';

const here = dirname(fileURLToPath(import.meta.url));
const crateRoot = resolve(here, '..');
const repoRoot = resolve(crateRoot, '..');
const contracts = await import(pathToFileURL(join(repoRoot, 'packages/contracts/dist/index.js')).href);
const project = await import(pathToFileURL(join(repoRoot, 'packages/project/dist/index.js')).href);
const { Effect, Exit, Cause } = await import(
    pathToFileURL(join(repoRoot, 'packages/project/node_modules/effect/dist/index.js')).href
);

const check = process.argv.includes('--check');
const goldensDir = join(crateRoot, 'tests/goldens');
const encoder = new TextEncoder();
function hex(bytes) {
    return Buffer.from(bytes).toString('hex');
}

function failure(error) {
    if (error && typeof error === 'object' && 'code' in error && typeof error.code === 'string') {
        return { error: { code: error.code, message: error.message } };
    }
    return { error: { code: 'exception', message: String(error?.name ?? error) } };
}

function attempt(fn) {
    try {
        return { ok: fn() };
    } catch (error) {
        return failure(error);
    }
}

function runEffect(effect) {
    const exit = Effect.runSyncExit(effect);
    if (Exit.isSuccess(exit)) {
        return { ok: exit.value };
    }
    const errors = Cause.prettyErrors ? undefined : undefined;
    void errors;
    const failureValue = exit.cause.reasons?.find((reason) => reason._tag === 'Fail')?.error;
    if (failureValue !== undefined) {
        return failure(failureValue);
    }
    return { error: { code: 'defect', message: String(exit.cause) } };
}

// A seeded generator, so the corpus is the same on every capture.
function generator(seed) {
    let state = seed >>> 0;
    return () => {
        state = (Math.imul(state, 1664525) + 1013904223) >>> 0;
        return state;
    };
}

// ---------------------------------------------------------------------------------------------------------------
// Lock fixtures

const VALIDATOR = { version: '1.0.0', sha256: contracts.ERDEN_VALIDATOR_PROFILE_SHA256 ?? 'a'.repeat(64) };
const TOOLCHAIN = {
    validator: { version: '1.0.0', sha256: '6b7bf9de052e8bef68025cc0c6102bb5b4bc04dad929d4278aa1d96ee2584519' },
    reasoner: { version: '0.3.0', sha256: 'c'.repeat(64) },
};
void VALIDATOR;
function digestOf(label) {
    let out = '';
    const next = generator([...label].reduce((sum, ch) => Math.imul(sum, 31) + ch.charCodeAt(0), 7));
    while (out.length < 64) {
        out += (next() >>> 4).toString(16).padStart(7, '0');
    }
    return out.slice(0, 64);
}

function makeLock({ root, registryOrigin, direct, packages, toolchain = TOOLCHAIN }) {
    const dependencies = Object.fromEntries(direct.map((item) => [item.identifier, item.requested]));
    const manifestDependencySha256 = contracts.manifestDependencyProjectionSha256({
        canonicalIri: root.canonicalIri,
        alias: root.alias,
        registryOrigin,
        dependencies,
    });
    const sortedDirect = [...direct].sort((a, b) => (a.identifier < b.identifier ? -1 : 1));
    const aliasMappings = sortedDirect
        .filter((item) => contracts.isScopedAlias(item.identifier))
        .map((item) => ({ alias: item.identifier, canonicalIri: item.canonicalIri }));
    const sortedPackages = [...packages].sort((a, b) => (a.canonicalIri < b.canonicalIri ? -1 : 1));
    return {
        lockfileVersion: 1,
        registryOrigin,
        manifestDependencySha256,
        root,
        directDependencies: sortedDirect,
        aliasMappings,
        packages: sortedPackages,
        toolchain,
        counts: {
            directDependencies: sortedDirect.length,
            aliasMappings: aliasMappings.length,
            packages: sortedPackages.length,
            edges: sortedPackages.reduce((sum, node) => sum + node.dependencies.length, 0),
        },
    };
}

const ROOT = { canonicalIri: 'https://example.org/onto/', alias: '@acme/onto' };
const BASE_IRI = 'https://example.org/base/';
const UTIL_IRI = 'https://example.org/util/';
const LEAF_IRI = 'https://Example.ORG/leaf#';
const lockEmpty = makeLock({ root: ROOT, registryOrigin: null, direct: [], packages: [] });
const utilNode = { canonicalIri: UTIL_IRI, version: '2.0.3', archiveSha256: digestOf('util'), dependencies: [] };
const leafNode = {
    canonicalIri: LEAF_IRI,
    version: '1.0.0-rc.1+build.5',
    archiveSha256: digestOf('leaf'),
    dependencies: [],
};
const baseNode = {
    canonicalIri: BASE_IRI,
    version: '1.2.0',
    archiveSha256: digestOf('base'),
    dependencies: [
        {
            requested: '>=1.0.0-rc.1',
            canonicalIri: LEAF_IRI,
            version: leafNode.version,
            archiveSha256: leafNode.archiveSha256,
        },
        { requested: '^2.0.0', canonicalIri: UTIL_IRI, version: '2.0.3', archiveSha256: utilNode.archiveSha256 },
    ].sort((a, b) => (a.canonicalIri < b.canonicalIri ? -1 : 1)),
};
const lockFull = makeLock({
    root: ROOT,
    registryOrigin: 'https://registry.example.org',
    direct: [
        {
            identifier: '@acme/base',
            requested: '^1.0.0',
            canonicalIri: BASE_IRI,
            version: '1.2.0',
            archiveSha256: baseNode.archiveSha256,
        },
        {
            identifier: UTIL_IRI,
            requested: '~2.0.0',
            canonicalIri: UTIL_IRI,
            version: '2.0.3',
            archiveSha256: utilNode.archiveSha256,
        },
    ],
    packages: [baseNode, utilNode, leafNode],
});
const lockPort = makeLock({
    root: { canonicalIri: 'urn:example:onto', alias: '@a/b' },
    registryOrigin: 'http://127.0.0.1:8080',
    direct: [
        {
            identifier: '@z/z-9',
            requested: '1.x || >=3.0.0 <4.0.0-0',
            canonicalIri: 'urn:x:z',
            version: '3.1.4',
            archiveSha256: digestOf('z'),
        },
    ],
    packages: [{ canonicalIri: 'urn:x:z', version: '3.1.4', archiveSha256: digestOf('z'), dependencies: [] }],
});

function yamlString(value) {
    return JSON.stringify(value);
}
// The renderer of codec.ts, without validation, so that invalid values reach the parser as canonical-looking text.
function rawRender(lock) {
    const lines = [
        `lockfileVersion: ${String(lock.lockfileVersion)}`,
        `registryOrigin: ${lock.registryOrigin === null ? 'null' : yamlString(lock.registryOrigin)}`,
        `manifestDependencySha256: ${yamlString(lock.manifestDependencySha256)}`,
        'root:',
        `  canonicalIri: ${yamlString(lock.root.canonicalIri)}`,
        `  alias: ${yamlString(lock.root.alias)}`,
    ];
    if (lock.directDependencies.length === 0) {
        lines.push('directDependencies: []');
    } else {
        lines.push('directDependencies:');
        for (const direct of lock.directDependencies) {
            lines.push(`  - identifier: ${yamlString(direct.identifier)}`);
            lines.push(`    requested: ${yamlString(direct.requested)}`);
            lines.push(`    canonicalIri: ${yamlString(direct.canonicalIri)}`);
            lines.push(`    version: ${yamlString(direct.version)}`);
            lines.push(`    archiveSha256: ${yamlString(direct.archiveSha256)}`);
        }
    }
    if (lock.aliasMappings.length === 0) {
        lines.push('aliasMappings: []');
    } else {
        lines.push('aliasMappings:');
        for (const mapping of lock.aliasMappings) {
            lines.push(`  - alias: ${yamlString(mapping.alias)}`);
            lines.push(`    canonicalIri: ${yamlString(mapping.canonicalIri)}`);
        }
    }
    if (lock.packages.length === 0) {
        lines.push('packages: []');
    } else {
        lines.push('packages:');
        for (const node of lock.packages) {
            lines.push(`  - canonicalIri: ${yamlString(node.canonicalIri)}`);
            lines.push(`    version: ${yamlString(node.version)}`);
            lines.push(`    archiveSha256: ${yamlString(node.archiveSha256)}`);
            if (node.dependencies.length === 0) {
                lines.push('    dependencies: []');
            } else {
                lines.push('    dependencies:');
                for (const edge of node.dependencies) {
                    lines.push(`      - requested: ${yamlString(edge.requested)}`);
                    lines.push(`        canonicalIri: ${yamlString(edge.canonicalIri)}`);
                    lines.push(`        version: ${yamlString(edge.version)}`);
                    lines.push(`        archiveSha256: ${yamlString(edge.archiveSha256)}`);
                }
            }
        }
    }
    lines.push('toolchain:');
    lines.push('  validator:');
    lines.push(`    version: ${yamlString(lock.toolchain.validator.version)}`);
    lines.push(`    sha256: ${yamlString(lock.toolchain.validator.sha256)}`);
    lines.push('  reasoner:');
    lines.push(`    version: ${yamlString(lock.toolchain.reasoner.version)}`);
    lines.push(`    sha256: ${yamlString(lock.toolchain.reasoner.sha256)}`);
    lines.push('counts:');
    lines.push(`  directDependencies: ${String(lock.counts.directDependencies)}`);
    lines.push(`  aliasMappings: ${String(lock.counts.aliasMappings)}`);
    lines.push(`  packages: ${String(lock.counts.packages)}`);
    lines.push(`  edges: ${String(lock.counts.edges)}`);
    return `${lines.join('\n')}\n`;
}

function clone(value) {
    return structuredClone(value);
}

// Value-level variations: each is a lock object that the raw renderer turns into text.
function valueVariants() {
    const variants = [];
    function add(label, base, mutate) {
        const value = clone(base);
        mutate(value);
        variants.push({ label, value });
    }
    for (const [name, base] of [
        ['empty', lockEmpty],
        ['full', lockFull],
        ['port', lockPort],
    ]) {
        add(`${name}/as-is`, base, () => {});
        add(`${name}/version-2`, base, (v) => {
            v.lockfileVersion = 2;
        });
        add(`${name}/version-0`, base, (v) => {
            v.lockfileVersion = 0;
        });
        add(`${name}/count-off`, base, (v) => {
            v.counts.packages += 1;
        });
        add(`${name}/edges-off`, base, (v) => {
            v.counts.edges += 1;
        });
        add(`${name}/count-negative`, base, (v) => {
            v.counts.aliasMappings = -1;
        });
        add(`${name}/count-fraction`, base, (v) => {
            v.counts.edges = 0.5;
        });
        add(`${name}/count-huge`, base, (v) => {
            v.counts.edges = 9007199254740993;
        });
        add(`${name}/digest-upper`, base, (v) => {
            v.manifestDependencySha256 = v.manifestDependencySha256.toUpperCase();
        });
        add(`${name}/digest-other`, base, (v) => {
            v.manifestDependencySha256 = digestOf('other');
        });
        add(`${name}/root-iri-noncanonical`, base, (v) => {
            v.root.canonicalIri = 'HTTPS://example.org/onto/';
        });
        add(`${name}/root-iri-host-case`, base, (v) => {
            v.root.canonicalIri = 'https://EXAMPLE.org/onto/';
        });
        add(`${name}/root-iri-relative`, base, (v) => {
            v.root.canonicalIri = 'onto/';
        });
        add(`${name}/root-iri-space`, base, (v) => {
            v.root.canonicalIri = 'https://example.org/a b';
        });
        add(`${name}/root-iri-default-port`, base, (v) => {
            v.root.canonicalIri = 'https://example.org:443/onto/';
        });
        add(`${name}/root-iri-long`, base, (v) => {
            v.root.canonicalIri = `https://example.org/${'a'.repeat(1010)}`;
        });
        add(`${name}/root-iri-unicode`, base, (v) => {
            v.root.canonicalIri = 'https://example.org/ü/';
        });
        add(`${name}/root-alias-upper`, base, (v) => {
            v.root.alias = '@Acme/onto';
        });
        add(`${name}/root-alias-bare`, base, (v) => {
            v.root.alias = 'onto';
        });
        add(`${name}/validator-version-bad`, base, (v) => {
            v.toolchain.validator.version = '01.0.0';
        });
        add(`${name}/validator-version-v`, base, (v) => {
            v.toolchain.validator.version = 'v1.0.0';
        });
        add(`${name}/validator-version-short`, base, (v) => {
            v.toolchain.validator.version = '1.0';
        });
        add(`${name}/reasoner-version-build`, base, (v) => {
            v.toolchain.reasoner.version = '0.3.0+x.y-z';
        });
        add(`${name}/reasoner-sha-short`, base, (v) => {
            v.toolchain.reasoner.sha256 = 'c'.repeat(63);
        });
        add(`${name}/toolchain-extra`, base, (v) => {
            v.toolchain.validator.extra = 'x';
        });
    }
    add('full/registry-null', lockFull, (v) => {
        v.registryOrigin = null;
    });
    add('empty/registry-set', lockEmpty, (v) => {
        v.registryOrigin = 'https://registry.example.org';
    });
    add('full/registry-slash', lockFull, (v) => {
        v.registryOrigin = 'https://registry.example.org/';
    });
    add('full/registry-path', lockFull, (v) => {
        v.registryOrigin = 'https://registry.example.org/x';
    });
    add('full/registry-port', lockFull, (v) => {
        v.registryOrigin = 'https://registry.example.org:443';
    });
    add('full/registry-upper', lockFull, (v) => {
        v.registryOrigin = 'https://Registry.example.org';
    });
    add('full/registry-ftp', lockFull, (v) => {
        v.registryOrigin = 'ftp://registry.example.org';
    });
    add('full/registry-user', lockFull, (v) => {
        v.registryOrigin = 'https://u@registry.example.org';
    });
    add('full/registry-query', lockFull, (v) => {
        v.registryOrigin = 'https://registry.example.org?';
    });
    add('full/direct-unsorted', lockFull, (v) => {
        v.directDependencies.reverse();
    });
    add('full/direct-duplicate', lockFull, (v) => {
        v.directDependencies[1] = clone(v.directDependencies[0]);
    });
    add('full/packages-unsorted', lockFull, (v) => {
        v.packages.reverse();
    });
    add('full/edges-unsorted', lockFull, (v) => {
        v.packages.find((p) => p.canonicalIri === BASE_IRI).dependencies.reverse();
    });
    add('full/package-unreachable', lockFull, (v) => {
        v.packages.push({
            canonicalIri: 'https://example.org/zzz/',
            version: '1.0.0',
            archiveSha256: digestOf('zzz'),
            dependencies: [],
        });
        v.counts.packages += 1;
    });
    add('full/cycle', lockFull, (v) => {
        const util = v.packages.find((p) => p.canonicalIri === UTIL_IRI);
        util.dependencies.push({
            requested: '*',
            canonicalIri: BASE_IRI,
            version: '1.2.0',
            archiveSha256: baseNode.archiveSha256,
        });
        v.counts.edges += 1;
    });
    add('full/self-edge', lockFull, (v) => {
        const util = v.packages.find((p) => p.canonicalIri === UTIL_IRI);
        util.dependencies.push({
            requested: '*',
            canonicalIri: UTIL_IRI,
            version: '2.0.3',
            archiveSha256: utilNode.archiveSha256,
        });
        v.counts.edges += 1;
    });
    add('full/root-in-graph', lockFull, (v) => {
        v.packages.push({
            canonicalIri: ROOT.canonicalIri,
            version: '1.0.0',
            archiveSha256: digestOf('root'),
            dependencies: [],
        });
        v.packages.sort((a, b) => (a.canonicalIri < b.canonicalIri ? -1 : 1));
        v.counts.packages += 1;
    });
    add('full/direct-unsatisfied', lockFull, (v) => {
        v.directDependencies[0].requested = '^9.0.0';
    });
    add('full/direct-version-mismatch', lockFull, (v) => {
        v.directDependencies[0].version = '1.2.1';
    });
    add('full/direct-retarget', lockFull, (v) => {
        v.directDependencies[1].canonicalIri = BASE_IRI;
    });
    add('full/edge-digest-mismatch', lockFull, (v) => {
        v.packages.find((p) => p.canonicalIri === BASE_IRI).dependencies[0].archiveSha256 = digestOf('nope');
    });
    add('full/edge-missing-target', lockFull, (v) => {
        v.packages = v.packages.filter((p) => p.canonicalIri !== LEAF_IRI);
        v.counts.packages -= 1;
    });
    add('full/alias-missing', lockFull, (v) => {
        v.aliasMappings = [];
        v.counts.aliasMappings = 0;
    });
    add('full/alias-wrong', lockFull, (v) => {
        v.aliasMappings[0].canonicalIri = UTIL_IRI;
    });
    add('full/range-untrimmed', lockFull, (v) => {
        v.directDependencies[0].requested = ' ^1.0.0';
    });
    add('full/range-invalid', lockFull, (v) => {
        v.directDependencies[0].requested = 'latest';
    });
    add('full/range-empty', lockFull, (v) => {
        v.directDependencies[0].requested = '';
    });
    add('full/identifier-bad', lockFull, (v) => {
        v.directDependencies[0].identifier = 'acme/base';
    });
    add('full/package-version-prerelease-bad', lockFull, (v) => {
        v.packages[0].version = '1.0.0-01';
    });
    add('port/alias-digits', lockPort, (v) => {
        v.root.alias = '@0/-';
    });
    return variants;
}

function textMutations(label, text) {
    const cases = [];
    function add(name, value) {
        return cases.push({ label: `${label}/${name}`, text: value });
    }
    const lines = text.slice(0, -1).split('\n');
    function join(items) {
        return `${items.join('\n')}\n`;
    }
    add('canonical', text);
    add('bom', `\uFEFF${text}`);
    add('crlf', text.replaceAll('\n', '\r\n'));
    add('no-final-newline', text.slice(0, -1));
    add('extra-final-newline', `${text}\n`);
    add('leading-newline', `\n${text}`);
    add('document-start', `---\n${text}`);
    add('document-start-inline', `--- ${text}`);
    add('document-end', `${text}...\n`);
    add('directive', `%YAML 1.2\n---\n${text}`);
    add('tag-directive', `%TAG ! tag:example.com,2000:\n---\n${text}`);
    add('second-document', `${text}---\n${text}`);
    add('comment-first', `# lock\n${text}`);
    add('comment-last', `${text}# end\n`);
    add('comment-after-value', text.replace('\n', ' # x\n'));
    add('leading-space', ` ${text}`);
    add('tab-in-value', text.replace('lockfileVersion: 1', 'lockfileVersion:\t1'));
    // A `\u` escape can spell a lone surrogate, which a JavaScript string keeps and every rule then sees.
    add('lone-surrogate-key', text.replace('lockfileVersion: 1', '"lockfile\\ud800Version": 1'));
    add('lone-surrogate-version-key', text.replace('lockfileVersion: 1', '"lockfileVersion\\udc00": 1'));
    add(
        'lone-surrogate-origin',
        text.replace('"https://registry.example.org"', '"https://registry.example.org\\ud800"'),
    );
    add('lone-surrogate-root-iri', text.replace('"https://example.org/onto/"', '"https://example.org/onto/\\ud800"'));
    add('lone-surrogate-root-alias', text.replace('"@acme/onto"', '"@acme/onto\\udc00"'));
    add('lone-surrogate-identifier', text.replace('identifier: "@acme/base"', 'identifier: "@acme/base\\ud800"'));
    add('lone-surrogate-requested', text.replace('"^1.0.0"', '"^1.0.0\\ud800"'));
    add('lone-surrogate-version', text.replace('"1.2.0"', '"1.2.0\\ud800"'));
    add('lone-surrogate-sha', text.replace(/"([0-9a-f]{64})"/u, '"$1\\ud800"'));
    add('as-json', `${JSON.stringify(contracts.parseLockfileSafe?.(text) ?? safeParse(text))}\n`);
    add('as-json-pretty', `${JSON.stringify(safeParse(text), null, 2)}\n`);
    add(
        'flow-mapping-root',
        `{${lines.filter((line) => !line.startsWith(' ') && !line.startsWith('-')).join(', ')}}\n`,
    );
    for (const variant of [
        '0x1',
        '0o1',
        '1.0',
        '1e0',
        '+1',
        '01',
        '"1"',
        "'1'",
        '1.',
        'true',
        'null',
        '~',
        '',
        '!!int 1',
        '&a 1',
        '.inf',
        '.nan',
        '-.inf',
        '0b1',
        '1_0',
        '2',
        '-1',
        '1 ',
        ' 1',
    ]) {
        add(`version=${variant}`, text.replace('lockfileVersion: 1\n', `lockfileVersion: ${variant}\n`));
    }
    for (const variant of [
        '0x0',
        '0o0',
        '0.0',
        '-0',
        '+0',
        '0e0',
        '"0"',
        'null',
        'false',
        '00',
        '-0.0',
        '.5',
        '1e400',
    ]) {
        add(
            `count=${variant}`,
            text
                .replace('  aliasMappings: 0', `  aliasMappings: ${variant}`)
                .replace(/  edges: (\d+)\n/u, (all) => all),
        );
    }
    add('registry=~', text.replace('registryOrigin: null', 'registryOrigin: ~'));
    add('registry=Null', text.replace('registryOrigin: null', 'registryOrigin: Null'));
    add('registry=NULL', text.replace('registryOrigin: null', 'registryOrigin: NULL'));
    add('registry=empty', text.replace('registryOrigin: null', 'registryOrigin:'));
    add('registry="null"', text.replace('registryOrigin: null', 'registryOrigin: "null"'));
    add('extra-key', `${text}extra: 1\n`);
    add('proto-key', `${text}__proto__: 1\n`);
    add('constructor-key', `${text}constructor: {}\n`);
    add('prototype-key', `${text}prototype: x\n`);
    add('merge-key', `${text}<<: {a: 1}\n`);
    add('quoted-proto-key', `${text}"__proto__": 1\n`);
    add('duplicate-key', `${text}counts: {}\n`);
    add('anchor', text.replace('root:', 'root: &r'));
    add('alias', `${text}again: *r\n`);
    add('anchor-alias', `${text.replace('root:', 'root: &r')}again: *r\n`);
    add('tag-str', text.replace(/manifestDependencySha256: /u, 'manifestDependencySha256: !!str '));
    add('tag-custom', text.replace(/manifestDependencySha256: /u, 'manifestDependencySha256: !x '));
    add('tag-key', text.replace('root:', '!!str root:'));
    add('anchor-key', text.replace('root:', '&k root:'));
    add('complex-key', text.replace('root:', '? root\n:'));
    add('non-string-key', `${text}1: x\n`);
    add('null-key', `${text}~: x\n`);
    add('bool-key', `${text}true: x\n`);
    add('flow-key', `${text}[a]: x\n`);
    add(
        'literal-block',
        text.replace(/manifestDependencySha256: "([0-9a-f]+)"/u, 'manifestDependencySha256: |-\n  $1'),
    );
    add('folded-block', text.replace(/manifestDependencySha256: "([0-9a-f]+)"/u, 'manifestDependencySha256: >-\n  $1'));
    add(
        'multiline-plain',
        text.replace(/manifestDependencySha256: "([0-9a-f]{32})([0-9a-f]{32})"/u, 'manifestDependencySha256: $1\n  $2'),
    );
    add(
        'multiline-double',
        text.replace(
            /manifestDependencySha256: "([0-9a-f]{32})([0-9a-f]{32})"/u,
            'manifestDependencySha256: "$1\\\n  $2"',
        ),
    );
    add('escape-x', text.replace('"@acme/onto"', '"\\x40acme/onto"'));
    add('escape-u', text.replace('"@acme/onto"', '"\\u0040acme/onto"'));
    add('escape-U', text.replace('"@acme/onto"', '"\\U00000040acme/onto"'));
    add('escape-slash', text.replace('"@acme/onto"', '"@acme\\/onto"'));
    add('escape-bad', text.replace('"@acme/onto"', '"@acme\\q/onto"'));
    add('escape-N', text.replace('"@acme/onto"', '"@acme\\N/onto"'));
    add('escape-tab-raw', text.replace('"@acme/onto"', '"@acme\t/onto"'));
    add('escape-space', text.replace('"@acme/onto"', '"@acme\\ /onto"'));
    add('unterminated-quote', text.replace('"@acme/onto"', '"@acme/onto'));
    add('single-quote-escape', text.replace('"@acme/onto"', "'@acme''/onto'"));
    add('flow-seq-root', `[${JSON.stringify(text)}]\n`);
    add('scalar-root', '1\n');
    add('string-root', '"x"\n');
    add('null-root', 'null\n');
    add('tilde-root', '~\n');
    add('seq-root', '- a\n');
    add('empty', '');
    add('newline', '\n');
    add('only-comment', '# x\n');
    add('only-spaces', '   \n');
    add('nul-byte', text.replace('root:', 'ro\u0000ot:'));
    add('del-byte', text.replace('"@acme/onto"', '"@acme\u007f/onto"'));
    add('c1-byte', text.replace('"@acme/onto"', '"@acme\u0085/onto"'));
    add('ls-char', text.replace('"@acme/onto"', '"@acme\u2028/onto"'));
    add('nbsp-indent', text.replace('  canonicalIri', '\u00a0 canonicalIri'));
    add('empty-flow-spaced', text.replaceAll(': []', ': [ ]'));
    add('empty-flow-map', text.replaceAll(': []', ': {}'));
    add('empty-block-null', text.replaceAll(': []', ':'));
    add('flow-seq-trailing-comma', text.replaceAll(': []', ': [,]'));
    for (let index = 0; index < lines.length; index += 1) {
        const line = lines[index];
        add(`line-${index}/delete`, join(lines.filter((_, i) => i !== index)));
        add(`line-${index}/duplicate`, join([...lines.slice(0, index + 1), line, ...lines.slice(index + 1)]));
        if (index + 1 < lines.length) {
            add(
                `line-${index}/swap`,
                join([...lines.slice(0, index), lines[index + 1], line, ...lines.slice(index + 2)]),
            );
        }
        add(`line-${index}/indent+1`, join([...lines.slice(0, index), ` ${line}`, ...lines.slice(index + 1)]));
        if (line.startsWith(' ')) {
            add(`line-${index}/indent-1`, join([...lines.slice(0, index), line.slice(1), ...lines.slice(index + 1)]));
            add(
                `line-${index}/indent-tab`,
                join([...lines.slice(0, index), `\t${line.trimStart()}`, ...lines.slice(index + 1)]),
            );
        }
        add(`line-${index}/trailing-space`, join([...lines.slice(0, index), `${line} `, ...lines.slice(index + 1)]));
        add(`line-${index}/blank-after`, join([...lines.slice(0, index + 1), '', ...lines.slice(index + 1)]));
        add(
            `line-${index}/spaced-colon`,
            join([...lines.slice(0, index), line.replace(': ', '  : '), ...lines.slice(index + 1)]),
        );
        add(
            `line-${index}/no-space-colon`,
            join([...lines.slice(0, index), line.replace(': ', ':'), ...lines.slice(index + 1)]),
        );
        const quoted = /^(\s*(?:- )?[A-Za-z0-9]+: )"(.*)"$/u.exec(line);
        if (quoted !== null) {
            const inner = JSON.parse(`"${quoted[2]}"`);
            add(
                `line-${index}/single`,
                join([
                    ...lines.slice(0, index),
                    `${quoted[1]}'${inner.replaceAll("'", "''")}'`,
                    ...lines.slice(index + 1),
                ]),
            );
            add(
                `line-${index}/plain`,
                join([...lines.slice(0, index), `${quoted[1]}${inner}`, ...lines.slice(index + 1)]),
            );
            add(
                `line-${index}/flow-seq`,
                join([...lines.slice(0, index), `${quoted[1]}["${quoted[2]}"]`, ...lines.slice(index + 1)]),
            );
        }
        const keyed = /^(\s*(?:- )?)([A-Za-z0-9]+)(:.*)$/u.exec(line);
        if (keyed !== null) {
            add(
                `line-${index}/quoted-key`,
                join([...lines.slice(0, index), `${keyed[1]}"${keyed[2]}"${keyed[3]}`, ...lines.slice(index + 1)]),
            );
            add(
                `line-${index}/single-key`,
                join([...lines.slice(0, index), `${keyed[1]}'${keyed[2]}'${keyed[3]}`, ...lines.slice(index + 1)]),
            );
        }
    }
    return cases;
}

function safeParse(text) {
    try {
        return contracts.parseLockfile(text);
    } catch {
        return null;
    }
}

function truncations(label, text) {
    const cases = [];
    for (let end = 0; end < text.length; end += 1) {
        cases.push({ label: `${label}/truncate-${end}`, text: text.slice(0, end) });
    }
    return cases;
}

function byteFlips(label, text, count, seed) {
    const next = generator(seed);
    const bytes = encoder.encode(text);
    const alphabet = encoder.encode(' \n\t:-#"\'[]{},&*!|>%@`?0aZ\\.');
    const cases = [];
    for (let index = 0; index < count; index += 1) {
        const copy = Uint8Array.from(bytes);
        const flips = 1 + (next() % 3);
        for (let flip = 0; flip < flips; flip += 1) {
            const position = next() % copy.length;
            copy[position] = alphabet[next() % alphabet.length];
        }
        cases.push({ label: `${label}/flip-${index}`, bytes: copy });
    }
    return cases;
}

function lockCorpus() {
    const parse = [];
    function pushText(label, text) {
        return parse.push({ label, bytes: encoder.encode(text) });
    }
    for (const { label, value } of valueVariants()) {
        pushText(`value/${label}`, rawRender(value));
    }
    for (const [name, lock] of [
        ['empty', lockEmpty],
        ['full', lockFull],
        ['port', lockPort],
    ]) {
        const text = rawRender(lock);
        for (const item of textMutations(name, text)) {
            pushText(`text/${item.label}`, item.text);
        }
    }
    for (const item of truncations('empty', rawRender(lockEmpty))) {
        pushText(`trunc/${item.label}`, item.text);
    }
    for (const item of byteFlips('full', rawRender(lockFull), 400, 0x5eed)) {
        parse.push({ label: `flip/${item.label}`, bytes: item.bytes });
    }
    const emptyBytes = encoder.encode(rawRender(lockEmpty));
    function withBytes(label, mutate) {
        const copy = Array.from(emptyBytes);
        mutate(copy);
        parse.push({ label: `bytes/${label}`, bytes: Uint8Array.from(copy) });
    }
    withBytes('invalid-utf8', (b) => b.splice(10, 0, 0xff));
    withBytes('overlong', (b) => b.splice(10, 0, 0xc0, 0xaf));
    withBytes('surrogate-cesu', (b) => b.splice(10, 0, 0xed, 0xa0, 0x80));
    withBytes('truncated-sequence', (b) => b.push(0xe2, 0x82));
    withBytes('bom-bytes', (b) => b.unshift(0xef, 0xbb, 0xbf));
    withBytes('cr-only', (b) => b.splice(5, 0, 0x0d));
    const fatal = new TextDecoder('utf-8', { fatal: true, ignoreBOM: true });
    return parse.map(({ label, bytes }) => {
        let text;
        try {
            text = fatal.decode(bytes);
        } catch {}
        const outcome = attempt(() => contracts.parseLockfile(bytes));
        // An accepted lock is exactly its canonical rendering, so acceptance alone is recorded.
        const result = 'ok' in outcome ? { ok: true } : outcome;
        return text === undefined ? { label, hex: hex(bytes), result } : { label, text, result };
    });
}

function serializeCorpus() {
    return valueVariants().map(({ label, value }) => ({
        label,
        input: value,
        result: (() => {
            const outcome = attempt(() => contracts.serializeLockfile(value));
            return outcome;
        })(),
    }));
}

function projectionCorpus() {
    const inputs = [
        { canonicalIri: ROOT.canonicalIri, alias: ROOT.alias, registryOrigin: null, dependencies: {} },
        {
            canonicalIri: ROOT.canonicalIri,
            alias: ROOT.alias,
            registryOrigin: 'https://registry.example.org',
            dependencies: { '@b/b': '^1.0.0', '@a/a': '1.x', [UTIL_IRI]: '>=2 <3' },
        },
        {
            canonicalIri: ROOT.canonicalIri,
            alias: ROOT.alias,
            registryOrigin: 'https://registry.example.org/',
            dependencies: {},
        },
        { canonicalIri: ROOT.canonicalIri, alias: ROOT.alias, registryOrigin: null, dependencies: { '@a/a': ' ^1' } },
        { canonicalIri: ROOT.canonicalIri, alias: ROOT.alias, registryOrigin: null, dependencies: { '@a/a': 'nope' } },
        { canonicalIri: ROOT.canonicalIri, alias: ROOT.alias, registryOrigin: null, dependencies: { 'a/a': '1' } },
        { canonicalIri: 'urn:x:\u00e9', alias: ROOT.alias, registryOrigin: null, dependencies: {} },
        {
            canonicalIri: ROOT.canonicalIri,
            alias: '@x/y',
            registryOrigin: 'http://[::1]:80',
            dependencies: { 'urn:a:b': '*' },
        },
    ];
    return inputs.map((input) => ({
        input,
        result: attempt(() => ({
            bytes: Buffer.from(contracts.encodeManifestDependencyProjection(input)).toString('utf8'),
            sha256: contracts.manifestDependencyProjectionSha256(input),
        })),
    }));
}

// ---------------------------------------------------------------------------------------------------------------
// Store paths

function consistencyCorpus() {
    const otherToolchain = { ...TOOLCHAIN, reasoner: { version: '0.4.0', sha256: digestOf('reasoner-next') } };
    const fullDependencies = { '@acme/base': '^1.0.0', [UTIL_IRI]: '~2.0.0' };
    const manifests = [
        { label: 'empty', manifest: { ...ROOT, dependencies: {} } },
        {
            label: 'empty-with-registry',
            manifest: { ...ROOT, registry: 'https://registry.example.org', dependencies: {} },
        },
        {
            label: 'full',
            manifest: { ...ROOT, registry: 'https://registry.example.org', dependencies: fullDependencies },
        },
        {
            label: 'full-other-registry',
            manifest: { ...ROOT, registry: 'https://other.example.org', dependencies: fullDependencies },
        },
        {
            label: 'full-changed-range',
            manifest: {
                ...ROOT,
                registry: 'https://registry.example.org',
                dependencies: { ...fullDependencies, '@acme/base': '^1.1.0' },
            },
        },
        { label: 'renamed', manifest: { canonicalIri: ROOT.canonicalIri, alias: '@acme/renamed', dependencies: {} } },
        { label: 'other-root', manifest: { canonicalIri: 'urn:example:other', alias: ROOT.alias, dependencies: {} } },
        { label: 'bad-alias', manifest: { canonicalIri: ROOT.canonicalIri, alias: 'acme', dependencies: {} } },
        {
            label: 'bad-range',
            manifest: { ...ROOT, registry: 'https://registry.example.org', dependencies: { '@acme/base': 'nope' } },
        },
    ];
    const locks = [
        { label: 'lock-empty', lock: lockEmpty },
        { label: 'lock-full', lock: lockFull },
        { label: 'lock-port', lock: lockPort },
    ];
    const toolchains = [
        { label: 'toolchain', toolchain: TOOLCHAIN },
        { label: 'other-toolchain', toolchain: otherToolchain },
        { label: 'bad-toolchain', toolchain: { ...TOOLCHAIN, validator: { version: 'x', sha256: 'y' } } },
    ];
    const cases = [];
    for (const { label: manifestLabel, manifest } of manifests) {
        for (const { label: toolchainLabel, toolchain } of toolchains) {
            for (const { label: lockLabel, lock } of locks) {
                cases.push({
                    label: `${manifestLabel}/${toolchainLabel}/${lockLabel}`,
                    kind: 'consistency',
                    manifest,
                    toolchain,
                    lock,
                    result: attempt(() => contracts.checkLockConsistency(manifest, toolchain, lock).reasons),
                });
            }
            cases.push({
                label: `${manifestLabel}/${toolchainLabel}/empty-lock`,
                kind: 'empty',
                manifest,
                toolchain,
                result: attempt(() => contracts.serializeLockfile(contracts.makeEmptyLockfile(manifest, toolchain))),
            });
        }
    }
    return cases;
}

function storePathCorpus() {
    const environments = [
        { platform: 'linux', userHome: '/var/empty/u' },
        { platform: 'linux', userHome: '/var/empty/u', xdgDataHome: '/data' },
        { platform: 'linux', userHome: '/var/empty/u', xdgDataHome: '' },
        { platform: 'linux', userHome: '/var/empty/u', xdgDataHome: 'relative/data' },
        { platform: 'linux', userHome: '/var/empty/u', xdgDataHome: '/data/../x//y/' },
        { platform: 'linux', userHome: '/var/empty/u/', localAppData: 'C:\\Profiles\\u\\AppData\\Local' },
        { platform: 'darwin', userHome: '/var/empty/Users-u' },
        { platform: 'freebsd', userHome: '//net/./profiles' },
        { platform: 'linux', userHome: 'home/u' },
        { platform: 'linux', userHome: '' },
        { platform: '', userHome: '/var/empty/u' },
        { platform: 'linux', userHome: '/var/empty/u\u0001x' },
        { platform: 'linux', userHome: '/var/empty/u\u2028x' },
        { platform: 'linux', userHome: '/var/empty/u\u200ex' },
        { platform: 'linux', userHome: '/var/empty/ü' },
        { platform: 'linux', userHome: '/' },
        { platform: 'linux', userHome: '/a/b/../../..' },
        { platform: 'linux', userHome: '/var/empty/u', xdgDataHome: '/data\\x' },
        { platform: 'win32', userHome: 'C:\\Profiles\\u' },
        { platform: 'win32', userHome: 'C:\\Profiles\\u', localAppData: 'D:\\Local' },
        { platform: 'win32', userHome: 'C:\\Profiles\\u', localAppData: '' },
        { platform: 'win32', userHome: 'C:\\Profiles\\u', localAppData: 'Local' },
        { platform: 'win32', userHome: 'C:\\Profiles\\u', localAppData: 'D:Local' },
        { platform: 'win32', userHome: 'C:/Profiles/u', localAppData: '/x/y' },
        { platform: 'win32', userHome: '\\\\server\\share\\u' },
        { platform: 'win32', userHome: '\\\\server\\share' },
        { platform: 'win32', userHome: '\\\\?\\C:\\u' },
        { platform: 'win32', userHome: '//server/share/u/../v' },
        { platform: 'win32', userHome: 'C:' },
        { platform: 'win32', userHome: 'C:u' },
        { platform: 'win32', userHome: '\\u' },
        { platform: 'win32', userHome: 'u' },
        { platform: 'win32', userHome: 'C:\\a\\..\\..\\b\\.\\c\\\\' },
        { platform: 'win32', userHome: '\\\\.\\pipe\\x' },
        { platform: 'win32', userHome: '\\\\server' },
        { platform: 'win32', userHome: '\\\\server\\' },
        { platform: 'win32', userHome: '/' },
    ];
    return environments.map((environment) => {
        const service = project.makeStorePathService(() => ({ ...environment }));
        const outcome = runEffect(service.path());
        const result =
            'ok' in outcome
                ? {
                      ok: {
                          storeRoot: outcome.ok.storeRoot,
                          rendered: project.renderStorePathReport(outcome.ok),
                          encoded: project.encodeStorePathReport(outcome.ok),
                      },
                  }
                : outcome;
        const rendered =
            'error' in outcome
                ? project.renderStorePathError(
                      Object.assign(Object.create(project.StorePathError.prototype), outcome.error),
                  )
                : null;
        return {
            environment,
            resolved: attempt(() => project.resolveDefaultStoreRoot({ ...environment })),
            result,
            renderedError: rendered,
        };
    });
}

// ---------------------------------------------------------------------------------------------------------------

const goldens = {
    'lock-parse.jsonl': lockCorpus(),
    'lock-serialize.jsonl': serializeCorpus(),
    'lock-projection.jsonl': projectionCorpus(),
    'lock-consistency.jsonl': consistencyCorpus(),
    'store-path.jsonl': storePathCorpus(),
};

let stale = false;
for (const [name, items] of Object.entries(goldens)) {
    const path = join(goldensDir, name);
    const text = `${items.map((item) => JSON.stringify(item)).join('\n')}\n`;
    if (check) {
        let current = '';
        try {
            current = readFileSync(path, 'utf8');
        } catch {
            current = '';
        }
        if (current !== text) {
            console.error(`stale golden: ${name}`);
            stale = true;
        }
    } else {
        writeFileSync(path, text);
    }
}
if (check) {
    if (stale) {
        process.exit(1);
    }
    console.log('goldens are current');
}
