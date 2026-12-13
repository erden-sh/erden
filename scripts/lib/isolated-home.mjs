// A temporary home for test runs. Erden keeps its state in the user's directories: the package store in
// $XDG_DATA_HOME/erden or ~/.local/share/erden, the entailment and native-gate caches in $XDG_CACHE_HOME/erden or
// ~/.cache/erden, the CLI state and credentials in $XDG_CONFIG_HOME/erden or ~/.config/erden, and %LOCALAPPDATA%\Erden
// on Windows. A test that runs the real CLI or its services with this process's environment would read and write the
// user's own, and share them with every other run on the host. Pointing these variables at a temporary root keeps each
// run apart; the toolchains the run needs (rustup, cargo, npm's and pnpm's stores, git's and docker's configuration)
// keep their real locations, so a run neither rebuilds nor downloads them.
import { spawnSync } from 'node:child_process';
import {
    existsSync,
    lstatSync,
    mkdirSync,
    mkdtempSync,
    readdirSync,
    readFileSync,
    readlinkSync,
    rmSync,
} from 'node:fs';
import { homedir, tmpdir } from 'node:os';
import { join } from 'node:path';

/** Each variable that names a user directory, and the directory under the temporary root it gets. */
export const USER_DIRECTORIES = Object.freeze({
    HOME: 'home',
    USERPROFILE: 'home',
    XDG_CONFIG_HOME: 'config',
    XDG_CACHE_HOME: 'cache',
    XDG_DATA_HOME: 'data',
    XDG_STATE_HOME: 'state',
    LOCALAPPDATA: 'local',
    APPDATA: 'roaming',
});

/** Set by isolateProcessHome, so that a script a run starts keeps the run's home instead of making another. */
export const ISOLATED_HOME_VARIABLE = 'ERDEN_ISOLATED_HOME';

/**
 * The real locations of the toolchains a run uses, for each one this environment does not name already and that
 * exists. With `pnpmStore`, also pnpm's store, which pnpm otherwise derives from the home (one `pnpm store path`).
 */
export function toolchainEnvironment(environment = process.env, { home = homedir(), pnpmStore = false } = {}) {
    const cache = environment.XDG_CACHE_HOME ?? join(home, '.cache');
    const candidates = {
        RUSTUP_HOME: join(home, '.rustup'),
        CARGO_HOME: join(home, '.cargo'),
        NVM_DIR: join(home, '.nvm'),
        npm_config_cache: join(home, '.npm'),
        pnpm_config_cache_dir: join(cache, 'pnpm'),
        SCCACHE_DIR: join(cache, 'sccache'),
        DOCKER_CONFIG: join(home, '.docker'),
        GIT_CONFIG_GLOBAL: join(home, '.gitconfig'),
    };
    const preserved = {};
    for (const [name, path] of Object.entries(candidates)) {
        if (environment[name] === undefined && existsSync(path)) {
            preserved[name] = path;
        }
    }
    if (pnpmStore && environment.pnpm_config_store_dir === undefined) {
        const store = spawnSync('pnpm', ['store', 'path'], { encoding: 'utf8', env: environment, shell: false });
        const path = store.status === 0 ? store.stdout.trim().replace(/[\\/]v\d+$/u, '') : '';
        if (path.length > 0) {
            preserved.pnpm_config_store_dir = path;
        }
    }
    return preserved;
}

/** Makes the user directories under `root` and returns the variables that point at them. */
export function userDirectoriesUnder(root) {
    const variables = {};
    for (const [name, directory] of Object.entries(USER_DIRECTORIES)) {
        const path = join(root, directory);
        mkdirSync(path, { recursive: true, mode: 0o700 });
        variables[name] = path;
    }
    return variables;
}

/**
 * Gives this process, and every process it starts, a temporary home that is removed when it exits, unless a run that
 * started it has already given it one. Returns the root.
 */
export function isolateProcessHome(prefix = 'erden-isolated-home-') {
    const inherited = process.env[ISOLATED_HOME_VARIABLE];
    if (inherited !== undefined && inherited.length > 0) {
        return inherited;
    }
    const root = mkdtempSync(join(tmpdir(), prefix));
    Object.assign(process.env, toolchainEnvironment(process.env, { pnpmStore: true }), userDirectoriesUnder(root), {
        [ISOLATED_HOME_VARIABLE]: root,
    });
    process.on('exit', () => {
        rmSync(root, { recursive: true, force: true, maxRetries: 3 });
    });
    return root;
}

/** The Erden directories in the user's real home that a test run must leave alone, for `environment`. */
export function userErdenDirectories(environment = process.env, home = homedir()) {
    if (process.platform === 'win32') {
        const local = environment.LOCALAPPDATA ?? join(home, 'AppData', 'Local');
        return [join(local, 'Erden')];
    }
    return [
        join(environment.XDG_CONFIG_HOME ?? join(home, '.config'), 'erden'),
        join(environment.XDG_CACHE_HOME ?? join(home, '.cache'), 'erden'),
        join(environment.XDG_DATA_HOME ?? join(home, '.local', 'share'), 'erden'),
    ];
}

/** Every entry under `directories`, by path, with its kind, size and modification time; cheap enough to take twice. */
export function snapshotDirectories(directories) {
    const entries = new Map();
    function visit(path) {
        const stats = lstatSync(path, { throwIfNoEntry: false });
        if (stats === undefined) {
            return;
        }
        const kind = stats.isDirectory() ? 'directory' : stats.isSymbolicLink() ? 'link' : 'file';
        entries.set(path, `${kind} ${String(stats.size)} ${String(stats.mtimeMs)}`);
        if (kind === 'directory') {
            for (const name of readdirSync(path)) {
                visit(join(path, name));
            }
        }
    }
    for (const directory of directories) {
        visit(directory);
    }
    return entries;
}

/** The paths added, removed or changed between two snapshots, sorted. */
export function changedEntries(before, after) {
    const changed = [];
    for (const [path, value] of after) {
        if (before.get(path) !== value) {
            changed.push(path);
        }
    }
    for (const path of before.keys()) {
        if (!after.has(path)) {
            changed.push(path);
        }
    }
    return changed.sort();
}

/** Command lines of test runs that may write the user's Erden directories when they do not isolate their home. */
const TEST_RUN =
    /(?:^|[\s/])(?:gate\.mjs|vitest(?:\.mjs)?|test-cli-packed-install\.mjs|test-cli-archive\.mjs|test-clean-install\.mjs)(?:\s|$)/u;

function isInside(path, root) {
    return path === root || path.startsWith(root.endsWith('/') ? root : `${root}/`);
}

/**
 * The test runs (gate.mjs, vitest and the CLI test scripts) of other worktrees running now, read from `proc`: each
 * with its process id, working directory and command. A process whose working directory is inside `repository` is
 * this run's own; a process this user cannot inspect is skipped.
 */
export function otherTestRuns(repository, proc = '/proc') {
    const runs = [];
    let names;
    try {
        names = readdirSync(proc);
    } catch {
        return runs;
    }
    for (const name of names) {
        if (!/^\d+$/u.test(name) || Number(name) === process.pid) {
            continue;
        }
        try {
            const command = readFileSync(join(proc, name, 'cmdline'), 'utf8')
                .split('\0')
                .join(' ')
                .trim();
            if (!TEST_RUN.test(command)) {
                continue;
            }
            const cwd = readlinkSync(join(proc, name, 'cwd'));
            if (!isInside(cwd, repository)) {
                runs.push({ pid: Number(name), cwd, command });
            }
        } catch {
            // The process ended, or belongs to another user.
        }
    }
    return runs;
}

/**
 * Splits the changed entries of the user's Erden directories into this run's and other runs'. An entry is this run's
 * when its path or (for a file up to 1 MiB) its content names one of `ownRoots` (the worktree, the run's temporary
 * home and scratch): a store registration names its project root and manifest, a cache or state entry the paths it
 * was made for. When no other worktree's test run was seen during the run, every change is this run's. Otherwise the
 * rest are attributed to the other runs, by their working directories.
 */
export function attributeChanges({ changed, ownRoots, otherRuns, read = readSmallFile }) {
    if (otherRuns.length === 0) {
        return { ours: [...changed], theirs: [], others: [] };
    }
    const ours = [];
    const theirs = [];
    for (const path of changed) {
        const content = read(path) ?? '';
        if (ownRoots.some((root) => path.includes(root) || content.includes(root))) {
            ours.push(path);
        } else {
            theirs.push(path);
        }
    }
    return { ours, theirs, others: [...new Set(otherRuns.map((run) => run.cwd))].sort() };
}

function readSmallFile(path) {
    try {
        const stats = lstatSync(path);
        return stats.isFile() && stats.size <= 1 << 20 ? readFileSync(path, 'utf8') : null;
    } catch {
        return null;
    }
}
