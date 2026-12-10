#!/usr/bin/env node
// Steady-state comparison of the on-disk native gate and the resident daemon.
// Uses the scale and layer generators in bench/latency. Does not change that harness.
// Boot time is printed and is not a keep criterion.

import { spawnSync } from 'node:child_process';
import { mkdirSync, mkdtempSync, readFileSync, rmSync, statSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

import { normalizeReport } from '../../latency/normalize-report.mjs';

const HERE = dirname(fileURLToPath(import.meta.url));
const REPO = resolve(HERE, '../../..');
const GATE = join(REPO, 'native-gate/target/release/erden-gate');
const CLIENT = join(REPO, 'native-gate/client/target/release/erden-gatec');
const WARM_N = 5;

function ensureTimer() {
    const source = join(REPO, 'bench/latency/time-cmd.c');
    const binary = join(tmpdir(), 'erden-latency-time-cmd');
    let binaryTime = 0;
    try {
        binaryTime = statSync(binary).mtimeMs;
    } catch {
        binaryTime = 0;
    }
    if (binaryTime < statSync(source).mtimeMs) {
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
    const root = mkdtempSync(join(tmpdir(), 'erden-resident-'));
    const dirs = {
        root,
        home: join(root, 'home'),
        cache: join(root, 'cache'),
        config: join(root, 'config'),
        tmp: join(root, 'tmp'),
        project: join(root, 'project'),
    };
    mkdirSync(dirs.home, { recursive: true });
    mkdirSync(dirs.cache, { recursive: true });
    mkdirSync(dirs.config, { recursive: true });
    mkdirSync(dirs.tmp, { recursive: true });
    return dirs;
}

function copyTree(from, to) {
    rmSync(to, { recursive: true, force: true });
    const copy = spawnSync('cp', ['-a', from, to], { encoding: 'utf8' });
    if (copy.status !== 0) {
        throw new Error(`cp failed: ${copy.stderr}`);
    }
}

function envOf(dirs) {
    return {
        PATH: process.env.PATH ?? '/usr/bin:/bin',
        HOME: dirs.home,
        XDG_CACHE_HOME: dirs.cache,
        XDG_CONFIG_HOME: dirs.config,
        TMPDIR: dirs.tmp,
        LANG: 'C.UTF-8',
        LC_ALL: 'C.UTF-8',
        ERDEN_BENCH_RUN_DIR: dirs.root,
        ERDEN_GATE_BIN: GATE,
    };
}

function timeCommand(timer, argv, env, cwd) {
    const out = join(tmpdir(), `erden-resident-out-${process.pid}-${Math.random().toString(16).slice(2)}`);
    const err = join(tmpdir(), `erden-resident-err-${process.pid}-${Math.random().toString(16).slice(2)}`);
    const child = spawnSync(timer, [out, err, '-', '--', ...argv], { cwd, env, encoding: 'utf8' });
    let stdout = Buffer.alloc(0);
    let stderr = Buffer.alloc(0);
    try {
        stdout = readFileSync(out);
        stderr = readFileSync(err);
    } catch {
        /* helper failed first */
    }
    rmSync(out, { force: true });
    rmSync(err, { force: true });
    if (child.error !== undefined || child.status !== 0) {
        throw new Error(`timer failed (${String(child.status)}): ${child.stderr ?? ''}${child.stdout ?? ''}`);
    }
    const line = child.stdout.trim().split(/\s+/u);
    if (line.length !== 8) {
        throw new Error(`timer returned ${JSON.stringify(child.stdout)}`);
    }
    const [wallNs, userNs, sysNs, maxrssKb, treeUserNs, treeSysNs, treePeak, status] = line.map((item) => Number(item));
    const cpuNs = Math.max(userNs + sysNs, treeUserNs >= 0 && treeSysNs >= 0 ? treeUserNs + treeSysNs : -1);
    const rssBytes = Math.max(maxrssKb * 1024, treePeak);
    return {
        wallMs: wallNs / 1e6,
        cpuMs: cpuNs / 1e6,
        rssMb: rssBytes / (1024 * 1024),
        status,
        stdout,
        stderr,
    };
}

function median(values) {
    const sorted = [...values].sort((left, right) => left - right);
    return sorted[Math.floor(sorted.length / 2)];
}

function p90(values) {
    const sorted = [...values].sort((left, right) => left - right);
    const index = Math.min(sorted.length - 1, Math.ceil(sorted.length * 0.9) - 1);
    return sorted[Math.max(0, index)];
}

function fmt(value) {
    return value.toFixed(3);
}

function generate(script, dir) {
    const child = spawnSync(process.execPath, [join(REPO, 'bench/latency', script), dir], { encoding: 'utf8' });
    if (child.status !== 0) {
        throw new Error(`${script} failed: ${child.stderr}${child.stdout}`);
    }
}

function replaceOnce(path, from, to) {
    const text = readFileSync(path, 'utf8');
    const index = text.indexOf(from);
    if (index < 0) {
        throw new Error(`missing ${JSON.stringify(from)} in ${path}`);
    }
    writeFileSync(path, text.slice(0, index) + to + text.slice(index + from.length));
}

function sameGraph(left, right) {
    if (left.stdout.length === 0 || right.stdout.length === 0) {
        return false;
    }
    try {
        return (
            left.status === right.status &&
            left.stderr.equals(right.stderr) &&
            normalizeReport(left.stdout) === normalizeReport(right.stdout)
        );
    } catch {
        return false;
    }
}

function freshDisk(timer, project) {
    const dirs = scratch();
    copyTree(project, dirs.project);
    const sample = timeCommand(timer, [GATE, 'check', dirs.project, '--offline', '--json'], envOf(dirs), REPO);
    rmSync(dirs.root, { recursive: true, force: true });
    return sample;
}

function checkProject(timer, command, dirs) {
    return timeCommand(timer, [...command, 'check', dirs.project, '--offline', '--json'], envOf(dirs), REPO);
}

function series(timer, label, command, dirs, edits) {
    const rows = [];
    const mismatches = [];
    const seed = checkProject(timer, command, dirs);
    if (seed.status !== 0 && seed.status !== 1) {
        mismatches.push(`${label} seed exited ${String(seed.status)} ${seed.stderr.toString('utf8').slice(0, 300)}`);
    }
    const unchanged = [];
    for (let index = 0; index < WARM_N; index += 1) {
        unchanged.push(checkProject(timer, command, dirs));
    }
    rows.push({
        fixture: label,
        tier: 'tier1_unchanged',
        wall: median(unchanged.map((sample) => sample.wallMs)),
        p90: p90(unchanged.map((sample) => sample.wallMs)),
        cpu: median(unchanged.map((sample) => sample.cpuMs)),
        rss: median(unchanged.map((sample) => sample.rssMb)),
    });
    for (const sample of unchanged) {
        if (sample.status === 3) {
            mismatches.push(`${label} tier1 exit 3`);
        }
    }
    for (const edit of edits) {
        const path = edit.file(dirs.project);
        const before = readFileSync(path, 'utf8');
        const walls = [];
        const cpus = [];
        const rss = [];
        for (let index = 0; index < WARM_N; index += 1) {
            if (index > 0) {
                writeFileSync(path, before);
                checkProject(timer, command, dirs);
            }
            edit.apply(dirs.project);
            const sample = checkProject(timer, command, dirs);
            const full = freshDisk(timer, dirs.project);
            if (sample.status === 3) {
                mismatches.push(`${label} ${edit.name} exit 3 ${sample.stderr.toString('utf8').slice(0, 200)}`);
                continue;
            }
            if (!sameGraph(sample, full)) {
                mismatches.push(`${label} ${edit.name}#${String(index)} incremental is not a full recompute`);
            }
            walls.push(sample.wallMs);
            cpus.push(sample.cpuMs);
            rss.push(sample.rssMb);
        }
        writeFileSync(path, before);
        checkProject(timer, command, dirs);
        rows.push({
            fixture: label,
            tier: edit.name,
            wall: walls.length === 0 ? Number.NaN : median(walls),
            p90: walls.length === 0 ? Number.NaN : p90(walls),
            cpu: cpus.length === 0 ? Number.NaN : median(cpus),
            rss: rss.length === 0 ? Number.NaN : median(rss),
        });
    }
    return { rows, mismatches, seedMs: seed.wallMs };
}

function daemonRss(dirs) {
    try {
        const pid = readFileSync(join(dirs.root, 'resident.pid'), 'utf8').trim();
        const status = readFileSync(`/proc/${pid}/status`, 'utf8');
        const rss = Number(status.match(/^VmRSS:\s+(\d+)/m)?.[1] ?? 0) / 1024;
        const hwm = Number(status.match(/^VmHWM:\s+(\d+)/m)?.[1] ?? 0) / 1024;
        return { rss, hwm };
    } catch {
        return { rss: 0, hwm: 0 };
    }
}

function scaleEdits() {
    return [
        {
            name: 'tier2_comment',
            file(project) {
                return join(project, 'ontology/part-00.ttl');
            },
            apply(project) {
                const path = join(project, 'ontology/part-00.ttl');
                writeFileSync(path, `${readFileSync(path, 'utf8')}\n# comment\n`);
            },
        },
        {
            name: 'tier3_literal',
            file(project) {
                return join(project, 'ontology/part-00.ttl');
            },
            apply(project) {
                replaceOnce(join(project, 'ontology/part-00.ttl'), '"item-0"', '"item-0b"');
            },
        },
        {
            name: 'tier3_hierarchy',
            file(project) {
                return join(project, 'ontology/part-00.ttl');
            },
            apply(project) {
                replaceOnce(
                    join(project, 'ontology/part-00.ttl'),
                    'g:C0000 a owl:Class ;\n    rdfs:subClassOf g:Entity .',
                    'g:C0000 a owl:Class ;\n    rdfs:subClassOf g:Item .',
                );
            },
        },
    ];
}

function layerEdits() {
    return [
        {
            name: 'tier2_vendor_comment',
            file(project) {
                return join(project, 'vendor/part-00.ttl');
            },
            apply(project) {
                const path = join(project, 'vendor/part-00.ttl');
                writeFileSync(path, `${readFileSync(path, 'utf8')}\n# comment\n`);
            },
        },
        {
            name: 'tier3_vendor_parent',
            file(project) {
                return join(project, 'vendor/part-00.ttl');
            },
            apply(project) {
                replaceOnce(
                    join(project, 'vendor/part-00.ttl'),
                    'g:V0000 a owl:Class ;\n    rdfs:subClassOf g:Standard .',
                    'g:V0000 a owl:Class ;\n    rdfs:subClassOf g:Marker .',
                );
            },
        },
        {
            name: 'tier3_domain_parent',
            file(project) {
                return join(project, 'domain/part-00.ttl');
            },
            apply(project) {
                replaceOnce(
                    join(project, 'domain/part-00.ttl'),
                    'g:D0001 a owl:Class ;\n    rdfs:subClassOf g:V0001 .',
                    'g:D0001 a owl:Class ;\n    rdfs:subClassOf g:V0002 .',
                );
            },
        },
        {
            name: 'tier3_app_label',
            file(project) {
                return join(project, 'ontology/app.ttl');
            },
            apply(project) {
                replaceOnce(join(project, 'ontology/app.ttl'), '"item-0"', '"item-0b"');
            },
        },
    ];
}

function runMode(timer, label, command, setup, edits, holdDaemon) {
    process.stderr.write(`start ${label}\n`);
    const dirs = scratch();
    setup(dirs.project);
    let boot = 0;
    if (holdDaemon) {
        const started = timeCommand(timer, [CLIENT, '--daemon-start'], envOf(dirs), REPO);
        boot = started.wallMs;
        if (started.status !== 0) {
            throw new Error(`${label} daemon start exited ${String(started.status)}`);
        }
    }
    const result = series(timer, label, command, dirs, edits);
    const memory = holdDaemon ? daemonRss(dirs) : { rss: 0, hwm: 0 };
    if (holdDaemon) {
        timeCommand(timer, [CLIENT, '--daemon-stop'], envOf(dirs), REPO);
    }
    rmSync(dirs.root, { recursive: true, force: true });
    return { ...result, boot, daemonRssMb: memory.rss, daemonHwmMb: memory.hwm };
}

function main() {
    const timer = ensureTimer();
    const scaleRoot = scratch();
    generate('generate-scale.mjs', scaleRoot.project);
    const diskScale = runMode(
        timer,
        'scale_disk',
        [GATE],
        (project) => {
            copyTree(scaleRoot.project, project);
        },
        scaleEdits(),
        false,
    );
    const residentScale = runMode(
        timer,
        'scale_resident',
        [CLIENT],
        (project) => {
            copyTree(scaleRoot.project, project);
        },
        scaleEdits(),
        true,
    );
    rmSync(scaleRoot.root, { recursive: true, force: true });

    const diskLayers = runMode(
        timer,
        'layers_disk',
        [GATE],
        (project) => generate('generate-layers.mjs', project),
        layerEdits(),
        false,
    );
    const residentLayers = runMode(
        timer,
        'layers_resident',
        [CLIENT],
        (project) => generate('generate-layers.mjs', project),
        layerEdits(),
        true,
    );

    const mismatches = [
        ...diskScale.mismatches,
        ...residentScale.mismatches,
        ...diskLayers.mismatches,
        ...residentLayers.mismatches,
    ];
    const rows = [...diskScale.rows, ...residentScale.rows, ...diskLayers.rows, ...residentLayers.rows];
    process.stdout.write(
        [
            'fixture\ttier\twall_p50_ms\twall_p90_ms\tcpu_p50_ms\trss_p50_mb',
            ...rows.map((row) =>
                [row.fixture, row.tier, fmt(row.wall), fmt(row.p90), fmt(row.cpu), fmt(row.rss)].join('\t'),
            ),
            `boot_scale_ms\t${fmt(residentScale.boot)}\tdaemon_rss_mb\t${fmt(residentScale.daemonRssMb)}\tdaemon_hwm_mb\t${fmt(residentScale.daemonHwmMb)}`,
            `boot_layers_ms\t${fmt(residentLayers.boot)}\tdaemon_rss_mb\t${fmt(residentLayers.daemonRssMb)}\tdaemon_hwm_mb\t${fmt(residentLayers.daemonHwmMb)}`,
            `seed_scale_disk_ms\t${fmt(diskScale.seedMs)}\tseed_scale_resident_ms\t${fmt(residentScale.seedMs)}`,
            `seed_layers_disk_ms\t${fmt(diskLayers.seedMs)}\tseed_layers_resident_ms\t${fmt(residentLayers.seedMs)}`,
            `mismatches\t${mismatches.length === 0 ? 'none' : mismatches.join(' | ')}`,
            '',
        ].join('\n'),
    );
    if (mismatches.length > 0) {
        process.exitCode = 1;
    }
}

main();
