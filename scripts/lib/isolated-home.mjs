// A temporary home for test runs. Erden keeps its state in the user's directories: the package store in
// $XDG_DATA_HOME/erden or ~/.local/share/erden, the entailment and native-gate caches in $XDG_CACHE_HOME/erden or
// ~/.cache/erden, the CLI state and credentials in $XDG_CONFIG_HOME/erden or ~/.config/erden, and %LOCALAPPDATA%\Erden
// on Windows. A test that runs the real CLI or its services with this process's environment would read and write the
// user's own, and share them with every other run on the host. Pointing these variables at a temporary root keeps each
// run apart. See toolchainEnvironment for the tools that keep a location outside it.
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
 * The variables a run with a temporary home sets or removes, besides the user directories themselves. It decides by
 * exact name, never by where a path lies:
 *
 * - Shared on purpose (SHARED_VARIABLES), each kept as the environment has it or set to its real default:
 *   - RUSTUP_HOME, CARGO_HOME, NVM_DIR (and nvm's NVM_BIN, NVM_INC), PATH, RUSTC_WRAPPER: the toolchains themselves.
 *     Only rustup and cargo write there (a toolchain that a rust-toolchain.toml names, a crate download), as every
 *     build on this host does; moving them would download every toolchain and crate again for each worktree.
 *   - SCCACHE_DIR: the host's content-addressed build cache, which the gates and lanes share on purpose; a cache per
 *     worktree would compile every crate cold on each worktree's first gate. It is not Erden user data.
 *   - DOCKER_CONFIG: read only. `docker run` reads its registry credentials there; no test writes it.
 *   - pnpm_config_store_dir, with `pnpmStore`: the store this worktree was installed from, read from pnpm's own record
 *     of the install (node_modules/.modules.yaml) without running a package manager. pnpm only adds
 *     content-addressed files to it.
 *   - npm_execpath, npm_node_execpath, NODE, NODE_EXTRA_CA_CERTS, SSL_CERT_FILE, SSL_CERT_DIR: executables and
 *     certificates, read only. TMPDIR, TMP, TEMP: the temporary directory the run makes its own roots in.
 * - Redirected to TOOL_CACHE_ROOT, whatever the environment says: npm_config_cache (npm also writes its logs there),
 *   pnpm_config_cache_dir and COREPACK_HOME, for the package-manager commands the test scripts run; and
 *   COREPACK_ENABLE_DOWNLOAD_PROMPT=0, so a Corepack shim never waits for an answer.
 * - Removed: every other variable whose value names a path in the real home outside this worktree (its value is undefined in the result; apply it with applyEnvironment). npm_config_logs_dir, PNPM_HOME,
 *   YARN_CACHE_FOLDER, XDG_DATA_DIRS and the like then fall back to locations in the temporary home.
 *
 * Git keeps no location: it runs without the user's global configuration. The gate's own workspace install runs
 * outside this environment, as an install outside the gate does (scripts/gate.mjs).
 */
export function toolchainEnvironment(
    environment = process.env,
    { home = homedir(), pnpmStore = false, cacheRoot = TOOL_CACHE_ROOT, root = worktree } = {},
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
        // Without a record of the install, a store of the run's own rather than one under the temporary home.
        tools.pnpm_config_store_dir = installedPnpmStore(root) ?? join(cacheRoot, 'pnpm-store');
    }
    const own = [root];
    for (const [name, value] of Object.entries(environment)) {
        if (
            !SHARED_VARIABLES.has(name) &&
            !(name in USER_DIRECTORIES) &&
            name !== ISOLATED_HOME_VARIABLE &&
            typeof value === 'string' &&
            value
                .split(delimiter)
                .some(
                    (path) =>
                        isAbsolute(path) && isInside(path, home) && !own.some((location) => isInside(path, location)),
                )
        ) {
            tools[name] = undefined;
        }
    }
    tools.npm_config_cache = join(cacheRoot, 'npm');
    tools.pnpm_config_cache_dir = join(cacheRoot, 'pnpm');
    tools.COREPACK_HOME = join(cacheRoot, 'corepack');
    tools.COREPACK_ENABLE_DOWNLOAD_PROMPT = '0';
    return tools;
}

/** The variables that keep naming a shared location in the real home (see toolchainEnvironment). */
const SHARED_VARIABLES = new Set([
    'PATH',
    'TMPDIR',
    'TMP',
    'TEMP',
    'RUSTUP_HOME',
    'CARGO_HOME',
    'RUSTC_WRAPPER',
    'NVM_DIR',
    'NVM_BIN',
    'NVM_INC',
    'SCCACHE_DIR',
    'DOCKER_CONFIG',
    'pnpm_config_store_dir',
    'npm_execpath',
    'npm_node_execpath',
    'NODE',
    'NODE_EXTRA_CA_CERTS',
    'SSL_CERT_FILE',
    'SSL_CERT_DIR',
]);

/** The store pnpm installed `root` from, as its install record names it, without the store's layout version. */
export function installedPnpmStore(root = worktree) {
    let record;
    try {
        record = readFileSync(join(root, 'node_modules', '.modules.yaml'), 'utf8');
    } catch {
        return undefined;
    }
    const match = /^\s*"?storeDir"?\s*:\s*"?([^"\n]+?)"?\s*,?\s*$/mu.exec(record);
    const store = match?.[1].replace(/[\\/]v\d+$/u, '');
    return store !== undefined && isAbsolute(store) ? store : undefined;
}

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
