// `erden check <project> --offline --json` through the real CLI, with the nativeGate future flag off and on.
//
//   node bench/native-flag/run.mjs [--n 100] [--cold 5] [--record]
//
// The CLI is `node apps/cli/dist/bin.js` (build it first), or ERDEN_BENCH_COMMAND (argv split on spaces). The native
// gate is native-gate/target/release/erden-gate, or ERDEN_NATIVE_GATE. The flag is turned on with ERDEN_FUTURE_FLAGS
// until the manifest's futureFlags field lands.
//
// Series, each N runs after 2 discarded warmups, every run a fresh process sharing one scratch cache:
// - warm: the latency pass fixture, unchanged between calls;
// - edit: the functionName literal replaced before every call (the latency harness's tier-3 edit).
// Cold: --cold fresh scratch directories, one call each (no page-cache drop).
//
// Every timed run must exit 0 with empty stderr and a passed report, and its report must show which path ran (the
// native gate names inferences by content digest, the legacy check numbers them), so a silent fallback is a failure
// and not a fast "on" number. The warm reports of both sides are compared as normalized graphs with executableDigest
// masked. The timer is bench/latency/time-cmd.c, compiled into the temp directory; this script does not change the
// latency harness.
import { spawnSync } from 'node:child_process';
import {
    appendFileSync,
    chmodSync,
    cpSync,
    existsSync,
    mkdirSync,
    mkdtempSync,
    readFileSync,
    rmSync,
    statSync,
    writeFileSync,
} from 'node:fs';
import { loadavg, tmpdir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { parseArgs } from 'node:util';

import { normalizeReport } from '../latency/normalize-report.mjs';

const HERE = import.meta.dirname;
const REPO = resolve(HERE, '../..');
const PASS = join(REPO, 'bench/latency/fixtures/pass');
const RESULTS = join(REPO, 'bench/latency/results.tsv');
const MIB = 1024 * 1024;

const { values } = parseArgs({
    options: {
        n: { type: 'string', default: '100' },
        cold: { type: 'string', default: '5' },
        record: { type: 'boolean', default: false },
    },
});
const N = Number(values.n);
const COLD = Number(values.cold);

const command = process.env.ERDEN_BENCH_COMMAND?.trim()
    ? process.env.ERDEN_BENCH_COMMAND.trim().split(/\s+/u)
    : [process.execPath, join(REPO, 'apps/cli/dist/bin.js')];
const gate = process.env.ERDEN_NATIVE_GATE ?? join(REPO, 'native-gate/target/release/erden-gate');
for (const path of [command.at(-1), gate]) {
    if (path !== undefined && path.startsWith('/') && !existsSync(path)) {
        throw new Error(`${path} does not exist; build it first`);
    }
}

function timer() {
    const source = join(REPO, 'bench/latency/time-cmd.c');
    const binary = join(tmpdir(), 'erden-native-flag-time-cmd');
    if (!existsSync(binary) || statSync(binary).mtimeMs < statSync(source).mtimeMs) {
        const built = spawnSync('cc', ['-O2', '-std=c11', '-Wall', '-Wextra', '-o', binary, source], {
            encoding: 'utf8',
        });
        if (built.status !== 0) {
            throw new Error(`cc failed: ${built.stderr}`);
        }
    }
    return binary;
}
const TIMER = timer();

function cgroupParent() {
    try {
        const path = readFileSync('/proc/self/cgroup', 'utf8').split('\n')[0]?.split(':').pop();
        return path === undefined || path === '' ? '-' : dirname(join('/sys/fs/cgroup', path));
    } catch {
        return '-';
    }
}
const CGROUP = cgroupParent();

function scratch() {
    const root = mkdtempSync(join(tmpdir(), 'erden-native-flag-'));
    for (const name of ['home', 'cache', 'config', 'tmp']) {
        mkdirSync(join(root, name));
    }
    const project = join(root, 'project');
    cpSync(PASS, project, { recursive: true });
    for (const name of ['erden.config.json', 'erden.lock']) {
        chmodSync(join(project, name), 0o644);
    }
    return { root, project };
}

function environment(dirs, on) {
    return {
        PATH: process.env.PATH ?? '/usr/bin:/bin',
        HOME: join(dirs.root, 'home'),
        XDG_CACHE_HOME: join(dirs.root, 'cache'),
        XDG_CONFIG_HOME: join(dirs.root, 'config'),
        TMPDIR: join(dirs.root, 'tmp'),
        DO_NOT_TRACK: '1',
        ERDEN_TELEMETRY_DISABLED: '1',
        ERDEN_NO_UPDATE_NOTIFIER: '1',
        LANG: 'C.UTF-8',
        LC_ALL: 'C.UTF-8',
        ERDEN_NATIVE_GATE: gate,
        ...(on ? { ERDEN_FUTURE_FLAGS: 'nativeGate' } : {}),
    };
}

/** One timed `check`; throws unless it passed on the expected path. */
function check(dirs, on) {
    const out = join(dirs.root, 'out');
    const err = join(dirs.root, 'err');
    const child = spawnSync(TIMER, [out, err, CGROUP, '--', ...command, 'check', dirs.project, '--offline', '--json'], {
        env: environment(dirs, on),
        cwd: dirs.root,
        encoding: 'utf8',
    });
    if (child.status !== 0) {
        throw new Error(`timer failed: ${child.stderr}`);
    }
    const [wallNs, userNs, sysNs, maxrssKb, treeUser, treeSys, treePeak, status] = child.stdout
        .trim()
        .split(/\s+/u)
        .map(Number);
    const stdout = readFileSync(out, 'utf8');
    const stderr = readFileSync(err, 'utf8');
    if (status !== 0 || stderr !== '') {
        throw new Error(`flag ${on ? 'on' : 'off'}: exit ${String(status)}, stderr ${JSON.stringify(stderr)}`);
    }
    const report = JSON.parse(stdout);
    // Which path ran: the native gate names an inference by its content digest, the legacy check numbers it.
    const id = String(report.reasoning?.inferred?.[0]?.id);
    const path = /^inferred:[0-9a-f]{64}$/u.test(id) ? 'native' : /^inferred:\d+$/u.test(id) ? 'legacy' : 'unknown';
    if (report.outcome !== 'passed' || path !== (on ? 'native' : 'legacy')) {
        throw new Error(`flag ${on ? 'on' : 'off'}: outcome ${report.outcome}, ran the ${path} path (${id})`);
    }
    const treeCpu = treeUser >= 0 && treeSys >= 0 ? treeUser + treeSys : -1;
    return {
        wallMs: wallNs / 1e6,
        cpuMs: Math.max(userNs + sysNs, treeCpu) / 1e6,
        rssMb: Math.max(maxrssKb * 1024, treePeak) / MIB,
        stdout,
    };
}

/** Masks the executing tool and the reasoning id scheme, which the two paths name differently (see the CLI test). */
function comparable(text) {
    const masked = new Set(['executableDigest', 'inputDigest', 'requestId', 'justificationDigest', 'premiseIds']);
    function mask(item, parent) {
        if (Array.isArray(item)) {
            return item.map((child) => mask(child, parent));
        }
        if (item !== null && typeof item === 'object') {
            return Object.fromEntries(
                Object.entries(item).map(([key, child]) => [
                    key,
                    masked.has(key) || (key === 'id' && parent === 'inferred') ? '<masked>' : mask(child, key),
                ]),
            );
        }
        return item;
    }
    return normalizeReport(JSON.stringify(mask(JSON.parse(text), '')));
}

function series(on, edit) {
    const dirs = scratch();
    let literal = 'login';
    let index = 0;
    function mutate() {
        if (!edit) {
            return;
        }
        index += 1;
        const file = join(dirs.project, 'ontology.ttl');
        const next = `name${String(index)}`;
        writeFileSync(file, readFileSync(file, 'utf8').replace(`"${literal}"`, `"${next}"`));
        literal = next;
    }
    check(dirs, on);
    check(dirs, on);
    const samples = [];
    for (let run = 0; run < N; run += 1) {
        mutate();
        samples.push(check(dirs, on));
    }
    rmSync(dirs.root, { recursive: true, force: true });
    return samples;
}

function cold(on) {
    const samples = [];
    for (let run = 0; run < COLD; run += 1) {
        const dirs = scratch();
        samples.push(check(dirs, on));
        rmSync(dirs.root, { recursive: true, force: true });
    }
    return samples;
}

function stats(samples, key) {
    const sorted = samples.map((sample) => sample[key]).sort((left, right) => left - right);
    const mid = Math.floor(sorted.length / 2);
    const p50 = sorted.length % 2 === 1 ? sorted[mid] : (sorted[mid - 1] + sorted[mid]) / 2;
    const p95 = sorted[Math.min(sorted.length - 1, Math.ceil(0.95 * sorted.length) - 1)];
    return { p50, p95 };
}

function fmt(value) {
    return value.toFixed(3);
}
function load() {
    return loadavg()
        .map((value) => value.toFixed(2))
        .join(' ');
}
const commit = spawnSync('git', ['rev-parse', 'HEAD'], { cwd: REPO, encoding: 'utf8' }).stdout.trim();
const artifact = command.length > 1 ? 'node apps/cli/dist/bin.js' : command[0];

const loadBefore = load();
const results = {};
for (const on of [false, true]) {
    const side = on ? 'on' : 'off';
    const warm = series(on, false);
    const edit = series(on, true);
    const coldSamples = cold(on);
    results[side] = { warm, edit, cold: coldSamples };
}
const loadAfter = load();

if (comparable(results.off.warm[0].stdout) !== comparable(results.on.warm[0].stdout)) {
    throw new Error('the native and legacy reports differ beyond the executing tool');
}

const rows = [];
for (const side of ['off', 'on']) {
    const { warm, edit, cold: coldSamples } = results[side];
    const w = stats(warm, 'wallMs');
    const e = stats(edit, 'wallMs');
    const c = stats(coldSamples, 'wallMs');
    const cpu = stats(warm, 'cpuMs');
    const rss = stats(warm, 'rssMb');
    const ecpu = stats(edit, 'cpuMs');
    const erss = stats(edit, 'rssMb');
    console.log(
        `nativeGate ${side}: warm p50 ${fmt(w.p50)} p95 ${fmt(w.p95)} cpu ${fmt(cpu.p50)} rss ${fmt(rss.p50)} | ` +
            `edit p50 ${fmt(e.p50)} p95 ${fmt(e.p95)} cpu ${fmt(ecpu.p50)} rss ${fmt(erss.p50)} | cold p50 ${fmt(c.p50)} (n=${String(COLD)})`,
    );
    rows.push(
        [
            commit,
            fmt(w.p50),
            fmt(c.p50),
            fmt(rss.p50).replace(/0$/u, ''),
            fmt(cpu.p50),
            'na',
            '0.000',
            'discard',
            `real CLI (${artifact}, Node ${process.version}) erden check --offline --json, futureFlags.nativeGate ${side} ` +
                `(ERDEN_FUTURE_FLAGS), latency pass fixture, N=${String(N)} each. warm p50 ${fmt(w.p50)} p95 ${fmt(w.p95)} ` +
                `cpu ${fmt(cpu.p50)} rss ${fmt(rss.p50)}; edit (functionName literal) p50 ${fmt(e.p50)} p95 ${fmt(e.p95)} ` +
                `cpu ${fmt(ecpu.p50)} rss ${fmt(erss.p50)}; cold n=${String(COLD)} p50 ${fmt(c.p50)} (no page-cache drop). ` +
                `Load ${loadBefore} -> ${loadAfter}. Every run exit 0, empty stderr, path checked per run from the inference id scheme; ` +
                `on/off reports equal as normalized graphs with executableDigest and the reasoning id scheme masked. Measurement of the CLI path, ` +
                `not a harness keep candidate (different artifact and command), so status discard.`,
        ].join('\t'),
    );
}
console.log(`load ${loadBefore} -> ${loadAfter}`);
if (values.record) {
    appendFileSync(RESULTS, `${rows.join('\n')}\n`);
    console.log(`appended ${String(rows.length)} rows to ${RESULTS}`);
}
