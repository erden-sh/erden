// The native gate: `erden-gate`, the in-process Rust build of `erden check` for the projects it covers (one ontology
// layer set, Turtle shapes, asserted competency questions, no dependencies). The CLI runs it for `erden check-native`
// and, when the `nativeGate` future flag is on (the default from Erden 0.4.0), for `erden check`. Its report is the
// legacy check's report except for the fields that name the executing tool.
//
// Fallback rules (what `erden check` does with the flag on):
// - the gate is not available here (no binary, or a runtime its engine pins do not cover): the legacy check, with one
//   note on standard error when the flag was set on (by ERDEN_FUTURE_FLAGS or the manifest), silently under the
//   default;
// - the gate refuses the project as outside what it checks, or cannot finish it (`NATIVE_GATE_UNSUPPORTED`): the
//   legacy check, which is the reference, with the same note rule;
// - the gate refuses because an engine is missing, altered or not the pinned identity (`NATIVE_GATE_INTEGRITY`), or it
//   fails in any way it did not classify: the failure surfaces and nothing else runs.
import { spawn } from 'node:child_process';
import { existsSync, realpathSync, statSync } from 'node:fs';
import { basename, dirname, isAbsolute, join } from 'node:path';

import { Effect } from 'effect';

import {
    decodeCheckProjectReport,
    FUTURE_FLAG_DEFAULTS,
    KNOWN_FUTURE_FLAGS,
    nodeCurrentToolchainService,
    type CheckProjectReport,
    type KnownFutureFlag,
    type LoadedManifestV1,
} from '@erden/contracts';
import {
    DEFAULT_REASONER_LIMITS,
    qualifiedEngineRuntimeKey,
    REASONER_LIMIT_ENVIRONMENT_NAMES,
    resolveQualifiedEnginePaths,
    SHACL_WALL_TIME_VARIABLE,
    type ReasonerLimits,
} from '@erden/ontology';

import { loadManifest } from '../manifest/index.js';
import {
    nodeProjectDependencyStateService,
    type ProjectDependencyStateServiceShape,
} from '../project-dependency-state/index.js';

/** An absolute path to an `erden-gate` binary; it wins over every other place the CLI looks. */
export const NATIVE_GATE_ENVIRONMENT = 'ERDEN_NATIVE_GATE' as const;

/** Future flags turned on (or off) for this process: `nativeGate`, `nativeGate=true`, `nativeGate=false`, comma-separated. */
export const FUTURE_FLAGS_ENVIRONMENT = 'ERDEN_FUTURE_FLAGS' as const;

/**
 * The future flags this CLI acts on: the manifest's known flags. Any other name is accepted and ignored, so a newer
 * project still checks (`erden lint` warns about it as `erden/unknown-future-flag`).
 */
export const FUTURE_FLAGS = KNOWN_FUTURE_FLAGS;
export type FutureFlag = KnownFutureFlag;

/**
 * The runtimes the gate's compiled-in engine pins cover (native-gate/src/pins.rs), the same as the targets whose native
 * front runs the native check (scripts/lib/native-check-targets.mjs), as `qualifiedEngineRuntimeKey` names them.
 */
export const NATIVE_GATE_RUNTIMES: ReadonlyArray<string> = Object.freeze([
    'linux-x64-gnu',
    'linux-arm64-gnu',
    'linux-x64-musl',
    'linux-arm64-musl',
    'darwin-arm64',
]);

/** Whether the gate runs on the runtime `runtimeKey` names. */
export function nativeGateRunsOn(runtimeKey: string | undefined): boolean {
    return runtimeKey !== undefined && NATIVE_GATE_RUNTIMES.includes(runtimeKey);
}

/** The manifest file name the gate reads; other formats and names run the legacy check. */
export const NATIVE_GATE_MANIFEST = 'erden.config.json' as const;

/** The tags `erden-gate` prints after a refusal's message on standard error. */
const UNSUPPORTED_TAG = '[NATIVE_GATE_UNSUPPORTED]';

export class FutureFlagSettingError extends Error {
    constructor(message: string) {
        super(message);
        this.name = 'FutureFlagSettingError';
    }
}

/** A project's manifest as far as future flags go: its `futureFlags` map. */
export interface FutureFlagSource {
    readonly futureFlags?: Readonly<Record<string, boolean>>;
}

/**
 * The manifest `erden check` would read (from `from` upward, or `manifestPath`), as far as future flags go, or
 * undefined when there is none or it does not parse. The check itself reports a manifest that is missing or invalid;
 * this only answers which flags it sets.
 */
export function projectFutureFlags(from: string, manifestPath: string | undefined): FutureFlagSource | undefined {
    try {
        return loadManifest({ from, ...(manifestPath === undefined ? {} : { explicitPath: manifestPath }) }).manifest;
    } catch {
        return undefined;
    }
}

/** A future flag's value for this run, and whether something set it or it is the flag's default. */
export interface FutureFlagSetting {
    readonly on: boolean;
    /** `environment` or `manifest` when that set the flag either way; `default` when neither did. */
    readonly source: 'environment' | 'manifest' | 'default';
}

/**
 * A future flag's value for this run. The environment (`ERDEN_FUTURE_FLAGS`) decides when it names the flag, either
 * way, so an operator can force it on or off; otherwise the project manifest's `futureFlags` does; otherwise the flag
 * has its default (`FUTURE_FLAG_DEFAULTS`). A value other than true or false in the environment is refused. `manifest`
 * may be a function, called only when the environment does not decide, so that a forced flag costs no manifest read.
 */
export function readFutureFlagSetting(
    flag: FutureFlag,
    options: {
        readonly environment: Readonly<Record<string, string | undefined>>;
        readonly manifest?: FutureFlagSource | (() => FutureFlagSource | undefined) | undefined;
    },
): FutureFlagSetting {
    const text = options.environment[FUTURE_FLAGS_ENVIRONMENT];
    if (text !== undefined && text.trim() !== '') {
        let found: boolean | undefined;
        for (const raw of text.split(',')) {
            const item = raw.trim();
            if (item === '') {
                continue;
            }
            const separator = item.indexOf('=');
            const name = separator === -1 ? item : item.slice(0, separator).trim();
            const value = separator === -1 ? 'true' : item.slice(separator + 1).trim();
            if (value !== 'true' && value !== 'false') {
                throw new FutureFlagSettingError(
                    `${FUTURE_FLAGS_ENVIRONMENT} sets ${JSON.stringify(name)} to ${JSON.stringify(value)}; a future flag is true or false`,
                );
            }
            if (name === flag) {
                found = value === 'true';
            }
        }
        if (found !== undefined) {
            return { on: found, source: 'environment' };
        }
    }
    const manifest = typeof options.manifest === 'function' ? options.manifest() : options.manifest;
    const set = manifest?.futureFlags?.[flag];
    return typeof set === 'boolean'
        ? { on: set, source: 'manifest' }
        : { on: FUTURE_FLAG_DEFAULTS[flag], source: 'default' };
}

/** Whether a future flag is on for this run: `readFutureFlagSetting(...).on`. */
export function readFutureFlag(flag: FutureFlag, options: Parameters<typeof readFutureFlagSetting>[1]): boolean {
    return readFutureFlagSetting(flag, options).on;
}

/**
 * How to start a gate that is not an `erden-gate` executable of its own: the arguments before the gate's, and the
 * variables added to its environment.
 */
export interface NativeGateLaunch {
    readonly arguments: ReadonlyArray<string>;
    readonly variables: Readonly<Record<string, string>>;
}

/** A gate to run: its executable and, for the native front (`bundledNativeGate`), how to start it as the gate. */
export interface NativeGateCommand {
    readonly path: string;
    readonly launch?: NativeGateLaunch;
}

export type NativeGateLookup =
    | ({ readonly kind: 'found'; readonly source: 'environment' | 'checkout' | 'package' } & NativeGateCommand)
    | { readonly kind: 'absent'; readonly reason: string };

/**
 * How the Node.js CLI starts the native front as its gate (native-cli/src/gate_launch.rs): this argument before the
 * gate's own, and this variable set to `1`.
 */
export const FRONT_GATE_LAUNCH: NativeGateLaunch = Object.freeze({
    arguments: Object.freeze(['--erden-internal-gate']),
    variables: Object.freeze({ ERDEN_INTERNAL_GATE: '1' }),
});

export interface NativeGateLocateOptions {
    readonly environment: Readonly<Record<string, string | undefined>>;
    /** Where the search for a source checkout starts; the running script's directory by default. */
    readonly from?: string;
    /** This runtime's engine key; `qualifiedEngineRuntimeKey()` by default. */
    readonly runtimeKey?: string | undefined;
    /** The gate an installed CLI ships, when it ships one; see `bundledNativeGate`. */
    readonly bundled?: () => NativeGateCommand | undefined;
}

function isFile(path: string): boolean {
    try {
        return statSync(path).isFile();
    } catch {
        return false;
    }
}

/**
 * The directory of the script this process runs: `apps/cli/dist` in a source checkout. A single executable has no
 * script there, so the search finds nothing and the bundled lookup decides.
 */
function scriptDirectory(): string | undefined {
    const script = process.argv[1];
    if (script === undefined || script === '' || !isAbsolute(script)) {
        return undefined;
    }
    try {
        return dirname(realpathSync(script));
    } catch {
        return undefined;
    }
}

/** `native-gate/target/release/erden-gate` of the Erden source checkout that holds `from`, when it was built. */
function checkoutNativeGate(from: string | undefined): string | undefined {
    let directory = from;
    while (directory !== undefined) {
        if (existsSync(join(directory, 'native-gate', 'Cargo.toml'))) {
            const binary = join(directory, 'native-gate', 'target', 'release', 'erden-gate');
            return isFile(binary) ? binary : undefined;
        }
        const parent = dirname(directory);
        directory = parent === directory ? undefined : parent;
    }
    return undefined;
}

/**
 * The gate an installed CLI ships: its native front. A Unix release keeps the single executable that runs this CLI at
 * `<root>/lib/erden-node` and the front at `<root>/bin/erden` (apps/cli/src/installation.ts), and on each runtime of
 * `NATIVE_GATE_RUNTIMES` the front links the gate and answers as `erden-gate` when started with `FRONT_GATE_LAUNCH`. Anywhere else (a
 * source checkout, an archive without a front) there is none.
 */
export function bundledNativeGate(
    executable: string = process.execPath,
    exists: (path: string) => boolean = isFile,
): NativeGateCommand | undefined {
    if (!isAbsolute(executable) || basename(executable) !== 'erden-node' || basename(dirname(executable)) !== 'lib') {
        return undefined;
    }
    const front = join(dirname(dirname(executable)), 'bin', 'erden');
    return exists(front) ? { path: front, launch: FRONT_GATE_LAUNCH } : undefined;
}

/** This runtime's engine key (`linux-x64-gnu`, ...); the gate runs only on `NATIVE_GATE_RUNTIMES`. */
export function nativeGateRuntimeKey(): string | undefined {
    return qualifiedEngineRuntimeKey();
}

/** Where the native gate is: `ERDEN_NATIVE_GATE`, else a source checkout's release build, else the bundled one. */
export function locateNativeGate(options: NativeGateLocateOptions): NativeGateLookup {
    const runtimeKey = Object.hasOwn(options, 'runtimeKey') ? options.runtimeKey : qualifiedEngineRuntimeKey();
    if (!nativeGateRunsOn(runtimeKey)) {
        return {
            kind: 'absent',
            reason: `the native gate runs on ${NATIVE_GATE_RUNTIMES.join(', ')} only, not ${runtimeKey ?? 'this runtime'}`,
        };
    }
    const configured = options.environment[NATIVE_GATE_ENVIRONMENT];
    if (configured !== undefined && configured !== '') {
        if (!isAbsolute(configured)) {
            return { kind: 'absent', reason: `${NATIVE_GATE_ENVIRONMENT} is not an absolute path` };
        }
        return isFile(configured)
            ? { kind: 'found', path: configured, source: 'environment' }
            : { kind: 'absent', reason: `${NATIVE_GATE_ENVIRONMENT} names no file` };
    }
    const checkout = checkoutNativeGate(options.from ?? scriptDirectory());
    if (checkout !== undefined) {
        return { kind: 'found', path: checkout, source: 'checkout' };
    }
    const bundled = (options.bundled ?? bundledNativeGate)();
    if (bundled !== undefined && isFile(bundled.path)) {
        return { kind: 'found', ...bundled, source: 'package' };
    }
    return { kind: 'absent', reason: 'no erden-gate binary was found' };
}

/** Why the native gate cannot take this check as asked, or undefined when it can. */
export function nativeGateUnsupportedSettings(
    environment: Readonly<Record<string, string | undefined>>,
    limits: ReasonerLimits,
): string | undefined {
    const changed =
        limits.maxWallTimeMs !== DEFAULT_REASONER_LIMITS.maxWallTimeMs ||
        limits.maxInputAxioms !== DEFAULT_REASONER_LIMITS.maxInputAxioms ||
        limits.maxInferences !== DEFAULT_REASONER_LIMITS.maxInferences ||
        limits.maxRequestBytes !== DEFAULT_REASONER_LIMITS.maxRequestBytes ||
        environment.ERDEN_REASONER_MAX_MEMORY_BYTES !== undefined ||
        environment[SHACL_WALL_TIME_VARIABLE] !== undefined;
    return changed
        ? `the native gate runs with the default limits only (${[...REASONER_LIMIT_ENVIRONMENT_NAMES, SHACL_WALL_TIME_VARIABLE].join(', ')} unset)`
        : undefined;
}

/**
 * Why the gate cannot run in this environment, or undefined when it can. The gate keeps its engine pin digests and its
 * state in a cache directory (`$XDG_CACHE_HOME`, else `$HOME/.cache`) and refuses as an integrity failure without one,
 * so a run with neither (such as `env -i erden check`) is left to the legacy check.
 */
export function nativeGateMissingCache(environment: Readonly<Record<string, string | undefined>>): string | undefined {
    const cache = environment.XDG_CACHE_HOME;
    const home = environment.HOME;
    const usable = cache === undefined ? home !== undefined && isAbsolute(home) : isAbsolute(cache);
    return usable ? undefined : 'the native gate needs a cache directory (an absolute XDG_CACHE_HOME or HOME)';
}

/**
 * The project directory the gate reads, or why the gate may not check this project. The project goes through the same
 * inspection the legacy check starts with (manifest and lock file modes, no symbolic links or residues, a canonical
 * lock that is current for this toolchain), so the gate never passes a project the legacy check refuses before it
 * reasons; anything refused here runs the legacy check, which reports it.
 */
export async function nativeGateProject(
    from: string,
    manifestPath: string | undefined,
    projectState: Pick<ProjectDependencyStateServiceShape, 'inspect'> = nodeProjectDependencyStateService,
): Promise<
    | { readonly kind: 'project'; readonly root: string; readonly manifest: LoadedManifestV1['manifest'] }
    | { readonly kind: 'unsupported'; readonly reason: string }
> {
    let state;
    try {
        const toolchain = await Effect.runPromise(nodeCurrentToolchainService.inspect());
        state = await Effect.runPromise(
            projectState.inspect({
                from,
                ...(manifestPath === undefined ? {} : { explicitPath: manifestPath }),
                toolchain,
            }),
        );
    } catch {
        return { kind: 'unsupported', reason: 'the project manifest or lock is not one the check accepts as it is' };
    }
    if (basename(state.project.filePath) !== NATIVE_GATE_MANIFEST) {
        return { kind: 'unsupported', reason: `the native gate reads ${NATIVE_GATE_MANIFEST} manifests only` };
    }
    if (state.lockInspection.status !== 'available') {
        return { kind: 'unsupported', reason: `erden.lock is ${state.lockInspection.status}` };
    }
    if (Object.keys(state.project.manifest.dependencies).length > 0) {
        return { kind: 'unsupported', reason: 'the native gate does not check dependencies' };
    }
    return { kind: 'project', root: state.project.projectRoot, manifest: state.project.manifest };
}

export type NativeGateOutcome =
    /** The gate checked the project: exit 0 (passed) or 1 (did not pass), and its report. */
    | { readonly kind: 'report'; readonly report: CheckProjectReport }
    /** The project is outside what the gate checks, or the gate could not finish it. The legacy check may run. */
    | { readonly kind: 'unsupported'; readonly reason: string }
    /** The gate refused for the engines' integrity, or failed in a way it did not classify. This must surface. */
    | { readonly kind: 'refused'; readonly reason: string };

export interface NativeGateRun {
    readonly status: number | null;
    readonly signal: string | null;
    readonly stdout: Buffer;
    readonly stderr: Buffer;
}

export type NativeGateSpawn = (
    command: string,
    arguments_: ReadonlyArray<string>,
    environment: Readonly<Record<string, string | undefined>>,
) => Promise<NativeGateRun>;

export async function nodeNativeGateSpawn(
    command: string,
    arguments_: ReadonlyArray<string>,
    environment: Readonly<Record<string, string | undefined>>,
): Promise<NativeGateRun> {
    return await new Promise<NativeGateRun>((resolvePromise, reject) => {
        const child = spawn(command, [...arguments_], {
            env: environment,
            stdio: ['ignore', 'pipe', 'pipe'],
            windowsHide: true,
        });
        const stdout: Buffer[] = [];
        const stderr: Buffer[] = [];
        child.stdout.on('data', (chunk: Buffer) => stdout.push(chunk));
        child.stderr.on('data', (chunk: Buffer) => stderr.push(chunk));
        child.on('error', reject);
        child.on('close', (status, signal) => {
            resolvePromise({ status, signal, stdout: Buffer.concat(stdout), stderr: Buffer.concat(stderr) });
        });
    });
}

function firstLine(bytes: Buffer): string {
    const text = bytes.toString('utf8').split('\n')[0]?.trim() ?? '';
    return text.length > 300 ? `${text.slice(0, 300)}...` : text;
}

/**
 * Runs `erden-gate check <root> --offline --json --reasoner <path> --shacl <path>` with the engines this CLI resolves
 * and verifies for its own checks. The gate holds them to its compiled-in pins again; a CLI test keeps those pins
 * equal to the distribution pins.
 */
export async function runNativeGate(input: {
    readonly gate: string;
    /** How to start the gate when it is the native front (`NativeGateCommand.launch`). */
    readonly launch?: NativeGateLaunch;
    readonly root: string;
    readonly environment: Readonly<Record<string, string | undefined>>;
    readonly spawn?: NativeGateSpawn;
    readonly engines?: () => Readonly<{ reasoner: string; shacl: string }>;
}): Promise<NativeGateOutcome> {
    const engines = (input.engines ?? resolveQualifiedEnginePaths)();
    let run: NativeGateRun;
    try {
        run = await (input.spawn ?? nodeNativeGateSpawn)(
            input.gate,
            [
                ...(input.launch?.arguments ?? []),
                'check',
                input.root,
                '--offline',
                '--json',
                '--reasoner',
                engines.reasoner,
                '--shacl',
                engines.shacl,
            ],
            input.launch === undefined ? input.environment : { ...input.environment, ...input.launch.variables },
        );
    } catch (cause) {
        return {
            kind: 'refused',
            reason: `the native gate could not start (${cause instanceof Error ? cause.message : String(cause)})`,
        };
    }
    if (run.status === 0 || run.status === 1) {
        let report: CheckProjectReport;
        try {
            report = decodeCheckProjectReport(JSON.parse(run.stdout.toString('utf8')));
        } catch {
            return { kind: 'refused', reason: 'the native gate wrote a report that is not a valid check report' };
        }
        if ((report.outcome === 'passed') !== (run.status === 0)) {
            return { kind: 'refused', reason: "the native gate's exit code does not match its report" };
        }
        return { kind: 'report', report };
    }
    const message = firstLine(run.stderr);
    if (run.status === 3 && message.endsWith(UNSUPPORTED_TAG)) {
        return { kind: 'unsupported', reason: message.slice(0, -UNSUPPORTED_TAG.length).trim() };
    }
    const exit = run.status === null ? `signal ${run.signal ?? 'unknown'}` : `exit ${String(run.status)}`;
    return { kind: 'refused', reason: message === '' ? `the native gate failed (${exit})` : `${message} (${exit})` };
}
