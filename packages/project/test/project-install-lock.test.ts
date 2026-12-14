import { spawnSync } from 'node:child_process';
import { promises as fs } from 'node:fs';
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
    currentInstallLockHolder,
    installLockLiveness,
    nodeInstallLockSystem,
    type InstallLockSystem,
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

/** A lock record of a process with this ID on this host (as the lock records it). */
function holderRecord(pid: number, token: string, format = 'erden.project-install-lock/v1'): Record<string, unknown> {
    return { ...currentInstallLockHolder(), pid, format, token, since: new Date().toISOString() };
}

/** Lock-test operations that stop before unlinking `path` once armed, until resumed. */
function stoppingUnlink(path: string) {
    const { promise: reached, resolve: reach } = Promise.withResolvers<undefined>();
    const { promise: go, resolve: resume } = Promise.withResolvers<undefined>();
    let armed = false;
    const stopping = {
        ...operations,
        unlink: async (target: Parameters<typeof operations.unlink>[0]) => {
            if (armed && String(target) === path) {
                armed = false;
                reach(undefined);
                await go;
            }
            await operations.unlink(target);
        },
    };
    return {
        operations: stopping,
        reached,
        arm: () => {
            armed = true;
        },
        resume: () => {
            resume(undefined);
        },
    };
}

async function age(path: string, milliseconds: number): Promise<void> {
    const at = new Date(Date.now() - milliseconds);
    await fs.utimes(path, at, at);
}

const ELEVEN_MINUTES = 11 * 60 * 1000;

/** Liveness is proven only on Linux; elsewhere no lock is taken over automatically. */
const linux = process.platform === 'linux';

/**
 * Whether this machine proves a crashed command's process gone, and so takes its lock over: Linux does (same machine
 * ID, boot and namespaces, and no process of its ID). On macOS and Windows nothing in Node.js proves the holder's host,
 * boot or process start time, so the lock of a crashed command is refused, naming it, until a person removes it.
 */
const TAKES_OVER = ((): boolean => {
    const here = currentInstallLockHolder();
    return installLockLiveness(here, { ...here, pid: exitedPid() }) === 'gone';
})();

/** Whether chmod 000 hides a file from this process (not on Windows, where it only sets read-only; not for root). */
const CHMOD_HIDES = process.platform !== 'win32' && process.getuid?.() !== 0;

/** The refusal of a lock whose holder cannot be checked: it names the file and how to remove it. */
function namesForRemoval(name: string): unknown {
    return expect.stringContaining(`remove ${name} and run the command again`) as unknown;
}

/** A Linux system as the liveness rule reads it: process 4242, booted once, with an own /proc. */
function fakeSystem(
    overrides: Partial<InstallLockSystem> & { files?: Record<string, string>; links?: Record<string, string> } = {},
): InstallLockSystem {
    const files: Record<string, string> = {
        '/etc/machine-id': 'fedcba9876543210fedcba9876543210',
        '/proc/sys/kernel/random/boot_id': 'boot-one',
        '/proc/self/stat': '4242 (node worker) S 1 4242 4242 0 -1 0 0 0 0 0 0 0 0 0 20 0 1 0 777000 0 0',
        '/proc/4242/stat': '4242 (node worker) S 1 4242 4242 0 -1 0 0 0 0 0 0 0 0 0 20 0 1 0 777000 0 0',
        '/proc/5151/stat': '5151 (sleep) T 1 5151 5151 0 -1 0 0 0 0 0 0 0 0 0 20 0 1 0 888000 0 0',
        ...overrides.files,
    };
    const links: Record<string, string> = {
        '/proc/self': '4242',
        '/proc/self/ns/pid': 'pid:[4026531836]',
        '/proc/self/ns/time': 'time:[4026531834]',
        ...overrides.links,
    };
    return {
        platform: 'linux',
        pid: 4242,
        hostname: () => 'build-01',
        readText: (path) => files[path] ?? null,
        readLink: (path) => links[path] ?? null,
        processExists: (pid) => files[`/proc/${String(pid)}/stat`] !== undefined,
        ...overrides,
    };
}

describe('the project install lock with a suspended live process', () => {
    // Taking a crashed holder's lock over happens only where its process can be proven gone (Linux).
    it.runIf(TAKES_OVER)('never lets a taker past the claim of a live taker, however old it is', async () => {
        const project = await fixture('erden-install-lock-suspended-taker-');
        await writeLock(project, holderRecord(exitedPid(), 'dead-holder-token'));
        const lockPath = join(project.projectRoot, PROJECT_INSTALL_LOCK);
        // A judges the dead lock gone, takes claim 0, verifies the lock and stops right before removing it.
        const a = stoppingUnlink(lockPath);
        a.arm();
        const taking = acquireProjectInstallLock(a.operations, project.projectRoot).then(
            (lease) => ({ lease }),
            (error: unknown) => ({ error }),
        );
        await a.reached;
        // A stays suspended past ten minutes; its process still runs.
        for (const name of await lockResidue(project)) {
            await age(join(project.projectRoot, name), ELEVEN_MINUTES);
        }
        // B must not take A's claim over, nor the lock A is removing.
        await expect(acquireProjectInstallLock(operations, project.projectRoot)).rejects.toMatchObject({
            code: 'PROJECT_DEPENDENCY_STATE_BUSY',
        });
        a.resume();
        const outcome = await taking;
        expect(outcome).toHaveProperty('lease');
        await (outcome as { lease: { release: () => Promise<void> } }).lease.release();
        expect(await lockResidue(project)).toEqual([]);
    });

    it('never takes a lock over from a holder suspended in its release, however old it is', async () => {
        const project = await fixture('erden-install-lock-suspended-release-');
        const lockPath = join(project.projectRoot, PROJECT_INSTALL_LOCK);
        const a = stoppingUnlink(lockPath);
        const lease = await acquireProjectInstallLock(a.operations, project.projectRoot);
        a.arm();
        const releasing = lease.release();
        await a.reached;
        await age(lockPath, ELEVEN_MINUTES);
        await expect(acquireProjectInstallLock(operations, project.projectRoot)).rejects.toMatchObject({
            code: 'PROJECT_DEPENDENCY_STATE_BUSY',
        });
        a.resume();
        await releasing;
        expect(await lockResidue(project)).toEqual([]);
        const next = await acquireProjectInstallLock(operations, project.projectRoot);
        await next.release();
        expect(await lockResidue(project)).toEqual([]);
    });

    it.runIf(TAKES_OVER)('takes a lock over past sixteen claims of crashed takers', async () => {
        const project = await fixture('erden-install-lock-sixteen-claims-');
        await writeLock(project, holderRecord(exitedPid(), 'dead-holder-token'));
        for (let level = 0; level < 16; level += 1) {
            const claim = join(
                project.projectRoot,
                `${PROJECT_INSTALL_LOCK}.tdead-holder-token.claim-${String(level)}`,
            );
            await fs.writeFile(
                claim,
                `${JSON.stringify(holderRecord(exitedPid(), `crashed-taker-${String(level)}`, 'erden.project-install-lock-claim/v1'))}\n`,
            );
            await age(claim, ELEVEN_MINUTES);
        }
        await age(join(project.projectRoot, PROJECT_INSTALL_LOCK), ELEVEN_MINUTES);
        const lease = await acquireProjectInstallLock(operations, project.projectRoot);
        expect(await lockResidue(project)).toEqual([PROJECT_INSTALL_LOCK]);
        await lease.release();
        expect(await lockResidue(project)).toEqual([]);
    });
});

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

    it.skipIf(TAKES_OVER)(
        "refuses a crashed command's lock on macOS and Windows, naming it, and installs once a person removes it",
        async () => {
            const project = await fixture('erden-install-lock-crashed-elsewhere-');
            await writeLock(project, holderRecord(exitedPid(), 'crashed-holder'));
            const { install } = services(project, makeLocalPackageStore());
            expect(await settle(install.install({ from: project.projectRoot }))).toMatchObject({
                failure: 'INSTALL_PROJECT_BUSY',
                message: namesForRemoval(PROJECT_INSTALL_LOCK),
            });
            expect(await lockResidue(project)).toEqual([PROJECT_INSTALL_LOCK]);
            await fs.rm(join(project.projectRoot, PROJECT_INSTALL_LOCK));
            expect(await settle(install.install({ from: project.projectRoot }))).toMatchObject({
                value: { outcome: 'installed' },
            });
            expect(await lockResidue(project)).toEqual([]);
        },
    );

    it.runIf(TAKES_OVER)('takes over the lock of a process that is gone, at once', async () => {
        const project = await fixture('erden-install-lock-crashed-');
        await writeLock(project, holderRecord(exitedPid(), 'crashed-holder'));
        const { install } = services(project, makeLocalPackageStore());
        expect(await settle(install.install({ from: project.projectRoot }))).toMatchObject({
            value: { outcome: 'installed' },
        });
        expect(await lockResidue(project)).toEqual([]);
    });

    it('never takes over a lock of another host, however old, and names it for removal', async () => {
        const project = await fixture('erden-install-lock-elsewhere-');
        // A process on another host: nothing here can tell whether it still runs.
        await writeLock(
            project,
            { ...holderRecord(process.pid, 'elsewhere'), host: 'another-machine:pid:[1]', hostname: 'build-02' },
            60 * 60 * 1000,
        );
        const { install } = services(project, makeLocalPackageStore());
        const refused = await settle(install.install({ from: project.projectRoot }));
        expect(refused).toMatchObject({ failure: 'INSTALL_PROJECT_BUSY' });
        const { message } = refused as { message: string };
        expect(message).toContain('another erden install is running in this project; run it again when it finishes');
        expect(message).toContain(`${PROJECT_INSTALL_LOCK} was taken by process ${String(process.pid)} on build-02`);
        expect(message).toContain(`remove ${PROJECT_INSTALL_LOCK} and run the command again`);
        expect(await heads(project)).toEqual([]);
        expect(await lockResidue(project)).toEqual([PROJECT_INSTALL_LOCK]);
        // Once the person removes it, as the message says, the install runs.
        await fs.rm(join(project.projectRoot, PROJECT_INSTALL_LOCK));
        expect(await settle(install.install({ from: project.projectRoot }))).toMatchObject({
            value: { outcome: 'installed' },
        });
        expect(await lockResidue(project)).toEqual([]);
    });

    it.runIf(TAKES_OVER)(
        'gives an abandoned lock to exactly one of two takers, and never takes a newer lock',
        async () => {
            const project = await fixture('erden-install-lock-takers-');
            await writeLock(project, holderRecord(exitedPid(), 'crashed-holder'));
            // The slow taker judges the lock gone, then stops right before linking its takeover claim.
            const { promise: atSentinel, resolve: reach } = Promise.withResolvers<undefined>();
            const { promise: go, resolve: resume } = Promise.withResolvers<undefined>();
            const slowOperations = {
                ...operations,
                link: async (
                    from: Parameters<typeof operations.link>[0],
                    to: Parameters<typeof operations.link>[1],
                ) => {
                    if (String(to).includes(`${PROJECT_INSTALL_LOCK}.tcrashed-holder.claim-`)) {
                        reach(undefined);
                        await go;
                    }
                    await operations.link(from, to);
                },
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
            expect((await lockResidue(project)).filter((name) => !name.endsWith('.new'))).toEqual([
                PROJECT_INSTALL_LOCK,
            ]);
            await fast.release();
            expect(await lockResidue(project)).toEqual([]);
        },
    );

    it.runIf(TAKES_OVER)('takes over past a claim left by a crashed taker, and waits for a live one', async () => {
        const project = await fixture('erden-install-lock-claims-');
        await writeLock(project, holderRecord(exitedPid(), 'crashed-holder'));
        function claim(level: number): string {
            return join(project.projectRoot, `${PROJECT_INSTALL_LOCK}.tcrashed-holder.claim-${String(level)}`);
        }
        function claimRecord(pid: number): string {
            return `${JSON.stringify(holderRecord(pid, 'claimer-token', 'erden.project-install-lock-claim/v1'))}\n`;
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
        await writeLock(project, holderRecord(process.pid, 'another-holder'));
        await expect(lease.assertHeld()).rejects.toMatchObject({ code: 'PROJECT_DEPENDENCY_STATE_BUSY' });
        await lease.release();
        expect(JSON.parse(await fs.readFile(path, 'utf8'))).toMatchObject({ token: 'another-holder' });
    });

    it('never takes over a lock without a readable record, and names it for removal', async () => {
        const project = await fixture('erden-install-lock-empty-');
        await writeLock(project, {}, 60 * 60 * 1000);
        await fs.writeFile(join(project.projectRoot, PROJECT_INSTALL_LOCK), '');
        await expect(acquireProjectInstallLock(operations, project.projectRoot)).rejects.toMatchObject({
            code: 'PROJECT_DEPENDENCY_STATE_BUSY',
            message: expect.stringContaining(`remove ${PROJECT_INSTALL_LOCK} and run the command again`) as unknown,
        });
    });

    it.runIf(TAKES_OVER)('leaves no record file behind a writer that crashed before linking it', async () => {
        const project = await fixture('erden-install-lock-record-file-');
        const dead = join(project.projectRoot, `${PROJECT_INSTALL_LOCK}.crashed-writer.new`);
        await fs.writeFile(dead, `${JSON.stringify(holderRecord(exitedPid(), 'crashed-writer'))}\n`);
        const partial = join(project.projectRoot, `${PROJECT_INSTALL_LOCK}.partial-writer.new`);
        await fs.writeFile(partial, '{"format":');
        await age(partial, 11 * 60 * 1000);
        const lease = await acquireProjectInstallLock(operations, project.projectRoot);
        expect(await lockResidue(project)).toEqual([PROJECT_INSTALL_LOCK]);
        await lease.release();
        expect(await lockResidue(project)).toEqual([]);
    });
});

describe('the liveness of an install lock holder', () => {
    const system = fakeSystem();
    const self = currentInstallLockHolder(system);
    const suspended = { ...self, pid: 5151, start: '888000' };

    it('is gone only for a process of this very host and boot that no longer runs', () => {
        expect(self).toMatchObject({
            host: 'fedcba9876543210fedcba9876543210:pid:[4026531836]:time:[4026531834]',
            boot: 'boot-one',
        });
        expect(installLockLiveness(self, suspended, system)).toBe('alive');
        expect(installLockLiveness(self, { ...suspended, pid: 6161 }, system)).toBe('gone');
    });

    it('is unknown, never gone, for a process of that ID with another or unreadable start time', () => {
        // A reused process ID, or a /proc showing another namespace's view (an ancestor's, with equal process-ID
        // numbers, passes the /proc/self checks): either way the lock is refused, naming the file to remove.
        expect(installLockLiveness(self, { ...suspended, start: '111' }, system)).toBe('unknown');
        const equalNumbers = fakeSystem({
            files: { '/proc/5151/stat': '5151 (other) S 1 5151 5151 0 -1 0 0 0 0 0 0 0 0 0 20 0 1 0 999 0 0' },
        });
        expect(installLockLiveness(self, suspended, equalNumbers)).toBe('unknown');
        const unreadable = {
            ...system,
            readText: (path: string) => (path === '/proc/5151/stat' ? null : system.readText(path)),
        };
        expect(installLockLiveness(self, suspended, unreadable)).toBe('unknown');
    });

    it('is unknown for another boot of the same machine ID: a reboot cannot be told from a cloned machine', () => {
        // A clone sharing the project: its holder 6161 is not in this host's process table, yet it runs.
        expect(installLockLiveness(self, { ...suspended, pid: 6161, boot: 'boot-two' }, system)).toBe('unknown');
    });

    it('is unknown across time namespaces, which see start times with other boot-time offsets', () => {
        // The holder, in another time namespace, recorded its start time with its own offset.
        const elsewhere = currentInstallLockHolder(
            fakeSystem({ links: { '/proc/self/ns/time': 'time:[4026532999]' } }),
        );
        expect(elsewhere.host).not.toBe(self.host);
        expect(installLockLiveness(self, { ...elsewhere, pid: 5151, start: '777' }, system)).toBe('unknown');
        // Where the time namespace cannot be read, nothing is proven.
        const readable = fakeSystem();
        const unreadable = {
            ...readable,
            readLink: (path: string) => (path === '/proc/self/ns/time' ? null : readable.readLink(path)),
        };
        const blind = currentInstallLockHolder(unreadable);
        expect(blind.host).toBeNull();
        expect(installLockLiveness(blind, { ...suspended, start: '111' }, unreadable)).toBe('unknown');
    });

    it('is unknown on macOS and Windows, where no host identity is proven', () => {
        for (const platform of ['darwin', 'win32'] as const) {
            const other = fakeSystem({ platform });
            const holder = currentInstallLockHolder(other);
            expect(holder.host).toBeNull();
            expect(installLockLiveness(holder, { ...holder, pid: 6161 }, other)).toBe('unknown');
            expect(installLockLiveness(self, { ...suspended, pid: 6161 }, other)).toBe('unknown');
        }
    });

    it("is unknown where /proc is an ancestor PID namespace's, not this one's", () => {
        // In a child PID namespace with the parent's /proc mounted, /proc/self is this process under the parent's
        // numbering, and /proc/<pid> addresses the parent's processes.
        const inherited = fakeSystem({
            files: { '/proc/self/stat': '90210 (node worker) S 1 1 1 0 -1 0 0 0 0 0 0 0 0 0 20 0 1 0 777000 0 0' },
        });
        expect(currentInstallLockHolder(inherited).host).toBeNull();
        expect(installLockLiveness(self, { ...suspended, start: '111' }, inherited)).toBe('unknown');
        expect(installLockLiveness(self, { ...suspended, pid: 6161 }, inherited)).toBe('unknown');
        const relinked = { ...fakeSystem(), readLink: (path: string) => (path === '/proc/self' ? '90210' : null) };
        expect(installLockLiveness(self, { ...suspended, start: '111' }, relinked)).toBe('unknown');
    });

    it.runIf(linux)('proves this process alive on this host', () => {
        const here = currentInstallLockHolder(nodeInstallLockSystem);
        expect(here.host).not.toBeNull();
        expect(installLockLiveness(here, here)).toBe('alive');
        expect(installLockLiveness(here, { ...here, pid: exitedPid() })).toBe('gone');
    });

    it('refuses a lock whose process ID now runs another process, naming the file to remove', async () => {
        const project = await fixture('erden-install-lock-reused-');
        // The crashed holder's ID is now this test's process, which started at another time.
        await writeLock(project, { ...holderRecord(process.pid, 'reused-holder'), start: '1' });
        await expect(acquireProjectInstallLock(operations, project.projectRoot)).rejects.toMatchObject({
            code: 'PROJECT_DEPENDENCY_STATE_BUSY',
            message: expect.stringContaining(`remove ${PROJECT_INSTALL_LOCK} and run the command again`) as unknown,
        });
        expect(await lockResidue(project)).toEqual([PROJECT_INSTALL_LOCK]);
    });

    it('refuses a lock of a cloned machine, naming the file to remove', async () => {
        const project = await fixture('erden-install-lock-clone-');
        await writeLock(project, { ...holderRecord(exitedPid(), 'clone-holder'), boot: 'another-boot-of-a-clone' });
        await expect(acquireProjectInstallLock(operations, project.projectRoot)).rejects.toMatchObject({
            code: 'PROJECT_DEPENDENCY_STATE_BUSY',
            message: expect.stringContaining(`remove ${PROJECT_INSTALL_LOCK} and run the command again`) as unknown,
        });
        expect(await lockResidue(project)).toEqual([PROJECT_INSTALL_LOCK]);
    });
});

describe('the project install lock meeting what it cannot read or list', () => {
    it.runIf(CHMOD_HIDES)(
        "acquires past another user's unreadable record file, removing it once it is old",
        async () => {
            const project = await fixture('erden-install-lock-unreadable-');
            const record = join(project.projectRoot, `${PROJECT_INSTALL_LOCK}.other-user.new`);
            await fs.writeFile(record, '{"format":"erden.project-install-lock/v1"}\n', { mode: 0o600 });
            await fs.chmod(record, 0o000);
            const lease = await acquireProjectInstallLock(operations, project.projectRoot);
            expect(await lockResidue(project)).toEqual([
                PROJECT_INSTALL_LOCK,
                `${PROJECT_INSTALL_LOCK}.other-user.new`,
            ]);
            await lease.release();
            await age(record, ELEVEN_MINUTES);
            const later = await acquireProjectInstallLock(operations, project.projectRoot);
            expect(await lockResidue(project)).toEqual([PROJECT_INSTALL_LOCK]);
            await later.release();
            expect(await lockResidue(project)).toEqual([]);
        },
    );

    it('removes the lock it linked when removing its own record file then fails', async () => {
        const project = await fixture('erden-install-lock-eio-');
        let failed = false;
        const failing = {
            ...operations,
            unlink: async (path: Parameters<typeof operations.unlink>[0]) => {
                if (!failed && String(path).endsWith('.new')) {
                    const linked = await fs.lstat(join(project.projectRoot, PROJECT_INSTALL_LOCK)).catch(() => null);
                    if (linked !== null) {
                        failed = true;
                        throw Object.assign(new Error('i/o error'), { code: 'EIO' });
                    }
                }
                await operations.unlink(path);
            },
        };
        await expect(acquireProjectInstallLock(failing, project.projectRoot)).rejects.toMatchObject({ code: 'EIO' });
        expect(failed).toBe(true);
        // The lock is gone; only the record file it could not remove is left, for a later sweep.
        const left = await lockResidue(project);
        expect(left).not.toContain(PROJECT_INSTALL_LOCK);
        expect(left.length).toBe(1);
        expect(left.every((name) => name.endsWith('.new'))).toBe(true);
        const lease = await acquireProjectInstallLock(operations, project.projectRoot);
        await lease.release();
    });

    it.runIf(CHMOD_HIDES)('refuses an unreadable lock, naming it for removal', async () => {
        const project = await fixture('erden-install-lock-unreadable-lock-');
        await writeLock(project, holderRecord(exitedPid(), 'other-user'));
        await fs.chmod(join(project.projectRoot, PROJECT_INSTALL_LOCK), 0o000);
        await expect(acquireProjectInstallLock(operations, project.projectRoot)).rejects.toMatchObject({
            code: 'PROJECT_DEPENDENCY_STATE_BUSY',
            message: expect.stringContaining(`remove ${PROJECT_INSTALL_LOCK} and run the command again`) as unknown,
        });
        expect(await lockResidue(project)).toEqual([PROJECT_INSTALL_LOCK]);
    });

    it.runIf(TAKES_OVER && CHMOD_HIDES)('refuses past an unreadable claim, naming it for removal', async () => {
        const project = await fixture('erden-install-lock-unreadable-claim-');
        await writeLock(project, holderRecord(exitedPid(), 'dead-holder-token'));
        const claim = `${PROJECT_INSTALL_LOCK}.tdead-holder-token.claim-0`;
        await fs.writeFile(
            join(project.projectRoot, claim),
            `${JSON.stringify(holderRecord(exitedPid(), 'other-user', 'erden.project-install-lock-claim/v1'))}\n`,
        );
        await fs.chmod(join(project.projectRoot, claim), 0o000);
        await expect(acquireProjectInstallLock(operations, project.projectRoot)).rejects.toMatchObject({
            code: 'PROJECT_DEPENDENCY_STATE_BUSY',
            message: expect.stringContaining(`remove ${claim} and run the command again`) as unknown,
        });
        expect(await lockResidue(project)).toEqual([PROJECT_INSTALL_LOCK, claim]);
    });

    it('removes the lock it created when anything after creating it fails', async () => {
        const project = await fixture('erden-install-lock-unlistable-');
        const unlistable = {
            ...operations,
            opendir: (() =>
                Promise.reject(
                    Object.assign(new Error('permission denied'), { code: 'EACCES' }),
                )) as typeof operations.opendir,
        };
        await expect(acquireProjectInstallLock(unlistable, project.projectRoot)).rejects.toMatchObject({
            code: 'EACCES',
        });
        expect(await lockResidue(project)).toEqual([]);
        const lease = await acquireProjectInstallLock(operations, project.projectRoot);
        await lease.release();
        expect(await lockResidue(project)).toEqual([]);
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
                // Where liveness is proven, the running install is alive; elsewhere it cannot be checked, so the
                // refusal also names the lock and how to remove it once that process is known to have stopped.
                message: TAKES_OVER
                    ? 'another erden install is running in this project; run it again when it finishes'
                    : namesForRemoval(PROJECT_INSTALL_LOCK),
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
        await writeLock(project, holderRecord(process.pid, 'another-holder'));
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
