// The distribution test of the release archive layout: builds this checkout's committed HEAD into the archive tree
// once (release/build-cli-archive.mjs --tree: the Node.js single executable at lib/erden-node with the native front at
// bin/erden on Unix, or at bin\erden.exe on Windows, bin/den, the sidecar lib/), which runs den help, doctor, init,
// check and pack from it, then checks what the archive must do besides:
// - `--version` prints the CLI's version, and Node.js's own options are the CLI's arguments, not Node's;
// - the background job mode (sea.ts) runs and exits quietly, so telemetry and update checks work from the archive;
// - each command runs in its session (docs/telemetry.md): a --json run before the telemetry notice prints no notice and
//   keeps nothing, and so does a first run off a terminal; on a terminal (Unix, through script(1)) the first run
//   without --json prints it and keeps the setting, sending nothing (the notice's run never does), and with
//   DO_NOT_TRACK a run leaves no trace. On Unix this holds both for a command the
//   front answers and for one the single executable answers, which proves that each counts the tree as a release;
// - the bundled CLI reads nothing from outside the tree: the workspace is not on any path it reports, and the front
//   runs its own single executable even from inside this checkout;
// - on Unix, bin/erden is the front (no single-executable fuse) and lib/erden-node the single executable;
// - on linux x64 (glibc), the single executable runs the front as its native gate (native-cli/src/gate_launch.rs): a
//   `check-native` the front hands off (a reasoner limit set, here to its default) answers from the gate, with the
//   report the front gives itself.
//
// The engines are the pinned ones this workspace holds (shacl/<platform>/bin or ERDEN_TEST_SHACL_BIN, and
// reasoner/<platform>/bin, else ERDEN_REASONER_BIN), and Node.js is the one running this script, which must be the pinned version (CI's setup-node
// is), or ERDEN_TEST_NODE. The front is ERDEN_TEST_FRONT with its build record ERDEN_TEST_FRONT_RECORD, or one build
// of HEAD (release/build-front.mjs --once, in the pinned builder image), kept in ERDEN_FRONT_CACHE when that is set.
//
// Usage: node scripts/test-cli-archive.mjs
// First, before anything else loads: an environment built from scratch and a temporary home, so that neither this
// script nor what it runs touches this user's Erden store, caches or settings (scripts/lib/isolate-first.mjs).
import './lib/isolate-first.mjs';
import { spawn, spawnSync } from 'node:child_process';
import {
    cpSync,
    existsSync,
    mkdirSync,
    mkdtempSync,
    readdirSync,
    readFileSync,
    realpathSync,
    rmSync,
    writeFileSync,
} from 'node:fs';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { pathToFileURL } from 'node:url';

import { stateDirectory } from '../apps/cli/dist/installation.js';
import { BACKGROUND_JOB_ARGUMENT } from '../apps/cli/dist/session.js';
import { TELEMETRY_NOTICE, inCi } from '../apps/cli/dist/telemetry.js';
import { noticeSetOf } from '../native-cli/qualification/generate-notices.mjs';
import { portedNoticeProblems } from '../native-cli/qualification/ported.mjs';
import { frontTargetOf, testFront } from '../release/build-front.mjs';
import { RELEASE_PLATFORMS, hostPlatform } from '../release/lib/platforms.mjs';
import { SEA_FUSE } from '../release/lib/sea.mjs';

import { reasonerUnpinned, stalePinsAdvice } from './lib/engine-pins.mjs';

const root = resolve(import.meta.dirname, '..');
const windows = process.platform === 'win32';
const platformName = hostPlatform();
if (platformName === undefined) {
    throw new Error(`No release platform for ${process.platform} ${process.arch}`);
}
const directory = {
    'linux-x64': 'linux-x64-gnu',
    'linux-arm64': 'linux-arm64-gnu',
    'linux-x64-musl': 'linux-x64-musl',
    'linux-arm64-musl': 'linux-arm64-musl',
    'darwin-arm64': 'darwin-arm64',
    'win32-x64': 'win32-x64-msvc',
}[platformName];
const exe = windows ? '.exe' : '';
const shacl = process.env.ERDEN_TEST_SHACL_BIN || join(root, 'shacl', directory, 'bin', `erden-shacl${exe}`);
// The platform package's binary first: where the runner's own build differs from the pin (Windows, macOS), CI installs
// the minted one there, while ERDEN_REASONER_BIN names the runner's build.
if (reasonerUnpinned(root)) {
    // The archive takes the pinned engines; the mint's pin commit runs this in full, and CI refuses to merge before it.
    console.log('test:cli:archive skipped: the reasoner is unpinned (pnpm engine:unpin); the pin commit runs it.');
    process.exit(0);
}
const installedReasoner = join(root, 'reasoner', directory, 'bin', `erden-reasoner${exe}`);
const reasoner = existsSync(installedReasoner)
    ? installedReasoner
    : process.env.ERDEN_REASONER_BIN || installedReasoner;
for (const binary of [shacl, reasoner]) {
    if (!existsSync(binary)) {
        throw new Error(
            `${binary} is missing: build the pinned engines first (pnpm run reasoner:build:linux, pnpm run build:shacl). If that refused because the engine sources changed, the pins are stale.\n${stalePinsAdvice()}`,
        );
    }
}
const node = process.env.ERDEN_TEST_NODE || process.execPath;

function run(command, args, options = {}) {
    const child = spawnSync(command, args, { encoding: 'utf8', maxBuffer: 1 << 26, ...options });
    if (child.status !== 0) {
        throw new Error(
            `${command} ${args.join(' ')} failed (${String(child.status)}):\n${child.stderr}${child.stdout}`,
        );
    }
    return child;
}

/**
 * A run on a pseudo-terminal through script(1), for both streams, as a person running the command sees it; its output.
 * Windows has no script(1) and no way to give a child a console from here, so there it is undefined.
 */
function onTerminal(command, args, env) {
    if (process.platform === 'win32') {
        return undefined;
    }
    const line = [command, ...args].map((part) => `'${part.replaceAll("'", "'\\''")}'`).join(' ');
    // util-linux takes the command with -c; BSD and macOS take the transcript file and then the command.
    const scriptArgs =
        process.platform === 'linux' ? ['-qec', line, '/dev/null'] : ['-q', '/dev/null', '/bin/sh', '-c', line];
    return run('script', scriptArgs, { env, stdio: ['ignore', 'pipe', 'pipe'] }).stdout;
}

/** Every file in the directory, by name, with its bytes. */
function snapshot(directory) {
    return Object.fromEntries(
        readdirSync(directory)
            .sort()
            .map((name) => [name, readFileSync(join(directory, name), 'base64')]),
    );
}

/**
 * The paths `erden upgrade --check`, run off a terminal, asks of a local release endpoint that answers this version.
 * The endpoint is a child process, since this script waits on each run synchronously.
 */
async function askedPaths(erden, env, version) {
    const log = join(mkdtempSync(join(tmpdir(), 'erden-releases-')), 'asked.txt');
    const server = `
        const { appendFileSync } = require('node:fs');
        const server = require('node:http').createServer((request, response) => {
            appendFileSync(${JSON.stringify(log)}, request.url + '\\n');
            response.setHeader('content-type', 'application/json');
            response.end(JSON.stringify({ schema: 'erden.cli-release/v1', version: ${JSON.stringify(version)}, tag: 'v' + ${JSON.stringify(version)} }));
        });
        server.listen(0, '127.0.0.1', () => process.stdout.write(String(server.address().port) + '\\n'));
    `;
    const child = spawn(process.execPath, ['--eval', server], { stdio: ['ignore', 'pipe', 'inherit'] });
    try {
        const port = await new Promise((resolve, reject) => {
            child.stdout.once('data', (chunk) => resolve(String(chunk).trim()));
            child.once('exit', (code) => reject(new Error(`The local release endpoint exited (${String(code)})`)));
        });
        run(erden, ['upgrade', '--check'], { env: { ...env, ERDEN_RELEASES_ORIGIN: `http://127.0.0.1:${port}` } });
        return existsSync(log) ? readFileSync(log, 'utf8').split('\n').filter(Boolean) : [];
    } finally {
        child.kill();
    }
}

function sortedLines(text) {
    return text
        .split('\n')
        .filter((line) => line !== '')
        .sort()
        .join('\n');
}

const frontTarget = frontTargetOf(platformName);

/** The front of this host's platform (--front and --front-record), or no arguments where none ships. */
function frontArguments(work) {
    if (frontTarget === undefined) {
        return [];
    }
    if (process.env.ERDEN_TEST_FRONT) {
        return ['--front', process.env.ERDEN_TEST_FRONT, '--front-record', process.env.ERDEN_TEST_FRONT_RECORD ?? ''];
    }
    const cache = process.env.ERDEN_FRONT_CACHE || undefined;
    const out = join(work, 'front');
    mkdirSync(out, { recursive: true });
    const front = testFront({ target: frontTarget, cache, out });
    return ['--front', front.binary, '--front-record', front.record];
}

const work = mkdtempSync(join(realpathSync.native(tmpdir()), 'erden-cli-archive-test-'));
try {
    const tree = join(work, 'tree');
    const built = run(process.execPath, [
        join(root, 'release', 'build-cli-archive.mjs'),
        '--tree',
        tree,
        '--node-executable',
        node,
        '--reasoner',
        reasoner,
        '--shacl',
        shacl,
        ...frontArguments(work),
    ]);
    const report = JSON.parse(built.stdout.trim().split('\n').at(-1));
    const erden = join(tree, 'bin', `erden${exe}`);
    // The single executable: bin\erden.exe on Windows, lib/erden-node beside the front on Unix.
    const single = frontTarget === undefined ? erden : join(tree, 'lib', 'erden-node');
    const env = {
        ...process.env,
        HOME: join(work, 'home'),
        USERPROFILE: join(work, 'home'),
        XDG_CONFIG_HOME: join(work, 'config'),
        LOCALAPPDATA: join(work, 'local'),
        ERDEN_TELEMETRY_DISABLED: '1',
    };
    delete env.ERDEN_REASONER_BIN;
    delete env.ERDEN_NODE_CLI;
    const version = run(erden, ['--version'], { env }).stdout.trim();
    const expected = JSON.parse(run('git', ['-C', root, 'show', 'HEAD:apps/cli/package.json']).stdout).version;
    if (version !== expected) {
        throw new Error(`erden --version printed ${version}, not ${expected}`);
    }
    if (run(single, ['--version'], { env }).stdout.trim() !== version) {
        throw new Error(`The single executable's --version is not ${version}`);
    }
    // A single executable takes every argument as the CLI's: Node.js's --version would print v26. Through the front
    // too, which hands an option it does not know to the single executable.
    for (const executable of new Set([single, erden])) {
        const nodeOption = spawnSync(executable, ['--eval', 'process.stdout.write("node")'], { encoding: 'utf8', env });
        if (nodeOption.status === 0 || nodeOption.stdout.includes('node')) {
            throw new Error(`${executable} ran a Node.js option instead of refusing it as a CLI argument`);
        }
    }
    const job = Buffer.from(JSON.stringify({ schema: 'erden.background-job/v2', userAgent: 'erden/0.0.0 (test)' }));
    for (const executable of new Set([single, erden])) {
        const background = run(executable, [BACKGROUND_JOB_ARGUMENT, job.toString('base64url')], { env });
        if (background.stdout !== '' || background.stderr !== '') {
            throw new Error(`The background job mode printed output: ${background.stderr}${background.stdout}`);
        }
    }
    // A fresh home with no opt-out and no CI variable: only runs that send nothing (a --json run before the notice, then
    // the notice's run) ever run here.
    const fresh = {
        ...env,
        HOME: join(work, 'fresh-home'),
        USERPROFILE: join(work, 'fresh-home'),
        XDG_CONFIG_HOME: join(work, 'fresh-config'),
        LOCALAPPDATA: join(work, 'fresh-local'),
    };
    for (const name of ['DO_NOT_TRACK', 'ERDEN_TELEMETRY_DISABLED', ...Object.keys(fresh)]) {
        if (name === 'DO_NOT_TRACK' || name === 'ERDEN_TELEMETRY_DISABLED' || inCi({ [name]: fresh[name] })) {
            delete fresh[name];
        }
    }
    const settings = stateDirectory(fresh, process.platform);
    // `--version` is the front's own command on Unix; `store path` the single executable's, through the front. A tree
    // the single executable did not count as a release (a `source` install) would print no notice for it.
    for (const command of frontTarget === undefined ? [['--version']] : [['--version'], ['store', 'path']]) {
        rmSync(settings, { recursive: true, force: true });
        const json = run(erden, ['store', 'path', '--json'], { env: fresh });
        JSON.parse(json.stdout);
        if (json.stderr !== '' || existsSync(join(settings, 'telemetry.json'))) {
            throw new Error(`A --json run before the notice printed ${json.stderr} or kept the setting in ${settings}`);
        }
        // On a terminal too, where telemetry could run: --json still prints no notice and keeps nothing, and neither
        // does any run under DO_NOT_TRACK. (Off a terminal the checks above pass for that reason alone.)
        for (const [label, args, extra] of [
            ['--json', ['store', 'path', '--json'], {}],
            ['DO_NOT_TRACK', command, { DO_NOT_TRACK: '1' }],
        ]) {
            const quiet = onTerminal(erden, args, { ...fresh, ...extra });
            if (
                quiet !== undefined &&
                (quiet.includes(TELEMETRY_NOTICE.trim().split('\n')[0]) || existsSync(settings))
            ) {
                throw new Error(
                    `A ${label} run of erden ${args.join(' ')} on a terminal printed the notice or wrote ${settings}`,
                );
            }
        }
        // Telemetry runs only when a person is watching (docs/telemetry.md): off a terminal, as here, a first run
        // prints no notice and keeps nothing, so the notice still waits for the first run someone sees.
        const unwatched = run(erden, command, { env: fresh });
        if (unwatched.stderr !== '' || existsSync(settings)) {
            throw new Error(
                `A first run of erden ${command.join(' ')} off a terminal printed ${unwatched.stderr} or wrote ${settings}`,
            );
        }
        if (command[0] === '--version' && unwatched.stdout.trim() !== version) {
            throw new Error(`erden --version printed ${unwatched.stdout}`);
        }
        const terminal = onTerminal(erden, command, fresh);
        if (terminal === undefined) {
            continue;
        }
        // On a pseudo-terminal both streams arrive as one, with CRLF line ends: the notice and the command's own output.
        const lines = terminal.replaceAll('\r\n', '\n');
        const expected = TELEMETRY_NOTICE + (command[0] === '--version' ? `${version}\n` : '');
        if (
            command[0] === '--version'
                ? sortedLines(lines) !== sortedLines(expected)
                : !lines.startsWith(TELEMETRY_NOTICE)
        ) {
            throw new Error(
                `A first run of erden ${command.join(' ')} on a terminal did not print the notice: ${lines}`,
            );
        }
        if (!existsSync(join(settings, 'telemetry.json')) || existsSync(join(settings, 'telemetry-queue.jsonl'))) {
            throw new Error(`A first run did not keep the telemetry setting, or queued an event, in ${settings}`);
        }
        // Telemetry is on now. Off a terminal a run still queues nothing, starts nothing and changes no setting, and
        // `upgrade --check` asks the release endpoint that is never counted.
        const before = snapshot(settings);
        run(erden, command, { env: fresh });
        const asked = await askedPaths(erden, fresh, version);
        if (JSON.stringify(snapshot(settings)) !== JSON.stringify(before)) {
            throw new Error(
                `With telemetry on, a run of erden ${command.join(' ')} off a terminal changed ${settings}`,
            );
        }
        if (asked.length !== 1 || !/^\/updates\/(?:stable|canary)$/u.test(asked[0])) {
            throw new Error(
                `erden upgrade --check off a terminal asked ${asked.join(', ')}, not the uncounted endpoint`,
            );
        }
    }
    rmSync(settings, { recursive: true, force: true });
    const untracked = run(erden, ['--version'], { env: { ...fresh, DO_NOT_TRACK: '1' } });
    if (untracked.stderr !== '' || existsSync(settings)) {
        throw new Error(`With DO_NOT_TRACK, a run printed ${untracked.stderr} or wrote ${settings}`);
    }
    // A tree inside a directory that also holds a checkout's apps/cli/dist/bin.js (as a project with Erden installed
    // from npm may): the front must run its own single executable, never that script.
    mkdirSync(join(work, 'apps', 'cli', 'dist'), { recursive: true });
    writeFileSync(
        join(work, 'apps', 'cli', 'dist', 'bin.js'),
        'process.stdout.write("not the archive");\nprocess.exit(9);\n',
    );
    const doctor = run(erden, ['doctor', '--json'], { env, cwd: work }).stdout;
    if (doctor.includes(root) || doctor.includes('not the archive')) {
        throw new Error('erden doctor from the archive tree named a workspace path or ran another CLI');
    }
    // The RDF comparison Worker imports n3 and rdf-canonize by path from lib/ (bundle.mjs): both load from the tree's
    // copies alone, with every package they need beside them.
    for (const name of ['n3', 'rdf-canonize']) {
        const modules = join(tree, 'lib', 'node_modules');
        const manifest = JSON.parse(readFileSync(join(modules, name, 'package.json'), 'utf8'));
        const entry = pathToFileURL(join(modules, name, manifest.main ?? 'index.js')).href;
        run(node, ['--input-type=module', '--eval', `await import(${JSON.stringify(entry)});`], { cwd: work });
    }
    if (frontTarget === 'x86_64-unknown-linux-gnu') {
        const project = join(work, 'native');
        cpSync(join(root, 'bench', 'latency', 'fixtures', 'pass'), project, { recursive: true });
        const front = run(erden, ['check-native', project, '--json'], { env, cwd: work });
        // Any reasoner limit sends the check to the single executable, which takes the default one as no setting.
        const handed = spawnSync(erden, ['check-native', project, '--json'], {
            encoding: 'utf8',
            env: { ...env, ERDEN_REASONER_MAX_WALL_TIME_MS: '30000' },
            cwd: work,
        });
        if (handed.status !== 0 || handed.stdout !== front.stdout) {
            throw new Error(
                `check-native handed to the single executable did not answer from the front's gate (exit ${String(handed.status)}): ${handed.stderr}`,
            );
        }
    }
    const layout = windows
        ? ['bin/erden.exe', 'bin/den.cmd']
        : ['bin/erden', 'bin/den', 'lib/erden-node', 'THIRD-PARTY-NOTICES/erden-front/THIRD-PARTY-NOTICES.md'];
    for (const path of [...layout, 'lib/package.json', 'LICENSE', 'NOTICE', 'THIRD-PARTY-NOTICES/npm']) {
        if (!existsSync(join(tree, path))) {
            throw new Error(`The archive tree has no ${path}`);
        }
    }
    // The front's notices hold every ported entry of the crates it links, with its license text
    // (native-cli/qualification/ported/PORTED.json; front.test.mjs checks which entries each notice set needs).
    if (frontTarget !== undefined) {
        const index = JSON.parse(readFileSync(join(root, 'native-cli', 'qualification', 'front-notices.json'), 'utf8'));
        const keys = Object.keys(index.ported?.[noticeSetOf(frontTarget)] ?? {});
        const problems = portedNoticeProblems(join(tree, 'THIRD-PARTY-NOTICES', 'erden-front'), keys, root);
        if (index.ported?.[noticeSetOf(frontTarget)] === undefined || problems.length > 0) {
            throw new Error(`The archive's front notices lack ported code:\n${problems.join('\n')}`);
        }
    }
    if (!readFileSync(single).includes(`${SEA_FUSE}:1`)) {
        throw new Error(`${single} is not a single executable`);
    }
    if (frontTarget !== undefined && readFileSync(erden).includes(SEA_FUSE)) {
        throw new Error('bin/erden is a single executable, not the native front');
    }
    for (const absent of ['node', 'lib/dist', 'lib/src', 'lib/node_modules/effect']) {
        if (existsSync(join(tree, absent))) {
            throw new Error(`The archive tree still holds ${absent}, which the single executable bundles`);
        }
    }
    process.stdout.write(
        `${JSON.stringify({ platform: platformName, archive: RELEASE_PLATFORMS[platformName].archive, version, ...report.smoke, singleExecutable: report.singleExecutable, front: report.front })}\n`,
    );
} finally {
    rmSync(work, { recursive: true, force: true, maxRetries: 5 });
}
