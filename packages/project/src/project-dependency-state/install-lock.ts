import type { BigIntStats } from 'node:fs';
import type { FileHandle } from 'node:fs/promises';
import { hostname } from 'node:os';
import { join } from 'node:path';

import { Context } from 'effect';

import { ProjectDependencyStateError } from './errors.js';
import type { ProjectDependencyStateNodeOperations } from './filesystem.js';

/**
 * The per-project install lock: `.erden.install-lock.json` in the project root. Every Erden command that changes a
 * project's dependency state or install (install, add, remove, update) holds it from reading the manifest and
 * erden.lock until its install is registered and materialized, so two of them never interleave on one project. Its
 * name starts with neither `.erden.dependencies.` (a dependency-state transaction) nor `.erden.stage-` or
 * `.erden.backup-` (a materialization transaction), so released CLIs, which do not know it, ignore it.
 *
 * The protocol is written as step functions (generators that yield one filesystem call at a time), run against the
 * real filesystem by {@link acquireProjectInstallLock} and against an in-memory one by the model-checking test, which
 * enumerates the interleavings of several takers, holders and crashes.
 *
 * - A lock is created only with an exclusive create, and removed only by its holder (release) or by the one taker that
 *   holds the top takeover claim of that very lock. Nothing is ever renamed over the lock or moved, so the lock path
 *   changes only when the file it names is removed by the one process allowed to remove that file.
 * - A takeover claim is `.erden.install-lock.json.<key>.claim-<level>`, created exclusively. `<key>` names the lock
 *   judged abandoned by its record's nonce (or, for a lock whose record was never written, by inode and mtime). A
 *   taker that finds a claim of that key takes the next level only if the claim's own holder is gone (the same rule
 *   as for a lock); after taking it, it re-reads the lock and removes it only if it is still the very file judged
 *   abandoned (device, inode, mtime and nonce). Then every claim of that key is garbage (the judged file never comes
 *   back: new locks are new files), and it is removed.
 * - A holder checks it still holds its lock (device, inode and nonce) before every irreversible step: each
 *   dependency-state recheck and write ({@link HeldProjectInstallLock}), which run before writing the manifest and
 *   erden.lock, before registering in the store and before materializing .erden, and at release, which removes the
 *   lock only if it is still its own.
 */
export const PROJECT_INSTALL_LOCK = '.erden.install-lock.json';

/**
 * How long a lock or claim may go unchanged before it counts as abandoned whoever holds it: the store's rule for its
 * own abandoned stages. A holder touches its lock every {@link PROJECT_INSTALL_LOCK_HEARTBEAT_MILLISECONDS}, however
 * long its install runs; a claim lives for a few filesystem calls.
 */
export const STALE_PROJECT_INSTALL_LOCK_MILLISECONDS = 10 * 60 * 1000;

export const PROJECT_INSTALL_LOCK_HEARTBEAT_MILLISECONDS = 60 * 1000;

const LOCK_FORMAT = 'erden.project-install-lock/v1';
const CLAIM_FORMAT = 'erden.project-install-lock-claim/v1';
const MAX_LOCK_BYTES = 4096;
/** Takeover claims of one lock beyond this many levels (each left by a crashed taker) are refused as busy. */
const MAX_CLAIM_LEVEL = 15;
const SAFE_TOKEN = /^[0-9A-Za-z_-]{8,128}$/u;
const CLAIM_NAME = /^\.erden\.install-lock\.json\.([0-9A-Za-z_-]+)\.claim-([0-9]{1,2})$/u;

interface LockRecord {
    readonly format: string;
    readonly token: string;
    readonly pid: number;
    readonly hostname: string;
}

/** What the lock protocol learns about a file: enough to tell it apart from any other file at the same path. */
export interface InstallLockFileIdentity {
    readonly dev: bigint;
    readonly ino: bigint;
    readonly mtimeNs: bigint;
    readonly isFile: boolean;
}

/** An open file, opaque to the protocol. */
export type InstallLockHandle = object;

/**
 * One filesystem call of the protocol. Results: `open` a handle; `read` the file's first bytes; `fstat` and `lstat`
 * an identity (`lstat` null when absent); `unlink` whether it removed a file; `list` the directory's names. A failed
 * call is thrown into the step function with its errno code.
 */
export type InstallLockStep =
    | Readonly<{ op: 'open'; path: string; flags: 'wx' | 'r' }>
    | Readonly<{ op: 'read'; handle: InstallLockHandle }>
    | Readonly<{ op: 'write'; handle: InstallLockHandle; bytes: Uint8Array }>
    | Readonly<{ op: 'sync'; handle: InstallLockHandle }>
    | Readonly<{ op: 'fstat'; handle: InstallLockHandle }>
    | Readonly<{ op: 'close'; handle: InstallLockHandle }>
    | Readonly<{ op: 'lstat'; path: string }>
    | Readonly<{ op: 'unlink'; path: string }>
    | Readonly<{ op: 'list'; path: string }>;

export type InstallLockSteps<Value> = Generator<InstallLockStep, Value, unknown>;

/** Everything the protocol needs besides the filesystem. */
export interface InstallLockContext {
    readonly projectRoot: string;
    readonly token: () => string;
    readonly pid: number;
    readonly hostname: string;
    readonly now: () => number;
    /** Whether a process with this ID runs on this host. */
    readonly processRuns: (pid: number) => boolean;
}

/** The lock a holder created: its file and its record's nonce. */
export interface HeldInstallLock {
    readonly dev: bigint;
    readonly ino: bigint;
    readonly token: string;
}

interface Judged {
    readonly identity: InstallLockFileIdentity;
    readonly record: LockRecord | null;
}

export interface ProjectInstallLease {
    readonly projectRoot: string;
    /** Fails with PROJECT_DEPENDENCY_STATE_BUSY unless the lock is still this lease's. */
    readonly assertHeld: () => Promise<void>;
    /** Removes the lock if it is still this lease's. */
    readonly release: () => Promise<void>;
}

function busy(): ProjectDependencyStateError {
    return new ProjectDependencyStateError(
        'PROJECT_DEPENDENCY_STATE_BUSY',
        'another erden install is running in this project; run it again when it finishes',
    );
}

function lost(): ProjectDependencyStateError {
    return new ProjectDependencyStateError(
        'PROJECT_DEPENDENCY_STATE_BUSY',
        'This command no longer holds the project install lock (another erden command took it over); run it again',
    );
}

function errorCode(error: unknown): string | undefined {
    return (error as NodeJS.ErrnoException | null)?.code;
}

function* call(step: InstallLockStep): InstallLockSteps<unknown> {
    return yield step;
}

function* openFile(path: string, flags: 'wx' | 'r'): InstallLockSteps<InstallLockHandle> {
    return (yield* call({ op: 'open', path, flags })) as InstallLockHandle;
}

function* fstat(handle: InstallLockHandle): InstallLockSteps<InstallLockFileIdentity> {
    return (yield* call({ op: 'fstat', handle })) as InstallLockFileIdentity;
}

function* lstat(path: string): InstallLockSteps<InstallLockFileIdentity | null> {
    return (yield* call({ op: 'lstat', path })) as InstallLockFileIdentity | null;
}

function* unlink(path: string): InstallLockSteps<boolean> {
    return (yield* call({ op: 'unlink', path })) as boolean;
}

function* list(path: string): InstallLockSteps<ReadonlyArray<string>> {
    return (yield* call({ op: 'list', path })) as ReadonlyArray<string>;
}

function* closeQuietly(handle: InstallLockHandle): InstallLockSteps<void> {
    try {
        yield* call({ op: 'close', handle });
    } catch {
        // Closing a file this protocol only read or already synced loses nothing.
    }
}

function decodeRecord(bytes: Uint8Array, format: string): LockRecord | null {
    try {
        const value = JSON.parse(new TextDecoder('utf-8', { fatal: true }).decode(bytes)) as Partial<LockRecord>;
        return value.format === format &&
            typeof value.token === 'string' &&
            SAFE_TOKEN.test(value.token) &&
            Number.isSafeInteger(value.pid) &&
            (value.pid as number) > 0 &&
            typeof value.hostname === 'string'
            ? (value as LockRecord)
            : null;
    } catch {
        return null;
    }
}

function encodeRecord(context: InstallLockContext, format: string, token: string): Uint8Array {
    const record: LockRecord = { format, token, pid: context.pid, hostname: context.hostname };
    return new TextEncoder().encode(`${JSON.stringify(record)}\n`);
}

/** Reads a file's identity and record through one handle, so both are of the same file; null when absent. */
function* readJudged(path: string, format: string): InstallLockSteps<Judged | null> {
    let handle: InstallLockHandle;
    try {
        handle = yield* openFile(path, 'r');
    } catch (error) {
        if (errorCode(error) === 'ENOENT') {
            return null;
        }
        throw error;
    }
    try {
        const identity = yield* fstat(handle);
        const bytes = (yield* call({ op: 'read', handle })) as Uint8Array;
        return { identity, record: decodeRecord(bytes, format) };
    } finally {
        yield* closeQuietly(handle);
    }
}

/**
 * Abandoned: its holder is known to be gone (same host, no such process), or it has not been touched for
 * {@link STALE_PROJECT_INSTALL_LOCK_MILLISECONDS}. A file still being written (no record yet) is young, so live.
 */
function abandoned(judged: Judged, context: InstallLockContext): boolean {
    if (context.now() - Number(judged.identity.mtimeNs / 1_000_000n) >= STALE_PROJECT_INSTALL_LOCK_MILLISECONDS) {
        return true;
    }
    const { record } = judged;
    return record !== null && record.hostname === context.hostname && !context.processRuns(record.pid);
}

function sameJudged(left: Judged, right: Judged): boolean {
    return (
        left.identity.dev === right.identity.dev &&
        left.identity.ino === right.identity.ino &&
        left.identity.mtimeNs === right.identity.mtimeNs &&
        (left.record?.token ?? null) === (right.record?.token ?? null)
    );
}

function claimKey(judged: Judged): string {
    return judged.record === null
        ? `i${judged.identity.ino.toString()}-${judged.identity.mtimeNs.toString()}`
        : `t${judged.record.token}`;
}

/** Removes `path` if it still names the file `identity` was taken from. */
function* removeIfSame(path: string, identity: InstallLockFileIdentity): InstallLockSteps<void> {
    const current = yield* lstat(path);
    if (current !== null && current.dev === identity.dev && current.ino === identity.ino) {
        yield* unlink(path);
    }
}

/** Creates `path` exclusively with a record of `format` and `token`; on any failure removes what it created. */
function* createRecord(
    context: InstallLockContext,
    path: string,
    format: string,
    token: string,
): InstallLockSteps<InstallLockFileIdentity> {
    const handle = yield* openFile(path, 'wx');
    let created: InstallLockFileIdentity | undefined;
    try {
        created = yield* fstat(handle);
        yield* call({ op: 'write', handle, bytes: encodeRecord(context, format, token) });
        yield* call({ op: 'sync', handle });
    } catch (error) {
        yield* closeQuietly(handle);
        if (created !== undefined) {
            // A lock or claim whose record could not be written would otherwise stay live for ten minutes.
            yield* removeIfSame(path, created);
        }
        throw error;
    }
    yield* closeQuietly(handle);
    return created;
}

/**
 * Removes `judged`, the lock judged abandoned, if this taker wins the top claim of it. Returns when the caller should
 * try to create the lock again; throws busy when another live taker is at work.
 */
function* takeOver(context: InstallLockContext, judged: Judged): InstallLockSteps<void> {
    const root = context.projectRoot;
    const key = claimKey(judged);
    const prefix = `${PROJECT_INSTALL_LOCK}.${key}.claim-`;
    let top = -1;
    for (const name of yield* list(root)) {
        const match = CLAIM_NAME.exec(name);
        if (match !== null && match[1] === key) {
            top = Math.max(top, Number(match[2]));
        }
    }
    if (top >= 0) {
        const holder = yield* readJudged(join(root, `${prefix}${String(top)}`), CLAIM_FORMAT);
        if (holder === null) {
            // Removed meanwhile: only after the judged lock went, so try again.
            return;
        }
        if (!abandoned(holder, context)) {
            throw busy();
        }
    }
    const level = top + 1;
    if (level > MAX_CLAIM_LEVEL) {
        throw busy();
    }
    try {
        yield* createRecord(context, join(root, `${prefix}${String(level)}`), CLAIM_FORMAT, context.token());
    } catch (error) {
        if (errorCode(error) === 'EEXIST') {
            throw busy();
        }
        throw error;
    }
    const lockPath = join(root, PROJECT_INSTALL_LOCK);
    const current = yield* readJudged(lockPath, LOCK_FORMAT);
    if (current !== null && sameJudged(current, judged)) {
        yield* unlink(lockPath);
    }
    // The judged lock is gone (now, or before this claim): it never comes back, so every claim of it is garbage.
    for (const name of yield* list(root)) {
        if (name.startsWith(prefix) && CLAIM_NAME.test(name)) {
            yield* unlink(join(root, name));
        }
    }
}

/**
 * Takes the project's install lock: the steps of {@link acquireProjectInstallLock}. Throws
 * PROJECT_DEPENDENCY_STATE_BUSY while another live command holds it or is taking it over.
 */
export function* acquireInstallLockSteps(context: InstallLockContext): InstallLockSteps<HeldInstallLock> {
    const root = context.projectRoot;
    const lockPath = join(root, PROJECT_INSTALL_LOCK);
    for (let attempt = 0; attempt < 3; attempt += 1) {
        const token = context.token();
        let created: InstallLockFileIdentity;
        try {
            created = yield* createRecord(context, lockPath, LOCK_FORMAT, token);
        } catch (error) {
            if (errorCode(error) !== 'EEXIST') {
                throw error;
            }
            const existing = yield* lstat(lockPath);
            if (existing === null) {
                continue;
            }
            if (!existing.isFile) {
                throw new ProjectDependencyStateError(
                    'PROJECT_DEPENDENCY_STATE_BUSY',
                    `The project install lock ${PROJECT_INSTALL_LOCK} is not a file; remove it`,
                );
            }
            const judged = yield* readJudged(lockPath, LOCK_FORMAT);
            if (judged === null) {
                continue;
            }
            if (!abandoned(judged, context)) {
                throw busy();
            }
            yield* takeOver(context, judged);
            continue;
        }
        // While this lock is live, every lock any other claim names is gone: those claims are garbage.
        const ownKey = `t${token}`;
        for (const name of yield* list(root)) {
            const match = CLAIM_NAME.exec(name);
            if (match !== null && match[1] !== ownKey) {
                yield* unlink(join(root, name));
            }
        }
        return { dev: created.dev, ino: created.ino, token };
    }
    throw busy();
}

/** Whether the lock path still names `held`: the same file, with the same nonce. */
export function* holdsInstallLockSteps(context: InstallLockContext, held: HeldInstallLock): InstallLockSteps<boolean> {
    const lockPath = join(context.projectRoot, PROJECT_INSTALL_LOCK);
    const current = yield* lstat(lockPath);
    if (current === null || current.dev !== held.dev || current.ino !== held.ino) {
        return false;
    }
    const judged = yield* readJudged(lockPath, LOCK_FORMAT);
    return (
        judged !== null &&
        judged.identity.dev === held.dev &&
        judged.identity.ino === held.ino &&
        judged.record?.token === held.token
    );
}

/** Removes the lock if it is still `held`. */
export function* releaseInstallLockSteps(context: InstallLockContext, held: HeldInstallLock): InstallLockSteps<void> {
    if (yield* holdsInstallLockSteps(context, held)) {
        yield* unlink(join(context.projectRoot, PROJECT_INSTALL_LOCK));
    }
}

function identityOf(stats: BigIntStats): InstallLockFileIdentity {
    return { dev: stats.dev, ino: stats.ino, mtimeNs: stats.mtimeNs, isFile: stats.isFile() };
}

async function perform(operations: ProjectDependencyStateNodeOperations, step: InstallLockStep): Promise<unknown> {
    switch (step.op) {
        case 'open':
            return await operations.open(step.path, step.flags, 0o644);
        case 'read': {
            const buffer = new Uint8Array(MAX_LOCK_BYTES);
            const { bytesRead } = await operations.read(step.handle as FileHandle, buffer, 0, buffer.byteLength, 0);
            return buffer.subarray(0, bytesRead);
        }
        case 'write': {
            let offset = 0;
            while (offset < step.bytes.byteLength) {
                const { bytesWritten } = await operations.write(
                    step.handle as FileHandle,
                    step.bytes,
                    offset,
                    step.bytes.byteLength - offset,
                );
                offset += bytesWritten;
            }
            return undefined;
        }
        case 'sync':
            await operations.sync(step.handle as FileHandle);
            return undefined;
        case 'fstat':
            return identityOf(await operations.stat(step.handle as FileHandle));
        case 'close':
            await operations.close(step.handle as FileHandle);
            return undefined;
        case 'lstat':
            try {
                return identityOf(await operations.lstat(step.path, { bigint: true }));
            } catch (error) {
                if (errorCode(error) === 'ENOENT') {
                    return null;
                }
                throw error;
            }
        case 'unlink':
            try {
                await operations.unlink(step.path);
                return true;
            } catch (error) {
                if (errorCode(error) === 'ENOENT') {
                    return false;
                }
                throw error;
            }
        case 'list': {
            const names: string[] = [];
            for await (const entry of await operations.opendir(step.path)) {
                names.push(entry.name);
            }
            return names;
        }
    }
}

/** Runs protocol steps against the filesystem. */
async function drive<Value>(
    operations: ProjectDependencyStateNodeOperations,
    steps: InstallLockSteps<Value>,
): Promise<Value> {
    let next = steps.next();
    while (next.done !== true) {
        let result: unknown;
        let failure: { readonly error: unknown } | undefined;
        try {
            result = await perform(operations, next.value);
        } catch (error) {
            failure = { error };
        }
        next = failure === undefined ? steps.next(result) : steps.throw(failure.error);
    }
    return next.value;
}

/** Whether a process with this ID runs on this host (another user's counts as running). */
function processRuns(pid: number): boolean {
    try {
        process.kill(pid, 0);
        return true;
    } catch (error) {
        return errorCode(error) !== 'ESRCH';
    }
}

/**
 * The lease of the command running inside ProjectDependencyStateServiceShape.exclusive. Every dependency-state recheck
 * and write in it first checks that the lease still holds the lock, so a command that lost its lock stops before its
 * next irreversible step.
 */
export const HeldProjectInstallLock = Context.Service<ProjectInstallLease>('@erden/project/HeldProjectInstallLock');

export interface AcquireProjectInstallLockOptions {
    readonly now?: () => number;
}

/**
 * Takes the project's install lock, or fails with PROJECT_DEPENDENCY_STATE_BUSY while another live command holds it.
 * The lease touches the lock every {@link PROJECT_INSTALL_LOCK_HEARTBEAT_MILLISECONDS} while it holds it.
 */
export async function acquireProjectInstallLock(
    operations: ProjectDependencyStateNodeOperations,
    projectRoot: string,
    options: AcquireProjectInstallLockOptions = {},
): Promise<ProjectInstallLease> {
    const context: InstallLockContext = Object.freeze({
        projectRoot,
        token: () => operations.token(),
        pid: process.pid,
        hostname: hostname(),
        now: options.now ?? Date.now,
        processRuns,
    });
    const held = await drive(operations, acquireInstallLockSteps(context));
    const lockPath = join(projectRoot, PROJECT_INSTALL_LOCK);
    async function holds(): Promise<boolean> {
        return await drive(operations, holdsInstallLockSteps(context, held)).catch(() => false);
    }
    let beating: Promise<void> = Promise.resolve();
    const heartbeat = setInterval(() => {
        beating = (async () => {
            if (await holds()) {
                const at = new Date();
                await operations.utimes(lockPath, at, at).catch(() => undefined);
            }
        })();
    }, PROJECT_INSTALL_LOCK_HEARTBEAT_MILLISECONDS);
    heartbeat.unref();
    let released = false;
    return Object.freeze({
        projectRoot,
        assertHeld: async () => {
            if (released || !(await holds())) {
                throw lost();
            }
        },
        release: async () => {
            if (released) {
                return;
            }
            released = true;
            clearInterval(heartbeat);
            await beating;
            await drive(operations, releaseInstallLockSteps(context, held)).catch(() => undefined);
        },
    });
}
