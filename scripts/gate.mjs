// The factory gate's two commands: `pnpm run check:cached` and `pnpm run test:cached` (docs/gate.md). Together they run
// everything .github/workflows/ci.yml and the engine workflows run that this host can run, as full suites, with the
// engines from the host-shared cache (scripts/engine-cache.mjs).
//
//   node scripts/gate.mjs <check|test>
//
// Every step runs even after a failure (the failures are listed at the end), except that a failed bootstrap or engine
// step stops the run, since nothing after it means anything. The script does not take the host's heavy-run lock: the
// `gate` command already holds the host's slot. It wraps itself once in a 16G systemd scope at the lowest priority.
import { execFileSync, spawnSync } from 'node:child_process';
import { chmodSync, existsSync, lstatSync, mkdirSync, mkdtempSync, readFileSync, rmSync } from 'node:fs';
import { homedir } from 'node:os';
import { join, resolve } from 'node:path';

import { cacheRoot, hostTarget } from './engine-cache.mjs';
import {
    ISOLATED_HOME_VARIABLE,
    applyEnvironment,
    changedEntries,
    installedPnpmStore,
    otherTestRuns,
    snapshotDirectories,
    toolchainEnvironment,
    userDirectoriesUnder,
    userErdenDirectories,
} from './lib/isolated-home.mjs';

const repository = resolve(import.meta.dirname, '..');
const TEMPORARY = '/mnt/fast/tmp';

/** The `PATH` that puts the pinned Node first (from nvm), so that every step runs the toolchain CI runs. */
export function pinnedPath(environment = process.env, root = repository) {
    const version = readFileSync(join(root, '.node-version'), 'utf8').trim();
    const nvm = environment.NVM_DIR ?? join(homedir(), '.nvm');
    const bin = join(nvm, 'versions', 'node', `v${version}`, 'bin');
    if (!existsSync(join(bin, 'node'))) {
        throw new Error(
            `Node ${version} (.node-version) is not installed at ${bin}; install it with \`nvm install ${version}\``,
        );
    }
    return `${bin}:${environment.PATH ?? ''}`;
}

function pnpm(script, ...rest) {
    return { name: `pnpm run ${script}`, argv: ['pnpm', 'run', script, ...rest] };
}
function node(name, ...args) {
    return { name, argv: ['node', ...args] };
}
function engine(name, ...args) {
    return {
        name: `engine ${name}`,
        argv: ['node', 'scripts/engine-cache.mjs', 'ensure', ...args],
        fatal: true,
    };
}
/** `cargo test` of an engine, the native gate or the native CLI front. Cargo's own lock serializes concurrent gates; dependency builds are shared by worktrees. */
function cargo(name) {
    return {
        name: `cargo test ${name}`,
        // --release: the engines' process tests have wall-clock limits that an unoptimized build overruns on this host.
        argv: ['cargo', 'test', '--release', '--locked'],
        cwd: name, // rustup reads rust-toolchain.toml from the working directory
        env: { CARGO_TARGET_DIR: join(cacheRoot(), 'cargo-target', name) },
    };
}

// The workspace install runs with the gate's own environment, not the tests' temporary home, as an install outside the
// gate does: pnpm's real store and cache, and its Corepack.
const bootstrap = { ...pnpm('bootstrap:workspace'), fatal: true, isolated: false };

export function checkSteps() {
    return [
        bootstrap,
        engine('shacl', 'shacl'),
        pnpm('check:shacl:engine'),
        pnpm('check:distribution:closure'),
        pnpm('check:boundaries'),
        pnpm('check:dependency-pins'),
        pnpm('format:check'),
        pnpm('check:package-packs'),
        pnpm('lint'),
        pnpm('typecheck'),
        // audit.yml, on pull requests and pushes to main: the tree, then every commit's emails and message.
        pnpm('audit'),
        node('audit history', 'scripts/audit-open-tree.mjs', '.', '--history', '--no-containers'),
    ];
}

/** The musl binary of `engine` in the engine cache (after `ensure --musl`), and the build record beside it. */
function muslEntry(engine, target) {
    const key = spawnSync('node', ['scripts/engine-cache.mjs', 'key', engine, '--musl'], {
        cwd: repository,
        encoding: 'utf8',
    });
    if (key.status !== 0) {
        throw new Error(key.stderr);
    }
    const entry = key.stdout.trim().split('\n')[1];
    return { binary: join(entry, 'files', target, `erden-${engine}`), record: join(entry, 'files', `${target}.json`) };
}

export function testSteps({ scratch }) {
    const target = hostTarget();
    const musl = hostTarget('musl');
    const requests = join(scratch, 'determinism-requests');
    const answers = join(scratch, 'determinism-answers');
    const shaclRequests = join(scratch, 'shacl-determinism-requests');
    const shaclAnswers = join(scratch, 'shacl-determinism-answers');
    const reference = join(scratch, 'shacl-engine');
    const shaclDirectory = join(repository, 'shacl', 'qualification');
    const reasonerBinary = join(repository, 'reasoner', 'source-build', target, 'erden-reasoner');
    const shaclBinary = join(
        repository,
        'shacl',
        target.startsWith('x86_64') ? 'linux-x64-gnu' : 'linux-arm64-gnu',
        'bin',
        'erden-shacl',
    );
    return [
        bootstrap,
        engine('shacl', 'shacl'),
        engine('reasoner', 'reasoner'),
        engine('shacl (musl)', 'shacl', '--musl'),
        engine('reasoner (musl)', 'reasoner', '--musl'),
        pnpm('build:runtime'),
        pnpm('test:cli:packed'),
        // The archive's native front: one build of HEAD in the pinned builder image, kept by its sources' key.
        { ...pnpm('test:cli:archive'), env: { ERDEN_FRONT_CACHE: join(cacheRoot(), 'fronts') } },
        pnpm('test:guards'),
        pnpm('test:workspace'),
        pnpm('test:distribution:clean'),
        pnpm('test:distribution:clean:pnpm'),
        cargo('reasoner'),
        cargo('shacl'),
        cargo('native-gate'),
        cargo('native-cli'),
        cargo('native-package-format'),
        // reasoner-build.yml: the determinism request set, answered by each built binary (glibc and musl). The comparison is not run: it requires the answers of all six platforms.
        {
            name: 'reasoner determinism requests',
            argv: ['pnpm', 'run', 'determinism:requests'],
            env: { ERDEN_DETERMINISM_REQUESTS_OUT: requests },
        },
        node(
            'reasoner determinism run (glibc)',
            'reasoner/qualification/determinism.mjs',
            'run',
            '--binary',
            reasonerBinary,
            '--record',
            `reasoner/source-build/${target}.json`,
            '--requests',
            requests,
            '--out',
            join(answers, target),
        ),
        {
            name: 'reasoner determinism run (musl)',
            argv: () => {
                const { binary, record } = muslEntry('reasoner', musl);
                return [
                    'node',
                    'reasoner/qualification/determinism.mjs',
                    'run',
                    '--binary',
                    binary,
                    '--record',
                    record,
                    '--requests',
                    requests,
                    '--out',
                    join(answers, musl),
                ];
            },
        },
        // shacl-build.yml: determinism, then the W3C suite and the Core cross-check.
        node('shacl determinism requests', 'shacl/qualification/determinism.mjs', 'requests', '--out', shaclRequests),
        node(
            'shacl determinism run (glibc)',
            'shacl/qualification/determinism.mjs',
            'run',
            '--binary',
            shaclBinary,
            '--requests',
            shaclRequests,
            '--out',
            join(shaclAnswers, target),
        ),
        {
            name: 'shacl determinism run (musl)',
            argv: () => [
                'node',
                'shacl/qualification/determinism.mjs',
                'run',
                '--binary',
                muslEntry('shacl', musl).binary,
                '--requests',
                shaclRequests,
                '--out',
                join(shaclAnswers, musl),
            ],
        },
        node(
            'shacl determinism compare',
            'shacl/qualification/determinism.mjs',
            'compare',
            '--answers',
            shaclAnswers,
            '--out',
            join(scratch, 'shacl-determinism-comparison'),
        ),
        {
            name: 'shacl reference install',
            argv: [
                'sh',
                '-c',
                `mkdir -p "${reference}" && cp "${shaclDirectory}/reference/shacl-engine/package.json" "${shaclDirectory}/reference/shacl-engine/package-lock.json" "${reference}/" && cd "${reference}" && npm ci --ignore-scripts --no-audit --no-fund`,
            ],
        },
        node(
            'shacl W3C suite',
            'shacl/qualification/harness/suite.mjs',
            '--binary',
            shaclBinary,
            '--out',
            join(scratch, 'suite'),
            '--expect',
            'shacl/qualification/w3c-expected.json',
        ),
        node(
            'shacl Core cross-check',
            'shacl/qualification/harness/cross-check.mjs',
            '--binary',
            shaclBinary,
            '--reference',
            reference,
            '--out',
            join(scratch, 'cross-check.json'),
        ),
    ];
}

/**
 * Gives every tracked file the mode a fresh checkout has under CI's umask 022: 0755 for executables, else 0644. Agent
 * shells run with umask 002, which leaves 0664 files that the archive manifest checks refuse.
 */
export function normalizeModes(root = repository) {
    const listing = execFileSync('git', ['-C', root, 'ls-files', '-s', '-z'], { encoding: 'utf8', maxBuffer: 1 << 28 });
    for (const entry of listing.split('\0')) {
        const match = /^(100644|100755) \S+ \d\t(.+)$/u.exec(entry);
        if (match === null) {
            continue;
        }
        const path = join(root, match[2]);
        if (lstatSync(path, { throwIfNoEntry: false })?.isFile()) {
            chmodSync(path, match[1] === '100755' ? 0o755 : 0o644);
        }
    }
}

/** Up to 20 paths, one per line, and how many more. */
function listed(paths) {
    const shown = paths.slice(0, 20).map((path) => `  ${path}\n`);
    return `${shown.join('')}${paths.length > 20 ? `  and ${String(paths.length - 20)} more\n` : ''}`;
}

function runStep(step, environment) {
    const started = Date.now();
    process.stdout.write(`\ngate: step ${step.name}\n`);
    const argv = typeof step.argv === 'function' ? step.argv() : step.argv;
    const result = spawnSync(argv[0], argv.slice(1), {
        cwd: join(repository, step.cwd ?? ''),
        stdio: 'inherit',
        env: { ...environment, ...step.env },
    });
    const seconds = Math.round((Date.now() - started) / 1000);
    const ok = result.status === 0;
    process.stdout.write(`gate: ${ok ? 'ok' : 'FAILED'} ${step.name} (${String(seconds)} s)\n`);
    return ok;
}

function main() {
    const mode = process.argv[2];
    if (mode !== 'check' && mode !== 'test') {
        throw new Error('Usage: gate.mjs <check|test>');
    }
    process.umask(0o022);
    const path = pinnedPath();
    mkdirSync(TEMPORARY, { recursive: true });
    if (process.env.ERDEN_GATE_WRAPPED !== '1') {
        // Wrap once: one 16G scope at the lowest priority for the whole run, builders and suites included.
        const result = spawnSync(
            'systemd-run',
            ['--user', '--scope', '-q', '-p', 'MemoryMax=16G', 'nice', '-n', '19', 'node', import.meta.filename, mode],
            { stdio: 'inherit', env: { ...process.env, PATH: path, TMPDIR: TEMPORARY, ERDEN_GATE_WRAPPED: '1' } },
        );
        process.exit(result.status ?? 1);
    }
    normalizeModes();
    // Every step runs with a temporary home (scripts/lib/isolated-home.mjs), so no test reads or writes this user's
    // Erden store, caches or configuration, or shares them with another gate. That isolation is what protects them. The
    // snapshot below is a diagnostic only: when the user's Erden directories changed during the run it warns, naming
    // the paths and the other worktrees' test runs (gate.mjs, vitest, the CLI test scripts) seen meanwhile, since a
    // branch without the isolation, or the user's own Erden, may write them at any time.
    const real = userErdenDirectories(process.env);
    const before = snapshotDirectories(real);
    const otherRuns = new Map();
    function sampleOtherRuns() {
        for (const run of otherTestRuns(repository)) {
            otherRuns.set(run.pid, run);
        }
    }
    sampleOtherRuns();
    const home = mkdtempSync(join(TEMPORARY, 'erden-gate-home-'));
    const shared = { ...process.env, PATH: path, TMPDIR: TEMPORARY };
    const environment = { ...shared };
    applyEnvironment(environment, toolchainEnvironment(environment, { pnpmStore: true }));
    applyEnvironment(environment, { ...userDirectoriesUnder(home), [ISOLATED_HOME_VARIABLE]: home });
    const scratch = mkdtempSync(join(TEMPORARY, 'erden-gate-'));
    const steps = mode === 'check' ? checkSteps() : testSteps({ scratch });
    environment.ERDEN_REASONER_BIN = join(repository, 'reasoner', 'source-build', hostTarget(), 'erden-reasoner');
    const failures = [];
    const started = Date.now();
    try {
        for (const step of steps) {
            sampleOtherRuns();
            // The store the workspace install used, once it has run in a fresh worktree.
            environment.pnpm_config_store_dir = installedPnpmStore() ?? environment.pnpm_config_store_dir;
            if (!runStep(step, step.isolated === false ? shared : environment)) {
                failures.push(step.name);
                if (step.fatal) {
                    break;
                }
            }
        }
    } finally {
        rmSync(scratch, { recursive: true, force: true });
        try {
            rmSync(home, { recursive: true, force: true, maxRetries: 3 });
        } catch (error) {
            process.stdout.write(`gate: could not remove the temporary home ${home}: ${String(error)}\n`);
        }
    }
    sampleOtherRuns();
    const changed = changedEntries(before, snapshotDirectories(real));
    if (changed.length > 0) {
        const others = [...new Set([...otherRuns.values()].map((run) => run.cwd))].sort();
        process.stdout.write(
            `\ngate: warning: the user's Erden directories changed during the run (other worktrees' test runs seen: ${
                others.length === 0 ? 'none' : others.join(', ')
            }):\n${listed(changed)}`,
        );
    }
    const seconds = Math.round((Date.now() - started) / 1000);
    if (failures.length > 0) {
        process.stdout.write(`\ngate: ${mode}:cached FAILED after ${String(seconds)} s: ${failures.join(', ')}\n`);
        process.exit(1);
    }
    process.stdout.write(`\ngate: ${mode}:cached passed, ${String(steps.length)} steps, ${String(seconds)} s\n`);
}

if (import.meta.main) {
    main();
}
