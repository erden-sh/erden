#!/usr/bin/env node
// Captures the dependency-resolver goldens of native-store from the TypeScript (packages/project/src/dependencies).
//
//   node native-store/scripts/capture-resolver-goldens.mjs          # rewrite tests/goldens/resolver.jsonl
//   node native-store/scripts/capture-resolver-goldens.mjs --check  # regenerate in memory, fail if it differs
//
// It needs the packages' dist (`pnpm run build:runtime`). Each case names a registry (the TypeScript fixture registry,
// a scripted catalog answering raw JSON, or a scripted compact release index), a manifest, a toolchain, an optional
// existing lock, selection and limit overrides; the golden holds the TypeScript answer (lockfile text, or error code,
// message, conflict details, frozen IRIs and the kind of cause) and the registry call trace.
// tests/resolver_differential.rs replays every case through the Rust port.

import { readFileSync, writeFileSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';

const here = dirname(fileURLToPath(import.meta.url));
const crateRoot = resolve(here, '..');
const repoRoot = resolve(crateRoot, '..');
const project = await import(pathToFileURL(join(repoRoot, 'packages/project/dist/index.js')).href);
const pf = await import(pathToFileURL(join(repoRoot, 'packages/package-format/dist/index.js')).href);
const { Effect, Exit } = await import(
    pathToFileURL(join(repoRoot, 'packages/project/node_modules/effect/dist/index.js')).href
);

const check = process.argv.includes('--check');
const goldenPath = join(crateRoot, 'tests/goldens/resolver.jsonl');
function json(value) {
    return JSON.parse(JSON.stringify(value));
}
function hex(bytes) {
    return Buffer.from(bytes).toString('hex');
}

const ORIGIN = 'https://registry.example';
function digest(character) {
    return character.repeat(64);
}
const TOOLCHAIN = {
    validator: { version: '1.0.0', sha256: digest('a') },
    reasoner: { version: '1.0.0', sha256: digest('b') },
};
const OLD_TOOLCHAIN = {
    validator: { version: '1.0.0', sha256: digest('a') },
    reasoner: { version: '0.9.0', sha256: digest('9') },
};
const ROOT_IRI = 'https://example.test/root';
function iri(name) {
    return `https://example.test/${name}`;
}

/** One published package: its archive, manifest and record. */
function pkg(canonicalIri, version, dependencies = [], { toolchain = TOOLCHAIN, archiveSha256 } = {}) {
    const encoded = pf.encodePackage({
        canonicalIri,
        version,
        dependencies,
        validator: toolchain.validator,
        reasoner: toolchain.reasoner,
        files: [],
    });
    return {
        canonicalIri,
        version,
        archiveSha256: archiveSha256 ?? encoded.archiveSha256,
        manifest: json(encoded.manifest),
        archive: encoded.archiveBytes,
    };
}

function edge(target, requested = '*') {
    return {
        requested,
        canonicalIri: target.canonicalIri,
        version: target.version,
        archiveSha256: target.archiveSha256,
    };
}

function record(entry) {
    return {
        canonicalIri: entry.canonicalIri,
        version: entry.version,
        archiveSha256: entry.archiveSha256,
        manifest: entry.manifest,
    };
}

function manifestInput({
    dependencies = [],
    registry = ORIGIN,
    canonicalIri = ROOT_IRI,
    alias = '@example/root',
} = {}) {
    return { canonicalIri, alias, ...(registry === null ? {} : { registry }), dependencies };
}

function tsManifest(input) {
    return {
        schemaVersion: 1,
        canonicalIri: input.canonicalIri,
        alias: input.alias,
        ownedIriPrefixes: [`${input.canonicalIri}#`],
        sources: { ontology: ['ontology.ttl'], shapes: [], competencyQuestions: [] },
        citationRoots: {},
        dependencies: Object.fromEntries(input.dependencies),
        ...(input.registry === undefined ? {} : { registry: input.registry }),
    };
}

function causeKind(cause) {
    if (cause === undefined || cause === null) {
        return null;
    }
    if (project.isDependencyRegistryUnavailableError(cause)) {
        return 'registry:DEPENDENCY_REGISTRY_TRANSPORT_UNAVAILABLE';
    }
    switch (cause.name) {
        case 'LockfileError':
            return `lockfile:${cause.code}`;
        case 'RegistryReleaseIndexError':
            return `release-index:${cause.code}`;
        case 'PackageFixtureError':
        case 'PackageCodecError':
            return `package-format:${cause.code}`;
        case 'ScriptedRegistryError':
            return `registry:${cause.code}`;
        default:
            return 'other';
    }
}

class ScriptedRegistryError extends Error {
    constructor() {
        super('scripted registry failure');
        this.name = 'ScriptedRegistryError';
        this.code = 'SCRIPTED_FAILURE';
    }
}

function scripted(answer) {
    if (answer !== null && typeof answer === 'object' && !Array.isArray(answer) && answer.$throw === true) {
        return Promise.reject(new ScriptedRegistryError());
    }
    return Promise.resolve(json(answer === undefined ? null : answer));
}

/** A catalog answering raw JSON from the case, recording calls. */
function scriptedCatalog(registry, trace) {
    return {
        resolveAlias: (origin, alias) => {
            trace.push(['resolve-alias', origin, alias]);
            return scripted(registry.aliases[alias] ?? null);
        },
        listPublished: (origin, canonicalIri) => {
            trace.push(['list-published', origin, canonicalIri]);
            return scripted(registry.listings[canonicalIri] ?? []);
        },
    };
}

function scriptedIndex(registry, trace) {
    return {
        resolveAlias: (origin, alias) => {
            trace.push(['resolve-alias', origin, alias]);
            return scripted(registry.aliases[alias] ?? null);
        },
        listPage: (origin, canonicalIri, cursor) => {
            trace.push(['list-page', origin, canonicalIri, cursor]);
            return scripted(registry.pages[`${canonicalIri} ${cursor ?? ''}`] ?? null);
        },
        getExactRelease: () => Promise.reject(new ScriptedRegistryError()),
    };
}

async function run(testCase) {
    const trace = [];
    let resolver;
    let fixture;
    if (testCase.source === 'fixture') {
        fixture = project.makeFixtureDependencyRegistry({
            registryOrigin: testCase.registry.registryOrigin,
            aliases: testCase.registry.aliases,
            packages: testCase.registry.packages.map((entry) => ({
                canonicalIri: entry.canonicalIri,
                version: entry.version,
                archiveSha256: entry.archiveSha256,
                manifest: entry.manifest,
                archive: Uint8Array.from(Buffer.from(entry.archive, 'hex')),
            })),
        });
        resolver = project.makeDependencyResolver(fixture);
    } else if (testCase.source === 'unavailable') {
        resolver = project.makeDependencyResolver(project.unavailableDependencyRegistry);
    } else if (testCase.source === 'catalog') {
        resolver = project.makeDependencyResolver(scriptedCatalog(testCase.registry, trace));
    } else {
        resolver = project.makeDependencyResolverFromReleaseIndex(scriptedIndex(testCase.registry, trace));
    }
    const exit = await Effect.runPromiseExit(
        resolver.resolve({
            manifest: tsManifest(testCase.manifest),
            toolchain: testCase.toolchain,
            ...(testCase.existingLock === null ? {} : { existingLock: testCase.existingLock }),
            ...(testCase.selection === null ? {} : { selection: testCase.selection }),
            limits: testCase.limits,
        }),
    );
    let result;
    if (Exit.isSuccess(exit)) {
        result = { ok: { lockfileText: exit.value.lockfileText } };
    } else {
        const failure = exit.cause.reasons?.find((reason) => reason._tag === 'Fail')?.error;
        if (failure === undefined) {
            result = { defect: String(exit.cause) };
        } else {
            result = {
                error: {
                    code: failure.code,
                    message: failure.message,
                    conflict: failure.conflict ?? null,
                    frozenCanonicalIris: failure.frozenCanonicalIris ?? null,
                    cause: causeKind(failure.cause),
                },
            };
        }
    }
    const calls =
        fixture === undefined
            ? trace
            : fixture
                  .trace()
                  .map((call) =>
                      call.operation === 'fetch-archive'
                          ? [call.operation, call.registryOrigin, call.canonicalIri, call.version, call.archiveSha256]
                          : [call.operation, call.registryOrigin, call.alias ?? call.canonicalIri],
                  );
    return { result, trace: calls };
}

// ---------------------------------------------------------------------------------------------------------------
// Corpus

const cases = [];

/** Adds one scenario on the catalog source and, when it has no raw catalog quirks, on the fixture and index sources. */
function scenario(
    label,
    {
        packages = [],
        aliases = {},
        manifest,
        toolchain = TOOLCHAIN,
        existingLock = null,
        selection = null,
        limits = {},
        sources = ['catalog', 'fixture', 'index'],
        listings,
        pages,
        indexAliases,
    },
) {
    const byIri = new Map();
    for (const entry of packages) {
        byIri.set(entry.canonicalIri, [...(byIri.get(entry.canonicalIri) ?? []), entry]);
    }
    const common = { manifest, toolchain, existingLock, selection, limits };
    for (const source of sources) {
        let registry;
        if (source === 'unavailable') {
            registry = null;
        } else if (source === 'fixture') {
            registry = {
                registryOrigin: ORIGIN,
                aliases: Object.entries(aliases).map(([alias, canonicalIri]) => ({ alias, canonicalIri })),
                // The resolver never reads archives; a short stand-in keeps the golden small.
                packages: packages.map((entry) => ({ ...record(entry), archive: hex(entry.archive.subarray(0, 4)) })),
            };
        } else if (source === 'catalog') {
            registry = {
                aliases: Object.fromEntries(
                    Object.entries(aliases).map(([alias, canonicalIri]) => [alias, { alias, canonicalIri }]),
                ),
                listings:
                    listings ?? Object.fromEntries([...byIri].map(([key, entries]) => [key, entries.map(record)])),
            };
        } else {
            registry = {
                aliases:
                    indexAliases ??
                    Object.fromEntries(
                        Object.entries(aliases).map(([alias, canonicalIri]) => [
                            alias,
                            {
                                schema: 'erden.registry-alias-resolution/v1',
                                registryOrigin: ORIGIN,
                                alias,
                                canonicalIri,
                            },
                        ]),
                    ),
                pages: pages ?? indexPages(byIri),
            };
        }
        cases.push({ label: `${source}/${label}`, source, registry: json(registry), ...json(common) });
    }
}

function compact(entry) {
    return {
        version: entry.version,
        archiveSha256: entry.archiveSha256,
        toolchain: entry.manifest.toolchain,
        dependencies: entry.manifest.dependencies,
    };
}

function indexPages(byIri, pageSize = 32) {
    const pagesOut = {};
    for (const [key, entries] of byIri) {
        const sorted = [...entries].sort((left, right) => pf.rcompareVersions(left.version, right.version));
        for (let start = 0, ordinal = 0; start < sorted.length; start += pageSize, ordinal += 1) {
            const cursor = ordinal === 0 ? '' : `c${ordinal}`;
            pagesOut[`${key} ${cursor}`] = {
                schema: 'erden.registry-release-index-page/v1',
                registryOrigin: ORIGIN,
                canonicalIri: key,
                watermark: 'w_1',
                pageOrdinal: ordinal,
                releaseCount: sorted.length,
                releases: sorted.slice(start, start + pageSize).map(compact),
                nextCursor: start + pageSize < sorted.length ? `c${ordinal + 1}` : null,
            };
        }
    }
    return pagesOut;
}

// Shared packages.
const c1 = pkg(iri('c'), '1.0.0');
const c11 = pkg(iri('c'), '1.1.0');
const c2 = pkg(iri('c'), '2.0.0');
const b1 = pkg(iri('b'), '1.0.0', [edge(c1, '^1.0.0')]);
const b11 = pkg(iri('b'), '1.1.0', [edge(c11, '^1.1.0')]);
const b2 = pkg(iri('b'), '2.0.0', [edge(c2, '^2.0.0')]);
const a1 = pkg(iri('a'), '1.0.0', [edge(b1, '^1.0.0')]);
const a2 = pkg(iri('a'), '2.0.0', [edge(b2, '^2.0.0')]);
const d1 = pkg(iri('d'), '1.0.0', [edge(c11, '~1.1.0')]);
const all = [a1, a2, b1, b11, b2, c1, c11, c2, d1];

scenario('empty-no-registry', { manifest: manifestInput({ registry: null }) });
scenario('empty-with-registry', { manifest: manifestInput() });
scenario('single-canonical', { packages: all, manifest: manifestInput({ dependencies: [[iri('c'), '^1.0.0']] }) });
scenario('single-alias', {
    packages: all,
    aliases: { '@example/c': iri('c') },
    manifest: manifestInput({ dependencies: [['@example/c', '^1.0.0']] }),
});
scenario('alias-and-canonical', {
    packages: all,
    aliases: { '@example/c': iri('c') },
    manifest: manifestInput({
        dependencies: [
            ['@example/c', '>=1'],
            [iri('c'), '<2'],
        ],
    }),
});
scenario('chain', { packages: all, manifest: manifestInput({ dependencies: [[iri('a'), '*']] }) });
scenario('backtrack', {
    packages: all,
    manifest: manifestInput({
        dependencies: [
            [iri('a'), '*'],
            [iri('c'), '^1.0.0'],
        ],
    }),
});
scenario('diamond', {
    packages: all,
    manifest: manifestInput({
        dependencies: [
            [iri('b'), '^1.1.0'],
            [iri('d'), '*'],
        ],
    }),
});
scenario('diamond-conflict', {
    packages: all,
    manifest: manifestInput({
        dependencies: [
            [iri('b'), '1.0.0'],
            [iri('d'), '*'],
        ],
    }),
});
scenario('root-conflict', {
    packages: all,
    manifest: manifestInput({
        dependencies: [
            [iri('a'), '2.0.0'],
            [iri('c'), '^1.0.0'],
        ],
    }),
});
scenario('no-satisfying', { packages: all, manifest: manifestInput({ dependencies: [[iri('c'), '^3.0.0']] }) });
scenario('missing-version', { packages: all, manifest: manifestInput({ dependencies: [[iri('zz'), '*']] }) });
scenario('alias-not-found', { packages: all, manifest: manifestInput({ dependencies: [['@example/none', '*']] }) });
scenario('registry-required', {
    packages: all,
    manifest: manifestInput({ registry: null, dependencies: [[iri('c'), '*']] }),
});
scenario('self-through-alias', {
    packages: all,
    aliases: { '@example/me': ROOT_IRI },
    manifest: manifestInput({ dependencies: [['@example/me', '*']] }),
});
scenario('self-through-iri', { packages: all, manifest: manifestInput({ dependencies: [[ROOT_IRI, '*']] }) });

// Prereleases and build metadata.
const p1 = pkg(iri('p'), '1.0.0-rc.1');
const p2 = pkg(iri('p'), '1.0.0-rc.2');
const p3 = pkg(iri('p'), '1.0.0');
const p4 = pkg(iri('p'), '1.0.1+erden.2');
const p5 = pkg(iri('p'), '1.0.1+erden.10');
const p6 = pkg(iri('p'), '1.0.1');
const pre = [p1, p2, p3, p4, p5, p6];
for (const [name, range] of [
    ['caret', '^1.0.0'],
    ['prerelease', '>=1.0.0-rc.1 <1.0.0'],
    ['exact-build', '1.0.1+erden.2'],
    ['tilde', '~1.0.1'],
    ['star', '*'],
    ['rc-exact', '1.0.0-rc.1'],
]) {
    scenario(`versions-${name}`, { packages: pre, manifest: manifestInput({ dependencies: [[iri('p'), range]] }) });
}

// Cycles and self edges.
const x1 = pkg(iri('x'), '1.0.0', [
    { requested: '*', canonicalIri: iri('y'), version: '1.0.0', archiveSha256: digest('e') },
]);
const y1 = pkg(iri('y'), '1.0.0', [edge(x1)], { archiveSha256: digest('e') });
scenario('cycle', { packages: [x1, y1], manifest: manifestInput({ dependencies: [[iri('x'), '*']] }) });
// A package manifest cannot name itself, so a self edge reaches the resolver only through a compact release index.
function selfEdgePackage() {
    const entry = pkg(iri('s'), '1.0.0', [], { archiveSha256: digest('f') });
    const selfEdge = { requested: '*', canonicalIri: iri('s'), version: '1.0.0', archiveSha256: digest('f') };
    return { ...entry, manifest: { ...entry.manifest, dependencies: [selfEdge] } };
}
const s1 = selfEdgePackage();
scenario('self-edge', {
    packages: [s1],
    manifest: manifestInput({ dependencies: [[iri('s'), '*']] }),
    sources: ['index'],
});
const r1 = pkg(iri('r'), '1.0.0', [
    { requested: '*', canonicalIri: ROOT_IRI, version: '1.0.0', archiveSha256: digest('1') },
]);
scenario('depends-on-root', { packages: [r1], manifest: manifestInput({ dependencies: [[iri('r'), '*']] }) });
const s2 = pkg(iri('s'), '0.9.0');
scenario('self-edge-fallback', {
    packages: [s1, s2],
    manifest: manifestInput({ dependencies: [[iri('s'), '*']] }),
    sources: ['index'],
});

// Several failing candidates: the branch error picks by priority, then the deepest and smallest conflict.
const k1 = pkg(iri('a-k'), '1.0.0', [edge(c1, '1.0.0')]);
const k2 = pkg(iri('a-k'), '2.0.0', [edge(c11, '^1.1.0')]);
const k3 = pkg(iri('a-k'), '3.0.0', [edge(c2, '^2.0.0')]);
const k4 = pkg(iri('a-k'), '4.0.0', [
    { requested: '*', canonicalIri: ROOT_IRI, version: '1.0.0', archiveSha256: digest('1') },
]);
scenario('multi-conflict', {
    packages: [k1, k2, k3, c1, c11, c2],
    manifest: manifestInput({
        dependencies: [
            [iri('a-k'), '*'],
            [iri('c'), '^9'],
        ],
    }),
});
scenario('mixed-failures', {
    packages: [k2, k3, k4, c1, c11, c2],
    manifest: manifestInput({
        dependencies: [
            [iri('a-k'), '*'],
            [iri('c'), '1.0.0'],
        ],
    }),
});
scenario('mixed-failures-fallback', {
    packages: [k1, k2, k3, k4, c1, c11, c2],
    manifest: manifestInput({
        dependencies: [
            [iri('a-k'), '*'],
            [iri('c'), '1.0.0'],
        ],
    }),
});
const j1 = pkg(iri('j'), '1.0.0', [edge(k3, '^3'), edge(b2, '^2')]);
scenario('deep-conflict', {
    packages: [j1, k3, b2, c1, c2],
    manifest: manifestInput({
        dependencies: [
            [iri('j'), '*'],
            [iri('c'), '^1'],
        ],
    }),
});

// Toolchains.
const t1 = pkg(iri('t'), '1.0.0', [], { toolchain: OLD_TOOLCHAIN });
const t2 = pkg(iri('t'), '2.0.0', [], { toolchain: OLD_TOOLCHAIN });
const t3 = pkg(iri('t'), '3.0.0');
scenario('toolchain-none', { packages: [t1, t2], manifest: manifestInput({ dependencies: [[iri('t'), '*']] }) });
scenario('toolchain-earlier-only', {
    packages: [t1, t2, t3],
    manifest: manifestInput({ dependencies: [[iri('t'), '<3']] }),
});
scenario('toolchain-mixed-ok', {
    packages: [t1, t2, t3],
    manifest: manifestInput({ dependencies: [[iri('t'), '*']] }),
});
scenario('toolchain-invalid-input', {
    packages: all,
    toolchain: { validator: { version: '1.0', sha256: digest('a') }, reasoner: TOOLCHAIN.reasoner },
    manifest: manifestInput({ dependencies: [[iri('c'), '*']] }),
});

// Limits.
const limitCases = [
    ['catalog-calls', { maxCatalogCalls: 1 }],
    ['search-states', { maxSearchStates: 1 }],
    ['packages', { maxPackages: 1 }],
    ['edges', { maxEdges: 1 }],
    ['conflict-bytes', { maxConflictBytes: 100 }],
    ['constraints', { maxConstraintsPerPackage: 1 }],
    ['alias-lookups', { maxAliasLookups: 1 }],
    ['direct', { maxDirectDependencies: 1 }],
    ['releases', { maxReleasesPerPackage: 1 }],
    ['metadata', { maxCatalogMetadataBytes: 400 }],
    ['zero', { maxSearchStates: 0 }],
    ['fraction', { maxPackages: 1.5 }],
    ['too-large', { maxEdges: 16385 }],
    ['negative', { maxCatalogCalls: -1 }],
];
for (const [name, limits] of limitCases) {
    scenario(`limit-${name}`, {
        packages: all,
        aliases: { '@example/b': iri('b'), '@example/d': iri('d') },
        limits,
        manifest: manifestInput({
            dependencies: [
                ['@example/b', '^1.1.0'],
                ['@example/d', '*'],
                [iri('c'), '*'],
            ],
        }),
    });
}

// Manifest input validation.
scenario('invalid-dependency-range', {
    packages: all,
    manifest: manifestInput({ dependencies: [[iri('c'), 'latest']] }),
});
scenario('invalid-dependency-untrimmed', {
    packages: all,
    manifest: manifestInput({ dependencies: [[iri('c'), ' ^1']] }),
});
scenario('invalid-dependency-identifier', {
    packages: all,
    manifest: manifestInput({ dependencies: [['example/c', '^1']] }),
});
scenario('invalid-dependency-build-range', {
    packages: all,
    manifest: manifestInput({ dependencies: [[iri('c'), '^1.0.0+erden.1']] }),
});
scenario('invalid-registry', {
    packages: all,
    manifest: manifestInput({ registry: 'https://registry.example/', dependencies: [[iri('c'), '^1']] }),
});
scenario('invalid-root', {
    packages: all,
    manifest: manifestInput({ canonicalIri: 'HTTPS://example.test/root', dependencies: [] }),
});
scenario('invalid-alias', { packages: all, manifest: manifestInput({ alias: '@Example/root', dependencies: [] }) });

// Existing locks and update selections (locks come from earlier TypeScript resolutions).
async function lockFor(packages, manifest, aliases = {}) {
    const fixture = project.makeFixtureDependencyRegistry({
        registryOrigin: ORIGIN,
        aliases: Object.entries(aliases).map(([alias, canonicalIri]) => ({ alias, canonicalIri })),
        packages: packages.map((entry) => ({ ...record(entry), archive: entry.archive })),
    });
    const result = await Effect.runPromise(
        project.makeDependencyResolver(fixture).resolve({ manifest: tsManifest(manifest), toolchain: TOOLCHAIN }),
    );
    return json(result.lock);
}

// Frozen shared conflict: A and B both pin C; a newer A needs a newer B and C.
const fc1 = pkg(iri('fc'), '1.0.0');
const fc2 = pkg(iri('fc'), '2.0.0');
const fa1 = pkg(iri('fa'), '1.0.0', [edge(fc1, '^1.0.0')]);
const fa2 = pkg(iri('fa'), '2.0.0', [edge(fc2, '^2.0.0')]);
const fb1 = pkg(iri('fb'), '1.0.0', [edge(fc1, '^1.0.0')]);
const fb2 = pkg(iri('fb'), '2.0.0', [edge(fc2, '^2.0.0')]);
const frozenManifest = manifestInput({
    dependencies: [
        ['@example/fa', '*'],
        ['@example/fb', '*'],
    ],
});
const frozenAliases = { '@example/fa': iri('fa'), '@example/fb': iri('fb') };
const frozenLock = await lockFor([fa1, fb1, fc1], frozenManifest, frozenAliases);
const frozenAll = [fa1, fa2, fb1, fb2, fc1, fc2];
scenario('update-targeted-frozen-conflict', {
    packages: frozenAll,
    aliases: frozenAliases,
    manifest: frozenManifest,
    existingLock: frozenLock,
    selection: { kind: 'update-targeted-frozen', identifier: '@example/fa' },
});
scenario('update-full-graph', {
    packages: frozenAll,
    aliases: frozenAliases,
    manifest: frozenManifest,
    existingLock: frozenLock,
    selection: { kind: 'update-full-graph' },
});
scenario('relock-with-existing', {
    packages: frozenAll,
    aliases: frozenAliases,
    manifest: frozenManifest,
    existingLock: frozenLock,
});
const fa15 = pkg(iri('fa'), '1.5.0', [edge(fc1, '^1.0.0')]);
scenario('update-targeted-frozen-ok', {
    packages: [...frozenAll, fa15].filter((entry) => entry !== fb2),
    aliases: frozenAliases,
    manifest: frozenManifest,
    existingLock: frozenLock,
    selection: { kind: 'update-targeted-frozen', identifier: '@example/fa' },
});
scenario('update-targeted-unknown', {
    packages: frozenAll,
    aliases: frozenAliases,
    manifest: frozenManifest,
    existingLock: frozenLock,
    selection: { kind: 'update-targeted-frozen', identifier: '@example/zz' },
});
scenario('update-targeted-invalid-identifier', {
    packages: frozenAll,
    aliases: frozenAliases,
    manifest: frozenManifest,
    existingLock: frozenLock,
    selection: { kind: 'update-targeted-frozen', identifier: 'not an identifier' },
});
scenario('update-without-lock', {
    packages: frozenAll,
    aliases: frozenAliases,
    manifest: frozenManifest,
    selection: { kind: 'update-full-graph' },
});
scenario('update-inconsistent-lock', {
    packages: frozenAll,
    aliases: frozenAliases,
    manifest: manifestInput({
        dependencies: [
            ['@example/fa', '^1'],
            ['@example/fb', '*'],
        ],
    }),
    existingLock: frozenLock,
    selection: { kind: 'update-full-graph' },
});
scenario('alias-retarget', {
    packages: frozenAll,
    aliases: { '@example/fa': iri('fb'), '@example/fb': iri('fb') },
    manifest: manifestInput({ dependencies: [['@example/fa', '*']] }),
    existingLock: frozenLock,
});
scenario('registry-changed', {
    packages: frozenAll,
    aliases: frozenAliases,
    manifest: manifestInput({ registry: 'https://other.example', dependencies: frozenManifest.dependencies }),
    existingLock: frozenLock,
});
const fa1Changed = pkg(iri('fa'), '1.0.0', [edge(fc1, '^1.0.0')], { archiveSha256: digest('7') });
scenario('catalog-identity-mismatch', {
    packages: [fa1Changed, fb1, fc1],
    aliases: frozenAliases,
    manifest: frozenManifest,
    existingLock: frozenLock,
    selection: { kind: 'update-full-graph' },
});
scenario('update-unpublished-current', {
    packages: [fb1, fc1, fa2, fb2, fc2].filter((entry) => entry !== fa2),
    aliases: frozenAliases,
    manifest: frozenManifest,
    existingLock: frozenLock,
    selection: { kind: 'update-full-graph' },
});
scenario('existing-lock-invalid', {
    packages: frozenAll,
    aliases: frozenAliases,
    manifest: frozenManifest,
    existingLock: { ...frozenLock, counts: { ...frozenLock.counts, edges: 99 } },
});

// Hostile catalog answers (catalog source only).
const base = [record(c1), record(c11)];
function hostile(label, listing, extra = {}) {
    scenario(`hostile-${label}`, {
        manifest: manifestInput({ dependencies: [[iri('c'), '*']] }),
        sources: ['catalog'],
        listings: { [iri('c')]: listing },
        ...extra,
    });
}
hostile('not-array', { releases: base });
hostile('null-listing', null);
hostile('too-many', base, { limits: { maxReleasesPerPackage: 1 } });
hostile('extra-key', [{ ...record(c1), extra: 1 }]);
hostile('missing-key', [{ canonicalIri: c1.canonicalIri, version: c1.version, manifest: c1.manifest }]);
hostile('bad-digest', [{ ...record(c1), archiveSha256: 'A'.repeat(64) }]);
hostile('wrong-iri', [{ ...record(c1), canonicalIri: iri('other') }]);
hostile('bad-version', [{ ...record(c1), version: '1.0' }]);
hostile('v-version', [{ ...record(c1), version: 'v1.0.0' }]);
hostile('manifest-version-mismatch', [{ ...record(c1), version: '1.0.1' }]);
hostile('manifest-extra-field', [{ ...record(c1), manifest: { ...c1.manifest, extra: true } }]);
hostile('manifest-missing-files', [{ ...record(c1), manifest: { ...c1.manifest, files: undefined } }]);
hostile('manifest-reordered', [{ ...record(c1), manifest: Object.fromEntries(Object.entries(c1.manifest).reverse()) }]);
hostile('manifest-files-object', [{ ...record(c1), manifest: { ...c1.manifest, files: {} } }]);
hostile('long-string', [{ ...record(c1), extra: 'x'.repeat(1100) }]);
hostile('long-string-only', [
    record(c1),
    { ...record(c11), manifest: { ...c11.manifest, files: [{ path: 'x'.repeat(1100) }] } },
]);
hostile('constructor-key', [{ ...record(c1), manifest: { ...c1.manifest, constructor: 1 } }]);
hostile('duplicate-release', [record(c1), record(c1)]);
hostile('scalar-record', [1]);
hostile('throws', { $throw: true });
hostile('second-good', [record(c11), record(c1)]);
scenario('hostile-alias-wrong-alias', {
    manifest: manifestInput({ dependencies: [['@example/c', '*']] }),
    sources: ['catalog'],
    aliases: { '@example/c': iri('c') },
    listings: { [iri('c')]: base },
});
cases[cases.length - 1].registry.aliases['@example/c'] = { alias: '@example/other', canonicalIri: iri('c') };
for (const [label, answer] of [
    ['extra-key', { alias: '@example/c', canonicalIri: iri('c'), extra: 1 }],
    ['bad-iri', { alias: '@example/c', canonicalIri: 'not an iri' }],
    ['string', 'https://example.test/c'],
    ['throws', { $throw: true }],
    ['array', []],
]) {
    scenario(`hostile-alias-${label}`, {
        manifest: manifestInput({ dependencies: [['@example/c', '*']] }),
        sources: ['catalog'],
        listings: { [iri('c')]: base },
    });
    cases[cases.length - 1].registry.aliases['@example/c'] = answer;
}

// Release-index specific answers.
const manyC = Array.from({ length: 40 }, (_, index) => pkg(iri('m'), `1.${index}.0`));
scenario('index-multipage', {
    packages: manyC,
    manifest: manifestInput({ dependencies: [[iri('m'), '<1.35.0']] }),
    sources: ['index', 'catalog', 'fixture'],
});
const cPages = indexPages(new Map([[iri('c'), [c1, c11, c2]]]), 1);
function indexCase(label, mutate, extra = {}) {
    const pagesCopy = json(cPages);
    mutate(pagesCopy);
    scenario(`index-${label}`, {
        manifest: manifestInput({ dependencies: [[iri('c'), '*']] }),
        sources: ['index'],
        pages: pagesCopy,
        ...extra,
    });
}
indexCase('paged-ok', () => {});
indexCase('context-changed', (p) => {
    p[`${iri('c')} c1`].watermark = 'w_2';
});
indexCase('count-changed', (p) => {
    p[`${iri('c')} c1`].releaseCount = 4;
});
indexCase('ordinal-wrong', (p) => {
    p[`${iri('c')} c1`].pageOrdinal = 2;
});
indexCase('cursor-repeated', (p) => {
    p[`${iri('c')} c1`].nextCursor = 'c1';
});
indexCase('overlap', (p) => {
    p[`${iri('c')} c1`].releases = p[`${iri('c')} `].releases;
});
indexCase('count-mismatch', (p) => {
    for (const key of Object.keys(p)) {
        p[key].releaseCount = 4;
    }
    p[`${iri('c')} c2`].nextCursor = null;
});
indexCase('disappeared', (p) => {
    delete p[`${iri('c')} c2`];
});
indexCase('invalid-page', (p) => {
    p[`${iri('c')} `].schema = 'nope';
});
indexCase('invalid-release', (p) => {
    p[`${iri('c')} `].releases[0].dependencies = [
        { requested: 'nope', canonicalIri: iri('x'), version: '1.0.0', archiveSha256: digest('1') },
    ];
});
indexCase('extra-key', (p) => {
    p[`${iri('c')} `].extra = 1;
});
indexCase('throws', (p) => {
    p[`${iri('c')} `] = { $throw: true };
});
indexCase('history-too-long', () => {}, { limits: { maxReleasesPerPackage: 2 } });
indexCase('wrong-origin', (p) => {
    p[`${iri('c')} `].registryOrigin = 'https://other.example';
});
scenario('index-alias-mismatch', {
    manifest: manifestInput({ dependencies: [['@example/c', '*']] }),
    sources: ['index'],
    indexAliases: {
        '@example/c': {
            schema: 'erden.registry-alias-resolution/v1',
            registryOrigin: 'https://other.example',
            alias: '@example/c',
            canonicalIri: iri('c'),
        },
    },
    pages: cPages,
});
scenario('index-alias-invalid', {
    manifest: manifestInput({ dependencies: [['@example/c', '*']] }),
    sources: ['index'],
    indexAliases: { '@example/c': { alias: '@example/c', canonicalIri: iri('c') } },
    pages: cPages,
});

// Fixture registry with an alias in another registry origin: the fixture answers null.
scenario('fixture-origin-mismatch', {
    packages: all,
    aliases: { '@example/c': iri('c') },
    manifest: manifestInput({ registry: 'https://elsewhere.example', dependencies: [['@example/c', '*']] }),
    sources: ['fixture'],
});

// The unavailable registry fails every demand closed; a resolution that needs no registry still succeeds.
for (const [label, dependencies] of [
    ['empty', []],
    ['alias', [['@example/c', '*']]],
    ['canonical', [[iri('c'), '*']]],
]) {
    scenario(`unavailable-${label}`, { manifest: manifestInput({ dependencies }), sources: ['unavailable'] });
}

// ---------------------------------------------------------------------------------------------------------------
// The registries themselves (tests/goldens/registry.jsonl): fixture construction refusals, direct calls and traces.

function thrown(error) {
    return { error: { name: error.name, code: error.code ?? null, message: error.message } };
}

async function answer(call) {
    try {
        const value = await call();
        if (value instanceof Uint8Array) {
            return { ok: { bytes: hex(value) } };
        }
        return { ok: json(value ?? null) };
    } catch (error) {
        return thrown(error);
    }
}

const registryCases = [];
const fixtureBase = {
    registryOrigin: ORIGIN,
    aliases: [{ alias: '@example/c', canonicalIri: iri('c') }],
    packages: [c1, c11, b1],
};
function fixtureInput(input) {
    return {
        registryOrigin: input.registryOrigin,
        aliases: input.aliases,
        packages: input.packages.map((entry) => ({ ...record(entry), archive: hex(entry.archive.subarray(0, 8)) })),
    };
}
function node(entry) {
    return {
        canonicalIri: entry.canonicalIri,
        version: entry.version,
        archiveSha256: entry.archiveSha256,
        dependencies: entry.manifest.dependencies,
    };
}
const operations = [
    { op: 'resolve-alias', origin: ORIGIN, alias: '@example/c' },
    { op: 'resolve-alias', origin: ORIGIN, alias: '@example/none' },
    { op: 'resolve-alias', origin: 'https://other.example', alias: '@example/c' },
    { op: 'list-published', origin: ORIGIN, canonicalIri: iri('c') },
    { op: 'list-published', origin: ORIGIN, canonicalIri: iri('none') },
    { op: 'list-published', origin: 'https://other.example', canonicalIri: iri('c') },
    { op: 'fetch-archive', origin: ORIGIN, node: node(c1) },
    { op: 'fetch-archive', origin: ORIGIN, node: node(b1) },
    { op: 'fetch-archive', origin: ORIGIN, node: { ...node(c1), archiveSha256: digest('d') } },
    { op: 'fetch-archive', origin: 'https://other.example', node: node(c1) },
    { op: 'fetch-archive', origin: ORIGIN, node: { ...node(c1), version: '1.0' } },
    { op: 'fetch-archive', origin: ORIGIN, node: { ...node(c1), archiveSha256: 'A'.repeat(64) } },
    {
        op: 'fetch-archive',
        origin: ORIGIN,
        node: { ...node(b1), dependencies: [{ ...node(b1).dependencies[0], requested: 'nope' }] },
    },
    { op: 'fetch-archive', origin: ORIGIN, node: { ...node(c1), canonicalIri: 'not an iri' } },
];
function fixtureCase(label, input, ops = operations) {
    registryCases.push({
        label: `fixture/${label}`,
        kind: 'fixture',
        input: json(fixtureInput(input)),
        operations: json(ops),
    });
}
fixtureCase('operations', fixtureBase);
fixtureCase('origin-not-canonical', { ...fixtureBase, registryOrigin: 'https://REGISTRY.example' }, []);
fixtureCase('origin-trailing-slash', { ...fixtureBase, registryOrigin: 'https://registry.example/' }, []);
fixtureCase('origin-invalid', { ...fixtureBase, registryOrigin: 'ftp://registry.example' }, []);
fixtureCase('origin-path', { ...fixtureBase, registryOrigin: 'https://registry.example/x' }, []);
fixtureCase(
    'aliases-ambiguous',
    { ...fixtureBase, aliases: [...fixtureBase.aliases, { alias: '@example/c', canonicalIri: iri('b') }] },
    [],
);
fixtureCase('aliases-sorted', {
    ...fixtureBase,
    aliases: [{ alias: '@example/z', canonicalIri: iri('b') }, ...fixtureBase.aliases],
});
fixtureCase('packages-ambiguous', { ...fixtureBase, packages: [c1, c11, c1] }, []);
fixtureCase('packages-same-version', { ...fixtureBase, packages: [c1, { ...c1, archiveSha256: digest('d') }] });
fixtureCase(
    'aliases-too-many',
    {
        ...fixtureBase,
        aliases: Array.from({ length: 1025 }, (_, index) => ({ alias: `@example/a${index}`, canonicalIri: iri('c') })),
    },
    [],
);
registryCases.push({ label: 'unavailable/operations', kind: 'unavailable', input: null, operations: json(operations) });

const registryGoldens = [];
for (const testCase of registryCases) {
    let registry;
    let construction;
    if (testCase.kind === 'unavailable') {
        registry = project.unavailableDependencyRegistry;
        construction = { ok: null };
    } else {
        try {
            registry = project.makeFixtureDependencyRegistry({
                ...testCase.input,
                packages: testCase.input.packages.map((entry) => ({
                    ...entry,
                    archive: Uint8Array.from(Buffer.from(entry.archive, 'hex')),
                })),
            });
            construction = { ok: null };
        } catch (error) {
            construction = thrown(error);
        }
    }
    const results = [];
    for (const operation of registry === undefined ? [] : testCase.operations) {
        results.push(
            await answer(() => {
                if (operation.op === 'resolve-alias') {
                    return registry.resolveAlias(operation.origin, operation.alias);
                }
                if (operation.op === 'list-published') {
                    return registry.listPublished(operation.origin, operation.canonicalIri);
                }
                return registry.fetchArchive(operation.origin, operation.node);
            }),
        );
    }
    const trace = registry?.trace === undefined ? null : json(registry.trace());
    registryGoldens.push({ ...testCase, construction, results, trace });
}

const goldens = [];
for (const testCase of cases) {
    goldens.push({ ...testCase, ...(await run(testCase)) });
}
const outputs = [
    [goldenPath, `${goldens.map((item) => JSON.stringify(item)).join('\n')}\n`],
    [
        join(crateRoot, 'tests/goldens/registry.jsonl'),
        `${registryGoldens.map((item) => JSON.stringify(item)).join('\n')}\n`,
    ],
];
let stale = false;
for (const [path, text] of outputs) {
    if (check) {
        let current = '';
        try {
            current = readFileSync(path, 'utf8');
        } catch {}
        if (current !== text) {
            console.error(`stale golden: ${path}`);
            stale = true;
        }
    } else {
        writeFileSync(path, text);
    }
}
if (stale) {
    process.exit(1);
}
console.log(`${goldens.length} resolver cases, ${registryGoldens.length} registry cases${check ? ' are current' : ''}`);
