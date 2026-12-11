// The factory gate's two commands: `pnpm run check:cached` and `pnpm run test:cached` (docs/gate.md). Together they run
// everything .github/workflows/ci.yml and the engine workflows run that this host can run, as full suites, with the
// engines from the host-shared cache (scripts/engine-cache.mjs). A change set of documentation only runs the checks that
// read documentation instead, by the rule CI's `changes` job applies (scripts/ci-changes.mjs, one source).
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

import { changedFiles, classifyChanges } from './ci-changes.mjs';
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
/** `cargo test` of an engine. Cargo's own lock serializes concurrent gates; dependency builds are shared by worktrees. */
function cargo(name) {
    return {
        name: `cargo test ${name}`,
        // --release: the engines' process tests have wall-clock limits that an unoptimized build overruns on this host.
        argv: ['cargo', 'test', '--release', '--locked'],
        cwd: name, // rustup reads rust-toolchain.toml from the working directory
        env: { CARGO_TARGET_DIR: join(cacheRoot(), 'cargo-target', name) },
    };
}

const bootstrap = { ...pnpm('bootstrap:workspace'), fatal: true };

// audit.yml, on pull requests and pushes to main: the tree, then every commit's emails and message.
const audits = [
    pnpm('audit'),
    node('audit history', 'scripts/audit-open-tree.mjs', '.', '--history', '--no-containers'),
];

/**
 * ci.yml's `full` output for this checkout: HEAD against its merge base with origin/main. Uncommitted changes, no
 * origin/main to compare with and `ERDEN_GATE_FULL=1` all run everything.
 */
export function suiteDecision({
    base = 'origin/main',
    head = 'HEAD',
    root = repository,
    environment = process.env,
} = {}) {
    if (environment.ERDEN_GATE_FULL === '1') {
        return { full: true, reason: 'ERDEN_GATE_FULL=1' };
    }
    try {
        const dirty = execFileSync('git', ['-C', root, 'status', '--porcelain'], { encoding: 'utf8' }).trim() !== '';
        if (dirty) {
            return { full: true, reason: 'the working tree has uncommitted changes' };
        }
        const files = changedFiles(base, head, root);
        const { full } = classifyChanges(files);
        return { full, reason: `${String(files.length)} files changed since the merge base with ${base}` };
    } catch (error) {
        return { full: true, reason: `no comparison with ${base} (${error.message.split('\n')[0]})` };
    }
}

export function checkSteps({ full = true } = {}) {
    if (!full) {
        // ci.yml's documentation-only path, `pnpm run check:docs`, split with testSteps; then audit.yml.
        return [bootstrap, pnpm('check:boundaries'), pnpm('format:check'), ...audits];
    }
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
        ...audits,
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

export function testSteps({ scratch, full = true }) {
    if (!full) {
        return [bootstrap, pnpm('test:guards')];
    }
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
        pnpm('test:cli:archive'),
        pnpm('test:guards'),
        pnpm('test:workspace'),
        pnpm('test:distribution:clean'),
        pnpm('test:distribution:clean:pnpm'),
        cargo('reasoner'),
        cargo('shacl'),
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
    const environment = { ...process.env, PATH: path, TMPDIR: TEMPORARY };
    const scratch = mkdtempSync(join(TEMPORARY, 'erden-gate-'));
    const decision = suiteDecision();
    process.stdout.write(`gate: ${decision.full ? 'every suite' : 'documentation checks only'} (${decision.reason})\n`);
    const steps = mode === 'check' ? checkSteps(decision) : testSteps({ scratch, full: decision.full });
    environment.ERDEN_REASONER_BIN = join(repository, 'reasoner', 'source-build', hostTarget(), 'erden-reasoner');
    const failures = [];
    const started = Date.now();
    try {
        for (const step of steps) {
            if (!runStep(step, environment)) {
                failures.push(step.name);
                if (step.fatal) {
                    break;
                }
            }
        }
    } finally {
        rmSync(scratch, { recursive: true, force: true });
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
