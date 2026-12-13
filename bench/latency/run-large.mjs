#!/usr/bin/env node
// Large-fixture timings for the native gate. The small pass/fail harness stays in run.mjs.
// Each series is labeled. Normalized-graph equality is checked once per edit; the repeated
// samples are the incremental path only.

import { spawnSync } from 'node:child_process';
import { mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, statSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

import { isolateProcessHome } from '../../scripts/lib/isolated-home.mjs';

import { normalizeReport } from './normalize-report.mjs';

// Run with an environment built from scratch and a temporary home (scripts/lib/isolated-home.mjs), so that neither
// this script nor the CLI it runs touches this user's Erden store, caches or settings.
isolateProcessHome();

const HERE = dirname(fileURLToPath(import.meta.url));
const REPO = resolve(HERE, '../..');
const GATE = join(REPO, 'native-gate/target/release/erden-gate');
const WARM_N = 10;

function ensureTimer() {
    const source = join(HERE, 'time-cmd.c');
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
    const root = mkdtempSync(join(tmpdir(), 'erden-large-'));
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

function envOf(dirs, extra) {
    return {
        ...process.env,
        HOME: dirs.home,
        XDG_CACHE_HOME: dirs.cache,
        XDG_CONFIG_HOME: dirs.config,
        TMPDIR: dirs.tmp,
        ...extra,
    };
}

function timeCommand(timer, argv, env, cwd) {
    const out = join(tmpdir(), `erden-large-out-${process.pid}-${Math.random().toString(16).slice(2)}`);
    const err = join(tmpdir(), `erden-large-err-${process.pid}-${Math.random().toString(16).slice(2)}`);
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

function fmt(value) {
    return value.toFixed(3);
}

function generate(script, args) {
    const child = spawnSync(process.execPath, [join(HERE, script), ...args], { encoding: 'utf8' });
    if (child.status !== 0) {
        throw new Error(`${script} failed: ${child.stderr}${child.stdout}`);
    }
    return JSON.parse(child.stdout);
}

function check(timer, dirs, extra) {
    return timeCommand(timer, [GATE, 'check', dirs.project, '--offline', '--json'], envOf(dirs, extra), REPO);
}

function freshCheck(timer, project, extra) {
    const dirs = scratch();
    const copy = spawnSync('cp', ['-a', project, dirs.project]);
    if (copy.status !== 0) {
        throw new Error('cp failed');
    }
    const sample = check(timer, dirs, extra);
    rmSync(dirs.root, { recursive: true, force: true });
    return sample;
}

function provDir(dirs) {
    return join(dirs.cache, 'erden-native-gate/v1/prov');
}

function latestTrace(dirs) {
    const dir = provDir(dirs);
    let newest = '';
    let stamp = 0;
    let names = [];
    try {
        names = readdirSync(dir);
    } catch {
        return '';
    }
    for (const name of names) {
        if (!name.endsWith('.trace')) {
            continue;
        }
        const path = join(dir, name);
        const time = statSync(path).mtimeMs;
        if (time >= stamp) {
            stamp = time;
            newest = readFileSync(path, 'utf8').trim();
        }
    }
    return newest;
}

function stateBytes(dirs) {
    const dir = provDir(dirs);
    let total = 0;
    let names = [];
    try {
        names = readdirSync(dir);
    } catch {
        return 0;
    }
    for (const name of names) {
        if (name.endsWith('.trace') || name.endsWith('.tmp')) {
            continue;
        }
        total += statSync(join(dir, name)).size;
    }
    return total;
}

function sameGraph(left, right) {
    return (
        left.status === right.status &&
        left.stderr.equals(right.stderr) &&
        normalizeReport(left.stdout) === normalizeReport(right.stdout)
    );
}

function graphHash(stdout) {
    const text = stdout.toString('utf8');
    const match = /"graphHash":"([^"]+)"/.exec(text);
    return match === null ? '' : match[1];
}

function outcome(stdout) {
    const match = /"outcome":"([^"]+)"/.exec(stdout.toString('utf8'));
    return match === null ? '' : match[1];
}

function repeat(timer, dirs, extra, edit) {
    const walls = [];
    const cpus = [];
    const rss = [];
    let last = null;
    for (let index = 0; index < WARM_N; index += 1) {
        if (edit !== undefined) {
            edit();
        }
        last = check(timer, dirs, extra);
        walls.push(last.wallMs);
        cpus.push(last.cpuMs);
        rss.push(last.rssMb);
    }
    return {
        wall: median(walls),
        cpu: median(cpus),
        rss: median(rss),
        sample: last,
        trace: latestTrace(dirs),
    };
}

function replaceOnce(path, from, to) {
    const text = readFileSync(path, 'utf8');
    const index = text.indexOf(from);
    if (index < 0) {
        throw new Error(`missing ${JSON.stringify(from)} in ${path}`);
    }
    writeFileSync(path, text.slice(0, index) + to + text.slice(index + from.length));
}

function main() {
    const timer = ensureTimer();
    const mismatches = [];
    const lines = [];

    const scaleDir = scratch();
    generate('generate-scale.mjs', [scaleDir.project]);
    const scaleEdits = [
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
    // series() generates again. Use the prepared project by copying.
    function setupScale(project) {
        mkdirSync(project, { recursive: true });
        const copy = spawnSync('cp', ['-a', `${scaleDir.project}/.`, project]);
        if (copy.status !== 0) {
            throw new Error(`cp scale failed: ${copy.stderr}`);
        }
    }
    const scale = measure(timer, 'scale', setupScale, scaleEdits, {});
    lines.push(...scale.rows);
    mismatches.push(...scale.mismatches);

    function setupLayers(project) {
        generate('generate-layers.mjs', [project]);
    }
    const layerEdits = [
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
    const layers = measure(timer, 'layers', setupLayers, layerEdits, {});
    lines.push(...layers.rows);
    mismatches.push(...layers.mismatches);

    const formats = measureFormats(timer);
    lines.push(...formats.rows);
    mismatches.push(...formats.mismatches);

    const binary = measure(timer, 'scale_bin', setupScale, scaleEdits, { ERDEN_GATE_STATE: 'bin' });
    lines.push(...binary.rows);
    mismatches.push(...binary.mismatches);
    const jsonCold = coldReport(timer, setupScale, {});
    const binCold = coldReport(timer, setupScale, { ERDEN_GATE_STATE: 'bin' });
    lines.push(`state_equal=${jsonCold === binCold}`);
    if (jsonCold !== binCold) {
        mismatches.push('binary state cold report is not the JSON-state cold report');
    }

    const proto = spawnSync(GATE, ['proto-bench', scaleDir.project], { encoding: 'utf8' });
    if (proto.status !== 0) {
        mismatches.push(`proto-bench exit ${String(proto.status)}: ${proto.stderr}`);
    }
    lines.push(`proto ${proto.stdout.trim()}`);
    rmSync(scaleDir.root, { recursive: true, force: true });

    process.stdout.write(`${lines.join('\n')}\n`);
    if (mismatches.length > 0) {
        process.stdout.write(`mismatches: ${mismatches.join(' | ')}\n`);
        process.exitCode = 1;
    } else {
        process.stdout.write('correct: true\n');
    }
}

function coldReport(timer, setup, extra) {
    const dirs = scratch();
    setup(dirs.project);
    const sample = check(timer, dirs, extra);
    const report = `${String(sample.status)}\n${normalizeReport(sample.stdout)}`;
    rmSync(dirs.root, { recursive: true, force: true });
    return report;
}

function measure(timer, label, setup, edits, extra) {
    const dirs = scratch();
    setup(dirs.project);
    const cold = check(timer, dirs, extra);
    const coldTrace = latestTrace(dirs);
    const warm = repeat(timer, dirs, extra);
    const rows = [];
    const mismatches = [];
    rows.push(
        `${label} cold_ms=${fmt(cold.wallMs)} cpu_ms=${fmt(cold.cpuMs)} rss_mb=${fmt(cold.rssMb)} outcome=${outcome(cold.stdout)} trace=${coldTrace}`,
    );
    if (cold.status === 3 || cold.status === 2) {
        mismatches.push(`${label} cold exit ${String(cold.status)}: ${cold.stderr.toString('utf8').slice(0, 400)}`);
    }
    rows.push(
        `${label} tier1_p50_ms=${fmt(warm.wall)} cpu_ms=${fmt(warm.cpu)} rss_mb=${fmt(warm.rss)} state_bytes=${String(stateBytes(dirs))} trace=${warm.trace}`,
    );
    for (const edit of edits) {
        const path = edit.file(dirs.project);
        const before = readFileSync(path, 'utf8');
        const walls = [];
        const cpus = [];
        const rss = [];
        let trace = '';
        for (let index = 0; index < WARM_N; index += 1) {
            if (index > 0) {
                writeFileSync(path, before);
                check(timer, dirs, extra);
            }
            edit.apply(dirs.project);
            const sample = check(timer, dirs, extra);
            if (index === 0) {
                const full = freshCheck(timer, dirs.project, extra);
                if (!sameGraph(sample, full)) {
                    mismatches.push(
                        `${label} ${edit.name}: incremental graph is not the full recompute (status ${String(sample.status)}/${String(full.status)}, hash ${graphHash(sample.stdout)} vs ${graphHash(full.stdout)})`,
                    );
                }
            }
            walls.push(sample.wallMs);
            cpus.push(sample.cpuMs);
            rss.push(sample.rssMb);
            trace = latestTrace(dirs);
        }
        writeFileSync(path, before);
        check(timer, dirs, extra);
        rows.push(
            `${label} ${edit.name} p50_ms=${fmt(median(walls))} cpu_ms=${fmt(median(cpus))} rss_mb=${fmt(median(rss))} trace=${trace}`,
        );
    }
    rmSync(dirs.root, { recursive: true, force: true });
    return { rows, mismatches };
}

function measureFormats(timer) {
    const rows = [];
    const mismatches = [];
    for (const format of ['ttl', 'rdf']) {
        function setup(project) {
            generate('generate-rdfxml.mjs', [project, format]);
        }
        const sourceName = format === 'ttl' ? 'ontology/part-00.ttl' : 'ontology/part-00.rdf';
        const edits = [
            {
                name: 'tier2_comment',
                file(project) {
                    return join(project, sourceName);
                },
                apply(project) {
                    const path = join(project, sourceName);
                    const text = readFileSync(path, 'utf8');
                    if (format === 'ttl') {
                        writeFileSync(path, `${text}\n# comment\n`);
                    } else {
                        writeFileSync(path, text.replace('<rdf:RDF ', '<!-- xml-comment -->\n<rdf:RDF '));
                    }
                },
            },
            {
                name: 'tier2_reorder',
                file(project) {
                    return join(project, sourceName);
                },
                apply(project) {
                    const path = join(project, sourceName);
                    if (format === 'rdf') {
                        replaceOnce(
                            path,
                            'rdf:about="https://example.invalid/erden/latency-gate/rdfxml#n0000" g:label="item-0"',
                            'g:label="item-0" rdf:about="https://example.invalid/erden/latency-gate/rdfxml#n0000"',
                        );
                    } else {
                        const text = readFileSync(path, 'utf8');
                        writeFileSync(path, text.replace('    ', '  '));
                    }
                },
            },
            {
                name: 'tier3_literal',
                file(project) {
                    return join(project, sourceName);
                },
                apply(project) {
                    replaceOnce(join(project, sourceName), '"item-0"', '"item-0b"');
                },
            },
        ];
        const result = measure(timer, format, setup, edits, {});
        rows.push(...result.rows);
        mismatches.push(...result.mismatches);
    }
    const ttlDir = scratch();
    const rdfDir = scratch();
    generate('generate-rdfxml.mjs', [ttlDir.project, 'ttl']);
    generate('generate-rdfxml.mjs', [rdfDir.project, 'rdf']);
    const ttl = check(timer, ttlDir, {});
    const rdf = check(timer, rdfDir, {});
    const ttlHash = graphHash(ttl.stdout);
    const rdfHash = graphHash(rdf.stdout);
    rows.push(
        `formats graphHash_ttl=${ttlHash} graphHash_rdf=${rdfHash} equal=${ttlHash === rdfHash && ttlHash !== ''}`,
    );
    if (ttlHash === '' || ttlHash !== rdfHash) {
        mismatches.push(`Turtle and RDF/XML graph hashes differ (${ttlHash} vs ${rdfHash})`);
    }
    if (outcome(ttl.stdout) !== outcome(rdf.stdout)) {
        mismatches.push(`Turtle outcome ${outcome(ttl.stdout)} vs RDF/XML ${outcome(rdf.stdout)}`);
    }
    rmSync(ttlDir.root, { recursive: true, force: true });
    rmSync(rdfDir.root, { recursive: true, force: true });
    return { rows, mismatches };
}

try {
    main();
} catch (error) {
    process.stderr.write(`${error instanceof Error ? error.stack : String(error)}\n`);
    process.exitCode = 1;
}
