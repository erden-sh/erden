#!/usr/bin/env node
// Per-command latency of the real Erden CLI entry points, on the latency pass fixture copied to a temp directory.
//
//   node bench/cli/run.mjs [--n 30] [--sea <tree>/bin/erden] [--rust <erden>] [--targets <name,...>]
//                          [--gate <erden-gate>] [--only <name,...>] [--telemetry] [--host <label>] [--commit <sha>]
//                          [--record]
//
// Targets: `source` is `node apps/cli/dist/bin.js` (build it first, Node 26.13.1); `sea` is the release single
// executable, the archive tree's bin/erden from release/build-cli-archive.mjs (--sea); `rust` is the native CLI front
// (--rust): native-cli/target/release/erden, which runs `node apps/cli/dist/bin.js` for what it does not answer, or a
// front placed in a release tree as its bin/erden with the single executable moved to lib/erden-node. --targets keeps
// only the named targets. Each command gets a fresh
// scratch root (home, cache, config, tmp and the project), 2 discarded warmup runs, then N timed runs, every run a
// fresh process with the project as its working directory. Reported per command and target: p50 and p95 wall, p50
// CPU (user + system of the whole process tree) and p50 peak RSS, from bench/latency/time-cmd.c.
//
// Every timed run must exit with the command's expected code and print what that command prints; a run that does not
// fails the bench. `check-native-on` runs with ERDEN_FUTURE_FLAGS=nativeGate and ERDEN_NATIVE_GATE (--gate, default
// native-gate/target/release/erden-gate) and must leave the native gate's state and no legacy entailment cache, so a
// silent fallback is a failure. The archive tree does not ship erden-gate, so the single executable's flag-on row uses
// the same --gate; an installed single executable with the flag on falls back to the full check. The front runs the
// gate in process and gets no ERDEN_NATIVE_GATE, which would leave every check to the Node.js CLI.
//
// Telemetry and the update notice are off in every run (DO_NOT_TRACK and the rest, see lib.mjs) unless --telemetry:
// then every run has telemetry on, a stored state whose notice was shown, and the endpoints set to a closed port on
// this machine, so a run queues an event and, at most once a second, starts the background job, which sends nothing
// anywhere. Only a release install runs the session (a source checkout never does), so --telemetry is for the release
// trees. --record appends one row per command and target to bench/cli/results.tsv.
import { appendFileSync, existsSync, mkdirSync, rmSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { parseArgs } from 'node:util';

import { isolateProcessHome } from '../../scripts/lib/isolated-home.mjs';

import { REPO, commit, environment, load, percentile, scratch, targets, timeRun } from './lib.mjs';

// Run with an environment built from scratch and a temporary home (scripts/lib/isolated-home.mjs), so that neither
// this script nor the CLI it runs touches this user's Erden store, caches or settings.
isolateProcessHome();

const { values } = parseArgs({
    options: {
        n: { type: 'string', default: '30' },
        sea: { type: 'string' },
        rust: { type: 'string' },
        targets: { type: 'string' },
        telemetry: { type: 'boolean', default: false },
        gate: { type: 'string', default: join(REPO, 'native-gate/target/release/erden-gate') },
        only: { type: 'string' },
        host: { type: 'string', default: 'host' },
        // The measured commit, where this tree has no git metadata (a copy on another machine).
        commit: { type: 'string' },
        record: { type: 'boolean', default: false },
    },
});
const N = Number(values.n);
const WARMUP = 2;
if (!existsSync(values.gate)) {
    throw new Error(`${values.gate} does not exist; build it with cargo build --release in native-gate/`);
}

function expectPassedCheck(run) {
    const report = JSON.parse(run.stdout);
    if (report.outcome !== 'passed' || run.stderr !== '') {
        throw new Error(`check: outcome ${String(report.outcome)}, stderr ${JSON.stringify(run.stderr)}`);
    }
}

function expectPassedText(run) {
    if (!/^Erden check \S+: PASSED\n/u.test(run.stdout) || run.stderr !== '') {
        throw new Error(`check: ${run.stdout.slice(0, 200)}, stderr ${JSON.stringify(run.stderr)}`);
    }
}

function expectPath(dirs, native) {
    const legacy = existsSync(join(dirs.root, 'cache', 'erden', 'entailments'));
    const gate = existsSync(join(dirs.root, 'cache', 'erden-native-gate'));
    if (legacy === native || gate !== native) {
        throw new Error(`check ran the ${gate ? 'native' : 'legacy'} path (legacy cache ${String(legacy)})`);
    }
}

function expectOutput(pattern) {
    return (run) => {
        if (!pattern.test(run.stdout)) {
            throw new Error(`stdout does not match ${String(pattern)}: ${run.stdout.slice(0, 300)}`);
        }
    };
}

/**
 * The commands. `status` is `erden store status` (the CLI has no top-level status). `path` resolves a layer of an
 * installed project: the fixture has no dependencies, so after `install --offline` it is timed to its refusal
 * (PROJECT_PATH_LAYER_NOT_FOUND, exit 3), which reads and authenticates the manifest, lock and install first.
 */
const COMMANDS = [
    { name: 'version', args: ['--version'], check: expectOutput(/^\d+\.\d+\.\d+/u) },
    { name: 'help', args: ['help'], check: expectOutput(/^Erden CLI/u) },
    {
        name: 'check-native-off',
        args: ['check', '--offline', '--json'],
        // The flag is on by default from Erden 0.4.0, so the legacy row turns it off.
        env: { ERDEN_FUTURE_FLAGS: 'nativeGate=false' },
        check: (run, dirs) => {
            expectPassedCheck(run);
            expectPath(dirs, false);
        },
    },
    {
        name: 'check-native-on',
        args: ['check', '--offline', '--json'],
        env: { ERDEN_FUTURE_FLAGS: 'nativeGate' },
        check: (run, dirs) => {
            expectPassedCheck(run);
            expectPath(dirs, true);
        },
    },
    {
        name: 'check-text-off',
        args: ['check', '--offline'],
        env: { ERDEN_FUTURE_FLAGS: 'nativeGate=false' },
        check: (run, dirs) => {
            expectPassedText(run);
            expectPath(dirs, false);
        },
    },
    {
        // The text report, what people type, with the flag at its default (on).
        name: 'check-text-on',
        args: ['check', '--offline'],
        check: (run, dirs) => {
            expectPassedText(run);
            expectPath(dirs, true);
        },
    },
    { name: 'query', args: ['query', '--file', 'question.rq'], check: expectOutput(/^1 row$/mu) },
    { name: 'status', args: ['store', 'status'], check: expectOutput(/\S/u) },
    { name: 'lint', args: ['lint'], check: expectOutput(/\S/u) },
    {
        name: 'path',
        args: ['path', '@example/latency-gate-pass'],
        setup: ['install', '--offline'],
        status: 3,
        check: (run) => {
            if (!run.stderr.includes('PROJECT_PATH_LAYER_NOT_FOUND')) {
                throw new Error(`path: ${run.stderr.slice(0, 300)}`);
            }
        },
    },
    { name: 'doctor', args: ['doctor'], check: expectOutput(/\S/u) },
    { name: 'completions', args: ['completions', 'bash'], check: expectOutput(/complete/u) },
];

const selected =
    values.only === undefined
        ? COMMANDS
        : values.only.split(',').map((name) => {
              const command = COMMANDS.find((candidate) => candidate.name === name);
              if (command === undefined) {
                  throw new Error(`unknown command ${name}`);
              }
              return command;
          });

function series(argv, command, target) {
    const dirs = scratch('erden-cli-bench-');
    try {
        const gate = target === 'rust' ? {} : { ERDEN_NATIVE_GATE: values.gate };
        const env = environment(dirs.root, { ...gate, ...command.env });
        if (values.telemetry) {
            for (const name of ['DO_NOT_TRACK', 'ERDEN_TELEMETRY_DISABLED', 'ERDEN_NO_UPDATE_NOTIFIER']) {
                delete env[name];
            }
            env.ERDEN_TELEMETRY_ORIGIN = 'http://127.0.0.1:9';
            env.ERDEN_RELEASES_ORIGIN = 'http://127.0.0.1:9';
            const state = join(dirs.root, 'config', 'erden');
            mkdirSync(state, { recursive: true });
            writeFileSync(
                join(state, 'telemetry.json'),
                `${JSON.stringify({ schema: 'erden.telemetry/v1', enabled: true, installId: '0b0e8c3e-5d0f-4c3e-9a8b-1234567890ab', noticeShown: true }, null, 4)}\n`,
                { mode: 0o600 },
            );
        }
        const io = { env, cwd: dirs.project, out: join(dirs.root, 'out'), err: join(dirs.root, 'err') };
        if (command.setup !== undefined) {
            const setup = timeRun([...argv, ...command.setup], io);
            if (setup.status !== 0) {
                throw new Error(`${command.name} setup exited ${String(setup.status)}: ${setup.stderr}`);
            }
        }
        const samples = [];
        for (let index = 0; index < WARMUP + N; index += 1) {
            const run = timeRun([...argv, ...command.args], io);
            const expected = command.status ?? 0;
            if (run.status !== expected) {
                throw new Error(
                    `${command.name}: exit ${String(run.status)}, expected ${String(expected)}: ${run.stderr.slice(0, 500)}`,
                );
            }
            command.check(run, dirs);
            if (index >= WARMUP) {
                samples.push(run);
            }
        }
        return samples;
    } finally {
        rmSync(dirs.root, { recursive: true, force: true });
    }
}

function fmt(value) {
    return value.toFixed(3);
}
const all = Object.fromEntries(
    Object.entries(targets(values.sea, values.rust)).filter(
        ([name]) => values.targets === undefined || values.targets.split(',').includes(name),
    ),
);
const head = values.commit ?? commit();
const rows = [];
console.log(`n=${String(N)} host=${values.host} node=${process.version} load ${load()}`);
console.log(['command', 'target', 'p50_ms', 'p95_ms', 'cpu_ms', 'rss_mb', 'load'].join('\t'));
let crashed = 0;
for (const command of selected) {
    for (const [target, argv] of Object.entries(all)) {
        const loadBefore = load();
        const what = {
            sea: 'release single executable bin/erden',
            rust: `native CLI front ${values.rust ?? ''}`,
            source: `node apps/cli/dist/bin.js, Node ${process.version}`,
        }[target];
        const env =
            command.env === undefined
                ? ''
                : ` (${Object.entries(command.env)
                      .map(([key, value]) => `${key}=${value}`)
                      .join(' ')})`;
        const session = values.telemetry ? '; telemetry on (event queued, local endpoints)' : '';
        const label = `on ${values.host}: erden ${command.args.join(' ')}${env}, ${what}; pass fixture copy${session}`;
        let samples;
        try {
            samples = series(argv, command, target);
        } catch (error) {
            // A command that does not do its job has no latency: its row is a discard whose description starts with
            // "crash:" and gives the reason.
            crashed += 1;
            const reason = (error instanceof Error ? error.message : String(error)).split('\n')[0];
            console.log([command.name, target, 'crash', reason].join('\t'));
            rows.push(
                [
                    head,
                    command.name,
                    target,
                    'na',
                    'na',
                    'na',
                    'na',
                    loadBefore,
                    'discard',
                    `crash: ${label}; ${reason}`,
                ].join('\t'),
            );
            continue;
        }
        const wall = samples.map((sample) => sample.wallMs);
        function p50(key) {
            return percentile(
                samples.map((sample) => sample[key]),
                0.5,
            );
        }
        const result = {
            p50: percentile(wall, 0.5),
            p95: percentile(wall, 0.95),
            cpu: p50('cpuMs'),
            rss: p50('rssMb'),
        };
        const accounting = samples.every((sample) => sample.cgroup) ? 'cgroup' : 'rusage';
        const numbers = [fmt(result.p50), fmt(result.p95), fmt(result.cpu), result.rss.toFixed(2)];
        console.log([command.name, target, ...numbers, loadBefore].join('\t'));
        rows.push(
            [
                head,
                command.name,
                target,
                ...numbers,
                loadBefore,
                'keep',
                `baseline ${label}, N=${String(N)} warm after ${String(WARMUP)} warmups, cpu/rss p50 via ${accounting}`,
            ].join('\t'),
        );
    }
}
if (values.record) {
    const file = join(REPO, 'bench/cli/results.tsv');
    if (!existsSync(file)) {
        appendFileSync(
            file,
            `${['commit', 'command', 'target', 'p50_ms', 'p95_ms', 'cpu_ms', 'rss_mb', 'load', 'status', 'description'].join('\t')}\n`,
        );
    }
    appendFileSync(file, `${rows.join('\n')}\n`);
}
process.exitCode = crashed === 0 ? 0 : 1;
