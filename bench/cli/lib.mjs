// Shared by bench/cli/run.mjs and bench/cli/phases.mjs: the two targets, the clean environment, the scratch project and
// the timer (bench/latency/time-cmd.c, compiled into the temp directory; the latency harness is not changed).
import { spawnSync } from 'node:child_process';
import { chmodSync, cpSync, existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, statSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join, resolve } from 'node:path';

export const REPO = resolve(import.meta.dirname, '../..');
export const PASS = join(REPO, 'bench/latency/fixtures/pass');
export const MIB = 1024 * 1024;

/**
 * The argv of each target: `source` is `node apps/cli/dist/bin.js` with the Node.js running this script; `sea` is the
 * single executable of an archive tree built by release/build-cli-archive.mjs (`--sea <tree>/bin/erden`).
 */
export function targets(sea, rust) {
    const all = { source: [process.execPath, join(REPO, 'apps/cli/dist/bin.js')] };
    if (sea !== undefined) {
        all.sea = [resolve(sea)];
    }
    if (rust !== undefined) {
        all.rust = [resolve(rust)];
    }
    for (const argv of Object.values(all)) {
        if (!existsSync(argv.at(-1))) {
            throw new Error(`${argv.at(-1)} does not exist; build it first`);
        }
    }
    return all;
}

function timerBinary() {
    const source = join(REPO, 'bench/latency/time-cmd.c');
    const binary = join(tmpdir(), 'erden-cli-bench-time-cmd');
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
const TIMER = timerBinary();

function cgroupParent() {
    try {
        const path = readFileSync('/proc/self/cgroup', 'utf8').split('\n')[0]?.split(':').pop();
        return path === undefined || path === '' ? '-' : dirname(join('/sys/fs/cgroup', path));
    } catch {
        return '-';
    }
}
const CGROUP = cgroupParent();

/** A scratch root with home, cache, config and tmp, and a copy of the pass fixture at canonical file modes. */
export function scratch(prefix) {
    const root = mkdtempSync(join(tmpdir(), prefix));
    for (const name of ['home', 'cache', 'config', 'tmp']) {
        mkdirSync(join(root, name));
    }
    const project = join(root, 'project');
    cpSync(PASS, project, { recursive: true });
    chmodSync(project, 0o755);
    for (const name of readdirSync(project)) {
        chmodSync(join(project, name), 0o644);
    }
    return { root, project };
}

/** Nothing from the caller's environment but PATH: no CI variables, credentials, telemetry or update checks. */
export function environment(root, extra = {}) {
    return {
        PATH: process.env.PATH ?? '/usr/bin:/bin',
        HOME: join(root, 'home'),
        XDG_CACHE_HOME: join(root, 'cache'),
        XDG_CONFIG_HOME: join(root, 'config'),
        TMPDIR: join(root, 'tmp'),
        DO_NOT_TRACK: '1',
        ERDEN_TELEMETRY_DISABLED: '1',
        ERDEN_NO_UPDATE_NOTIFIER: '1',
        LANG: 'C.UTF-8',
        LC_ALL: 'C.UTF-8',
        ...extra,
    };
}

/**
 * One timed run. Wall is the child only (CLOCK_MONOTONIC, fork to wait4). CPU is user + system of the process and
 * every child it ran, the greater of wait4's and the run's cgroup; peak RSS the greater of ru_maxrss and the cgroup's
 * memory.peak (so it is the whole tree's peak where a cgroup is available, else the root process's).
 */
export function timeRun(argv, { env, cwd, out, err }) {
    const child = spawnSync(TIMER, [out, err, CGROUP, '--', ...argv], { env, cwd, encoding: 'utf8' });
    if (child.status !== 0) {
        throw new Error(`timer failed (${String(child.status)}): ${child.stderr}`);
    }
    const fields = child.stdout.trim().split(/\s+/u).map(Number);
    if (fields.length !== 8 || fields.some((value) => !Number.isFinite(value))) {
        throw new Error(`timer returned ${JSON.stringify(child.stdout)}`);
    }
    const [wallNs, userNs, sysNs, maxrssKb, treeUser, treeSys, treePeak, status] = fields;
    const treeCpu = treeUser >= 0 && treeSys >= 0 ? treeUser + treeSys : -1;
    return {
        wallMs: wallNs / 1e6,
        cpuMs: Math.max(userNs + sysNs, treeCpu) / 1e6,
        rssMb: Math.max(maxrssKb * 1024, treePeak) / MIB,
        cgroup: treeCpu >= 0,
        status,
        stdout: readFileSync(out, 'utf8'),
        stderr: readFileSync(err, 'utf8'),
    };
}

export function percentile(values, fraction) {
    const sorted = [...values].sort((left, right) => left - right);
    if (fraction === 0.5) {
        const mid = Math.floor(sorted.length / 2);
        return sorted.length % 2 === 1 ? sorted[mid] : (sorted[mid - 1] + sorted[mid]) / 2;
    }
    return sorted[Math.min(sorted.length - 1, Math.max(0, Math.ceil(fraction * sorted.length) - 1))];
}

/** The load averages as `uptime` prints them. */
export function load() {
    const text = spawnSync('uptime', [], { encoding: 'utf8' }).stdout ?? '';
    return text.match(/load averages?:\s*(.*)$/mu)?.[1]?.trim() ?? 'na';
}

export function commit() {
    return spawnSync('git', ['rev-parse', 'HEAD'], { cwd: REPO, encoding: 'utf8' }).stdout.trim();
}
