import { readFileSync, readlinkSync, type BigIntStats } from 'node:fs';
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
 * enumerates the interleavings of several takers, holders, crashes and suspensions.
 *
 * - A lock or claim is written completely to a file of its own (`.erden.install-lock.json.<token>.new`) and then
 *   linked to its name, which fails if the name exists: it never exists without its whole record.
 * - Its record names its holder: host, boot, process ID and the process's start time ({@link currentInstallLockHolder}).
 *   A lock or claim may be taken over only when its holder is provably gone: on this very host (same machine ID, PID
 *   and time namespaces, and boot ID), no process of its ID. A live process is never taken over, however long it is
 *   suspended or slow. One whose liveness cannot be proven (another host or boot, a cloned machine, macOS, Windows, a
 *   process of its ID with another start time, a foreign /proc) is never taken over
 *   automatically: the refusal names it and says which file to remove once it is known to be gone. Age plays no part.
 * - A lock is removed only by its holder (release) or by the one taker that holds the top takeover claim of that very
 *   lock. Nothing is ever renamed over the lock, so the lock path changes only when the one process allowed to remove
 *   its file does so.
 * - A takeover claim is `.erden.install-lock.json.<key>.claim-<level>`, where `<key>` names the lock judged gone by
 *   its record's nonce. A taker that finds claims of that key takes the next level only if the top claim's holder is
 *   gone (the holders of the levels below were judged gone before it). Holding the top claim, it re-reads the lock and
 *   removes it only if it is still the very file judged gone (device, inode, mtime and nonce). Then every claim of that
 *   key is garbage (the judged file never comes back: new locks are new files), and it removes them all.
 * - A holder checks it still holds its lock (device, inode and nonce) before every irreversible step: each
 *   dependency-state recheck and write ({@link HeldProjectInstallLock}), which run before writing the manifest and
 *   erden.lock, before registering in the store and before materializing .erden, and at release, which removes the
 *   lock only if it is still its own.
 */
export const PROJECT_INSTALL_LOCK = '.erden.install-lock.json';

/**
 * A record file (`.new`) not yet linked as a lock or claim is removed once its writer is gone, or once it is this old
 * (a crash while writing it leaves no record to tell). Removing one still in use only fails that one acquisition.
 */
export const STALE_PROJECT_INSTALL_LOCK_RECORD_MILLISECONDS = 10 * 60 * 1000;

const LOCK_FORMAT = 'erden.project-install-lock/v1';
const CLAIM_FORMAT = 'erden.project-install-lock-claim/v1';
const MAX_LOCK_BYTES = 4096;
const SAFE_TOKEN = /^[0-9A-Za-z_-]{8,128}$/u;
const CLAIM_NAME = /^\.erden\.install-lock\.json\.([0-9A-Za-z_-]+)\.claim-([0-9]{1,9})$/u;
const RECORD_NAME = /^\.erden\.install-lock\.json\.([0-9A-Za-z_-]+)\.new$/u;

/** Who holds a lock or claim. `host`, `boot` and `start` are null where the platform cannot tell them. */
export interface InstallLockHolder {
    /** The machine and process-ID namespace the process ID belongs to; null when unknown. */
    readonly host: string | null;
    /** The boot of that machine; null when unknown. */
    readonly boot: string | null;
    readonly pid: number;
    /** When the process started (clock ticks after boot); null when unknown. */
    readonly start: string | null;
    /** For people only. */
    readonly hostname: string;
}

interface LockRecord extends InstallLockHolder {
    readonly format: string;
    readonly token: string;
    /** For people only: when the lock or claim was taken. */
    readonly since: string;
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
    | Readonly<{ op: 'link'; from: string; to: string }>
    | Readonly<{ op: 'list'; path: string }>;

export type InstallLockSteps<Value> = Generator<InstallLockStep, Value, unknown>;

/** Whether a recorded holder is provably gone, still running, or beyond what this process can tell. */
export type InstallLockLiveness = 'gone' | 'alive' | 'unknown';

/** Everything the protocol needs besides the filesystem. */
export interface InstallLockContext {
    readonly projectRoot: string;
    readonly token: () => string;
    readonly holder: InstallLockHolder;
    readonly now: () => number;
    readonly liveness: (holder: InstallLockHolder) => InstallLockLiveness;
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

const BUSY = 'another erden install is running in this project; run it again when it finishes';

function busy(): ProjectDependencyStateError {
    return new ProjectDependencyStateError('PROJECT_DEPENDENCY_STATE_BUSY', BUSY);
}

/** Busy, naming a holder this process cannot check, and the file to remove once it is known to be gone. */
function busyUnchecked(name: string, record: LockRecord | null): ProjectDependencyStateError {
    const holder =
        record === null
            ? `${name} holds no record this Erden can read`
            : `${name} was taken by process ${String(record.pid)} on ${record.hostname} at ${record.since}, which Erden cannot check from this machine`;
    return new ProjectDependencyStateError(
        'PROJECT_DEPENDENCY_STATE_BUSY',
        `${BUSY}. ${holder}; if you know that process has stopped, remove ${name} and run the command again`,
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

function nullableText(value: unknown): value is string | null {
    return value === null || (typeof value === 'string' && value.length > 0 && value.length <= 512);
}

function decodeRecord(bytes: Uint8Array, formats: ReadonlyArray<string>): LockRecord | null {
    try {
        const value = JSON.parse(new TextDecoder('utf-8', { fatal: true }).decode(bytes)) as Partial<LockRecord>;
        return typeof value.format === 'string' &&
            formats.includes(value.format) &&
            typeof value.token === 'string' &&
            SAFE_TOKEN.test(value.token) &&
            Number.isSafeInteger(value.pid) &&
            (value.pid as number) > 0 &&
            typeof value.hostname === 'string' &&
            typeof value.since === 'string' &&
            nullableText(value.host) &&
            nullableText(value.boot) &&
            nullableText(value.start)
            ? (value as LockRecord)
            : null;
    } catch {
        return null;
    }
}

function encodeRecord(context: InstallLockContext, format: string, token: string): Uint8Array {
    const { host, boot, pid, start, hostname: name } = context.holder;
    const record: LockRecord = {
        format,
        token,
        pid,
        hostname: name,
        host,
        boot,
        start,
        since: new Date(context.now()).toISOString(),
    };
    return new TextEncoder().encode(`${JSON.stringify(record)}\n`);
}

/** The identity of a file that exists but cannot be read: equal to no file's. */
const UNREADABLE: InstallLockFileIdentity = Object.freeze({ dev: -1n, ino: -1n, mtimeNs: -1n, isFile: false });

/**
 * Reads a file's identity and record through one handle, so both are of the same file; null when absent. A file that
 * cannot be read (EACCES, say) has no record and an identity equal to no file's: its holder is unknown.
 */
function* readJudged(path: string, formats: ReadonlyArray<string>): InstallLockSteps<Judged | null> {
    let handle: InstallLockHandle;
    try {
        handle = yield* openFile(path, 'r');
    } catch (error) {
        return errorCode(error) === 'ENOENT' ? null : { identity: UNREADABLE, record: null };
    }
    try {
        const identity = yield* fstat(handle);
        const bytes = (yield* call({ op: 'read', handle })) as Uint8Array;
        return { identity, record: decodeRecord(bytes, formats) };
    } catch {
        return { identity: UNREADABLE, record: null };
    } finally {
        yield* closeQuietly(handle);
    }
}

function livenessOf(judged: Judged, context: InstallLockContext): InstallLockLiveness {
    return judged.record === null ? 'unknown' : context.liveness(judged.record);
}

function sameJudged(left: Judged, right: Judged): boolean {
    return (
        left.identity.dev === right.identity.dev &&
        left.identity.ino === right.identity.ino &&
        left.identity.mtimeNs === right.identity.mtimeNs &&
        (left.record?.token ?? null) === (right.record?.token ?? null)
    );
}

/**
 * Writes a record of `format` and `token` to a file of its own, then links it to `path` (failing with EEXIST if
 * `path` exists), so `path` never exists without its whole record. The file of its own is removed in any case.
 */
function* publishRecord(
    context: InstallLockContext,
    path: string,
    format: string,
    token: string,
): InstallLockSteps<InstallLockFileIdentity> {
    // Its name carries this command's own token: no other file is ever at it.
    const own = join(context.projectRoot, `${PROJECT_INSTALL_LOCK}.${token}.new`);
    const handle = yield* openFile(own, 'wx');
    let created: InstallLockFileIdentity;
    try {
        created = yield* fstat(handle);
        yield* call({ op: 'write', handle, bytes: encodeRecord(context, format, token) });
        yield* call({ op: 'sync', handle });
    } catch (error) {
        yield* closeQuietly(handle);
        yield* unlink(own);
        throw error;
    }
    yield* closeQuietly(handle);
    try {
        yield* call({ op: 'link', from: own, to: path });
    } catch (error) {
        try {
            yield* unlink(own);
        } catch {
            // Left to a later sweep, which removes record files once they are old.
        }
        throw error;
    }
    try {
        yield* unlink(own);
    } catch (error) {
        // Published but failing: remove what it published, as a release does, so nothing it made outlives it.
        yield* removeIfOwnSteps(path, [format], { dev: created.dev, ino: created.ino, token });
        throw error;
    }
    return created;
}

/**
 * Removes `judged`, the lock judged gone, if this taker wins the top claim of it. Returns when the caller should try
 * to create the lock again; throws busy when another taker that is not provably gone is at work.
 */
function* takeOver(context: InstallLockContext, judged: Judged, token: string): InstallLockSteps<void> {
    const root = context.projectRoot;
    const prefix = `${PROJECT_INSTALL_LOCK}.t${token}.claim-`;
    let top = -1;
    for (const name of yield* list(root)) {
        const match = CLAIM_NAME.exec(name);
        if (match !== null && match[1] === `t${token}`) {
            top = Math.max(top, Number(match[2]));
        }
    }
    if (top >= 0) {
        const name = `${prefix}${String(top)}`;
        const holder = yield* readJudged(join(root, name), [CLAIM_FORMAT]);
        if (holder === null) {
            // Removed meanwhile: only after the judged lock went, so try again.
            return;
        }
        const state = livenessOf(holder, context);
        if (state === 'unknown') {
            throw busyUnchecked(name, holder.record);
        }
        if (state === 'alive') {
            throw busy();
        }
    }
    try {
        yield* publishRecord(context, join(root, `${prefix}${String(top + 1)}`), CLAIM_FORMAT, context.token());
    } catch (error) {
        if (errorCode(error) === 'EEXIST' || errorCode(error) === 'ENOENT') {
            throw busy();
        }
        throw error;
    }
    const lockPath = join(root, PROJECT_INSTALL_LOCK);
    const current = yield* readJudged(lockPath, [LOCK_FORMAT]);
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
 * Removes claims of other locks (gone while this lock is live) and record files left by gone or old writers. A record
 * file it cannot read (another user's, say) is judged by its age alone, and one it cannot remove is left: neither
 * fails the acquisition.
 */
function* sweep(context: InstallLockContext, ownToken: string): InstallLockSteps<void> {
    const root = context.projectRoot;
    for (const name of yield* list(root)) {
        const claim = CLAIM_NAME.exec(name);
        const own = RECORD_NAME.exec(name);
        if ((claim === null || claim[1] === `t${ownToken}`) && (own === null || own[1] === ownToken)) {
            continue;
        }
        const path = join(root, name);
        try {
            if (claim !== null) {
                yield* unlink(path);
                continue;
            }
            const found = yield* lstat(path);
            if (found === null) {
                continue;
            }
            const age = context.now() - Number(found.mtimeNs / 1_000_000n);
            if (age >= STALE_PROJECT_INSTALL_LOCK_RECORD_MILLISECONDS) {
                yield* unlink(path);
                continue;
            }
            const judged = yield* readJudged(path, [LOCK_FORMAT, CLAIM_FORMAT]);
            if (judged !== null && livenessOf(judged, context) === 'gone') {
                yield* unlink(path);
            }
        } catch {
            // Unreadable or not removable: left for a later sweep, or for a person.
        }
    }
}

/**
 * Takes the project's install lock: the steps of {@link acquireProjectInstallLock}. Throws
 * PROJECT_DEPENDENCY_STATE_BUSY while another command that is not provably gone holds it or is taking it over.
 */
export function* acquireInstallLockSteps(context: InstallLockContext): InstallLockSteps<HeldInstallLock> {
    const root = context.projectRoot;
    const lockPath = join(root, PROJECT_INSTALL_LOCK);
    for (let attempt = 0; attempt < 3; attempt += 1) {
        const token = context.token();
        let created: InstallLockFileIdentity;
        try {
            created = yield* publishRecord(context, lockPath, LOCK_FORMAT, token);
        } catch (error) {
            if (errorCode(error) === 'ENOENT') {
                // Its own record file was swept while it was suspended: start again.
                continue;
            }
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
            const judged = yield* readJudged(lockPath, [LOCK_FORMAT]);
            if (judged === null) {
                continue;
            }
            const state = livenessOf(judged, context);
            if (state === 'unknown' || judged.record === null) {
                throw busyUnchecked(PROJECT_INSTALL_LOCK, judged.record);
            }
            if (state === 'alive') {
                throw busy();
            }
            yield* takeOver(context, judged, judged.record.token);
            continue;
        }
        const held = { dev: created.dev, ino: created.ino, token };
        try {
            yield* sweep(context, token);
        } catch (error) {
            // Nothing past creating the lock may leave it behind.
            yield* releaseInstallLockSteps(context, held);
            throw error;
        }
        return held;
    }
    throw busy();
}

/** Whether `path` names `held`: the same file, with the same nonce. */
function* namesSteps(path: string, formats: ReadonlyArray<string>, held: HeldInstallLock): InstallLockSteps<boolean> {
    const current = yield* lstat(path);
    if (current === null || current.dev !== held.dev || current.ino !== held.ino) {
        return false;
    }
    const judged = yield* readJudged(path, formats);
    return (
        judged !== null &&
        judged.identity.dev === held.dev &&
        judged.identity.ino === held.ino &&
        judged.record?.token === held.token
    );
}

/** Removes `path` if it still names `held`. */
function* removeIfOwnSteps(
    path: string,
    formats: ReadonlyArray<string>,
    held: HeldInstallLock,
): InstallLockSteps<void> {
    if (yield* namesSteps(path, formats, held)) {
        yield* unlink(path);
    }
}

/** Whether the lock path still names `held`: the same file, with the same nonce. */
export function* holdsInstallLockSteps(context: InstallLockContext, held: HeldInstallLock): InstallLockSteps<boolean> {
    return yield* namesSteps(join(context.projectRoot, PROJECT_INSTALL_LOCK), [LOCK_FORMAT], held);
}

/** Removes the lock if it is still `held`. */
export function* releaseInstallLockSteps(context: InstallLockContext, held: HeldInstallLock): InstallLockSteps<void> {
    yield* removeIfOwnSteps(join(context.projectRoot, PROJECT_INSTALL_LOCK), [LOCK_FORMAT], held);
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
        case 'link':
            await operations.link(step.from, step.to);
            return undefined;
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

/** What the liveness rule reads from the system; replaced in tests. */
export interface InstallLockSystem {
    readonly platform: NodeJS.Platform;
    readonly pid: number;
    readonly hostname: () => string;
    /** A file's trimmed text, or null when it cannot be read. */
    readonly readText: (path: string) => string | null;
    /** A link's target, or null when it cannot be read. */
    readonly readLink: (path: string) => string | null;
    /** Whether a process of this ID exists in this process's PID namespace (another user's counts). */
    readonly processExists: (pid: number) => boolean;
}

function readText(path: string): string | null {
    try {
        const text = readFileSync(path, 'utf8').trim();
        return text.length === 0 ? null : text;
    } catch {
        return null;
    }
}

function readLink(path: string): string | null {
    try {
        return readlinkSync(path);
    } catch {
        return null;
    }
}

export const nodeInstallLockSystem: InstallLockSystem = Object.freeze({
    platform: process.platform,
    pid: process.pid,
    hostname,
    readText,
    readLink,
    processExists: (pid: number) => {
        try {
            process.kill(pid, 0);
            return true;
        } catch (error) {
            return errorCode(error) !== 'ESRCH';
        }
    },
});

/** Fields 1 (the process ID) and 22 (the start time, clock ticks after boot) of /proc/<pid>/stat; null if unreadable. */
function procStat(system: InstallLockSystem, pid: string): { pid: string; start: string } | null {
    const stat = system.readText(`/proc/${pid}/stat`);
    if (stat === null) {
        return null;
    }
    // Field 2 (the command) is in parentheses and may hold spaces: count from after its closing one (field 3).
    const close = stat.lastIndexOf(')');
    const id = stat.slice(0, stat.indexOf(' '));
    const start = stat.slice(close + 2).split(' ')[22 - 3];
    return close < 0 || start === undefined || !/^[0-9]+$/u.test(start) || !/^[0-9]+$/u.test(id)
        ? null
        : { pid: id, start };
}

/**
 * Whether /proc is this process's PID namespace's own: /proc/self names this process's ID, and so does its stat. In
 * a PID namespace that sees an ancestor's /proc, process IDs in /proc are the ancestor's, and nothing read there about
 * a process ID of this namespace can be trusted.
 */
function procIsOwn(system: InstallLockSystem): boolean {
    const self = String(system.pid);
    return system.readLink('/proc/self') === self && procStat(system, 'self')?.pid === self;
}

/**
 * This process as a lock records it. A holder's liveness can be told only on its own host, and only where this
 * process can prove that host is its own; `host` is null wherever it cannot, so its locks are never taken over
 * automatically.
 *
 * Linux: the host is /etc/machine-id with the process-ID namespace (/proc/self/ns/pid), so two containers sharing a
 * machine ID, or a container and its host, never compare process IDs, and with the time namespace (/proc/self/ns/time),
 * since /proc shows start times with the reader's boot-time offset; the boot is the kernel's boot ID; the start time is
 * field 22 of /proc/self/stat. A machine ID can be cloned (two machines from one image), so a holder is on this host
 * only when the boot ID matches too: a lock from before a reboot, or from a clone, is never taken over. Without any of
 * them, or where /proc is not this process's own (a /proc of another PID or mount namespace shows another numbering:
 * /proc/self then names another process ID), the host is unknown.
 *
 * macOS and Windows: no identity of the running system is read here (a host name can be shared), so the host is
 * unknown and locks are never taken over automatically.
 */
export function currentInstallLockHolder(system: InstallLockSystem = nodeInstallLockSystem): InstallLockHolder {
    const name = system.hostname();
    if (system.platform !== 'linux' || !procIsOwn(system)) {
        return { host: null, boot: null, pid: system.pid, start: null, hostname: name };
    }
    const machine = system.readText('/etc/machine-id');
    const namespace = system.readLink('/proc/self/ns/pid');
    // Start times in /proc are shown with the reader's boot-time offset, which its time namespace sets.
    const time = system.readLink('/proc/self/ns/time');
    const boot = system.readText('/proc/sys/kernel/random/boot_id');
    const start = procStat(system, 'self')?.start ?? null;
    const known = machine !== null && namespace !== null && time !== null && boot !== null && start !== null;
    return {
        host: known ? `${machine}:${namespace}:${time}` : null,
        boot: known ? boot : null,
        pid: system.pid,
        start: known ? start : null,
        hostname: name,
    };
}

/**
 * The liveness rule of the real lock, as seen by `self`. `gone` only when the holder is on this very host (same
 * machine ID, PID and time namespaces, and boot) and no process of its ID exists (`kill(pid, 0)` fails with ESRCH).
 * /proc is read only to refuse more: a process of that ID with the recorded start time is `alive`, and one with
 * another start time, or one whose start time cannot be read, is `unknown` (a reused process ID, or a /proc that
 * shows another namespace's view). Neither is taken over, so a process ID reused after a crash needs the lock removed
 * by hand.
 */
export function installLockLiveness(
    self: InstallLockHolder,
    holder: InstallLockHolder,
    system: InstallLockSystem = nodeInstallLockSystem,
): InstallLockLiveness {
    if (
        self.host === null ||
        self.boot === null ||
        holder.host !== self.host ||
        holder.boot !== self.boot ||
        system.platform !== 'linux' ||
        !procIsOwn(system)
    ) {
        return 'unknown';
    }
    if (!system.processExists(holder.pid)) {
        return 'gone';
    }
    return holder.start !== null && procStat(system, String(holder.pid))?.start === holder.start ? 'alive' : 'unknown';
}

/**
 * The lease of the command running inside ProjectDependencyStateServiceShape.exclusive. Every dependency-state recheck
 * and write in it first checks that the lease still holds the lock, so a command that lost its lock stops before its
 * next irreversible step.
 */
export const HeldProjectInstallLock = Context.Service<ProjectInstallLease>('@erden/project/HeldProjectInstallLock');

/**
 * Takes the project's install lock, or fails with PROJECT_DEPENDENCY_STATE_BUSY while another command that is not
 * provably gone holds it.
 */
export async function acquireProjectInstallLock(
    operations: ProjectDependencyStateNodeOperations,
    projectRoot: string,
): Promise<ProjectInstallLease> {
    const holder = currentInstallLockHolder();
    const context: InstallLockContext = Object.freeze({
        projectRoot,
        token: () => operations.token(),
        holder,
        now: Date.now,
        liveness: (other: InstallLockHolder) => installLockLiveness(holder, other),
    });
    const held = await drive(operations, acquireInstallLockSteps(context));
    async function holds(): Promise<boolean> {
        return await drive(operations, holdsInstallLockSteps(context, held)).catch(() => false);
    }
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
            await drive(operations, releaseInstallLockSteps(context, held)).catch(() => undefined);
        },
    });
}
