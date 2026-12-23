// The entry of the single executable application each release archive ships as bin/erden (release/lib/bundle.mjs
// bundles it with Node.js), and the command run both entries share (bin.ts runs the same one from source). A command
// runs inside the session of session.ts: the one-time telemetry notice before it, and after it the event, the update
// notice and the background job that sends them. When session.ts started this executable to run that background job,
// the executable runs the job instead of a command: in a single executable `process.execPath` is the CLI itself, so it
// cannot be handed background.js as a script.
import { isSea } from 'node:sea';

import { setRegistryUserAgent } from '@erden/client';

import { runBackgroundJob } from './background.js';
import { cliUserAgent, cliVersion, nodeInstallation, stateDirectory } from './installation.js';
import { CLI_EXIT, nodeCliRuntime, runCli } from './main.js';
import {
    BACKGROUND_JOB_ARGUMENT,
    beginSession,
    spawnNodeBackground,
    type Session,
    type SessionDependencies,
} from './session.js';
import type { TelemetryCheckPath } from './telemetry.js';

/** What a command runs with: the session around it, the CLI, and where a crash is reported. */
export interface CommandEntry {
    /** What the session reads and writes, made as the command starts; if this throws, the command runs without one. */
    readonly session: () => SessionDependencies;
    /** Runs the command; it tells `telemetry` which path answered `erden check`. */
    readonly run: (arguments_: ReadonlyArray<string>, telemetry?: CommandTelemetry) => Promise<number>;
    readonly stderr: (text: string) => void;
    /** A monotonic clock in milliseconds, for the command's duration. */
    readonly clock: () => number;
}

/** What a command reports for its telemetry event besides its exit code. */
export interface CommandTelemetry {
    readonly recordCheckPath: (path: TelemetryCheckPath) => void;
    /** The session's `counted`: false when there is no session. */
    readonly counted: boolean;
}

/**
 * This process's command entry: the CLI with the process's environment, terminals, state directory and installation.
 * `overrides` replaces parts of the session's dependencies (tests only).
 */
export function nodeCommandEntry(overrides: Partial<SessionDependencies> = {}): CommandEntry {
    return Object.freeze({
        session(): SessionDependencies {
            const version = cliVersion();
            const userAgent = cliUserAgent(version);
            setRegistryUserAgent(userAgent);
            return {
                environment: process.env,
                platform: process.platform,
                arch: process.arch,
                version,
                userAgent,
                installation: nodeInstallation(version),
                stateDirectory: stateDirectory(process.env, process.platform),
                stdoutIsTty: process.stdout.isTTY,
                stderrIsTty: process.stderr.isTTY,
                stderr: (text: string) => {
                    process.stderr.write(text);
                },
                now: () => Date.now(),
                spawnBackground: spawnNodeBackground,
                ...overrides,
            };
        },
        run: async (arguments_: ReadonlyArray<string>, telemetry?: CommandTelemetry) =>
            await runCli(
                [...arguments_],
                telemetry === undefined
                    ? nodeCliRuntime
                    : { ...nodeCliRuntime, recordCheckPath: telemetry.recordCheckPath, countedRun: telemetry.counted },
            ),
        stderr: (text: string) => {
            process.stderr.write(text);
        },
        clock: () => performance.now(),
    });
}

/**
 * Runs one command inside its session and returns the process's exit code. The session never changes the command's
 * result: when it cannot start, the command runs without it, and a command that throws exits as an operational failure
 * and counts as a crash.
 */
export async function runCommand(arguments_: ReadonlyArray<string>, entry: CommandEntry): Promise<number> {
    const started = entry.clock();
    let session: Session | undefined;
    try {
        session = beginSession(arguments_, entry.session());
    } catch {
        session = undefined;
    }
    let exitCode: number | undefined;
    let processExitCode: number;
    let checkPath: TelemetryCheckPath | undefined;
    try {
        exitCode = await entry.run(arguments_, {
            recordCheckPath: (path) => {
                checkPath = path;
            },
            counted: session?.counted ?? false,
        });
        processExitCode = exitCode;
    } catch {
        entry.stderr('Erden could not start [CLI_OPERATIONAL_FAILURE]\n');
        processExitCode = CLI_EXIT.operational;
    }
    session?.finish(exitCode, entry.clock() - started, checkPath);
    return processExitCode;
}

export async function runSingleExecutable(
    argv: readonly string[],
    sea: boolean = isSea(),
    entry: CommandEntry = nodeCommandEntry(),
): Promise<void> {
    if (sea && argv[0] === BACKGROUND_JOB_ARGUMENT) {
        // Never a session: the job is not a command, and one would queue an event and start another job.
        try {
            await runBackgroundJob(argv[1]);
        } catch {
            // Nothing to report to: the command this follows has exited.
        }
        return;
    }
    process.exitCode = await runCommand(argv, entry);
}

if (isSea()) {
    void runSingleExecutable(process.argv.slice(2));
}
