#!/usr/bin/env node
// Hook and MCP end-to-end latency. The latency harness is not modified.
// Samples are wall time of the child only (bench/hook-e2e/time-cmd.c).

import { spawnSync } from 'node:child_process';
import { cpSync, existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, statSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

import { normalizeReport } from '../latency/normalize-report.mjs';

const HERE = dirname(fileURLToPath(import.meta.url));
const REPO = resolve(HERE, '../..');
const REQUIRED_NODE = 'v26.13.1';
const PASS_DIR = join(REPO, 'bench/latency/fixtures/pass');
const FAIL_DIR = join(REPO, 'bench/latency/fixtures/fail');
const GOLDEN = join(REPO, 'bench/latency/golden');
const WARM_N = positiveInt(process.env.ERDEN_HOOK_WARM_N, 100);
const COLD_N = positiveInt(process.env.ERDEN_HOOK_COLD_N, 5);
const MIB = 1024 * 1024;

const EVENTS = [
    { id: 'pre-tool-use', event: 'PreToolUse', tool: 'Edit' },
    { id: 'post-tool-use', event: 'PostToolUse', tool: 'Write' },
    { id: 'stop', event: 'Stop', tool: null },
];

const EXPECTED_BUILDS = ['sea', 'slim-js', 'native', 'resident'];

const COLUMNS = [
    'commit',
    'point',
    'build',
    'cold_p50_ms',
    'cold_p90_ms',
    'cold_p99_ms',
    'warm_p50_ms',
    'warm_p90_ms',
    'warm_p99_ms',
    'comment_p50_ms',
    'comment_p90_ms',
    'comment_p99_ms',
    'edit_p50_ms',
    'edit_p90_ms',
    'edit_p99_ms',
    'rss_mb',
    'rss_max_mb',
    'setup_p50_ms',
    'erden_warm_p50_ms',
    'overhead_warm_p50_ms',
    'status',
    'description',
];

function positiveInt(value, fallback) {
    if (value === undefined || value === '') {
        return fallback;
    }
    const parsed = Number(value);
    if (!Number.isInteger(parsed) || parsed < 0) {
        throw new Error(`expected a non-negative integer, got ${value}`);
    }
    return parsed;
}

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
        throw new Error(`unclosed quote in command: ${input}`);
    }
    if (current.length > 0) {
        out.push(current);
    }
    return out;
}

function shQuote(value) {
    if (value.includes("'")) {
        throw new Error(`cannot quote a value that contains a single quote: ${value}`);
    }
    return `'${value}'`;
}

function fmt(value) {
    if (value === null || value === undefined || Number.isNaN(value)) {
        return 'na';
    }
    return value.toFixed(3);
}

function log(message) {
    process.stderr.write(`${message}\n`);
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

function compile(sourceNames, outputName) {
    const output = join(tmpdir(), outputName);
    const sources = sourceNames.map((name) => join(HERE, name));
    let newest = 0;
    for (const source of sources) {
        newest = Math.max(newest, statSync(source).mtimeMs);
    }
    let built = 0;
    try {
        built = statSync(output).mtimeMs;
    } catch {
        built = 0;
    }
    if (built < newest) {
        const compiled = spawnSync('cc', ['-O2', '-std=c11', '-Wall', '-Wextra', '-Werror', '-o', output, ...sources], {
            encoding: 'utf8',
        });
        if (compiled.status !== 0) {
            throw new Error(`cc failed: ${compiled.stderr}${compiled.stdout}`);
        }
    }
    return output;
}

function ensureTools() {
    return {
        timer: compile(['time-cmd.c'], 'erden-hook-e2e-time'),
        hook: compile(['json.c', 'hook.c'], 'erden-hook-e2e-hook'),
        mcp: compile(['json.c', 'mcp.c'], 'erden-hook-e2e-mcp'),
    };
}

function scratch() {
    const root = mkdtempSync(join(tmpdir(), 'erden-hook-e2e-'));
    const dirs = {
        root,
        home: join(root, 'home'),
        cache: join(root, 'cache'),
        config: join(root, 'config'),
        tmp: join(root, 'tmp'),
    };
    for (const path of Object.values(dirs)) {
        if (path !== root) {
            mkdirSync(path);
        }
    }
    return dirs;
}

function childEnv(dirs, project) {
    return {
        PATH: `${dirname(process.execPath)}:/usr/bin:/bin`,
        HOME: dirs.home,
        USERPROFILE: dirs.home,
        XDG_CACHE_HOME: dirs.cache,
        XDG_CONFIG_HOME: dirs.config,
        TMPDIR: dirs.tmp,
        TMP: dirs.tmp,
        TEMP: dirs.tmp,
        DO_NOT_TRACK: '1',
        ERDEN_NO_UPDATE_NOTIFIER: '1',
        ERDEN_NODE: process.execPath,
        LANG: 'C.UTF-8',
        LC_ALL: 'C.UTF-8',
        ERDEN_BENCH_RUN_DIR: dirs.root,
        ERDEN_BENCH_HOME: dirs.home,
        ERDEN_BENCH_CACHE: dirs.cache,
        ERDEN_BENCH_TMP: dirs.tmp,
        CLAUDE_PROJECT_DIR: project ?? dirs.tmp,
    };
}

function dropOsCaches() {
    const sync = spawnSync('sync');
    if (sync.status !== 0 && sync.error !== undefined) {
        return false;
    }
    const dropped = spawnSync('sudo', ['-n', 'sh', '-c', 'echo 3 > /proc/sys/vm/drop_caches'], { encoding: 'utf8' });
    return dropped.status === 0;
}

let account = 'rusage';

function timeCommand(timer, argv, env, cwd, stdinPath) {
    const out = join(tmpdir(), `erden-hook-out-${process.pid}-${Math.random().toString(16).slice(2)}`);
    const err = join(tmpdir(), `erden-hook-err-${process.pid}-${Math.random().toString(16).slice(2)}`);
    const child = spawnSync(timer, [stdinPath ?? '-', out, err, cgroupParent(), '--', ...argv], {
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
            `timer failed (${String(child.status)}): ${child.stderr ?? ''}${child.stdout ?? ''}${child.error?.message ?? ''}\n${stderr.toString('utf8')}`,
        );
    }
    const line = child.stdout.trim().split(/\s+/u);
    if (line.length !== 8 || line.some((item) => !/^-?\d+$/u.test(item))) {
        throw new Error(`timer returned ${JSON.stringify(child.stdout)}`);
    }
    const [wallNs, , , maxrssKb, treeUserNs, treeSysNs, treePeak, status] = line.map((item) => Number(item));
    const treeCpuNs = treeUserNs >= 0 && treeSysNs >= 0 ? treeUserNs + treeSysNs : -1;
    if (treePeak >= 0 || treeCpuNs >= 0) {
        account = 'cgroup+rusage';
    }
    const rssBytes = Math.max(maxrssKb * 1024, treePeak);
    return {
        wallMs: wallNs / 1e6,
        rssMb: rssBytes / MIB,
        status,
        stdout,
        stderr,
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

function summarize(values) {
    if (values.length === 0) {
        return null;
    }
    const sorted = [...values].sort((left, right) => left - right);
    return {
        p50: median(sorted),
        p90: percentile(sorted, 0.9),
        p99: percentile(sorted, 0.99),
        max: sorted[sorted.length - 1],
        n: sorted.length,
    };
}

function copyProject(dirs, source, name = 'project') {
    const project = join(dirs.tmp, name);
    cpSync(source, project, { recursive: true });
    return project;
}

function hookBody(spec, project) {
    const body = {
        session_id: 'hook-e2e',
        transcript_path: '/tmp/erden-hook-e2e-transcript.jsonl',
        cwd: project,
        permission_mode: 'default',
        hook_event_name: spec.event,
    };
    if (spec.event === 'PreToolUse' && spec.tool === 'Edit') {
        body.tool_name = 'Edit';
        body.tool_use_id = 'toolu_hook_e2e';
        body.tool_input = {
            file_path: join(project, 'ontology.ttl'),
            old_string: 'login',
            new_string: 'login',
            replace_all: false,
        };
    } else if (spec.event === 'PreToolUse') {
        body.tool_name = 'Write';
        body.tool_use_id = 'toolu_hook_e2e';
        body.tool_input = {
            file_path: join(project, 'ontology.ttl'),
            content: 'file content',
        };
    } else if (spec.event === 'PostToolUse') {
        body.tool_name = spec.tool;
        body.tool_use_id = 'toolu_hook_e2e';
        body.duration_ms = 1;
        body.tool_input = {
            file_path: join(project, 'ontology.ttl'),
            content: 'file content',
        };
        body.tool_response = {
            filePath: join(project, 'ontology.ttl'),
            type: 'update',
        };
    } else {
        body.stop_hook_active = false;
        body.last_assistant_message = 'The check passed.';
        body.background_tasks = [];
        body.session_crons = [];
    }
    return `${JSON.stringify(body)}\n`;
}

function writeStdin(dirs, spec, project) {
    const path = join(dirs.tmp, `stdin-${spec.id}.json`);
    writeFileSync(path, hookBody(spec, project));
    return path;
}

function shellHook(tools, spec, report, build, project) {
    const command = [
        tools.hook,
        '--event',
        spec.event,
        '--report',
        report,
        '--',
        ...build.argv,
        'check',
        project,
        '--offline',
        '--json',
    ];
    return ['/bin/sh', '-c', command.map(shQuote).join(' ')];
}

function directArgv(build, project) {
    return [...build.argv, 'check', project, '--offline', '--json'];
}

function decisionProblem(spec, expect, sample) {
    if (sample.status !== 0) {
        return `exit ${String(sample.status)} stderr ${sample.stderr.toString('utf8').slice(0, 240)}`;
    }
    let body;
    try {
        body = JSON.parse(sample.stdout.toString('utf8'));
    } catch {
        return 'stdout is not one JSON decision';
    }
    const specific = body.hookSpecificOutput;
    if (spec.event === 'PreToolUse') {
        if (specific?.hookEventName !== 'PreToolUse') {
            return 'PreToolUse hookEventName';
        }
        if (specific.permissionDecision !== expect) {
            return `permissionDecision ${String(specific.permissionDecision)}`;
        }
        return null;
    }
    if (spec.event === 'PostToolUse') {
        if (specific?.hookEventName !== 'PostToolUse') {
            return 'PostToolUse hookEventName';
        }
        if (expect === 'allow' && body.decision !== undefined) {
            return 'PostToolUse set decision on a pass';
        }
        if (expect === 'deny' && body.decision !== 'block') {
            return 'PostToolUse did not block';
        }
        return null;
    }
    if (expect === 'allow') {
        if (body.decision !== undefined) {
            return 'Stop set decision on a pass';
        }
        if (specific?.hookEventName !== 'Stop') {
            return 'Stop hookEventName';
        }
        if (specific.additionalContext !== undefined) {
            return 'Stop additionalContext would continue the turn';
        }
        return null;
    }
    if (body.decision !== 'block' || typeof body.reason !== 'string') {
        return 'Stop did not block with a reason';
    }
    return null;
}

function outcomeOf(bytes) {
    try {
        const body = JSON.parse(bytes.toString('utf8'));
        return body.outcome ?? null;
    } catch {
        return null;
    }
}

const IDENTITY_KEYS = new Set(['id', 'justificationDigest', 'premiseIds', 'inputDigest', 'requestId']);

function sameCheck(left, right, path) {
    if (left === null || right === null || typeof left !== 'object' || typeof right !== 'object') {
        return left === right ? null : `${path} differs`;
    }
    if (Array.isArray(left) || Array.isArray(right)) {
        if (!Array.isArray(left) || !Array.isArray(right) || left.length !== right.length) {
            return `${path} length differs`;
        }
        for (let index = 0; index < left.length; index += 1) {
            const problem = sameCheck(left[index], right[index], `${path}[${String(index)}]`);
            if (problem !== null) {
                return problem;
            }
        }
        return null;
    }
    const keys = new Set([...Object.keys(left), ...Object.keys(right)]);
    for (const key of keys) {
        if (IDENTITY_KEYS.has(key)) {
            continue;
        }
        if (!Object.hasOwn(left, key) || !Object.hasOwn(right, key)) {
            return `${path}.${key} is missing`;
        }
        const problem = sameCheck(left[key], right[key], `${path}.${key}`);
        if (problem !== null) {
            return problem;
        }
    }
    return null;
}

function goldenProblem(kind, sample) {
    const expectedExit = Number(readFileSync(join(GOLDEN, `${kind}.exit`), 'utf8').trim());
    if (sample.status !== expectedExit) {
        return `${kind} exit ${String(sample.status)}, expected ${String(expectedExit)}`;
    }
    if (!sample.stderr.equals(readFileSync(join(GOLDEN, `${kind}.stderr`)))) {
        return `${kind} stderr is not the golden`;
    }
    const golden = readFileSync(join(GOLDEN, `${kind}.stdout.json`));
    if (normalizeReport(sample.stdout) === normalizeReport(golden)) {
        return null;
    }
    let sampleJson;
    let goldenJson;
    try {
        sampleJson = JSON.parse(sample.stdout.toString('utf8'));
        goldenJson = JSON.parse(golden.toString('utf8'));
    } catch {
        return `${kind} stdout is not JSON`;
    }
    // The golden on this branch is the native gate's stable ids (ee15773). The CLI still
    // numbers inferences and hashes axioms the older way. Outcome, shapes, and questions must match.
    return sameCheck(goldenJson, sampleJson, kind);
}

function appendComment(project, index) {
    const file = join(project, 'ontology.ttl');
    writeFileSync(file, `${readFileSync(file, 'utf8')}\n# comment ${String(index)}\n`);
}

function replaceLiteral(project, state) {
    const file = join(project, 'ontology.ttl');
    const text = readFileSync(file, 'utf8');
    const quoted = `"${state.literal}"`;
    if (!text.includes(quoted)) {
        throw new Error(`ontology has no ${quoted}`);
    }
    const next = `name${String(state.index)}`;
    writeFileSync(file, text.replace(quoted, `"${next}"`));
    state.literal = next;
    state.index += 1;
}

function residentRssMb(dirs) {
    try {
        const pid = readFileSync(join(dirs.root, 'checkd.pid'), 'utf8').trim();
        const status = readFileSync(`/proc/${pid}/status`, 'utf8');
        const line = status.split('\n').find((item) => item.startsWith('VmHWM:'));
        if (line === undefined) {
            return null;
        }
        return Number(line.split(/\s+/u)[1]) / 1024;
    } catch {
        return null;
    }
}

function runSetup(timer, build, dirs) {
    if (build.setup === null) {
        return null;
    }
    return timeCommand(timer, build.setup, childEnv(dirs, dirs.tmp), dirs.tmp, null);
}

function runTeardown(timer, build, dirs) {
    if (build.teardown === null) {
        return;
    }
    timeCommand(timer, build.teardown, childEnv(dirs, dirs.tmp), dirs.tmp, null);
}

function withDaemon(timer, build, dirs, body) {
    const setup = runSetup(timer, build, dirs);
    try {
        return { setup, value: body() };
    } finally {
        runTeardown(timer, build, dirs);
    }
}

function directOnce(timer, build, dirs, project) {
    const sample = timeCommand(timer, directArgv(build, project), childEnv(dirs, project), dirs.tmp, null);
    let problem = null;
    if (sample.status !== 0 || outcomeOf(sample.stdout) !== 'passed') {
        problem = `direct exit ${String(sample.status)} outcome ${String(outcomeOf(sample.stdout))} ${sample.stderr.toString('utf8').slice(0, 180)}`;
    }
    return { wallMs: sample.wallMs, rssMb: sample.rssMb, problem };
}

function hookOnce(timer, tools, spec, build, dirs, project, stdinPath, reportPath) {
    const sample = timeCommand(
        timer,
        shellHook(tools, spec, reportPath, build, project),
        childEnv(dirs, project),
        dirs.tmp,
        stdinPath,
    );
    const problem = decisionProblem(spec, 'allow', sample);
    let reportProblem = null;
    if (problem === null && existsSync(reportPath)) {
        const report = readFileSync(reportPath);
        if (outcomeOf(report) !== 'passed') {
            reportProblem = 'check report did not pass';
        }
    } else if (problem === null) {
        reportProblem = 'check report was not written';
    }
    return { wallMs: sample.wallMs, rssMb: sample.rssMb, problem: problem ?? reportProblem };
}

function unchangedSeries(count, warmup, run) {
    const walls = [];
    const rss = [];
    for (let index = 0; index < warmup; index += 1) {
        const sample = run();
        if (sample.problem !== null) {
            throw new Error(`warmup failed: ${sample.problem}`);
        }
    }
    for (let index = 0; index < count; index += 1) {
        const sample = run();
        if (sample.problem !== null) {
            throw new Error(`sample ${String(index)} failed: ${sample.problem}`);
        }
        walls.push(sample.wallMs);
        rss.push(sample.rssMb);
    }
    return { walls, rss };
}

function mutatedSeries(timer, kind, count, dirs, project, run) {
    const seed = directOnce(timer, { argv: run.directArgv }, dirs, project);
    if (seed.problem !== null) {
        throw new Error(`${kind} seed failed: ${seed.problem}`);
    }
    const state = { literal: 'login', index: 1 };
    const walls = [];
    const rss = [];
    for (let index = 1; index <= count; index += 1) {
        if (kind === 'comment') {
            appendComment(project, index);
        } else {
            replaceLiteral(project, state);
        }
        const sample = run.measure();
        if (sample.problem !== null) {
            throw new Error(`${kind} ${String(index)} failed: ${sample.problem}`);
        }
        walls.push(sample.wallMs);
        rss.push(sample.rssMb);
    }
    return { walls, rss };
}

function parseMcpStdout(text) {
    const startup = [];
    const calls = [];
    for (const line of text.toString('utf8').split('\n')) {
        const startupMatch = /^startup_ns (\d+)$/u.exec(line);
        const callMatch = /^call_ns (\d+)$/u.exec(line);
        if (startupMatch !== null) {
            startup.push(Number(startupMatch[1]) / 1e6);
        } else if (callMatch !== null) {
            calls.push(Number(callMatch[1]) / 1e6);
        } else if (line.trim() !== '') {
            throw new Error(`unexpected mcp bench line: ${line}`);
        }
    }
    return { startup, calls };
}

function mcpArgv(tools, project, mutate, warmup, count, build) {
    return [
        tools.mcp,
        'bench',
        '--project',
        project,
        '--mutate',
        mutate,
        '--warmup',
        String(warmup),
        '--count',
        String(count),
        '--',
        ...build.argv,
    ];
}

function measureMcpStartup(timer, tools, build, count, cold) {
    const samples = [];
    const rss = [];
    for (let index = 0; index < count; index += 1) {
        if (cold) {
            dropOsCaches();
        }
        const dirs = scratch();
        const project = copyProject(dirs, PASS_DIR);
        const started = withDaemon(timer, build, dirs, () => {
            return timeCommand(
                timer,
                mcpArgv(tools, project, 'none', 0, 0, build),
                childEnv(dirs, project),
                dirs.tmp,
                null,
            );
        });
        rmSync(dirs.root, { recursive: true, force: true });
        if (started.setup !== null && started.setup.status !== 0) {
            throw new Error(`mcp setup exited ${String(started.setup.status)}`);
        }
        if (started.value.status !== 0) {
            throw new Error(
                `mcp startup exited ${String(started.value.status)} ${started.value.stderr.toString('utf8').slice(0, 240)}`,
            );
        }
        const parsed = parseMcpStdout(started.value.stdout);
        if (parsed.startup.length !== 1) {
            throw new Error('mcp startup did not report one startup_ns');
        }
        samples.push(parsed.startup[0]);
        rss.push(started.value.rssMb);
    }
    return { walls: samples, rss };
}

function measureMcpSeries(timer, tools, build, mutate, count) {
    const dirs = scratch();
    const project = copyProject(dirs, PASS_DIR);
    try {
        const started = withDaemon(timer, build, dirs, () => {
            const warmup = mutate === 'none' ? 2 : 1;
            return timeCommand(
                timer,
                mcpArgv(tools, project, mutate, warmup, count, build),
                childEnv(dirs, project),
                dirs.tmp,
                null,
            );
        });
        if (started.setup !== null && started.setup.status !== 0) {
            throw new Error(`mcp setup exited ${String(started.setup.status)}`);
        }
        if (started.value.status !== 0) {
            throw new Error(
                `mcp series exited ${String(started.value.status)} ${started.value.stderr.toString('utf8').slice(0, 400)}`,
            );
        }
        const parsed = parseMcpStdout(started.value.stdout);
        if (parsed.calls.length !== count) {
            throw new Error(`mcp series returned ${String(parsed.calls.length)} calls, expected ${String(count)}`);
        }
        return { walls: parsed.calls, rss: [started.value.rssMb], startup: parsed.startup[0] ?? null };
    } finally {
        rmSync(dirs.root, { recursive: true, force: true });
    }
}

function checkCorrectness(timer, tools, build, mismatches) {
    const dirs = scratch();
    const pass = copyProject(dirs, PASS_DIR);
    const failRoot = scratch();
    const fail = copyProject(failRoot, FAIL_DIR);
    try {
        const passSetup = runSetup(timer, build, dirs);
        if (passSetup !== null && passSetup.status !== 0) {
            mismatches.push(`${build.id} setup exited ${String(passSetup.status)}`);
            return;
        }
        const passSample = timeCommand(timer, directArgv(build, pass), childEnv(dirs, pass), dirs.tmp, null);
        const passProblem = goldenProblem('pass', passSample);
        if (passProblem !== null) {
            mismatches.push(`${build.id} ${passProblem}`);
        }
        const failSetup = runSetup(timer, build, failRoot);
        if (failSetup !== null && failSetup.status !== 0) {
            mismatches.push(`${build.id} fail setup exited ${String(failSetup.status)}`);
            return;
        }
        const failSample = timeCommand(timer, directArgv(build, fail), childEnv(failRoot, fail), failRoot.tmp, null);
        const failProblem = goldenProblem('fail', failSample);
        if (failProblem !== null) {
            mismatches.push(`${build.id} ${failProblem}`);
        }
        const spec = EVENTS[0];
        const stdinPath = writeStdin(failRoot, spec, fail);
        const report = join(failRoot.tmp, 'report.json');
        const denied = timeCommand(
            timer,
            shellHook(tools, spec, report, build, fail),
            childEnv(failRoot, fail),
            failRoot.tmp,
            stdinPath,
        );
        const denyProblem = decisionProblem(spec, 'deny', denied);
        if (denyProblem !== null) {
            mismatches.push(`${build.id} fail hook ${denyProblem}`);
        }
    } finally {
        runTeardown(timer, build, dirs);
        runTeardown(timer, build, failRoot);
        rmSync(dirs.root, { recursive: true, force: true });
        rmSync(failRoot.root, { recursive: true, force: true });
    }
}

function measureBuild(timer, tools, build, rows, mismatches) {
    log(`measuring ${build.id}`);
    const dirs = scratch();
    const project = copyProject(dirs, PASS_DIR, 'direct-warm');
    const report = join(dirs.tmp, 'report.json');
    let daemonRss = null;
    let directWarm = null;
    let directRss = null;
    let commentDirect = null;
    let editDirect = null;
    const hookWarm = {};
    const hookComment = {};
    const hookEdit = {};
    const hookRss = {};
    try {
        const started = withDaemon(timer, build, dirs, () => {
            log(`  ${build.id} direct warm`);
            const direct = unchangedSeries(WARM_N, 2, () => directOnce(timer, build, dirs, project));
            directWarm = summarize(direct.walls);
            directRss = summarize(direct.rss);
            const commentProject = copyProject(dirs, PASS_DIR, 'direct-comment');
            log(`  ${build.id} direct comment`);
            const comment = mutatedSeries(timer, 'comment', WARM_N, dirs, commentProject, {
                directArgv: build.argv,
                measure() {
                    return directOnce(timer, build, dirs, commentProject);
                },
            });
            commentDirect = summarize(comment.walls);
            const editProject = copyProject(dirs, PASS_DIR, 'direct-edit');
            log(`  ${build.id} direct edit`);
            const edit = mutatedSeries(timer, 'edit', WARM_N, dirs, editProject, {
                directArgv: build.argv,
                measure() {
                    return directOnce(timer, build, dirs, editProject);
                },
            });
            editDirect = summarize(edit.walls);
            for (const spec of EVENTS) {
                const hookProject = copyProject(dirs, PASS_DIR, `hook-${spec.id}`);
                const hookStdin = writeStdin(dirs, spec, hookProject);
                log(`  ${build.id} ${spec.id} warm`);
                const series = unchangedSeries(WARM_N, 2, () => {
                    return hookOnce(timer, tools, spec, build, dirs, hookProject, hookStdin, report);
                });
                hookWarm[spec.id] = summarize(series.walls);
                hookRss[spec.id] = summarize(series.rss);
                const commentHookProject = copyProject(dirs, PASS_DIR, `hook-${spec.id}-comment`);
                const commentStdin = writeStdin(dirs, spec, commentHookProject);
                log(`  ${build.id} ${spec.id} comment`);
                const commented = mutatedSeries(timer, 'comment', WARM_N, dirs, commentHookProject, {
                    directArgv: build.argv,
                    measure() {
                        return hookOnce(timer, tools, spec, build, dirs, commentHookProject, commentStdin, report);
                    },
                });
                hookComment[spec.id] = summarize(commented.walls);
                const editHookProject = copyProject(dirs, PASS_DIR, `hook-${spec.id}-edit`);
                const editStdin = writeStdin(dirs, spec, editHookProject);
                log(`  ${build.id} ${spec.id} edit`);
                const edited = mutatedSeries(timer, 'edit', WARM_N, dirs, editHookProject, {
                    directArgv: build.argv,
                    measure() {
                        return hookOnce(timer, tools, spec, build, dirs, editHookProject, editStdin, report);
                    },
                });
                hookEdit[spec.id] = summarize(edited.walls);
            }
            daemonRss = residentRssMb(dirs);
            return null;
        });
        if (started.setup !== null && started.setup.status !== 0) {
            mismatches.push(`${build.id} setup exited ${String(started.setup.status)}`);
        }
    } finally {
        rmSync(dirs.root, { recursive: true, force: true });
    }

    log(`  ${build.id} cold`);
    const coldDirect = [];
    const coldHook = { 'pre-tool-use': [], 'post-tool-use': [], stop: [] };
    const coldSetup = [];
    function coldCall(spec) {
        dropOsCaches();
        const coldDirs = scratch();
        const coldProject = copyProject(coldDirs, PASS_DIR);
        try {
            const started = withDaemon(timer, build, coldDirs, () => {
                if (spec === null) {
                    return directOnce(timer, build, coldDirs, coldProject);
                }
                const stdinPath = writeStdin(coldDirs, spec, coldProject);
                return hookOnce(
                    timer,
                    tools,
                    spec,
                    build,
                    coldDirs,
                    coldProject,
                    stdinPath,
                    join(coldDirs.tmp, 'report.json'),
                );
            });
            if (started.setup !== null) {
                if (started.setup.status !== 0) {
                    throw new Error(`cold setup exited ${String(started.setup.status)}`);
                }
                coldSetup.push(started.setup.wallMs);
            }
            if (started.value.problem !== null) {
                throw new Error(`cold ${spec === null ? 'direct' : spec.id}: ${started.value.problem}`);
            }
            return started.value.wallMs;
        } finally {
            rmSync(coldDirs.root, { recursive: true, force: true });
        }
    }
    for (let index = 0; index < COLD_N; index += 1) {
        coldDirect.push(coldCall(null));
        for (const spec of EVENTS) {
            coldHook[spec.id].push(coldCall(spec));
        }
    }

    log(`  ${build.id} mcp`);
    const startupWarm = measureMcpStartup(timer, tools, build, Math.min(WARM_N, 30), false);
    const startupCold = measureMcpStartup(timer, tools, build, COLD_N, true);
    const mcpWarm = measureMcpSeries(timer, tools, build, 'none', WARM_N);
    const mcpComment = measureMcpSeries(timer, tools, build, 'comment', WARM_N);
    const mcpEdit = measureMcpSeries(timer, tools, build, 'literal', WARM_N);

    const setupStats = summarize(coldSetup);
    const note = [
        `warm_n=${String(WARM_N)}`,
        `cold_n=${String(COLD_N)}`,
        `os_cache_drop=${String(cacheDrop)}`,
        `account=${account}`,
        daemonRss === null ? '' : `daemon_rss_mb=${daemonRss.toFixed(1)}`,
    ]
        .filter((item) => item !== '')
        .join(' ');
    const erdenP50 = directWarm === null ? null : directWarm.p50;
    function pushPoint(point, cold, warm, comment, edit, rssStats, overhead) {
        rows.push({
            commit: build.sha,
            point,
            build: build.id,
            cold,
            warm,
            comment,
            edit,
            rss: rssStats,
            setup: setupStats,
            erden: erdenP50,
            overhead,
            status: 'keep',
            description: note,
        });
    }
    pushPoint('erden-direct', summarize(coldDirect), directWarm, commentDirect, editDirect, directRss, 0);
    for (const spec of EVENTS) {
        const warm = hookWarm[spec.id];
        const overhead = warm === null || erdenP50 === null ? null : warm.p50 - erdenP50;
        pushPoint(
            spec.id,
            summarize(coldHook[spec.id]),
            warm,
            hookComment[spec.id],
            hookEdit[spec.id],
            hookRss[spec.id],
            overhead,
        );
    }
    const startup = summarize(startupWarm.walls);
    pushPoint(
        'mcp-startup',
        summarize(startupCold.walls),
        startup,
        null,
        null,
        summarize(startupWarm.rss),
        startup === null ? null : startup.p50,
    );
    const mcpCall = summarize(mcpWarm.walls);
    const mcpOverhead = mcpCall === null || erdenP50 === null ? null : mcpCall.p50 - erdenP50;
    pushPoint(
        'mcp-call',
        null,
        mcpCall,
        summarize(mcpComment.walls),
        summarize(mcpEdit.walls),
        summarize(mcpWarm.rss),
        mcpOverhead,
    );
}

let cacheDrop = false;

function measureFloors(timer, tools, rows, sha) {
    const dirs = scratch();
    const project = copyProject(dirs, PASS_DIR);
    const spec = EVENTS[0];
    const stdinPath = writeStdin(dirs, spec, project);
    const env = childEnv(dirs, project);
    function repeat(argv, stdin) {
        const walls = [];
        const rss = [];
        for (let index = 0; index < 2; index += 1) {
            timeCommand(timer, argv, env, dirs.tmp, stdin);
        }
        for (let index = 0; index < WARM_N; index += 1) {
            const sample = timeCommand(timer, argv, env, dirs.tmp, stdin);
            if (sample.status !== 0) {
                throw new Error(`floor exited ${String(sample.status)}`);
            }
            walls.push(sample.wallMs);
            rss.push(sample.rssMb);
        }
        return { walls, rss };
    }
    const spawnFloor = repeat(['/usr/bin/true'], null);
    const shellFloor = repeat(['/bin/sh', '-c', '/usr/bin/true'], null);
    const stdinFloor = repeat(['/bin/sh', '-c', 'cat >/dev/null'], stdinPath);
    const wrapper = repeat(
        ['/bin/sh', '-c', [tools.hook, '--event', 'PreToolUse', '--parse-only'].map(shQuote).join(' ')],
        stdinPath,
    );
    rmSync(dirs.root, { recursive: true, force: true });
    const note = `warm_n=${String(WARM_N)} os_cache_drop=${String(cacheDrop)} account=${account}`;
    function push(point, series) {
        rows.push({
            commit: sha,
            point,
            build: '-',
            cold: null,
            warm: summarize(series.walls),
            comment: null,
            edit: null,
            rss: summarize(series.rss),
            setup: null,
            erden: null,
            overhead: null,
            status: 'keep',
            description: note,
        });
    }
    push('spawn-floor', spawnFloor);
    push('shell-floor', shellFloor);
    push('stdin-floor', stdinFloor);
    push('wrapper-only', wrapper);
}

function rowText(row) {
    function triple(stats) {
        if (stats === null) {
            return ['na', 'na', 'na'];
        }
        return [fmt(stats.p50), fmt(stats.p90), fmt(stats.p99)];
    }
    const rssP50 = row.rss === null ? 'na' : fmt(row.rss.p50);
    const rssMax = row.rss === null ? 'na' : fmt(row.rss.max);
    const cells = [
        row.commit,
        row.point,
        row.build,
        ...triple(row.cold),
        ...triple(row.warm),
        ...triple(row.comment),
        ...triple(row.edit),
        rssP50,
        rssMax,
        row.setup === null ? 'na' : fmt(row.setup.p50),
        fmt(row.erden),
        fmt(row.overhead),
        row.status,
        row.description,
    ];
    if (cells.length !== COLUMNS.length) {
        throw new Error(`row has ${String(cells.length)} cells, expected ${String(COLUMNS.length)}`);
    }
    if (cells.some((cell) => cell.includes('\t') || cell.includes('\n'))) {
        throw new Error('a results cell contains a tab or newline');
    }
    return cells.join('\t');
}

function parseArgs(argv) {
    const builds = new Map();
    let record = false;
    let selfTest = false;
    for (let index = 0; index < argv.length; index += 1) {
        const arg = argv[index];
        if (arg === '--record') {
            record = true;
            continue;
        }
        if (arg === '--self-test') {
            selfTest = true;
            continue;
        }
        const next = argv[index + 1];
        if ((arg === '--build' || arg === '--setup' || arg === '--teardown' || arg === '--sha') && next !== undefined) {
            const eq = next.indexOf('=');
            if (eq <= 0) {
                throw new Error(`${arg} expects id=value`);
            }
            const id = next.slice(0, eq);
            const value = next.slice(eq + 1);
            const build = builds.get(id) ?? { id, argv: null, setup: null, teardown: null, sha: 'na' };
            if (arg === '--build') {
                build.argv = tokenize(value);
            } else if (arg === '--setup') {
                build.setup = tokenize(value);
            } else if (arg === '--teardown') {
                build.teardown = tokenize(value);
            } else {
                build.sha = value;
            }
            builds.set(id, build);
            index += 1;
            continue;
        }
        throw new Error(`unknown argument ${arg}`);
    }
    return { builds: [...builds.values()], record, selfTest };
}

function selfTest(tools) {
    const checked = spawnSync(tools.hook, ['--self-check'], { encoding: 'utf8' });
    if (checked.status !== 0) {
        throw new Error(checked.stderr);
    }
    const script = join(tmpdir(), 'erden-hook-e2e-fake-check');
    writeFileSync(script, '#!/bin/sh\nprintf \'%s\\n\' \'{"outcome":"passed"}\'\nexit 0\n');
    spawnSync('chmod', ['+x', script]);
    const dirs = scratch();
    const project = copyProject(dirs, PASS_DIR);
    const spec = EVENTS[0];
    const stdinPath = writeStdin(dirs, spec, project);
    const report = join(dirs.tmp, 'report.json');
    const build = { argv: [script] };
    const sample = timeCommand(
        tools.timer,
        shellHook(tools, spec, report, build, project),
        childEnv(dirs, project),
        dirs.tmp,
        stdinPath,
    );
    const problem = decisionProblem(spec, 'allow', sample);
    if (problem !== null) {
        throw new Error(`self-test hook ${problem}`);
    }
    const mcp = timeCommand(
        tools.timer,
        mcpArgv(tools, project, 'none', 0, 1, build),
        childEnv(dirs, project),
        dirs.tmp,
        null,
    );
    if (mcp.status !== 0) {
        throw new Error(`self-test mcp ${mcp.stderr.toString('utf8')}`);
    }
    const parsed = parseMcpStdout(mcp.stdout);
    if (parsed.startup.length !== 1 || parsed.calls.length !== 1) {
        throw new Error('self-test mcp did not report startup and one call');
    }
    rmSync(dirs.root, { recursive: true, force: true });
    log('self-test passed');
}

function main() {
    if (process.version !== REQUIRED_NODE) {
        throw new Error(`this harness requires Node ${REQUIRED_NODE}, not ${process.version}`);
    }
    const args = parseArgs(process.argv.slice(2));
    const tools = ensureTools();
    selfTest(tools);
    if (args.selfTest) {
        return;
    }
    for (const build of args.builds) {
        if (build.argv === null || build.argv.length === 0 || !existsSync(build.argv[0])) {
            throw new Error(`${build.id} command is missing on disk`);
        }
    }
    cacheDrop = dropOsCaches();
    log(`os_cache_drop=${String(cacheDrop)} account will be known after the first timed command`);
    const rows = [];
    const mismatches = [];
    const head = spawnSync('git', ['-C', REPO, 'rev-parse', 'HEAD'], { encoding: 'utf8' });
    const sha = head.status === 0 ? head.stdout.trim() : 'na';
    measureFloors(tools.timer, tools, rows, sha);
    for (const id of EXPECTED_BUILDS) {
        if (!args.builds.some((build) => build.id === id)) {
            rows.push({
                commit: 'na',
                point: 'slot',
                build: id,
                cold: null,
                warm: null,
                comment: null,
                edit: null,
                rss: null,
                setup: null,
                erden: null,
                overhead: null,
                status: 'discard',
                description: 'slot left open: this build was not passed to the harness',
            });
        }
    }
    for (const build of args.builds) {
        checkCorrectness(tools.timer, tools, build, mismatches);
        if (mismatches.length > 0) {
            break;
        }
        measureBuild(tools.timer, tools, build, rows, mismatches);
    }
    const text = `${COLUMNS.join('\t')}\n${rows.map(rowText).join('\n')}\n`;
    process.stdout.write(text);
    if (args.record && mismatches.length === 0) {
        writeFileSync(join(HERE, 'results.tsv'), text);
    }
    if (mismatches.length > 0) {
        for (const mismatch of mismatches) {
            log(mismatch);
        }
        process.exitCode = 1;
    }
}

try {
    main();
} catch (error) {
    log(error instanceof Error ? error.message : String(error));
    process.exit(1);
}
