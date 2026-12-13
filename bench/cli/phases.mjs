#!/usr/bin/env node
// One-time breakdown of where `erden check --offline --json` spends its wall time, nativeGate flag off and on, for
// the source CLI and the release single executable.
//
//   node bench/cli/phases.mjs [--n 10] [--prof 5] [--floor 30] [--sea <tree>/bin/erden] [--gate <erden-gate>]
//
// Every run is a fresh process on a warm scratch project (2 discarded warmups), timed by bench/latency/time-cmd.c.
// The CLI runs with NODE_OPTIONS=--require=bench/cli/phase-hooks.cjs, which stamps a timeline (see that file). The
// timeline's events cut each run into consecutive segments that sum to the run's wall time: process start to the
// preload, the preload to the CLI body (module load), then from each event to the next (engine binary reads, the
// known-answer self-test, engine processes, the first stdout write, the 'exit' event), and last the timer's wall minus
// the exit stamp (exec before Node.js's time origin, and teardown). The table gives each segment's mean over --n runs,
// so the rows add up to the mean total; every run must have the same sequence of events.
//
// --prof more runs add --cpu-prof (250 us samples) to attribute time inside the segments: process.report.getReport()
// (the reasoner's libc detection), garbage collection, Oxigraph (its module and WebAssembly), and module compilation.
// --floor runs of `node -e 0` and of the CLI without hooks give the bare startup and the hooks' overhead.
import { mkdtempSync, readFileSync, readdirSync, rmSync } from 'node:fs';
import { join } from 'node:path';
import { parseArgs } from 'node:util';

import { isolateProcessHome } from '../../scripts/lib/isolated-home.mjs';

import { REPO, environment, load, percentile, scratch, targets, timeRun } from './lib.mjs';

// Run with an environment built from scratch and a temporary home (scripts/lib/isolated-home.mjs), so that neither
// this script nor the CLI it runs touches this user's Erden store, caches or settings.
isolateProcessHome();

const { values } = parseArgs({
    options: {
        n: { type: 'string', default: '10' },
        prof: { type: 'string', default: '5' },
        floor: { type: 'string', default: '30' },
        sea: { type: 'string' },
        gate: { type: 'string', default: join(REPO, 'native-gate/target/release/erden-gate') },
    },
});
const N = Number(values.n);
const PROF = Number(values.prof);
const FLOOR = Number(values.floor);
const HOOKS = join(REPO, 'bench/cli/phase-hooks.cjs');
const WARMUP = 2;

/** The run's events in time order, with labels that repeat across runs (a second read of a file gets "#2"). */
function events(record) {
    const list = [
        ['preload', record.preload],
        ['body', record.body],
    ];
    const seen = new Map();
    function once(label) {
        const count = (seen.get(label) ?? 0) + 1;
        seen.set(label, count);
        return count === 1 ? label : `${label} #${String(count)}`;
    }
    for (const read of record.binaryReads) {
        list.push([once(`read ${read.file}`), read.start]);
    }
    for (const spawn of record.spawns) {
        const name = spawn.sync ? `${spawn.command} self-test` : spawn.command;
        list.push([once(`${name} spawn`), spawn.start], [once(`${name} close`), spawn.end]);
    }
    list.push(['stdout', record.stdout.first], ['exit', record.exit]);
    if (list.some(([, at]) => typeof at !== 'number')) {
        throw new Error(`incomplete timeline: ${JSON.stringify(record)}`);
    }
    return list.sort((left, right) => left[1] - right[1]);
}

/** Consecutive segments from process start to the timer's wait4, summing to the run's wall time. */
function segments(record, wallMs) {
    const list = events(record);
    const out = [['start → preload', list[0][1]]];
    for (let index = 0; index + 1 < list.length; index += 1) {
        out.push([`${list[index][0]} → ${list[index + 1][0]}`, list[index + 1][1] - list[index][1]]);
    }
    out.push(['exit → wait4 (exec before time origin, teardown)', wallMs - record.exit]);
    return out;
}

const CATEGORIES = ['getReport', 'gc', 'oxigraph', 'compile'];

/** Sampled ms per category within each segment of a profiled run (segments as in `segments`). */
function attribute(record, profile) {
    const list = events(record);
    const base = Number(BigInt(record.preloadHrtimeNs));
    function toMs(us) {
        return (us * 1000 - base) / 1e6 + record.preload;
    }
    const nodes = new Map(profile.nodes.map((node) => [node.id, node]));
    const parent = new Map();
    for (const node of profile.nodes) {
        for (const child of node.children ?? []) {
            parent.set(child, node.id);
        }
    }
    const category = new Map();
    function categoryOf(id) {
        if (category.has(id)) {
            return category.get(id);
        }
        let result = null;
        const frame = nodes.get(id).callFrame;
        if (frame.functionName === '(garbage collector)') {
            result = 'gc';
        } else if (frame.functionName === 'getReport') {
            result = 'getReport';
        } else if (frame.url.includes('oxigraph') || frame.url.startsWith('wasm://')) {
            result = 'oxigraph';
        } else if (/^compile|^wrapSafe$/u.test(frame.functionName)) {
            result = 'compile';
        } else if (parent.has(id)) {
            result = categoryOf(parent.get(id));
        }
        category.set(id, result);
        return result;
    }
    const totals = new Map();
    let at = profile.startTime;
    for (let index = 0; index < profile.samples.length; index += 1) {
        at += profile.timeDeltas[index];
        const which = categoryOf(profile.samples[index]);
        if (which === null) {
            continue;
        }
        const ms = toMs(at);
        let segment = 'start → preload';
        for (let cut = list.length - 1; cut >= 0; cut -= 1) {
            if (ms >= list[cut][1]) {
                segment = cut + 1 < list.length ? `${list[cut][0]} → ${list[cut + 1][0]}` : 'exit → wait4';
                break;
            }
        }
        const key = `${segment}\u0000${which}`;
        totals.set(key, (totals.get(key) ?? 0) + profile.timeDeltas[index] / 1000);
    }
    return totals;
}

function verify(run, dirs, native) {
    if (run.status !== 0 || run.stderr !== '' || JSON.parse(run.stdout).outcome !== 'passed') {
        throw new Error(`check: exit ${String(run.status)}, stderr ${JSON.stringify(run.stderr)}`);
    }
    const gate = readdirSync(join(dirs.root, 'cache')).includes('erden-native-gate');
    if (gate !== native) {
        throw new Error(`check ran the ${gate ? 'native' : 'legacy'} path`);
    }
}

function series(argv, native) {
    const dirs = scratch('erden-cli-phases-');
    // Explicit both ways: the flag is on by default from Erden 0.4.0.
    const flags = { ERDEN_NATIVE_GATE: values.gate, ERDEN_FUTURE_FLAGS: native ? 'nativeGate' : 'nativeGate=false' };
    const out = join(dirs.root, 'out');
    const err = join(dirs.root, 'err');
    const phase = join(dirs.root, 'phase.json');
    const check = [...argv, 'check', '--offline', '--json'];
    function run(extra) {
        const env = environment(dirs.root, { ...flags, ...extra });
        const result = timeRun(check, { env, cwd: dirs.project, out, err });
        verify(result, dirs, native);
        return result;
    }
    try {
        const hooked = { NODE_OPTIONS: `--require=${HOOKS}`, ERDEN_PHASE_OUT: phase };
        for (let index = 0; index < WARMUP; index += 1) {
            run(hooked);
        }
        const plain = [];
        const timed = [];
        for (let index = 0; index < N; index += 1) {
            plain.push(run({}).wallMs);
            const result = run(hooked);
            timed.push({ wallMs: result.wallMs, record: JSON.parse(readFileSync(phase, 'utf8')) });
        }
        const profiled = [];
        for (let index = 0; index < PROF; index += 1) {
            const directory = mkdtempSync(join(dirs.root, 'prof-'));
            const result = run({
                ...hooked,
                NODE_OPTIONS: `${hooked.NODE_OPTIONS} --cpu-prof --cpu-prof-interval=250 --cpu-prof-dir=${directory}`,
            });
            const [file] = readdirSync(directory);
            const record = JSON.parse(readFileSync(phase, 'utf8'));
            profiled.push({
                wallMs: result.wallMs,
                totals: attribute(record, JSON.parse(readFileSync(join(directory, file), 'utf8'))),
            });
        }
        return { plain, timed, profiled };
    } finally {
        rmSync(dirs.root, { recursive: true, force: true });
    }
}

/** `node -e 0` plain (its wall), and with the hooks (its preload and exit stamps, so the bare share of each segment). */
function floor() {
    const dirs = scratch('erden-cli-floor-');
    try {
        const phase = join(dirs.root, 'phase.json');
        function io(extra) {
            return {
                env: environment(dirs.root, extra),
                cwd: dirs.project,
                out: join(dirs.root, 'out'),
                err: join(dirs.root, 'err'),
            };
        }
        const walls = [];
        const stamps = [];
        for (let index = 0; index < WARMUP + FLOOR; index += 1) {
            const run = timeRun([process.execPath, '-e', '0'], io({}));
            const hooked = timeRun(
                [process.execPath, '-e', '0'],
                io({ NODE_OPTIONS: `--require=${HOOKS}`, ERDEN_PHASE_OUT: phase }),
            );
            if (index >= WARMUP) {
                walls.push(run.wallMs);
                const record = JSON.parse(readFileSync(phase, 'utf8'));
                stamps.push({ preload: record.preload, tail: hooked.wallMs - record.exit });
            }
        }
        return { walls, stamps };
    } finally {
        rmSync(dirs.root, { recursive: true, force: true });
    }
}

function f1(value) {
    return value.toFixed(1);
}
function mean(list) {
    return list.reduce((sum, value) => sum + value, 0) / list.length;
}

console.log(`node ${process.version}, load ${load()}`);
const bare = floor();
console.log(
    `\nnode -e 0: p50 ${f1(percentile(bare.walls, 0.5))} ms, p95 ${f1(percentile(bare.walls, 0.95))} ms (N=${String(FLOOR)}); ` +
        `with the hooks: start → preload mean ${f1(mean(bare.stamps.map((stamp) => stamp.preload)))} ms, ` +
        `exit → wait4 mean ${f1(mean(bare.stamps.map((stamp) => stamp.tail)))} ms`,
);
for (const [target, argv] of Object.entries(targets(values.sea))) {
    for (const native of [false, true]) {
        const { plain, timed, profiled } = series(argv, native);
        const runs = timed.map(({ wallMs, record }) => segments(record, wallMs));
        const signature = runs[0].map(([label]) => label).join('|');
        if (runs.some((run) => run.map(([label]) => label).join('|') !== signature)) {
            throw new Error(`${target} ${native ? 'on' : 'off'}: the runs' event sequences differ`);
        }
        const hash = mean(timed.map(({ record }) => record.hash.ms));
        const hashed = timed[0].record.hash.bytes;
        const reads = mean(
            timed.map(({ record }) => record.binaryReads.reduce((sum, read) => sum + read.end - read.start, 0)),
        );
        console.log(
            `\n### ${target}, nativeGate ${native ? 'on' : 'off'} (load ${load()})\n\n` +
                `hooked wall mean ${f1(mean(timed.map((run) => run.wallMs)))} p50 ${f1(
                    percentile(
                        timed.map((run) => run.wallMs),
                        0.5,
                    ),
                )}; ` +
                `unhooked wall mean ${f1(mean(plain))} p50 ${f1(percentile(plain, 0.5))} (N=${String(N)} each, interleaved); ` +
                `profiled wall mean ${f1(mean(profiled.map((run) => run.wallMs)))} (N=${String(PROF)})\n` +
                `engine binary reads ${f1(reads)} ms (${String(timed[0].record.binaryReads.length)} reads), sha256 ${f1(hash)} ms over ${f1(hashed / 1048576)} MiB\n`,
        );
        console.log(`| segment | mean ms | ${CATEGORIES.map((name) => `${name} ms`).join(' | ')} |`);
        console.log(`| --- | ---: | ${CATEGORIES.map(() => '---:').join(' | ')} |`);
        for (let index = 0; index < runs[0].length; index += 1) {
            const label = runs[0][index][0];
            const shares = CATEGORIES.map((name) => {
                const key = `${label.startsWith('exit → wait4') ? 'exit → wait4' : label}\u0000${name}`;
                return f1(mean(profiled.map((run) => run.totals.get(key) ?? 0)));
            });
            console.log(`| ${label} | ${f1(mean(runs.map((run) => run[index][1])))} | ${shares.join(' | ')} |`);
        }
        console.log(`| **total** | **${f1(mean(timed.map((run) => run.wallMs)))}** | |`);
    }
}
