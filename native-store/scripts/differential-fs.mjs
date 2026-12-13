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
// It writes only under $TMPDIR (default /tmp), plus one scratch directory under /dev/shm for the cross-device
// materialize case when that tmpfs exists; it never touches the real Erden store.

import { spawnSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { promises as fs, constants, createReadStream } from 'node:fs';
import { tmpdir } from 'node:os';
import { basename, dirname, join, resolve } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';

const here = dirname(fileURLToPath(import.meta.url));
const crateRoot = resolve(here, '..');
const repoRoot = resolve(crateRoot, '..');
const contracts = await import(pathToFileURL(join(repoRoot, 'packages/contracts/dist/index.js')).href);
const packageFormat = await import(pathToFileURL(join(repoRoot, 'packages/package-format/dist/index.js')).href);
const project = await import(pathToFileURL(join(repoRoot, 'packages/project/dist/index.js')).href);
const { causesBelow } = await import(pathToFileURL(join(repoRoot, 'apps/cli/dist/recovery.js')).href);
const { Effect, Exit } = await import(
    pathToFileURL(join(repoRoot, 'packages/project/node_modules/effect/dist/index.js')).href
);

const args = process.argv.slice(2);
function option(name) {
    const index = args.indexOf(name);
    return index === -1 ? undefined : args[index + 1];
}
const probe = resolve(option('--probe') ?? join(crateRoot, 'target/debug/examples/store_probe'));
const filter = option('--filter');
const keep = args.includes('--keep');

const service = project.makeLocalPackageStore();
function digest(character) {
    return character.repeat(64);
}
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
            {
                identifier: '@example/a',
                requested: '^1.0.0',
                canonicalIri: A,
                version: '1.0.0',
                archiveSha256: a.archiveSha256,
            },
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

/**
 * The errors whose causes the Rust carries: the store's, the store maintenance's, the project dependency state's, the
 * install's and the dependency edits'. For them both sides report what the CLI's `causesBelow` keeps of the errors
 * below (the `Caused by:` lines and the JSON `causes`); the Rust's `[code, message]` list becomes the same chain of
 * `cause` links first.
 */
const CAUSE_CARRIERS =
    /^(?:LocalPackageStore|StoreMaintenance|ProjectDependencyState|InstallProject|ProjectDependencies)/u;

function tsCauses(error) {
    return CAUSE_CARRIERS.test(error?.name ?? '') ? { causes: causesBelow(error) } : {};
}

function rustCauses(list) {
    const top = {};
    let link = top;
    for (const [code, message] of list) {
        const next = { ...(code === '' ? {} : { code }), message };
        link.cause = next;
        link = next;
    }
    return causesBelow(top);
}

/** The probe's result with every `causes` list reduced as `causesBelow` reduces the TypeScript's. */
function reduceCauses(value) {
    if (Array.isArray(value)) {
        return value.map(reduceCauses);
    }
    if (value === null || typeof value !== 'object') {
        return value;
    }
    return Object.fromEntries(
        Object.entries(value).map(([key, entry]) => [
            key,
            key === 'causes' && Array.isArray(entry) && entry.every(Array.isArray)
                ? rustCauses(entry)
                : reduceCauses(entry),
        ]),
    );
}

async function run(effect) {
    const exit = await Effect.runPromiseExit(effect);
    if (Exit.isSuccess(exit)) {
        return { ok: exit.value };
    }
    const error = exit.cause.reasons?.find((reason) => reason._tag === 'Fail')?.error;
    if (error !== undefined && typeof error.code === 'string') {
        return { error: { code: error.code, message: error.message, ...tsCauses(error) } };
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
            service.refreshProjectReference({
                storeRoot,
                projectRoot,
                manifestPath,
                manifestSha256: digest('c'),
                lock,
            }),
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
    const names = (await fs.readdir(store.registrations)).filter((name) =>
        /^[0-9a-f]{64}\.[0-9a-f]{64}\.json$/u.test(name),
    );
    return join(store.registrations, names[0]);
}

const TOKEN = 'tttttttttttttttt';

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
            await writable(join(store.a, 'package'), async () =>
                fs.writeFile(join(store.a, 'package', 'extra.ttl'), 'x'),
            );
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
                stageIdentity: {
                    dev: '1',
                    ino: '2',
                    mode: '33060',
                    size: '10',
                    mtimeNs: '-5',
                    ctimeNs: '7',
                    kind: 'file',
                },
            };
            await fs.writeFile(
                join(store.storeRoot, '.erden.store-admin.transaction.json'),
                `${JSON.stringify(marker, null, 2)}\n`,
            );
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
                stageIdentity: {
                    dev: '1',
                    ino: '2',
                    mode: '33060',
                    size: '10',
                    mtimeNs: '5',
                    ctimeNs: '7',
                    kind: 'file',
                },
            };
            await fs.writeFile(
                join(store.storeRoot, '.erden.store-admin.transaction.json'),
                `${JSON.stringify(marker, null, 2)}\n`,
            );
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
            await fs.writeFile(
                join(store.storeRoot, '.erden.store-admin.transaction.json'),
                '{\n  "kind": "prune"\n}\n',
            );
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
            await buildStore(join(base, 'real'));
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
    ['relative store root', async () => 'relative/store'],
    [
        'store root with dot segments',
        async (base) => {
            await buildStore(base);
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

// Prune cases build their store twice at the same path (once per implementation), so inode-bound plans and
// interrupted markers stay real. Each setup returns the prune request; `interrupt` makes the TypeScript leave an
// interrupted prune behind first (its nth `rm` fails), which the compared run then resumes.
const pruneToken = 'pppppppppppppppp';
function pruneService(overrides = {}) {
    return project.makeLocalPackageStore(
        project.makeNodeStoreFileSystemPort({ token: () => pruneToken, ...overrides }),
    );
}
function failingRm(failAt) {
    let calls = 0;
    return async (...args) => {
        calls += 1;
        if (calls === failAt) {
            throw Object.assign(new Error('injected rm failure'), { code: 'EIO' });
        }
        return await fs.rm(...args);
    };
}
function failingRename(failAt) {
    let calls = 0;
    return async (...args) => {
        calls += 1;
        if (calls === failAt) {
            throw Object.assign(new Error('injected rename failure'), { code: 'EIO' });
        }
        return await fs.rename(...args);
    };
}
function keyOf(project) {
    return { registrationId: project.registrationId, generationSha256: project.generationSha256 };
}
function request(store, registrationGenerations, archiveSha256s) {
    return {
        storeRoot: store.storeRoot,
        registrationGenerations,
        archiveSha256s,
    };
}
function sortedDigests(digests) {
    return [...digests].sort();
}

async function supersede(store) {
    const [first] = store.projects;
    const lock = lockFor(store.packages, '@example/renamed');
    const refreshed = await must(
        service.refreshProjectReference({
            storeRoot: store.storeRoot,
            projectRoot: first.projectRoot,
            manifestPath: first.manifestPath,
            manifestSha256: digest('d'),
            lock,
        }),
    );
    return refreshed;
}

async function orphanAll(base) {
    const store = await buildStore(base);
    await fs.rm(store.projects[0].projectRoot, { recursive: true });
    return request(store, [keyOf(store.projects[0])], sortedDigests([store.aSha, store.bSha]));
}

const pruneCases = [
    [
        'empty request on a missing store',
        async (base) => ({ storeRoot: join(base, 'none'), registrationGenerations: [], archiveSha256s: [] }),
    ],
    [
        'request on a missing store',
        async (base) => ({ storeRoot: join(base, 'none'), registrationGenerations: [], archiveSha256s: [digest('a')] }),
    ],
    ['empty request on a clean store', async (base) => request(await buildStore(base), [], [])],
    ['orphaned project with its objects', orphanAll],
    [
        'orphaned registration only',
        async (base) => {
            const store = await buildStore(base);
            await fs.rm(store.projects[0].projectRoot, { recursive: true });
            return request(store, [keyOf(store.projects[0])], []);
        },
    ],
    [
        'object still referenced',
        async (base) => {
            const store = await buildStore(base);
            return request(store, [], [store.bSha]);
        },
    ],
    [
        'object referenced only by an orphan',
        async (base) => {
            const store = await buildStore(base);
            await fs.rm(store.projects[0].projectRoot, { recursive: true });
            return request(store, [], [store.aSha]);
        },
    ],
    [
        'superseded generation',
        async (base) => {
            const store = await buildStore(base);
            await supersede(store);
            return request(store, [keyOf(store.projects[0])], []);
        },
    ],
    [
        'current generation of a present project',
        async (base) => {
            const store = await buildStore(base);
            const head = await supersede(store);
            return request(store, [keyOf(head)], []);
        },
    ],
    [
        'unknown generation',
        async (base) => {
            const store = await buildStore(base);
            return request(store, [{ registrationId: digest('1'), generationSha256: digest('2') }], []);
        },
    ],
    [
        'unsorted digests',
        async (base) => {
            const store = await buildStore(base);
            await fs.rm(store.projects[0].projectRoot, { recursive: true });
            return request(store, [], sortedDigests([store.aSha, store.bSha]).reverse());
        },
    ],
    [
        'malformed digest',
        async (base) => {
            const store = await buildStore(base);
            return request(store, [], ['A'.repeat(64)]);
        },
    ],
    ['relative store root', async () => ({ storeRoot: 'store', registrationGenerations: [], archiveSha256s: [] })],
    [
        'corrupt requested object',
        async (base) => {
            const store = await buildStore(base);
            await fs.rm(store.projects[0].projectRoot, { recursive: true });
            await overwrite(join(store.b, 'package', 'b.ttl'), '<urn:c> <urn:p> <urn:o> .\n');
            return request(store, [], [store.bSha]);
        },
    ],
    [
        'missing requested object',
        async (base) => {
            const store = await buildStore(base);
            return request(store, [], [digest('e')]);
        },
    ],
    [
        'busy registration index',
        async (base) => {
            const store = await buildStore(base);
            await fs.rm(store.projects[0].projectRoot, { recursive: true });
            await fs.writeFile(join(store.registrations, `.${digest('3')}.${digest('4')}.stage-${TOKEN}.json`), 'x');
            return request(store, [keyOf(store.projects[0])], []);
        },
    ],
    [
        'corrupt registration index',
        async (base) => {
            const store = await buildStore(base, { registrations: 2 });
            await fs.chmod(await registrationFile(store), 0o644);
            return request(store, [], []);
        },
    ],
    [
        'active registration administration',
        async (base) => {
            const store = await buildStore(base);
            await fs.writeFile(join(store.storeRoot, `.erden.store-admin.stage-${TOKEN}.json`), '{}');
            return request(store, [], []);
        },
    ],
    [
        'stale and fresh object stages',
        async (base) => {
            const store = await buildStore(base);
            const stale = join(store.objects, `.${digest('7')}.stage-${TOKEN}`);
            const fresh = join(store.objects, `.${digest('8')}.stage-${TOKEN}`);
            await fs.mkdir(join(stale, 'package'), { recursive: true });
            await fs.writeFile(join(stale, 'package', 'x'), 'x', { mode: 0o444 });
            await fs.chmod(join(stale, 'package'), 0o555);
            await fs.mkdir(fresh);
            const past = new Date(Date.now() - 24 * 60 * 60 * 1000);
            await fs.utimes(join(stale, 'package', 'x'), past, past);
            await fs.utimes(join(stale, 'package'), past, past);
            await fs.utimes(stale, past, past);
            return request(store, [], []);
        },
    ],
    [
        'stale stage with a symlink',
        async (base) => {
            const store = await buildStore(base);
            const stale = join(store.objects, `.${digest('7')}.stage-${TOKEN}`);
            await fs.mkdir(stale);
            await fs.symlink('/etc/hostname', join(stale, 'link'));
            const past = new Date(Date.now() - 24 * 60 * 60 * 1000);
            await fs.lutimes(join(stale, 'link'), past, past);
            await fs.utimes(stale, past, past);
            return request(store, [], []);
        },
    ],
    [
        'missing objects directory',
        async (base) => {
            const store = await buildStore(base);
            await fs.rm(store.projects[0].projectRoot, { recursive: true });
            await removeTree(store.objects);
            return request(store, [keyOf(store.projects[0])], []);
        },
    ],
    {
        name: 'resume after the first registration delete failed',
        interrupt: () => ({ rm: failingRm(1) }),
        setup: orphanAll,
    },
    {
        name: 'resume after the first object file delete failed',
        interrupt: () => ({ rm: failingRm(2) }),
        setup: orphanAll,
    },
    {
        name: 'resume after a late object file delete failed',
        interrupt: () => ({ rm: failingRm(5) }),
        setup: orphanAll,
    },
    {
        name: 'resume after the object rename failed',
        interrupt: () => ({ rename: failingRename(2) }),
        setup: orphanAll,
    },
    {
        name: 'resume with a tampered quarantine',
        interrupt: () => ({ rm: failingRm(2) }),
        setup: orphanAll,
        afterInterrupt: async (store) => {
            const objects = join(store.storeRoot, 'objects');
            const quarantine = (await fs.readdir(objects)).find((name) => name.includes('.prune-'));
            await fs.chmod(join(objects, quarantine), 0o700);
            await fs.writeFile(join(objects, quarantine, 'foreign'), 'x');
        },
    },
    {
        name: 'resume with a project that came back',
        interrupt: () => ({ rm: failingRm(1) }),
        setup: orphanAll,
        afterInterrupt: async (store) => {
            await fs.mkdir(join(dirname(store.storeRoot), 'project-0'));
        },
    },
    {
        name: 'new request while a prune is interrupted',
        interrupt: () => ({ rm: failingRm(1) }),
        setup: orphanAll,
        resume: (store) => ({ ...store, registrationGenerations: [], archiveSha256s: [digest('9')] }),
    },
].map((item) => (Array.isArray(item) ? { name: item[0], setup: item[1] } : item));

async function treeOf(root) {
    const out = [];
    async function walk(path, relative) {
        let stat;
        try {
            stat = await fs.lstat(path);
        } catch {
            return;
        }
        const mode = (stat.mode & 0o7777).toString(8);
        if (stat.isSymbolicLink()) {
            out.push(`${relative} link ${await fs.readlink(path)}`);
        } else if (stat.isDirectory()) {
            out.push(`${relative}/ ${mode}`);
            if ((stat.mode & 0o500) !== 0o500) {
                out.push(`${relative}/ (unreadable)`);
                return;
            }
            for (const name of (await fs.readdir(path)).sort()) {
                await walk(join(path, name), `${relative}/${name}`);
            }
        } else {
            const bytes = (stat.mode & 0o400) === 0o400 ? await fs.readFile(path) : Buffer.alloc(0);
            out.push(
                `${relative} ${mode} ${stat.size} ${createHash('sha256').update(bytes).digest('hex').slice(0, 16)}`,
            );
        }
    }
    await walk(root, '');
    return out;
}

// An administration marker records inode identities, which differ between the two builds of a case: compare whether
// the operation left it as it was instead of its bytes.
function stableTree(before, after) {
    return after.map((line) => {
        if (!/\/\.erden\.(store-admin\.|dependencies\.transaction\.json|dependencies\.marker\.stage-)/u.test(line)) {
            return line;
        }
        const name = line.split(' ')[0];
        return `${name} ${before.includes(line) ? 'unchanged' : 'written'}`;
    });
}

async function runPruneCase(item, base) {
    const sides = [];
    for (const side of ['ts', 'rust']) {
        await removeTree(base);
        await fs.mkdir(base, { recursive: true });
        let input = await item.setup(base);
        if (item.interrupt) {
            const interrupted = await run(pruneService(item.interrupt()).pruneStore(input));
            if (!interrupted.error || interrupted.error.code !== 'STORE_PRUNE_INTERRUPTED') {
                throw new Error(`the injected failure did not interrupt the prune: ${JSON.stringify(interrupted)}`);
            }
            await item.afterInterrupt?.(input);
            input = item.resume ? item.resume(input) : { ...input, registrationGenerations: [], archiveSha256s: [] };
        }
        const before = await treeOf(base);
        const result =
            side === 'ts'
                ? await run(pruneService().pruneStore(input))
                : runProbe({ op: 'pruneStore', token: pruneToken, ...input });
        sides.push({ result, tree: stableTree(before, await treeOf(base)) });
    }
    return sides;
}

// Install cases: a store with both packages materialized into project-0, then one mutation of the project's
// `.erden/` closure. Each case runs inspectInstall, pathForLayer and resolveInstalledClosure plus file reads.
const reader = project.makeInstalledClosureReader();

async function buildInstall(base) {
    const store = await buildStore(base);
    const projectRoot = store.projects[0].projectRoot;
    await must(service.materialize({ storeRoot: store.storeRoot, projectRoot, lock: store.lock }));
    const installRoot = join(projectRoot, '.erden');
    const layers = join(installRoot, 'layers');
    function layerOf(iri) {
        return join(layers, createHash('sha256').update(iri).digest('hex'));
    }
    return { ...store, projectRoot, installRoot, layerA: layerOf(A), layerB: layerOf(B) };
}

const installCases = [
    ['clean install', async (base) => await buildInstall(base)],
    [
        'missing install',
        async (base) => {
            const store = await buildStore(base);
            return { ...store, projectRoot: store.projects[0].projectRoot };
        },
    ],
    [
        'busy install stage',
        async (base) => {
            const store = await buildStore(base);
            const projectRoot = store.projects[0].projectRoot;
            await fs.mkdir(join(projectRoot, `.erden.stage-${TOKEN}`));
            return { ...store, projectRoot };
        },
    ],
    [
        'install stage that is a file',
        async (base) => {
            const store = await buildStore(base);
            const projectRoot = store.projects[0].projectRoot;
            await fs.writeFile(join(projectRoot, `.erden.stage-${TOKEN}`), 'x');
            return { ...store, projectRoot };
        },
    ],
    [
        'tampered layer file',
        async (base) => {
            const install = await buildInstall(base);
            await overwrite(join(install.layerA, 'ontology', 'a.ttl'), '<urn:x> <urn:p> <urn:o> .\n');
            return install;
        },
    ],
    [
        'same-size tampered layer file',
        async (base) => {
            const install = await buildInstall(base);
            await overwrite(join(install.layerB, 'b.ttl'), '<urn:c> <urn:p> <urn:o> .\n');
            return install;
        },
    ],
    [
        'layer file mode 0644',
        async (base) => {
            const install = await buildInstall(base);
            await fs.chmod(join(install.layerB, 'b.ttl'), 0o644);
            return install;
        },
    ],
    [
        'executable layer file mode 0444',
        async (base) => {
            const install = await buildInstall(base);
            await fs.chmod(join(install.layerA, 'bin', 'check'), 0o444);
            return install;
        },
    ],
    [
        'extra layer file',
        async (base) => {
            const install = await buildInstall(base);
            await writable(install.layerB, async () => fs.writeFile(join(install.layerB, 'extra.ttl'), 'x'));
            return install;
        },
    ],
    [
        'extra install entry',
        async (base) => {
            const install = await buildInstall(base);
            await writable(install.installRoot, async () => fs.writeFile(join(install.installRoot, 'notes'), 'x'));
            return install;
        },
    ],
    [
        'symlinked layer file',
        async (base) => {
            const install = await buildInstall(base);
            const path = join(install.layerB, 'b.ttl');
            await fs.writeFile(join(base, 'elsewhere'), '<urn:b> <urn:p> <urn:o> .\n');
            await writable(install.layerB, async () => {
                await fs.rm(path);
                await fs.symlink(join(base, 'elsewhere'), path);
            });
            return install;
        },
    ],
    [
        'tampered install marker',
        async (base) => {
            const install = await buildInstall(base);
            const path = join(install.installRoot, 'install.json');
            const text = await fs.readFile(path, 'utf8');
            await overwrite(path, text.replace('"1.0.0"', '"1.0.2"'));
            return install;
        },
    ],
    [
        'install marker mode 0644',
        async (base) => {
            const install = await buildInstall(base);
            await fs.chmod(join(install.installRoot, 'install.json'), 0o644);
            return install;
        },
    ],
    [
        'removed generated manifest',
        async (base) => {
            const install = await buildInstall(base);
            await writable(join(install.layerB, '.erden'), async () =>
                fs.rm(join(install.layerB, '.erden', 'package-manifest.json')),
            );
            return install;
        },
    ],
    [
        'removed layer',
        async (base) => {
            const install = await buildInstall(base);
            await removeTree(install.layerB);
            return install;
        },
    ],
    [
        'another lock',
        async (base) => {
            const install = await buildInstall(base);
            return { ...install, lock: lockFor(install.packages, '@example/other') };
        },
    ],
    [
        'legacy read-only directories',
        async (base) => {
            const install = await buildInstall(base);
            for (const path of [
                join(install.layerA, 'ontology'),
                join(install.layerA, 'bin'),
                join(install.layerA, '.erden'),
                install.layerA,
                join(install.layerB, '.erden'),
                install.layerB,
                join(install.installRoot, 'layers'),
                install.installRoot,
            ]) {
                await fs.chmod(path, 0o555);
            }
            return install;
        },
    ],
    [
        'layer directory mode 0700',
        async (base) => {
            const install = await buildInstall(base);
            await fs.chmod(install.layerB, 0o700);
            return install;
        },
    ],
    [
        'portable install collision',
        async (base) => {
            const install = await buildInstall(base);
            await fs.mkdir(join(install.projectRoot, '.Erden'));
            return install;
        },
    ],
    [
        'install is a symlink',
        async (base) => {
            const install = await buildInstall(base);
            await fs.rename(install.installRoot, join(base, 'moved-install'));
            await fs.symlink(join(base, 'moved-install'), install.installRoot);
            return install;
        },
    ],
    [
        'install is a file',
        async (base) => {
            const store = await buildStore(base);
            const projectRoot = store.projects[0].projectRoot;
            await fs.writeFile(join(projectRoot, '.erden'), 'x');
            return { ...store, projectRoot };
        },
    ],
    [
        'project root behind a symlink',
        async (base) => {
            const install = await buildInstall(base);
            await fs.symlink(base, join(dirname(base), `${basename(base)}-link`));
            return { ...install, projectRoot: join(`${base}-link`, 'project-0') };
        },
    ],
    ['relative project root', async (base) => ({ ...(await buildInstall(base)), projectRoot: 'project-0' })],
].map(([name, setup]) => ({ name, setup }));

function closureReads(lock) {
    const reads = [];
    for (const node of lock.packages) {
        for (const path of [
            '.erden/package-manifest.json',
            'b.ttl',
            'ontology/a.ttl',
            'bin/check',
            'ontology',
            'x/../b.ttl',
        ]) {
            reads.push({ canonicalIri: node.canonicalIri, path });
        }
    }
    reads.push({ canonicalIri: 'https://example.test/none', path: 'b.ttl' });
    return reads;
}

async function tsInstallCase(input) {
    const lock = input.lock;
    const inspect = await run(service.inspectInstall({ projectRoot: input.projectRoot, lock }));
    const paths = [];
    for (const identifier of ['@example/a', B, '@example/none', '']) {
        paths.push(await run(service.pathForLayer({ projectRoot: input.projectRoot, lock, identifier })));
    }
    const resolved = await run(reader.resolve({ projectRoot: input.projectRoot, lock }));
    let closure = resolved;
    if (resolved.ok) {
        const reads = [];
        for (const read of closureReads(lock)) {
            const file = await run(reader.readFile({ closure: resolved.ok, ...read }));
            reads.push(
                file.ok
                    ? {
                          ok: {
                              path: file.ok.path,
                              byteSize: file.ok.byteSize,
                              sha256: file.ok.sha256,
                              logicalMode: file.ok.logicalMode,
                              bytesSha256: createHash('sha256').update(file.ok.bytes).digest('hex'),
                          },
                      }
                    : file,
            );
        }
        closure = { ok: JSON.parse(JSON.stringify(resolved.ok)), reads };
    }
    return { inspect, paths, closure };
}

function rustInstallCase(input) {
    const lock = JSON.parse(JSON.stringify(input.lock));
    const base = { projectRoot: input.projectRoot, lock };
    return {
        inspect: runProbe({ op: 'inspectInstall', ...base }),
        paths: ['@example/a', B, '@example/none', ''].map((identifier) =>
            runProbe({ op: 'pathForLayer', identifier, ...base }),
        ),
        closure: runProbe({ op: 'resolveInstalledClosure', reads: closureReads(input.lock), ...base }),
    };
}

// Project lock cases: inspect a project's erden.lock with ProjectLockService.inspect.
const lockService = project.makeProjectLockService(project.makeNodeProjectLockFileSystemPort());
const LOCK_MANIFEST = {
    canonicalIri: 'https://example.test/root',
    alias: '@example/root',
    registry: 'https://registry.example',
    dependencies: { '@example/a': '^1.0.0' },
};

async function lockProject(base, { mode = 0o644, text } = {}) {
    const projectRoot = join(base, 'project');
    await fs.mkdir(projectRoot, { recursive: true });
    const lock = lockFor(encodedPackages());
    const bytes = text ?? contracts.serializeLockfile(lock);
    await fs.writeFile(join(projectRoot, 'erden.lock'), bytes, { mode });
    await fs.chmod(join(projectRoot, 'erden.lock'), mode);
    return { projectRoot, manifest: LOCK_MANIFEST, toolchain: TOOLCHAIN };
}

const projectLockCases = [
    [
        'missing lock',
        async (base) => {
            await fs.mkdir(join(base, 'project'));
            return { projectRoot: join(base, 'project'), manifest: LOCK_MANIFEST, toolchain: TOOLCHAIN };
        },
    ],
    ['available lock', async (base) => await lockProject(base)],
    [
        'stale lock',
        async (base) => ({ ...(await lockProject(base)), manifest: { ...LOCK_MANIFEST, alias: '@example/renamed' } }),
    ],
    [
        'stale toolchain',
        async (base) => ({
            ...(await lockProject(base)),
            toolchain: { ...TOOLCHAIN, reasoner: { version: '2.0.0', sha256: digest('c') } },
        }),
    ],
    ['lock mode 0600', async (base) => await lockProject(base, { mode: 0o600 })],
    [
        'noncanonical lock',
        async (base) => {
            const text = contracts.serializeLockfile(lockFor(encodedPackages()));
            return await lockProject(base, { text: text.replace('lockfileVersion: 1', 'lockfileVersion:  1') });
        },
    ],
    ['invalid YAML lock', async (base) => await lockProject(base, { text: 'lockfileVersion: [\n' })],
    ['empty lock file', async (base) => await lockProject(base, { text: '' })],
    [
        'stage residue',
        async (base) => {
            const input = await lockProject(base);
            await fs.writeFile(join(input.projectRoot, `.erden.lock.stage-${TOKEN}`), 'x');
            return input;
        },
    ],
    [
        'backup residue without lock',
        async (base) => {
            await fs.mkdir(join(base, 'project'));
            await fs.writeFile(join(base, 'project', `.erden.lock.backup-${TOKEN}`), 'x');
            return { projectRoot: join(base, 'project'), manifest: LOCK_MANIFEST, toolchain: TOOLCHAIN };
        },
    ],
    [
        'noncanonical residue',
        async (base) => {
            const input = await lockProject(base);
            await fs.writeFile(join(input.projectRoot, '.erden.lock.old'), 'x');
            return input;
        },
    ],
    [
        'dependency transaction',
        async (base) => {
            const input = await lockProject(base);
            await fs.mkdir(join(input.projectRoot, '.erden.dependencies.stage'));
            return input;
        },
    ],
    [
        'portable lock collision',
        async (base) => {
            const input = await lockProject(base);
            await fs.writeFile(join(input.projectRoot, 'ERDEN.lock'), 'x');
            return input;
        },
    ],
    [
        'symlinked lock',
        async (base) => {
            const input = await lockProject(base);
            await fs.rename(join(input.projectRoot, 'erden.lock'), join(base, 'real.lock'));
            await fs.symlink(join(base, 'real.lock'), join(input.projectRoot, 'erden.lock'));
            return input;
        },
    ],
    [
        'lock is a directory',
        async (base) => {
            await fs.mkdir(join(base, 'project', 'erden.lock'), { recursive: true });
            return { projectRoot: join(base, 'project'), manifest: LOCK_MANIFEST, toolchain: TOOLCHAIN };
        },
    ],
    [
        'project behind a symlink',
        async (base) => {
            await lockProject(base);
            await fs.symlink(join(base, 'project'), join(base, 'link'));
            return { projectRoot: join(base, 'link'), manifest: LOCK_MANIFEST, toolchain: TOOLCHAIN };
        },
    ],
    [
        'project root with dot segments',
        async (base) => ({ ...(await lockProject(base)), projectRoot: `${base}/x/../project/` }),
    ],
    ['relative project root', async (base) => ({ ...(await lockProject(base)), projectRoot: 'project' })],
    [
        'invalid manifest alias',
        async (base) => ({ ...(await lockProject(base)), manifest: { ...LOCK_MANIFEST, alias: 'root' } }),
    ],
    [
        'invalid toolchain',
        async (base) => ({
            ...(await lockProject(base)),
            toolchain: { ...TOOLCHAIN, validator: { version: 'x', sha256: 'y' } },
        }),
    ],
].map(([name, setup]) => ({ name, setup }));

async function tsProjectLockCase(input) {
    const result = await run(
        lockService.inspect({
            project: { projectRoot: input.projectRoot, manifest: input.manifest },
            toolchain: input.toolchain,
        }),
    );
    if (!result.ok) {
        return result;
    }
    return {
        ok: {
            status: result.ok.status,
            ...(result.ok.status === 'missing' ? { lock: null } : {}),
            canonicalBytes:
                result.ok.canonicalBytes === null ? null : Buffer.from(result.ok.canonicalBytes).toString('utf8'),
            reasons: [...result.ok.reasons],
        },
    };
}

// Project lock write cases: each case is built twice at the same path, once per implementation, and both the result
// and the project tree it leaves are compared.
const OTHER_TOKEN = 'oooooooooooooooo';

function writeTarget() {
    return lockFor(encodedPackages());
}

function lockWriteService(overrides = {}) {
    return project.makeProjectLockService(
        project.makeNodeProjectLockFileSystemPort({ token: () => TOKEN, ...overrides }),
    );
}

const lockWriteCases = [
    ['write over missing', async (base) => ({ projectRoot: (await lockProjectEmpty(base)).projectRoot })],
    ['write hit', async (base) => ({ projectRoot: (await lockProject(base)).projectRoot })],
    [
        'write over other lock',
        async (base) => ({
            projectRoot: (
                await lockProject(base, {
                    text: contracts.serializeLockfile(lockFor(encodedPackages(), '@example/old')),
                })
            ).projectRoot,
        }),
    ],
    [
        'write over noncanonical lock',
        async (base) => ({ projectRoot: (await lockProject(base, { text: 'junk: [\n' })).projectRoot }),
    ],
    [
        'write over mode 0600 lock',
        async (base) => ({ projectRoot: (await lockProject(base, { mode: 0o600 })).projectRoot }),
    ],
    [
        'write inconsistent lock',
        async (base) => ({
            projectRoot: (await lockProjectEmpty(base)).projectRoot,
            lock: lockFor(encodedPackages(), '@example/other'),
        }),
    ],
    [
        'recover completed stage',
        async (base) => {
            const input = await lockProject(base);
            const text = contracts.serializeLockfile(writeTarget());
            await fs.writeFile(join(input.projectRoot, `.erden.lock.stage-${OTHER_TOKEN}`), text, { mode: 0o644 });
            return { projectRoot: input.projectRoot };
        },
    ],
    [
        'recover backup without lock',
        async (base) => {
            const root = (await lockProjectEmpty(base)).projectRoot;
            const text = contracts.serializeLockfile(lockFor(encodedPackages(), '@example/old'));
            await fs.writeFile(join(root, `.erden.lock.backup-${OTHER_TOKEN}`), text, { mode: 0o644 });
            await fs.chmod(join(root, `.erden.lock.backup-${OTHER_TOKEN}`), 0o644);
            return { projectRoot: root };
        },
    ],
    [
        'recover backup beside published lock',
        async (base) => {
            const input = await lockProject(base);
            const text = contracts.serializeLockfile(lockFor(encodedPackages(), '@example/old'));
            await fs.writeFile(join(input.projectRoot, `.erden.lock.backup-${OTHER_TOKEN}`), text, { mode: 0o644 });
            await fs.chmod(join(input.projectRoot, `.erden.lock.backup-${OTHER_TOKEN}`), 0o644);
            return { projectRoot: input.projectRoot };
        },
    ],
    [
        'recover tampered stage',
        async (base) => {
            const root = (await lockProjectEmpty(base)).projectRoot;
            await fs.writeFile(join(root, `.erden.lock.stage-${OTHER_TOKEN}`), 'tampered', { mode: 0o644 });
            await fs.chmod(join(root, `.erden.lock.stage-${OTHER_TOKEN}`), 0o644);
            return { projectRoot: root };
        },
    ],
    [
        'recover noncanonical backup',
        async (base) => {
            const root = (await lockProjectEmpty(base)).projectRoot;
            await fs.writeFile(join(root, `.erden.lock.backup-${OTHER_TOKEN}`), 'junk', { mode: 0o644 });
            await fs.chmod(join(root, `.erden.lock.backup-${OTHER_TOKEN}`), 0o644);
            return { projectRoot: root };
        },
    ],
    [
        'recover mismatched tokens',
        async (base) => {
            const root = (await lockProjectEmpty(base)).projectRoot;
            await fs.writeFile(join(root, `.erden.lock.stage-${OTHER_TOKEN}`), 'x');
            await fs.writeFile(join(root, `.erden.lock.backup-${TOKEN}`), 'x');
            return { projectRoot: root };
        },
    ],
    [
        'recover two stages',
        async (base) => {
            const root = (await lockProjectEmpty(base)).projectRoot;
            await fs.writeFile(join(root, `.erden.lock.stage-${OTHER_TOKEN}`), 'x');
            await fs.writeFile(join(root, `.erden.lock.stage-${TOKEN}`), 'x');
            return { projectRoot: root };
        },
    ],
    [
        'recover stage beside foreign lock',
        async (base) => {
            const input = await lockProject(base, {
                text: contracts.serializeLockfile(lockFor(encodedPackages(), '@example/old')),
            });
            await fs.writeFile(join(input.projectRoot, `.erden.lock.stage-${OTHER_TOKEN}`), 'x');
            return { projectRoot: input.projectRoot };
        },
    ],
    [
        'symlinked lock is replaced',
        async (base) => {
            const input = await lockProject(base);
            await fs.rename(join(input.projectRoot, 'erden.lock'), join(base, 'real.lock'));
            await fs.symlink(join(base, 'real.lock'), join(input.projectRoot, 'erden.lock'));
            return { projectRoot: input.projectRoot };
        },
    ],
    ['bad token', async (base) => ({ projectRoot: (await lockProjectEmpty(base)).projectRoot, token: 'short' })],
    [
        'foreign stage at token',
        async (base) => {
            const root = (await lockProjectEmpty(base)).projectRoot;
            await fs.mkdir(join(root, `.erden.lock.stage-${TOKEN}`));
            return { projectRoot: root };
        },
    ],
].map(([name, setup]) => ({ name, setup }));

async function lockProjectEmpty(base) {
    const projectRoot = join(base, 'project');
    await fs.mkdir(projectRoot, { recursive: true });
    return { projectRoot };
}

async function runLockWriteCase(item, base) {
    const sides = [];
    for (const side of ['ts', 'rust']) {
        await removeTree(base);
        await fs.mkdir(base, { recursive: true });
        const prepared = await item.setup(base);
        const input = {
            projectRoot: prepared.projectRoot,
            manifest: LOCK_MANIFEST,
            toolchain: TOOLCHAIN,
            lock: prepared.lock ?? writeTarget(),
            token: prepared.token ?? TOKEN,
        };
        let result;
        if (side === 'ts') {
            const service = lockWriteService({ token: () => input.token });
            result = await run(
                service.write({
                    project: { projectRoot: input.projectRoot, manifest: input.manifest },
                    toolchain: input.toolchain,
                    lock: input.lock,
                }),
            );
        } else {
            result = runProbe({ op: 'writeProjectLock', ...input });
        }
        sides.push({ result, tree: await treeOf(base) });
    }
    return sides;
}

// Project dependency state cases: discover and read a project manifest with its lock.
const stateService = project.makeProjectDependencyStateService(project.makeNodeProjectDependencyStateFileSystemPort());

function manifestValue(overrides = {}) {
    return contracts.normalizeManifestV1({
        schemaVersion: 1,
        canonicalIri: 'https://example.test/root',
        alias: '@example/root',
        ownedIriPrefixes: ['https://example.test/root#'],
        registry: 'https://registry.example',
        sources: { ontology: ['ontology.ttl'] },
        dependencies: { '@example/a': '^1.0.0' },
        ...overrides,
    });
}

async function stateProject(
    base,
    { file = 'erden.config.json', format = 'json', manifest = manifestValue(), lock = true, mode = 0o644, text } = {},
) {
    const projectRoot = join(base, 'project');
    await fs.mkdir(join(projectRoot, 'nested', 'deeper'), { recursive: true });
    const manifestText = text ?? contracts.serializeManifestV1(manifest, format);
    await fs.writeFile(join(projectRoot, file), manifestText);
    await fs.chmod(join(projectRoot, file), mode);
    if (lock) {
        await fs.writeFile(join(projectRoot, 'erden.lock'), contracts.serializeLockfile(lockFor(encodedPackages())));
        await fs.chmod(join(projectRoot, 'erden.lock'), 0o644);
    }
    await fs.writeFile(join(projectRoot, 'ontology.ttl'), '<urn:root> <urn:p> <urn:o> .\n');
    return projectRoot;
}

const stateCases = [
    ['json manifest with lock', async (base) => ({ from: await stateProject(base) })],
    ['discovery from a subdirectory', async (base) => ({ from: join(await stateProject(base), 'nested', 'deeper') })],
    [
        'discovery from a missing path',
        async (base) => ({ from: join(await stateProject(base), 'nested', 'gone', 'x.ttl') }),
    ],
    ['discovery from a file', async (base) => ({ from: join(await stateProject(base), 'ontology.ttl') })],
    ['relative from', async (base) => ({ cwd: await stateProject(base), from: 'nested' })],
    ['cwd only', async (base) => ({ cwd: join(await stateProject(base), 'nested') })],
    ['explicit path', async (base) => ({ from: await stateProject(base), explicitPath: 'erden.config.json' })],
    [
        'explicit custom name',
        async (base) => ({
            from: await stateProject(base, { file: 'custom.toml', format: 'toml' }),
            explicitPath: 'custom.toml',
        }),
    ],
    [
        'explicit unsupported extension',
        async (base) => ({ from: await stateProject(base), explicitPath: 'erden.config.txt' }),
    ],
    ['explicit missing file', async (base) => ({ from: await stateProject(base), explicitPath: 'other.json' })],
    [
        'yaml manifest',
        async (base) => ({ from: await stateProject(base, { file: 'erden.config.yaml', format: 'yaml' }) }),
    ],
    ['yml manifest', async (base) => ({ from: await stateProject(base, { file: 'erden.config.yml', format: 'yml' }) })],
    [
        'toml manifest',
        async (base) => ({ from: await stateProject(base, { file: 'erden.config.toml', format: 'toml' }) }),
    ],
    [
        'jsonc manifest',
        async (base) => ({ from: await stateProject(base, { file: 'erden.config.jsonc', format: 'jsonc' }) }),
    ],
    [
        'two manifests',
        async (base) => {
            const root = await stateProject(base);
            await fs.writeFile(join(root, 'erden.config.toml'), contracts.serializeManifestV1(manifestValue(), 'toml'));
            return { from: root };
        },
    ],
    [
        'portable manifest collision',
        async (base) => {
            const root = await stateProject(base);
            await fs.writeFile(join(root, 'ERDEN.config.json'), '{}');
            return { from: root };
        },
    ],
    ['manifest mode 0600', async (base) => ({ from: await stateProject(base, { mode: 0o600 }) })],
    ['invalid manifest', async (base) => ({ from: await stateProject(base, { text: '{"schemaVersion": 1}' }) })],
    ['manifest syntax error', async (base) => ({ from: await stateProject(base, { text: '{' }) })],
    [
        'manifest not UTF-8',
        async (base) => ({ from: await stateProject(base, { text: Buffer.from([0x7b, 0xff, 0x7d]) }) }),
    ],
    [
        'manifest with BOM',
        async (base) => ({
            from: await stateProject(base, { text: `﻿${contracts.serializeManifestV1(manifestValue(), 'json')}` }),
        }),
    ],
    ['lock missing', async (base) => ({ from: await stateProject(base, { lock: false }) })],
    [
        'lock stale',
        async (base) => ({
            from: await stateProject(base, { manifest: manifestValue({ dependencies: { '@example/a': '^1.1.0' } }) }),
        }),
    ],
    [
        'lock noncanonical',
        async (base) => {
            const root = await stateProject(base);
            await fs.appendFile(join(root, 'erden.lock'), '\n');
            return { from: root };
        },
    ],
    [
        'lock mode 0600',
        async (base) => {
            const root = await stateProject(base);
            await fs.chmod(join(root, 'erden.lock'), 0o600);
            return { from: root };
        },
    ],
    [
        'active transaction marker',
        async (base) => {
            const root = await stateProject(base);
            await fs.writeFile(join(root, '.erden.dependencies.transaction.json'), '{}');
            return { from: root };
        },
    ],
    [
        'transaction residue',
        async (base) => {
            const root = await stateProject(base);
            await fs.writeFile(join(root, `.erden.dependencies.lock.backup-${TOKEN}`), 'x');
            return { from: root };
        },
    ],
    [
        'marker backup residue',
        async (base) => {
            const root = await stateProject(base);
            await fs.writeFile(join(root, `.erden.dependencies.marker.backup-${TOKEN}`), 'x');
            return { from: root };
        },
    ],
    [
        'noncanonical residue',
        async (base) => {
            const root = await stateProject(base);
            await fs.writeFile(join(root, '.erden.dependencies.old'), 'x');
            return { from: root };
        },
    ],
    [
        'symlinked project root',
        async (base) => {
            const root = await stateProject(base);
            await fs.symlink(root, join(base, 'link'));
            return { from: join(base, 'link') };
        },
    ],
    [
        'symlinked manifest',
        async (base) => {
            const root = await stateProject(base);
            await fs.rename(join(root, 'erden.config.json'), join(base, 'real.json'));
            await fs.symlink(join(base, 'real.json'), join(root, 'erden.config.json'));
            return { from: root };
        },
    ],
    [
        'invalid toolchain',
        async (base) => ({
            from: await stateProject(base),
            toolchain: { ...TOOLCHAIN, validator: { version: 'x', sha256: 'y' } },
        }),
    ],
    ['empty explicit path', async (base) => ({ from: await stateProject(base), explicitPath: '' })],
].map(([name, setup]) => ({ name, setup }));

async function tsStateCase(input) {
    const result = await run(
        stateService.inspect({
            ...(input.from === undefined ? {} : { from: input.from }),
            ...(input.explicitPath === undefined ? {} : { explicitPath: input.explicitPath }),
            toolchain: input.toolchain,
        }),
    );
    if (!result.ok) {
        return result;
    }
    const inspection = result.ok;
    return {
        ok: {
            filePath: inspection.project.filePath,
            projectRoot: inspection.project.projectRoot,
            canonicalIri: inspection.project.manifest.canonicalIri,
            alias: inspection.project.manifest.alias,
            manifestBytes: Buffer.from(inspection.manifestBytes).toString('utf8'),
            lockStatus: inspection.lockInspection.status,
            reasons: [...inspection.lockInspection.reasons],
        },
    };
}

// Store maintenance cases: `erden store status` and `erden store prune` over a store with real registered projects.
// Each case is built twice at the same path, once per implementation.
async function maintenanceStore(base, { projects = 1 } = {}) {
    const storeRoot = join(base, 'store');
    const packages = encodedPackages();
    const lock = lockFor(packages);
    for (const encoded of [packages.b, packages.a]) {
        const expected = lock.packages.find((node) => node.archiveSha256 === encoded.archiveSha256);
        await must(service.put({ storeRoot, expected, toolchain: lock.toolchain, archive: encoded.archiveBytes }));
    }
    const roots = [];
    for (let index = 0; index < projects; index += 1) {
        const projectBase = join(base, `p${index}`);
        const projectRoot = await stateProject(projectBase);
        const manifestPath = join(projectRoot, 'erden.config.json');
        await must(
            service.refreshProjectReference({
                storeRoot,
                projectRoot,
                manifestPath,
                manifestSha256: createHash('sha256')
                    .update(await fs.readFile(manifestPath))
                    .digest('hex'),
                lock,
            }),
        );
        roots.push(projectRoot);
    }
    return { storeRoot, roots, packages, lock };
}

const maintenanceCases = [
    ['missing store', async (base) => ({ storeRoot: join(base, 'nothing') })],
    ['current project', async (base) => ({ storeRoot: (await maintenanceStore(base)).storeRoot })],
    [
        'lock deleted',
        async (base) => {
            const store = await maintenanceStore(base);
            await fs.rm(join(store.roots[0], 'erden.lock'));
            return { storeRoot: store.storeRoot };
        },
    ],
    [
        'manifest changed',
        async (base) => {
            const store = await maintenanceStore(base);
            const path = join(store.roots[0], 'erden.config.json');
            await fs.writeFile(path, contracts.serializeManifestV1(manifestValue({ title: 'Changed' }), 'json'));
            return { storeRoot: store.storeRoot };
        },
    ],
    [
        'lock stale',
        async (base) => {
            const store = await maintenanceStore(base);
            const path = join(store.roots[0], 'erden.config.json');
            await fs.writeFile(
                path,
                contracts.serializeManifestV1(manifestValue({ dependencies: { '@example/a': '^1.1.0' } }), 'json'),
            );
            return { storeRoot: store.storeRoot };
        },
    ],
    [
        'project removed',
        async (base) => {
            const store = await maintenanceStore(base);
            await fs.rm(store.roots[0], { recursive: true });
            return { storeRoot: store.storeRoot };
        },
    ],
    [
        'manifest invalid',
        async (base) => {
            const store = await maintenanceStore(base);
            await fs.writeFile(join(store.roots[0], 'erden.config.json'), '{');
            return { storeRoot: store.storeRoot };
        },
    ],
    [
        'transaction in project',
        async (base) => {
            const store = await maintenanceStore(base);
            await fs.writeFile(join(store.roots[0], '.erden.dependencies.transaction.json'), '{}');
            return { storeRoot: store.storeRoot };
        },
    ],
    [
        'one of two projects removed',
        async (base) => {
            const store = await maintenanceStore(base, { projects: 2 });
            await fs.rm(store.roots[1], { recursive: true });
            return { storeRoot: store.storeRoot };
        },
    ],
    [
        'unreferenced object',
        async (base) => {
            const store = await maintenanceStore(base);
            const extra = packageFormat.encodePackage({
                canonicalIri: 'https://example.test/c',
                version: '2.0.0',
                dependencies: [],
                validator: TOOLCHAIN.validator,
                reasoner: TOOLCHAIN.reasoner,
                files: [{ path: 'c.ttl', bytes: '<urn:c> <urn:p> <urn:o> .\n', executable: false }],
            });
            await must(
                service.put({
                    storeRoot: store.storeRoot,
                    expected: {
                        canonicalIri: 'https://example.test/c',
                        version: '2.0.0',
                        archiveSha256: extra.archiveSha256,
                        dependencies: [],
                    },
                    toolchain: TOOLCHAIN,
                    archive: extra.archiveBytes,
                }),
            );
            return { storeRoot: store.storeRoot };
        },
    ],
    [
        'other toolchain',
        async (base) => ({
            storeRoot: (await maintenanceStore(base)).storeRoot,
            toolchain: { ...TOOLCHAIN, reasoner: { version: '2.0.0', sha256: digest('c') } },
        }),
    ],
    [
        'tampered object',
        async (base) => {
            const store = await maintenanceStore(base);
            const object = join(store.storeRoot, 'objects', store.packages.b.archiveSha256);
            await overwrite(join(object, 'package', 'b.ttl'), '<urn:x> <urn:p> <urn:o> .\n');
            return { storeRoot: store.storeRoot };
        },
    ],
].map(([name, setup]) => ({ name, setup }));

async function runMaintenanceCase(item, base, op, dryRun) {
    const sides = [];
    for (const side of ['ts', 'rust']) {
        await removeTree(base);
        await fs.mkdir(base, { recursive: true });
        const prepared = await item.setup(base);
        const toolchain = prepared.toolchain ?? TOOLCHAIN;
        const before = await treeOf(base);
        let result;
        if (side === 'ts') {
            const maintenance = project.makeStoreMaintenanceService(
                stateService,
                contracts.makeCurrentToolchainService(() => toolchain),
                project.makeLocalPackageStore(project.makeNodeStoreFileSystemPort({ token: () => TOKEN })),
                { defaultStoreRoot: () => prepared.storeRoot },
            );
            const outcome = await run(op === 'storeStatus' ? maintenance.status() : maintenance.prune({ dryRun }));
            if (outcome.ok) {
                result =
                    op === 'storeStatus'
                        ? {
                              ok: {
                                  json: project.encodeStoreStatusReport(outcome.ok),
                                  text: project.renderStoreStatusReport(outcome.ok),
                              },
                          }
                        : {
                              ok: {
                                  json: project.encodeStorePruneReport(outcome.ok),
                                  text: project.renderStorePruneReport(outcome.ok),
                              },
                          };
            } else {
                result = {
                    error: {
                        ...outcome.error,
                        text: project.renderStoreMaintenanceError({
                            code: outcome.error.code,
                            message: outcome.error.message,
                        }),
                    },
                };
            }
        } else {
            result = runProbe({
                op,
                storeRoot: prepared.storeRoot,
                cwd: base,
                toolchain,
                token: TOKEN,
                nowMs: Date.now(),
                dryRun,
            });
        }
        sides.push({ result, tree: stableTree(before, await treeOf(base)) });
    }
    return sides;
}

// `erden path` cases: a registered project with its closure materialized, then one change.
async function pathProject(base, { install = true } = {}) {
    const store = await maintenanceStore(base);
    const projectRoot = store.roots[0];
    if (install) {
        await must(service.materialize({ storeRoot: store.storeRoot, projectRoot, lock: store.lock }));
    }
    return { ...store, projectRoot };
}

const pathCases = [
    ['alias', async (base) => ({ from: (await pathProject(base)).projectRoot, identifier: '@example/a' })],
    ['direct IRI', async (base) => ({ from: (await pathProject(base)).projectRoot, identifier: A })],
    ['transitive IRI', async (base) => ({ from: (await pathProject(base)).projectRoot, identifier: B })],
    ['unknown alias', async (base) => ({ from: (await pathProject(base)).projectRoot, identifier: '@example/zzz' })],
    [
        'unknown IRI',
        async (base) => ({ from: (await pathProject(base)).projectRoot, identifier: 'https://example.test/zzz' }),
    ],
    [
        'invalid identifier',
        async (base) => ({ from: (await pathProject(base)).projectRoot, identifier: 'not an identifier' }),
    ],
    [
        'from and manifest path',
        async (base) => {
            const store = await pathProject(base);
            return {
                from: store.projectRoot,
                manifestPath: join(store.projectRoot, 'erden.config.json'),
                identifier: A,
            };
        },
    ],
    [
        'manifest path',
        async (base) => ({
            manifestPath: join((await pathProject(base)).projectRoot, 'erden.config.json'),
            identifier: A,
        }),
    ],
    ['cwd discovery', async (base) => ({ cwd: join((await pathProject(base)).projectRoot, 'nested'), identifier: A })],
    [
        'not installed',
        async (base) => ({ from: (await pathProject(base, { install: false })).projectRoot, identifier: A }),
    ],
    [
        'lock missing',
        async (base) => {
            const store = await pathProject(base);
            await fs.rm(join(store.projectRoot, 'erden.lock'));
            return { from: store.projectRoot, identifier: A };
        },
    ],
    [
        'lock stale',
        async (base) => {
            const store = await pathProject(base);
            await fs.writeFile(
                join(store.projectRoot, 'erden.config.json'),
                contracts.serializeManifestV1(manifestValue({ dependencies: { '@example/a': '^1.1.0' } }), 'json'),
            );
            return { from: store.projectRoot, identifier: A };
        },
    ],
    [
        'manifest invalid',
        async (base) => {
            const store = await pathProject(base);
            await fs.writeFile(join(store.projectRoot, 'erden.config.json'), '{');
            return { from: store.projectRoot, identifier: A };
        },
    ],
    [
        'transaction in project',
        async (base) => {
            const store = await pathProject(base);
            await fs.writeFile(join(store.projectRoot, '.erden.dependencies.transaction.json'), '{}');
            return { from: store.projectRoot, identifier: A };
        },
    ],
    [
        'install marker removed',
        async (base) => {
            const store = await pathProject(base);
            const marker = join(store.projectRoot, '.erden', 'install.json');
            await writable(dirname(marker), async () => {
                await fs.rm(marker, { force: true });
            });
            return { from: store.projectRoot, identifier: A };
        },
    ],
    [
        'install directory replaced by a file',
        async (base) => {
            const store = await pathProject(base);
            await fs.chmod(join(store.projectRoot, '.erden'), 0o755);
            await fs.rm(join(store.projectRoot, '.erden'), { recursive: true, force: true });
            await fs.writeFile(join(store.projectRoot, '.erden'), 'x');
            return { from: store.projectRoot, identifier: A };
        },
    ],
].map(([name, setup]) => ({ name, setup }));

async function tsPathCase(input) {
    const paths = project.makeProjectPathService(
        stateService,
        contracts.makeCurrentToolchainService(() => input.toolchain),
        { pathForLayer: service.pathForLayer },
    );
    const outcome = await run(
        paths.path({
            identifier: input.identifier,
            ...(input.from === undefined ? {} : { from: input.from }),
            ...(input.manifestPath === undefined ? {} : { manifestPath: input.manifestPath }),
        }),
    );
    if (outcome.ok) {
        return {
            ok: {
                json: project.encodeProjectPathReport(outcome.ok),
                text: project.renderProjectPathReport(outcome.ok),
            },
        };
    }
    return {
        error: {
            ...outcome.error,
            text: project.renderProjectPathError({ code: outcome.error.code, message: outcome.error.message }),
        },
    };
}

// Mutation cases (put, repair, inspectPackage, verifyLockAvailability, materialize, refreshProjectReference): like
// prune, each fixture is built twice at the same path, the TypeScript runs on the first build and the probe on the
// second, and both the result and the resulting tree are compared. Even the read-side operations reclaim stale object
// stages, so they run the same way. `interrupt` first runs the TypeScript with injected filesystem failures (fresh per
// build) to leave real transaction residue that the compared run then meets.
function mutationService(overrides = {}) {
    return project.makeLocalPackageStore(
        project.makeNodeStoreFileSystemPort({ token: () => TOKEN, ...overrides }, { token: () => TOKEN }),
    );
}
function failingRenames(...failAt) {
    let calls = 0;
    return async (...args) => {
        calls += 1;
        if (failAt.includes(calls)) {
            throw Object.assign(new Error('injected rename failure'), { code: 'EIO' });
        }
        return await fs.rename(...args);
    };
}
function fixtureOf(base) {
    const storeRoot = join(base, 'store');
    const packages = encodedPackages();
    return {
        storeRoot,
        objects: join(storeRoot, 'objects'),
        a: join(storeRoot, 'objects', packages.a.archiveSha256),
        b: join(storeRoot, 'objects', packages.b.archiveSha256),
        aSha: packages.a.archiveSha256,
        bSha: packages.b.archiveSha256,
        lock: lockFor(packages),
        packages,
    };
}
function nodeOf(store, sha) {
    return store.lock.packages.find((node) => node.archiveSha256 === sha);
}
function putInput(store, which, extra = {}) {
    const encoded = store.packages[which];
    return {
        storeRoot: store.storeRoot,
        expected: nodeOf(store, encoded.archiveSha256),
        toolchain: store.lock.toolchain,
        archive: encoded.archiveBytes,
        ...extra,
    };
}
function hoursAgo() {
    return new Date(Date.now() - 6 * 60 * 60 * 1000);
}
async function stageResidue(objects, name, { stale = false, file = true } = {}) {
    const path = join(objects, name);
    await fs.mkdir(path);
    if (file) {
        await fs.writeFile(join(path, 'archive.erdenpkg'), 'partial', { mode: 0o600 });
    }
    if (stale) {
        if (file) {
            await fs.utimes(join(path, 'archive.erdenpkg'), hoursAgo(), hoursAgo());
        }
        await fs.utimes(path, hoursAgo(), hoursAgo());
    }
    return path;
}
function tsMutation(store, op, input) {
    if (op === 'put' || op === 'repair') {
        const { archivePath, ...rest } = input;
        const archive = archivePath === undefined ? rest.archive : createReadStream(archivePath);
        return op === 'put' ? store.put({ ...rest, archive }) : store.repair({ ...rest, archive });
    }
    if (op === 'inspectPackage') {
        return store.inspect(input);
    }
    if (op === 'verifyLockAvailability') {
        return store.verifyLockAvailability(input);
    }
    if (op === 'materialize') {
        return store.materialize(input);
    }
    return store.refreshProjectReference(input);
}
function probeRequest(op, input) {
    const { archive, ...rest } = input;
    const request = { op, token: TOKEN, ...JSON.parse(JSON.stringify(rest)) };
    if (archive instanceof Uint8Array && input.archivePath === undefined) {
        request.archiveHex = Buffer.from(archive).toString('hex');
    }
    return request;
}
async function tamper(store) {
    await overwrite(join(store.a, 'package', 'ontology', 'a.ttl'), '<urn:x> <urn:p> <urn:o> .\n');
}

const putCases = [
    ['put into a missing store', async (base) => putInput(fixtureOf(base), 'a')],
    ['put an existing object', async (base) => putInput(await buildStore(base), 'a')],
    [
        'put a removed object',
        async (base) => {
            const store = await buildStore(base);
            await removeTree(store.b);
            return putInput(store, 'b');
        },
    ],
    [
        'put streamed from a file',
        async (base) => {
            const store = fixtureOf(base);
            const archivePath = join(base, 'a.erdenpkg');
            await fs.writeFile(archivePath, store.packages.a.archiveBytes);
            return putInput(store, 'a', { archivePath });
        },
    ],
    [
        'put with a mismatched existing identity',
        async (base) => {
            const store = await buildStore(base);
            const input = putInput(store, 'b');
            return { ...input, expected: { ...input.expected, version: '1.0.1' } };
        },
    ],
    [
        'put with the wrong archive bytes',
        async (base) => {
            const store = fixtureOf(base);
            return { ...putInput(store, 'a'), archive: store.packages.b.archiveBytes };
        },
    ],
    [
        'put with a corrupt archive',
        async (base) => {
            const store = fixtureOf(base);
            const bytes = Uint8Array.from(store.packages.a.archiveBytes);
            bytes[Math.floor(bytes.length / 2)] ^= 0xff;
            return { ...putInput(store, 'a'), archive: bytes };
        },
    ],
    [
        'put with a truncated archive',
        async (base) => {
            const store = fixtureOf(base);
            return { ...putInput(store, 'a'), archive: store.packages.a.archiveBytes.slice(0, 40) };
        },
    ],
    [
        'put with a different locked dependency',
        async (base) => {
            const store = fixtureOf(base);
            const input = putInput(store, 'a');
            return { ...input, expected: { ...input.expected, dependencies: [] } };
        },
    ],
    [
        'put with a different toolchain',
        async (base) => {
            const store = fixtureOf(base);
            return {
                ...putInput(store, 'a'),
                toolchain: { ...TOOLCHAIN, reasoner: { version: '2.0.0', sha256: digest('b') } },
            };
        },
    ],
    [
        'put with a malformed digest',
        async (base) => {
            const input = putInput(fixtureOf(base), 'a');
            return { ...input, expected: { ...input.expected, archiveSha256: 'A'.repeat(64) } };
        },
    ],
    ['put with a relative store root', async (base) => ({ ...putInput(fixtureOf(base), 'a'), storeRoot: 'store' })],
    [
        'put with a fresh stage',
        async (base) => {
            const store = await buildStore(base);
            await removeTree(store.b);
            await stageResidue(store.objects, `.${store.bSha}.stage-0123456789abcdef-othr`);
            return putInput(store, 'b');
        },
    ],
    [
        'put with a stale stage',
        async (base) => {
            const store = await buildStore(base);
            await removeTree(store.b);
            await stageResidue(store.objects, `.${store.bSha}.stage-0123456789abcdef-othr`, { stale: true });
            return putInput(store, 'b');
        },
    ],
    [
        'put with a symlinked stage',
        async (base) => {
            const store = await buildStore(base);
            await removeTree(store.b);
            await fs.symlink('/var/empty', join(store.objects, `.${store.bSha}.stage-0123456789abcdef-othr`));
            return putInput(store, 'b');
        },
    ],
    [
        'put with a noncanonical stage name',
        async (base) => {
            const store = await buildStore(base);
            await removeTree(store.b);
            await stageResidue(store.objects, `.${store.bSha}.STAGE-0123456789abcdef-othr`);
            return putInput(store, 'b');
        },
    ],
    [
        'put with a quarantined backup',
        async (base) => {
            const store = await buildStore(base);
            await writable(store.objects, async () => {
                await fs.rename(store.b, join(store.objects, `.${store.bSha}.backup-0123456789abcdef-othr`));
            });
            return putInput(store, 'b');
        },
    ],
    [
        'put over a tampered object',
        async (base) => {
            const store = await buildStore(base);
            await tamper(store);
            return putInput(store, 'a');
        },
    ],
    [
        'put with a portable object collision',
        async (base) => {
            const store = await buildStore(base);
            await removeTree(store.b);
            await fs.mkdir(join(store.objects, store.bSha.toUpperCase()));
            return putInput(store, 'b');
        },
    ],
    [
        'put during an administration stage',
        async (base) => {
            const store = await buildStore(base);
            await fs.writeFile(join(store.storeRoot, `.erden.store-admin.stage-${TOKEN}.json`), '{}');
            return putInput(store, 'a');
        },
    ],
    [
        'put with an unknown store entry',
        async (base) => {
            const store = await buildStore(base);
            await fs.writeFile(join(store.storeRoot, 'notes.txt'), 'x');
            return putInput(store, 'a');
        },
    ],
    [
        'put into a shared store root',
        async (base) => {
            const store = fixtureOf(base);
            await fs.mkdir(store.storeRoot, { mode: 0o755 });
            await fs.chmod(store.storeRoot, 0o755);
            return putInput(store, 'a');
        },
    ],
    [
        'put with a symlinked objects directory',
        async (base) => {
            const store = fixtureOf(base);
            await fs.mkdir(store.storeRoot, { mode: 0o700 });
            await fs.mkdir(join(base, 'elsewhere'), { mode: 0o700 });
            await fs.symlink(join(base, 'elsewhere'), store.objects);
            return putInput(store, 'a');
        },
    ],
    {
        name: 'put after a failed publication left residue',
        interrupt: () => ({ rename: failingRenames(1), rm: failingRm(1) }),
        setup: async (base) => putInput(fixtureOf(base), 'a'),
    },
    {
        name: 'put after a failed publication was rolled back',
        interrupt: () => ({ rename: failingRenames(1) }),
        setup: async (base) => putInput(fixtureOf(base), 'a'),
    },
]
    .map((item) => (Array.isArray(item) ? { name: item[0], setup: item[1] } : item))
    .map((item) => ({ op: 'put', ...item }));

const repairCases = [
    [
        'repair a tampered object',
        async (base) => {
            const store = await buildStore(base);
            await tamper(store);
            return putInput(store, 'a');
        },
    ],
    ['repair a healthy object', async (base) => putInput(await buildStore(base), 'a')],
    [
        'repair a healthy object with another identity',
        async (base) => {
            const input = putInput(await buildStore(base), 'b');
            return { ...input, expected: { ...input.expected, version: '1.0.1' } };
        },
    ],
    [
        'repair a missing object',
        async (base) => {
            const store = await buildStore(base);
            await removeTree(store.b);
            return putInput(store, 'b');
        },
    ],
    ['repair in a missing store', async (base) => putInput(fixtureOf(base), 'a')],
    [
        'repair with the wrong archive bytes',
        async (base) => {
            const store = await buildStore(base);
            await tamper(store);
            return { ...putInput(store, 'a'), archive: store.packages.b.archiveBytes };
        },
    ],
    [
        'repair with a corrupt archive',
        async (base) => {
            const store = await buildStore(base);
            await tamper(store);
            return { ...putInput(store, 'a'), archive: store.packages.a.archiveBytes.slice(0, 64) };
        },
    ],
    [
        'repair an object with a foreign file',
        async (base) => {
            const store = await buildStore(base);
            await writable(store.b, async () => {
                await fs.writeFile(join(store.b, 'foreign'), 'x');
            });
            return putInput(store, 'b');
        },
    ],
    [
        'repair an object with a wrong mode',
        async (base) => {
            const store = await buildStore(base);
            await fs.chmod(join(store.b, 'object.json'), 0o644);
            return putInput(store, 'b');
        },
    ],
    [
        'repair an object that is a file',
        async (base) => {
            const store = await buildStore(base);
            await removeTree(store.b);
            await writable(store.objects, async () => {
                await fs.writeFile(store.b, 'x');
            });
            return putInput(store, 'b');
        },
    ],
    [
        'repair an object that is a symlink',
        async (base) => {
            const store = await buildStore(base);
            await removeTree(store.b);
            await fs.symlink('/var/empty', store.b);
            return putInput(store, 'b');
        },
    ],
    [
        'repair with a fresh stage',
        async (base) => {
            const store = await buildStore(base);
            await tamper(store);
            await stageResidue(store.objects, `.${store.aSha}.stage-0123456789abcdef-othr`);
            return putInput(store, 'a');
        },
    ],
    [
        'repair with a stale stage',
        async (base) => {
            const store = await buildStore(base);
            await tamper(store);
            await stageResidue(store.objects, `.${store.aSha}.stage-0123456789abcdef-othr`, { stale: true });
            return putInput(store, 'a');
        },
    ],
    [
        'repair with a quarantined backup',
        async (base) => {
            const store = await buildStore(base);
            await tamper(store);
            await stageResidue(store.objects, `.${store.aSha}.backup-0123456789abcdef-othr`, { file: false });
            return putInput(store, 'a');
        },
    ],
    [
        'repair with a shared store root',
        async (base) => {
            const store = await buildStore(base);
            await tamper(store);
            await fs.chmod(store.storeRoot, 0o755);
            return putInput(store, 'a');
        },
    ],
    [
        'repair during an administration stage',
        async (base) => {
            const store = await buildStore(base);
            await tamper(store);
            await fs.writeFile(join(store.storeRoot, `.erden.store-admin.stage-${TOKEN}.json`), '{}');
            return putInput(store, 'a');
        },
    ],
    {
        name: 'repair after a failed publication restored the backup',
        interrupt: () => ({ rename: failingRenames(2) }),
        setup: async (base) => {
            const store = await buildStore(base);
            await tamper(store);
            return putInput(store, 'a');
        },
    },
    {
        name: 'repair after a failed restore left residue',
        interrupt: () => ({ rename: failingRenames(2, 3), rm: failingRm(1) }),
        setup: async (base) => {
            const store = await buildStore(base);
            await tamper(store);
            return putInput(store, 'a');
        },
    },
    {
        name: 'repair after a failed quarantine',
        interrupt: () => ({ rename: failingRenames(1) }),
        setup: async (base) => {
            const store = await buildStore(base);
            await tamper(store);
            return putInput(store, 'a');
        },
    },
]
    .map((item) => (Array.isArray(item) ? { name: item[0], setup: item[1] } : item))
    .map((item) => ({ op: 'repair', ...item }));

function inspectInput(store, sha) {
    return { storeRoot: store.storeRoot, archiveSha256: sha };
}
const inspectPackageCases = [
    [
        'inspect an available object',
        async (base) => {
            const store = await buildStore(base);
            return inspectInput(store, store.aSha);
        },
    ],
    ['inspect in a missing store', async (base) => inspectInput(fixtureOf(base), digest('e'))],
    [
        'inspect without an objects directory',
        async (base) => {
            const store = fixtureOf(base);
            await fs.mkdir(store.storeRoot, { mode: 0o700 });
            return inspectInput(store, store.aSha);
        },
    ],
    ['inspect a missing object', async (base) => inspectInput(await buildStore(base), digest('e'))],
    [
        'inspect a tampered object',
        async (base) => {
            const store = await buildStore(base);
            await tamper(store);
            return inspectInput(store, store.aSha);
        },
    ],
    [
        'inspect a busy object',
        async (base) => {
            const store = await buildStore(base);
            await stageResidue(store.objects, `.${digest('e')}.stage-0123456789abcdef-othr`);
            return inspectInput(store, digest('e'));
        },
    ],
    [
        'inspect reclaims a stale stage',
        async (base) => {
            const store = await buildStore(base);
            await stageResidue(store.objects, `.${digest('e')}.stage-0123456789abcdef-othr`, { stale: true });
            return inspectInput(store, digest('e'));
        },
    ],
    ['inspect with a malformed digest', async (base) => inspectInput(await buildStore(base), 'E'.repeat(64))],
    ['inspect with a relative root', async () => ({ storeRoot: 'store', archiveSha256: digest('e') })],
    [
        'inspect with a shared store root',
        async (base) => {
            const store = await buildStore(base);
            await fs.chmod(store.storeRoot, 0o755);
            return inspectInput(store, store.aSha);
        },
    ],
    [
        'inspect with a portable collision',
        async (base) => {
            const store = await buildStore(base);
            await removeTree(store.b);
            await fs.mkdir(join(store.objects, store.bSha.toUpperCase()));
            return inspectInput(store, store.bSha);
        },
    ],
    [
        'inspect an objects symlink',
        async (base) => {
            const store = fixtureOf(base);
            await fs.mkdir(store.storeRoot, { mode: 0o700 });
            await fs.symlink('/var/empty', store.objects);
            return inspectInput(store, store.aSha);
        },
    ],
].map(([name, setup]) => ({ name, setup, op: 'inspectPackage' }));

function availabilityInput(store) {
    return { storeRoot: store.storeRoot, lock: store.lock };
}
const availabilityCases = [
    ['availability of a full store', async (base) => availabilityInput(await buildStore(base))],
    ['availability in a missing store', async (base) => availabilityInput(fixtureOf(base))],
    [
        'availability with a missing object',
        async (base) => {
            const store = await buildStore(base);
            await removeTree(store.b);
            return availabilityInput(store);
        },
    ],
    [
        'availability with a corrupt and a busy object',
        async (base) => {
            const store = await buildStore(base);
            await tamper(store);
            await removeTree(store.b);
            await stageResidue(store.objects, `.${store.bSha}.stage-0123456789abcdef-othr`);
            return availabilityInput(store);
        },
    ],
    [
        'availability with a relative root',
        async (base) => ({ ...availabilityInput(fixtureOf(base)), storeRoot: 'store' }),
    ],
    [
        'availability with a shared objects directory',
        async (base) => {
            const store = await buildStore(base);
            await fs.chmod(store.objects, 0o755);
            return availabilityInput(store);
        },
    ],
].map(([name, setup]) => ({ name, setup, op: 'verifyLockAvailability' }));

// A second filesystem (tmpfs) for the cross-device copy case, when the host has one.
const crossDevice = await fs.mkdtemp('/dev/shm/erden-store-diff-').catch(() => undefined);
function materializeInput(store, lock = store.lock, projectRoot = store.projects[0].projectRoot) {
    return { storeRoot: store.storeRoot, projectRoot, lock };
}
function renamedLock(store) {
    return lockFor(store.packages, '@example/renamed');
}
async function interruptedBoth(base) {
    // A stale install whose swap failed after the backup move, with every restore failing too: the authenticated
    // stage and backup are left, and `.erden` is absent.
    const store = await buildInstall(base);
    return materializeInput(store, renamedLock(store));
}
async function residueNames(projectRoot) {
    const names = await fs.readdir(projectRoot);
    return {
        stage: names.find((name) => name.startsWith('.erden.stage-')),
        backup: names.find((name) => name.startsWith('.erden.backup-')),
    };
}
async function setInstallDirectoryModes(installRoot, mode) {
    async function walk(path) {
        const stat = await fs.lstat(path);
        if (!stat.isDirectory()) {
            return;
        }
        for (const name of await fs.readdir(path)) {
            await walk(join(path, name));
        }
        await fs.chmod(path, mode);
    }
    await walk(installRoot);
}

const materializeCases = [
    ['materialize a fresh project', async (base) => materializeInput(await buildStore(base))],
    ['materialize a current install', async (base) => materializeInput(await buildInstall(base))],
    [
        'materialize over a stale install',
        async (base) => {
            const store = await buildInstall(base);
            return materializeInput(store, renamedLock(store));
        },
    ],
    [
        'materialize over a read-only legacy install',
        async (base) => {
            const store = await buildInstall(base);
            await setInstallDirectoryModes(store.installRoot, 0o555);
            return materializeInput(store);
        },
    ],
    [
        'materialize from a missing store',
        async (base) => {
            const store = await buildStore(base);
            await removeTree(store.storeRoot);
            return materializeInput(store);
        },
    ],
    [
        'materialize with a corrupt object',
        async (base) => {
            const store = await buildStore(base);
            await tamper(store);
            return materializeInput(store);
        },
    ],
    [
        'materialize with a busy object',
        async (base) => {
            const store = await buildStore(base);
            await removeTree(store.b);
            await stageResidue(store.objects, `.${store.bSha}.stage-0123456789abcdef-othr`);
            return materializeInput(store);
        },
    ],
    [
        'materialize with a missing object',
        async (base) => {
            const store = await buildStore(base);
            await removeTree(store.b);
            return materializeInput(store);
        },
    ],
    [
        'materialize during an administration stage',
        async (base) => {
            const store = await buildStore(base);
            await fs.writeFile(join(store.storeRoot, `.erden.store-admin.stage-${TOKEN}.json`), '{}');
            return materializeInput(store);
        },
    ],
    [
        'materialize into a missing project',
        async (base) => {
            const store = await buildStore(base);
            return materializeInput(store, store.lock, join(base, 'absent'));
        },
    ],
    [
        'materialize with a relative project root',
        async (base) => materializeInput(await buildStore(base), undefined, 'project-0'),
    ],
    [
        'materialize over a tampered install',
        async (base) => {
            const store = await buildInstall(base);
            // Replace the hardlink rather than write through it, so the store object stays intact.
            await writable(store.layerB, async () => {
                await fs.rm(join(store.layerB, 'b.ttl'));
                await fs.writeFile(join(store.layerB, 'b.ttl'), '<urn:x> <urn:p> <urn:o> .\n', { mode: 0o444 });
            });
            return materializeInput(store);
        },
    ],
    [
        'materialize over a symlinked install',
        async (base) => {
            const store = await buildStore(base);
            await fs.symlink('/var/empty', join(store.projects[0].projectRoot, '.erden'));
            return materializeInput(store);
        },
    ],
    [
        'materialize with a portable install collision',
        async (base) => {
            const store = await buildInstall(base);
            await fs.mkdir(join(store.projectRoot, '.ERDEN'));
            return materializeInput(store);
        },
    ],
    [
        'materialize with an empty interrupted stage',
        async (base) => {
            const store = await buildStore(base);
            await fs.mkdir(join(store.projects[0].projectRoot, `.erden.stage-${TOKEN}`));
            return materializeInput(store);
        },
    ],
    [
        'materialize with a noncanonical transaction name',
        async (base) => {
            const store = await buildStore(base);
            await fs.mkdir(join(store.projects[0].projectRoot, `.erden.STAGE-${TOKEN}`));
            return materializeInput(store);
        },
    ],
    [
        'materialize with two interrupted stages',
        async (base) => {
            const store = await buildStore(base);
            await fs.mkdir(join(store.projects[0].projectRoot, `.erden.stage-${TOKEN}`));
            await fs.mkdir(join(store.projects[0].projectRoot, '.erden.stage-0123456789abcdef-othr'));
            return materializeInput(store);
        },
    ],
    [
        'materialize with mismatched stage and backup tokens',
        async (base) => {
            const store = await buildStore(base);
            await fs.mkdir(join(store.projects[0].projectRoot, `.erden.stage-${TOKEN}`));
            await fs.mkdir(join(store.projects[0].projectRoot, '.erden.backup-0123456789abcdef-othr'));
            return materializeInput(store);
        },
    ],
    {
        name: 'materialize after a failed publication left residue',
        interrupt: () => ({ rename: failingRenames(1), rm: failingRm(1) }),
        setup: async (base) => materializeInput(await buildStore(base)),
    },
    {
        name: 'materialize after a failed swap was rolled back',
        interrupt: () => ({ rename: failingRenames(2) }),
        setup: interruptedBoth,
    },
    {
        name: 'materialize after a failed swap and restore kept the stage',
        interrupt: () => ({ rename: failingRenames(2, 3) }),
        setup: interruptedBoth,
    },
    {
        name: 'materialize resumes an interrupted stage over its backup',
        interrupt: () => ({ rename: failingRenames(2, 3, 4) }),
        setup: interruptedBoth,
    },
    {
        name: 'materialize restores an interrupted backup',
        interrupt: () => ({ rename: failingRenames(2, 3, 4) }),
        setup: interruptedBoth,
        afterInterrupt: async (input) => {
            const { stage } = await residueNames(input.projectRoot);
            await removeTree(join(input.projectRoot, stage));
        },
    },
    {
        name: 'materialize cleans a backup beside a current install',
        interrupt: () => ({ rename: failingRenames(2, 3, 4) }),
        setup: interruptedBoth,
        afterInterrupt: async (input) => {
            const { stage } = await residueNames(input.projectRoot);
            await fs.rename(join(input.projectRoot, stage), join(input.projectRoot, '.erden'));
        },
    },
    {
        name: 'materialize with a tampered interrupted stage',
        interrupt: () => ({ rename: failingRenames(2, 3, 4) }),
        setup: interruptedBoth,
        afterInterrupt: async (input) => {
            const { stage } = await residueNames(input.projectRoot);
            await overwrite(join(input.projectRoot, stage, 'install.json'), '{}');
        },
    },
].map((item) => (Array.isArray(item) ? { name: item[0], setup: item[1] } : item));
if (crossDevice !== undefined) {
    materializeCases.push({
        name: 'materialize across filesystems copies',
        extraRoot: (base) => join(crossDevice, basename(base)),
        setup: async (base) => {
            const store = await buildStore(base);
            const projectRoot = join(crossDevice, basename(base), 'project');
            await removeTree(dirname(projectRoot));
            await fs.mkdir(projectRoot, { recursive: true });
            return materializeInput(store, store.lock, projectRoot);
        },
    });
}
for (const item of materializeCases) {
    item.op = 'materialize';
}

function failingLink(failAt) {
    let calls = 0;
    return async (...args) => {
        calls += 1;
        if (calls === failAt) {
            throw Object.assign(new Error('injected link failure'), { code: 'EIO' });
        }
        return await fs.link(...args);
    };
}
async function newProject(base, name = 'project-new') {
    const projectRoot = join(base, name);
    await fs.mkdir(projectRoot, { recursive: true });
    const manifestPath = join(projectRoot, 'erden.json');
    await fs.writeFile(manifestPath, '{}\n');
    return { projectRoot, manifestPath };
}
function refreshInput(store, project, extra = {}) {
    return {
        storeRoot: store.storeRoot,
        projectRoot: project.projectRoot,
        manifestPath: project.manifestPath,
        manifestSha256: digest('c'),
        lock: store.lock,
        ...extra,
    };
}
async function registeredStore(base) {
    const store = await buildStore(base);
    return refreshInput(store, store.projects[0], { lock: renamedLock(store) });
}
async function interruptedPrune(base) {
    const store = await buildStore(base);
    await fs.rm(store.projects[0].projectRoot, { recursive: true });
    await run(pruneService({ rm: failingRm(1) }).pruneStore(request(store, [keyOf(store.projects[0])], [])));
    return store;
}

const refreshCases = [
    [
        'register a new project',
        async (base) => {
            const store = await buildStore(base, { registrations: 0 });
            return refreshInput(store, await newProject(base));
        },
    ],
    ['register into a missing store', async (base) => refreshInput(fixtureOf(base), await newProject(base))],
    [
        'refresh an unchanged project',
        async (base) => {
            const store = await buildStore(base);
            return refreshInput(store, store.projects[0]);
        },
    ],
    ['refresh a changed lock', registeredStore],
    [
        'refresh a changed manifest digest',
        async (base) => {
            const store = await buildStore(base);
            return refreshInput(store, store.projects[0], { manifestSha256: digest('d') });
        },
    ],
    [
        'refresh a project through a symlink',
        async (base) => {
            const store = await buildStore(base, { registrations: 0 });
            const project = await newProject(base);
            await fs.symlink(project.projectRoot, join(base, 'alias'));
            return refreshInput(store, {
                projectRoot: join(base, 'alias'),
                manifestPath: join(base, 'alias', 'erden.json'),
            });
        },
    ],
    [
        'refresh a nested manifest',
        async (base) => {
            const store = await buildStore(base, { registrations: 0 });
            const project = await newProject(base);
            await fs.mkdir(join(project.projectRoot, 'sub'));
            await fs.writeFile(join(project.projectRoot, 'sub', 'erden.json'), '{}\n');
            return refreshInput(store, { ...project, manifestPath: join(project.projectRoot, 'sub', 'erden.json') });
        },
    ],
    [
        'refresh a missing manifest',
        async (base) => {
            const store = await buildStore(base, { registrations: 0 });
            const project = await newProject(base);
            return refreshInput(store, { ...project, manifestPath: join(project.projectRoot, 'absent.json') });
        },
    ],
    [
        'refresh with a malformed manifest digest',
        async (base) => {
            const store = await buildStore(base);
            return refreshInput(store, store.projects[0], { manifestSha256: 'C'.repeat(64) });
        },
    ],
    [
        'refresh with a relative manifest path',
        async (base) => {
            const store = await buildStore(base);
            return refreshInput(store, store.projects[0], { manifestPath: 'erden.json' });
        },
    ],
    [
        'refresh with a busy registration index',
        async (base) => {
            const store = await buildStore(base);
            await fs.writeFile(join(store.registrations, `.${digest('3')}.${digest('4')}.stage-${TOKEN}.json`), 'x');
            return refreshInput(store, store.projects[0], { lock: renamedLock(store) });
        },
    ],
    [
        'refresh with a corrupt registration',
        async (base) => {
            const store = await buildStore(base);
            await fs.chmod(await registrationFile(store), 0o644);
            return refreshInput(store, store.projects[0]);
        },
    ],
    [
        'refresh during an interrupted prune',
        async (base) => {
            const store = await interruptedPrune(base);
            return refreshInput(store, await newProject(base));
        },
    ],
    [
        'refresh with a foreign administration stage',
        async (base) => {
            const store = await buildStore(base);
            await fs.writeFile(join(store.storeRoot, `.erden.store-admin.stage-${TOKEN}.json`), '{}');
            return refreshInput(store, store.projects[0]);
        },
    ],
    [
        'refresh with a portable registrations collision',
        async (base) => {
            const store = await buildStore(base);
            await fs.mkdir(join(store.storeRoot, 'REGISTRATIONS'));
            return refreshInput(store, store.projects[0]);
        },
    ],
    [
        'refresh with a shared registrations directory',
        async (base) => {
            const store = await buildStore(base);
            await fs.chmod(store.registrations, 0o755);
            return refreshInput(store, store.projects[0]);
        },
    ],
    {
        name: 'refresh after the registration link failed',
        interrupt: () => ({ link: failingLink(2) }),
        setup: registeredStore,
    },
    {
        name: 'refresh after the administration link failed',
        interrupt: () => ({ link: failingLink(1) }),
        setup: registeredStore,
    },
    {
        name: 'refresh after the stage cleanup failed',
        interrupt: () => ({ rm: failingRm(1) }),
        setup: registeredStore,
    },
    {
        name: 'refresh after the administration stage cleanup failed',
        interrupt: () => ({ rm: failingRm(2) }),
        setup: registeredStore,
    },
    {
        name: 'refresh after the administration marker cleanup failed',
        interrupt: () => ({ rm: failingRm(3) }),
        setup: registeredStore,
    },
    {
        name: 'refresh with a tampered interrupted stage',
        interrupt: () => ({ link: failingLink(2) }),
        setup: registeredStore,
        afterInterrupt: async (input) => {
            const registrations = join(input.storeRoot, 'registrations');
            const stage = (await fs.readdir(registrations)).find((name) => name.includes('.stage-'));
            await fs.chmod(join(registrations, stage), 0o644);
        },
    },
    {
        name: 'refresh with a tampered interrupted destination',
        interrupt: () => ({ rm: failingRm(1) }),
        setup: registeredStore,
        afterInterrupt: async (input) => {
            const registrations = join(input.storeRoot, 'registrations');
            const stage = (await fs.readdir(registrations)).find((name) => name.includes('.stage-'));
            const final = stage.replace(/^\./u, '').replace(/\.stage-[^.]+\.json$/u, '.json');
            await fs.chmod(join(registrations, final), 0o400);
        },
    },
].map((item) => (Array.isArray(item) ? { name: item[0], setup: item[1] } : item));
for (const item of refreshCases) {
    item.op = 'refreshProjectReference';
}

async function runMutationCase(item, base) {
    const sides = [];
    for (const side of ['ts', 'rust']) {
        await removeTree(base);
        await fs.mkdir(base, { recursive: true });
        const input = await item.setup(base);
        let interrupted;
        if (item.interrupt) {
            interrupted = await run(tsMutation(mutationService(item.interrupt()), item.op, input));
            await item.afterInterrupt?.(input);
        }
        const roots = [base, ...(item.extraRoot ? [item.extraRoot(base)] : [])];
        const before = (await Promise.all(roots.map(treeOf))).flat();
        const result =
            side === 'ts'
                ? await run(tsMutation(mutationService(), item.op, input))
                : runProbe(probeRequest(item.op, input));
        const after = (await Promise.all(roots.map(treeOf))).flat();
        sides.push({ result, interrupted, tree: stableTree(before, after) });
    }
    return sides;
}

function mutationSummary(result) {
    if (result.error) {
        return `${result.error.code}: ${result.error.message}`;
    }
    const ok = result.ok;
    return [ok.status, ok.cleanup, ok.strategies && JSON.stringify(ok.strategies)].filter(Boolean).join(' ');
}

// Dependency state write and recovery cases. A crashed TypeScript write (every filesystem call fails from its nth
// link or unlink on, so its rollback cannot run either) leaves the hardlinked residues a real crash leaves; both
// implementations then recover from that state, built afresh for each side.
const realLockOperations = project.makeNodeProjectLockFileSystemPort().operations;

function crashingOperations(mutations, token = TOKEN) {
    let seen = 0;
    let crashed = false;
    const operations = { ...realLockOperations, token: () => token };
    for (const name of [
        'lstat',
        'open',
        'opendir',
        'realpath',
        'link',
        'unlink',
        'chmod',
        'read',
        'write',
        'stat',
        'sync',
    ]) {
        const original = realLockOperations[name];
        operations[name] = async (...args) => {
            if (name === 'link' || name === 'unlink') {
                seen += 1;
                if (seen >= mutations) {
                    crashed = true;
                }
            }
            if (crashed) {
                throw Object.assign(new Error('simulated crash'), { code: 'EIO' });
            }
            return await original(...args);
        };
    }
    return operations;
}

function statePort(operations) {
    return project.makeProjectDependencyStateService({ operations });
}

const NEXT_MANIFEST = manifestValue({ title: 'Next' });

async function tsStateWrite(input, operations = { ...realLockOperations, token: () => input.token }) {
    const states = statePort(operations);
    const inspected = await run(
        stateService.inspect({
            ...(input.from === undefined ? {} : { from: input.from }),
            toolchain: input.toolchain,
        }),
    );
    if (!inspected.ok) {
        return inspected;
    }
    if (input.afterInspect !== undefined) {
        await fs.writeFile(input.afterInspect.path, input.afterInspect.text);
    }
    const written = await run(
        states.write({
            revision: inspected.ok.revision,
            manifest:
                input.manifestText === undefined
                    ? { kind: 'preserve' }
                    : {
                          kind: 'replace',
                          manifest: contracts.parseManifestText({
                              filePath: '/var/empty/erden.config.json',
                              text: input.manifestText,
                          }).manifest,
                      },
            lock: input.lock,
        }),
    );
    if (!written.ok) {
        return written;
    }
    const result = written.ok;
    return {
        ok: {
            status: result.status,
            cleanup: result.cleanup,
            manifest: { ...result.manifest },
            lock: { ...result.lock },
            state: stateSummary(result.state),
        },
    };
}

function stateSummary(inspection) {
    return {
        filePath: inspection.project.filePath,
        projectRoot: inspection.project.projectRoot,
        canonicalIri: inspection.project.manifest.canonicalIri,
        alias: inspection.project.manifest.alias,
        manifestBytes: Buffer.from(inspection.manifestBytes).toString('utf8'),
        lockStatus: inspection.lockInspection.status,
        reasons: [...inspection.lockInspection.reasons],
    };
}

const stateWriteCases = [
    ['write a missing lock', async (base) => ({ from: await stateProject(base, { lock: false }) })],
    ['write hit', async (base) => ({ from: await stateProject(base) })],
    [
        'replace the manifest',
        async (base) => ({
            from: await stateProject(base),
            manifestText: contracts.serializeManifestV1(NEXT_MANIFEST, 'json'),
        }),
    ],
    [
        'replace a toml manifest',
        async (base) => ({
            from: await stateProject(base, { file: 'erden.config.toml', format: 'toml' }),
            manifestText: contracts.serializeManifestV1(NEXT_MANIFEST, 'json'),
        }),
    ],
    [
        'replace with the same manifest',
        async (base) => ({
            from: await stateProject(base, { lock: false }),
            manifestText: contracts.serializeManifestV1(manifestValue(), 'json'),
        }),
    ],
    [
        'retarget the root alias',
        async (base) => ({
            from: await stateProject(base),
            manifestText: contracts.serializeManifestV1(manifestValue({ alias: '@example/other' }), 'json'),
        }),
    ],
    [
        'inconsistent lock',
        async (base) => ({
            from: await stateProject(base, { lock: false }),
            lock: lockFor(encodedPackages(), '@example/other'),
        }),
    ],
    [
        'manifest changed after inspection',
        async (base) => {
            const root = await stateProject(base, { lock: false });
            return {
                from: root,
                afterInspect: {
                    path: join(root, 'erden.config.json'),
                    text: contracts.serializeManifestV1(NEXT_MANIFEST, 'json'),
                },
            };
        },
    ],
    [
        'lock appeared after inspection',
        async (base) => {
            const root = await stateProject(base, { lock: false });
            return { from: root, afterInspect: { path: join(root, 'erden.lock'), text: 'x' } };
        },
    ],
    ['bad token', async (base) => ({ from: await stateProject(base, { lock: false }), token: 'short' })],
].map(([name, setup]) => ({ name, setup }));

async function runStateWriteCase(item, base) {
    const sides = [];
    for (const side of ['ts', 'rust']) {
        await removeTree(base);
        await fs.mkdir(base, { recursive: true });
        const prepared = await item.setup(base);
        const input = { cwd: base, toolchain: TOOLCHAIN, lock: writeTarget(), token: TOKEN, ...prepared };
        const before = await treeOf(base);
        const result = side === 'ts' ? await tsStateWrite(input) : runProbe({ op: 'writeDependencyState', ...input });
        sides.push({ result, tree: stableTree(before, await treeOf(base)) });
    }
    return sides;
}

// Recovery: crash a write after its nth link or unlink, then recover.
const crashScenarios = [
    [
        'replace manifest and lock',
        {
            lock: true,
            manifestText: () => contracts.serializeManifestV1(NEXT_MANIFEST, 'json'),
            lockAlias: '@example/root',
        },
    ],
    ['write a first lock', { lock: false }],
];

async function runRecoveryCase(scenario, mutations, base, recoverInput = {}) {
    const sides = [];
    for (const side of ['ts', 'rust']) {
        await removeTree(base);
        await fs.mkdir(base, { recursive: true });
        const root = await stateProject(base, { lock: scenario.lock });
        const crashed = await tsStateWrite(
            {
                from: root,
                toolchain: TOOLCHAIN,
                lock: writeTarget(),
                token: TOKEN,
                ...(scenario.manifestText === undefined ? {} : { manifestText: scenario.manifestText() }),
            },
            crashingOperations(mutations),
        );
        const before = await treeOf(base);
        const input = { from: root, cwd: base, toolchain: TOOLCHAIN, ...recoverInput };
        let result;
        if (side === 'ts') {
            const recovered = await run(
                stateService.recover({
                    from: input.from,
                    ...(input.projectRoot === undefined ? {} : { projectRoot: input.projectRoot }),
                    toolchain: input.toolchain,
                }),
            );
            result = recovered.ok ? { ok: stateSummary(recovered.ok) } : recovered;
        } else {
            result = runProbe({ op: 'recoverDependencyState', ...input });
        }
        sides.push({ crashed: crashed.error?.code ?? 'ok', result, tree: stableTree(before, await treeOf(base)) });
    }
    return sides;
}

// Project lock writes over a crashed earlier write.
async function runLockCrashCase(mutations, previous, base) {
    const sides = [];
    for (const side of ['ts', 'rust']) {
        await removeTree(base);
        await fs.mkdir(base, { recursive: true });
        const projectRoot = previous
            ? (
                  await lockProject(base, {
                      text: contracts.serializeLockfile(lockFor(encodedPackages(), '@example/old')),
                  })
              ).projectRoot
            : (await lockProjectEmpty(base)).projectRoot;
        const input = {
            projectRoot,
            manifest: LOCK_MANIFEST,
            toolchain: TOOLCHAIN,
            lock: writeTarget(),
            token: OTHER_TOKEN,
        };
        const crashedService = project.makeProjectLockService({ operations: crashingOperations(mutations, TOKEN) });
        const crashed = await run(
            crashedService.write({
                project: { projectRoot, manifest: LOCK_MANIFEST },
                toolchain: TOOLCHAIN,
                lock: input.lock,
            }),
        );
        const before = await treeOf(base);
        let result;
        if (side === 'ts') {
            result = await run(
                lockWriteService({ token: () => OTHER_TOKEN }).write({
                    project: { projectRoot, manifest: LOCK_MANIFEST },
                    toolchain: TOOLCHAIN,
                    lock: input.lock,
                }),
            );
        } else {
            result = runProbe({ op: 'writeProjectLock', ...input });
        }
        sides.push({ crashed: crashed.error?.code ?? 'ok', result, tree: stableTree(before, await treeOf(base)) });
    }
    return sides;
}

// `erden install` cases against a fixture registry that serves both packages; each case is built twice.
function installRegistry() {
    const { a, b } = encodedPackages();
    return {
        registryOrigin: 'https://registry.example',
        aliases: [{ alias: '@example/a', canonicalIri: A }],
        packages: [a, b].map((encoded) => ({
            canonicalIri: encoded.manifest.canonicalIri,
            version: encoded.manifest.version,
            archiveSha256: encoded.archiveSha256,
            manifest: encoded.manifest,
            manifestText: `${JSON.stringify(encoded.manifest, null, 2)}\n`,
            archive: Buffer.from(encoded.archiveBytes).toString('hex'),
        })),
    };
}

async function tsInstall(input) {
    const registry =
        input.registry === null
            ? project.unavailableDependencyRegistry
            : project.makeFixtureDependencyRegistry({
                  registryOrigin: input.registry.registryOrigin,
                  aliases: input.registry.aliases,
                  packages: input.registry.packages.map((entry) => ({
                      canonicalIri: entry.canonicalIri,
                      version: entry.version,
                      archiveSha256: entry.archiveSha256,
                      manifest: entry.manifest,
                      archive: Uint8Array.from(Buffer.from(entry.archive, 'hex')),
                  })),
              });
    const installer = project.makeInstallProjectService(
        statePort({ ...realLockOperations, token: () => input.token }),
        contracts.makeCurrentToolchainService(() => input.toolchain),
        registry,
        project.makeLocalPackageStore(project.makeNodeStoreFileSystemPort({ token: () => input.token })),
        { defaultStoreRoot: () => input.storeRoot, transactionResidue: project.nodeTransactionResidue },
    );
    const exit = await Effect.runPromiseExit(
        installer.install({
            ...(input.from === undefined ? {} : { from: input.from }),
            ...(input.offline ? { offline: true } : {}),
            ...(input.frozenLockfile ? { frozenLockfile: true } : {}),
        }),
    );
    if (Exit.isSuccess(exit)) {
        return {
            ok: {
                json: project.encodeInstallProjectReport(exit.value),
                text: project.renderInstallProjectReport(exit.value),
            },
        };
    }
    const failure = exit.cause.reasons?.find((reason) => reason._tag === 'Fail')?.error;
    if (failure === undefined || typeof failure.code !== 'string') {
        return { error: { code: 'defect', message: String(exit.cause) } };
    }
    return {
        error: {
            code: failure.code,
            message: failure.message,
            text: project.renderInstallProjectError(failure),
            ...tsCauses(failure),
        },
    };
}

function emptyManifest() {
    const { registry: _registry, dependencies: _dependencies, ...rest } = manifestValue();
    return contracts.normalizeManifestV1({ ...rest, dependencies: {} });
}

async function corruptObject(storeRoot, digestValue) {
    const object = join(storeRoot, 'objects', digestValue);
    const files = await treeOf(join(object, 'package'));
    const file = files.find((line) => line.endsWith('.ttl') || / \d+ /u.test(line))?.split(' ')[0];
    await overwrite(join(object, 'package', file), '<urn:x> <urn:p> <urn:o> .\n');
}

const installCasesE2E = [
    ['lock missing, empty store', async (base) => ({ from: await stateProject(base, { lock: false }) })],
    ['lock present, empty store', async (base) => ({ from: await stateProject(base) })],
    [
        'second install reuses everything',
        async (base) => {
            const store = await pathProject(base);
            return { from: store.projectRoot, storeRoot: store.storeRoot };
        },
    ],
    ['offline without a lock', async (base) => ({ from: await stateProject(base, { lock: false }), offline: true })],
    ['offline with an empty store', async (base) => ({ from: await stateProject(base), offline: true })],
    [
        'frozen with a renamed root',
        async (base) => ({
            from: await stateProject(base, { manifest: manifestValue({ alias: '@example/renamed' }) }),
            frozenLockfile: true,
        }),
    ],
    [
        'offline with a renamed root',
        async (base) => ({
            from: await stateProject(base, { manifest: manifestValue({ alias: '@example/renamed' }) }),
            offline: true,
        }),
    ],
    [
        'frozen without a lock',
        async (base) => ({ from: await stateProject(base, { lock: false }), frozenLockfile: true }),
    ],
    [
        'empty dependencies',
        async (base) => ({ from: await stateProject(base, { lock: false, manifest: emptyManifest() }) }),
    ],
    ['unavailable registry', async (base) => ({ from: await stateProject(base, { lock: false }), registry: null })],
    [
        'registry without the alias',
        async (base) => ({
            from: await stateProject(base, { lock: false }),
            registry: { ...installRegistry(), aliases: [] },
        }),
    ],
    [
        'registry without the archive',
        async (base) => ({
            from: await stateProject(base),
            registry: { ...installRegistry(), packages: installRegistry().packages.slice(1) },
        }),
    ],
    [
        'corrupt store object under an installed project',
        async (base) => {
            const store = await pathProject(base);
            await corruptObject(store.storeRoot, store.packages.b.archiveSha256);
            return { from: store.projectRoot, storeRoot: store.storeRoot };
        },
    ],
    [
        'corrupt store object is repaired',
        async (base) => {
            const store = await pathProject(base, { install: false });
            await corruptObject(store.storeRoot, store.packages.b.archiveSha256);
            return { from: store.projectRoot, storeRoot: store.storeRoot };
        },
    ],
    [
        'interrupted dependency transaction is recovered',
        async (base) => {
            const root = await stateProject(base, { lock: false });
            await tsStateWrite(
                { from: root, toolchain: TOOLCHAIN, lock: writeTarget(), token: OTHER_TOKEN },
                crashingOperations(5, OTHER_TOKEN),
            );
            return { from: root };
        },
    ],
    [
        'unrecoverable residue',
        async (base) => {
            const root = await stateProject(base);
            await fs.writeFile(join(root, `.erden.dependencies.lock.stage-${OTHER_TOKEN}`), 'x');
            return { from: root };
        },
    ],
    ['no manifest', async (base) => ({ from: join(base, 'nowhere') })],
    [
        'other toolchain',
        async (base) => ({
            from: await stateProject(base),
            toolchain: { ...TOOLCHAIN, reasoner: { version: '2.0.0', sha256: digest('c') } },
        }),
    ],
].map(([name, setup]) => ({ name, setup }));

async function runInstallE2ECase(item, base) {
    const sides = [];
    for (const side of ['ts', 'rust']) {
        await removeTree(base);
        await fs.mkdir(join(base, 'nowhere'), { recursive: true });
        const prepared = await item.setup(base);
        const input = {
            cwd: base,
            storeRoot: join(base, 'store'),
            toolchain: TOOLCHAIN,
            token: TOKEN,
            registry: installRegistry(),
            ...prepared,
        };
        const before = await treeOf(base);
        const result = side === 'ts' ? await tsInstall(input) : runProbe({ op: 'installProject', ...input });
        sides.push({ result, tree: stableTree(before, await treeOf(base)) });
    }
    return sides;
}

// `erden add`, `erden remove` and `erden update` cases; the "newer" registry also serves 1.1.0 of both packages.
function registryEntry(encoded) {
    return {
        canonicalIri: encoded.manifest.canonicalIri,
        version: encoded.manifest.version,
        archiveSha256: encoded.archiveSha256,
        manifest: encoded.manifest,
        manifestText: `${JSON.stringify(encoded.manifest, null, 2)}\n`,
        archive: Buffer.from(encoded.archiveBytes).toString('hex'),
    };
}

function newerRegistry() {
    const b = packageFormat.encodePackage({
        canonicalIri: B,
        version: '1.1.0',
        dependencies: [],
        validator: TOOLCHAIN.validator,
        reasoner: TOOLCHAIN.reasoner,
        files: [{ path: 'b.ttl', bytes: '<urn:b> <urn:p> <urn:o2> .\n', executable: false }],
    });
    const a = packageFormat.encodePackage({
        canonicalIri: A,
        version: '1.1.0',
        dependencies: [{ requested: '^1.0.0', canonicalIri: B, version: '1.1.0', archiveSha256: b.archiveSha256 }],
        validator: TOOLCHAIN.validator,
        reasoner: TOOLCHAIN.reasoner,
        files: [{ path: 'ontology/a.ttl', bytes: '<urn:a> <urn:p> <urn:o2> .\n', executable: false }],
    });
    const base = installRegistry();
    return { ...base, packages: [...base.packages, registryEntry(a), registryEntry(b)] };
}

async function tsDependencies(input) {
    const registry =
        input.registry === null
            ? project.unavailableDependencyRegistry
            : project.makeFixtureDependencyRegistry({
                  registryOrigin: input.registry.registryOrigin,
                  aliases: input.registry.aliases,
                  packages: input.registry.packages.map((entry) => ({
                      canonicalIri: entry.canonicalIri,
                      version: entry.version,
                      archiveSha256: entry.archiveSha256,
                      manifest: entry.manifest,
                      archive: Uint8Array.from(Buffer.from(entry.archive, 'hex')),
                  })),
              });
    const states = statePort({ ...realLockOperations, token: () => input.token });
    const installer = project.makeInstallCommittedStateService(
        states,
        registry,
        project.makeLocalPackageStore(project.makeNodeStoreFileSystemPort({ token: () => input.token })),
        { defaultStoreRoot: () => input.storeRoot },
    );
    const dependencies = project.makeProjectDependenciesService(
        states,
        contracts.makeCurrentToolchainService(() => input.toolchain),
        project.makeDependencyResolver(registry),
        installer,
    );
    const options = {
        ...(input.identifier === undefined ? {} : { identifier: input.identifier }),
        ...(input.range === undefined ? {} : { range: input.range }),
        ...(input.from === undefined ? {} : { from: input.from }),
    };
    const operation = { addDependency: 'add', removeDependency: 'remove', updateDependencies: 'update' }[input.op];
    const exit = await Effect.runPromiseExit(dependencies[operation](options));
    const update = operation === 'update';
    if (Exit.isSuccess(exit)) {
        return {
            ok: {
                json: update
                    ? project.encodeProjectDependencyUpdateReport(exit.value)
                    : project.encodeProjectDependenciesReport(exit.value),
                text: update
                    ? project.renderProjectDependencyUpdateReport(exit.value)
                    : project.renderProjectDependenciesReport(exit.value),
            },
        };
    }
    const failure = exit.cause.reasons?.find((reason) => reason._tag === 'Fail')?.error;
    if (failure === undefined || typeof failure.code !== 'string') {
        return { error: { code: 'defect', message: String(exit.cause) } };
    }
    return {
        error: {
            code: failure.code,
            message: failure.message,
            text: update
                ? project.renderProjectDependencyUpdateError(failure)
                : project.renderProjectDependenciesError(failure),
            ...tsCauses(failure),
        },
    };
}

function emptyDependencies(overrides = {}) {
    return manifestValue({ dependencies: {}, ...overrides });
}

const dependencyCases = [
    [
        'add: first dependency',
        'addDependency',
        async (base) => ({
            from: await stateProject(base, { lock: false, manifest: emptyDependencies() }),
            identifier: '@example/a',
            range: '^1.0.0',
        }),
    ],
    [
        'add: same range heals',
        'addDependency',
        async (base) => ({ from: await stateProject(base), identifier: '@example/a', range: '^1.0.0' }),
    ],
    [
        'add: new range',
        'addDependency',
        async (base) => ({ from: await stateProject(base), identifier: '@example/a', range: '~1.0.0' }),
    ],
    [
        'add: by canonical IRI',
        'addDependency',
        async (base) => ({
            from: await stateProject(base, { lock: false, manifest: emptyDependencies() }),
            identifier: A,
            range: '^1.0.0',
        }),
    ],
    [
        'add: duplicate canonical',
        'addDependency',
        async (base) => ({ from: await stateProject(base), identifier: A, range: '^1.0.0' }),
    ],
    [
        'add: no registry',
        'addDependency',
        async (base) => ({
            from: await stateProject(base, { lock: false, manifest: emptyManifest() }),
            identifier: '@example/a',
            range: '^1.0.0',
        }),
    ],
    [
        'add: invalid range',
        'addDependency',
        async (base) => ({ from: await stateProject(base), identifier: '@example/a', range: ' ^1.0.0' }),
    ],
    [
        'add: invalid identifier',
        'addDependency',
        async (base) => ({ from: await stateProject(base), identifier: 'example', range: '^1.0.0' }),
    ],
    [
        'add: unknown alias',
        'addDependency',
        async (base) => ({ from: await stateProject(base), identifier: '@example/zzz', range: '^1.0.0' }),
    ],
    [
        'add: unavailable registry',
        'addDependency',
        async (base) => ({
            from: await stateProject(base, { lock: false, manifest: emptyDependencies() }),
            identifier: '@example/a',
            range: '^1.0.0',
            registry: null,
        }),
    ],
    [
        'add: jsonc manifest',
        'addDependency',
        async (base) => ({
            from: await stateProject(base, {
                lock: false,
                file: 'erden.config.jsonc',
                format: 'jsonc',
                manifest: emptyDependencies(),
            }),
            identifier: '@example/a',
            range: '^1.0.0',
        }),
    ],
    [
        'add: yaml manifest',
        'addDependency',
        async (base) => ({
            from: await stateProject(base, {
                lock: false,
                file: 'erden.config.yaml',
                format: 'yaml',
                manifest: emptyDependencies(),
            }),
            identifier: '@example/a',
            range: '^1.0.0',
        }),
    ],
    [
        'add: committed, not installed',
        'addDependency',
        async (base) => ({
            from: await stateProject(base, { lock: false, manifest: emptyDependencies() }),
            identifier: '@example/a',
            range: '^1.0.0',
            registry: {
                ...installRegistry(),
                packages: installRegistry().packages.map((entry) => ({ ...entry, archive: '00' })),
            },
        }),
    ],
    [
        'add: no manifest',
        'addDependency',
        async (base) => ({ from: join(base, 'nowhere'), identifier: '@example/a', range: '^1.0.0' }),
    ],
    [
        'remove: by alias',
        'removeDependency',
        async (base) => ({ from: await stateProject(base), identifier: '@example/a' }),
    ],
    [
        'remove: by canonical IRI',
        'removeDependency',
        async (base) => ({ from: await stateProject(base), identifier: A }),
    ],
    ['remove: transitive IRI', 'removeDependency', async (base) => ({ from: await stateProject(base), identifier: B })],
    [
        'remove: unknown',
        'removeDependency',
        async (base) => ({ from: await stateProject(base), identifier: '@example/zzz' }),
    ],
    [
        'remove: without a lock',
        'removeDependency',
        async (base) => ({ from: await stateProject(base, { lock: false }), identifier: '@example/a' }),
    ],
    [
        'remove: jsonc manifest',
        'removeDependency',
        async (base) => ({
            from: await stateProject(base, { file: 'erden.config.jsonc', format: 'jsonc' }),
            identifier: '@example/a',
        }),
    ],
    [
        'update: full graph',
        'updateDependencies',
        async (base) => ({ from: await stateProject(base), registry: newerRegistry() }),
    ],
    [
        'update: targeted',
        'updateDependencies',
        async (base) => ({ from: await stateProject(base), identifier: '@example/a', registry: newerRegistry() }),
    ],
    ['update: nothing newer heals', 'updateDependencies', async (base) => ({ from: await stateProject(base) })],
    [
        'update: nothing newer, installed',
        'updateDependencies',
        async (base) => {
            const store = await pathProject(base);
            return { from: store.projectRoot, storeRoot: store.storeRoot };
        },
    ],
    [
        'update: without a lock',
        'updateDependencies',
        async (base) => ({ from: await stateProject(base, { lock: false }) }),
    ],
    [
        'update: unknown target',
        'updateDependencies',
        async (base) => ({ from: await stateProject(base), identifier: '@example/zzz' }),
    ],
    [
        'update: unavailable registry',
        'updateDependencies',
        async (base) => ({ from: await stateProject(base), registry: null }),
    ],
].map(([name, op, setup]) => ({ name, op, setup }));

async function runDependencyCase(item, base) {
    const sides = [];
    for (const side of ['ts', 'rust']) {
        await removeTree(base);
        await fs.mkdir(join(base, 'nowhere'), { recursive: true });
        const prepared = await item.setup(base);
        const input = {
            op: item.op,
            cwd: base,
            storeRoot: join(base, 'store'),
            toolchain: TOOLCHAIN,
            token: TOKEN,
            registry: installRegistry(),
            ...prepared,
        };
        const before = await treeOf(base);
        const result = side === 'ts' ? await tsDependencies(input) : runProbe(input);
        sides.push({ result, tree: stableTree(before, await treeOf(base)) });
    }
    return sides;
}

function report(label, expected, actual, summarize) {
    const left = JSON.stringify(sortKeys(expected));
    const right = JSON.stringify(sortKeys(actual));
    if (left === right) {
        console.log(`ok   ${label} -> ${summarize(expected)}`);
    } else {
        failures += 1;
        console.log(`FAIL ${label}\n  ts:   ${left.slice(0, 1500)}\n  rust: ${right.slice(0, 1500)}`);
    }
}

function outcome(result) {
    return result.error ? result.error.code : 'ok';
}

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
    return reduceCauses(JSON.parse(child.stdout));
}

async function removeTree(path) {
    // Store trees are read-only; give the owner write and search access back before removing.
    async function walk(current) {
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
    }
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
    for (const item of pruneCases) {
        if (filter && !item.name.includes(filter)) {
            continue;
        }
        total += 1;
        const base = join(scratch, `case-${total}`);
        const [ts, rust] = await runPruneCase(item, base);
        const left = JSON.stringify(sortKeys(ts.result));
        const right = JSON.stringify(sortKeys(rust.result));
        const treeLeft = ts.tree.join('\n');
        const treeRight = rust.tree.join('\n');
        if (left === right && treeLeft === treeRight) {
            const summary = ts.result.error
                ? `${ts.result.error.code}: ${ts.result.error.message}`
                : `${ts.result.ok.status} registrations=${ts.result.ok.registrations} objects=${ts.result.ok.objects}`;
            console.log(`ok   prune: ${item.name} -> ${summary}`);
        } else {
            failures += 1;
            console.log(`FAIL prune: ${item.name}\n  ts:   ${left.slice(0, 600)}\n  rust: ${right.slice(0, 600)}`);
            if (treeLeft !== treeRight) {
                const onlyTs = ts.tree.filter((line) => !rust.tree.includes(line));
                const onlyRust = rust.tree.filter((line) => !ts.tree.includes(line));
                console.log(
                    `  tree only after ts:   ${onlyTs.join(' | ')}\n  tree only after rust: ${onlyRust.join(' | ')}`,
                );
            }
        }
    }
    for (const item of installCases) {
        if (filter && !item.name.includes(filter)) {
            continue;
        }
        total += 1;
        const base = join(scratch, `case-${total}`);
        await fs.mkdir(base, { recursive: true });
        const input = await item.setup(base);
        const expected = await tsInstallCase(input);
        const actual = rustInstallCase(input);
        const left = JSON.stringify(sortKeys(expected));
        const right = JSON.stringify(sortKeys(actual));
        if (left === right) {
            console.log(
                `ok   install: ${item.name} -> ${expected.inspect.ok?.status ?? outcome(expected.inspect)}, closure ${outcome(expected.closure)}`,
            );
        } else {
            failures += 1;
            for (const key of ['inspect', 'paths', 'closure']) {
                const l = JSON.stringify(sortKeys(expected[key]));
                const r = JSON.stringify(sortKeys(actual[key]));
                if (l !== r) {
                    console.log(
                        `FAIL install: ${item.name} [${key}]\n  ts:   ${l.slice(0, 900)}\n  rust: ${r.slice(0, 900)}`,
                    );
                }
            }
        }
    }
    for (const item of projectLockCases) {
        if (filter && !item.name.includes(filter)) {
            continue;
        }
        total += 1;
        const base = join(scratch, `case-${total}`);
        await fs.mkdir(base, { recursive: true });
        const input = await item.setup(base);
        const expected = await tsProjectLockCase(input);
        const actual = runProbe({ op: 'inspectProjectLock', ...input });
        const left = JSON.stringify(sortKeys(expected));
        const right = JSON.stringify(sortKeys(actual));
        if (left === right) {
            console.log(`ok   lock: ${item.name} -> ${expected.error ? expected.error.code : expected.ok.status}`);
        } else {
            failures += 1;
            console.log(`FAIL lock: ${item.name}\n  ts:   ${left.slice(0, 600)}\n  rust: ${right.slice(0, 600)}`);
        }
    }
    for (const item of lockWriteCases) {
        if (filter && !item.name.includes(filter)) {
            continue;
        }
        total += 1;
        const base = join(scratch, `case-${total}`);
        const [expected, actual] = await runLockWriteCase(item, base);
        const left = JSON.stringify(sortKeys(expected));
        const right = JSON.stringify(sortKeys(actual));
        if (left === right) {
            const summary = expected.result.error
                ? expected.result.error.code
                : `${expected.result.ok.status}/${expected.result.ok.cleanup}`;
            console.log(`ok   lock write: ${item.name} -> ${summary}`);
        } else {
            failures += 1;
            console.log(`FAIL lock write: ${item.name}\n  ts:   ${left.slice(0, 900)}\n  rust: ${right.slice(0, 900)}`);
        }
    }
    for (const item of stateCases) {
        if (filter && !item.name.includes(filter)) {
            continue;
        }
        total += 1;
        const base = join(scratch, `case-${total}`);
        await fs.mkdir(base, { recursive: true });
        const prepared = await item.setup(base);
        const input = { cwd: prepared.cwd ?? base, toolchain: prepared.toolchain ?? TOOLCHAIN, ...prepared };
        const previous = process.cwd();
        process.chdir(input.cwd);
        let expected;
        try {
            expected = await tsStateCase(input);
        } finally {
            process.chdir(previous);
        }
        const actual = runProbe({ op: 'inspectDependencyState', ...input });
        const left = JSON.stringify(sortKeys(expected));
        const right = JSON.stringify(sortKeys(actual));
        if (left === right) {
            console.log(`ok   state: ${item.name} -> ${expected.error ? expected.error.code : expected.ok.lockStatus}`);
        } else {
            failures += 1;
            console.log(`FAIL state: ${item.name}\n  ts:   ${left.slice(0, 900)}\n  rust: ${right.slice(0, 900)}`);
        }
    }
    for (const item of maintenanceCases) {
        for (const [op, dryRun] of [
            ['storeStatus', false],
            ['storePrune', true],
            ['storePrune', false],
        ]) {
            const name = `${item.name} (${op === 'storeStatus' ? 'status' : dryRun ? 'prune --dry-run' : 'prune'})`;
            if (filter && !name.includes(filter)) {
                continue;
            }
            total += 1;
            const base = join(scratch, `case-${total}`);
            const [expected, actual] = await runMaintenanceCase(item, base, op, dryRun);
            const left = JSON.stringify(sortKeys(expected));
            const right = JSON.stringify(sortKeys(actual));
            if (left === right) {
                const summary = expected.result.error
                    ? expected.result.error.code
                    : expected.result.ok.text.split('\n')[0];
                console.log(`ok   store: ${name} -> ${summary}`);
            } else {
                failures += 1;
                console.log(`FAIL store: ${name}\n  ts:   ${left.slice(0, 1500)}\n  rust: ${right.slice(0, 1500)}`);
            }
        }
    }
    for (const item of pathCases) {
        if (filter && !item.name.includes(filter)) {
            continue;
        }
        total += 1;
        const base = join(scratch, `case-${total}`);
        await fs.mkdir(base, { recursive: true });
        const prepared = await item.setup(base);
        const input = { cwd: prepared.cwd ?? base, toolchain: TOOLCHAIN, ...prepared };
        const previous = process.cwd();
        process.chdir(input.cwd);
        let expected;
        try {
            expected = await tsPathCase(input);
        } finally {
            process.chdir(previous);
        }
        const actual = runProbe({ op: 'projectPath', ...input });
        const left = JSON.stringify(sortKeys(expected));
        const right = JSON.stringify(sortKeys(actual));
        if (left === right) {
            console.log(`ok   path: ${item.name} -> ${expected.error ? expected.error.code : 'resolved'}`);
        } else {
            failures += 1;
            console.log(`FAIL path: ${item.name}\n  ts:   ${left.slice(0, 900)}\n  rust: ${right.slice(0, 900)}`);
        }
    }
    for (const item of [
        ...putCases,
        ...repairCases,
        ...inspectPackageCases,
        ...availabilityCases,
        ...materializeCases,
        ...refreshCases,
    ]) {
        if (filter && !item.name.includes(filter)) {
            continue;
        }
        total += 1;
        const base = join(scratch, `case-${total}`);
        const [ts, rust] = await runMutationCase(item, base);
        const left = JSON.stringify(sortKeys(ts.result));
        const right = JSON.stringify(sortKeys(rust.result));
        const treeLeft = ts.tree.join('\n');
        const treeRight = rust.tree.join('\n');
        if (left === right && treeLeft === treeRight) {
            const prefix = ts.interrupted ? `[after ${mutationSummary(ts.interrupted)}] ` : '';
            console.log(`ok   ${item.op}: ${item.name} -> ${prefix}${mutationSummary(ts.result)}`);
        } else {
            failures += 1;
            console.log(`FAIL ${item.op}: ${item.name}\n  ts:   ${left.slice(0, 600)}\n  rust: ${right.slice(0, 600)}`);
            if (treeLeft !== treeRight) {
                const onlyTs = ts.tree.filter((line) => !rust.tree.includes(line));
                const onlyRust = rust.tree.filter((line) => !ts.tree.includes(line));
                console.log(
                    `  tree only after ts:   ${onlyTs.join(' | ')}\n  tree only after rust: ${onlyRust.join(' | ')}`,
                );
            }
        }
    }
    for (const item of stateWriteCases) {
        if (filter && !item.name.includes(filter)) {
            continue;
        }
        total += 1;
        const [expected, actual] = await runStateWriteCase(item, join(scratch, `case-${total}`));
        report(
            `state write: ${item.name}`,
            expected,
            actual,
            (side) =>
                side.result.error?.code ??
                `${side.result.ok.status} manifest=${side.result.ok.manifest.status} lock=${side.result.ok.lock.status}`,
        );
    }
    for (const [name, scenario] of crashScenarios) {
        for (let mutations = 1; mutations <= 9; mutations += 1) {
            const label = `recover: ${name}, crash at mutation ${mutations}`;
            if (filter && !label.includes(filter)) {
                continue;
            }
            total += 1;
            const [expected, actual] = await runRecoveryCase(scenario, mutations, join(scratch, `case-${total}`));
            report(
                label,
                expected,
                actual,
                (side) => `${side.crashed} -> ${side.result.error?.code ?? side.result.ok.lockStatus}`,
            );
        }
    }
    for (const previous of [false, true]) {
        for (let mutations = 1; mutations <= 5; mutations += 1) {
            const label = `lock write after crash: ${previous ? 'replacing a lock' : 'first lock'}, crash at mutation ${mutations}`;
            if (filter && !label.includes(filter)) {
                continue;
            }
            total += 1;
            const [expected, actual] = await runLockCrashCase(mutations, previous, join(scratch, `case-${total}`));
            report(
                label,
                expected,
                actual,
                (side) =>
                    `${side.crashed} -> ${side.result.error?.code ?? `${side.result.ok.status}/${side.result.ok.cleanup}`}`,
            );
        }
    }
    for (const item of installCasesE2E) {
        const label = `install: ${item.name}`;
        if (filter && !label.includes(filter)) {
            continue;
        }
        total += 1;
        const [expected, actual] = await runInstallE2ECase(item, join(scratch, `case-${total}`));
        report(label, expected, actual, (side) => side.result.error?.code ?? side.result.ok.text.split('\n')[2]);
    }
    for (const item of dependencyCases) {
        const label = `dependencies ${item.name}`;
        if (filter && !label.includes(filter)) {
            continue;
        }
        total += 1;
        const [expected, actual] = await runDependencyCase(item, join(scratch, `case-${total}`));
        report(label, expected, actual, (side) => side.result.error?.code ?? side.result.ok.text.split('\n')[0]);
    }
} finally {
    if (!keep) {
        await removeTree(scratch);
        if (crossDevice !== undefined) {
            await removeTree(crossDevice);
        }
    }
}
console.log(`${total - failures}/${total} cases agree`);
process.exit(failures === 0 ? 0 : 1);
