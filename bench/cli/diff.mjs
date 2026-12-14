#!/usr/bin/env node
// The differential of the native CLI front (native-cli/) against the Node.js CLI: every case runs both, each in its own
// fresh scratch root at the same path (home, cache, config, tmp and the project), and compares standard output,
// standard error, the exit code, the project files and the package store under the home's data directory (names,
// modes, link counts, bytes, link targets) and the entries written to the home, cache and config directories. Every
// case must be identical, except the deliberate divergences bench/cli/divergences.md lists.
//
//   node bench/cli/diff.mjs [--front native-cli/target/release/erden]
//                           [--only <name>]...   (repeatable, one exact case name each)
//                           [--area <name>]...   (repeatable, one case file of bench/cli/cases each, without .mjs)
//                           [--list]             (print the selected cases, one JSON line each, and run nothing)
//                           [--scratch <dir>]    (the scratch directory; default a fresh one under TMPDIR per run)
//                           [--keep-scratch]     (leave the scratch directory in place at exit)
//                           [--no-hand-off]      (the front may not start the Node.js CLI in a case marked native)
//
// The cases are in bench/cli/cases/<area>.mjs, one file per command or area, each exporting `CASES` (run as below)
// and/or `SESSION_CASES` (run from a release layout, below). Every .mjs file there is read, in name order; a case name
// must be unique across them. Their shared helpers are in bench/cli/helpers.mjs.
//
//
// The Node.js CLI is `node apps/cli/dist/bin.js` (build it first); the front runs it for what it does not answer, with
// ERDEN_NODE_CLI naming the same bin.js. The Node.js CLI finds this checkout's gate build
// (native-gate/target/release/erden-gate, build it first) by itself, so that with the nativeGate flag on it runs the
// gate as a subprocess where the front runs it in process. ERDEN_NATIVE_GATE is set only by the cases that test it: the
// front leaves every check to the Node.js CLI when it is set. A preload (NODE_OPTIONS) marks every run
// in which Node.js started, so each case also states whether the front answered it itself (`native`) or ran the
// Node.js CLI (`node`), and the expectation is checked.
//
// With --no-hand-off, the front side of every case marked `native` runs with a `node` first on PATH that fails, and, in
// the engine cases, a lib/erden-node that fails: the case proves the front never starts Node.js, not only that the
// preload did not fire. A hand-off fails the case. ERDEN_NODE_CLI still names the Node.js CLI's bin.js, because the
// front reads files of that installation (the engine resolvers' known-answer fixtures, native-cli/src/engines/
// known_answer.rs) without running it. The cases marked `node` and the session cases run as without it.
//
// A case with `unordered: '<format>'` (csv, tsv, sparql-json or table) is a query whose answer has no order (no ORDER
// BY): its standard output is parsed in that format and must hold the same records, in any order, with everything else
// byte-identical (bench/cli/unordered.mjs; an output that does not parse is compared byte for byte).
//
// A case listed in bench/cli/divergences.md may differ only in its standard output, and only by printing the exact
// outputs the entry approves on each side (bench/cli/verdict.mjs): a hand-off, the exit code, standard error, files,
// any other standard output and every other check still fail it.
//
// The session cases run the front from a release layout (`<root>/bin/erden`, with a stub `<root>/lib/erden-node` that
// records how it was started, and the engine packages under `lib/node_modules`) against bench/cli/session-reference.mjs,
// the Node.js CLI with the session of a release install. Their telemetry.json, queue, update check and background job
// arguments are compared with the install ID, durations and times masked. No case sends anything over the network.
// They run with telemetry and the update notice on (the opt-outs the other cases get are removed); a case's `env` turns
// them off. A case with `notices`, one boolean per run, also requires the Node.js side to show the update notice in
// exactly those runs, so that a case cannot pass because neither side showed it.
// First, before anything else loads: an environment built from scratch and a temporary home, so that neither this
// script nor what it runs touches this user's Erden store, caches or settings (scripts/lib/isolate-first.mjs).
import '../../scripts/lib/isolate-first.mjs';
import { spawnSync } from 'node:child_process';
import {
    appendFileSync,
    chmodSync,
    closeSync,
    copyFileSync,
    cpSync,
    existsSync,
    lstatSync,
    mkdirSync,
    mkdtempSync,
    openSync,
    readFileSync,
    readdirSync,
    rmSync,
    statSync,
    symlinkSync,
    writeFileSync,
} from 'node:fs';
import { createRequire } from 'node:module';
import { join, resolve } from 'node:path';
import { pathToFileURL } from 'node:url';
import { parseArgs } from 'node:util';

import { FIXTURES, GATE, REPO, sha256 } from './helpers.mjs';
import { sameUnordered, UNORDERED_FORMATS } from './unordered.mjs';
import { parseDivergences, settle, StdoutDifference } from './verdict.mjs';

const { handOffState, tree } = createRequire(import.meta.url)('./tree.cjs');

const BIN = join(REPO, 'apps/cli/dist/bin.js');

const { values } = parseArgs({
    options: {
        front: { type: 'string', default: join(REPO, 'native-cli/target/release/erden') },
        // Repeatable, one exact case name each, so a name may contain commas.
        only: { type: 'string', multiple: true },
        // Repeatable: one case file of bench/cli/cases each, by name without .mjs.
        area: { type: 'string', multiple: true },
        list: { type: 'boolean', default: false },
        // Default: a fresh directory per run, so that parallel runs do not share one.
        scratch: { type: 'string' },
        'keep-scratch': { type: 'boolean', default: false },
        'no-hand-off': { type: 'boolean', default: false },
    },
});
/** The message of the failing `node` and lib/erden-node of a --no-hand-off case. */
const NO_HAND_OFF = 'Node.js started in a --no-hand-off case';

/**
 * The cases, from every bench/cli/cases/*.mjs, each with its `area` (the file name without .mjs). A case of `CASES`:
 * `fixture` is copied as the project (null: an empty project directory); `prepare` edits it; `cwd` is relative to the
 * scratch root (default `project`); `merged` runs the command with standard error on standard output (`2>&1`), so
 * that the order of the two is compared too; `tty` runs it on a pseudo-terminal; `repeat` runs the command that many
 * times in the same root and compares every run; `prewarm` first runs the command once with the other implementation;
 * `restamp` first runs it once with the same implementation, then edits the report the native gate stored for it
 * (`restamp` below); `engines` and `records` are for the engine verification cases (`side` below); `frontEngines` runs
 * the front from its own engine packages, changed by it first, with no earlier run (so a record it writes before
 * handing off is a difference), under strace(1), and fails if the front opened anything in the project (the CLI
 * verifies the engines before it reads the project, and an open can change an access time); `expect` is whether the front answers it itself (`native`) or runs the Node.js CLI
 * (`node`). A case of `SESSION_CASES` runs `runs` in sequence from a release layout (the session cases below).
 */
const CASE_DIRECTORY = join(REPO, 'bench/cli/cases');
const CASES = [];
const SESSION_CASES = [];
for (const file of readdirSync(CASE_DIRECTORY)
    .filter((name) => name.endsWith('.mjs'))
    .sort()) {
    const area = file.slice(0, -'.mjs'.length);
    const module = await import(pathToFileURL(join(CASE_DIRECTORY, file)).href);
    CASES.push(...(module.CASES ?? []).map((testCase) => ({ ...testCase, area })));
    SESSION_CASES.push(...(module.SESSION_CASES ?? []).map((testCase) => ({ ...testCase, area })));
}
{
    const names = new Set();
    for (const { name } of [...CASES, ...SESSION_CASES]) {
        if (names.has(name)) {
            throw new Error(`two cases are named ${JSON.stringify(name)}`);
        }
        names.add(name);
    }
    for (const { name, unordered } of CASES) {
        if (unordered !== undefined && !UNORDERED_FORMATS.includes(unordered)) {
            throw new Error(`${JSON.stringify(name)}: unordered must be one of ${UNORDERED_FORMATS.join(', ')}`);
        }
    }
    const areas = new Set([...CASES, ...SESSION_CASES].map(({ area }) => area));
    for (const name of values.only ?? []) {
        if (!names.has(name)) {
            throw new Error(`--only ${JSON.stringify(name)} names no case`);
        }
    }
    for (const area of values.area ?? []) {
        if (!areas.has(area)) {
            throw new Error(`--area ${JSON.stringify(area)} names no case file in bench/cli/cases`);
        }
    }
}
function chosen(testCase) {
    return (
        (values.only === undefined || values.only.includes(testCase.name)) &&
        (values.area === undefined || values.area.includes(testCase.area))
    );
}
const selected = CASES.filter(chosen);
const selectedSessions = SESSION_CASES.filter(chosen);
if (selected.length + selectedSessions.length === 0) {
    throw new Error('no case is selected');
}
if (values.list) {
    for (const testCase of [...selected, ...selectedSessions]) {
        console.log(
            JSON.stringify(testCase, (_key, value) => (typeof value === 'function' ? value.toString() : value)),
        );
    }
    process.exit(0);
}

/**
 * The deliberate divergences of bench/cli/divergences.md (bench/cli/verdict.mjs): each case it lists, with the two
 * standard outputs it approves. A listed case that names no case, or a session case, fails.
 */
const DIVERGENCES = parseDivergences(readFileSync(join(REPO, 'bench/cli/divergences.md'), 'utf8'));
for (const name of DIVERGENCES.keys()) {
    if (!CASES.some((testCase) => testCase.name === name)) {
        throw new Error(`bench/cli/divergences.md lists ${JSON.stringify(name)}, which names no single-run case`);
    }
}

for (const path of [values.front, GATE, BIN]) {
    if (!existsSync(path)) {
        throw new Error(`${path} does not exist; build it first`);
    }
}
/**
 * Removes a tree that may hold read-only directories (a package store protects its objects as 0555): every directory
 * in it is made writable by its owner first. Symbolic links are not followed.
 */
function removeTree(path) {
    function writable(entry) {
        let stats;
        try {
            stats = lstatSync(entry);
        } catch {
            return;
        }
        if (!stats.isDirectory()) {
            return;
        }
        chmodSync(entry, 0o700);
        for (const name of readdirSync(entry)) {
            writable(join(entry, name));
        }
    }
    writable(path);
    rmSync(path, { recursive: true, force: true });
}

let SCRATCH;
if (values.scratch === undefined) {
    SCRATCH = mkdtempSync(join(process.env.TMPDIR ?? '/tmp', 'erden-front-diff-'));
} else {
    SCRATCH = resolve(values.scratch);
    removeTree(SCRATCH);
    mkdirSync(SCRATCH, { recursive: true });
}
// Removed at exit, a failed run's too, unless --keep-scratch.
process.on('exit', () => {
    if (values['keep-scratch']) {
        console.log(`scratch kept at ${SCRATCH}`);
    } else {
        removeTree(SCRATCH);
    }
});
// The failing `node` of --no-hand-off cases, first on their PATH.
const NO_NODE = join(SCRATCH, 'no-node');
mkdirSync(NO_NODE);
writeFileSync(join(NO_NODE, 'node'), `#!/bin/sh\necho '${NO_HAND_OFF}' >&2\nexit 97\n`, { mode: 0o755 });
// Loaded by every Node.js process of a case: it records that Node.js ran, and the first one records the state as the
// front left it when it handed off (`handOff` in `side`).
const MARKER = join(SCRATCH, 'node-ran.cjs');
writeFileSync(
    MARKER,
    [
        "const fs = require('node:fs');",
        'if (!fs.existsSync(process.env.ERDEN_DIFF_MARK)) {',
        `    const state = require(${JSON.stringify(join(REPO, 'bench/cli/tree.cjs'))}).handOffState(process.env.ERDEN_DIFF_ROOT);`,
        '    fs.writeFileSync(process.env.ERDEN_DIFF_HANDOFF, JSON.stringify(state));',
        '}',
        "fs.appendFileSync(process.env.ERDEN_DIFF_MARK, process.argv.slice(1).join(' ') + '\\n');",
        '',
    ].join('\n'),
);

/** A fresh scratch root at `path` with a copy of a fixture as `project` at canonical modes. */
function makeRoot(path, fixture) {
    removeTree(path);
    for (const name of ['home', 'cache', 'config', 'tmp']) {
        mkdirSync(join(path, name), { recursive: true });
    }
    const project = join(path, 'project');
    if (fixture === null) {
        mkdirSync(project);
    } else {
        cpSync(join(FIXTURES, fixture), project, { recursive: true });
        for (const name of readdirSync(project)) {
            chmodSync(join(project, name), 0o644);
        }
    }
    chmodSync(project, 0o755);
    return project;
}

function environment(root, extra) {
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
        ERDEN_NODE_CLI: BIN,
        NODE_OPTIONS: `--require=${MARKER}`,
        ERDEN_DIFF_MARK: join(root, 'node-ran'),
        ERDEN_DIFF_ROOT: root,
        ERDEN_DIFF_HANDOFF: join(root, 'hand-off.json'),
        ...extra,
    };
}

/**
 * Names only below the state directories: the gate's state differs in content by design (stamps hold timings). Two
 * engine verification caches are left out. The erden-gate executable's pin cache (`pins/` in the cache directory) is
 * written by the gate subprocess the Node.js CLI starts, a cache of its own the front never reads. The front's
 * records (`engines/` in the state directory, src/engines.rs), with the state directory itself when they are all it
 * holds, are left out only when a run of the front in the case answered, setup runs included (`answered`): they are
 * the front's own cache, which the Node.js CLI has no counterpart for. A run of the front that hands off must leave them
 * as they were (`side` checks every one), so a record written before a hand-off is a difference either way.
 */
const RECORDS = 'config/erden/engines';
/**
 * The CLI's data directory (`$HOME/.local/share/erden`, without XDG_DATA_HOME): the package store. Unlike the rest of
 * the state it is compared in full, like the project: every entry's kind, mode, link count, bytes and link target.
 */
const DATA = 'home/.local/share/erden';

function stateNames(root, answered) {
    const names = ['home', 'cache', 'config'].flatMap((name) =>
        tree(
            join(root, name),
            (rel) => /(^|\/)erden-native-gate\/v1\/pins$/u.test(rel) || (answered && `${name}/${rel}` === RECORDS),
        ).map((line) => `${name}/${line.split(' ')[0]}`),
    );
    const state = 'config/erden/';
    return answered &&
        existsSync(join(root, RECORDS)) &&
        !names.some((name) => name.startsWith(state) && name !== state)
        ? names.filter((name) => name !== state)
        : names;
}

/**
 * For the engine cases: the front in a release layout, `<root>/engine-tree/bin/erden` with `lib/erden-node` beside it
 * (src/installation.rs `release_root`), and its own copies of the engine packages and their resolvers where a release
 * keeps them (`lib/node_modules/@erden`, release/lib/bundle.mjs `sidecarFiles`), so that a case can change them. The
 * front runs without ERDEN_NODE_CLI, as a release's does, so it resolves the engines from its release. `lib/erden-node`
 * is a stub that runs the same Node.js CLI as every other case, so a hand-off still compares; that CLI keeps the
 * checkout's engines and resolvers, of which the release's are copies. `distributions` are the resolvers.
 */
function engineTree(root, noHandOff) {
    const tree = join(root, 'engine-tree');
    mkdirSync(join(tree, 'bin'), { recursive: true });
    mkdirSync(join(tree, 'lib'), { recursive: true });
    copyFileSync(values.front, join(tree, 'bin/erden'));
    chmodSync(join(tree, 'bin/erden'), 0o755);
    writeFileSync(
        join(tree, 'lib/erden-node'),
        noHandOff
            ? `#!/bin/sh\necho '${NO_HAND_OFF}' >&2\nexit 97\n`
            : `#!/bin/sh\nexec ${shellQuote(process.execPath)} ${shellQuote(BIN)} "$@"\n`,
    );
    chmodSync(join(tree, 'lib/erden-node'), 0o755);
    const packages = {};
    const distributions = {};
    for (const [engine, name] of [
        ['reasoner', 'reasoner-linux-x64-gnu'],
        ['shacl', 'shacl-linux-x64-gnu'],
    ]) {
        packages[engine] = join(tree, 'lib/node_modules/@erden', name);
        cpSync(join(REPO, engine, 'linux-x64-gnu'), packages[engine], { recursive: true });
        distributions[engine] = join(tree, 'lib/node_modules/@erden', `${engine}-distribution`);
        for (const entry of ['package.json', 'src', 'fixtures']) {
            cpSync(join(REPO, engine, 'distribution', entry), join(distributions[engine], entry), { recursive: true });
        }
    }
    return { argv: [join(tree, 'bin/erden')], packages, distributions };
}

/**
 * For `wrongAnswer` cases: a preload (LD_PRELOAD, on both sides) that makes the reasoner, and nothing else, print a
 * wrong answer and exit 0, so that the toolchain's known-answer self-test fails for the pinned binary: the CLI fails
 * the command, and the front must hand it off. Built once per run with the system C compiler.
 */
let wrongAnswerLibrary;
function wrongAnswerShim() {
    if (wrongAnswerLibrary === undefined) {
        const source = join(SCRATCH, 'wrong-answer.c');
        wrongAnswerLibrary = join(SCRATCH, 'wrong-answer.so');
        writeFileSync(
            source,
            [
                '#include <string.h>',
                '#include <unistd.h>',
                '__attribute__((constructor)) static void wrong_answer(void) {',
                '    char path[4096];',
                '    ssize_t length = readlink("/proc/self/exe", path, sizeof path - 1);',
                '    if (length <= 0) return;',
                '    path[length] = 0;',
                '    const char *name = strrchr(path, 47);',
                '    if (name == 0 || strcmp(name + 1, "erden-reasoner") != 0) return;',
                '    static const char answer[] = "{}\\n";',
                '    if (write(1, answer, sizeof answer - 1) < 0) _exit(1);',
                '    _exit(0);',
                '}',
                '',
            ].join('\n'),
        );
        const built = spawnSync('cc', ['-shared', '-fPIC', '-O2', '-o', wrongAnswerLibrary, source], {
            encoding: 'utf8',
        });
        if (built.status !== 0) {
            throw new Error(`the wrong-answer preload did not build: ${built.stderr}`);
        }
    }
    return wrongAnswerLibrary;
}

/** The front's verification records, by name, with their inode: a rewrite (a rename) changes the inode. */
function recordInodes(root) {
    const directory = join(root, RECORDS);
    return existsSync(directory)
        ? readdirSync(directory)
              .sort()
              .map((name) => `${name} ${String(lstatSync(join(directory, name)).ino)}`)
        : [];
}

/**
 * Waits until a new file's ctime is past each binary's. The front records a verification only when the binary's ctime
 * is earlier than the record's creation (src/engines.rs), and the file clock ticks every few milliseconds.
 */
function pastCtime(packages, scratch) {
    const binaries = [join(packages.reasoner, 'bin/erden-reasoner'), join(packages.shacl, 'bin/erden-shacl')];
    const latest = binaries.map((path) => statSync(path, { bigint: true }).ctimeNs).reduce((a, b) => (a > b ? a : b));
    const probe = join(scratch, 'ctime-probe');
    for (let attempt = 0; attempt < 1000; attempt += 1) {
        writeFileSync(probe, '');
        const ctime = statSync(probe, { bigint: true }).ctimeNs;
        rmSync(probe);
        if (ctime > latest) {
            return;
        }
        Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0, 1);
    }
    throw new Error('the file clock did not advance');
}

/**
 * One run. With `merged`, standard output and standard error are one file, as `2>&1` makes them: the run's `stdout`
 * is then what was written to either, in order, and its `stderr` is empty. With `tty`, script(1) gives the command a
 * pseudo-terminal for both streams, so they arrive merged on standard output.
 */
function run(argv, args, { env, cwd, merged, tty = false }) {
    if (tty) {
        return run(['script', '-qec', [...argv, ...args].map(shellQuote).join(' '), '/dev/null'], [], { env, cwd });
    }
    if (merged !== undefined) {
        const fd = openSync(merged, 'w');
        let child;
        try {
            child = spawnSync(argv[0], [...argv.slice(1), ...args], { env, cwd, stdio: ['ignore', fd, fd] });
        } finally {
            closeSync(fd);
        }
        const output = readFileSync(merged);
        rmSync(merged);
        return { status: child.status, signal: child.signal, stdout: output, stderr: Buffer.alloc(0) };
    }
    const child = spawnSync(argv[0], [...argv.slice(1), ...args], { env, cwd, encoding: 'buffer' });
    return { status: child.status, signal: child.signal, stdout: child.stdout, stderr: child.stderr };
}

const NODE = [process.execPath, BIN];
const FRONT = [resolve(values.front)];

function compare(label, left, right, failures, unordered = undefined) {
    for (const key of ['status', 'signal']) {
        if (left[key] !== right[key]) {
            failures.push(`${label}: ${key} ${String(left[key])} != ${String(right[key])}`);
        }
    }
    for (const key of ['stdout', 'stderr']) {
        const same =
            unordered !== undefined && key === 'stdout'
                ? sameUnordered(left[key], right[key], unordered)
                : left[key].equals(right[key]);
        if (!same) {
            const text = `${label}: ${key} differs\n  node : ${left[key].toString('utf8').slice(0, 400)}\n  front: ${right[key].toString('utf8').slice(0, 400)}`;
            failures.push(key === 'stdout' ? new StdoutDifference(text) : text);
        }
    }
}

/** JSON with every object's keys sorted, as the native gate writes its state. */
function sortedJson(value) {
    if (Array.isArray(value)) {
        return `[${value.map(sortedJson).join(',')}]`;
    }
    if (value !== null && typeof value === 'object') {
        return `{${Object.keys(value)
            .sort()
            .map((key) => `${JSON.stringify(key)}:${sortedJson(value[key])}`)
            .join(',')}}`;
    }
    return JSON.stringify(value);
}

/**
 * Edits the reports the native gate stored under `cache` (native-gate/src/tier.rs: a stamp is the SHA-256 of its body,
 * then the body, a header line and the stored stdout and stderr) with `edit({ stdout, code })`, which changes the
 * report text or exit code in place, and writes each stamp back with a valid digest: the gate replays the edited
 * report as its own.
 */
function restamp(cache, edit) {
    const directory = join(cache, 'erden-native-gate/v1/prov');
    const stamps = readdirSync(directory).filter((name) => name.endsWith('.stamp'));
    if (stamps.length === 0) {
        throw new Error(`no stored report under ${directory}`);
    }
    for (const name of stamps) {
        const path = join(directory, name);
        const text = readFileSync(path, 'utf8');
        const body = text.slice(text.indexOf('\n') + 1);
        const header = JSON.parse(body.slice(0, body.indexOf('\n')));
        const outputs = Buffer.from(body.slice(body.indexOf('\n') + 1), 'utf8');
        const stored = {
            stdout: outputs.subarray(0, header.stdoutLen).toString('utf8'),
            code: header.code,
        };
        const stderr = outputs.subarray(header.stdoutLen).toString('utf8');
        edit(stored);
        const rewritten = `${sortedJson({ ...header, code: stored.code, stdoutLen: Buffer.byteLength(stored.stdout) })}\n${stored.stdout}${stderr}`;
        writeFileSync(path, `${sha256(rewritten)}\n${rewritten}`);
    }
}

/** The first part of a hand-off state that differs (`project`, `store`, `state`) with its first differing entry. */
function handOffDifference(before, after) {
    for (const key of Object.keys(before)) {
        const left = new Set(before[key]);
        const right = new Set(after[key]);
        const changed = [...left].find((line) => !right.has(line)) ?? [...right].find((line) => !left.has(line));
        if (changed !== undefined) {
            return `the ${key} (${changed.split(' ')[0]})`;
        }
    }
    return undefined;
}

/**
 * The opens of the front in `project`: an absolute path in it, or a path relative to the working directory, which is
 * the project. The front is the first process strace(1) traced, until it executes anything else (it hands off by
 * executing the Node.js CLI in its place, which then reads the project as the CLI does).
 */
function projectOpens(trace, project) {
    const lines = readFileSync(trace, 'utf8')
        .split('\n')
        .filter((line) => line !== '');
    const front = lines[0]?.split(' ')[0];
    const opens = [];
    let executions = 0;
    for (const line of lines) {
        if (line.split(' ')[0] !== front) {
            continue;
        }
        if (/^\d+ +execve\(/.test(line)) {
            executions += 1;
            if (executions > 1) {
                break;
            }
            continue;
        }
        const match = /^(\d+) +open(?:at2?)?\((?:(AT_FDCWD|\d+), )?"((?:[^"\\]|\\.)*)"/.exec(line);
        if (match === null) {
            continue;
        }
        const [, , directory, path] = match;
        const relativeToCwd = !path.startsWith('/') && (directory === undefined || directory === 'AT_FDCWD');
        if (relativeToCwd || path === project || path.startsWith(`${project}/`)) {
            opens.push(path);
        }
    }
    return opens;
}

/** One implementation's runs of a case in a fresh root: the outputs, the files, and whether Node.js started. */
function side(testCase, argv, other, root) {
    const project = makeRoot(root, testCase.fixture === undefined ? 'pass' : testCase.fixture);
    testCase.prepare?.(project);
    const noHandOff = values['no-hand-off'] && testCase.expect === 'native' && argv === FRONT;
    const env = environment(root, testCase.env ?? {});
    if (noHandOff) {
        env.PATH = `${NO_NODE}:${env.PATH}`;
    }
    const cwd = join(root, testCase.cwd ?? 'project');
    // Whether a run of the front in the case answered (setup runs included), and the front's runs that handed off after
    // changing its engine records.
    let answered = false;
    const recordsBeforeHandOff = [];
    /** Runs the command once; returns its result and whether it started the Node.js CLI. */
    function once(command, label, tty = false, merged = undefined) {
        const front = command !== NODE;
        const before = front ? recordInodes(root).join(', ') : '';
        rmSync(env.ERDEN_DIFF_MARK, { force: true });
        const result = run(command, testCase.args, { env, cwd, tty, merged });
        const handedOff = existsSync(env.ERDEN_DIFF_MARK);
        if (front && !handedOff) {
            answered = true;
        } else if (front && recordInodes(root).join(', ') !== before) {
            recordsBeforeHandOff.push(`${label}: before ${before}; after ${recordInodes(root).join(', ')}`);
        }
        return { result, handedOff };
    }
    if (testCase.prewarm) {
        once(other, 'prewarm');
    }
    if (testCase.wrongAnswer) {
        env.LD_PRELOAD = wrongAnswerShim();
    }
    let trace;
    if (testCase.frontEngines !== undefined && argv === FRONT) {
        const engines = engineTree(root, noHandOff);
        trace = join(root, 'front.strace');
        argv = ['strace', '-f', '-qq', '-e', 'trace=open,openat,openat2,execve', '-o', trace, ...engines.argv];
        delete env.ERDEN_NODE_CLI;
        // No earlier run left records, so the stamps only need to precede the edit (which may remove a binary).
        pastCtime(engines.packages, env.TMPDIR);
        testCase.frontEngines(engines.packages, engines.distributions);
    }
    if (testCase.restamp !== undefined) {
        once(argv, 'restamp run');
        restamp(env.XDG_CACHE_HOME, testCase.restamp);
    }
    // An engine case runs the command once first on both sides, then changes the front's engines or records.
    let records;
    if (testCase.engines !== undefined) {
        if (argv === FRONT) {
            const engines = engineTree(root, noHandOff);
            argv = engines.argv;
            delete env.ERDEN_NODE_CLI;
            pastCtime(engines.packages, env.TMPDIR);
            once(argv, 'first run');
            testCase.engines(engines.packages, join(root, RECORDS));
            pastCtime(engines.packages, env.TMPDIR);
            records = { before: recordInodes(root) };
        } else {
            once(argv, 'first run');
        }
    }
    // The state the first timed run starts from: a hand-off must leave it as it is for the Node.js CLI.
    rmSync(env.ERDEN_DIFF_MARK, { force: true });
    rmSync(env.ERDEN_DIFF_HANDOFF, { force: true });
    const before = JSON.stringify(handOffState(root));
    const runs = [];
    let nodeRan = false;
    for (let index = 0; index < (testCase.repeat ?? 1); index += 1) {
        const { result, handedOff } = once(
            argv,
            `run ${String(index + 1)}`,
            testCase.tty,
            testCase.merged ? join(root, 'merged-output') : undefined,
        );
        runs.push(result);
        nodeRan ||= handedOff;
    }
    if (records !== undefined) {
        records.after = recordInodes(root);
    }
    const handOff = nodeRan ? readFileSync(env.ERDEN_DIFF_HANDOFF, 'utf8') : before;
    return {
        projectOpens: trace === undefined ? [] : projectOpens(trace, project),
        handOffChanged: handOffDifference(JSON.parse(before), JSON.parse(handOff)),
        runs,
        files: tree(project),
        state: stateNames(root, answered),
        data: tree(join(root, DATA)),
        nodeRan,
        records,
        recordsBeforeHandOff,
        noHandOff,
    };
}

/** Whether a --no-hand-off run of the front started the failing `node` or lib/erden-node. */
function triedHandOff(result) {
    // A run on a terminal has both streams merged on standard output.
    return `${result.stdout.toString('utf8')}${result.stderr.toString('utf8')}`.includes(NO_HAND_OFF);
}

const failures = [];
const lines = [];
/** A case's verdict (bench/cli/verdict.mjs): `same`, `DIFF`, or `DIVERGES` for a listed divergence. */
function verdict(testCase, caseFailures, stdouts = undefined) {
    return settle(testCase.name, caseFailures, DIVERGENCES.get(testCase.name), failures, stdouts);
}
for (const testCase of selected) {
    const root = join(SCRATCH, 'case');
    const node = side(testCase, NODE, FRONT, root);
    const front = side(testCase, FRONT, NODE, root);
    const caseFailures = [];
    node.runs.forEach((run, index) =>
        compare(`${testCase.name} #${String(index + 1)}`, run, front.runs[index], caseFailures, testCase.unordered),
    );
    if (front.noHandOff && front.runs.some(triedHandOff)) {
        caseFailures.push(`${testCase.name}: the front tried to start the Node.js CLI in a --no-hand-off case`);
    }
    if (node.files.join('\n') !== front.files.join('\n')) {
        caseFailures.push(
            `${testCase.name}: project files differ\n  node : ${node.files.join(', ')}\n  front: ${front.files.join(', ')}`,
        );
    }
    if (node.data.join('\n') !== front.data.join('\n')) {
        caseFailures.push(
            `${testCase.name}: data directory differs\n  node : ${node.data.join(', ')}\n  front: ${front.data.join(', ')}`,
        );
    }
    if (node.state.join('\n') !== front.state.join('\n')) {
        caseFailures.push(
            `${testCase.name}: state entries differ\n  node : ${node.state.join(', ')}\n  front: ${front.state.join(', ')}`,
        );
    }
    for (const [label, sideRuns] of [
        ['node', node],
        ['front', front],
    ]) {
        for (const line of sideRuns.recordsBeforeHandOff) {
            caseFailures.push(
                `${testCase.name}: on the ${label} side, a run of the front changed its engine records and handed off (${line})`,
            );
        }
    }
    if (testCase.records !== undefined) {
        const { before, after } = front.records;
        const kept = before.join('\n') === after.join('\n');
        if (before.length !== 2 || after.length !== 2 || kept !== (testCase.records === 'kept')) {
            caseFailures.push(
                `${testCase.name}: engine records expected ${testCase.records}\n  before: ${before.join(', ')}\n  after : ${after.join(', ')}`,
            );
        }
    }
    const answered = front.nodeRan ? 'node' : 'native';
    if (front.projectOpens.length > 0) {
        caseFailures.push(`${testCase.name}: the front opened ${front.projectOpens.join(', ')} in the project`);
    }
    if (front.handOffChanged !== undefined) {
        caseFailures.push(`${testCase.name}: the front changed ${front.handOffChanged} before handing off`);
    }
    if (answered !== testCase.expect) {
        caseFailures.push(`${testCase.name}: the front answered as ${answered}, expected ${testCase.expect}`);
    }
    lines.push(
        `${verdict(testCase, caseFailures, { node: node.runs.map((run) => run.stdout), native: front.runs.map((run) => run.stdout) })}\t${answered}\texit ${String(node.runs[0].status)}\t${testCase.name}`,
    );
}

// Session cases: a release layout for the front, the reference session for Node.js.
const SESSION_ROOT = join(SCRATCH, 'release');
function releaseTree() {
    const root = join(SESSION_ROOT, 'erden-0.3.0');
    removeTree(SESSION_ROOT);
    mkdirSync(join(root, 'bin'), { recursive: true });
    mkdirSync(join(root, 'lib/node_modules/@erden'), { recursive: true });
    copyFileSync(values.front, join(root, 'bin/erden'));
    chmodSync(join(root, 'bin/erden'), 0o755);
    writeFileSync(join(root, 'lib/erden-node'), '#!/bin/sh\nprintf \'%s\\n\' "$@" >> "$ERDEN_JOB_RECORD"\n');
    chmodSync(join(root, 'lib/erden-node'), 0o755);
    symlinkSync(join(REPO, 'reasoner/linux-x64-gnu'), join(root, 'lib/node_modules/@erden/reasoner-linux-x64-gnu'));
    symlinkSync(join(REPO, 'shacl/linux-x64-gnu'), join(root, 'lib/node_modules/@erden/shacl-linux-x64-gnu'));
    // The resolvers, which the front's toolchain verification reads (native-cli/src/engines/known_answer.rs).
    for (const engine of ['reasoner', 'shacl']) {
        symlinkSync(join(REPO, engine, 'distribution'), join(root, `lib/node_modules/@erden/${engine}-distribution`));
    }
    return root;
}

const INSTALL_ID = /[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}/gu;
function masked(text) {
    return text
        .replace(INSTALL_ID, '<install-id>')
        .replace(/"durationMs":\d+/gu, '"durationMs":<ms>')
        .replace(/"checkedAt": \d+/gu, '"checkedAt": <ms>')
        .replace(/^\d{13}$/u, '<ms>');
}

/** The background job arguments, with the job decoded and masked. */
function jobs(record) {
    if (!existsSync(record)) {
        return '';
    }
    return readFileSync(record, 'utf8')
        .split('\n')
        .map((line) =>
            /^[A-Za-z0-9_-]{20,}$/u.test(line) ? masked(Buffer.from(line, 'base64url').toString('utf8')) : line,
        )
        .join('\n');
}

function shellQuote(text) {
    return `'${text.replaceAll("'", "'\\''")}'`;
}

function waitFor(path, milliseconds) {
    const until = Date.now() + milliseconds;
    while (!existsSync(path) && Date.now() < until) {
        Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0, 20);
    }
}

const RECORD_WAIT_MS = 3000;
/** Text of the update notice (`updateNotice` in apps/cli/src/updates.ts). */
const UPDATE_NOTICE = ' is available (you have ';
for (const testCase of selectedSessions) {
    const outcomes = {};
    for (const [label, makeArgv] of [
        ['node', () => [process.execPath, join(REPO, 'bench/cli/session-reference.mjs')]],
        ['front', (root) => [join(root, 'bin/erden')]],
    ]) {
        const root = releaseTree();
        const scratchRoot = join(SESSION_ROOT, 'scratch');
        const project = makeRoot(scratchRoot, 'pass');
        const record = join(scratchRoot, 'jobs');
        const env = {
            ...environment(scratchRoot, {}),
            ERDEN_REFERENCE_ROOT: root,
            ERDEN_JOB_RECORD: record,
            ERDEN_TELEMETRY_ORIGIN: 'http://127.0.0.1:9',
            ERDEN_RELEASES_ORIGIN: 'http://127.0.0.1:9',
            ...testCase.env,
        };
        delete env.DO_NOT_TRACK;
        delete env.ERDEN_TELEMETRY_DISABLED;
        delete env.ERDEN_NO_UPDATE_NOTIFIER;
        delete env.ERDEN_NODE_CLI;
        Object.assign(env, testCase.env ?? {});
        const state = join(scratchRoot, 'config/erden');
        if (testCase.state !== undefined) {
            mkdirSync(state, { recursive: true });
            writeFileSync(join(state, 'telemetry.json'), testCase.state);
        }
        if (testCase.update !== undefined) {
            mkdirSync(state, { recursive: true });
            writeFileSync(join(state, 'update-check.json'), testCase.update);
        }
        if (testCase.queue !== undefined) {
            mkdirSync(state, { recursive: true });
            writeFileSync(
                join(state, 'telemetry.json'),
                '{\n    "schema": "erden.telemetry/v1",\n    "enabled": true,\n    "installId": "0b0e8c3e-5d0f-4c3e-9a8b-1234567890ab",\n    "noticeShown": true\n}\n',
            );
            appendFileSync(join(state, 'telemetry-queue.jsonl'), testCase.queue);
        }
        const argv = makeArgv(root);
        const results = testCase.runs.map((args) => {
            // On a terminal: script(1) gives the command a pseudo-terminal for both streams, so they arrive merged.
            const result = testCase.tty
                ? run(['script', '-qec', [...argv, ...args].map(shellQuote).join(' '), '/dev/null'], [], {
                      env,
                      cwd: project,
                  })
                : run(argv, args, { env, cwd: project });
            return {
                ...result,
                stdout: Buffer.from(masked(result.stdout.toString('utf8'))),
                stderr: Buffer.from(masked(result.stderr.toString('utf8'))),
            };
        });
        const expectsJob =
            existsSync(join(state, 'telemetry-queue.jsonl')) || existsSync(join(state, 'update-check.json'));
        if (expectsJob) {
            waitFor(record, RECORD_WAIT_MS);
        }
        const files = {};
        for (const name of existsSync(state) ? readdirSync(state).sort() : []) {
            // The front's engine verification records: left out as in stateNames.
            if (name === 'engines') {
                continue;
            }
            const path = join(state, name);
            const stat = lstatSync(path);
            files[name] = `${(stat.mode & 0o777).toString(8)} ${masked(readFileSync(path, 'utf8').slice(0, 2000))}`;
        }
        outcomes[label] = { results, files, jobs: jobs(record) };
    }
    const caseFailures = [];
    outcomes.node.results.forEach((result, index) =>
        compare(`${testCase.name} #${String(index + 1)}`, result, outcomes.front.results[index], caseFailures),
    );
    for (const key of ['files', 'jobs']) {
        const left = JSON.stringify(outcomes.node[key], null, 1);
        const right = JSON.stringify(outcomes.front[key], null, 1);
        if (left !== right) {
            caseFailures.push(`${testCase.name}: ${key} differ\n  node : ${left}\n  front: ${right}`);
        }
    }
    if (testCase.notices !== undefined) {
        const shown = outcomes.node.results.map((result) =>
            `${result.stdout.toString('utf8')}${result.stderr.toString('utf8')}`.includes(UPDATE_NOTICE),
        );
        if (JSON.stringify(shown) !== JSON.stringify(testCase.notices)) {
            caseFailures.push(
                `${testCase.name}: the Node.js CLI showed the update notice in runs ${JSON.stringify(shown)}, expected ${JSON.stringify(testCase.notices)}`,
            );
        }
    }
    const jobCount = outcomes.front.jobs.split('\n').filter((line) => line.startsWith('{')).length;
    lines.push(
        `${verdict(testCase, caseFailures)}\tsession, ${String(jobCount)} job(s)\texit ${String(outcomes.node.results.at(-1).status)}\t${testCase.name}`,
    );
}

console.log(lines.join('\n'));
const same = lines.filter((line) => line.startsWith('same')).length;
const diverging = lines.filter((line) => line.startsWith('DIVERGES')).length;
console.log(
    `\n${String(same)} of ${String(lines.length)} cases identical${diverging === 0 ? '' : `, ${String(diverging)} listed divergence(s)`}`,
);
if (failures.length > 0) {
    console.log(`\n${failures.join('\n\n')}`);
    process.exitCode = 1;
}
