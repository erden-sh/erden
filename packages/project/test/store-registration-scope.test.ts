import { createHash } from 'node:crypto';
import { promises as fs } from 'node:fs';
import type { FileHandle } from 'node:fs/promises';
import { basename, dirname, join, sep } from 'node:path';

import { Effect } from 'effect';
import { afterEach, describe, expect, it } from 'vitest';

import {
    makeCurrentToolchainService,
    makeEmptyLockfile,
    normalizeManifestV1,
    serializeLockfileBytes,
    serializeManifestV1,
    type LockfileV1,
    type LockToolchain,
} from '@erden/contracts';
import { encodePackage } from '@erden/package-format';

import { cleanupTestTempRoot, makeTestTempRoot } from '../../../scripts/lib/test-temp-root.mjs';
import {
    makeDependencyResolver,
    makeFixtureDependencyRegistry,
    makeInstallCommittedStateService,
    makeInstallProjectService,
    makeLocalPackageStore,
    makeNodeProjectDependencyStateFileSystemPort,
    makeNodeStoreFileSystemPort,
    makeProjectDependenciesService,
    makeProjectDependencyStateService,
    makeProjectPathService,
    makeStoreMaintenanceService,
} from '../src/index.js';
import {
    buildStoreProjectReferenceMarker,
    decodeStoreProjectReferenceMarker,
    encodeStoreProjectReferenceMarker,
    registrationIdFor,
    storeProjectReferenceGenerationSha256,
    type StoreProjectReferenceMarker,
} from '../src/store/marker.js';

function digest(character: string): string {
    return character.repeat(64);
}

const TOOLCHAIN: LockToolchain = Object.freeze({
    validator: Object.freeze({ version: '1.0.0', sha256: digest('a') }),
    reasoner: Object.freeze({ version: '1.0.0', sha256: digest('b') }),
});
const PATH_STYLE = process.platform === 'win32' ? ('win32' as const) : ('posix' as const);
const TOKEN = 'unrelatedInFlightStage0001';

const roots: string[] = [];
afterEach(() => {
    for (const root of roots.splice(0)) {
        cleanupTestTempRoot(root);
    }
}, 60_000);

interface Fixture {
    readonly root: string;
    readonly projectRoot: string;
    readonly storeRoot: string;
    readonly registrationsRoot: string;
    readonly lock: LockfileV1;
    readonly manifestBytes: Uint8Array;
}

async function fixture(prefix: string): Promise<Fixture> {
    const root = makeTestTempRoot(prefix);
    roots.push(root);
    const projectRoot = join(root, 'project');
    const manifest = normalizeManifestV1({
        schemaVersion: 1,
        canonicalIri: 'https://example.test/scoped-project',
        alias: '@example/scoped-project',
        ownedIriPrefixes: ['https://example.test/scoped-project#'],
        dependencies: {},
        sources: { ontology: ['ontology.ttl'] },
    });
    const manifestBytes = new TextEncoder().encode(serializeManifestV1(manifest, 'json'));
    const lock = makeEmptyLockfile(manifest, TOOLCHAIN);
    await fs.mkdir(projectRoot, { recursive: true });
    await fs.writeFile(join(projectRoot, 'erden.config.json'), manifestBytes, { mode: 0o644 });
    await fs.writeFile(join(projectRoot, 'erden.lock'), serializeLockfileBytes(lock), { mode: 0o644 });
    await fs.writeFile(join(projectRoot, 'ontology.ttl'), '<urn:s> <urn:p> <urn:o> .\n');
    const storeRoot = join(root, 'store');
    return { root, projectRoot, storeRoot, registrationsRoot: join(storeRoot, 'registrations'), lock, manifestBytes };
}

function refreshInput(
    project: Fixture,
    manifestName = 'erden.config.json',
    manifestSha256 = createHash('sha256').update(project.manifestBytes).digest('hex'),
) {
    return {
        storeRoot: project.storeRoot,
        projectRoot: project.projectRoot,
        manifestPath: join(project.projectRoot, manifestName),
        manifestSha256,
        lock: project.lock,
    };
}

function referenceMarker(
    project: Fixture,
    projectRoot: string,
    manifestName: string,
    previous: StoreProjectReferenceMarker['previous'] = null,
    manifestSha256 = digest('e'),
): StoreProjectReferenceMarker {
    const manifestPath = join(projectRoot, manifestName);
    return buildStoreProjectReferenceMarker({
        registrationId: registrationIdFor(PATH_STYLE, manifestPath),
        pathStyle: PATH_STYLE,
        previous,
        projectRoot,
        manifestPath,
        project: project.lock.root,
        manifestSha256,
        lock: project.lock,
    });
}

/** Writes one registration the way the store publishes it: `<registrationId>.<generation>.json`, read-only. */
async function writeRegistration(
    registrationsRoot: string,
    marker: StoreProjectReferenceMarker,
    name = `${marker.registrationId}.${storeProjectReferenceGenerationSha256(marker)}.json`,
): Promise<string> {
    const path = join(registrationsRoot, name);
    await fs.writeFile(path, encodeStoreProjectReferenceMarker(marker), { flag: 'wx', mode: 0o444 });
    await fs.chmod(path, 0o444);
    return name;
}

/** Other projects' valid registrations, a corrupt generation of the first, and another project's in-flight stage. */
async function writeUnrelated(project: Fixture, count: number) {
    await fs.mkdir(project.registrationsRoot, { recursive: true, mode: 0o700 });
    const names: string[] = [];
    for (let index = 0; index < count; index += 1) {
        names.push(
            await writeRegistration(
                project.registrationsRoot,
                referenceMarker(project, join(project.root, 'unrelated', String(index)), 'erden.config.json'),
            ),
        );
    }
    // A corrupt generation beside a readable one of the same project: the readable one says whose the ID is.
    const corruptId = registrationIdFor(PATH_STYLE, join(project.root, 'unrelated', '0', 'erden.config.json'));
    const corruptName = `${corruptId}.${digest('f')}.json`;
    await fs.writeFile(join(project.registrationsRoot, corruptName), '{}\n', { flag: 'wx', mode: 0o444 });
    await fs.chmod(join(project.registrationsRoot, corruptName), 0o444);
    const staged = referenceMarker(project, join(project.root, 'in-flight'), 'erden.config.json');
    const stageName = await writeRegistration(
        project.registrationsRoot,
        staged,
        `.${staged.registrationId}.${storeProjectReferenceGenerationSha256(staged)}.stage-${TOKEN}.json`,
    );
    return { names, corruptId, corruptName, busyId: staged.registrationId, stageName };
}

/** A store whose opened registration files are recorded. */
function recordingStore(registrationsRoot: string) {
    const opened: string[] = [];
    const base = makeNodeStoreFileSystemPort().operations;
    const store = makeLocalPackageStore(
        makeNodeStoreFileSystemPort({
            open: (async (path: Parameters<typeof fs.open>[0], ...rest: unknown[]) => {
                if (join(String(path), '..') === registrationsRoot) {
                    opened.push(basename(String(path)));
                }
                return await (base.open as (...arguments_: unknown[]) => Promise<unknown>)(path, ...rest);
            }) as typeof fs.open,
        }),
    );
    return { store, opened };
}

function maintenance(project: Fixture) {
    return makeStoreMaintenanceService(
        makeProjectDependencyStateService(makeNodeProjectDependencyStateFileSystemPort()),
        makeCurrentToolchainService(() => TOOLCHAIN),
        makeLocalPackageStore(),
        { defaultStoreRoot: () => project.storeRoot },
    );
}

const INDEX_FILE = 'manifests-v1.jsonl';

/**
 * Whether the store writes its registration index here: only where it can change it through the opened directory
 * (Linux's /proc/self/fd). Elsewhere it reads an index but never writes one, so tests of what the index saves or
 * records run on Linux only; the outcomes are the same everywhere.
 */
const INDEX_WRITTEN = process.platform === 'linux';

function indexPath(project: Fixture): string {
    return join(`${project.storeRoot}.registration-index`, INDEX_FILE);
}

/**
 * The registration index lines: a cache beside the store, never inside it. Each is `[id, pathStyle, manifestPath]`
 * followed by the proof (a file of the ID that decoded, by name and identity); this returns the first three fields.
 */
async function readIndex(project: Fixture): Promise<ReadonlyArray<string>> {
    const text = await fs.readFile(indexPath(project), 'utf8');
    return text
        .split('\n')
        .filter((line) => line.length > 0)
        .map((line) => {
            const entry = JSON.parse(line) as unknown[];
            expect(entry).toHaveLength(10);
            return JSON.stringify(entry.slice(0, 3));
        });
}

/** The first three fields of the index line of a registration ID whose manifest is `manifestPath`. */
function indexLine(manifestPath: string): string {
    return JSON.stringify([registrationIdFor(PATH_STYLE, manifestPath), PATH_STYLE, manifestPath]);
}

async function readMarker(registrationsRoot: string, registrationId: string, generationSha256: string) {
    return decodeStoreProjectReferenceMarker(
        await fs.readFile(join(registrationsRoot, `${registrationId}.${generationSha256}.json`)),
    );
}

describe('per-project registration lookup', () => {
    it.skipIf(!INDEX_WRITTEN)(
        'never opens 1,000 unrelated registrations when it registers or re-checks a project',
        async () => {
            const project = await fixture('erden-store-scope-unrelated-');
            const first = await Effect.runPromise(
                makeLocalPackageStore().refreshProjectReference(refreshInput(project)),
            );
            expect(first.status).toBe('registered');
            const unrelated = await writeUnrelated(project, 1000);
            // Registrations no index-aware CLI wrote (as an earlier release would) are read once, to learn their roots.
            const classifying = recordingStore(project.registrationsRoot);
            expect(
                (await Effect.runPromise(classifying.store.refreshProjectReference(refreshInput(project)))).status,
            ).toBe('hit');
            expect(classifying.opened.length).toBeGreaterThanOrEqual(1001);
            expect(classifying.opened).not.toContain(unrelated.corruptName);
            const { store, opened } = recordingStore(project.registrationsRoot);

            const hit = await Effect.runPromise(store.refreshProjectReference(refreshInput(project)));
            expect(hit).toMatchObject({ status: 'hit', generationSha256: first.generationSha256 });
            const registered = await Effect.runPromise(
                store.refreshProjectReference(refreshInput(project, 'erden.config.json', digest('9'))),
            );
            expect(registered).toMatchObject({ status: 'registered', registrationId: first.registrationId });
            expect(
                await readMarker(project.registrationsRoot, registered.registrationId, registered.generationSha256),
            ).toMatchObject({
                previous: { registrationId: first.registrationId, generationSha256: first.generationSha256 },
            });

            expect(opened.length).toBeGreaterThan(0);
            expect(
                opened.filter((name) => !name.includes(first.registrationId) && name !== unrelated.corruptName),
            ).toEqual([]);
            const unrelatedNames = new Set([...unrelated.names, unrelated.corruptName, unrelated.stageName]);
            expect(opened.filter((name) => unrelatedNames.has(name))).toEqual([]);
        },
        60_000,
    );

    it('ignores an unrelated corrupt registration and in-flight stage, which status reports and prune refuses', async () => {
        const project = await fixture('erden-store-scope-unhealthy-');
        await Effect.runPromise(makeLocalPackageStore().refreshProjectReference(refreshInput(project)));
        const unrelated = await writeUnrelated(project, 3);
        const store = makeLocalPackageStore();

        const hit = await Effect.runPromise(store.refreshProjectReference(refreshInput(project)));
        expect(hit.status).toBe('hit');
        const registered = await Effect.runPromise(
            store.refreshProjectReference(refreshInput(project, 'erden.config.json', digest('9'))),
        );
        expect(registered.status).toBe('registered');

        const index = await Effect.runPromise(store.inspectStoreIndex({ storeRoot: project.storeRoot }));
        expect(index.corruptRegistrationIds).toEqual([unrelated.corruptId]);
        expect(index.busyRegistrationIds).toEqual([unrelated.busyId]);
        const status = await Effect.runPromise(maintenance(project).status());
        expect(status).toMatchObject({
            outcome: 'issues',
            registrations: { corrupt: [unrelated.corruptId], busy: [unrelated.busyId] },
        });
        const before = (await fs.readdir(project.registrationsRoot)).sort();
        const refusal = await Effect.runPromise(maintenance(project).prune({}).pipe(Effect.flip));
        expect(refusal).toMatchObject({ code: 'STORE_MAINTENANCE_PRUNE_BLOCKED' });
        expect((await fs.readdir(project.registrationsRoot)).sort()).toEqual(before);
    });

    it.each(['corrupt', 'stage'] as const)('still refuses its own %s registration as before', async (kind) => {
        const project = await fixture(`erden-store-scope-own-${kind}-`);
        const first = await Effect.runPromise(makeLocalPackageStore().refreshProjectReference(refreshInput(project)));
        const own = referenceMarker(project, project.projectRoot, 'erden.config.json', null, digest('8'));
        if (kind === 'corrupt') {
            const path = join(project.registrationsRoot, `${first.registrationId}.${digest('f')}.json`);
            await fs.writeFile(path, '{}\n', { flag: 'wx', mode: 0o444 });
        } else {
            await writeRegistration(
                project.registrationsRoot,
                own,
                `.${own.registrationId}.${storeProjectReferenceGenerationSha256(own)}.stage-${TOKEN}.json`,
            );
        }
        const failure = await Effect.runPromise(
            makeLocalPackageStore().refreshProjectReference(refreshInput(project)).pipe(Effect.flip),
        );
        expect(failure).toMatchObject({
            code: 'STORE_REFERENCE_INVALID',
            message: 'The store registration index requires repair before refresh',
        });
    });

    it('follows the head registered under another manifest name through the index', async () => {
        const project = await fixture('erden-store-scope-renamed-');
        await fs.copyFile(join(project.projectRoot, 'erden.config.json'), join(project.projectRoot, 'custom.json'));
        const store = makeLocalPackageStore();
        const custom = await Effect.runPromise(store.refreshProjectReference(refreshInput(project, 'custom.json')));
        expect(custom.status).toBe('registered');
        expect(await fs.readdir(project.registrationsRoot)).toEqual([
            `${custom.registrationId}.${custom.generationSha256}.json`,
        ]);
        if (INDEX_WRITTEN) {
            expect(await readIndex(project)).toContain(indexLine(join(project.projectRoot, 'custom.json')));
        }
        await writeUnrelated(project, 2);

        const renamed = await Effect.runPromise(store.refreshProjectReference(refreshInput(project)));
        expect(renamed.status).toBe('registered');
        expect(renamed.registrationId).not.toBe(custom.registrationId);
        expect(
            await readMarker(project.registrationsRoot, renamed.registrationId, renamed.generationSha256),
        ).toMatchObject({
            previous: { registrationId: custom.registrationId, generationSha256: custom.generationSha256 },
        });
        const again = await Effect.runPromise(store.refreshProjectReference(refreshInput(project, 'custom.json')));
        expect(again).toMatchObject({ status: 'registered', registrationId: custom.registrationId });
        expect(await readMarker(project.registrationsRoot, again.registrationId, again.generationSha256)).toMatchObject(
            {
                previous: { registrationId: renamed.registrationId, generationSha256: renamed.generationSha256 },
            },
        );
    });

    it('learns the roots of the registrations of an earlier release, so a renamed manifest keeps one history', async () => {
        const project = await fixture('erden-store-scope-migration-');
        await writeUnrelated(project, 5);
        const legacyDefault = referenceMarker(project, project.projectRoot, 'erden.config.json');
        await writeRegistration(project.registrationsRoot, legacyDefault);
        const legacyCustom = referenceMarker(project, project.projectRoot, 'legacy.yaml', {
            registrationId: legacyDefault.registrationId,
            generationSha256: storeProjectReferenceGenerationSha256(legacyDefault),
        });
        await writeRegistration(project.registrationsRoot, legacyCustom);
        const otherCustom = referenceMarker(project, join(project.root, 'other'), 'other.toml');
        await writeRegistration(project.registrationsRoot, otherCustom);

        const registered = await Effect.runPromise(
            makeLocalPackageStore().refreshProjectReference(refreshInput(project)),
        );
        expect(registered.status).toBe('registered');
        expect(
            await readMarker(project.registrationsRoot, registered.registrationId, registered.generationSha256),
        ).toMatchObject({
            previous: {
                registrationId: legacyCustom.registrationId,
                generationSha256: storeProjectReferenceGenerationSha256(legacyCustom),
            },
        });
        expect((await fs.readdir(project.registrationsRoot)).every((name) => name.endsWith('.json'))).toBe(true);
        if (INDEX_WRITTEN) {
            const index = await readIndex(project);
            expect(index).toContain(indexLine(legacyCustom.manifestPath));
            expect(index).toContain(indexLine(otherCustom.manifestPath));
        }
    });

    it('authenticates a predecessor under another ID and refuses one that belongs to another root', async () => {
        const project = await fixture('erden-store-scope-cross-root-');
        await Effect.runPromise(makeLocalPackageStore().refreshProjectReference(refreshInput(project)));
        const foreign = referenceMarker(project, join(project.root, 'foreign'), 'erden.config.json');
        await writeRegistration(project.registrationsRoot, foreign);
        await writeRegistration(
            project.registrationsRoot,
            referenceMarker(
                project,
                project.projectRoot,
                'erden.config.yaml',
                {
                    registrationId: foreign.registrationId,
                    generationSha256: storeProjectReferenceGenerationSha256(foreign),
                },
                digest('7'),
            ),
        );
        const failure = await Effect.runPromise(
            makeLocalPackageStore().refreshProjectReference(refreshInput(project)).pipe(Effect.flip),
        );
        expect(failure).toMatchObject({
            code: 'STORE_REFERENCE_INVALID',
            message: 'A store registration predecessor belongs to a different project root',
        });
    });

    it('installs, removes and resolves a layer path beside unrelated, corrupt and in-flight registrations', async () => {
        const project = await fixture('erden-store-scope-commands-');
        const registry = 'https://registry.example';
        const packageIri = 'https://example.test/package-a';
        const manifest = normalizeManifestV1({
            schemaVersion: 1,
            canonicalIri: 'https://example.test/scoped-project',
            alias: '@example/scoped-project',
            ownedIriPrefixes: ['https://example.test/scoped-project#'],
            registry,
            dependencies: { '@example/package-a': '^1.0.0' },
            sources: { ontology: ['ontology.ttl'] },
        });
        await fs.writeFile(join(project.projectRoot, 'erden.config.json'), serializeManifestV1(manifest, 'json'));
        await fs.rm(join(project.projectRoot, 'erden.lock'));
        const encoded = encodePackage({
            canonicalIri: packageIri,
            version: '1.0.0',
            dependencies: [],
            validator: TOOLCHAIN.validator,
            reasoner: TOOLCHAIN.reasoner,
            files: [{ path: 'ontology.ttl', bytes: '<urn:a> <urn:p> <urn:o> .\n', executable: false }],
        });
        const dependencies = makeFixtureDependencyRegistry({
            registryOrigin: registry,
            aliases: [{ alias: '@example/package-a', canonicalIri: packageIri }],
            packages: [
                {
                    canonicalIri: packageIri,
                    version: '1.0.0',
                    archiveSha256: encoded.archiveSha256,
                    manifest: encoded.manifest,
                    archive: encoded.archiveBytes,
                },
            ],
        });
        const states = makeProjectDependencyStateService(makeNodeProjectDependencyStateFileSystemPort());
        const toolchains = makeCurrentToolchainService(() => TOOLCHAIN);
        const store = makeLocalPackageStore();
        const runtime = Object.freeze({ defaultStoreRoot: () => project.storeRoot });
        const install = makeInstallProjectService(states, toolchains, dependencies, store, runtime);
        const changes = makeProjectDependenciesService(
            states,
            toolchains,
            makeDependencyResolver(dependencies),
            makeInstallCommittedStateService(states, dependencies, store, runtime),
        );
        const paths = makeProjectPathService(states, toolchains, Object.freeze({ pathForLayer: store.pathForLayer }));

        const first = await Effect.runPromise(install.install({ from: project.projectRoot }));
        expect(first).toMatchObject({ outcome: 'installed', packages: { fetched: [encoded.archiveSha256] } });
        const unrelated = await writeUnrelated(project, 1000);

        const again = await Effect.runPromise(install.install({ from: project.projectRoot, offline: true }));
        expect(again).toMatchObject({
            outcome: first.outcome,
            lock: { status: 'existing' },
            packages: { reused: [encoded.archiveSha256], fetched: [], repaired: [] },
        });
        const layer = await Effect.runPromise(
            paths.path({ identifier: '@example/package-a', from: project.projectRoot }),
        );
        expect(layer).toMatchObject({ outcome: 'resolved', layer: { archiveSha256: encoded.archiveSha256 } });
        const removed = await Effect.runPromise(
            changes.remove({ identifier: '@example/package-a', from: project.projectRoot }),
        );
        expect(removed).toMatchObject({ operation: 'remove', state: { status: 'written' } });

        const status = await Effect.runPromise(maintenance(project).status());
        expect(status).toMatchObject({
            outcome: 'issues',
            registrations: { corrupt: [unrelated.corruptId], busy: [unrelated.busyId] },
        });
        const refusal = await Effect.runPromise(maintenance(project).prune({}).pipe(Effect.flip));
        expect(refusal).toMatchObject({ code: 'STORE_MAINTENANCE_PRUNE_BLOCKED' });
    }, 60_000);
});

/** A second project root beside the fixture's, with the same manifest and lock. */
async function otherProject(project: Fixture, name = 'other'): Promise<Fixture> {
    const projectRoot = join(project.root, name);
    await fs.mkdir(projectRoot, { recursive: true });
    await fs.writeFile(join(projectRoot, 'erden.config.json'), project.manifestBytes, { mode: 0o644 });
    await fs.writeFile(join(projectRoot, 'erden.lock'), serializeLockfileBytes(project.lock), { mode: 0o644 });
    return { ...project, projectRoot };
}

/** A store whose warnings are collected instead of written to stderr. */
function warningStore(warnings: string[] = []) {
    return {
        store: makeLocalPackageStore(makeNodeStoreFileSystemPort({ warn: (line) => warnings.push(line) })),
        warnings,
    };
}

/** A store that cannot name entries through an open directory, as on platforms without /proc/self/fd. */
function unanchoredStore(warnings: string[] = []) {
    const base = makeNodeStoreFileSystemPort().operations;
    return makeLocalPackageStore(
        makeNodeStoreFileSystemPort({
            warn: (line) => warnings.push(line),
            lstat: (async (path: Parameters<typeof fs.lstat>[0], ...rest: unknown[]) => {
                if (String(path).startsWith('/proc/self/fd')) {
                    throw Object.assign(new Error('no such file or directory'), { code: 'ENOENT' });
                }
                return await (base.lstat as (...arguments_: unknown[]) => Promise<unknown>)(path, ...rest);
            }) as typeof fs.lstat,
        }),
    );
}

/** This root's current generations, from every readable registration: never more than one. */
async function currentHeads(storeRoot: string, projectRoot: string): Promise<number> {
    const realRoot = await fs.realpath(projectRoot);
    const registrations = join(storeRoot, 'registrations');
    const own: StoreProjectReferenceMarker[] = [];
    for (const name of await fs.readdir(registrations).catch(() => [])) {
        if (!/^[0-9a-f]{64}\.[0-9a-f]{64}\.json$/u.test(name)) {
            continue;
        }
        try {
            const marker = decodeStoreProjectReferenceMarker(await fs.readFile(join(registrations, name)));
            if (marker.projectRoot === realRoot) {
                own.push(marker);
            }
        } catch {
            /* unreadable: not a generation anyone can build on */
        }
    }
    const predecessors = new Set(
        own.flatMap(({ previous }) =>
            previous === null ? [] : [`${previous.registrationId}.${previous.generationSha256}`],
        ),
    );
    return own.filter(
        (marker) => !predecessors.has(`${marker.registrationId}.${storeProjectReferenceGenerationSha256(marker)}`),
    ).length;
}

/** Operations on an open handle: they pause only on a handle opened on a path in the store or its index. */
const HANDLE_OPERATIONS = new Set(['read', 'write', 'stat', 'sync', 'close']);

/**
 * A store that stops before its `pauseAt`-th call on a path in the store or its index, or on a handle opened on one
 * (so another install can see an empty or partly written stage), until released. Calls on the store's ancestors or
 * the project see nothing another install changes.
 */
function pausingStore(pauseAt: number, storeRoot: string) {
    const base = makeNodeStoreFileSystemPort().operations;
    let calls = 0;
    const handles = new WeakSet<object>();
    const { promise: released, resolve: release } = Promise.withResolvers<undefined>();
    const { promise: paused, resolve: reached } = Promise.withResolvers<undefined>();
    const overrides: Record<string, unknown> = { warn: () => undefined };
    for (const [name, value] of Object.entries(base)) {
        if (typeof value !== 'function' || name === 'token' || name === 'warn') {
            continue;
        }
        const call = value as (...arguments_: unknown[]) => Promise<unknown>;
        overrides[name] = async (...arguments_: unknown[]) => {
            const [target] = arguments_;
            const inStore = HANDLE_OPERATIONS.has(name)
                ? typeof target === 'object' && target !== null && handles.has(target)
                : String(target) === storeRoot ||
                  String(target).startsWith(`${storeRoot}${sep}`) ||
                  String(target).startsWith(`${storeRoot}.`);
            if (!inStore) {
                return await call(...arguments_);
            }
            calls += 1;
            if (calls === pauseAt) {
                reached(undefined);
                await released;
            }
            const result = await call(...arguments_);
            if (name === 'open' && typeof result === 'object' && result !== null) {
                handles.add(result);
            }
            return result;
        };
    }
    return {
        store: makeLocalPackageStore(makeNodeStoreFileSystemPort(overrides)),
        paused,
        release: () => {
            release(undefined);
        },
    };
}

/** Stage and administration files a refresh left behind in the store. */
async function residue(storeRoot: string): Promise<string[]> {
    const names = [
        ...(await fs.readdir(storeRoot)).filter((name) => name.startsWith('.erden.store-admin.')),
        ...(await fs.readdir(join(storeRoot, 'registrations')).catch(() => [])).filter((name) => name.startsWith('.')),
    ];
    return names.sort();
}

async function refreshOutcome(store: ReturnType<typeof makeLocalPackageStore>, input: ReturnType<typeof refreshInput>) {
    const result = await Effect.runPromise(
        Effect.match(store.refreshProjectReference(input), {
            onFailure: (error) => ({ ok: false as const, error }),
            onSuccess: (value) => ({ ok: true as const, value }),
        }),
    );
    if (!result.ok) {
        return { failure: { code: result.error.code, message: result.error.message } };
    }
    const marker = await readMarker(
        join(input.storeRoot, 'registrations'),
        result.value.registrationId,
        result.value.generationSha256,
    );
    return { success: result.value, previous: marker.previous };
}

async function overwrite(path: string, text: string): Promise<void> {
    await fs.chmod(path, 0o644);
    await fs.writeFile(path, text);
    await fs.chmod(path, 0o444);
}

/** Small, seeded and deterministic: the property runs replay exactly. */
function random(seed: number): () => number {
    let state = seed >>> 0;
    return () => {
        state = (state + 0x6d2b79f5) >>> 0;
        let value = Math.imul(state ^ (state >>> 15), 1 | state);
        value = (value + Math.imul(value ^ (value >>> 7), 61 | value)) ^ value;
        return ((value ^ (value >>> 14)) >>> 0) / 4_294_967_296;
    };
}

describe('the registration index changes only how long a lookup takes', () => {
    it.each([1, 2, 3, 4, 5, 6, 7, 8])(
        'gives every refresh the outcome it has without an index, however the index is damaged (seed %i)',
        async (seed) => {
            const project = await fixture(`erden-store-scope-property-${String(seed)}-`);
            const other = await otherProject(project);
            for (const root of [project.projectRoot, other.projectRoot]) {
                await fs.copyFile(join(root, 'erden.config.json'), join(root, 'custom.json'));
            }
            // Linux writes and reads the index; macOS and Windows only read one (here, a copy of Linux's); the oracle
            // has none.
            const indexed = { ...project, storeRoot: join(project.root, 'indexed', 'v1') };
            const readOnly = { ...project, storeRoot: join(project.root, 'read-only', 'v1') };
            const oracle = { ...project, storeRoot: join(project.root, 'oracle', 'v1') };
            for (const directory of ['indexed', 'read-only', 'oracle']) {
                await fs.mkdir(join(project.root, directory), { mode: 0o700 });
            }
            // Each store's warnings are compared too: which unreadable registrations a refresh warns about never
            // depends on the index either.
            const indexedWarnings = warningStore();
            const oracleWarnings = warningStore();
            const readOnlyWarnings: string[] = [];
            const readOnlyStore = unanchoredStore(readOnlyWarnings);
            const stores = [indexed, readOnly, oracle];
            const next = random(seed);
            function pick<A>(values: ReadonlyArray<A>): A {
                return values[Math.floor(next() * values.length)] as A;
            }
            const indexFile = join(`${indexed.storeRoot}.registration-index`, INDEX_FILE);
            async function damage(): Promise<string> {
                const text = await fs.readFile(indexFile, 'utf8').catch(() => null);
                if (text === null) {
                    return 'absent';
                }
                const lines = text.split('\n');
                const kind = pick([
                    'none',
                    'delete-line',
                    'truncate',
                    'corrupt-byte',
                    'swap-lines',
                    'duplicate-line',
                    'forge-line',
                    'stale-proof',
                    'garbage-line',
                    'delete-file',
                ] as const);
                const line = Math.floor(next() * lines.length);
                const other_ = Math.floor(next() * lines.length);
                switch (kind) {
                    case 'none':
                        return kind;
                    case 'delete-line':
                        lines.splice(line, 1);
                        break;
                    case 'truncate':
                        await fs.writeFile(indexFile, text.slice(0, Math.floor(next() * text.length)));
                        return kind;
                    case 'corrupt-byte': {
                        const at = Math.floor(next() * text.length);
                        await fs.writeFile(
                            indexFile,
                            `${text.slice(0, at)}${pick(['0', 'f', '"', '/', 'x'])}${text.slice(at + 1)}`,
                        );
                        return kind;
                    }
                    case 'swap-lines':
                        [lines[line], lines[other_]] = [lines[other_] as string, lines[line] as string];
                        break;
                    case 'duplicate-line':
                        lines.push(lines[line] as string);
                        break;
                    case 'forge-line': {
                        // Every ID's line claiming the manifest of another line's ID, which is not its digest.
                        const parsed = lines.flatMap((value) => {
                            try {
                                const entry = JSON.parse(value) as unknown;
                                return Array.isArray(entry) && entry.length === 10 ? [entry as string[]] : [];
                            } catch {
                                return [];
                            }
                        });
                        for (const [position, entry] of parsed.entries()) {
                            const donor = parsed[(position + 1 + Math.floor(next() * parsed.length)) % parsed.length];
                            if (donor !== undefined) {
                                lines.push(JSON.stringify([entry[0], ...donor.slice(1)]));
                            }
                        }
                        break;
                    }
                    case 'stale-proof': {
                        // A line whose proof no longer matches its file (another ctime): the ID's files are read.
                        try {
                            const entry = JSON.parse(lines[line] ?? '') as unknown;
                            if (Array.isArray(entry) && entry.length === 10) {
                                lines[line] = JSON.stringify([...(entry as unknown[]).slice(0, 9), '1']);
                            }
                        } catch {
                            /* not a line: nothing to change */
                        }
                        break;
                    }
                    case 'garbage-line':
                        lines.splice(line, 0, pick(['{', '[]', '["a","b","c"]', 'x'.repeat(200), '\u0000']));
                        break;
                    case 'delete-file':
                        await fs.rm(indexFile);
                        return kind;
                }
                await fs.writeFile(indexFile, lines.join('\n'));
                return kind;
            }
            const damaged = { registrations: false };
            /**
             * Now and then, the same change to a registration of either project in every store: corrupted, copied under
             * an upper-case name (a portable-name collision), or both.
             */
            async function corruptRegistration(): Promise<string> {
                const finals = (await fs.readdir(join(oracle.storeRoot, 'registrations')).catch(() => []))
                    .filter((name) => /^[0-9a-f]/u.test(name))
                    .sort();
                if (finals.length === 0 || next() >= 0.15) {
                    return '';
                }
                const name = pick(finals);
                const change = pick(['corrupt', 'case-copy', 'corrupt-and-case-copy'] as const);
                const copy = `${name.slice(0, 64).toUpperCase()}${name.slice(64)}`;
                for (const fixture_ of stores) {
                    const registrations = join(fixture_.storeRoot, 'registrations');
                    if (change !== 'corrupt') {
                        // A case-insensitive file system has no room for the copy: then nothing is copied anywhere.
                        const copied = await fs
                            .copyFile(join(registrations, name), join(registrations, copy), fs.constants.COPYFILE_EXCL)
                            .then(() => true)
                            .catch(() => false);
                        if (!copied && fixture_ === stores[0]) {
                            break;
                        }
                    }
                    if (change !== 'case-copy') {
                        await overwrite(join(registrations, name), '{}\n');
                    }
                }
                damaged.registrations = true;
                return ` and ${change} of ${name}`;
            }
            const readOnlyIndex = `${readOnly.storeRoot}.registration-index`;
            for (let step = 0; step < 40; step += 1) {
                const target = pick([project, other]);
                const manifest = pick(['erden.config.json', 'custom.json']);
                const manifestSha256 = digest(pick(['1', '2', '3']));
                const kind = `${await damage()}${await corruptRegistration()}`;
                await fs.rm(`${oracle.storeRoot}.registration-index`, { recursive: true, force: true });
                await fs.rm(readOnlyIndex, { recursive: true, force: true });
                if ((await lstatOrNull(indexFile)) !== null) {
                    await fs.mkdir(readOnlyIndex, { mode: 0o700 });
                    await fs.copyFile(indexFile, join(readOnlyIndex, INDEX_FILE));
                    await fs.chmod(join(readOnlyIndex, INDEX_FILE), 0o600);
                }
                for (const warnings of [indexedWarnings.warnings, oracleWarnings.warnings, readOnlyWarnings]) {
                    warnings.splice(0);
                }
                const actual = await refreshOutcome(
                    indexedWarnings.store,
                    refreshInput({ ...target, storeRoot: indexed.storeRoot }, manifest, manifestSha256),
                );
                const readOnlyActual = await refreshOutcome(
                    readOnlyStore,
                    refreshInput({ ...target, storeRoot: readOnly.storeRoot }, manifest, manifestSha256),
                );
                const expected = await refreshOutcome(
                    oracleWarnings.store,
                    refreshInput({ ...target, storeRoot: oracle.storeRoot }, manifest, manifestSha256),
                );
                expect(actual, `step ${String(step)} after ${kind}`).toEqual(expected);
                expect(readOnlyActual, `step ${String(step)} after ${kind}, read-only index`).toEqual(expected);
                expect(indexedWarnings.warnings, `step ${String(step)} after ${kind}: warnings`).toEqual(
                    oracleWarnings.warnings,
                );
                expect(readOnlyWarnings, `step ${String(step)} after ${kind}: read-only warnings`).toEqual(
                    oracleWarnings.warnings,
                );
                if (!damaged.registrations) {
                    for (const fixture_ of stores) {
                        for (const root of [project.projectRoot, other.projectRoot]) {
                            expect(
                                await currentHeads(fixture_.storeRoot, root),
                                `step ${String(step)}: one current head`,
                            ).toBeLessThanOrEqual(1);
                        }
                    }
                }
            }
            for (const fixture_ of [indexed, readOnly]) {
                expect((await fs.readdir(join(fixture_.storeRoot, 'registrations'))).sort()).toEqual(
                    (await fs.readdir(join(oracle.storeRoot, 'registrations'))).sort(),
                );
            }
        },
        60_000,
    );

    it('keeps one history when the index names another project for its head', async () => {
        const project = await fixture('erden-store-scope-forged-');
        const other = await otherProject(project);
        await fs.copyFile(join(project.projectRoot, 'erden.config.json'), join(project.projectRoot, 'custom.json'));
        const store = makeLocalPackageStore();
        await Effect.runPromise(store.refreshProjectReference(refreshInput(other)));
        const custom = await Effect.runPromise(store.refreshProjectReference(refreshInput(project, 'custom.json')));
        // A line that maps this project's head to the other project: it does not verify, so it is never believed.
        const forged = JSON.stringify([
            custom.registrationId,
            PATH_STYLE,
            join(other.projectRoot, 'erden.config.json'),
        ]);
        // Written by hand: elsewhere than Linux the store reads an index but never writes one, nor its directory.
        await fs.mkdir(dirname(indexPath(project)), { recursive: true });
        await fs.writeFile(indexPath(project), `${forged}\n`);

        const renamed = await Effect.runPromise(store.refreshProjectReference(refreshInput(project)));
        expect(renamed.status).toBe('registered');
        expect(
            await readMarker(project.registrationsRoot, renamed.registrationId, renamed.generationSha256),
        ).toMatchObject({
            previous: { registrationId: custom.registrationId, generationSha256: custom.generationSha256 },
        });
    });

    it('ignores, with a warning, a damaged registration no project can be determined for, with or without the index', async () => {
        const project = await fixture('erden-store-scope-undetermined-');
        const first = await Effect.runPromise(makeLocalPackageStore().refreshProjectReference(refreshInput(project)));
        const unknownId = registrationIdFor(PATH_STYLE, join(project.root, 'never-read', 'custom.json'));
        const name = `${unknownId}.${digest('f')}.json`;
        await fs.writeFile(join(project.registrationsRoot, name), '{}\n', { flag: 'wx', mode: 0o444 });
        for (const index of ['present', 'absent']) {
            if (index === 'absent') {
                await fs.rm(`${project.storeRoot}.registration-index`, { recursive: true, force: true });
            }
            const { store, warnings } = warningStore();
            const hit = await Effect.runPromise(store.refreshProjectReference(refreshInput(project)));
            expect(hit, index).toMatchObject({ status: 'hit', generationSha256: first.generationSha256 });
            expect(warnings, index).toHaveLength(1);
            expect(warnings[0], index).toContain(name);
            expect(warnings[0], index).toContain('erden store status');
        }
        expect(await Effect.runPromise(maintenance(project).status())).toMatchObject({
            outcome: 'issues',
            registrations: { corrupt: [unknownId] },
        });
    });

    it('does not see its own head under another manifest name once it is corrupt, with or without the index', async () => {
        const project = await fixture('erden-store-scope-corrupt-custom-');
        await fs.copyFile(join(project.projectRoot, 'erden.config.json'), join(project.projectRoot, 'custom.json'));
        const outcomes = [];
        for (const index of ['present', 'absent']) {
            const fixture_ = { ...project, storeRoot: join(project.root, index, 'v1') };
            await fs.mkdir(join(project.root, index), { mode: 0o700 });
            const custom = await Effect.runPromise(
                makeLocalPackageStore().refreshProjectReference(refreshInput(fixture_, 'custom.json')),
            );
            const customName = `${custom.registrationId}.${custom.generationSha256}.json`;
            await overwrite(join(fixture_.storeRoot, 'registrations', customName), '{}\n');
            if (index === 'absent') {
                await fs.rm(`${fixture_.storeRoot}.registration-index`, { recursive: true, force: true });
            }
            // Named with --config, the corrupt head's ID is one this invocation computes: refusal, as before.
            const { store, warnings } = warningStore();
            const failure = await Effect.runPromise(
                store.refreshProjectReference(refreshInput(fixture_, 'custom.json')).pipe(Effect.flip),
            );
            expect(failure, index).toMatchObject({ code: 'STORE_REFERENCE_INVALID' });
            // A default-manifest install cannot tell the file is this project's, so it starts a new history.
            const registered = await Effect.runPromise(store.refreshProjectReference(refreshInput(fixture_)));
            expect(registered, index).toMatchObject({ status: 'registered' });
            expect(
                await readMarker(
                    join(fixture_.storeRoot, 'registrations'),
                    registered.registrationId,
                    registered.generationSha256,
                ),
                index,
            ).toMatchObject({ previous: null });
            expect(warnings, index).toEqual([expect.stringContaining(customName)]);
            outcomes.push({ failure: (failure as Error).message, registered });
        }
        expect(outcomes[1]).toEqual(outcomes[0]);
    });

    it("treats another project's corrupt registration the same whether or not the index has learned whose it is", async () => {
        const project = await fixture('erden-store-scope-learned-');
        const other = await otherProject(project);
        await fs.copyFile(join(other.projectRoot, 'erden.config.json'), join(other.projectRoot, 'custom.json'));
        const store = makeLocalPackageStore();
        const foreign = await Effect.runPromise(store.refreshProjectReference(refreshInput(other, 'custom.json')));
        const first = await Effect.runPromise(store.refreshProjectReference(refreshInput(project)));
        if (INDEX_WRITTEN) {
            expect(await readIndex(project)).toContain(indexLine(join(other.projectRoot, 'custom.json')));
        }
        await overwrite(
            join(project.registrationsRoot, `${foreign.registrationId}.${foreign.generationSha256}.json`),
            '{}\n',
        );

        const withIndex = await refreshOutcome(warningStore().store, refreshInput(project));
        await fs.rm(`${project.storeRoot}.registration-index`, { recursive: true, force: true });
        const { store: plain, warnings } = warningStore();
        const withoutIndex = await refreshOutcome(plain, refreshInput(project));
        expect(withoutIndex).toEqual(withIndex);
        expect(withoutIndex).toMatchObject({ success: { status: 'hit', generationSha256: first.generationSha256 } });
        expect(warnings).toEqual([
            expect.stringContaining(`${foreign.registrationId}.${foreign.generationSha256}.json`),
        ]);
    });

    it("warns about another project's unreadable registration whether or not the index names it", async () => {
        const project = await fixture('erden-store-scope-warning-');
        const other = await otherProject(project);
        const results = [];
        for (const index of ['present', 'absent']) {
            const run = { ...project, storeRoot: join(project.root, index, 'v1') };
            const runOther = { ...other, storeRoot: run.storeRoot };
            await fs.mkdir(join(project.root, index), { mode: 0o700 });
            await Effect.runPromise(makeLocalPackageStore().refreshProjectReference(refreshInput(run)));
            const registered = await Effect.runPromise(
                makeLocalPackageStore().refreshProjectReference(refreshInput(runOther)),
            );
            // A refresh of this project learns (and, on Linux, indexes) the other project's registration.
            await Effect.runPromise(makeLocalPackageStore().refreshProjectReference(refreshInput(run)));
            if (INDEX_WRITTEN && index === 'present') {
                expect(await readIndex(run)).toContain(indexLine(join(other.projectRoot, 'erden.config.json')));
            }
            await overwrite(
                join(
                    run.storeRoot,
                    'registrations',
                    `${registered.registrationId}.${registered.generationSha256}.json`,
                ),
                '{}\n',
            );
            if (index === 'absent') {
                await fs.rm(`${run.storeRoot}.registration-index`, { recursive: true, force: true });
            }
            const warned = warningStore();
            const outcome = await Effect.runPromise(warned.store.refreshProjectReference(refreshInput(run)));
            results.push({ status: outcome.status, warnings: warned.warnings });
        }
        expect(results[0]).toMatchObject({
            status: 'hit',
            warnings: [expect.stringContaining('ignoring the unreadable')],
        });
        expect(results[1]).toEqual(results[0]);
    });

    // Linux only: macOS and Windows file systems usually cannot hold both names.
    it.skipIf(process.platform !== 'linux')(
        'treats a corrupt registration and its case-variant copy the same whether or not the index names it',
        async () => {
            const project = await fixture('erden-store-scope-case-copy-');
            await fs.copyFile(join(project.projectRoot, 'erden.config.json'), join(project.projectRoot, 'custom.json'));
            const outcomes = [];
            for (const index of ['present', 'absent']) {
                const fixture_ = { ...project, storeRoot: join(project.root, index, 'v1') };
                await fs.mkdir(join(project.root, index), { mode: 0o700 });
                const custom = await Effect.runPromise(
                    makeLocalPackageStore().refreshProjectReference(refreshInput(fixture_, 'custom.json')),
                );
                const name = `${custom.registrationId}.${custom.generationSha256}.json`;
                const registrations = join(fixture_.storeRoot, 'registrations');
                await fs.copyFile(
                    join(registrations, name),
                    join(registrations, `${name.slice(0, 64).toUpperCase()}${name.slice(64)}`),
                );
                await overwrite(join(registrations, name), '{}\n');
                if (index === 'absent') {
                    await fs.rm(`${fixture_.storeRoot}.registration-index`, { recursive: true, force: true });
                } else if (INDEX_WRITTEN) {
                    expect(await readIndex(fixture_)).toContain(indexLine(join(project.projectRoot, 'custom.json')));
                }
                const outcome = await refreshOutcome(warningStore().store, refreshInput(fixture_));
                expect(outcome, index).toMatchObject({ success: { status: 'registered' }, previous: null });
                outcomes.push(outcome);
            }
            expect(outcomes[1]).toEqual(outcomes[0]);
        },
    );

    it.skipIf(process.platform === 'win32')(
        'never reads or writes an index through a link or in a directory others can write',
        async () => {
            const project = await fixture('erden-store-scope-index-link-');
            const elsewhere = join(project.root, 'elsewhere');
            await fs.mkdir(elsewhere, { mode: 0o700 });
            await fs.symlink(elsewhere, `${project.storeRoot}.registration-index`);
            const store = makeLocalPackageStore();
            expect((await Effect.runPromise(store.refreshProjectReference(refreshInput(project)))).status).toBe(
                'registered',
            );
            expect(await fs.readdir(elsewhere)).toEqual([]);

            await fs.rm(`${project.storeRoot}.registration-index`);
            await fs.mkdir(`${project.storeRoot}.registration-index`, { mode: 0o700 });
            await fs.chmod(`${project.storeRoot}.registration-index`, 0o777);
            await fs.copyFile(join(project.projectRoot, 'erden.config.json'), join(project.projectRoot, 'custom.json'));
            expect(
                (await Effect.runPromise(store.refreshProjectReference(refreshInput(project, 'custom.json')))).status,
            ).toBe('registered');
            expect(await fs.readdir(`${project.storeRoot}.registration-index`)).toEqual([]);
        },
    );
});

describe('two installs of one project at once', () => {
    async function outcome(store: ReturnType<typeof makeLocalPackageStore>, input: ReturnType<typeof refreshInput>) {
        return await Effect.runPromise(
            Effect.match(store.refreshProjectReference(input), {
                onFailure: (error) => error.code,
                onSuccess: (value) => value.status,
            }),
        );
    }

    it.each([
        ['erden.config.json', 'custom.json', 'another lock'],
        ['custom.json', 'erden.config.json', 'another lock'],
        ['custom.json', 'custom-b.json', 'another lock'],
        // The same manifest and lock: both build the same generation, under the same final name.
        ['erden.config.json', 'erden.config.json', 'the same lock'],
    ] as const)(
        'never leave two current heads or a blocked store, wherever %s stops while %s runs with %s',
        async (first, second, lock) => {
            const secondDigest = lock === 'the same lock' ? digest('1') : digest('2');
            const project = await fixture('erden-store-scope-race-');
            for (const name of ['custom.json', 'custom-b.json']) {
                await fs.copyFile(join(project.projectRoot, 'erden.config.json'), join(project.projectRoot, name));
            }
            let stops = 0;
            let lost = 0;
            let emptyStages = 0;
            let found = 0;
            for (let pauseAt = 1; ; pauseAt += 1) {
                const run = { ...project, storeRoot: join(project.root, String(pauseAt), 'v1') };
                // The store exists already: two installs creating it at once is another race (the one that loses
                // refuses with STORE_ROOT_UNAVAILABLE before writing anything), not the one under test.
                await fs.mkdir(join(run.storeRoot, 'registrations'), { recursive: true, mode: 0o700 });
                const paused = pausingStore(pauseAt, run.storeRoot);
                const firstRun = outcome(paused.store, refreshInput(run, first, digest('1')));
                const state = await Promise.race([
                    paused.paused.then(() => 'paused' as const),
                    firstRun.then(() => 'done' as const),
                ]);
                if (state === 'done') {
                    break;
                }
                stops += 1;
                // Whether the first install stopped with its registration stage created but still empty.
                const registrations = join(run.storeRoot, 'registrations');
                let emptyStage = false;
                for (const name of await fs.readdir(registrations).catch(() => [])) {
                    if (name.includes('.stage-') && (await fs.stat(join(registrations, name))).size === 0) {
                        emptyStage = true;
                    }
                }
                const secondOutcome = await outcome(warningStore().store, refreshInput(run, second, secondDigest));
                paused.release();
                const firstOutcome = await firstRun;
                const label = `stopped before call ${String(pauseAt)}: ${firstOutcome} / ${secondOutcome}`;
                expect(await currentHeads(run.storeRoot, project.projectRoot), label).toBeLessThanOrEqual(1);
                // The install that runs through only ever succeeds or refuses (busy, or an in-flight entry under an ID
                // it computes). The stopped one may also find its publication recovered as interrupted by the other,
                // as before this change; whatever happened, nothing is left behind.
                expect(secondOutcome, label).toMatch(
                    /^(hit|registered|STORE_REFERENCE_BUSY|STORE_REFERENCE_INVALID)$/u,
                );
                expect(firstOutcome, label).toMatch(
                    /^(hit|registered|STORE_REFERENCE_BUSY|STORE_REFERENCE_INVALID|STORE_IO_FAILURE|STORE_ROLLBACK_UNSAFE|STORE_REPAIR_REQUIRED)$/u,
                );
                expect(await residue(run.storeRoot), label).toEqual([]);
                if (firstOutcome === 'STORE_REFERENCE_BUSY' && secondOutcome === 'registered') {
                    lost += 1;
                }
                if (lock === 'the same lock' && firstOutcome === 'hit' && secondOutcome === 'registered') {
                    found += 1;
                }
                if (emptyStage) {
                    emptyStages += 1;
                    // The second install skips (or, under a computed ID, refuses) the empty stage; when it publishes,
                    // the first one's compare-and-swap refuses.
                    if (secondOutcome === 'registered') {
                        expect(firstOutcome, label).toBe(lock === 'the same lock' ? 'hit' : 'STORE_REFERENCE_BUSY');
                    }
                }
                // Whatever happened, the project can install again with either manifest.
                for (const [manifest, sha] of [
                    [first, digest('1')],
                    [second, secondDigest],
                ] as const) {
                    expect(await outcome(warningStore().store, refreshInput(run, manifest, sha)), label).toMatch(
                        /^(hit|registered)$/u,
                    );
                }
                expect(await currentHeads(run.storeRoot, project.projectRoot), label).toBe(1);
                // And the store is never left blocked for another project.
                const unrelated = await otherProject(run, `unrelated-${String(pauseAt)}`);
                expect(await outcome(warningStore().store, refreshInput(unrelated)), label).toBe('registered');
            }
            expect(stops).toBeGreaterThan(20);
            // The first install, stopped after its scan (on an empty stage included), loses to the second; with the
            // same lock, it finds its generation already published.
            expect(lost).toBeGreaterThan(lock === 'the same lock' ? -1 : 0);
            expect(emptyStages).toBeGreaterThan(0);
            expect(found).toBeGreaterThan(lock === 'the same lock' ? 0 : -1);
        },
        300_000,
    );
});

/**
 * A store that stops before creating its registration stage until released, then dies (its calls never return) at its
 * `crashAt`-th call on the store after it holds the administration marker, as if the process were killed there. A
 * publication killed before it holds the marker leaves only its own stage, which is not this case.
 */
function stopThenCrashStore(storeRoot: string, crashAt: number) {
    const base = makeNodeStoreFileSystemPort().operations;
    const handles = new Set<FileHandle>();
    const { promise: released, resolve: release } = Promise.withResolvers<undefined>();
    const { promise: paused, resolve: reached } = Promise.withResolvers<undefined>();
    let stopped = false;
    let armed = false;
    let calls = 0;
    let crashed = false;
    const overrides: Record<string, unknown> = { warn: () => undefined };
    for (const [name, value] of Object.entries(base)) {
        if (typeof value !== 'function' || name === 'token' || name === 'warn') {
            continue;
        }
        const call = value as (...arguments_: unknown[]) => Promise<unknown>;
        overrides[name] = async (...arguments_: unknown[]) => {
            const [target] = arguments_;
            const inStore = HANDLE_OPERATIONS.has(name)
                ? handles.has(target as FileHandle)
                : String(target) === storeRoot || String(target).startsWith(`${storeRoot}${sep}`);
            if (inStore) {
                if (
                    !stopped &&
                    name === 'open' &&
                    /[\\/]registrations[\\/]\.[0-9a-f]{64}\..*\.stage-/u.test(String(target))
                ) {
                    stopped = true;
                    reached(undefined);
                    await released;
                } else if (armed) {
                    calls += 1;
                    if (calls >= crashAt) {
                        crashed = true;
                        return await new Promise<never>(() => undefined);
                    }
                }
            }
            const result = await call(...arguments_);
            if (name === 'open') {
                handles.add(result as FileHandle);
            }
            if (name === 'close') {
                handles.delete(target as FileHandle);
            }
            if (
                stopped &&
                name === 'link' &&
                String(arguments_[1]).endsWith(`${sep}.erden.store-admin.transaction.json`)
            ) {
                armed = true;
            }
            return result;
        };
    }
    return {
        store: makeLocalPackageStore(makeNodeStoreFileSystemPort(overrides)),
        paused,
        release: () => {
            release(undefined);
        },
        crashed: () => crashed,
        // The handles a killed process held, which its exit closes.
        exit: async () => {
            await Promise.all(
                [...handles].map(async (handle) => {
                    await handle.close();
                }),
            );
        },
    };
}

describe('an install that finds its own generation already published', () => {
    it('never leaves the store blocked, wherever it is killed after that, its recovery included', async () => {
        const project = await fixture('erden-store-scope-same-generation-crash-');
        let crashes = 0;
        let forged = false;
        for (let crashAt = 1; ; crashAt += 1) {
            const run = { ...project, storeRoot: join(project.root, String(crashAt), 'v1') };
            await fs.mkdir(join(run.storeRoot, 'registrations'), { recursive: true, mode: 0o700 });
            const dying = stopThenCrashStore(run.storeRoot, crashAt);
            const first = Effect.runPromise(
                Effect.match(dying.store.refreshProjectReference(refreshInput(run)), {
                    onFailure: (error) => error.code,
                    onSuccess: (value) => value.status,
                }),
            );
            await dying.paused;
            // The same manifest and lock publish the same generation while the first is stopped.
            expect(
                await Effect.runPromise(makeLocalPackageStore().refreshProjectReference(refreshInput(run))),
            ).toMatchObject({ status: 'registered' });
            dying.release();
            const label = `killed at call ${String(crashAt)} under the marker`;
            const outcome = await Promise.race([
                first,
                new Promise<'killed'>((resolve) => {
                    const poll = setInterval(() => {
                        if (dying.crashed()) {
                            clearInterval(poll);
                            resolve('killed');
                        }
                    }, 5);
                    void first.finally(() => {
                        clearInterval(poll);
                    });
                }),
            ]);
            if (outcome !== 'killed') {
                // It ran to the end without reaching the crash point: every earlier point has been covered.
                expect(outcome, label).toBe('hit');
                break;
            }
            crashes += 1;
            await dying.exit();
            const registrations = await fs.readdir(join(run.storeRoot, 'registrations'));
            if (
                !forged &&
                registrations.every((name) => !name.includes('.stage-')) &&
                (await fs.readdir(run.storeRoot)).includes('.erden.store-admin.transaction.json')
            ) {
                // The stage is gone and the marker remains: a final of the right name with other bytes is refused.
                forged = true;
                const copy = join(project.root, `${String(crashAt)}-forged`, 'v1');
                await fs.cp(run.storeRoot, copy, { recursive: true });
                const [finalName] = registrations;
                await fs.rm(join(copy, 'registrations', finalName as string));
                await fs.writeFile(join(copy, 'registrations', finalName as string), '{"forged":true}\n', {
                    mode: 0o444,
                });
                const refused = await Effect.runPromise(
                    Effect.flip(
                        makeLocalPackageStore().refreshProjectReference(refreshInput({ ...run, storeRoot: copy })),
                    ),
                );
                expect(['STORE_ROLLBACK_UNSAFE', 'STORE_REPAIR_REQUIRED'], label).toContain(refused.code);
            }
            // Whatever it left, the next refresh of this project and of another one recovers and succeeds.
            expect(
                await Effect.runPromise(makeLocalPackageStore().refreshProjectReference(refreshInput(run))),
                label,
            ).toMatchObject({ status: 'hit' });
            const unrelated = await otherProject(run, `unrelated-${String(crashAt)}`);
            expect(
                await Effect.runPromise(makeLocalPackageStore().refreshProjectReference(refreshInput(unrelated))),
                label,
            ).toMatchObject({ status: 'registered' });
            expect(await residue(run.storeRoot), label).toEqual([]);
            expect(await currentHeads(run.storeRoot, project.projectRoot), label).toBe(1);
        }
        expect(crashes).toBeGreaterThan(20);
        expect(forged).toBe(true);
    }, 300_000);
});

describe('an install interrupted between its administration stage and marker', () => {
    it('blocks other projects while it may be live, and is recovered once its writer is gone', async () => {
        const project = await fixture('erden-store-scope-admin-stage-');
        const other = await otherProject(project);
        const { promise: atLink, resolve: reached } = Promise.withResolvers<undefined>();
        // The process stops right before linking its administration stage as the active marker, and never resumes.
        const stopping = makeLocalPackageStore(
            makeNodeStoreFileSystemPort({
                link: (async (existing: string, target: string) => {
                    if (basename(target) === '.erden.store-admin.transaction.json') {
                        reached(undefined);
                        return await new Promise<never>(() => undefined);
                    }
                    await fs.link(existing, target);
                    return undefined;
                }) as typeof fs.link,
            }),
        );
        void Effect.runPromise(stopping.refreshProjectReference(refreshInput(other)));
        await atLink;
        const residue = (await fs.readdir(project.storeRoot)).filter((name) =>
            name.startsWith('.erden.store-admin.stage-'),
        );
        expect(residue).toHaveLength(1);
        expect((await fs.readdir(project.registrationsRoot)).filter((name) => name.includes('.stage-'))).toHaveLength(
            1,
        );

        const busy = await Effect.runPromise(
            makeLocalPackageStore().refreshProjectReference(refreshInput(project)).pipe(Effect.flip),
        );
        expect(busy).toMatchObject({ code: 'STORE_REFERENCE_BUSY' });

        const abandoned = new Date(Date.now() - 11 * 60 * 1000);
        await fs.utimes(join(project.storeRoot, residue[0] as string), abandoned, abandoned);
        const registered = await Effect.runPromise(
            makeLocalPackageStore().refreshProjectReference(refreshInput(project)),
        );
        expect(registered.status).toBe('registered');
        expect((await fs.readdir(project.storeRoot)).sort()).toEqual(['registrations']);
        expect((await fs.readdir(project.registrationsRoot)).filter((name) => name.startsWith('.'))).toEqual([]);
        const resumed = await Effect.runPromise(makeLocalPackageStore().refreshProjectReference(refreshInput(other)));
        expect(resumed).toMatchObject({ status: 'registered' });
        expect(await Effect.runPromise(maintenance(project).status())).toMatchObject({ outcome: 'healthy' });
    });
});

describe('rewriting the registration index', () => {
    /** A store whose index has far more lines than registrations, so the next scan rewrites it. */
    async function bloated(prefix: string) {
        const project = await fixture(prefix);
        await Effect.runPromise(makeLocalPackageStore().refreshProjectReference(refreshInput(project)));
        await fs.appendFile(indexPath(project), '["not a line"]\n'.repeat(1100));
        const elsewhere = join(project.root, 'elsewhere');
        await fs.mkdir(elsewhere, { mode: 0o700 });
        return { project, elsewhere };
    }

    /** Replaces the index directory with a link to `elsewhere`, keeping the original beside it. */
    async function swap(project: Fixture, elsewhere: string): Promise<void> {
        const directory = `${project.storeRoot}.registration-index`;
        await fs.rename(directory, `${directory}.moved`);
        await fs.symlink(elsewhere, directory);
    }

    // Linux only: the index is written only through /proc/self/fd, so elsewhere there is no rewrite to interfere with.
    it.skipIf(!INDEX_WRITTEN).each(['before the rename', 'before the new file is created'] as const)(
        'never touches anything outside when the directory is replaced %s',
        async (moment) => {
            const { project, elsewhere } = await bloated(`erden-store-scope-index-swap-${String(moment.length)}-`);
            const base = makeNodeStoreFileSystemPort().operations;
            let swapped = false;
            const store = makeLocalPackageStore(
                makeNodeStoreFileSystemPort({
                    rename: (async (from: string, to: string) => {
                        if (moment === 'before the rename' && !swapped && basename(to) === INDEX_FILE) {
                            swapped = true;
                            await swap(project, elsewhere);
                        }
                        await base.rename(from, to);
                    }) as typeof fs.rename,
                    open: (async (path: Parameters<typeof fs.open>[0], ...rest: unknown[]) => {
                        if (moment !== 'before the rename' && !swapped && String(path).endsWith('.tmp')) {
                            swapped = true;
                            await swap(project, elsewhere);
                        }
                        return await (base.open as (...arguments_: unknown[]) => Promise<unknown>)(path, ...rest);
                    }) as typeof fs.open,
                }),
            );
            const hit = await Effect.runPromise(store.refreshProjectReference(refreshInput(project)));
            expect(hit.status).toBe('hit');
            expect(swapped).toBe(true);
            expect(await fs.readdir(elsewhere)).toEqual([]);
        },
    );

    it.skipIf(!INDEX_WRITTEN)('replaces an index too large to read with what the next scan learns', async () => {
        const project = await fixture('erden-store-scope-index-oversized-');
        await Effect.runPromise(makeLocalPackageStore().refreshProjectReference(refreshInput(project)));
        await fs.truncate(indexPath(project), 33 * 1024 * 1024);

        const hit = await Effect.runPromise(makeLocalPackageStore().refreshProjectReference(refreshInput(project)));
        expect(hit.status).toBe('hit');
        expect((await fs.stat(indexPath(project))).size).toBeLessThan(4096);
        expect(await readIndex(project)).toEqual([indexLine(join(project.projectRoot, 'erden.config.json'))]);
    });
});

describe('without directory-relative changes (macOS, Windows)', () => {
    it.skipIf(!INDEX_WRITTEN)('never creates, changes or removes an index, and gives the same outcomes', async () => {
        const project = await fixture('erden-store-scope-unanchored-');
        await fs.copyFile(join(project.projectRoot, 'erden.config.json'), join(project.projectRoot, 'custom.json'));
        const anchored = { ...project, storeRoot: join(project.root, 'anchored', 'v1') };
        const unanchored = { ...project, storeRoot: join(project.root, 'unanchored', 'v1') };
        await fs.mkdir(join(project.root, 'anchored'), { mode: 0o700 });
        await fs.mkdir(join(project.root, 'unanchored'), { mode: 0o700 });
        const steps = [
            ['erden.config.json', digest('1')],
            ['custom.json', digest('2')],
            ['custom.json', digest('2')],
            ['erden.config.json', digest('3')],
        ] as const;
        async function run(store: ReturnType<typeof makeLocalPackageStore>, fixture_: Fixture) {
            const outcomes = [];
            for (const [manifest, sha] of steps) {
                outcomes.push(await refreshOutcome(store, refreshInput(fixture_, manifest, sha)));
            }
            return outcomes;
        }
        const withIndex = await run(makeLocalPackageStore(), anchored);
        const withoutIndex = await run(unanchoredStore(), unanchored);
        expect(withoutIndex).toEqual(withIndex);
        expect(await lstatOrNull(`${unanchored.storeRoot}.registration-index`)).toBeNull();

        // An index another process wrote, bloated past the compaction threshold, is read but left exactly as it was.
        const directory = `${unanchored.storeRoot}.registration-index`;
        await fs.mkdir(directory, { mode: 0o700 });
        await fs.copyFile(join(`${anchored.storeRoot}.registration-index`, INDEX_FILE), join(directory, INDEX_FILE));
        await fs.appendFile(join(directory, INDEX_FILE), '["not a line"]\n'.repeat(1100));
        const before = await fs.stat(join(directory, INDEX_FILE));
        const bytes = await fs.readFile(join(directory, INDEX_FILE));
        expect(await run(unanchoredStore(), unanchored)).toEqual(await run(makeLocalPackageStore(), anchored));
        const after = await fs.stat(join(directory, INDEX_FILE));
        expect([after.ino, after.mtimeMs, after.size]).toEqual([before.ino, before.mtimeMs, before.size]);
        expect(await fs.readFile(join(directory, INDEX_FILE))).toEqual(bytes);
        expect(await fs.readdir(directory)).toEqual([INDEX_FILE]);
    });
});

async function lstatOrNull(path: string) {
    return await fs.lstat(path).catch(() => null);
}
