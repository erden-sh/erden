#!/usr/bin/env node
// The reference session for bench/cli/diff.mjs: one command of the Node.js CLI with the telemetry and update-notice
// session of a release install, as the release single executable runs it (sea.ts `runCommand`), for an archive at
// ERDEN_REFERENCE_ROOT. The background job is not started: its arguments, what a
// release single executable would be started with, are appended to ERDEN_JOB_RECORD one per line, as the stub
// `lib/erden-node` of the diff's release tree records the front's. Nothing is sent anywhere.
//
//   node bench/cli/session-reference.mjs <erden arguments...>
import { appendFileSync } from 'node:fs';
import { join } from 'node:path';

const REPO = join(import.meta.dirname, '../..');
const { cliUserAgent, cliVersion, stateDirectory } = await import(join(REPO, 'apps/cli/dist/installation.js'));
const { CLI_EXIT, nodeCliRuntime, runCli } = await import(join(REPO, 'apps/cli/dist/main.js'));
const { backgroundArguments, beginSession } = await import(join(REPO, 'apps/cli/dist/session.js'));

const arguments_ = process.argv.slice(2);
const started = performance.now();
const version = cliVersion();
const session = beginSession(arguments_, {
    environment: process.env,
    platform: process.platform,
    arch: process.arch,
    version,
    userAgent: cliUserAgent(version),
    installation: { method: 'archive', root: process.env.ERDEN_REFERENCE_ROOT },
    stateDirectory: stateDirectory(process.env, process.platform),
    stdoutIsTty: process.stdout.isTTY === true,
    stderrIsTty: process.stderr.isTTY === true,
    stderr: (text) => process.stderr.write(text),
    now: () => Date.now(),
    spawnBackground: (job) => {
        appendFileSync(process.env.ERDEN_JOB_RECORD, `${backgroundArguments(job, true, '').join('\n')}\n`);
    },
});
let exitCode;
let checkPath;
try {
    exitCode = await runCli(arguments_, {
        ...nodeCliRuntime,
        recordCheckPath: (path) => {
            checkPath = path;
        },
    });
    process.exitCode = exitCode;
} catch {
    process.stderr.write('Erden could not start [CLI_OPERATIONAL_FAILURE]\n');
    process.exitCode = CLI_EXIT.operational;
}
session.finish(exitCode, performance.now() - started, checkPath);
