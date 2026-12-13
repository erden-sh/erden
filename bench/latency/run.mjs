#!/usr/bin/env node
// Latency harness. Check reports are compared as normalized graphs (blank labels and array
// order do not count). `--version` and stderr stay byte-for-byte. `gate_edit_*` is the
// warm-after-edit measurement: an ontology literal changes between calls.

import { spawnSync } from 'node:child_process';
import {
    cpSync,
    existsSync,
    mkdirSync,
    mkdtempSync,
    readdirSync,
    readFileSync,
    rmSync,
    statSync,
    writeFileSync,
} from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

import { isolateProcessHome } from '../../scripts/lib/isolated-home.mjs';

import { normalizeReport } from './normalize-report.mjs';
import { assertBinaryRefused, assertResponseRefused } from './tamper.mjs';

// Run with an environment built from scratch and a temporary home (scripts/lib/isolated-home.mjs), so that neither
// this script nor the CLI it runs touches this user's Erden store, caches or settings.
isolateProcessHome({
    keep: ['ERDEN_BENCH_ARTIFACT', 'ERDEN_BENCH_COMMAND', 'ERDEN_BENCH_SETUP', 'ERDEN_BENCH_TEARDOWN'],
});

const HERE = dirname(fileURLToPath(import.meta.url));
const REPO = resolve(HERE, '../..');
const REQUIRED_NODE = 'v26.13.1';
const WARMUP = 2;
const WARM_N = 10;
const COLD_N = 3;
const OVERHEAD_N = 30;
const MIB = 1024 * 1024;

const PASS_DIR = join(HERE, 'fixtures', 'pass');
const FAIL_DIR = join(HERE, 'fixtures', 'fail');
const GOLDEN = join(HERE, 'golden');

function tokenize(input) {
    const out = [];
    let current = '';
    let quote = '';
    for (let i = 0; i < input.length; i += 1) {
        const ch = input[i];
        if (quote !== '') {
            if (ch === quote) {
                quote = '';
            } else if (ch === '\\' && quote === '"' && i + 1 < input.length) {
                i += 1;
                current += input[i];
            } else {
                current += ch;
            }
            continue;
        }
        if (ch === '"' || ch === "'") {
            quote = ch;
        } else if (ch === ' ' || ch === '\t') {
            if (current.length > 0) {
                out.push(current);
                current = '';
            }
        } else {
            current += ch;
        }
    }
    if (quote !== '') {
        throw new Error(`Unclosed quote in command: ${input}`);
    }
    if (current.length > 0) {
        out.push(current);
    }
    return out;
}

function commandFromEnv(name) {
    const raw = process.env[name];
    if (raw === undefined || raw.trim() === '') {
        return null;
    }
    const argv = tokenize(raw.trim());
    if (argv.length === 0) {
        throw new Error(`${name} is empty`);
    }
    return argv;
}

function cgroupParent() {
    try {
        const line = readFileSync('/proc/self/cgroup', 'utf8')
            .split('\n')
            .find((item) => item.length > 0);
        const path = line?.split(':').pop();
        if (path === undefined || path.length === 0) {
            return '-';
        }
        return dirname(join('/sys/fs/cgroup', path));
    } catch {
        return '-';
    }
}

function ensureTimer() {
    const source = join(HERE, 'time-cmd.c');
    const binary = join(tmpdir(), 'erden-latency-time-cmd');
    const sourceTime = statSync(source).mtimeMs;
    let binaryTime = 0;
    try {
        binaryTime = statSync(binary).mtimeMs;
    } catch {
        binaryTime = 0;
    }
    if (binaryTime < sourceTime) {
        const compiled = spawnSync('cc', ['-O2', '-std=c11', '-Wall', '-Wextra', '-o', binary, source], {
            encoding: 'utf8',
        });
        if (compiled.status !== 0) {
            throw new Error(`cc failed: ${compiled.stderr}${compiled.stdout}`);
        }
    }
    return binary;
}

function scratch() {
    const root = mkdtempSync(join(tmpdir(), 'erden-latency-'));
    const dirs = {
        root,
        home: join(root, 'home'),
        cache: join(root, 'cache'),
        config: join(root, 'config'),
        tmp: join(root, 'tmp'),
    };
    for (const path of Object.values(dirs)) {
        if (path !== root) {
            mkdirSync(path, { recursive: true });
        }
    }
    return dirs;
}

function childEnv(dirs) {
    return {
        PATH: process.env.PATH ?? '/usr/bin:/bin',
        HOME: dirs.home,
        USERPROFILE: dirs.home,
        XDG_CACHE_HOME: dirs.cache,
        XDG_CONFIG_HOME: dirs.config,
        TMPDIR: dirs.tmp,
        TMP: dirs.tmp,
        TEMP: dirs.tmp,
        DO_NOT_TRACK: '1',
        ERDEN_NO_UPDATE_NOTIFIER: '1',
        LANG: 'C.UTF-8',
        LC_ALL: 'C.UTF-8',
        ERDEN_BENCH_RUN_DIR: dirs.root,
        ERDEN_BENCH_HOME: dirs.home,
        ERDEN_BENCH_CACHE: dirs.cache,
        ERDEN_BENCH_TMP: dirs.tmp,
    };
}

function dropOsCaches() {
    const sync = spawnSync('sync');
    if (sync.status !== 0 && sync.error !== undefined) {
        return false;
    }
    const dropped = spawnSync('sudo', ['-n', 'sh', '-c', 'echo 3 > /proc/sys/vm/drop_caches'], {
        encoding: 'utf8',
    });
    return dropped.status === 0;
}

let timerBinary;
let account = 'rusage';

function timeCommand(argv, env, cwd) {
    const out = join(tmpdir(), `erden-latency-out-${process.pid}-${Math.random().toString(16).slice(2)}`);
    const err = join(tmpdir(), `erden-latency-err-${process.pid}-${Math.random().toString(16).slice(2)}`);
    const child = spawnSync(timerBinary, [out, err, cgroupParent(), '--', ...argv], {
        cwd,
        env,
        encoding: 'utf8',
    });
    let stdout = Buffer.alloc(0);
    let stderr = Buffer.alloc(0);
    try {
        stdout = readFileSync(out);
        stderr = readFileSync(err);
    } catch {
        /* the helper failed before creating them */
    }
    rmSync(out, { force: true });
    rmSync(err, { force: true });
    if (child.error !== undefined || child.status !== 0) {
        throw new Error(
            `timer failed (${String(child.status)}): ${child.stderr ?? ''}${child.stdout ?? ''}${child.error?.message ?? ''}`,
        );
    }
    const line = child.stdout.trim().split(/\s+/u);
    if (line.length !== 8 || line.some((item) => !/^-?\d+$/u.test(item))) {
        throw new Error(`timer returned ${JSON.stringify(child.stdout)}`);
    }
    const [wallNs, userNs, sysNs, maxrssKb, treeUserNs, treeSysNs, treePeak, status] = line.map((item) => Number(item));
    const rusageCpuNs = userNs + sysNs;
    const treeCpuNs = treeUserNs >= 0 && treeSysNs >= 0 ? treeUserNs + treeSysNs : -1;
    if (treePeak >= 0 || treeCpuNs >= 0) {
        account = 'cgroup+rusage';
    }
    // wait4 on this kernel folds in children the process reaped. The cgroup sees the
    // same tree. Take the greater so neither source can hide usage the other counted.
    const cpuNs = Math.max(rusageCpuNs, treeCpuNs);
    const rssBytes = Math.max(maxrssKb * 1024, treePeak);
    return {
        wallMs: wallNs / 1e6,
        cpuMs: cpuNs / 1e6,
        rssMb: rssBytes / MIB,
        status,
        stdout,
        stderr,
        rootRssMb: (maxrssKb * 1024) / MIB,
    };
}

function median(sorted) {
    const mid = Math.floor(sorted.length / 2);
    if (sorted.length % 2 === 1) {
        return sorted[mid];
    }
    return (sorted[mid - 1] + sorted[mid]) / 2;
}

function percentile(sorted, fraction) {
    const rank = Math.ceil(fraction * sorted.length) - 1;
    return sorted[Math.min(sorted.length - 1, Math.max(0, rank))];
}

function summarize(samples, pick) {
    if (samples.length === 0) {
        return null;
    }
    const sorted = samples.map(pick).sort((left, right) => left - right);
    return { min: sorted[0], p50: median(sorted), p90: percentile(sorted, 0.9), n: sorted.length };
}

function show(stats, key, render = fmt) {
    return stats === null ? 'invalid' : render(stats[key]);
}

function readGolden(name) {
    return readFileSync(join(GOLDEN, name));
}

/** Exit 3 and any golden mismatch are not timings. Check reports are normalized graphs. */
function keepTiming(kind, sample, mismatches, label = kind) {
    if (sample.status === 3) {
        mismatches.push(`${label}: exit 3 is operational (often CHECK_TOOLCHAIN_UNAVAILABLE) and is not a timing`);
        return false;
    }
    const before = mismatches.length;
    const expectedExit = Number(readGolden(`${kind}.exit`).toString('utf8').trim());
    if (sample.status !== expectedExit) {
        mismatches.push(`${label}: exit ${String(sample.status)}, expected ${String(expectedExit)}`);
    }
    if (String(label).includes('unbundled')) {
        return mismatches.length === before;
    }
    if (!sample.stderr.equals(readGolden(`${kind}.stderr`))) {
        mismatches.push(`${label}: stderr is not byte-identical to the golden`);
    }
    const stdoutGolden = kind === 'floor' ? 'floor.stdout' : `${kind}.stdout.json`;
    const golden = readGolden(stdoutGolden);
    const same =
        kind === 'floor' ? sample.stdout.equals(golden) : normalizeReport(sample.stdout) === normalizeReport(golden);
    if (!same) {
        mismatches.push(`${label}: stdout is not the normalized golden graph`);
    }
    return mismatches.length === before;
}

/**
 * Warm-after-edit. Copies the pass fixture, then replaces the function-name literal between
 * calls. Each incremental result must match a fresh-cache recompute after normalization.
 * The timed samples are the incremental calls only.
 */
function runEditSeries(command, mismatches) {
    const dirs = scratch();
    const project = join(dirs.tmp, 'edit-project');
    cpSync(PASS_DIR, project, { recursive: true });
    function check(cacheDirs, dir) {
        return timeCommand([...command, 'check', dir, '--offline', '--json'], childEnv(cacheDirs), cacheDirs.tmp);
    }
    const seeded = check(dirs, project);
    if (seeded.status !== 0) {
        mismatches.push(`edit seed exited ${String(seeded.status)}`);
    }
    const samples = [];
    let literal = 'login';
    for (let index = 1; index <= WARM_N; index += 1) {
        const next = `name${String(index)}`;
        const file = join(project, 'ontology.ttl');
        const text = readFileSync(file, 'utf8');
        const quoted = `"${literal}"`;
        if (!text.includes(quoted)) {
            mismatches.push(`edit ${String(index)}: ontology has no ${quoted}`);
            break;
        }
        writeFileSync(file, text.replace(quoted, `"${next}"`));
        literal = next;
        const sample = check(dirs, project);
        const fresh = scratch();
        const full = check(fresh, project);
        rmSync(fresh.root, { recursive: true, force: true });
        if (sample.status === 3) {
            mismatches.push(`edit ${String(index)}: exit 3 is operational and is not a timing`);
            continue;
        }
        if (
            sample.status !== full.status ||
            normalizeReport(sample.stdout) !== normalizeReport(full.stdout) ||
            !sample.stderr.equals(full.stderr)
        ) {
            mismatches.push(`edit ${String(index)}: incremental result is not the normalized full recompute`);
        }
        samples.push(sample);
    }
    rmSync(dirs.root, { recursive: true, force: true });
    return samples;
}

/**
 * Tier 2. Appends a comment to the ontology between calls. The bytes change and the normalized
 * graph does not, so the cone must not run. Compared to a fresh-cache recompute.
 */
function runCommentSeries(command, mismatches) {
    const dirs = scratch();
    const project = join(dirs.tmp, 'comment-project');
    cpSync(PASS_DIR, project, { recursive: true });
    function check(cacheDirs, dir) {
        return timeCommand([...command, 'check', dir, '--offline', '--json'], childEnv(cacheDirs), cacheDirs.tmp);
    }
    const seeded = check(dirs, project);
    if (seeded.status !== 0) {
        mismatches.push(`comment seed exited ${String(seeded.status)}`);
    }
    const samples = [];
    const file = join(project, 'ontology.ttl');
    for (let index = 1; index <= WARM_N; index += 1) {
        writeFileSync(file, `${readFileSync(file, 'utf8')}\n# comment ${String(index)}\n`);
        const sample = check(dirs, project);
        const fresh = scratch();
        const full = check(fresh, project);
        rmSync(fresh.root, { recursive: true, force: true });
        if (sample.status === 3) {
            mismatches.push(`comment ${String(index)}: exit 3 is operational and is not a timing`);
            continue;
        }
        if (
            sample.status !== full.status ||
            normalizeReport(sample.stdout) !== normalizeReport(full.stdout) ||
            !sample.stderr.equals(full.stderr)
        ) {
            mismatches.push(`comment ${String(index)}: incremental result is not the normalized full recompute`);
        }
        samples.push(sample);
    }
    rmSync(dirs.root, { recursive: true, force: true });
    return samples;
}

function workloadArgv(command, kind) {
    if (kind === 'floor') {
        return [...command, '--version'];
    }
    const dir = kind === 'pass' ? PASS_DIR : FAIL_DIR;
    return [...command, 'check', dir, '--offline', '--json'];
}

function runSeries(command, kind, count, dirs, mismatches, label = kind) {
    const samples = [];
    for (let index = 0; index < count; index += 1) {
        const sample = timeCommand(workloadArgv(command, kind), childEnv(dirs), dirs.tmp);
        if (keepTiming(kind, sample, mismatches, label)) {
            samples.push(sample);
        }
    }
    return samples;
}

function runCold(command, kind, setup, teardown, mismatches, caches) {
    const walls = [];
    const starts = [];
    for (let index = 0; index < COLD_N; index += 1) {
        if (!dropOsCaches()) {
            caches.ok = false;
        }
        const dirs = scratch();
        const env = childEnv(dirs);
        let startMs = 0;
        if (setup !== null) {
            const started = timeCommand(setup, env, dirs.tmp);
            startMs = started.wallMs;
            if (started.status !== 0) {
                mismatches.push(`${kind} cold setup exited ${String(started.status)}`);
            }
        }
        const sample = timeCommand(workloadArgv(command, kind), env, dirs.tmp);
        if (keepTiming(kind, sample, mismatches)) {
            starts.push(startMs);
            walls.push(startMs + sample.wallMs);
        }
        if (teardown !== null) {
            const stopped = timeCommand(teardown, env, dirs.tmp);
            if (stopped.status !== 0) {
                mismatches.push(`${kind} cold teardown exited ${String(stopped.status)}`);
            }
        }
        rmSync(dirs.root, { recursive: true, force: true });
    }
    return { cold: summarize(walls, (value) => value), daemon: summarize(starts, (value) => value) };
}

function directoryBytes(root) {
    let total = 0;
    function walk(dir) {
        for (const name of readdirSync(dir)) {
            const path = join(dir, name);
            const item = statSync(path);
            if (item.isDirectory()) {
                walk(path);
            } else if (item.isFile()) {
                total += item.size;
            }
        }
    }
    walk(root);
    return total;
}

function measuredArtifactBytes(command) {
    const override = process.env.ERDEN_BENCH_ARTIFACT;
    const candidate =
        override !== undefined && override.trim() !== ''
            ? resolve(override.trim())
            : command.find((token) => existsSync(token));
    if (candidate === undefined) {
        throw new Error('Set ERDEN_BENCH_ARTIFACT to the file or directory whose size is artifact_mb');
    }
    const info = statSync(candidate);
    if (info.isFile()) {
        return info.size;
    }
    if (info.isDirectory()) {
        return directoryBytes(candidate);
    }
    throw new Error(`ERDEN_BENCH_ARTIFACT is not a file or directory: ${candidate}`);
}

function fmt(value) {
    return value.toFixed(3);
}

function fmtMb(value) {
    return value.toFixed(2);
}

function machineLine() {
    const uname = spawnSync('uname', ['-srm'], { encoding: 'utf8' }).stdout.trim();
    const libc = spawnSync('getconf', ['GNU_LIBC_VERSION'], { encoding: 'utf8' }).stdout.trim();
    let cpu = 'unknown cpu';
    try {
        const text = readFileSync('/proc/cpuinfo', 'utf8');
        cpu = text.match(/^model name\s*:\s*(.+)$/mu)?.[1] ?? cpu;
        const cpus = text.match(/^processor\s*:/gmu)?.length ?? 0;
        cpu = `${cpu}, ${String(cpus)} vcpu`;
    } catch {
        /* keep unknown */
    }
    return `${uname}; ${cpu}; ${libc}`;
}

async function main() {
    if (process.version !== REQUIRED_NODE) {
        throw new Error(`The harness must run on Node ${REQUIRED_NODE}, not ${process.version}`);
    }
    const command = commandFromEnv('ERDEN_BENCH_COMMAND');
    if (command === null) {
        throw new Error(
            'Set ERDEN_BENCH_COMMAND to the artifact argv, for example ERDEN_BENCH_COMMAND=/path/to/bin/erden',
        );
    }
    const setup = commandFromEnv('ERDEN_BENCH_SETUP');
    const teardown = commandFromEnv('ERDEN_BENCH_TEARDOWN');
    timerBinary = ensureTimer();
    const bytes = measuredArtifactBytes(command);
    const mismatches = [];
    let tamperBinary = 'not-run';
    let tamperResponse = 'not-run';
    try {
        tamperResponse = await assertResponseRefused();
        tamperBinary = assertBinaryRefused(command, (argv) => {
            const dirs = scratch();
            try {
                return timeCommand(argv, childEnv(dirs), dirs.tmp);
            } finally {
                rmSync(dirs.root, { recursive: true, force: true });
            }
        });
    } catch (error) {
        mismatches.push(`tamper: ${error instanceof Error ? error.message : String(error)}`);
    }
    const caches = { ok: dropOsCaches() };

    const overhead = [];
    for (let index = 0; index < OVERHEAD_N; index += 1) {
        const dirs = scratch();
        overhead.push(timeCommand(['true'], childEnv(dirs), dirs.tmp));
        rmSync(dirs.root, { recursive: true, force: true });
    }
    const overheadStats = summarize(overhead, (sample) => sample.wallMs);

    const floorDirs = scratch();
    runSeries(command, 'floor', WARMUP, floorDirs, mismatches);
    const floor = runSeries(command, 'floor', WARM_N, floorDirs, mismatches);
    rmSync(floorDirs.root, { recursive: true, force: true });

    const unbundledPath = join(REPO, 'apps/cli/dist/bin.js');
    let unbundled = null;
    let unbundledGate = null;
    if (existsSync(unbundledPath)) {
        const unbundledArgv = [process.execPath, unbundledPath];
        const unbundledDirs = scratch();
        runSeries(unbundledArgv, 'floor', WARMUP, unbundledDirs, mismatches, 'floor_unbundled');
        unbundled = runSeries(unbundledArgv, 'floor', WARM_N, unbundledDirs, mismatches, 'floor_unbundled');
        runSeries(unbundledArgv, 'pass', WARMUP, unbundledDirs, mismatches, 'gate_unbundled');
        unbundledGate = runSeries(unbundledArgv, 'pass', WARM_N, unbundledDirs, mismatches, 'gate_unbundled');
        rmSync(unbundledDirs.root, { recursive: true, force: true });
    }

    const passCold = runCold(command, 'pass', setup, teardown, mismatches, caches);
    const failCold = runCold(command, 'fail', setup, teardown, mismatches, caches);

    const warmDirs = scratch();
    const warmEnv = childEnv(warmDirs);
    let warmDaemonMs = 0;
    if (setup !== null) {
        const started = timeCommand(setup, warmEnv, warmDirs.tmp);
        warmDaemonMs = started.wallMs;
        if (started.status !== 0) {
            mismatches.push(`warm setup exited ${String(started.status)}`);
        }
    }
    runSeries(command, 'pass', WARMUP, warmDirs, mismatches);
    const passWarm = runSeries(command, 'pass', WARM_N, warmDirs, mismatches);
    runSeries(command, 'fail', WARMUP, warmDirs, mismatches);
    const failWarm = runSeries(command, 'fail', WARM_N, warmDirs, mismatches);
    if (teardown !== null) {
        const stopped = timeCommand(teardown, warmEnv, warmDirs.tmp);
        if (stopped.status !== 0) {
            mismatches.push(`warm teardown exited ${String(stopped.status)}`);
        }
    }
    rmSync(warmDirs.root, { recursive: true, force: true });

    const editSamples = runEditSeries(command, mismatches);
    const editWall = summarize(editSamples, (sample) => sample.wallMs);
    const editCpu = summarize(editSamples, (sample) => sample.cpuMs);
    const editRss = summarize(editSamples, (sample) => sample.rssMb);
    const commentSamples = runCommentSeries(command, mismatches);
    const commentWall = summarize(commentSamples, (sample) => sample.wallMs);
    const commentCpu = summarize(commentSamples, (sample) => sample.cpuMs);
    const commentRss = summarize(commentSamples, (sample) => sample.rssMb);

    const passWall = summarize(passWarm, (sample) => sample.wallMs);
    const passCpu = summarize(passWarm, (sample) => sample.cpuMs);
    const passRss = summarize(passWarm, (sample) => sample.rssMb);
    const failWall = summarize(failWarm, (sample) => sample.wallMs);
    const floorWall = summarize(floor, (sample) => sample.wallMs);
    const unbundledWall = unbundled === null ? null : summarize(unbundled, (sample) => sample.wallMs);
    const unbundledGateWall = unbundledGate === null ? null : summarize(unbundledGate, (sample) => sample.wallMs);
    const daemonStart = setup === null ? 0 : (passCold.daemon?.p50 ?? null);
    const correct = mismatches.length === 0;

    const detail = [
        `host: ${machineLine()}`,
        `command: ${command.join(' ')}`,
        `account: ${account}`,
        `os_cache_drop: ${caches.ok ? 'true' : 'false'}`,
        `timer: CLOCK_MONOTONIC ns, child only, via bench/latency/time-cmd`,
        `samples: warmup ${String(WARMUP)}, warm ${String(WARM_N)}, cold ${String(COLD_N)}, overhead ${String(OVERHEAD_N)}`,
        `overhead_p50_ms: ${fmt(overheadStats.p50)}`,
        `overhead_p90_ms: ${fmt(overheadStats.p90)}`,
        `floor_min_ms: ${show(floorWall, 'min')}`,
        `floor_p50_ms: ${show(floorWall, 'p50')}`,
        `floor_p90_ms: ${show(floorWall, 'p90')}`,
        `floor_unbundled_p50_ms: ${unbundled === null ? 'na' : show(unbundledWall, 'p50')}`,
        `gate_unbundled_p50_ms: ${unbundledGate === null ? 'na' : show(unbundledGateWall, 'p50')}`,
        `gate_pass_min_ms: ${show(passWall, 'min')}`,
        `gate_pass_p50_ms: ${show(passWall, 'p50')}`,
        `gate_pass_p90_ms: ${show(passWall, 'p90')}`,
        `gate_pass_cold_ms: ${show(passCold.cold, 'p50')}`,
        `gate_fail_p50_ms: ${show(failWall, 'p50')}`,
        `gate_fail_p90_ms: ${show(failWall, 'p90')}`,
        `gate_fail_cold_ms: ${show(failCold.cold, 'p50')}`,
        `gate_rss_mb: ${show(passRss, 'p50', fmtMb)}`,
        `gate_cpu_ms: ${show(passCpu, 'p50')}`,
        `tier1 unchanged bytes: gate_p50_ms (metadata hit, no parse)`,
        `tier2 comment/whitespace: graph unchanged, cone not run`,
        `gate_comment_p50_ms: ${show(commentWall, 'p50')}`,
        `gate_comment_p90_ms: ${show(commentWall, 'p90')}`,
        `gate_comment_rss_mb: ${show(commentRss, 'p50', fmtMb)}`,
        `gate_comment_cpu_ms: ${show(commentCpu, 'p50')}`,
        `tier3 warm-after-edit: ontology functionName literal replaced; dependency cone; normalized vs fresh recompute`,
        `gate_edit_p50_ms: ${show(editWall, 'p50')}`,
        `gate_edit_p90_ms: ${show(editWall, 'p90')}`,
        `gate_edit_rss_mb: ${show(editRss, 'p50', fmtMb)}`,
        `gate_edit_cpu_ms: ${show(editCpu, 'p50')}`,
        `root_rss_p50_mb: ${show(
            summarize(passWarm, (sample) => sample.rootRssMb),
            'p50',
            fmtMb,
        )}`,
        `daemon_start_ms: ${daemonStart === null ? 'invalid' : fmt(daemonStart)}`,
        `tamper_response: ${tamperResponse}`,
        `tamper_binary: ${tamperBinary}`,
        `warm_daemon_start_ms: ${fmt(warmDaemonMs)}`,
        `artifact_bytes: ${String(bytes)}`,
        `artifact_mb: ${fmtMb(bytes / MIB)}`,
    ];
    if (mismatches.length > 0) {
        detail.push(`mismatches: ${mismatches.join(' | ')}`);
    }
    process.stdout.write(`${detail.join('\n')}\n---\n`);
    const block = [
        `gate_p50_ms: ${show(passWall, 'p50')}`,
        `gate_p90_ms: ${show(passWall, 'p90')}`,
        `gate_cold_ms: ${show(passCold.cold, 'p50')}`,
        `gate_rss_mb: ${show(passRss, 'p50', fmtMb)}`,
        `gate_cpu_ms: ${show(passCpu, 'p50')}`,
        `gate_comment_p50_ms: ${show(commentWall, 'p50')}`,
        `gate_comment_p90_ms: ${show(commentWall, 'p90')}`,
        `gate_comment_rss_mb: ${show(commentRss, 'p50', fmtMb)}`,
        `gate_comment_cpu_ms: ${show(commentCpu, 'p50')}`,
        `gate_edit_p50_ms: ${show(editWall, 'p50')}`,
        `gate_edit_p90_ms: ${show(editWall, 'p90')}`,
        `gate_edit_rss_mb: ${show(editRss, 'p50', fmtMb)}`,
        `gate_edit_cpu_ms: ${show(editCpu, 'p50')}`,
        `floor_p50_ms: ${show(floorWall, 'p50')}`,
        `floor_unbundled_p50_ms: ${unbundled === null ? 'na' : show(unbundledWall, 'p50')}`,
        `gate_unbundled_p50_ms: ${unbundledGate === null ? 'na' : show(unbundledGateWall, 'p50')}`,
        `artifact_mb: ${fmtMb(bytes / MIB)}`,
        `daemon_start_ms: ${daemonStart === null ? 'invalid' : fmt(daemonStart)}`,
        `overhead_p50_ms: ${show(overheadStats, 'p50')}`,
        `tamper_refused: ${tamperResponse === 'not-run' || tamperBinary === 'not-run' ? 'false' : 'true'}`,
        `correct: ${correct ? 'true' : 'false'}`,
    ];
    process.stdout.write(`${block.join('\n')}\n---\n`);
    if (!correct) {
        process.exitCode = 1;
    }
}

try {
    await main();
} catch (error) {
    process.stderr.write(`${error instanceof Error ? error.message : String(error)}\n`);
    process.stdout.write('---\ncorrect: false\n---\n');
    process.exitCode = 1;
}
