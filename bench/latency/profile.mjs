#!/usr/bin/env node
// One-shot profile of the baseline gate. Not part of the score. Prints phase timings from the
// library timer (in-process, source build) and, when strace is installed, a SEA syscall sketch.
// Set ERDEN_BENCH_COMMAND to the SEA (or other artifact) for the strace section.

import { spawnSync } from 'node:child_process';
import { mkdirSync, mkdtempSync, readFileSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { pathToFileURL } from 'node:url';

import { isolateProcessHome } from '../../scripts/lib/isolated-home.mjs';

// Run with an environment built from scratch and a temporary home (scripts/lib/isolated-home.mjs), so that neither
// this script nor the CLI it runs touches this user's Erden store, caches or settings.
isolateProcessHome();

const here = dirname(fileURLToPath(import.meta.url));
const pass = join(here, 'fixtures', 'pass');

function scratchEnv() {
    const root = mkdtempSync(join(tmpdir(), 'erden-profile-'));
    const home = join(root, 'home');
    const cache = join(root, 'cache');
    const config = join(root, 'config');
    const tmp = join(root, 'tmp');
    for (const path of [home, cache, config, tmp]) {
        mkdirSync(path, { recursive: true });
    }
    return {
        root,
        env: {
            PATH: process.env.PATH ?? '/usr/bin:/bin',
            HOME: home,
            XDG_CACHE_HOME: cache,
            XDG_CONFIG_HOME: config,
            TMPDIR: tmp,
            DO_NOT_TRACK: '1',
            ERDEN_NO_UPDATE_NOTIFIER: '1',
        },
    };
}

async function phases() {
    const project = resolve(here, '../../packages/project/dist/index.js');
    const mod = await import(pathToFileURL(project).href);
    const { Effect } = await import(
        pathToFileURL(resolve(here, '../../packages/project/node_modules/effect/dist/index.js')).href
    );
    const timer = mod.makeRecordingCheckPhaseTimer();
    const { root, env } = scratchEnv();
    const saved = ['HOME', 'XDG_CACHE_HOME', 'XDG_CONFIG_HOME', 'TMPDIR', 'DO_NOT_TRACK', 'ERDEN_NO_UPDATE_NOTIFIER'];
    const previous = Object.fromEntries(saved.map((key) => [key, process.env[key]]));
    Object.assign(process.env, env);
    try {
        const report = await Effect.runPromise(mod.nodeCheckProjectService.check({ from: pass, offline: true, timer }));
        const rows = timer.phases();
        const total = Object.values(rows).reduce((sum, value) => sum + value, 0);
        process.stdout.write(`in_process_outcome: ${report.outcome}\n`);
        process.stdout.write(`in_process_total_ms: ${total.toFixed(3)}\n`);
        for (const [name, ms] of Object.entries(rows)) {
            process.stdout.write(`phase_${name}_ms: ${ms.toFixed(3)}\n`);
        }
    } finally {
        for (const key of saved) {
            if (previous[key] === undefined) {
                delete process.env[key];
            } else {
                process.env[key] = previous[key];
            }
        }
        rmSync(root, { recursive: true, force: true });
    }
}

function straceSketch() {
    const command = process.env.ERDEN_BENCH_COMMAND;
    if (command === undefined || command.trim() === '') {
        process.stdout.write('strace: skipped, ERDEN_BENCH_COMMAND unset\n');
        return;
    }
    const trace = join(tmpdir(), `erden-strace-${process.pid}.txt`);
    const { root, env } = scratchEnv();
    const argv = command.trim().split(/\s+/u);
    const child = spawnSync('strace', ['-f', '-tt', '-T', '-o', trace, ...argv, 'check', pass, '--offline', '--json'], {
        env,
        encoding: 'utf8',
    });
    process.stdout.write(`strace_exit: ${String(child.status)}\n`);
    if (child.status === null) {
        process.stdout.write(`strace_error: ${child.error?.message ?? 'unavailable'}\n`);
        rmSync(root, { recursive: true, force: true });
        return;
    }
    const text = readFileSync(trace, 'utf8');
    const interesting = /(\/erden-reasoner|\/erden-shacl|node_bg\.wasm|oxigraph.*\.wasm|\.wasm)/u;
    let wasmReads = 0;
    let engineReads = 0;
    const execs = [];
    for (const line of text.split('\n')) {
        if (line.includes('execve(') && (line.includes('erden-reasoner') || line.includes('erden-shacl'))) {
            execs.push(line.slice(0, 240));
        }
        const read = line.match(/read\([^)]*\)\s*=\s*(\d+)/u);
        if (read !== null && interesting.test(line)) {
            const bytes = Number(read[1]);
            if (line.includes('.wasm')) {
                wasmReads += bytes;
            }
            if (line.includes('erden-reasoner') || line.includes('erden-shacl')) {
                engineReads += bytes;
            }
        }
    }
    process.stdout.write(`strace_engine_execs: ${String(execs.length)}\n`);
    for (const line of execs) {
        process.stdout.write(`exec: ${line}\n`);
    }
    process.stdout.write(`strace_wasm_read_bytes: ${String(wasmReads)}\n`);
    process.stdout.write(`strace_engine_path_read_bytes: ${String(engineReads)}\n`);
    rmSync(trace, { force: true });
    rmSync(root, { recursive: true, force: true });
}

await phases();
straceSketch();
