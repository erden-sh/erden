// Runs an unpacked CLI archive as a user would: `den help` must print what `erden help` does, `erden doctor` must report both engines verified against their pins
// (installed platform packages, self-tests passed), `erden init` must create a project, and `erden check`,
// `erden query` (the local SPARQL engine, whose Worker loads its module from lib/) and `erden pack` must pass on a copy
// of examples/erden-demo. Everything runs with a temporary home (and cache), so nothing is
// written into the archive tree or the user's directories.
//
// On Unix `bin/erden` is the native front and `lib/erden-node` the single executable: the front's `help` and
// `--version` must be the single executable's, byte for byte. Where the front runs the native check (linux-x64), it
// must answer `erden check --json` on a project the native check takes (`nativeFixture`) itself, and print what the
// single executable prints for it, with the nativeGate flag and without it (the default). It runs from a copy of the
// tree whose lib/erden-node only fails (`unreachableNodeTree`): a front that handed the command off would fail with it.
// ERDEN_NODE_CLI cannot stand in for that: the front answers only for the Node.js CLI whose engine resolvers it
// verified, so a front told that the Node.js CLI is elsewhere hands every engine command to it.
import { spawnSync } from 'node:child_process';
import { cpSync, mkdtempSync, realpathSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';

/** The future flag that turns the native check on (native-cli/src/commands/check/gate.rs). */
const NATIVE_CHECK_FLAGS = 'nativeGate=true';

function erden(root, args, home, cwd, name = 'erden', extra = {}) {
    const windows = process.platform === 'win32';
    // DO_NOT_TRACK: a smoke run never sends telemetry. XDG_CACHE_HOME: the native check's cache stays in the home.
    const env = {
        ...process.env,
        HOME: home,
        USERPROFILE: home,
        XDG_CONFIG_HOME: join(home, '.config'),
        XDG_CACHE_HOME: join(home, '.cache'),
        DO_NOT_TRACK: '1',
        ...extra,
    };
    delete env.ERDEN_REASONER_BIN;
    delete env.ERDEN_NODE_CLI;
    if (extra.ERDEN_NODE_CLI !== undefined) {
        env.ERDEN_NODE_CLI = extra.ERDEN_NODE_CLI;
    }
    if (extra.ERDEN_FUTURE_FLAGS === undefined) {
        delete env.ERDEN_FUTURE_FLAGS;
    }
    // erden is the front (the single executable erden.exe on Windows), erden-node the single executable on Unix, and den
    // runs erden (den.cmd on Windows, through cmd.exe).
    const child =
        windows && name === 'den'
            ? spawnSync(
                  process.env.ComSpec ?? 'cmd.exe',
                  ['/d', '/s', '/c', `""${join(root, 'bin', 'den.cmd')}" ${args.join(' ')}"`],
                  {
                      cwd,
                      encoding: 'utf8',
                      env,
                      windowsHide: true,
                      // `/s /c` takes off the outer quotes, and the launcher keeps its own; Node's quoting would escape them.
                      windowsVerbatimArguments: true,
                  },
              )
            : spawnSync(join(root, name === 'erden-node' ? 'lib' : 'bin', windows ? 'erden.exe' : name), args, {
                  cwd,
                  encoding: 'utf8',
                  env,
                  windowsHide: true,
              });
    if (child.status !== 0) {
        throw new Error(`erden ${args.join(' ')} failed (${String(child.status)}): ${child.stderr}${child.stdout}`);
    }
    return child.stdout;
}

/** The smoke run's summary; throws on the first failure. */
export function smokeTest(root, demo, { nativeFixture } = {}) {
    // The native real path: on Windows it expands an 8.3 short name in the temporary directory, which `erden init`
    // refuses as an aliased parent.
    const temporary = mkdtempSync(join(realpathSync.native(tmpdir()), 'erden-release-smoke-'));
    try {
        const home = join(temporary, 'home');
        cpSync(demo, join(temporary, 'demo'), { recursive: true });
        const help = erden(root, ['help'], home, temporary);
        if (erden(root, ['help'], home, temporary, 'den') !== help) {
            throw new Error('den and erden did not execute the same CLI');
        }
        const front = process.platform === 'win32' ? undefined : frontSmoke(root, home, temporary, help, nativeFixture);
        const doctor = JSON.parse(erden(root, ['doctor', '--json'], home, temporary));
        for (const [name, engine] of [
            ['reasoner', doctor.reasoner],
            ['SHACL engine', doctor.shaclEngine],
        ]) {
            if (
                engine?.availability !== 'available' ||
                engine.selfTest?.status !== 'passed' ||
                engine.actualPlatformPackage !== engine.expectedPlatformPackage ||
                engine.actualPlatformPackage === 'source-build'
            ) {
                throw new Error(`erden doctor did not verify the ${name}: ${JSON.stringify(engine)}`);
            }
        }
        if (doctor.outcome !== 'passed') {
            throw new Error(`erden doctor failed: ${JSON.stringify(doctor)}`);
        }
        erden(root, ['init', 'project', '--json'], home, temporary);
        erden(root, ['check', 'demo', '--json'], home, temporary);
        const count = smokeQuery((args) => erden(root, args, home, temporary), temporary);
        erden(root, ['pack', '0.0.1', 'demo', '--json'], home, temporary);
        return {
            doctor: 'passed',
            reasoner: { package: doctor.reasoner.actualPlatformPackage, digest: doctor.reasoner.digest },
            shaclEngine: { package: doctor.shaclEngine.actualPlatformPackage, digest: doctor.shaclEngine.digest },
            init: 'passed',
            check: 'passed',
            query: { triples: count },
            pack: 'passed',
            ...(front === undefined ? {} : { frontChecks: front }),
        };
    } finally {
        rmSync(temporary, { recursive: true, force: true, maxRetries: 5 });
    }
}

/** The exit status of the stand-in lib/erden-node of `unreachableNodeTree`. */
export const UNREACHABLE_NODE_STATUS = 97;

/**
 * A copy of the tree at `root`, under `directory`, whose lib/erden-node only says it ran and fails: a command its
 * bin/erden hands off fails there, so a command that succeeds there was answered by the front.
 */
export function unreachableNodeTree(root, directory) {
    const copy = join(directory, 'unreachable-node-tree');
    cpSync(root, copy, { recursive: true, verbatimSymlinks: true });
    const node = join(copy, 'lib', 'erden-node');
    rmSync(node);
    writeFileSync(
        node,
        `#!/bin/sh\necho 'lib/erden-node ran: the front handed the command off' >&2\nexit ${String(UNREACHABLE_NODE_STATUS)}\n`,
        { mode: 0o755 },
    );
    return copy;
}

/**
 * The front's checks (Unix): its help and version are the single executable's, and with `nativeFixture` it answers the
 * native check itself (from `unreachableNodeTree`, where a run handed to Node.js fails) with the single executable's
 * report.
 */
function frontSmoke(root, home, directory, help, nativeFixture) {
    if (erden(root, ['help'], home, directory, 'erden-node') !== help) {
        throw new Error("bin/erden help is not the single executable's help");
    }
    const version = erden(root, ['--version'], home, directory);
    if (erden(root, ['--version'], home, directory, 'erden-node') !== version) {
        throw new Error("bin/erden --version is not the single executable's version");
    }
    if (nativeFixture === undefined) {
        return { help: 'matches', version: 'matches' };
    }
    const project = join(directory, 'native-check');
    cpSync(nativeFixture, project, { recursive: true });
    const flags = { ERDEN_FUTURE_FLAGS: NATIVE_CHECK_FLAGS };
    const unreachable = unreachableNodeTree(root, directory);
    const native = erden(unreachable, ['check', project, '--json'], home, directory, 'erden', flags);
    const node = erden(root, ['check', project, '--json'], home, directory, 'erden-node', flags);
    if (native !== node) {
        throw new Error(
            `The front's native check printed ${native.slice(0, 2000)}, the single executable ${node.slice(0, 2000)}`,
        );
    }
    // A second run: the engines' recorded verification (no hash) and the native check's cache.
    const warm = erden(unreachable, ['check', project, '--json'], home, directory, 'erden', flags);
    if (warm !== native) {
        throw new Error('A second native check printed another report');
    }
    // The shipped default: no flag set, the native check is on, and the front answers it with the same report.
    const byDefault = erden(unreachable, ['check', project, '--json'], home, directory, 'erden');
    if (byDefault !== native) {
        throw new Error("The front's default check did not print the native check's report");
    }
    return { help: 'matches', version: 'matches', nativeCheck: 'matches', defaultCheck: 'native' };
}

/** The query the smoke runs: every triple of the project, counted. */
export const SMOKE_QUERY = 'SELECT (COUNT(*) AS ?n) WHERE { ?s ?p ?o }\n';

/**
 * The triple count of a SPARQL JSON result of SMOKE_QUERY; throws unless it is a positive integer, as for the demo.
 */
export function smokeQueryCount(text) {
    const count = Number(JSON.parse(text).results?.bindings?.[0]?.n?.value);
    if (!Number.isInteger(count) || count <= 0) {
        throw new Error(`erden query did not count the demo's triples: ${text.slice(0, 2000)}`);
    }
    return count;
}

/** Runs `erden query` on `demo` under `directory` with `run(args)`, which returns stdout; returns the count. */
function smokeQuery(run, directory) {
    const file = join(directory, 'smoke-query.rq');
    writeFileSync(file, SMOKE_QUERY);
    return smokeQueryCount(run(['query', 'demo', '--file', file, '--sparql-json']));
}
