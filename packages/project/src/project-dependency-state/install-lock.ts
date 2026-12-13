import { hostname } from 'node:os';
import { join } from 'node:path';

import { ProjectDependencyStateError } from './errors.js';
import type { ProjectDependencyStateNodeOperations } from './filesystem.js';

/**
 * The per-project install lock: `.erden.install-lock.json` in the project root. Every Erden command that changes a
 * project's dependency state or install (install, add, remove, update) holds it from reading the manifest and
 * erden.lock until its install is registered and materialized, so two of them never interleave on one project. Its
 * name starts with neither `.erden.dependencies.` (a dependency-state transaction) nor `.erden.stage-` or
 * `.erden.backup-` (a materialization transaction), so released CLIs, which do not know it, ignore it.
 */
export const PROJECT_INSTALL_LOCK = '.erden.install-lock.json';

/**
 * How long a lock may go unchanged before it counts as abandoned: the store's rule for its own abandoned stages. A
 * holder touches its lock every {@link PROJECT_INSTALL_LOCK_HEARTBEAT_MILLISECONDS}, however long its install runs.
 */
export const STALE_PROJECT_INSTALL_LOCK_MILLISECONDS = 10 * 60 * 1000;

export const PROJECT_INSTALL_LOCK_HEARTBEAT_MILLISECONDS = 60 * 1000;

const FORMAT = 'erden.project-install-lock/v1';
const MAX_LOCK_BYTES = 4096;

interface LockRecord {
    readonly format: typeof FORMAT;
    readonly token: string;
    readonly pid: number;
    readonly hostname: string;
}

export interface ProjectInstallLease {
    readonly projectRoot: string;
    /** Removes the lock if it is still this lease's. */
    readonly release: () => Promise<void>;
}

function busy(): ProjectDependencyStateError {
    return new ProjectDependencyStateError(
        'PROJECT_DEPENDENCY_STATE_BUSY',
        'Another Erden command is installing or changing this project; run the command again when it finishes',
    );
}

function errorCode(error: unknown): string | undefined {
    return (error as NodeJS.ErrnoException | null)?.code;
}

async function lstatOrNull(operations: ProjectDependencyStateNodeOperations, path: string) {
    try {
        return await operations.lstat(path, { bigint: true });
    } catch (error) {
        if (errorCode(error) === 'ENOENT') {
            return null;
        }
        throw error;
    }
}

function decodeRecord(bytes: Uint8Array): LockRecord | null {
    try {
        const value = JSON.parse(new TextDecoder('utf-8', { fatal: true }).decode(bytes)) as Partial<LockRecord>;
        return value.format === FORMAT &&
            typeof value.token === 'string' &&
            Number.isSafeInteger(value.pid) &&
            (value.pid as number) > 0 &&
            typeof value.hostname === 'string'
            ? (value as LockRecord)
            : null;
    } catch {
        return null;
    }
}

async function readRecord(operations: ProjectDependencyStateNodeOperations, path: string): Promise<LockRecord | null> {
    let handle;
    try {
        handle = await operations.open(path, 'r');
        const buffer = new Uint8Array(MAX_LOCK_BYTES);
        const { bytesRead } = await operations.read(handle, buffer, 0, buffer.byteLength, 0);
        return decodeRecord(buffer.subarray(0, bytesRead));
    } catch {
        return null;
    } finally {
        if (handle !== undefined) {
            await operations.close(handle).catch(() => undefined);
        }
    }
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
 * A lock is abandoned when its holder is known to be gone (same host, no such process) or it has not been touched for
 * {@link STALE_PROJECT_INSTALL_LOCK_MILLISECONDS}. A lock still being written (no record yet) is young, so live.
 */
function abandoned(record: LockRecord | null, mtimeMs: number, now: number): boolean {
    if (now - mtimeMs >= STALE_PROJECT_INSTALL_LOCK_MILLISECONDS) {
        return true;
    }
    return record !== null && record.hostname === hostname() && !processRuns(record.pid);
}

/**
 * Takes the project's install lock, or fails with PROJECT_DEPENDENCY_STATE_BUSY while another live command holds it.
 * Creation is exclusive (`wx`). An abandoned lock is taken over atomically: renamed to a name of this attempt's own,
 * then removed only if what moved is the same file that was judged abandoned; a fresh lock moved by a racing takeover
 * is linked back.
 */
export async function acquireProjectInstallLock(
    operations: ProjectDependencyStateNodeOperations,
    projectRoot: string,
    now: () => number = Date.now,
): Promise<ProjectInstallLease> {
    const lockPath = join(projectRoot, PROJECT_INSTALL_LOCK);
    for (let attempt = 0; attempt < 3; attempt += 1) {
        const token = operations.token();
        let handle;
        try {
            handle = await operations.open(lockPath, 'wx', 0o644);
        } catch (error) {
            if (errorCode(error) !== 'EEXIST') {
                throw error;
            }
            const existing = await lstatOrNull(operations, lockPath);
            if (existing === null) {
                continue;
            }
            if (!existing.isFile()) {
                throw new ProjectDependencyStateError(
                    'PROJECT_DEPENDENCY_STATE_BUSY',
                    `The project install lock ${PROJECT_INSTALL_LOCK} is not a file; remove it`,
                );
            }
            if (!abandoned(await readRecord(operations, lockPath), Number(existing.mtimeMs), now())) {
                throw busy();
            }
            const moved = join(projectRoot, `${PROJECT_INSTALL_LOCK}.abandoned-${token}`);
            try {
                await operations.rename(lockPath, moved);
            } catch (renameError) {
                if (errorCode(renameError) === 'ENOENT') {
                    continue;
                }
                throw renameError;
            }
            const taken = await lstatOrNull(operations, moved);
            if (taken !== null && (taken.dev !== existing.dev || taken.ino !== existing.ino)) {
                // Another takeover won and a new holder locked in between: give its lock back.
                await operations.link(moved, lockPath).catch(() => undefined);
                await operations.unlink(moved).catch(() => undefined);
                throw busy();
            }
            await operations.unlink(moved).catch(() => undefined);
            continue;
        }
        let created;
        try {
            const record: LockRecord = { format: FORMAT, token, pid: process.pid, hostname: hostname() };
            const bytes = new TextEncoder().encode(`${JSON.stringify(record)}\n`);
            let offset = 0;
            while (offset < bytes.byteLength) {
                const { bytesWritten } = await operations.write(handle, bytes, offset, bytes.byteLength - offset);
                offset += bytesWritten;
            }
            await operations.sync(handle);
            created = await operations.stat(handle);
        } finally {
            await operations.close(handle).catch(() => undefined);
        }
        return lease(operations, projectRoot, lockPath, created);
    }
    throw busy();
}

function lease(
    operations: ProjectDependencyStateNodeOperations,
    projectRoot: string,
    lockPath: string,
    created: { readonly dev: bigint; readonly ino: bigint },
): ProjectInstallLease {
    async function held(): Promise<boolean> {
        const current = await lstatOrNull(operations, lockPath).catch(() => null);
        return current !== null && current.dev === created.dev && current.ino === created.ino;
    }
    let beating: Promise<void> = Promise.resolve();
    const heartbeat = setInterval(() => {
        beating = (async () => {
            if (await held()) {
                const at = new Date();
                await operations.utimes(lockPath, at, at).catch(() => undefined);
            }
        })();
    }, PROJECT_INSTALL_LOCK_HEARTBEAT_MILLISECONDS);
    heartbeat.unref();
    let released = false;
    return Object.freeze({
        projectRoot,
        release: async () => {
            if (released) {
                return;
            }
            released = true;
            clearInterval(heartbeat);
            await beating;
            if (await held()) {
                await operations.unlink(lockPath).catch(() => undefined);
            }
        },
    });
}
