// Warm daemon, one ontology edit per call. Not the harness: the harness fixture stays
// untouched and this copy is what changes. Prints medians for the client wall time and a
// phase split from the same check service in a process that is already loaded.
import { spawnSync } from 'node:child_process';
import { cpSync, mkdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { pathToFileURL } from 'node:url';

const rounds = 10;
const repoPath = new URL('../../..', import.meta.url).pathname;
const timerSource = join(repoPath, 'bench/latency/time-cmd.c');
const timer = join(tmpdir(), 'erden-latency-time-cmd');
const clientPath = join(repoPath, 'bench/spikes/daemon/client/target/release/erden-check');
const fixturePath = join(repoPath, 'bench/latency/fixtures/pass');

compileTimer();

const work = join(tmpdir(), `erden-edit-${process.pid}`);
rmSync(work, { recursive: true, force: true });
mkdirSync(work, { recursive: true });
const project = join(work, 'project');
cpSync(fixturePath, project, { recursive: true });
const runDir = join(work, 'run');
mkdirSync(runDir);
const env = {
    ...process.env,
    ERDEN_BENCH_RUN_DIR: runDir,
    ERDEN_CHECKD_SHACL_SERVE: process.env.ERDEN_CHECKD_SHACL_SERVE ?? '0',
};
const label = env.ERDEN_CHECKD_SHACL_SERVE === '1' ? 'shacl-serve' : 'one-shot';

spawnSync(clientPath, ['--daemon-stop'], { env });
const started = spawnSync(clientPath, ['--daemon-start'], { env });
if (started.status !== 0) {
    process.stderr.write(started.stderr?.toString() ?? 'daemon did not start\n');
    process.exit(1);
}

const samples = [];
for (let index = 0; index < rounds + 2; index += 1) {
    edit(project, index);
    const sample = timeClient(project, env);
    const cli = spawnSync(
        process.execPath,
        [join(repoPath, 'apps/cli/dist/bin.js'), 'check', project, '--offline', '--json'],
        {
            encoding: 'buffer',
        },
    );
    if (!sample.stdout.equals(cli.stdout) || !sample.stderr.equals(cli.stderr) || sample.status !== cli.status) {
        process.stderr.write(
            `mismatch at ${index}: client ${sample.status} cli ${cli.status} stdout ${sample.stdout.equals(cli.stdout)} stderr ${sample.stderr.equals(cli.stderr)}\n`,
        );
        process.exit(1);
    }
    if (index >= 2) {
        samples.push(sample);
    }
}

const walls = samples.map((sample) => sample.wallMs).sort((a, b) => a - b);
const cpus = samples.map((sample) => sample.cpuMs).sort((a, b) => a - b);
const rss = samples.map((sample) => sample.rssMb).sort((a, b) => a - b);
const phases = await phaseSplit(project);
spawnSync(clientPath, ['--daemon-stop'], { env });
rmSync(work, { recursive: true, force: true });

process.stdout.write(
    `${JSON.stringify({
        label,
        n: samples.length,
        p50: percentile(walls, 0.5),
        p90: percentile(walls, 0.9),
        cpuP50: percentile(cpus, 0.5),
        rssP50: percentile(rss, 0.5),
        daemonRssMb: samples.at(-1)?.daemonRssMb,
        daemonCpuP50: percentile(
            samples.map((sample) => sample.daemonCpuMs).sort((a, b) => a - b),
            0.5,
        ),
        phases,
    })}\n`,
);

function edit(directory, index) {
    const path = join(directory, 'ontology.ttl');
    const text = readFileSync(path, 'utf8').replace(
        /gate:moduleName "[^"]*"/u,
        `gate:moduleName "src/auth-${String(index)}"`,
    );
    writeFileSync(path, text);
}

function compileTimer() {
    const compiled = spawnSync('cc', ['-O2', '-std=c11', '-o', timer, timerSource]);
    if (compiled.status !== 0) {
        throw new Error('cc failed');
    }
}

function timeClient(project, environment) {
    const out = join(work, 'out');
    const err = join(work, 'err');
    const before = daemonCpu();
    const child = spawnSync(timer, [out, err, '-', '--', clientPath, 'check', project, '--offline', '--json'], {
        env: environment,
        encoding: 'utf8',
    });
    const after = daemonCpu();
    if (child.status !== 0) {
        throw new Error(child.stderr || child.stdout || 'timer failed');
    }
    const line = child.stdout.trim().split(/\s+/u).map(Number);
    const [wallNs, userNs, sysNs, maxrssKb, , , , status] = line;
    return {
        wallMs: wallNs / 1e6,
        cpuMs: (userNs + sysNs) / 1e6,
        rssMb: (maxrssKb * 1024) / (1024 * 1024),
        status,
        stdout: readFileSync(out),
        stderr: readFileSync(err),
        daemonRssMb: after.rssMb,
        daemonCpuMs: after.ticks >= before.ticks ? ((after.ticks - before.ticks) / after.hz) * 1000 : 0,
    };
}

function daemonCpu() {
    const pid = readFileSync(join(runDir, 'checkd.pid'), 'utf8').trim();
    const stat = readFileSync(`/proc/${pid}/stat`, 'utf8');
    const right = stat.slice(stat.lastIndexOf(')') + 2).split(' ');
    const utime = Number(right[11]);
    const stime = Number(right[12]);
    const cutime = Number(right[13]);
    const cstime = Number(right[14]);
    const status = readFileSync(`/proc/${pid}/status`, 'utf8');
    const rssKb = Number(status.match(/^VmRSS:\s+(\d+)/mu)?.[1] ?? 0);
    let ticks = utime + stime + cutime + cstime;
    const children = readFileSync(`/proc/${pid}/task/${pid}/children`, 'utf8').trim().split(/\s+/u).filter(Boolean);
    for (const child of children) {
        try {
            const childStat = readFileSync(`/proc/${child}/stat`, 'utf8');
            const childRight = childStat.slice(childStat.lastIndexOf(')') + 2).split(' ');
            ticks += Number(childRight[11]) + Number(childRight[12]);
        } catch {
            /* child exited */
        }
    }
    return { ticks, hz: 100, rssMb: (rssKb * 1024) / (1024 * 1024) };
}

function percentile(sorted, fraction) {
    const rank = Math.ceil(fraction * sorted.length) - 1;
    return sorted[Math.max(0, Math.min(sorted.length - 1, rank))];
}

async function phaseSplit(project) {
    const { Effect } = await import(pathToFileURL(join(repoPath, 'apps/cli/node_modules/effect/dist/index.js')).href);
    const projectModule = await import(pathToFileURL(join(repoPath, 'packages/project/dist/index.js')).href);
    const totals = [];
    for (let index = 0; index < 4; index += 1) {
        edit(project, 100 + index);
        const timerHandle = projectModule.makeRecordingCheckPhaseTimer();
        const startedAt = performance.now();
        await Effect.runPromise(
            projectModule.nodeCheckProjectService.check({ from: project, offline: true, timer: timerHandle }),
        );
        totals.push({ ms: performance.now() - startedAt, phases: timerHandle.phases() });
    }
    const last = totals.slice(1);
    const keys = Object.keys(last[0].phases);
    const mean = {};
    for (const key of keys) {
        mean[key] = last.reduce((sum, item) => sum + item.phases[key], 0) / last.length;
    }
    return { total: last.reduce((sum, item) => sum + item.ms, 0) / last.length, phases: mean };
}
