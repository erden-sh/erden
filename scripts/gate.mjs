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
/**
 * native-query's getrandom backend, which the native CLI front links on Linux x64 glibc (`erden query`). No Cargo
 * configuration may reach a front build (release/build-front.mjs), so the front's builds pass the cfg in RUSTFLAGS,
 * and in RUSTDOCFLAGS for its doc tests. native-query's own builds read it from native-query/.cargo/config.toml.
 */
const QUERY_ENGINE_RUSTFLAGS = '--cfg getrandom_backend="custom"';

/** The builds that link native-query, and so need its getrandom cfg in RUSTFLAGS and RUSTDOCFLAGS. */
const QUERY_ENGINE_CRATES = new Set(['native-cli', 'native-query']);

/** `cargo test` of an engine, the native gate, the query engine or the native CLI front. Cargo's own lock serializes concurrent gates; dependency builds are shared by worktrees. */
function cargo(name) {
    return {
        name: `cargo test ${name}`,
        // --release: the engines' process tests have wall-clock limits that an unoptimized build overruns on this host.
        argv: ['cargo', 'test', '--release', '--locked'],
        cwd: name, // rustup reads rust-toolchain.toml from the working directory
        env: cargoEnvironment(name),
    };
}

function cargoEnvironment(name) {
    return {
        CARGO_TARGET_DIR: join(cacheRoot(), 'cargo-target', name),
        // native-query's own .cargo/config.toml sets the same cfg; RUSTFLAGS from the environment would replace it.
        ...(QUERY_ENGINE_CRATES.has(name)
            ? { RUSTFLAGS: QUERY_ENGINE_RUSTFLAGS, RUSTDOCFLAGS: QUERY_ENGINE_RUSTFLAGS }
            : {}),
    };
}

/**
 * The release executable of `name` for the CLI differential, installed into `<root>/<name>/bin`. `cargo install` holds
 * the shared target directory's lock over both the build and the copy, so another worktree's gate cannot replace the
 * executable between them. The build reuses the `cargo test` step's dependencies.
 */
function cargoInstall(name, root) {
    return {
        name: `cargo install ${name}`,
        argv: ['cargo', 'install', '--path', '.', '--locked', '--no-track', '--force', '--root', join(root, name)],
        cwd: name,
        env: cargoEnvironment(name),
    };
}

/**
 * The differential's areas (bench/cli/cases/<area>.mjs) that the gate runs: the commands the front answers without
 * Node.js, the store, lock and install commands included. Not doctor, whose healthy report runs `node --version`.
 */
export const DIFF_AREAS = [
    'add',
    'check',
    'check-report',
    'check-text',
    'init',
    'install',
    'lint',
    'path',
    'query',
    'remove',
    'store',
    'update',
];

/**
 * bench/cli/diff.mjs over DIFF_AREAS, with --no-hand-off: the front built above against the Node.js CLI of
 * `build:runtime`. Both executables must sit where a checkout's builds do: the Node.js CLI finds the gate at
 * native-gate/target/release/erden-gate (no variable can point it elsewhere without also changing what the front
 * does), and the front finds the engines from its own path (native-cli/src/engines.rs). So the steps install them
 * there, where diff.mjs looks by default.
 */
function installInCheckout(executable, crate, name) {
    return {
        name: `install ${name} for the differential`,
        argv: ['install', '-D', '-m', '0755', executable, join(repository, crate, 'target', 'release', name)],
    };
}

function differentialSteps(scratch) {
    const executables = join(scratch, 'differential-bin');
    return [
        cargoInstall('native-gate', executables),
        cargoInstall('native-cli', executables),
        installInCheckout(join(executables, 'native-gate', 'bin', 'erden-gate'), 'native-gate', 'erden-gate'),
        installInCheckout(join(executables, 'native-cli', 'bin', 'erden'), 'native-cli', 'erden'),
        node(
            `cli differential (${DIFF_AREAS.join(', ')})`,
            'bench/cli/diff.mjs',
            '--no-hand-off',
            ...DIFF_AREAS.flatMap((area) => ['--area', area]),
        ),
    ];
}

const bootstrap = { ...pnpm('bootstrap:workspace'), fatal: true };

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
        // native-query's corpus (goldens captured from the Node.js CLI), formats, questions, entailment and release
        // query tests. CI's native job runs them too.
        cargo('native-query'),
        cargo('native-cli'),
        cargo('native-package-format'),
        ...differentialSteps(scratch),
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
    return { ok, seconds };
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
    const environment = { ...process.env, PATH: path, TMPDIR: TEMPORARY };
    const scratch = mkdtempSync(join(TEMPORARY, 'erden-gate-'));
    const steps = mode === 'check' ? checkSteps() : testSteps({ scratch });
    environment.ERDEN_REASONER_BIN = join(repository, 'reasoner', 'source-build', hostTarget(), 'erden-reasoner');
    const failures = [];
    const times = [];
    const started = Date.now();
    try {
        for (const step of steps) {
            const { ok, seconds } = runStep(step, environment);
            times.push(`${step.name} ${String(seconds)} s`);
            if (!ok) {
                failures.push(step.name);
                if (step.fatal) {
                    break;
                }
            }
        }
    } finally {
        rmSync(scratch, { recursive: true, force: true });
    }
    // Every step's time, so that what a new step adds to the gate stays measured.
    process.stdout.write(`\ngate: step times: ${times.join('; ')}\n`);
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
