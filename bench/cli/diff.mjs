#!/usr/bin/env node
// The differential of the native CLI front (native-cli/) against the Node.js CLI: every case runs both, each in its own
// fresh scratch root at the same path (home, cache, config, tmp and the project), and compares standard output,
// standard error, the exit code, the project files (names, modes, bytes) and the entries written to the home, cache
// and config directories. Every case must be identical.
//
//   node bench/cli/diff.mjs [--front native-cli/target/release/erden] [--only <name>]...
//                           (--only is repeatable, one exact case name each)
//
// The Node.js CLI is `node apps/cli/dist/bin.js` (build it first); the front runs it for what it does not answer, with
// ERDEN_NODE_CLI naming the same bin.js. The Node.js CLI finds this checkout's gate build
// (native-gate/target/release/erden-gate, build it first) by itself, so that with the nativeGate flag on it runs the
// gate as a subprocess where the front runs it in process. ERDEN_NATIVE_GATE is set only by the cases that test it: the
// front leaves every check to the Node.js CLI when it is set. A preload (NODE_OPTIONS) marks every run
// in which Node.js started, so each case also states whether the front answered it itself (`native`) or ran the
// Node.js CLI (`node`), and the expectation is checked.
//
// The session cases run the front from a release layout (`<root>/bin/erden`, with a stub `<root>/lib/erden-node` that
// records how it was started, and the engine packages under `lib/node_modules`) against bench/cli/session-reference.mjs,
// the Node.js CLI with the session of a release install. Their telemetry.json, queue, update check and background job
// arguments are compared with the install ID, durations and times masked. No case sends anything over the network.
import { spawnSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import {
    appendFileSync,
    chmodSync,
    copyFileSync,
    cpSync,
    existsSync,
    lstatSync,
    mkdirSync,
    readFileSync,
    readdirSync,
    openSync,
    readSync,
    rmSync,
    statSync,
    symlinkSync,
    utimesSync,
    writeFileSync,
    writeSync,
    closeSync,
} from 'node:fs';
import { join, relative, resolve } from 'node:path';
import { parseArgs } from 'node:util';

const REPO = resolve(import.meta.dirname, '../..');
const BIN = join(REPO, 'apps/cli/dist/bin.js');
const FIXTURES = join(REPO, 'bench/latency/fixtures');

const { values } = parseArgs({
    options: {
        front: { type: 'string', default: join(REPO, 'native-cli/target/release/erden') },
        // Repeatable, one exact case name each, so a name may contain commas.
        only: { type: 'string', multiple: true },
        scratch: { type: 'string', default: join(process.env.TMPDIR ?? '/tmp', 'erden-front-diff') },
    },
});
const GATE = join(REPO, 'native-gate/target/release/erden-gate');
for (const path of [values.front, GATE, BIN]) {
    if (!existsSync(path)) {
        throw new Error(`${path} does not exist; build it first`);
    }
}
const SCRATCH = resolve(values.scratch);
rmSync(SCRATCH, { recursive: true, force: true });
mkdirSync(SCRATCH, { recursive: true });
const MARKER = join(SCRATCH, 'node-ran.cjs');
writeFileSync(
    MARKER,
    "require('node:fs').appendFileSync(process.env.ERDEN_DIFF_MARK, process.argv.slice(1).join(' ') + '\\n');\n",
);

function sha256(text) {
    return createHash('sha256').update(text).digest('hex');
}

/** A lock for `manifest` as install writes it, from the pass fixture's lock: the identity lines and their digest. */
function lockFor(canonicalIri, alias) {
    const template = readFileSync(join(FIXTURES, 'pass/erden.lock'), 'utf8');
    const projection = `${JSON.stringify({ canonicalIri, alias, registryOrigin: null, dependencies: [] })}\n`;
    return template
        .replace(/manifestDependencySha256: ".*"/u, `manifestDependencySha256: "${sha256(projection)}"`)
        .replace(/ {2}canonicalIri: ".*"/u, `  canonicalIri: ${JSON.stringify(canonicalIri)}`)
        .replace(/ {2}alias: ".*"/u, `  alias: ${JSON.stringify(alias)}`);
}

function editManifest(project, edit) {
    const path = join(project, 'erden.config.json');
    const manifest = JSON.parse(readFileSync(path, 'utf8'));
    edit(manifest);
    writeFileSync(path, `${JSON.stringify(manifest, null, 4)}\n`);
    writeFileSync(join(project, 'erden.lock'), lockFor(manifest.canonicalIri, manifest.alias));
    chmodSync(path, 0o644);
    chmodSync(join(project, 'erden.lock'), 0o644);
}

/** A fresh scratch root at `path` with a copy of a fixture as `project` at canonical modes. */
function makeRoot(path, fixture) {
    rmSync(path, { recursive: true, force: true });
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
        ...extra,
    };
}

/** Every entry below `directory`, with its mode and, for files, its digest. */
function tree(directory, skip = () => false) {
    const out = [];
    function walk(current) {
        if (!existsSync(current)) {
            return;
        }
        for (const name of readdirSync(current).sort()) {
            const path = join(current, name);
            const rel = relative(directory, path);
            if (skip(rel)) {
                continue;
            }
            const stat = lstatSync(path);
            const mode = (stat.mode & 0o7777).toString(8);
            if (stat.isDirectory()) {
                out.push(`${rel}/ ${mode}`);
                walk(path);
            } else if (stat.isSymbolicLink()) {
                out.push(`${rel} -> link`);
            } else {
                out.push(`${rel} ${mode} ${sha256(readFileSync(path))}`);
            }
        }
    }
    walk(directory);
    return out;
}

/**
 * Names only below the state directories: the gate's state differs in content by design (stamps hold timings). The
 * two engine verification records are left out: the erden-gate executable's pin cache (`pins/` in the cache
 * directory), which the Node.js CLI's gate subprocess writes, and the front's records (`engines/` in the state
 * directory, src/engines.rs), with the state directory itself when they are all it holds. Each lets a later run skip
 * hashing an unchanged engine; the engine cases check the front's.
 */
const RECORDS = 'config/erden/engines';
function stateNames(root) {
    const names = ['home', 'cache', 'config'].flatMap((name) =>
        tree(
            join(root, name),
            (rel) => /(^|\/)erden-native-gate\/v1\/pins$/u.test(rel) || `${name}/${rel}` === RECORDS,
        ).map((line) => `${name}/${line.split(' ')[0]}`),
    );
    const state = 'config/erden/';
    return existsSync(join(root, RECORDS)) && !names.some((name) => name.startsWith(state) && name !== state)
        ? names.filter((name) => name !== state)
        : names;
}

/**
 * For the engine cases: the front in a release layout, `<root>/engine-tree/bin/erden` with `lib/erden-node` beside it
 * (src/installation.rs `release_root`), and its own copies of the engine packages where a release keeps them
 * (`lib/node_modules/@erden`), so that a case can change them. `lib/erden-node` is a stub that runs the same Node.js CLI
 * as every other case (ERDEN_NODE_CLI, which the front also tries first), so a hand-off still compares. The Node.js CLI
 * keeps the checkout's engines.
 */
function engineTree(root) {
    const tree = join(root, 'engine-tree');
    mkdirSync(join(tree, 'bin'), { recursive: true });
    mkdirSync(join(tree, 'lib'), { recursive: true });
    copyFileSync(values.front, join(tree, 'bin/erden'));
    chmodSync(join(tree, 'bin/erden'), 0o755);
    writeFileSync(
        join(tree, 'lib/erden-node'),
        `#!/bin/sh\nexec ${shellQuote(process.execPath)} ${shellQuote(BIN)} "$@"\n`,
    );
    chmodSync(join(tree, 'lib/erden-node'), 0o755);
    const packages = {};
    for (const [engine, name] of [
        ['reasoner', 'reasoner-linux-x64-gnu'],
        ['shacl', 'shacl-linux-x64-gnu'],
    ]) {
        packages[engine] = join(tree, 'lib/node_modules/@erden', name);
        cpSync(join(REPO, engine, 'linux-x64-gnu'), packages[engine], { recursive: true });
    }
    return { argv: [join(tree, 'bin/erden')], packages };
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

/** Flips one byte in the middle of `path` and sets its times back: same size, same mtime (to the microsecond). */
function alterInPlace(path) {
    const stat = statSync(path);
    const offset = Math.floor(stat.size / 2);
    const fd = openSync(path, 'r+');
    const byte = Buffer.alloc(1);
    readSync(fd, byte, 0, 1, offset);
    byte[0] ^= 0xff;
    writeSync(fd, byte, 0, 1, offset);
    closeSync(fd);
    utimesSync(path, stat.atime, stat.mtime);
}

function run(argv, args, { env, cwd }) {
    const child = spawnSync(argv[0], [...argv.slice(1), ...args], { env, cwd, encoding: 'buffer' });
    return { status: child.status, signal: child.signal, stdout: child.stdout, stderr: child.stderr };
}

const NODE = [process.execPath, BIN];
const FRONT = [resolve(values.front)];
const FLAG = { ERDEN_FUTURE_FLAGS: 'nativeGate' };
const FLAG_OFF = { ERDEN_FUTURE_FLAGS: 'nativeGate=false' };

/**
 * The CLI version both sides are built as, and whether it reads the manifest's futureFlags
 * (`MANIFEST_FIELD_SINCE.futureFlags`, 0.4.0). An older CLI refuses a manifest with futureFlags as cli-too-old, so the
 * manifest flag cases are the Node.js CLI's until the release that reads the field.
 */
const CLI_VERSION = JSON.parse(readFileSync(join(REPO, 'apps/cli/package.json'), 'utf8')).version;
const READS_FUTURE_FLAGS = (() => {
    const [major, minor] = CLI_VERSION.split('.').map(Number);
    return major > 0 || minor >= 4;
})();
const WHEN_READ = READS_FUTURE_FLAGS ? 'native' : 'node';

/** A manifest edit that sets `futureFlags` (and the `requires.cli` it needs, unless `requires` is null). */
function futureFlags(flags, requires = '0.4.0') {
    return (project) =>
        editManifest(project, (manifest) => {
            if (requires !== null) {
                manifest.requires = { cli: requires };
            }
            manifest.futureFlags = flags;
        });
}

/**
 * The cases. `fixture` is copied as the project (null: an empty project directory); `prepare` edits it; `cwd` is
 * relative to the scratch root (default `project`); `repeat` runs the command that many times in the same root and
 * compares every run; `prewarm` first runs the command once with the other implementation; `expect` is whether the
 * front answers it itself.
 */
const CASES = [
    { name: 'version', args: ['--version'], expect: 'native' },
    { name: 'version -V', args: ['-V'], expect: 'native' },
    { name: 'version word', args: ['version'], expect: 'native' },
    { name: 'version extra', args: ['version', 'extra', '--json'], expect: 'native' },
    { name: 'help none', args: [], expect: 'native' },
    { name: 'help', args: ['help'], expect: 'native' },
    { name: 'help -h', args: ['-h'], expect: 'native' },
    { name: 'help --help', args: ['--help'], expect: 'native' },
    { name: 'help extra', args: ['help', 'check'], expect: 'node' },
    { name: 'help --json', args: ['--help', '--json'], expect: 'node' },
    // The nativeGate flag is on by default: the front answers without ERDEN_FUTURE_FLAGS.
    { name: 'check pass, flag on by default', args: ['check', '--offline', '--json'], expect: 'native' },
    { name: 'check fail, flag on by default', fixture: 'fail', args: ['check', '--json'], expect: 'native' },
    {
        name: 'check, other flags only in the environment',
        args: ['check', '--json'],
        env: { ERDEN_FUTURE_FLAGS: 'laterFlag' },
        expect: 'native',
    },
    {
        name: 'check manifest requires this release',
        prepare: (project) =>
            editManifest(project, (manifest) => {
                manifest.requires = { cli: CLI_VERSION };
            }),
        args: ['check', '--json'],
        expect: 'native',
    },
    // The manifest's futureFlags, read from 0.4.0 (before that, both sides refuse the manifest as cli-too-old).
    {
        name: 'check manifest flag on',
        prepare: futureFlags({ nativeGate: true }),
        args: ['check', '--json'],
        expect: WHEN_READ,
    },
    {
        name: 'check manifest other flags only',
        prepare: futureFlags({ laterFlag: true }),
        args: ['check', '--json'],
        expect: WHEN_READ,
    },
    {
        name: 'check manifest flag off, environment on',
        prepare: futureFlags({ nativeGate: false }),
        args: ['check', '--json'],
        env: FLAG,
        expect: WHEN_READ,
    },
    { name: 'check pass', args: ['check', '--json'], env: FLAG, expect: 'native' },
    { name: 'check pass offline', args: ['check', '--offline', '--json'], env: FLAG, expect: 'native' },
    { name: 'check pass warm x3', args: ['check', '--offline', '--json'], env: FLAG, repeat: 3, expect: 'native' },
    { name: 'check fail', fixture: 'fail', args: ['check', '--json'], env: FLAG, expect: 'native' },
    { name: 'check fail warm x2', fixture: 'fail', args: ['check', '--json'], env: FLAG, repeat: 2, expect: 'native' },
    {
        name: 'check fail, two failure codes',
        fixture: 'fail',
        prepare: (project) => {
            const path = join(project, 'question.rq');
            writeFileSync(path, readFileSync(path, 'utf8').replace('rows == 1', 'rows == 2'));
        },
        args: ['check', '--json'],
        env: FLAG,
        expect: 'native',
    },
    {
        name: 'check pass, cross-warm',
        args: ['check', '--offline', '--json'],
        env: FLAG,
        prewarm: true,
        expect: 'native',
    },
    {
        name: 'check fail, cross-warm',
        fixture: 'fail',
        args: ['check', '--offline', '--json'],
        env: FLAG,
        prewarm: true,
        expect: 'native',
    },
    {
        name: 'check from a subdirectory',
        prepare: (project) => mkdirSync(join(project, 'sub')),
        cwd: 'project/sub',
        args: ['check', '--json'],
        env: FLAG,
        expect: 'native',
    },
    { name: 'check project dir', cwd: '.', args: ['check', 'project', '--json'], env: FLAG, expect: 'native' },
    {
        name: 'check --config',
        cwd: '.',
        args: ['check', '--config', 'project/erden.config.json', '--json'],
        env: FLAG,
        expect: 'native',
    },
    { name: 'check-native pass', args: ['check-native', '--json'], expect: 'native' },
    { name: 'check-native fail', fixture: 'fail', args: ['check-native', '--offline', '--json'], expect: 'native' },
    {
        name: 'check sorted owned prefixes',
        prepare: (project) =>
            editManifest(project, (manifest) => {
                manifest.ownedIriPrefixes = [...manifest.ownedIriPrefixes, 'https://example.invalid/z#'];
            }),
        args: ['check', '--json'],
        env: FLAG,
        expect: 'native',
    },
    {
        name: 'check upper-case host',
        prepare: (project) =>
            editManifest(project, (manifest) => {
                manifest.canonicalIri = manifest.canonicalIri.replace('example.invalid', 'Example.Invalid');
            }),
        args: ['check', '--json'],
        env: FLAG,
        expect: 'native',
    },
    // Everything below is the Node.js CLI's.
    {
        name: 'check unsorted owned prefixes',
        prepare: (project) =>
            editManifest(project, (manifest) => {
                manifest.ownedIriPrefixes = ['https://example.invalid/z#', ...manifest.ownedIriPrefixes];
            }),
        args: ['check', '--json'],
        env: FLAG,
        expect: 'node',
    },
    {
        name: 'check flag off in the environment',
        args: ['check', '--offline', '--json'],
        env: FLAG_OFF,
        expect: 'node',
    },
    {
        name: 'check fail, flag off in the environment',
        fixture: 'fail',
        args: ['check', '--json'],
        env: { ERDEN_FUTURE_FLAGS: 'laterFlag, nativeGate=false' },
        expect: 'node',
    },
    {
        name: 'check manifest flag off',
        prepare: futureFlags({ nativeGate: false }),
        args: ['check', '--json'],
        expect: 'node',
    },
    {
        name: 'check manifest flag on, environment off',
        prepare: futureFlags({ nativeGate: true }),
        args: ['check', '--json'],
        env: FLAG_OFF,
        expect: 'node',
    },
    {
        name: 'check manifest flags without requires',
        prepare: futureFlags({ nativeGate: true }, null),
        args: ['check', '--json'],
        expect: 'node',
    },
    {
        name: 'check manifest flag not a boolean',
        prepare: futureFlags({ nativeGate: 'yes' }),
        args: ['check', '--json'],
        expect: 'node',
    },
    {
        name: 'check manifest requires a newer release',
        prepare: (project) =>
            editManifest(project, (manifest) => {
                manifest.requires = { cli: '99.0.0' };
            }),
        args: ['check', '--json'],
        expect: 'node',
    },
    {
        name: 'check flag invalid',
        args: ['check', '--json'],
        env: { ERDEN_FUTURE_FLAGS: 'nativeGate=maybe' },
        expect: 'node',
    },
    { name: 'check text report', args: ['check'], env: FLAG, expect: 'node' },
    { name: 'check fail text report', fixture: 'fail', args: ['check'], env: FLAG, expect: 'node' },
    {
        name: 'check without a cache directory',
        args: ['check', '--json'],
        env: { ...FLAG, XDG_CACHE_HOME: 'relative-cache' },
        expect: 'node',
    },
    // ERDEN_NATIVE_GATE, whatever it names (an empty value included), leaves the check to the Node.js CLI, which runs
    // the gate it names or reports it unavailable.
    {
        name: 'check with ERDEN_NATIVE_GATE',
        args: ['check', '--json'],
        env: { ...FLAG, ERDEN_NATIVE_GATE: GATE },
        expect: 'node',
    },
    {
        name: 'check-native with ERDEN_NATIVE_GATE naming no file',
        args: ['check-native', '--json'],
        env: { ERDEN_NATIVE_GATE: '/nonexistent/erden-gate' },
        expect: 'node',
    },
    {
        name: 'check with ERDEN_NATIVE_GATE empty',
        args: ['check', '--json'],
        env: { ...FLAG, ERDEN_NATIVE_GATE: '' },
        expect: 'node',
    },
    {
        name: 'check limit at its default',
        args: ['check', '--json'],
        env: { ...FLAG, ERDEN_REASONER_MAX_WALL_TIME_MS: '30000' },
        expect: 'node',
    },
    {
        name: 'check limit invalid',
        args: ['check', '--json'],
        env: { ...FLAG, ERDEN_REASONER_MAX_WALL_TIME_MS: 'soon' },
        expect: 'node',
    },
    {
        name: 'check manifest mode 0664',
        prepare: (project) => chmodSync(join(project, 'erden.config.json'), 0o664),
        args: ['check', '--json'],
        env: FLAG,
        expect: 'node',
    },
    {
        name: 'check lock mode 0600',
        prepare: (project) => chmodSync(join(project, 'erden.lock'), 0o600),
        args: ['check', '--json'],
        env: FLAG,
        expect: 'node',
    },
    {
        name: 'check residue',
        prepare: (project) => writeFileSync(join(project, '.erden.dependencies.transaction.json'), '{}\n'),
        args: ['check', '--json'],
        env: FLAG,
        expect: 'node',
    },
    {
        name: 'check stale lock',
        prepare: (project) => {
            const path = join(project, 'erden.lock');
            writeFileSync(path, readFileSync(path, 'utf8').replace('version: "1.0.0"', 'version: "1.0.1"'));
        },
        args: ['check', '--json'],
        env: FLAG,
        expect: 'node',
    },
    {
        name: 'check missing lock',
        prepare: (project) => rmSync(join(project, 'erden.lock')),
        args: ['check', '--json'],
        env: FLAG,
        expect: 'node',
    },
    { name: 'check missing manifest', fixture: null, args: ['check', '--json'], env: FLAG, expect: 'node' },
    {
        name: 'check through a symlinked ancestor',
        prepare: (project) => symlinkSync(project, join(project, '..', 'link')),
        cwd: '.',
        args: ['check', 'link', '--json'],
        env: FLAG,
        expect: 'node',
    },
    {
        name: 'check manifest with registry',
        prepare: (project) =>
            editManifest(project, (manifest) => {
                manifest.registry = 'https://registry.erden.sh';
            }),
        args: ['check', '--json'],
        env: FLAG,
        expect: 'node',
    },
    {
        name: 'check manifest with a byte order mark',
        prepare: (project) => {
            const path = join(project, 'erden.config.json');
            writeFileSync(path, `\uFEFF${readFileSync(path, 'utf8')}`);
        },
        args: ['check', '--json'],
        env: FLAG,
        expect: 'node',
    },
    {
        name: 'check manifest without title',
        prepare: (project) =>
            editManifest(project, (manifest) => {
                delete manifest.title;
            }),
        args: ['check', '--json'],
        env: FLAG,
        expect: 'node',
    },
    {
        name: 'check --config other name',
        prepare: (project) => copyFileSync(join(project, 'erden.config.json'), join(project, 'other.json')),
        args: ['check', '--config', 'other.json', '--json'],
        env: FLAG,
        expect: 'node',
    },
    { name: 'check unknown flag', args: ['check', '--fast', '--json'], env: FLAG, expect: 'node' },
    { name: 'check --config without value', args: ['check', '--config', '--json'], env: FLAG, expect: 'node' },
    { name: 'check two directories', args: ['check', 'a', 'b', '--json'], env: FLAG, expect: 'node' },
    { name: 'check --json twice', args: ['check', '--json', '--json'], env: FLAG, expect: 'node' },
    {
        name: 'check-native --config other name',
        args: ['check-native', '--config', 'other.json', '--json'],
        expect: 'node',
    },
    { name: 'store status', args: ['store', 'status'], expect: 'node' },
    { name: 'completions bash', args: ['completions', 'bash'], expect: 'node' },
    { name: 'lint', args: ['lint'], expect: 'node' },
    { name: 'unknown command', args: ['nope', '--json'], expect: 'node' },
    // The front's engine verification records (src/engines.rs), with the front's own copy of the engine packages. The
    // first run of each case hashes both engines and records them (`before` has two records); `records` is whether
    // the timed run kept both records (no hash) or rewrote one (a hash). The crate tests also set an altered binary's
    // mtime back to the nanosecond, which shows the ctime is checked; here it is set back to the microsecond.
    {
        name: 'engines recorded: warm',
        args: ['check', '--offline', '--json'],
        env: FLAG,
        repeat: 2,
        engines: () => {},
        records: 'kept',
        expect: 'native',
    },
    {
        name: 'engines recorded: binary touched',
        args: ['check', '--offline', '--json'],
        env: FLAG,
        engines: (packages) => {
            const binary = join(packages.shacl, 'bin/erden-shacl');
            const { atime, mtime } = statSync(binary);
            utimesSync(binary, atime, new Date(mtime.getTime() - 60_000));
        },
        records: 'rewritten',
        expect: 'native',
    },
    {
        name: 'engines recorded: binary altered at the same size',
        args: ['check', '--offline', '--json'],
        env: FLAG,
        engines: (packages) => alterInPlace(join(packages.shacl, 'bin/erden-shacl')),
        records: 'kept',
        expect: 'node',
    },
    {
        name: 'engines recorded: records corrupt',
        args: ['check', '--offline', '--json'],
        env: FLAG,
        engines: (_packages, records) => {
            // No records directory means no records to corrupt: the timed run then shows the difference.
            for (const name of existsSync(records) ? readdirSync(records) : []) {
                writeFileSync(join(records, name), '{"schema":"erden.engine-verification/v1"');
            }
        },
        records: 'rewritten',
        expect: 'native',
    },
];

function compare(label, left, right, failures) {
    for (const key of ['status', 'signal']) {
        if (left[key] !== right[key]) {
            failures.push(`${label}: ${key} ${String(left[key])} != ${String(right[key])}`);
        }
    }
    for (const key of ['stdout', 'stderr']) {
        if (!left[key].equals(right[key])) {
            failures.push(
                `${label}: ${key} differs\n  node : ${left[key].toString('utf8').slice(0, 400)}\n  front: ${right[key].toString('utf8').slice(0, 400)}`,
            );
        }
    }
}

/** One implementation's runs of a case in a fresh root: the outputs, the files, and whether Node.js started. */
function side(testCase, argv, other, root) {
    const project = makeRoot(root, testCase.fixture === undefined ? 'pass' : testCase.fixture);
    testCase.prepare?.(project);
    const env = environment(root, testCase.env ?? {});
    const cwd = join(root, testCase.cwd ?? 'project');
    if (testCase.prewarm) {
        run(other, testCase.args, { env, cwd });
        rmSync(env.ERDEN_DIFF_MARK, { force: true });
    }
    // An engine case runs the command once first on both sides, then changes the front's engines or records.
    let records;
    if (testCase.engines !== undefined) {
        if (argv === FRONT) {
            const engines = engineTree(root);
            argv = engines.argv;
            pastCtime(engines.packages, env.TMPDIR);
            run(argv, testCase.args, { env, cwd });
            testCase.engines(engines.packages, join(root, RECORDS));
            pastCtime(engines.packages, env.TMPDIR);
            records = { before: recordInodes(root) };
        } else {
            run(argv, testCase.args, { env, cwd });
        }
        rmSync(env.ERDEN_DIFF_MARK, { force: true });
    }
    const runs = [];
    for (let index = 0; index < (testCase.repeat ?? 1); index += 1) {
        runs.push(run(argv, testCase.args, { env, cwd }));
    }
    if (records !== undefined) {
        records.after = recordInodes(root);
    }
    return {
        runs,
        files: tree(project),
        state: stateNames(root),
        nodeRan: existsSync(env.ERDEN_DIFF_MARK),
        records,
    };
}

const selected = values.only === undefined ? CASES : CASES.filter((testCase) => values.only.includes(testCase.name));
const failures = [];
const lines = [];
for (const testCase of selected) {
    const root = join(SCRATCH, 'case');
    const node = side(testCase, NODE, FRONT, root);
    const front = side(testCase, FRONT, NODE, root);
    const caseFailures = [];
    node.runs.forEach((run, index) =>
        compare(`${testCase.name} #${String(index + 1)}`, run, front.runs[index], caseFailures),
    );
    if (node.files.join('\n') !== front.files.join('\n')) {
        caseFailures.push(
            `${testCase.name}: project files differ\n  node : ${node.files.join(', ')}\n  front: ${front.files.join(', ')}`,
        );
    }
    if (node.state.join('\n') !== front.state.join('\n')) {
        caseFailures.push(
            `${testCase.name}: state entries differ\n  node : ${node.state.join(', ')}\n  front: ${front.state.join(', ')}`,
        );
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
    if (answered !== testCase.expect) {
        caseFailures.push(`${testCase.name}: the front answered as ${answered}, expected ${testCase.expect}`);
    }
    failures.push(...caseFailures);
    lines.push(
        `${caseFailures.length === 0 ? 'same' : 'DIFF'}\t${answered}\texit ${String(node.runs[0].status)}\t${testCase.name}`,
    );
}

// Session cases: a release layout for the front, the reference session for Node.js.
const SESSION_ROOT = join(SCRATCH, 'release');
function releaseTree() {
    const root = join(SESSION_ROOT, 'erden-0.3.0');
    rmSync(SESSION_ROOT, { recursive: true, force: true });
    mkdirSync(join(root, 'bin'), { recursive: true });
    mkdirSync(join(root, 'lib/node_modules/@erden'), { recursive: true });
    copyFileSync(values.front, join(root, 'bin/erden'));
    chmodSync(join(root, 'bin/erden'), 0o755);
    writeFileSync(join(root, 'lib/erden-node'), '#!/bin/sh\nprintf \'%s\\n\' "$@" >> "$ERDEN_JOB_RECORD"\n');
    chmodSync(join(root, 'lib/erden-node'), 0o755);
    symlinkSync(join(REPO, 'reasoner/linux-x64-gnu'), join(root, 'lib/node_modules/@erden/reasoner-linux-x64-gnu'));
    symlinkSync(join(REPO, 'shacl/linux-x64-gnu'), join(root, 'lib/node_modules/@erden/shacl-linux-x64-gnu'));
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

const SESSION_CASES = [
    { name: 'session first run (notice)', runs: [['--version']] },
    { name: 'session second run (event, job)', runs: [['--version'], ['help']] },
    { name: 'session check (event, job)', runs: [['--version'], ['check-native', '--json']] },
    // Answered by the native gate on both sides: the queued event names checkPath native, byte for byte.
    { name: 'session check, native path (event with checkPath)', runs: [['--version'], ['check', '--json']] },
    {
        name: 'session --json first runs (nothing)',
        runs: [
            ['check-native', '--json'],
            ['version', '--json'],
        ],
    },
    {
        name: 'session --json first, then notice, then counted',
        runs: [['check-native', '--json'], ['help'], ['check-native', '--json']],
    },
    { name: 'session DO_NOT_TRACK', runs: [['--version'], ['--version']], env: { DO_NOT_TRACK: '1' } },
    { name: 'session ERDEN_TELEMETRY_DISABLED', runs: [['help']], env: { ERDEN_TELEMETRY_DISABLED: 'yes' } },
    { name: 'session opt-out set to 0', runs: [['--version'], ['--version']], env: { DO_NOT_TRACK: '0' } },
    { name: 'session CI', runs: [['--version'], ['--version']], env: { CI: 'true' } },
    { name: 'session debug', runs: [['--version'], ['--version']], env: { ERDEN_TELEMETRY_DEBUG: '1' } },
    {
        name: 'session stored disable',
        runs: [['--version']],
        state: '{\n    "schema": "erden.telemetry/v1",\n    "enabled": false,\n    "installId": "0b0e8c3e-5d0f-4c3e-9a8b-1234567890ab",\n    "noticeShown": true\n}\n',
    },
    {
        name: 'session update notice on a terminal',
        runs: [['--version'], ['--version'], ['help']],
        tty: true,
        update: '{\n    "schema": "erden.update-check/v1",\n    "checkedAt": 1,\n    "channel": "stable",\n    "latest": "0.9.0"\n}\n',
    },
    {
        name: 'session update checked today on a terminal',
        runs: [['--version'], ['--version']],
        tty: true,
        update: `{\n    "schema": "erden.update-check/v1",\n    "checkedAt": ${String(Date.now())},\n    "channel": "stable",\n    "latest": "0.9.0"\n}\n`,
    },
    {
        name: 'session update notice off on a terminal',
        runs: [['--version'], ['--version']],
        tty: true,
        env: { ERDEN_NO_UPDATE_NOTIFIER: '1' },
        update: '{\n    "schema": "erden.update-check/v1",\n    "checkedAt": 1,\n    "channel": "stable",\n    "latest": "0.9.0"\n}\n',
    },
    {
        name: 'session full queue',
        runs: [['--version'], ['--version']],
        queue: `${'x'.repeat(65 * 1024)}\n`,
    },
];

const RECORD_WAIT_MS = 3000;
for (const testCase of SESSION_CASES) {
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
    failures.push(...caseFailures);
    const jobCount = outcomes.front.jobs.split('\n').filter((line) => line.startsWith('{')).length;
    lines.push(
        `${caseFailures.length === 0 ? 'same' : 'DIFF'}\tsession, ${String(jobCount)} job(s)\texit ${String(outcomes.node.results.at(-1).status)}\t${testCase.name}`,
    );
}

console.log(lines.join('\n'));
const same = lines.filter((line) => line.startsWith('same')).length;
console.log(`\n${String(same)} of ${String(lines.length)} cases identical`);
if (failures.length > 0) {
    console.log(`\n${failures.join('\n\n')}`);
    process.exitCode = 1;
}
rmSync(SCRATCH, { recursive: true, force: true });
