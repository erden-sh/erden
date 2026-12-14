// A temporary home for test runs. Erden keeps its state in the user's directories: the package store in
// $XDG_DATA_HOME/erden or ~/.local/share/erden, the entailment and native-gate caches in $XDG_CACHE_HOME/erden or
// ~/.cache/erden, the CLI state and credentials in $XDG_CONFIG_HOME/erden or ~/.config/erden, and %LOCALAPPDATA%\Erden
// on Windows. A test that runs the real CLI or its services with this process's environment would read and write the
// user's own, and share them with every other run on the host. A test run therefore gets an environment built from
// scratch (testEnvironment): the few variables it needs, copied by name, and every user directory in a temporary root.
//
// What this guarantees, and what it does not. The threat is accidental: a developer's shell, a CI runner's defaults,
// or Erden's own nested runs leaving the user's Erden directories reachable from a test. Nothing such a run inherits
// points it at them: not its environment (an XDG or LOCALAPPDATA override, a linked home, a temporary directory, an
// output or report path, a shared location, including the links in and below the output paths and the run's own tool
// cache), whether the run starts fresh or inherits an isolated environment from a run that started it. Environments
// crafted on purpose to get past these checks (a forged isolation marker or step declaration, hand-built NODE_OPTIONS
// aimed at a gap) are out of scope: whoever crafts them can write to those directories directly. It does not defend against
// links someone deliberately placed inside the shared toolchain and cache directories (CARGO_HOME, RUSTUP_HOME,
// SCCACHE_DIR, the engine and front caches, a pnpm store) or inside directories those links lead to: whoever can plant
// them already controls the build. Concurrent link swaps during a run are out of scope too. The gate's snapshot of the
// Erden directories (scripts/gate.mjs) warns when they change during a run, whatever the cause. An isolated run starts
// Node only with the options in ALLOWED_OPTIONS (NODE_OPTIONS and its command line), each reviewed to write nothing
// outside the run's working and temporary directories: any other is refused whatever its value, rather than parsed.
// A test that needs one sets it for a child it starts.
import {
    lstatSync,
    mkdirSync,
    mkdtempSync,
    readdirSync,
    readFileSync,
    readlinkSync,
    realpathSync,
    rmSync,
    statSync,
} from 'node:fs';
import { homedir, tmpdir, userInfo } from 'node:os';
import { join, posix, resolve, win32 } from 'node:path';

/** Each variable that names a user directory, and the directory under the temporary root it gets. */
export const USER_DIRECTORIES = Object.freeze({
    HOME: 'home',
    USERPROFILE: 'home',
    XDG_CONFIG_HOME: 'config',
    XDG_CACHE_HOME: 'cache',
    XDG_DATA_HOME: 'data',
    XDG_STATE_HOME: 'state',
    // Where Windows itself keeps them under a home: its known folders (Roaming AppData, which turbo's global
    // configuration lookup asks for) resolve through %USERPROFILE% and must exist there.
    LOCALAPPDATA: join('home', 'AppData', 'Local'),
    APPDATA: join('home', 'AppData', 'Roaming'),
    // turbo's global configuration, which it would otherwise look up through the known folder above.
    TURBO_CONFIG_DIR_PATH: join('config', 'turborepo'),
});

/** Set to the temporary root, so that a script a run starts keeps the run's home instead of making another. */
export const ISOLATED_HOME_VARIABLE = 'ERDEN_ISOLATED_HOME';

/** At most this many entries are checked below a tool cache (links to directories followed once each); more fails. */
const TOOL_CACHE_SCAN_LIMIT = 1_000_000;

/** The worktree whose node_modules holds the test runs' own tool caches. */
const worktree = resolve(import.meta.dirname, '..', '..');

/** Where test runs keep npm's, pnpm's and Corepack's caches and logs: in this worktree, never in the user's home. */
export const TOOL_CACHE_ROOT = join(worktree, 'node_modules', '.cache', 'erden-test-tools');

/**
 * The variables a test run copies from its environment as they are: none names a location a test could write.
 */
export const COPIED_VARIABLES = Object.freeze([
    // Locale, time zone and terminal: how tools format their output.
    'LANG',
    'LC_ALL',
    'LC_CTYPE',
    'TZ',
    'TERM',
    'COLORTERM',
    'NO_COLOR',
    'FORCE_COLOR',
    // Continuous integration (apps/cli/src/telemetry.ts CI_VARIABLES): the CLI turns telemetry and update checks off.
    'CI',
    'CONTINUOUS_INTEGRATION',
    'BUILD_NUMBER',
    'RUN_ID',
    'GITHUB_ACTIONS',
    'GITLAB_CI',
    'TF_BUILD',
    'BUILDKITE',
    'CIRCLECI',
    'JENKINS_URL',
    'TEAMCITY_VERSION',
    'CODEBUILD_BUILD_ID',
    'BITBUCKET_BUILD_NUMBER',
    // The user's opt-outs: keeping them can only stop a request.
    'DO_NOT_TRACK',
    'ERDEN_TELEMETRY_DISABLED',
    'ERDEN_NO_UPDATE_NOTIFIER',
    'NO_UPDATE_NOTIFIER',
    // The network the builds' downloads (crates, toolchains) go through.
    'HTTP_PROXY',
    'HTTPS_PROXY',
    'NO_PROXY',
    'http_proxy',
    'https_proxy',
    'no_proxy',
    // The Docker daemon the archive test's builder image runs on (its configuration is DOCKER_CONFIG, below).
    'DOCKER_HOST',
    'DOCKER_CONTEXT',
    // The Rust builds: their parallelism, and the shared sccache server's settings (its cache is SCCACHE_DIR, below).
    'CARGO_BUILD_JOBS',
    'CARGO_INCREMENTAL',
    'SCCACHE_CACHE_SIZE',
    'SCCACHE_SERVER_PORT',
    'SCCACHE_IDLE_TIMEOUT',
    // A developer's opt-ins for the reasoner's optional qualification tests (reasoner/qualification): budgets, timing
    // ceilings and a dump of the Horn answers. Their files are below, with the shared locations.
    'ERDEN_REASONER_DIFFERENTIAL_BUDGET_MS',
    'ERDEN_REASONER_TIMING_ASSERT',
    'ERDEN_REASONER_TIMING_BUDGET_MS',
    'HORN_DUMP',
    // Set by the gate in its own scope, so that an engine build does not wrap itself in another (scripts/engine-cache.mjs).
    'ERDEN_GATE_WRAPPED',
    // Set by the gate's workspace test step: the released-CLI compatibility tests fail instead of skipping without them.
    'ERDEN_REQUIRE_RELEASED_CLIS',
    // Windows: what the system, cmd.exe and the programs it finds need to run at all.
    'SystemRoot',
    'SystemDrive',
    'windir',
    'ComSpec',
    'PATHEXT',
    'OS',
    'NUMBER_OF_PROCESSORS',
    'PROCESSOR_ARCHITECTURE',
    'PROCESSOR_IDENTIFIER',
    'ProgramData',
    'ProgramFiles',
    'ProgramFiles(x86)',
    'ProgramW6432',
    'CommonProgramFiles',
    'CommonProgramFiles(x86)',
    'CommonProgramW6432',
]);

/**
 * The variables a test run keeps that name a location, each with what it must be. A kept value must be an absolute
 * path (after resolving `..`), of the kind given when one is, and outside the user's Erden directories; otherwise
 * building the environment fails, naming the variable. `fallback` is the location used when the environment does not
 * name one (and it exists), since the temporary home would otherwise move it.
 */
export const SHARED_LOCATIONS = Object.freeze([
    // The toolchains themselves: rustup's toolchains, cargo's binaries and crate registry, the pinned Node.js. Only
    // rustup and cargo write there (a toolchain a rust-toolchain.toml names, a crate download), as every build on the
    // host does; moving them would download every toolchain and crate again for each run.
    { name: 'RUSTUP_HOME', kind: 'directory', fallback: ({ home, paths }) => paths.join(home, '.rustup') },
    { name: 'CARGO_HOME', kind: 'directory', fallback: ({ home, paths }) => paths.join(home, '.cargo') },
    { name: 'NVM_DIR', kind: 'directory', fallback: ({ home, paths }) => paths.join(home, '.nvm') },
    // The host's content-addressed build cache, which its gates and lanes share on purpose: a cache per run would
    // compile every crate cold. It is not Erden user data.
    {
        name: 'SCCACHE_DIR',
        fallback: ({ source, home, paths }) =>
            paths.join(source('XDG_CACHE_HOME') ?? paths.join(home, '.cache'), 'sccache'),
    },
    // Read only: `docker run` reads its registry credentials there; no test runs `docker login` or anything else
    // that writes it.
    { name: 'DOCKER_CONFIG', kind: 'directory', fallback: ({ home, paths }) => paths.join(home, '.docker') },
    // The compiler wrapper that sends the Rust builds to that cache: an executable, or a command name found on PATH.
    { name: 'RUSTC_WRAPPER', kind: 'file', command: true },
    // The pnpm store the workspace was installed from. pnpm only adds content-addressed files to it.
    { name: 'pnpm_config_store_dir' },
    // Certificates, read only.
    { name: 'NODE_EXTRA_CA_CERTS', kind: 'file' },
    { name: 'SSL_CERT_FILE', kind: 'file' },
    { name: 'SSL_CERT_DIR', kind: 'directory' },
    // What a run is told to test with: the engines, the archive test's Node.js and front, and the shared engine and
    // front caches (scripts/gate.mjs, .github/workflows/ci.yml, scripts/test-cli-archive.mjs).
    { name: 'ERDEN_REASONER_BIN' },
    { name: 'ERDEN_SHACL_BIN' },
    { name: 'ERDEN_TEST_SHACL_BIN' },
    { name: 'ERDEN_TEST_NODE' },
    { name: 'ERDEN_TEST_FRONT' },
    { name: 'ERDEN_TEST_FRONT_RECORD' },
    { name: 'ERDEN_NODE_CLI' },
    { name: 'ERDEN_ENGINE_CACHE' },
    { name: 'ERDEN_FRONT_CACHE' },
    // Where a developer asks the report fixtures to be recorded or dumped
    // (packages/project/test/check-main-reports.test.ts).
    { name: 'ERDEN_CHECK_MAIN_REPORTS_RECORD', output: true },
    { name: 'ERDEN_CHECK_MAIN_REPORTS_DUMP', output: true },
    // The optional qualification tests' binaries and the files they write (reasoner/qualification).
    { name: 'ERDEN_REASONER_BASELINE_BIN' },
    { name: 'ERDEN_REASONER_FORCE_HORN_BIN' },
    { name: 'ERDEN_REASONER_TIMING_REPORT', output: true },
    { name: 'HORN_DIFFERENTIAL_LOG', output: true },
    // GitHub Actions' job summary, where a CI run's warnings go (scripts/lib/ci-warning.mjs).
    { name: 'GITHUB_STEP_SUMMARY', output: true },
    // Where the determinism request set is written (pnpm run determinism:requests, in the gate and
    // .github/workflows/reasoner-build.yml).
    { name: 'ERDEN_DETERMINISM_REQUESTS_OUT', output: true },
]);

/** The temporary-directory variables: kept when outside the user's home, otherwise moved into TOOL_CACHE_ROOT. */
export const TEMPORARY_VARIABLES = Object.freeze(['TMPDIR', 'TEMP', 'TMP']);

/** The tool locations testEnvironment sets, whatever the environment says, and the run's own root. */
export const ISOLATION_VARIABLES = Object.freeze([
    'npm_config_cache',
    'npm_config_logs_dir',
    'pnpm_config_cache_dir',
    'COREPACK_HOME',
    'COREPACK_ENABLE_DOWNLOAD_PROMPT',
    ISOLATED_HOME_VARIABLE,
]);

/** The variables vitest sets in its workers and reads back (vitest's own, and the import.meta.env ones). */
export const VITEST_VARIABLES = Object.freeze([
    'VITEST',
    'VITEST_MODE',
    'VITEST_POOL_ID',
    'VITEST_WORKER_ID',
    'VITEST_VM_POOL',
    'VITEST_MAX_WORKERS',
    'VITEST_MODULE_DIRECTORIES',
    'VITEST_SKIP_INSTALL_CHECKS',
    'VITE_NAME',
    'NODE_ENV',
    'TEST',
    'MODE',
    'BASE_URL',
    'DEV',
    'PROD',
    'SSR',
]);

/**
 * A test run's environment, built from scratch out of `source` (by default this process's). Nothing is inherited
 * unless it is listed here, whatever its value:
 *
 * - COPIED_VARIABLES, and the names in `keep` (a test runner's own), as they are.
 * - PATH, to find node, pnpm, cargo and docker, without its relative entries.
 * - SHARED_LOCATIONS: the toolchains, the shared build cache, the pnpm store (with `pnpmStore`, read from pnpm's record
 *   of the workspace install when the environment names none), certificates, and the engines a run is told to use;
 *   each checked as SHARED_LOCATIONS says.
 * - TMPDIR, TEMP and TMP, kept when they name an absolute directory outside the user's home, and otherwise moved into
 *   TOOL_CACHE_ROOT (on Windows they are under the home by default).
 * - npm's cache and logs, pnpm's cache and Corepack's home, set to TOOL_CACHE_ROOT; and Corepack's download prompt off,
 *   so that a Corepack shim never waits for an answer.
 *
 * Everything else is dropped: npm_config_*, NPM_CONFIG_*, pnpm_config_*, PNPM_*, COREPACK_*, YARN_*, XDG_*, GIT_*,
 * NODE_OPTIONS, credentials such as GH_TOKEN, and the user directories. The caller then points the user directories
 * (USER_DIRECTORIES) at a temporary root of its own (userDirectoriesUnder): git, npm and every other tool then find
 * no configuration of the user's. `platform` and `home` (the user's real home) say how to read paths; `kind` says what
 * a path names ('directory', 'file' or undefined), and `create` whether to make the directories set here.
 */
export function testEnvironment(
    source = process.env,
    {
        home = homedir(),
        platform = process.platform,
        cacheRoot = TOOL_CACHE_ROOT,
        root = worktree,
        pnpmStore = false,
        keep = [],
        kind = pathKind,
        create = true,
        realLocation = existingRealLocation,
    } = {},
) {
    const paths = platform === 'win32' ? win32 : posix;
    const read = variableReader(source, platform);
    const result = {};
    for (const name of [...COPIED_VARIABLES, ...keep]) {
        const value = read(name);
        if (value !== undefined) {
            result[name] = value;
        }
    }
    const path = read('PATH');
    if (path !== undefined) {
        result.PATH = path
            .split(paths.delimiter)
            .filter((entry) => paths.isAbsolute(entry))
            .join(paths.delimiter);
    }
    const protectedDirectories = userErdenDirectories(
        Object.fromEntries(
            ['XDG_CONFIG_HOME', 'XDG_CACHE_HOME', 'XDG_DATA_HOME', 'LOCALAPPDATA'].map((n) => [n, read(n)]),
        ),
        home,
        platform,
    );
    for (const location of SHARED_LOCATIONS) {
        const value = read(location.name);
        if (value !== undefined) {
            result[location.name] = sharedLocation(location, value, {
                paths,
                kind,
                protectedDirectories,
                realLocation,
            });
            continue;
        }
        const fallback = location.fallback?.({ source: read, home, paths });
        if (fallback !== undefined && kind(fallback) === 'directory') {
            // Checked as an explicit value would be: a default location that links into the Erden directories is
            // refused, not kept.
            result[location.name] = sharedLocation(location, fallback, {
                paths,
                kind,
                protectedDirectories,
                realLocation,
            });
        }
    }
    if (pnpmStore && result.pnpm_config_store_dir === undefined) {
        // Without a record of the install, a store of the run's own rather than one in the temporary home.
        const installed = installedPnpmStore(root, paths);
        result.pnpm_config_store_dir =
            installed === undefined
                ? paths.join(cacheRoot, 'pnpm-store')
                : sharedLocation({ name: 'pnpm_config_store_dir' }, installed, {
                      paths,
                      kind,
                      protectedDirectories,
                      realLocation,
                  });
    }
    const ownTemporary = paths.join(cacheRoot, 'tmp');
    {
        // The run's own temporary directory is where a refused one is moved: check it as a shared location is.
        const real = realLocation(ownTemporary, paths);
        // (The worktree, and so this directory, may itself be under the home; only the Erden directories are refused.)
        if (
            protectedDirectories.some(
                (directory) =>
                    isInside(real, directory, paths) || isInside(real, realLocation(directory, paths), paths),
            )
        ) {
            throw new Error(`${ownTemporary} leads into the user's Erden directories; remove that link`);
        }
    }
    for (const name of TEMPORARY_VARIABLES) {
        const value = read(name);
        if (value === undefined) {
            continue;
        }
        const resolved = paths.isAbsolute(value) ? paths.resolve(value) : undefined;
        // Outside the home both as written and with links resolved on both sides, as for a shared location.
        const kept =
            resolved !== undefined &&
            kind(resolved) === 'directory' &&
            ![home, ...protectedDirectories].some((directory) => {
                const real = realLocation(resolved, paths);
                return (
                    isInside(resolved, directory, paths) ||
                    isInside(real, directory, paths) ||
                    isInside(real, realLocation(directory, paths), paths)
                );
            });
        result[name] = kept ? resolved : ownTemporary;
        if (!kept && create) {
            mkdirSync(ownTemporary, { recursive: true });
        }
    }
    result.npm_config_cache = paths.join(cacheRoot, 'npm');
    result.npm_config_logs_dir = paths.join(cacheRoot, 'npm', '_logs');
    result.pnpm_config_cache_dir = paths.join(cacheRoot, 'pnpm');
    result.COREPACK_HOME = paths.join(cacheRoot, 'corepack');
    result.COREPACK_ENABLE_DOWNLOAD_PROMPT = '0';
    // Every location the run makes for itself, checked as a shared location is: none may lead into the Erden
    // directories through a link left in the tool cache.
    for (const own of [
        cacheRoot,
        ownTemporary,
        result.npm_config_cache,
        result.npm_config_logs_dir,
        result.pnpm_config_cache_dir,
        result.COREPACK_HOME,
        ...(result.pnpm_config_store_dir === paths.join(cacheRoot, 'pnpm-store') ? [result.pnpm_config_store_dir] : []),
    ]) {
        const real = realLocation(own, paths);
        if (
            protectedDirectories.some(
                (directory) =>
                    isInside(real, directory, paths) || isInside(real, realLocation(directory, paths), paths),
            )
        ) {
            throw new Error(`${own} leads into the user's Erden directories; remove that link`);
        }
    }
    // And every link anywhere below the tool cache (npm's _cacache, a generated pnpm store, and whatever a tool makes
    // there next): the run writes through all of it. The whole tree is scanned, up to TOOL_CACHE_SCAN_LIMIT entries.
    const linked = linkInto(cacheRoot, paths, protectedDirectories, realLocation, TOOL_CACHE_SCAN_LIMIT);
    if (linked !== undefined) {
        throw new Error(`${linked} leads into the user's Erden directories; remove that link`);
    }
    return result;
}

/** A kept location's value, resolved, after checking it as SHARED_LOCATIONS says. */
function sharedLocation(
    { name, kind: expected, command, output },
    value,
    { paths, kind, protectedDirectories, realLocation },
) {
    if (command === true && /^[\w.-]+$/u.test(value)) {
        return value;
    }
    function refuse(reason) {
        throw new Error(
            `${name}=${value} ${reason}; a test run keeps it only as an absolute path` +
                `${expected === undefined ? '' : ` to an existing ${expected}`} outside the user's Erden directories`,
        );
    }
    if (!paths.isAbsolute(value)) {
        refuse('is not an absolute path');
    }
    const resolved = paths.resolve(value);
    if (expected !== undefined && kind(resolved) !== expected) {
        refuse(`is not an existing ${expected}`);
    }
    // Lexically, and again with symbolic links resolved on both sides: a link elsewhere that leads into an Erden
    // directory (or an Erden directory reached through a linked home) names the same files.
    const real = realLocation(resolved, paths);
    if (
        protectedDirectories.some(
            (directory) =>
                isInside(resolved, directory, paths) ||
                isInside(real, directory, paths) ||
                isInside(real, realLocation(directory, paths), paths),
        )
    ) {
        refuse("is in the user's Erden directories");
    }
    // A location a run writes into: an existing link below it that leads into the Erden directories would be followed
    // by the writer, so it is refused too.
    if (output === true && kind(resolved) === 'directory') {
        const linked = linkInto(resolved, paths, protectedDirectories, realLocation);
        if (linked !== undefined) {
            refuse(`holds ${linked}, a link into the user's Erden directories`);
        }
    }
    return resolved;
}

/** The first symbolic link below `directory` whose target is in `protectedDirectories`, or undefined. */
function linkInto(directory, paths, protectedDirectories, realLocation, limit = 100_000) {
    const pending = [directory];
    // Real directories already listed: a link to a directory is followed (a writer goes through it too), once.
    const listed = new Set();
    let visited = 0;
    while (pending.length > 0) {
        const current = pending.pop();
        const realCurrent = realLocation(current, paths);
        if (listed.has(realCurrent)) {
            continue;
        }
        listed.add(realCurrent);
        let entries;
        try {
            entries = readdirSync(current, { withFileTypes: true });
        } catch (error) {
            if (error?.code === 'ENOENT') {
                continue;
            }
            // A directory that cannot be listed may still be written through by name: fail closed.
            throw new Error(
                `${current} cannot be listed (${error?.code ?? error}) to check it for links into the Erden directories`,
            );
        }
        for (const entry of entries) {
            visited += 1;
            if (visited > limit) {
                throw new Error(`${directory} holds too many entries to check for links into the Erden directories`);
            }
            const path = paths.join(current, entry.name);
            if (entry.isSymbolicLink()) {
                const real = realLocation(path, paths);
                if (
                    protectedDirectories.some(
                        (protectedDirectory) =>
                            isInside(real, protectedDirectory, paths) ||
                            isInside(real, realLocation(protectedDirectory, paths), paths),
                    )
                ) {
                    return path;
                }
                if (statSync(path, { throwIfNoEntry: false })?.isDirectory()) {
                    pending.push(path);
                }
            } else if (entry.isDirectory()) {
                pending.push(path);
            }
        }
    }
    return undefined;
}

/**
 * `path` with every symbolic link resolved: the real path of its longest existing ancestor, followed by the components
 * that do not exist yet (a report a run is about to write). A link created after this check is not seen; the check
 * guards against a location that already leads into the user's Erden directories.
 */
export function existingRealLocation(path, paths = process.platform === 'win32' ? win32 : posix, depth = 0) {
    const missing = [];
    let current = path;
    for (;;) {
        try {
            return paths.join(realpathSync(current), ...missing.reverse());
        } catch (error) {
            if (error?.code !== 'ENOENT' && error?.code !== 'ENOTDIR') {
                throw error;
            }
        }
        // A link whose target does not exist yet (realpath fails on it): writing through it creates the target, so
        // follow it as the writer would.
        if (lstatSync(current, { throwIfNoEntry: false })?.isSymbolicLink()) {
            if (depth >= 40) {
                throw new Error(`${path} has too many levels of symbolic links`);
            }
            const target = paths.resolve(paths.dirname(current), readlinkSync(current));
            return paths.join(existingRealLocation(target, paths, depth + 1), ...missing.reverse());
        }
        const parent = paths.dirname(current);
        if (parent === current) {
            return path;
        }
        missing.push(paths.basename(current));
        current = parent;
    }
}

/** Reads a variable of `source` by name; on Windows, whatever its case, as Windows itself does. */
function variableReader(source, platform) {
    if (platform !== 'win32') {
        return (name) => source[name];
    }
    const names = new Map(Object.keys(source).map((name) => [name.toUpperCase(), name]));
    return (name) => {
        const actual = names.get(name.toUpperCase());
        return actual === undefined ? undefined : source[actual];
    };
}

/** What `path` names on this host: 'directory', 'file', or undefined. */
function pathKind(path) {
    const stats = statSync(path, { throwIfNoEntry: false });
    return stats === undefined ? undefined : stats.isDirectory() ? 'directory' : 'file';
}

/**
 * The store pnpm installed `root` from, as its install record (node_modules/.modules.yaml) names it, without the
 * store's layout version. pnpm writes the record as JSON, which is YAML; the store path is read as a JSON string.
 */
export function installedPnpmStore(root = worktree, paths = process.platform === 'win32' ? win32 : posix) {
    let record;
    try {
        record = readFileSync(join(root, 'node_modules', '.modules.yaml'), 'utf8');
    } catch {
        return undefined;
    }
    const match = /"storeDir"\s*:\s*("(?:[^"\\]|\\.)*")/u.exec(record);
    if (match === null) {
        return undefined;
    }
    let store;
    try {
        store = String(JSON.parse(match[1])).replace(/[\\/]v\d+$/u, '');
    } catch {
        return undefined;
    }
    return paths.isAbsolute(store) ? store : undefined;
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

/** Makes `target` hold exactly the variables of `environment`: every other one is removed. */
export function replaceEnvironment(target, environment) {
    for (const name of Object.keys(target)) {
        if (!Object.hasOwn(environment, name)) {
            delete target[name];
        }
    }
    return Object.assign(target, environment);
}

/** Makes the user directories under `root` and returns the variables that point at them, with the root's own. */
export function userDirectoriesUnder(root) {
    const variables = {};
    for (const [name, directory] of Object.entries(USER_DIRECTORIES)) {
        const path = join(root, directory);
        mkdirSync(path, { recursive: true, mode: 0o700 });
        variables[name] = path;
    }
    variables[ISOLATED_HOME_VARIABLE] = root;
    return variables;
}

/**
 * Whether `environment` is already a run's isolated one (built by testEnvironment, with its home variables naming the
 * root ERDEN_ISOLATED_HOME names), as in every process a gate step, an isolating script or a vitest worker starts.
 */
export function isolatedEnvironment(environment) {
    const root = environment[ISOLATED_HOME_VARIABLE];
    return (
        root !== undefined &&
        root.length > 0 &&
        Object.entries(USER_DIRECTORIES).every(([name, directory]) => environment[name] === join(root, directory))
    );
}

/**
 * A vitest worker's environment: the one it has when the run is already isolated (a gate step, whose own variables,
 * such as where the determinism requests go, must reach the tests), and otherwise one built from scratch that keeps
 * vitest's own variables.
 */
export function workerEnvironment(environment) {
    // This process started with them: dropping them from the environment would not undo them.
    checkStartupOptions(environment);
    if (isolatedEnvironment(environment)) {
        return inheritedEnvironment(environment, { keep: VITEST_VARIABLES });
    }
    return testEnvironment(environment, { keep: VITEST_VARIABLES });
}

/** Names the variables a gate step sets for itself (scripts/gate.mjs), comma-separated, so they pass inherited runs. */
export const STEP_VARIABLES_VARIABLE = 'ERDEN_STEP_VARIABLES';

/**
 * An inherited isolated environment, filtered as testEnvironment builds a fresh one: only the variables it would keep
 * pass (COPIED_VARIABLES, PATH, SHARED_LOCATIONS, the temporary, user-directory and tool-cache variables, `keep`), plus
 * the names a gate step declared in STEP_VARIABLES_VARIABLE. Everything else, NODE_OPTIONS and NODE_V8_COVERAGE
 * included, is dropped. Every location it keeps is checked (checkInheritedLocations).
 */
export function inheritedEnvironment(environment, { keep = [], platform = process.platform } = {}) {
    checkInheritedLocations(environment, { platform });
    const declared = (environment[STEP_VARIABLES_VARIABLE] ?? '')
        .split(',')
        .map((name) => name.trim())
        .filter((name) => name !== '');
    const allowed = new Set(
        [
            ...COPIED_VARIABLES,
            'PATH',
            ...SHARED_LOCATIONS.map((location) => location.name),
            ...TEMPORARY_VARIABLES,
            ...ISOLATION_VARIABLES,
            ...Object.keys(USER_DIRECTORIES),
            ...keep,
            ...declared,
            STEP_VARIABLES_VARIABLE,
        ].map((name) => (platform === 'win32' ? name.toUpperCase() : name)),
    );
    // A declaration comes from the environment being checked, so what it lets through is checked as a location too.
    for (const name of declared) {
        const value = environment[name];
        if (value === undefined || value === '') {
            continue;
        }
        // One location, named absolutely as stepEnvironment's are: a relative one resolves against whatever
        // directory a process runs in.
        if (!(platform === 'win32' ? win32 : posix).isAbsolute(value)) {
            throw new Error(`${name}=${value} is not an absolute path; an isolated run names its locations absolutely`);
        }
        assertOutsideErdenDirectories(value, name, environment, platform);
    }
    const result = {};
    for (const [name, value] of Object.entries(environment)) {
        if (allowed.has(platform === 'win32' ? name.toUpperCase() : name)) {
            result[name] = value;
        }
    }
    return result;
}

/**
 * The Node options an isolated run may start with (NODE_OPTIONS and its command line): those that write no file. Any
 * other option is refused, whatever its value, as Node applies it at startup and changing the environment afterward
 * does not undo it. A test that needs another sets it for a child it starts. Listed by name; ALLOWED_OPTION_PREFIXES
 * adds the families whose members write nothing.
 */
const ALLOWED_OPTIONS = Object.freeze([
    '--conditions',
    '-C',
    '--disable-warning',
    '--enable-source-maps',
    '--experimental-addon-modules',
    '--experimental-import-meta-resolve',
    '--experimental-strip-types',
    '--experimental-vm-modules',
    '--expose-gc',
    '--import',
    '--input-type',
    '--loader',
    '--max-http-header-size',
    '--max-old-space-size',
    '--max-semi-space-size',
    '--network-family-autoselection-attempt-timeout',
    '--require',
    '-r',
    '--secure-heap',
    '--secure-heap-min',
    '--stack-size',
    '--stack-trace-limit',
    '--test',
    '--test-concurrency',
    '--test-coverage-branches',
    '--test-coverage-functions',
    '--test-coverage-lines',
    '--test-force-exit',
    '--test-isolation',
    '--test-name-pattern',
    '--test-only',
    '--test-skip-pattern',
    '--test-timeout',
    '--tls-cipher-list',
    '--unhandled-rejections',
    '--use-largepages',
    '--v8-pool-size',
    '--watch-kill-signal',
    '--zero-fill-buffers',
    // Defaults node --test passes on to every test process: an inspector that is not started, intervals and a signal.
    '--cpu-prof-interval',
    '--heap-prof-interval',
    '--inspect-port',
    '--inspect-publish-uid',
    '--node-snapshot',
    '--report-signal',
]);

/**
 * Options that only turn a feature off (--no-*). Experimental options are listed one by one in ALLOWED_OPTIONS, as some
 * of that family write files.
 */
const ALLOWED_OPTION_PREFIXES = Object.freeze(['--no-']);

/** Output options allowed only at the exact defaults node --test passes on (they write nothing, or below the cwd). */
const ALLOWED_DEFAULTS = Object.freeze([
    '--heapsnapshot-near-heap-limit=0',
    '--trace-event-file-pattern=node_trace.${rotation}.log',
]);

/** Options whose next argument is a value (code or a module), not another option. */
const VALUE_OPTIONS = Object.freeze([
    '--eval',
    '-e',
    '--print',
    '-p',
    '--require',
    '-r',
    '--import',
    '--conditions',
    '-C',
]);

/**
 * NODE_OPTIONS split into its arguments as Node splits it (src/node_options.cc): on ASCII spaces outside double quotes, the quotes removed and
 * a backslash escaping the character after it inside them.
 */
export function nodeOptionsWords(value) {
    // As Node: an empty word (a standalone "") is dropped, and malformed quoting stops Node before any check runs.
    const words = [];
    let word = '';
    let quoted = false;
    for (let index = 0; index < value.length; index += 1) {
        const character = value[index];
        if (quoted && character === '\\' && index + 1 < value.length) {
            word += value[index + 1];
            index += 1;
        } else if (character === '"') {
            quoted = !quoted;
        } else if (!quoted && character === ' ') {
            if (word !== '') {
                words.push(word);
            }
            word = '';
        } else {
            word += character;
        }
    }
    if (word !== '') {
        words.push(word);
    }
    return words;
}

function allowedOption(option, whole) {
    if (ALLOWED_DEFAULTS.includes(whole)) {
        return true;
    }
    return ALLOWED_OPTIONS.includes(option) || ALLOWED_OPTION_PREFIXES.some((prefix) => option.startsWith(prefix));
}

/**
 * Throws when `options` (NODE_OPTIONS split on whitespace, or process.execArgv as given) holds an option outside the
 * allowed ones. A value given as the next argument (--eval's code, --require's module) is skipped, not read as options.
 */
function checkNodeOptions(options, name) {
    for (let index = 0; index < options.length; index += 1) {
        const whole = options[index];
        if (whole === '' || !whole.startsWith('-')) {
            continue;
        }
        const option = whole.split('=')[0].replaceAll('_', '-');
        if (option === '--eval' || option === '-e' || option === '--print' || option === '-p') {
            index += whole.includes('=') ? 0 : 1;
            continue;
        }
        if (!allowedOption(option, whole)) {
            throw new Error(`${name} holds ${option}, which an isolated run does not take: Node applies it at startup`);
        }
        if (VALUE_OPTIONS.includes(option) && !whole.includes('=')) {
            index += 1;
        }
    }
}

/**
 * What Node applied at startup and cannot be undone by changing the environment afterward: its output options
 * (NODE_OPTIONS, command-line flags) are refused, the coverage and report directories must be outside the user's
 * Erden directories, and the report settings are turned off for this process.
 */
export function checkStartupOptions(environment = process.env, platform = process.platform) {
    const paths = platform === 'win32' ? win32 : posix;
    checkNodeOptions(nodeOptionsWords(environment.NODE_OPTIONS ?? ''), 'NODE_OPTIONS');
    checkNodeOptions(process.execArgv, 'the Node command line');
    // Single locations, checked whole.
    for (const [name, value] of [
        ['NODE_V8_COVERAGE', environment.NODE_V8_COVERAGE],
        ['the Node report directory', process.report?.directory],
    ]) {
        if (value !== undefined && value !== '') {
            assertOutsideErdenDirectories(paths.resolve(value), name, environment, platform);
        }
    }
    if (process.report !== undefined) {
        process.report.reportOnSignal = false;
        process.report.reportOnFatalError = false;
        process.report.reportOnUncaughtException = false;
    }
}

/**
 * The Erden directories of the user's real home (from the account database, since an isolated environment's HOME is
 * the temporary one), and those `environment` names.
 */
function realErdenDirectories(environment, platform = process.platform) {
    const realHome = userInfo().homedir;
    return [
        ...new Set([
            ...userErdenDirectories({}, realHome, platform),
            ...userErdenDirectories(environment, realHome, platform),
        ]),
    ];
}

/**
 * Checks an inherited, already isolated environment as testEnvironment checks a fresh one: every shared or output
 * location it names must lead outside the user's real Erden directories. A matching isolation marker alone is not
 * trusted. Throws, naming the variable, when one does not.
 */
export function checkInheritedLocations(environment, { platform = process.platform, kind = pathKind } = {}) {
    const paths = platform === 'win32' ? win32 : posix;
    const protectedDirectories = realErdenDirectories(environment, platform);
    const read = variableReader(environment, platform);
    for (const location of SHARED_LOCATIONS) {
        const value = read(location.name);
        if (value !== undefined) {
            sharedLocation(location, value, {
                paths,
                kind,
                protectedDirectories,
                realLocation: existingRealLocation,
            });
        }
    }
    // And every other location it names: the temporary directories, the user directories and the tool caches, each
    // with the links in and below it, as testEnvironment checks the run's own.
    for (const name of [
        ...TEMPORARY_VARIABLES,
        ...Object.keys(USER_DIRECTORIES),
        ISOLATED_HOME_VARIABLE,
        'npm_config_cache',
        'npm_config_logs_dir',
        'pnpm_config_cache_dir',
        'COREPACK_HOME',
    ]) {
        const value = read(name);
        if (value === undefined || value === '') {
            continue;
        }
        // A relative location resolves against whatever directory a process runs in: refused, as testEnvironment
        // never sets one.
        if (!paths.isAbsolute(value)) {
            throw new Error(`${name}=${value} is not an absolute path; an isolated run names its locations absolutely`);
        }
        assertOutsideErdenDirectories(value, name, environment, platform);
        // The tool caches also by their contents (a test fills the temporary and user directories itself, so those
        // are checked by where they lead only, which keeps this cheap for every worker).
        const toolCache = [
            'npm_config_cache',
            'npm_config_logs_dir',
            'pnpm_config_cache_dir',
            'COREPACK_HOME',
        ].includes(name);
        if (toolCache && kind(paths.resolve(value)) === 'directory') {
            const linked = linkInto(
                paths.resolve(value),
                paths,
                protectedDirectories,
                existingRealLocation,
                TOOL_CACHE_SCAN_LIMIT,
            );
            if (linked !== undefined) {
                throw new Error(`${name}: ${linked} leads into the user's Erden directories; remove that link`);
            }
        }
    }
}

/**
 * Throws unless `path` (a directory a run is about to create files in) leads outside the user's real Erden
 * directories, with links resolved on both sides.
 */
export function assertOutsideErdenDirectories(path, name, environment = process.env, platform = process.platform) {
    const paths = platform === 'win32' ? win32 : posix;
    const resolved = paths.resolve(path);
    const real = existingRealLocation(resolved, paths);
    for (const directory of realErdenDirectories(environment, platform)) {
        if (
            isInside(resolved, directory, paths) ||
            isInside(real, directory, paths) ||
            isInside(real, existingRealLocation(directory, paths), paths)
        ) {
            throw new Error(`${name} ${path} leads into the user's Erden directories (${directory})`);
        }
    }
}

/**
 * Gives this process, and every process it starts, an environment built from scratch (testEnvironment) with a
 * temporary home that is removed when it exits, unless a run that started it has already given it one: the home
 * variables then name the root that ERDEN_ISOLATED_HOME does. `keep` names the script's own inputs, kept as they are.
 * Returns the root.
 */
export function isolateProcessHome({ prefix = 'erden-isolated-home-', keep = [] } = {}) {
    checkStartupOptions(process.env);
    if (isolatedEnvironment(process.env)) {
        // Inherited, so not built here: filtered and checked all the same.
        replaceEnvironment(process.env, inheritedEnvironment(process.env, { keep }));
        return process.env[ISOLATED_HOME_VARIABLE];
    }
    replaceEnvironment(process.env, testEnvironment(process.env, { pnpmStore: true, keep }));
    const root = mkdtempSync(join(tmpdir(), prefix));
    applyEnvironment(process.env, userDirectoriesUnder(root));
    process.on('exit', () => {
        rmSync(root, { recursive: true, force: true, maxRetries: 3 });
    });
    return root;
}

/** The Erden directories in the user's real home that a test run must leave alone, for `environment`. */
export function userErdenDirectories(environment = process.env, home = homedir(), platform = process.platform) {
    if (platform === 'win32') {
        // The default location always, and LOCALAPPDATA's too when the environment moves it.
        const directories = [win32.join(home, 'AppData', 'Local', 'Erden')];
        if (environment.LOCALAPPDATA !== undefined && environment.LOCALAPPDATA !== '') {
            directories.push(win32.join(environment.LOCALAPPDATA, 'Erden'));
        }
        return [...new Set(directories)];
    }
    // The default locations always, and the XDG ones too when the environment moves them: a run told to use other
    // XDG directories must still leave the defaults alone.
    const directories = [
        posix.join(home, '.config', 'erden'),
        posix.join(home, '.cache', 'erden'),
        posix.join(home, '.local', 'share', 'erden'),
        ...['XDG_CONFIG_HOME', 'XDG_CACHE_HOME', 'XDG_DATA_HOME']
            .map((name) => environment[name])
            .filter((value) => value !== undefined && value !== '')
            .map((value) => posix.join(value, 'erden')),
    ];
    return [...new Set(directories)];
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

function isInside(path, root, paths = process.platform === 'win32' ? win32 : posix) {
    const rest = paths.relative(root, path);
    // Outside only when the first component is `..` itself: `..report.json` is a name inside `root`.
    const outside = rest === '..' || rest.startsWith(`..${paths.sep}`);
    return rest === '' || (!outside && !paths.isAbsolute(rest));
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
