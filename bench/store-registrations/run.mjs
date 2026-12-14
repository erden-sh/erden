#!/usr/bin/env node
// Install time beside other projects' registrations. A project's install reads only the registrations that can be
// its own (docs/store-registrations.md), so its time should not grow with the number of unrelated projects in the
// store. This seeds a fresh store with 0 and then 2,000 registrations of other projects (`--unrelated 0,2000`),
// installs one empty project in each, and prints the wall time of the first install (it reads each seeded registration
// once, as a store an earlier release wrote needs), then the median of a repeat install (the lock is unchanged: a
// registration hit) and of an install after a manifest edit (a new registration generation).
//
// Build first: `pnpm run build:runtime`. Then, from the repository root: `node bench/store-registrations/run.mjs`.

import { spawnSync } from 'node:child_process';
import { appendFileSync, chmodSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const HERE = dirname(fileURLToPath(import.meta.url));
const REPO = resolve(HERE, '../..');
const CLI = join(REPO, 'apps', 'cli', 'dist', 'bin.js');
const RUNS = 10;
const PATH_STYLE = process.platform === 'win32' ? 'win32' : 'posix';

function option(name, fallback) {
    const index = process.argv.indexOf(name);
    return index === -1 ? fallback : process.argv[index + 1];
}

const counts = option('--unrelated', '0,2000')
    .split(',')
    .map((value) => Number.parseInt(value, 10));
const runs = Number.parseInt(option('--runs', String(RUNS)), 10);

const { parseLockfile } = await import(join(REPO, 'packages', 'contracts', 'dist', 'index.js'));
const {
    buildStoreProjectReferenceMarker,
    encodeStoreProjectReferenceMarker,
    registrationIdFor,
    storeProjectReferenceGenerationSha256,
} = await import(join(REPO, 'packages', 'project', 'dist', 'index.js'));

function median(values) {
    const sorted = [...values].sort((left, right) => left - right);
    const middle = Math.floor(sorted.length / 2);
    return sorted.length % 2 === 1 ? sorted[middle] : (sorted[middle - 1] + sorted[middle]) / 2;
}

function erden(environment, cwd, arguments_) {
    const started = process.hrtime.bigint();
    const result = spawnSync(process.execPath, [CLI, ...arguments_], { cwd, env: environment, encoding: 'utf8' });
    const elapsed = Number(process.hrtime.bigint() - started) / 1e6;
    if (result.status !== 0) {
        throw new Error(`erden ${arguments_.join(' ')} exited ${String(result.status)}: ${result.stderr}`);
    }
    return elapsed;
}

function seed(storeRoot, base, lock, count) {
    const registrations = join(storeRoot, 'registrations');
    mkdirSync(registrations, { recursive: true, mode: 0o700 });
    for (let index = 0; index < count; index += 1) {
        const projectRoot = join(base, 'unrelated', String(index));
        const manifestPath = join(projectRoot, 'erden.config.json');
        const marker = buildStoreProjectReferenceMarker({
            registrationId: registrationIdFor(PATH_STYLE, manifestPath),
            pathStyle: PATH_STYLE,
            previous: null,
            projectRoot,
            manifestPath,
            project: lock.root,
            manifestSha256: 'e'.repeat(64),
            lock,
        });
        const path = join(
            registrations,
            `${marker.registrationId}.${storeProjectReferenceGenerationSha256(marker)}.json`,
        );
        writeFileSync(path, encodeStoreProjectReferenceMarker(marker), { mode: 0o444 });
        chmodSync(path, 0o444);
    }
}

function measure(count) {
    const base = mkdtempSync(join(tmpdir(), 'erden-bench-store-'));
    try {
        const home = join(base, 'home');
        mkdirSync(home);
        const environment = {
            PATH: process.env.PATH ?? '',
            HOME: home,
            XDG_CONFIG_HOME: join(home, '.config'),
            XDG_CACHE_HOME: join(home, '.cache'),
            XDG_DATA_HOME: join(home, '.local', 'share'),
            XDG_STATE_HOME: join(home, '.local', 'state'),
            TMPDIR: join(base, 'tmp'),
            DO_NOT_TRACK: '1',
            ERDEN_NO_UPDATE_NOTIFIER: '1',
        };
        mkdirSync(environment.TMPDIR);
        erden(environment, base, ['init', 'project', '--json']);
        const projectRoot = join(base, 'project');
        const lock = parseLockfile(readFileSync(join(projectRoot, 'erden.lock')));
        seed(join(environment.XDG_DATA_HOME, 'erden', 'store', 'v1'), base, lock, count);
        const install = ['install', projectRoot, '--offline', '--json'];
        // The first install after seeding is the cold one: it learns the roots of registrations it has not seen.
        const cold = erden(environment, base, install);
        const hit = [];
        const registered = [];
        for (let run = 0; run < runs; run += 1) {
            hit.push(erden(environment, base, install));
            appendFileSync(join(projectRoot, 'erden.config.json'), '\n');
            registered.push(erden(environment, base, install));
        }
        return { count, cold, hit: median(hit), registered: median(registered) };
    } finally {
        rmSync(base, { recursive: true, force: true });
    }
}

process.stdout.write('unrelated_registrations\tfirst_install_ms\tinstall_hit_p50_ms\tinstall_registered_p50_ms\n');
for (const count of counts) {
    const result = measure(count);
    process.stdout.write(
        `${String(result.count)}\t${result.cold.toFixed(1)}\t${result.hit.toFixed(1)}\t${result.registered.toFixed(1)}\n`,
    );
}
