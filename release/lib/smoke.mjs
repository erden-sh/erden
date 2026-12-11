// Runs an unpacked CLI archive as a user would: `den help` must print what `erden help` does, `erden doctor` must report both engines verified against their pins
// (installed platform packages, self-tests passed), `erden init` must create a project, and `erden check`,
// `erden query` (the local SPARQL engine, whose Worker loads its module from lib/) and `erden pack` must pass on a copy
// of examples/erden-demo. Everything runs with a temporary home, so nothing is
// written into the archive tree or the user's directories.
import { spawnSync } from 'node:child_process';
import { cpSync, mkdtempSync, realpathSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';

function erden(root, args, home, cwd, name = 'erden') {
    const windows = process.platform === 'win32';
    // DO_NOT_TRACK: a smoke run never sends telemetry.
    const env = {
        ...process.env,
        HOME: home,
        USERPROFILE: home,
        XDG_CONFIG_HOME: join(home, '.config'),
        DO_NOT_TRACK: '1',
    };
    delete env.ERDEN_REASONER_BIN;
    // erden is the single executable (erden.exe on Windows); den runs it (den.cmd on Windows, through cmd.exe).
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
            : spawnSync(join(root, 'bin', windows ? 'erden.exe' : name), args, {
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
export function smokeTest(root, demo) {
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
        };
    } finally {
        rmSync(temporary, { recursive: true, force: true, maxRetries: 5 });
    }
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
