import { spawnSync } from 'node:child_process';
import { promises as fs } from 'node:fs';
import { hostname } from 'node:os';
import { join } from 'node:path';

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

import { cleanupTestTempRoot, makeTestTempRoot } from '../../../scripts/lib/test-temp-root.mjs';
import {
    acquireProjectInstallLock,
    makeDependencyResolver,
    makeFixtureDependencyRegistry,
    makeInstallCommittedStateService,
    makeInstallProjectService,
    makeLocalPackageStore,
    makeNodeProjectDependencyStateFileSystemPort,
    makeProjectDependenciesService,
    makeProjectDependencyStateService,
    PROJECT_INSTALL_LOCK,
    STALE_PROJECT_INSTALL_LOCK_MILLISECONDS,
} from '../src/index.js';
import {
    decodeStoreProjectReferenceMarker,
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
}

function manifestFor(alias: string) {
    return normalizeManifestV1({
        schemaVersion: 1,
        canonicalIri: 'https://example.test/locked-project',
        alias,
        ownedIriPrefixes: ['https://example.test/locked-project#'],
        dependencies: {},
        sources: { ontology: ['ontology.ttl'] },
    });
}

async function fixture(prefix: string): Promise<Fixture> {
    const root = makeTestTempRoot(prefix);
    roots.push(root);
    const projectRoot = join(root, 'project');
    const manifest = manifestFor('@example/locked-project');
    await fs.mkdir(projectRoot, { recursive: true });
    await fs.writeFile(join(projectRoot, 'erden.config.json'), serializeManifestV1(manifest, 'json'), { mode: 0o644 });
    await fs.writeFile(
        join(projectRoot, 'erden.lock'),
        serializeLockfileBytes(makeEmptyLockfile(manifest, TOOLCHAIN)),
        {
            mode: 0o644,
        },
    );
    await fs.writeFile(join(projectRoot, 'ontology.ttl'), '<urn:s> <urn:p> <urn:o> .\n');
    return { root, projectRoot: await fs.realpath(projectRoot), storeRoot: join(root, 'store') };
}

const states = makeProjectDependencyStateService(makeNodeProjectDependencyStateFileSystemPort());
const operations = makeNodeProjectDependencyStateFileSystemPort().operations;

/** A store whose `method` stops the first time it is called, until released. */
function stoppingStore(method: 'refreshProjectReference' | 'materialize') {
    const base = makeLocalPackageStore();
    const { promise: reached, resolve: reach } = Promise.withResolvers<undefined>();
    const { promise: released, resolve: release } = Promise.withResolvers<undefined>();
    let armed = true;
    const call = base[method] as (input: unknown) => Effect.Effect<unknown, unknown>;
    const store = {
        ...base,
        [method]: (input: unknown) => {
            if (!armed) {
                return call(input);
            }
            armed = false;
            return Effect.promise(async () => {
                reach(undefined);
                await released;
            }).pipe(Effect.flatMap(() => call(input)));
        },
    } as typeof base;
    return {
        store,
        reached,
        release: () => {
            release(undefined);
        },
    };
}

function services(project: Fixture, store: ReturnType<typeof makeLocalPackageStore>) {
    const toolchains = makeCurrentToolchainService(() => TOOLCHAIN);
    const registry = makeFixtureDependencyRegistry({
        registryOrigin: 'https://registry.example.test',
        aliases: [],
        packages: [],
    });
    const runtime = Object.freeze({ defaultStoreRoot: () => project.storeRoot });
    return {
        install: makeInstallProjectService(states, toolchains, registry, store, runtime),
        changes: makeProjectDependenciesService(
            states,
            toolchains,
            makeDependencyResolver(registry),
            makeInstallCommittedStateService(states, registry, store, runtime),
        ),
    };
}

async function settle<Value>(effect: Effect.Effect<Value, { readonly code: string }>) {
    return await Effect.runPromise(
        Effect.match(effect, {
            onFailure: (error) => ({ failure: error.code, message: (error as unknown as Error).message }),
            onSuccess: (value) => ({ value }),
        }),
    );
}

/** This root's current registration heads, from every registration. */
async function heads(project: Fixture): Promise<StoreProjectReferenceMarker[]> {
    const registrations = join(project.storeRoot, 'registrations');
    const own: StoreProjectReferenceMarker[] = [];
    for (const name of await fs.readdir(registrations).catch(() => [])) {
        if (/^[0-9a-f]{64}\.[0-9a-f]{64}\.json$/u.test(name)) {
            const marker = decodeStoreProjectReferenceMarker(await fs.readFile(join(registrations, name)));
            if (marker.projectRoot === project.projectRoot) {
                own.push(marker);
            }
        }
    }
    const predecessors = new Set(
        own.flatMap(({ previous }) =>
            previous === null ? [] : [`${previous.registrationId}.${previous.generationSha256}`],
        ),
    );
    return own.filter(
        (marker) => !predecessors.has(`${marker.registrationId}.${storeProjectReferenceGenerationSha256(marker)}`),
    );
}

async function currentLock(project: Fixture): Promise<LockfileV1> {
    const state = await Effect.runPromise(states.inspect({ from: project.projectRoot, toolchain: TOOLCHAIN }));
    if (state.lockInspection.status !== 'available') {
        throw new Error('no lock');
    }
    return state.lockInspection.lock;
}

/** Project-root entries an install leaves only while it runs. */
async function lockResidue(project: Fixture): Promise<string[]> {
    return (await fs.readdir(project.projectRoot))
        .filter((name) => name.startsWith('.erden.install-lock') || name.startsWith('.erden.dependencies.'))
        .sort();
}

/** A process ID that no process on this host has: one of a child that has exited. */
function exitedPid(): number {
    const child = spawnSync(process.execPath, ['-e', '']);
    return child.pid;
}

async function writeLock(project: Fixture, record: Record<string, unknown>, ageMilliseconds = 0): Promise<void> {
    const path = join(project.projectRoot, PROJECT_INSTALL_LOCK);
    await fs.writeFile(path, `${JSON.stringify(record)}\n`);
    const at = new Date(Date.now() - ageMilliseconds);
    await fs.utimes(path, at, at);
}

describe('the project install lock', () => {
    it('admits one holder at a time and is gone once released', async () => {
        const project = await fixture('erden-install-lock-basic-');
        const lease = await acquireProjectInstallLock(operations, project.projectRoot);
        await expect(acquireProjectInstallLock(operations, project.projectRoot)).rejects.toMatchObject({
            code: 'PROJECT_DEPENDENCY_STATE_BUSY',
        });
        await lease.release();
        expect(await lockResidue(project)).toEqual([]);
        const again = await acquireProjectInstallLock(operations, project.projectRoot);
        await again.release();
        expect(await lockResidue(project)).toEqual([]);
    });

    it('takes over the lock of a process that is gone, at once', async () => {
        const project = await fixture('erden-install-lock-crashed-');
        await writeLock(project, {
            format: 'erden.project-install-lock/v1',
            token: 'crashed-holder',
            pid: exitedPid(),
            hostname: hostname(),
        });
        const { install } = services(project, makeLocalPackageStore());
        expect(await settle(install.install({ from: project.projectRoot }))).toMatchObject({
            value: { outcome: 'installed' },
        });
        expect(await lockResidue(project)).toEqual([]);
    });

    it('waits out a lock it cannot prove abandoned for 10 minutes, then takes it over', async () => {
        const project = await fixture('erden-install-lock-aged-');
        // A live process elsewhere (another host): only its age tells it is gone.
        const record = {
            format: 'erden.project-install-lock/v1',
            token: 'elsewhere',
            pid: process.pid,
            hostname: `${hostname()}-elsewhere`,
        };
        const { install } = services(project, makeLocalPackageStore());
        await writeLock(project, record, STALE_PROJECT_INSTALL_LOCK_MILLISECONDS - 60_000);
        expect(await settle(install.install({ from: project.projectRoot }))).toMatchObject({
            failure: 'INSTALL_PROJECT_BUSY',
            message: 'another erden install is running in this project; run it again when it finishes',
        });
        expect(await heads(project)).toEqual([]);
        expect(await lockResidue(project)).toEqual([PROJECT_INSTALL_LOCK]);
        await writeLock(project, record, STALE_PROJECT_INSTALL_LOCK_MILLISECONDS + 60_000);
        expect(await settle(install.install({ from: project.projectRoot }))).toMatchObject({
            value: { outcome: 'installed' },
        });
        expect(await lockResidue(project)).toEqual([]);
    });

    it('gives an abandoned lock to exactly one of two takers, and never takes a newer lock', async () => {
        const project = await fixture('erden-install-lock-takers-');
        await writeLock(project, {
            format: 'erden.project-install-lock/v1',
            token: 'crashed-holder',
            pid: exitedPid(),
            hostname: hostname(),
        });
        // The slow taker judges the lock abandoned, then stops right before creating its takeover claim.
        const { promise: atSentinel, resolve: reach } = Promise.withResolvers<undefined>();
        const { promise: go, resolve: resume } = Promise.withResolvers<undefined>();
        const slowOperations = {
            ...operations,
            open: (async (path: Parameters<typeof operations.open>[0], ...rest: unknown[]) => {
                if (String(path).includes(`${PROJECT_INSTALL_LOCK}.tcrashed-holder.claim-`)) {
                    reach(undefined);
                    await go;
                }
                return await (operations.open as (...arguments_: unknown[]) => Promise<unknown>)(path, ...rest);
            }) as typeof operations.open,
        };
        const slow = acquireProjectInstallLock(slowOperations, project.projectRoot).then(
            (lease) => ({ lease }),
            (error: unknown) => ({ error }),
        );
        await atSentinel;
        // The fast taker takes the abandoned lock over and holds a new one; a newcomer is refused.
        const fast = await acquireProjectInstallLock(operations, project.projectRoot);
        await expect(acquireProjectInstallLock(operations, project.projectRoot)).rejects.toMatchObject({
            code: 'PROJECT_DEPENDENCY_STATE_BUSY',
        });
        const held = await fs.lstat(join(project.projectRoot, PROJECT_INSTALL_LOCK), { bigint: true });
        resume(undefined);
        // The slow taker gets a claim of the lock it judged, finds the path no longer names that file, removes
        // nothing but its claim, and is refused by the new live lock.
        expect(await slow).toMatchObject({ error: { code: 'PROJECT_DEPENDENCY_STATE_BUSY' } });
        const after = await fs.lstat(join(project.projectRoot, PROJECT_INSTALL_LOCK), { bigint: true });
        expect([after.dev, after.ino]).toEqual([held.dev, held.ino]);
        expect(await lockResidue(project)).toEqual([PROJECT_INSTALL_LOCK]);
        await fast.release();
        expect(await lockResidue(project)).toEqual([]);
    });

    it('takes over past a claim left by a crashed taker, and waits for a live one', async () => {
        const project = await fixture('erden-install-lock-claims-');
        await writeLock(project, {
            format: 'erden.project-install-lock/v1',
            token: 'crashed-holder',
            pid: exitedPid(),
            hostname: hostname(),
        });
        function claim(level: number): string {
            return join(project.projectRoot, `${PROJECT_INSTALL_LOCK}.tcrashed-holder.claim-${String(level)}`);
        }
        function claimRecord(pid: number): string {
            return `${JSON.stringify({ format: 'erden.project-install-lock-claim/v1', token: 'claimer-token', pid, hostname: hostname() })}\n`;
        }
        // A live taker holds the top claim: wait for it.
        await fs.writeFile(claim(0), claimRecord(exitedPid()));
        await fs.writeFile(claim(1), claimRecord(process.pid));
        await expect(acquireProjectInstallLock(operations, project.projectRoot)).rejects.toMatchObject({
            code: 'PROJECT_DEPENDENCY_STATE_BUSY',
        });
        // Its taker crashed: the next level takes the lock over, and every claim of that lock goes with it.
        await fs.writeFile(claim(1), claimRecord(exitedPid()));
        const lease = await acquireProjectInstallLock(operations, project.projectRoot);
        expect(await lockResidue(project)).toEqual([PROJECT_INSTALL_LOCK]);
        await lease.release();
        expect(await lockResidue(project)).toEqual([]);
    });

    it('removes the lock it created when its record cannot be written', async () => {
        const project = await fixture('erden-install-lock-enospc-');
        let failed = false;
        const full = {
            ...operations,
            write: async (...arguments_: Parameters<typeof operations.write>) => {
                if (!failed) {
                    failed = true;
                    throw Object.assign(new Error('no space left on device'), { code: 'ENOSPC' });
                }
                return await operations.write(...arguments_);
            },
        };
        await expect(acquireProjectInstallLock(full, project.projectRoot)).rejects.toMatchObject({ code: 'ENOSPC' });
        expect(await lockResidue(project)).toEqual([]);
        const lease = await acquireProjectInstallLock(full, project.projectRoot);
        await lease.release();
        expect(await lockResidue(project)).toEqual([]);
    });

    it("notices a lock it no longer holds, and leaves the new holder's lock at release", async () => {
        const project = await fixture('erden-install-lock-lost-');
        const lease = await acquireProjectInstallLock(operations, project.projectRoot);
        await lease.assertHeld();
        const path = join(project.projectRoot, PROJECT_INSTALL_LOCK);
        await fs.rm(path);
        await writeLock(project, {
            format: 'erden.project-install-lock/v1',
            token: 'another-holder',
            pid: process.pid,
            hostname: hostname(),
        });
        await expect(lease.assertHeld()).rejects.toMatchObject({ code: 'PROJECT_DEPENDENCY_STATE_BUSY' });
        await lease.release();
        expect(JSON.parse(await fs.readFile(path, 'utf8'))).toMatchObject({ token: 'another-holder' });
    });

    it('treats a lock still being written (no record yet) as live until it is 10 minutes old', async () => {
        const project = await fixture('erden-install-lock-empty-');
        await writeLock(project, {});
        await fs.writeFile(join(project.projectRoot, PROJECT_INSTALL_LOCK), '');
        await expect(acquireProjectInstallLock(operations, project.projectRoot)).rejects.toMatchObject({
            code: 'PROJECT_DEPENDENCY_STATE_BUSY',
        });
    });
});

describe('a second command while an install of the project is stopped', () => {
    // Astra's interleavings: the first install stops before registering, or before materializing, its lock; another
    // command changes the project meanwhile. The lock refuses that command before it reads or writes anything, so
    // the first install completes with a consistent result.
    it.each(['refreshProjectReference', 'materialize'] as const)(
        'refuses another install and any dependency change while the first stops before %s',
        async (method) => {
            const project = await fixture(`erden-install-lock-${method}-`);
            const stopping = stoppingStore(method);
            const first = settle(services(project, stopping.store).install.install({ from: project.projectRoot }));
            await stopping.reached;
            const manifestBefore = await fs.readFile(join(project.projectRoot, 'erden.config.json'));
            const lockBefore = await fs.readFile(join(project.projectRoot, 'erden.lock'));
            const other = services(project, makeLocalPackageStore());
            expect(await settle(other.install.install({ from: project.projectRoot }))).toMatchObject({
                failure: 'INSTALL_PROJECT_BUSY',
                message: 'another erden install is running in this project; run it again when it finishes',
            });
            expect(
                await settle(other.changes.remove({ identifier: '@example/absent', from: project.projectRoot })),
            ).toMatchObject({ failure: 'INSTALL_PROJECT_BUSY' });
            // Nothing the refused commands did is left: the files are as they were, and only the first install's
            // lock is in the project.
            expect(await fs.readFile(join(project.projectRoot, 'erden.config.json'))).toEqual(manifestBefore);
            expect(await fs.readFile(join(project.projectRoot, 'erden.lock'))).toEqual(lockBefore);
            expect(await lockResidue(project)).toEqual([PROJECT_INSTALL_LOCK]);
            stopping.release();
            const firstOutcome = await first;
            expect(firstOutcome).toMatchObject({ value: { outcome: 'installed' } });
            expect(await lockResidue(project)).toEqual([]);
            const lock = await currentLock(project);
            const current = await heads(project);
            expect(current).toHaveLength(1);
            expect(current[0]?.lockSha256).toBe('value' in firstOutcome ? firstOutcome.value.lock.sha256 : null);
            expect(
                await Effect.runPromise(
                    makeLocalPackageStore().inspectInstall({ projectRoot: project.projectRoot, lock }),
                ),
            ).toMatchObject({ status: 'available' });
        },
        60_000,
    );

    it('stops an install that lost its lock before it materializes .erden', async () => {
        const project = await fixture('erden-install-lock-lost-install-');
        const stopping = stoppingStore('refreshProjectReference');
        const first = settle(services(project, stopping.store).install.install({ from: project.projectRoot }));
        await stopping.reached;
        // Another command takes the lock over while the install is stopped (as if it had judged it abandoned).
        const path = join(project.projectRoot, PROJECT_INSTALL_LOCK);
        await fs.rm(path);
        await writeLock(project, {
            format: 'erden.project-install-lock/v1',
            token: 'another-holder',
            pid: process.pid,
            hostname: hostname(),
        });
        stopping.release();
        // Its next ownership check, after registering, stops it before .erden changes.
        expect(await first).toMatchObject({ failure: 'INSTALL_PROJECT_BUSY' });
        await expect(fs.lstat(join(project.projectRoot, '.erden'))).rejects.toMatchObject({ code: 'ENOENT' });
        expect(JSON.parse(await fs.readFile(path, 'utf8'))).toMatchObject({ token: 'another-holder' });
    });

    it.each(['refreshProjectReference', 'materialize'] as const)(
        'lets the next install of a changed lock run once the first, stopped before %s, is done',
        async (method) => {
            const project = await fixture(`erden-install-lock-next-${method}-`);
            const stopping = stoppingStore(method);
            const first = settle(services(project, stopping.store).install.install({ from: project.projectRoot }));
            await stopping.reached;
            const other = services(project, makeLocalPackageStore());
            expect(await settle(other.install.install({ from: project.projectRoot }))).toMatchObject({
                failure: 'INSTALL_PROJECT_BUSY',
            });
            stopping.release();
            expect(await first).toMatchObject({ value: { outcome: 'installed' } });
            // Then the manifest changes and its install writes a new lock, registers and materializes it.
            await fs.writeFile(
                join(project.projectRoot, 'erden.config.json'),
                serializeManifestV1(manifestFor('@example/locked-project-b'), 'json'),
            );
            await fs.rm(join(project.projectRoot, 'erden.lock'));
            const second = await settle(other.install.install({ from: project.projectRoot }));
            expect(second).toMatchObject({ value: { outcome: 'installed', lock: { status: 'written' } } });
            const lock = await currentLock(project);
            const current = await heads(project);
            expect(current).toHaveLength(1);
            expect(current[0]?.lockSha256).toBe('value' in second ? second.value.lock.sha256 : null);
            expect(
                await Effect.runPromise(
                    makeLocalPackageStore().inspectInstall({ projectRoot: project.projectRoot, lock }),
                ),
            ).toMatchObject({ status: 'available' });
            expect(await lockResidue(project)).toEqual([]);
        },
        60_000,
    );
});
