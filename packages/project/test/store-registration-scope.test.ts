import { createHash } from 'node:crypto';
import { promises as fs } from 'node:fs';
import { basename, join } from 'node:path';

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
    registrationRootKeyFor,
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

/** Another project's valid registrations, its corrupt one and its in-flight stage. */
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
    const corruptId = registrationIdFor(PATH_STYLE, join(project.root, 'corrupt', 'erden.config.json'));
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

/** The registration index lines: a cache beside the store, never inside it. */
async function readIndex(project: Fixture): Promise<ReadonlyArray<string>> {
    const text = await fs.readFile(join(`${project.storeRoot}.registration-index`, 'roots-v1.txt'), 'utf8');
    return text.split('\n').filter((line) => line.length > 0);
}

async function readMarker(registrationsRoot: string, registrationId: string, generationSha256: string) {
    return decodeStoreProjectReferenceMarker(
        await fs.readFile(join(registrationsRoot, `${registrationId}.${generationSha256}.json`)),
    );
}

describe('per-project registration lookup', () => {
    it('never opens 1,000 unrelated registrations when it registers or re-checks a project', async () => {
        const project = await fixture('erden-store-scope-unrelated-');
        const first = await Effect.runPromise(makeLocalPackageStore().refreshProjectReference(refreshInput(project)));
        expect(first.status).toBe('registered');
        const unrelated = await writeUnrelated(project, 1000);
        // Registrations no index-aware CLI wrote (as an earlier release would) are read once, to learn their roots.
        const classifying = recordingStore(project.registrationsRoot);
        expect((await Effect.runPromise(classifying.store.refreshProjectReference(refreshInput(project)))).status).toBe(
            'hit',
        );
        expect(classifying.opened.length).toBeGreaterThanOrEqual(1001);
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
        expect(opened.filter((name) => !name.includes(first.registrationId) && name !== unrelated.corruptName)).toEqual(
            [],
        );
        // The corrupt file proves no root, so each lookup tries it again; nothing else of another project is opened.
        const unrelatedNames = new Set([...unrelated.names, unrelated.stageName]);
        expect(opened.filter((name) => unrelatedNames.has(name))).toEqual([]);
    }, 60_000);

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
        expect(await readIndex(project)).toContain(
            `${custom.registrationId} ${registrationRootKeyFor(PATH_STYLE, project.projectRoot)}`,
        );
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
        const index = await readIndex(project);
        expect(index).toContain(
            `${legacyCustom.registrationId} ${registrationRootKeyFor(PATH_STYLE, project.projectRoot)}`,
        );
        expect(index).toContain(
            `${otherCustom.registrationId} ${registrationRootKeyFor(PATH_STYLE, join(project.root, 'other'))}`,
        );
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
