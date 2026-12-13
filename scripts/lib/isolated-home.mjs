// A temporary home for test runs. Erden keeps its state in the user's directories: the package store in
// $XDG_DATA_HOME/erden or ~/.local/share/erden, the entailment and native-gate caches in $XDG_CACHE_HOME/erden or
// ~/.cache/erden, the CLI state and credentials in $XDG_CONFIG_HOME/erden or ~/.config/erden, and %LOCALAPPDATA%\Erden
// on Windows. A test that runs the real CLI or its services with this process's environment would read and write the
// user's own, and share them with every other run on the host. Pointing these variables at a temporary root keeps each
// run apart. See toolchainEnvironment for the tools that keep a location outside it.
import { spawnSync } from 'node:child_process';
import {
    existsSync,
    lstatSync,
    mkdirSync,
    mkdtempSync,
    readdirSync,
    readFileSync,
    readlinkSync,
    realpathSync,
    rmSync,
} from 'node:fs';
import { homedir, tmpdir } from 'node:os';
import { delimiter, isAbsolute, join, posix, relative, resolve, win32 } from 'node:path';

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

/** The worktree whose node_modules holds the test runs' own tool caches. */
const worktree = resolve(import.meta.dirname, '..', '..');

/** Where test runs keep npm's and pnpm's caches: in this worktree, never in the user's home. */
export const TOOL_CACHE_ROOT = join(worktree, 'node_modules', '.cache', 'erden-test-tools');

/**
 * The tool locations a run with a temporary home needs, for each variable this environment does not set already:
 *
 * - RUSTUP_HOME, CARGO_HOME, NVM_DIR: the real ones. They hold the toolchains themselves (rustup's toolchains,
 *   cargo's binaries and crate registry, the pinned Node.js). Only rustup and cargo write there (a toolchain that a
 *   rust-toolchain.toml names, a crate download), as every build on this host does; no test state goes there, and
 *   moving them would download every toolchain and crate again for each worktree.
 * - SCCACHE_DIR: the real one ($XDG_CACHE_HOME/sccache or ~/.cache/sccache), so that a server started during the run
 *   uses the cache the host's gates and lanes share on purpose. It is a content-addressed build cache, not Erden user
 *   data; a cache per worktree would compile every crate cold on each worktree's first gate.
 * - DOCKER_CONFIG: the real one, read only. `docker run` reads its registry credentials there and writes nothing;
 *   no test runs `docker login`, `buildx` or anything else that writes it.
 * - pnpm_config_store_dir, with `pnpmStore`: the real store (`pnpm store path`), which pnpm otherwise derives from the
 *   home, so `pnpm install` uses the store it always does. pnpm only adds content-addressed files to it.
 * - npm_config_cache, pnpm_config_cache_dir: TOOL_CACHE_ROOT, kept between runs of this worktree, for the npm and
 *   pnpm commands the test scripts run (npm also writes its logs into its cache), even when the environment names
 *   others. A step that installs the workspace itself sets pnpm's real cache back (scripts/gate.mjs).
 * - Any other package-manager or XDG variable (npm_config_*, NPM_CONFIG_*, pnpm_config_*, PNPM_*, YARN_*,
 *   COREPACK_HOME, XDG_*) whose value names a path in the home, outside the locations kept above: removed (its value
 *   is undefined in the result; apply it with applyEnvironment).
 *
 * Git keeps no location: it runs without the user's global configuration.
 */
export function toolchainEnvironment(
    environment = process.env,
    { home = homedir(), pnpmStore = false, cacheRoot = TOOL_CACHE_ROOT } = {},
) {
    const tools = {};
    const realCache = environment.XDG_CACHE_HOME ?? join(home, '.cache');
    for (const [name, path] of Object.entries({
        RUSTUP_HOME: join(home, '.rustup'),
        CARGO_HOME: join(home, '.cargo'),
        NVM_DIR: join(home, '.nvm'),
        SCCACHE_DIR: join(realCache, 'sccache'),
        DOCKER_CONFIG: join(home, '.docker'),
    })) {
        if (environment[name] === undefined && existsSync(path)) {
            tools[name] = path;
        }
    }
    if (pnpmStore && environment.pnpm_config_store_dir === undefined) {
        const store = spawnSync('pnpm', ['store', 'path'], { encoding: 'utf8', env: environment, shell: false });
        const path = store.status === 0 ? store.stdout.trim().replace(/[\\/]v\d+$/u, '') : '';
        // Without an answer from pnpm, a store of the run's own rather than one under the temporary home.
        tools.pnpm_config_store_dir = path.length > 0 ? path : join(cacheRoot, 'pnpm-store');
    }
    const kept = [...KEPT_VARIABLES]
        .map((name) => tools[name] ?? environment[name])
        .filter((path) => typeof path === 'string' && path.length > 0);
    for (const [name, value] of Object.entries(environment)) {
        if (
            TOOL_VARIABLE.test(name) &&
            !KEPT_VARIABLES.has(name) &&
            !(name in USER_DIRECTORIES) &&
            typeof value === 'string' &&
            value
                .split(delimiter)
                .some(
                    (path) =>
                        isAbsolute(path) && isInside(path, home) && !kept.some((location) => isInside(path, location)),
                )
        ) {
            tools[name] = undefined;
        }
    }
    tools.npm_config_cache = join(cacheRoot, 'npm');
    tools.pnpm_config_cache_dir = join(cacheRoot, 'pnpm');
    return tools;
}

/** Package-manager and XDG variables, which may name a location in the home. */
const TOOL_VARIABLE = /^(?:npm_config_|pnpm_config_|pnpm_|yarn_|corepack_home$|xdg_)/iu;

/** The variables whose real locations a run keeps on purpose (see toolchainEnvironment). */
const KEPT_VARIABLES = new Set([
    'RUSTUP_HOME',
    'CARGO_HOME',
    'NVM_DIR',
    'SCCACHE_DIR',
    'DOCKER_CONFIG',
    'pnpm_config_store_dir',
]);

/** Sets each variable of `changes` in `target`, and removes each whose value is undefined. */
export function applyEnvironment(target, changes) {
    for (const [name, value] of Object.entries(changes)) {
        if (value === undefined) {
            delete target[name];
        } else {
            target[name] = value;
        }
    }
    return target;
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
    applyEnvironment(process.env, toolchainEnvironment(process.env, { pnpmStore: true }));
    applyEnvironment(process.env, { ...userDirectoriesUnder(root), [ISOLATED_HOME_VARIABLE]: root });
    process.on('exit', () => {
        rmSync(root, { recursive: true, force: true, maxRetries: 3 });
    });
    return root;
}

/** The Erden directories in the user's real home that a test run must leave alone, for `environment`. */
export function userErdenDirectories(environment = process.env, home = homedir(), platform = process.platform) {
    if (platform === 'win32') {
        const local = environment.LOCALAPPDATA ?? win32.join(home, 'AppData', 'Local');
        return [win32.join(local, 'Erden')];
    }
    return [
        posix.join(environment.XDG_CONFIG_HOME ?? posix.join(home, '.config'), 'erden'),
        posix.join(environment.XDG_CACHE_HOME ?? posix.join(home, '.cache'), 'erden'),
        posix.join(environment.XDG_DATA_HOME ?? posix.join(home, '.local', 'share'), 'erden'),
    ];
}

/**
 * Every entry under `directories`, by path, with its kind, size and modification time; cheap enough to take twice. A
 * directory that is a symbolic link is read through it, so an Erden directory kept on another disk is seen.
 */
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
        let real;
        try {
            real = realpathSync(directory);
        } catch {
            continue;
        }
        visit(real);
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
    const rest = relative(root, path);
    return rest === '' || (!rest.startsWith('..') && !isAbsolute(rest));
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
