import { randomBytes } from 'node:crypto';
import { basename, resolve } from 'node:path';

import { Effect } from 'effect';

import {
    beginCliDeviceLogin,
    deleteStoredCliCredentialRevision,
    exchangeCliDeviceLogin,
    readStoredCliCredential,
    revokeCliDeviceCredential,
    RegistryClientError,
    writeStoredCliCredential,
    type ClientDeviceChallenge,
    type ClientDeviceExchange,
    type StoredCliCredential,
    type StoredCliCredentialRevision,
} from '@erden/client';
import {
    CheckProjectOperationalError,
    declareErdenToolsVersion,
    DEVICE_LOGIN_LIMITS,
    encodeCheckProjectReport,
    type CheckProjectReport,
    type ManifestSerializationFormat,
    isCanonicalOntologyIri,
    isScopedAlias,
    normalizeRegistryOrigin,
    ManifestNotFoundError,
} from '@erden/contracts';
import {
    DoctorOperationalError,
    LintProjectError,
    InitProjectError,
    InstallProjectError,
    ProjectDependenciesError,
    ProjectPathError,
    PackProjectError,
    isPackProjectError,
    StoreMaintenanceError,
    isStoreMaintenanceError,
    StorePathError,
    encodeDoctorReport,
    encodeLintReport,
    encodeInitProjectReport,
    encodeInstallProjectReport,
    encodeProjectDependenciesReport,
    encodeProjectDependencyUpdateReport,
    encodeProjectPathReport,
    encodePackProjectReport,
    encodeStorePruneReport,
    encodeStoreStatusReport,
    encodeStorePathReport,
    nodeCheckProjectService,
    nodeQueryProjectService,
    runLocalQuery,
    runLocalQueries,
    type QueryProjectServiceShape,
    nodeDoctorService,
    nodeLintProjectService,
    nodeInitProjectService,
    makeNodeInstallProjectServiceFromReleaseIndex,
    makeNodeProjectDependenciesServiceFromReleaseIndex,
    nodeProjectPathService,
    nodePackProjectService,
    nodeStoreMaintenanceService,
    nodeStorePathService,
    renderCheckProjectError,
    renderCheckProjectReport,
    renderDoctorError,
    renderDoctorReport,
    renderLintError,
    renderLintReport,
    renderInitProjectError,
    renderInitProjectReport,
    renderInstallProjectError,
    renderInstallProjectReport,
    renderProjectDependenciesError,
    renderProjectDependenciesReport,
    renderProjectDependencyUpdateError,
    renderProjectDependencyUpdateReport,
    renderProjectPathError,
    renderProjectPathReport,
    renderPackProjectError,
    renderPackProjectReport,
    renderStoreMaintenanceError,
    renderStorePruneReport,
    renderStoreStatusReport,
    STORE_PRUNE_REACQUISITION_WARNING,
    toolchainGuidance,
    renderStorePathError,
    renderStorePathReport,
    type CheckProjectServiceShape,
    type DoctorServiceShape,
    type LintProjectServiceShape,
    type InitProjectServiceShape,
    type InstallProjectServiceShape,
    type ProjectDependenciesServiceShape,
    type ProjectPathServiceShape,
    type PackProjectServiceShape,
    type StoreMaintenanceServiceShape,
    type StorePathServiceShape,
    isProjectDependenciesError,
    DEFAULT_REGISTRY_ORIGIN,
    parseAddDependencySpec,
    loadManifest,
    parseReasonerLimits,
    ReasonerLimitSettingError,
    type ReasonerLimits,
    FutureFlagSettingError,
    locateNativeGate,
    NATIVE_GATE_MANIFEST,
    nativeGateProject,
    nativeGateMissingCache,
    nativeGateUnsupportedSettings,
    projectFutureFlags,
    readFutureFlagSetting,
    runNativeGate,
    type NativeGateLaunch,
    type NativeGateLookup,
    type NativeGateOutcome,
} from '@erden/project';

import { COMPLETION_SHELLS, completionScript } from './completions.js';
import { cliUserAgent, cliVersion, nodeInstallation, stateDirectory, type Installation } from './installation.js';
import type { CliLocalQueryRuntime } from './local-query.js';
import {
    nodeCliQueryRuntime,
    readCliQueryFile,
    readCliQueryStdin,
    runQueryCommand,
    type CliQueryRuntime,
} from './query.js';
import { checkReportFailureCodes, writeCliFailure, type CliFailure } from './recovery.js';
import {
    CliRegistryUsageError,
    REGISTRY_ORIGIN_USAGE,
    RegistryWebsiteError,
    isErdenWebsiteOrigin,
    makeNodeCliDependencyRegistryComposition,
    nodeCliPublicationRuntime,
    projectRegistryOrigin,
    renderRegistryWebsiteError,
    runPublicationCommand,
    runPublishCommand,
    typedRegistryOrigin,
    type CliPublicationRuntime,
} from './registry.js';
import {
    TELEMETRY_DOCS_URL,
    describeReason,
    interactiveRun,
    newTelemetryState,
    readTelemetryState,
    telemetryStatePath,
    telemetryStatus,
    writeTelemetryState,
    type Environment,
    type TelemetryCheckPath,
} from './telemetry.js';
import {
    UpgradeError,
    nodeLibc,
    nodePathExists,
    nodeRunInstaller,
    nodeTemporaryDirectory,
    runUpgrade,
    type CliUpgradeRuntime,
} from './upgrade.js';

export type { CliPublicationRuntime } from './registry.js';
export type { CliQueryRuntime } from './query.js';
export type { CliLocalQueryRuntime } from './local-query.js';
export type { CliUpgradeRuntime } from './upgrade.js';

export const CLI_EXIT = Object.freeze({
    success: 0,
    semanticFailure: 1,
    usage: 2,
    operational: 3,
    /** An answer that is labeled partial: some of what it should cover was unavailable (`erden query`). */
    partial: 4,
} as const);

export const CLI_HELP = `Erden CLI: check, package, and publish ontologies (also available as den)

Usage:
  erden init <dir> [--format <json|jsonc|yml|yaml|toml>] [--canonical-iri <iri>] [--alias <@scope/name>] [--owned-prefix <iri>]... [--json]
  erden check [project-dir] [--config <file>] [--offline] [--json]
  erden check-native [project-dir] [--config <erden.config.json>] [--offline] [--json]
  erden lint [project-dir] [--config <file>] [--release-version <version>] [--json]
  erden install [project-dir] [--config <file>] [--offline] [--frozen-lockfile] [--json]
  erden add <identifier>@<range> [--config <file>] [--json]
  erden remove <identifier> [--config <file>] [--json]
  erden update [identifier] [--config <file>] [--json]
  erden pack <version> [project-dir] [--config <file>] [--output <file>] [--json]
  erden publish <version> [project-dir] [--config <file>] [--output <file>] [--create [--visibility public|private] [--yes]] [--no-wait] [--json]
  erden publication <attempt-id> [--registry <origin>] [--wait] [--report] [--json]
  erden query [project-dir] (--file <path> | --stdin | --questions [<id-or-path>...]) [--config <file>] [--regime <asserted|entailed>] [--json | --sparql-json | --csv | --tsv] [--timeout <seconds>] [--allow-incomplete] [--registry-compatible] [--offline]
  erden query <identifier>@<version> (--file <path> | --stdin) [--registry <origin>] [--json | --sparql-json]
  erden path <layer> [--config <file>] [--json]
  erden store path [--json]
  erden store status [--json]
  erden store prune [--dry-run] [--json]
  erden doctor [--json]
  erden login [--registry <origin>]
  erden logout [--registry <origin>]
  erden upgrade [--channel <stable|canary>] [--check]
  erden telemetry <status|enable|disable>
  erden completions <bash|zsh|fish|powershell>
  erden help
  erden --version

Use den in place of erden for any command.
Docs: https://erden.sh
Registry: https://registry.erden.sh, unless --registry or the nearest project's manifest names another.
  https://erden.sh is the website, not the registry: --registry https://erden.sh means https://registry.erden.sh.

Package output (pack, publish):
  --output <file> must name a file ending in .erdenpkg outside the project directory; its folder may hold any number
  of other files. Without it, pack writes <scope>-<name>-<version>.erdenpkg to the folder that holds the project.

Local query:
  erden query [project-dir] runs full SPARQL 1.1 (no SERVICE, no updates) over the project and its installed
  dependencies, on this machine. Answers are entailed (what the files imply under Erden's reasoner) when the
  project's reasoning succeeds, else asserted (what the files say), and always say which, and whether anything was
  left out. Exit codes: 0 answered and complete, 1 query refused, 2 usage, 3 could not complete, 4 answered but
  partial (--allow-incomplete makes it 0). --questions runs the project's competency questions, or those named,
  without the rest of the check: exit 1 when one fails its expectation. A query the registry's query language refuses gets a warning;
  --registry-compatible refuses it instead. Inferences are cached in ~/.cache/erden (XDG_CACHE_HOME).

Registry transport:
  Add, install, login, logout, publish, publication status, and query use one origin-scoped credential when present.
  Query text is read only from a file or standard input, never from the command line.

Packaging lint (lint):
  Named rules about the package rather than the ontology's logic: imports without a declared dependency, unused
  dependencies, the ontology IRI, owned prefixes, prefixes, LICENSE and NOTICE. It needs no reasoner and no network.
  A registry can run the same rules at publication: it records the findings, and refuses a package with errors only
  where it enforces them. Set a rule to "off", "warn" or "error" under lint.rules in the manifest. A package lists
  other IRIs it is imported by under provides; a project allows one import no dependency can satisfy, with its
  reason, under lint.allowedImports. Exit code 1 means at least one error.

Native gate:
  By default, erden check uses the native gate (erden-gate) where it can, and runs the full check where it cannot:
  no gate on this system, or a project outside what the gate checks. An engine integrity refusal is never retried.
  Turn this off (the nativeGate future flag) in the manifest with "futureFlags": { "nativeGate": false } (CLI 0.4.0
  and newer), or for one run with ERDEN_FUTURE_FLAGS=nativeGate=false, which wins over the manifest. When the flag
  is set on explicitly (true in either place), a fallback writes one note on standard error. Use erden check-native
  to check with the native gate only; ERDEN_NATIVE_GATE names it, else a source checkout's release build is used,
  else the one a release ships in its native front (linux x64 and arm64, glibc and musl, and macOS arm64).

Reasoner limits (check):
  ERDEN_REASONER_MAX_WALL_TIME_MS, ERDEN_REASONER_MAX_INPUT_AXIOMS, ERDEN_REASONER_MAX_INFERENCES, and
  ERDEN_REASONER_MAX_REQUEST_BYTES (the request and its answer) set the reasoner budget. Set the same values as a
  registry to predict its publication verdict. ERDEN_REASONER_MAX_MEMORY_BYTES sets the most memory the reasoner
  may hold (4 GiB unless set).

Telemetry and updates:
  A release build sends anonymous usage data: each command's name, outcome and duration, the version, channel, OS,
  CPU architecture and a random install ID; never paths, names, IRIs, arguments or error text. Turn it off with
  erden telemetry disable, ERDEN_TELEMETRY_DISABLED=1 or DO_NOT_TRACK=1; it is off in CI. A daily update notice on
  terminals is hidden by ERDEN_NO_UPDATE_NOTIFIER=1. Details: ${TELEMETRY_DOCS_URL}
`;

export interface CliServices {
    readonly check: CheckProjectServiceShape;
    readonly init: InitProjectServiceShape;
    readonly doctor: DoctorServiceShape;
    /** Absent, the command uses the Node service. */
    readonly lint?: LintProjectServiceShape;
    readonly install: InstallProjectServiceShape;
    readonly dependencies: ProjectDependenciesServiceShape;
    readonly path: ProjectPathServiceShape;
    readonly pack: PackProjectServiceShape;
    readonly storePath: StorePathServiceShape;
    readonly storeMaintenance: StoreMaintenanceServiceShape;
}

export interface CliTextSink {
    readonly write: (text: string) => void;
}

export interface CliRuntime {
    readonly cwd: () => string;
    readonly stdout: CliTextSink;
    readonly stderr: CliTextSink;
    readonly services: CliServices;
    readonly authentication?: CliAuthenticationRuntime;
    readonly publication?: CliPublicationRuntime;
    readonly query?: CliQueryRuntime;
    readonly localQuery?: QueryProjectServiceShape;
    /** The process environment; only the documented `ERDEN_REASONER_MAX_*` settings are read from it. */
    readonly environment?: () => Readonly<Record<string, string | undefined>>;
    readonly telemetry?: CliTelemetryRuntime;
    readonly upgrade?: CliUpgradeRuntime;
    /** Finds and runs the native gate (`check-native`, and `check` with the nativeGate future flag). */
    readonly nativeGate?: CliNativeGateRuntime;
    /** Told which path answered `erden check`, for its telemetry event (session.ts); only `check` calls it. */
    readonly recordCheckPath?: (path: TelemetryCheckPath) => void;
    /**
     * Whether this run may be counted, from its session (session.ts `counted`): false on the notice's run, off a
     * terminal and with telemetry off. Without a session, upgrade decides from the settings and the terminals itself.
     */
    readonly countedRun?: boolean;
}

/** Where `erden telemetry` keeps its setting, and what decides it besides the setting. */
export interface CliTelemetryRuntime {
    readonly environment: Environment;
    readonly installation: Installation;
    /** The per-user state directory; undefined when the environment names no home. */
    readonly stateDirectory: string | undefined;
    /**
     * Whether standard output and standard error are both terminals. When false, `erden telemetry status` says that this
     * run sends nothing (session.ts `interactiveRun`); undefined says nothing about it.
     */
    readonly terminal?: boolean;
}

export interface CliAuthenticationRuntime {
    readonly begin: (registryOrigin: string, requestId: string, signal?: AbortSignal) => Promise<ClientDeviceChallenge>;
    readonly exchange: (
        registryOrigin: string,
        deviceSecret: string,
        signal?: AbortSignal,
    ) => Promise<ClientDeviceExchange>;
    readonly revoke: (registryOrigin: string, credential: string, signal?: AbortSignal) => Promise<void>;
    readonly read: (registryOrigin: string) => StoredCliCredentialRevision | null;
    readonly write: (value: StoredCliCredential) => StoredCliCredentialRevision;
    readonly remove: (revision: StoredCliCredentialRevision) => boolean;
    readonly requestId: () => string;
    readonly sleep: (milliseconds: number, signal?: AbortSignal) => Promise<void>;
    readonly now: () => number;
}

const nodeCliStdout: CliTextSink = Object.freeze({ write: (text: string) => process.stdout.write(text) });
const nodeCliStderr: CliTextSink = Object.freeze({ write: (text: string) => process.stderr.write(text) });
const nodeCliDependencyRegistry = makeNodeCliDependencyRegistryComposition(nodeCliStderr);

/** The telemetry runtime of this process, made on first use, so reading package.json never fails at import. */
/** A standard stream as far as telemetry asks: Node leaves `isTTY` undefined, not false, on a redirected stream. */
interface TelemetryStream {
    readonly isTTY?: boolean;
}

export function nodeTelemetryRuntime(
    streams: Readonly<{ stdout: TelemetryStream; stderr: TelemetryStream }> = process,
): CliTelemetryRuntime {
    return Object.freeze({
        environment: process.env,
        installation: nodeInstallation(cliVersion()),
        stateDirectory: stateDirectory(process.env, process.platform),
        terminal: streams.stdout.isTTY === true && streams.stderr.isTTY === true,
    });
}

/**
 * Whether this run may be counted: telemetry is on, as `erden telemetry status` would say, and a person is watching (both
 * streams a terminal, outside CI), as for every other command (docs/telemetry.md). Otherwise upgrade asks uncounted.
 */
function nodeTelemetryEnabled(): boolean {
    const runtime = nodeTelemetryRuntime();
    if (
        !interactiveRun({
            environment: runtime.environment,
            stdoutIsTty: process.stdout.isTTY,
            stderrIsTty: process.stderr.isTTY,
        })
    ) {
        return false;
    }
    const directory = runtime.stateDirectory;
    const state = directory === undefined ? null : readTelemetryState(telemetryStatePath(directory));
    return telemetryStatus(runtime.environment, state, runtime.installation, directory !== undefined).enabled;
}

function nodeUpgradeRuntime(): CliUpgradeRuntime {
    const version = cliVersion();
    return Object.freeze({
        version,
        platform: process.platform,
        arch: process.arch,
        libc: nodeLibc(),
        userAgent: cliUserAgent(version),
        installation: nodeInstallation(version),
        environment: process.env,
        telemetryEnabled: nodeTelemetryEnabled,
        fetch: async (input: string | URL | Request, init?: RequestInit) => await fetch(input, init),
        pathExists: nodePathExists,
        temporaryDirectory: nodeTemporaryDirectory,
        runInstaller: nodeRunInstaller,
    });
}

export const nodeCliRuntime: CliRuntime = Object.freeze({
    cwd: () => process.cwd(),
    stdout: nodeCliStdout,
    stderr: nodeCliStderr,
    services: Object.freeze({
        check: nodeCheckProjectService,
        init: nodeInitProjectService,
        doctor: nodeDoctorService,
        lint: nodeLintProjectService,
        install: makeNodeInstallProjectServiceFromReleaseIndex(
            nodeCliDependencyRegistry.releaseIndex,
            nodeCliDependencyRegistry.archives,
        ),
        dependencies: makeNodeProjectDependenciesServiceFromReleaseIndex(
            nodeCliDependencyRegistry.releaseIndex,
            nodeCliDependencyRegistry.archives,
        ),
        path: nodeProjectPathService,
        pack: nodePackProjectService,
        storePath: nodeStorePathService,
        storeMaintenance: nodeStoreMaintenanceService,
    }),
    authentication: Object.freeze({
        begin: async (registryOrigin: string, requestId: string, signal?: AbortSignal) =>
            await beginCliDeviceLogin(registryOrigin, requestId, undefined, signal),
        exchange: async (registryOrigin: string, deviceSecret: string, signal?: AbortSignal) =>
            await exchangeCliDeviceLogin(registryOrigin, deviceSecret, undefined, signal),
        revoke: async (registryOrigin: string, credential: string, signal?: AbortSignal) => {
            await revokeCliDeviceCredential(registryOrigin, credential, undefined, signal);
        },
        read: (registryOrigin: string) => readStoredCliCredential(registryOrigin),
        write: (value: StoredCliCredential) => writeStoredCliCredential(value),
        remove: (revision: StoredCliCredentialRevision) => deleteStoredCliCredentialRevision(revision),
        requestId: () => randomBytes(32).toString('base64url'),
        sleep: async (milliseconds: number, signal?: AbortSignal) => {
            await new Promise<void>((resolve, reject) => {
                function abort(): void {
                    clearTimeout(timer);
                    signal?.removeEventListener('abort', abort);
                    reject(new Error('Device login was cancelled'));
                }
                const timer = setTimeout(() => {
                    signal?.removeEventListener('abort', abort);
                    resolve();
                }, milliseconds);
                if (signal?.aborted === true) {
                    abort();
                } else {
                    signal?.addEventListener('abort', abort, { once: true });
                }
            });
        },
        now: () => Date.now(),
    }),
    publication: nodeCliPublicationRuntime,
    query: nodeCliQueryRuntime,
    localQuery: nodeQueryProjectService,
    environment: () => process.env,
    get telemetry() {
        return nodeTelemetryRuntime();
    },
    get upgrade() {
        return nodeUpgradeRuntime();
    },
});

class CliUsageError extends Error {
    constructor(message: string) {
        super(message);
        this.name = 'CliUsageError';
    }
}

function terminalText(value: string): string {
    return value
        .replaceAll('\\', '\\\\')
        .replace(
            /[\u0000-\u001f\u007f-\u009f\u061c\u200e\u200f\u2028\u2029\u202a-\u202e\u2066-\u206f]/gu,
            (character) =>
                character === '\n'
                    ? '\\n'
                    : character === '\r'
                      ? '\\r'
                      : character === '\t'
                        ? '\\t'
                        : `\\u${character.charCodeAt(0).toString(16).padStart(4, '0')}`,
        );
}

/**
 * Reports one failed command with its recovery details (apps/cli/src/recovery.ts) and returns its exit code. Every
 * failure a command prints goes through here, so each one names its cause, its fix and its advisory page.
 */
function fail(
    runtime: CliRuntime,
    failure: Omit<CliFailure, 'cliVersion' | 'exitCode' | 'json'> & {
        readonly exitCode?: number;
        readonly json?: boolean;
    },
): number {
    const exitCode = failure.exitCode ?? CLI_EXIT.operational;
    writeCliFailure(runtime.stderr, { ...failure, json: failure.json ?? false, exitCode, cliVersion: cliVersion() });
    return exitCode;
}

function usageFailure(runtime: CliRuntime, message: string, command = 'erden', json = false): number {
    return fail(runtime, {
        command,
        json,
        code: 'CLI_USAGE',
        message,
        exitCode: CLI_EXIT.usage,
        rendered: `Erden usage error: ${terminalText(message)}\n\n${CLI_HELP}\n`,
    });
}

function unexpectedOperationalFailure(runtime: CliRuntime, command = 'erden', json = false): number {
    return fail(runtime, {
        command,
        json,
        code: 'CLI_OPERATIONAL_FAILURE',
        message: 'Erden could not complete',
        rendered: 'Erden could not complete [CLI_OPERATIONAL_FAILURE]\n',
    });
}

const HTTP_CREDENTIAL_WARNING =
    'WARNING: This registry uses HTTP. Authentication secrets may be intercepted or altered in transit.';
const MAXIMUM_LOGIN_POLLS =
    Math.ceil(DEVICE_LOGIN_LIMITS.deviceLifetimeMilliseconds / DEVICE_LOGIN_LIMITS.initialPollIntervalMilliseconds) + 1;
const CLI_AUTHENTICATION_ATTEMPTS = 3;
const CLI_AUTHENTICATION_RETRY_MILLISECONDS = 100;

function authenticationTime(value: unknown): number {
    if (typeof value !== 'number' || !Number.isSafeInteger(value) || value < 0 || Object.is(value, -0)) {
        throw new Error('The device login clock is invalid');
    }
    return value;
}

const TRANSIENT_AUTHENTICATION_CODES: ReadonlyArray<RegistryClientError['code']> = [
    'CLIENT_RETRYABLE',
    'CLIENT_RETRY_EXHAUSTED',
    'CLIENT_TIMEOUT',
    'CLIENT_TRANSPORT',
];

/**
 * The failure a later try may not repeat (the registry or a gateway briefly unavailable, a timeout or a lost
 * connection), also when a cancellation cut its retries short and carries it as its cause; otherwise undefined.
 */
function transientAuthenticationFailure(error: unknown): RegistryClientError | undefined {
    if (!(error instanceof RegistryClientError)) {
        return undefined;
    }
    if (TRANSIENT_AUTHENTICATION_CODES.includes(error.code)) {
        return error;
    }
    return error.code === 'CLIENT_ABORTED' ? transientAuthenticationFailure(error.cause) : undefined;
}

/** Whether the signal has been aborted, read now (a sleep may have aborted it since the last look). */
function aborted(signal: AbortSignal | undefined): boolean {
    return signal?.aborted === true;
}

async function retryCliAuthentication<Value>(
    authentication: CliAuthenticationRuntime,
    operation: () => Promise<Value>,
    signal?: AbortSignal,
): Promise<Value> {
    let failure: RegistryClientError | undefined;
    for (let attempt = 0; attempt < CLI_AUTHENTICATION_ATTEMPTS; attempt += 1) {
        try {
            return await operation();
        } catch (error) {
            const retry =
                error instanceof RegistryClientError &&
                (error.code === 'CLIENT_RETRYABLE' ||
                    error.code === 'CLIENT_TIMEOUT' ||
                    error.code === 'CLIENT_TRANSPORT');
            // A retry cancelled while it was waiting on the registry: the earlier failure is what happened.
            if (
                !retry &&
                failure !== undefined &&
                aborted(signal) &&
                transientAuthenticationFailure(error) === undefined
            ) {
                throw failure;
            }
            if (!retry || attempt + 1 === CLI_AUTHENTICATION_ATTEMPTS || signal?.aborted === true) {
                throw error;
            }
            if (error instanceof RegistryClientError) {
                failure = error;
            }
            try {
                await authentication.sleep(CLI_AUTHENTICATION_RETRY_MILLISECONDS * 2 ** attempt, signal);
            } catch (cancelled) {
                // Cancelled while the registry was failing: that failure, not the cancellation, is what happened.
                if (aborted(signal)) {
                    throw error;
                }
                throw cancelled;
            }
        }
    }
    throw new RegistryClientError('CLIENT_TRANSPORT');
}

function nearestProjectRegistry(cwd: string): string | undefined {
    // No project is the one reason to fall back: a project that cannot be read must not send a credential elsewhere.
    try {
        return projectRegistryOrigin(loadManifest({ from: cwd }).manifest.registry);
    } catch (cause) {
        if (cause instanceof ManifestNotFoundError) {
            return undefined;
        }
        throw cause;
    }
}

function authenticationOrigin(explicit: string | undefined, runtime: CliRuntime): string {
    if (explicit !== undefined) {
        const origin = typedRegistryOrigin(explicit);
        if (origin === undefined) {
            throw new CliUsageError(REGISTRY_ORIGIN_USAGE);
        }
        const typed = normalizeRegistryOrigin(explicit);
        if (isErdenWebsiteOrigin(typed)) {
            runtime.stderr.write(`${terminalText(typed)} is the Erden website; using its registry, ${origin}\n`);
        }
        return origin;
    }
    const raw = nearestProjectRegistry(runtime.cwd()) ?? DEFAULT_REGISTRY_ORIGIN;
    const origin = normalizeRegistryOrigin(raw);
    if (origin !== raw) {
        throw new CliUsageError('registry must be one canonical HTTP(S) origin');
    }
    return origin;
}

/**
 * Before add, update or a networked install: a manifest naming the Erden website would otherwise ask the website for
 * releases, and its 404s read as "not found". Any other manifest problem is left to the command, which reports it.
 */
function refuseWebsiteRegistry(selection: Readonly<{ from: string } | { manifestPath: string }>): void {
    let registry: string | undefined;
    try {
        registry = loadManifest(
            'from' in selection ? { from: selection.from } : { explicitPath: selection.manifestPath },
        ).manifest.registry;
    } catch {
        return;
    }
    projectRegistryOrigin(registry);
}

function authenticationArguments(command: 'login' | 'logout', arguments_: ReadonlyArray<string>): string | undefined {
    let registry: string | undefined;
    for (let index = 0; index < arguments_.length; index += 1) {
        const argument = arguments_[index] as string;
        if (argument !== '--registry') {
            throw new CliUsageError(`unknown ${command} argument: ${argument}`);
        }
        if (registry !== undefined) {
            throw new CliUsageError('--registry may be specified only once');
        }
        registry = requireValue(arguments_, index, argument);
        index += 1;
    }
    return registry;
}

async function loginCommand(arguments_: ReadonlyArray<string>, runtime: CliRuntime): Promise<number> {
    const explicit = authenticationArguments('login', arguments_);
    const authentication = runtime.authentication;
    if (authentication === undefined) {
        return unexpectedOperationalFailure(runtime);
    }
    const origin = authenticationOrigin(explicit, runtime);
    const startedAt = authenticationTime(authentication.now());
    const localDeadline = authenticationTime(startedAt + DEVICE_LOGIN_LIMITS.deviceLifetimeMilliseconds);
    const cancellation = new AbortController();
    const deadlineTimer = setTimeout(() => {
        cancellation.abort();
    }, DEVICE_LOGIN_LIMITS.deviceLifetimeMilliseconds);
    deadlineTimer.unref();
    let begun = false;
    // The error of the last poll when it failed for a moment; reported if the code expires before another answer, also
    // when the deadline cancels a sleep or a request.
    let unanswered: RegistryClientError | undefined;
    try {
        const requestId = authentication.requestId();
        const challenge = await retryCliAuthentication(
            authentication,
            async () => await authentication.begin(origin, requestId, cancellation.signal),
            cancellation.signal,
        );
        if (
            !Number.isSafeInteger(challenge.expiresAt) ||
            challenge.expiresAt < 0 ||
            !Number.isSafeInteger(challenge.intervalSeconds) ||
            challenge.intervalSeconds * 1000 < DEVICE_LOGIN_LIMITS.initialPollIntervalMilliseconds ||
            challenge.intervalSeconds * 1000 > DEVICE_LOGIN_LIMITS.maximumPollIntervalMilliseconds
        ) {
            throw new Error('The device login challenge is invalid');
        }
        begun = true;
        const challengeDeadline = Math.min(challenge.expiresAt, localDeadline);
        runtime.stdout.write(
            `Open ${terminalText(challenge.verificationUrl)} and enter code ${terminalText(challenge.userCode)}\n`,
        );
        let warned = false;
        let interval = challenge.intervalSeconds;
        for (
            let poll = 0;
            poll < MAXIMUM_LOGIN_POLLS && authenticationTime(authentication.now()) < challengeDeadline;
            poll += 1
        ) {
            if (origin.startsWith('http://') && !warned) {
                runtime.stderr.write(`${HTTP_CREDENTIAL_WARNING}\n`);
                warned = true;
            }
            let exchanged: Awaited<ReturnType<CliAuthenticationRuntime['exchange']>>;
            try {
                exchanged = await retryCliAuthentication(
                    authentication,
                    async () => await authentication.exchange(origin, challenge.deviceSecret, cancellation.signal),
                    cancellation.signal,
                );
            } catch (error) {
                // A gateway error or a dropped connection while the code waits for approval ends nothing: ask again
                // after the interval, until the code expires. One bad moment of a ten-minute wait used to end it.
                const failure = transientAuthenticationFailure(error);
                if (failure !== undefined) {
                    unanswered = failure;
                }
                if (failure === undefined || cancellation.signal.aborted) {
                    throw error;
                }
                const remaining = challengeDeadline - authenticationTime(authentication.now());
                if (remaining <= 0) {
                    break;
                }
                await authentication.sleep(Math.min(interval * 1000, remaining), cancellation.signal);
                continue;
            }
            unanswered = undefined;
            if (exchanged.status === 'credential') {
                const now = authenticationTime(authentication.now());
                if (!Number.isSafeInteger(exchanged.expiresAt) || exchanged.expiresAt <= now) {
                    throw new Error('The device credential expiry is invalid');
                }
                const expiresAt = Math.min(
                    exchanged.expiresAt,
                    authenticationTime(now + DEVICE_LOGIN_LIMITS.credentialLifetimeMilliseconds),
                );
                authentication.write(
                    Object.freeze({
                        schema: 'erden.cli-credential/v1',
                        origin,
                        credential: exchanged.credential,
                        expiresAt,
                    }),
                );
                runtime.stdout.write(`Logged in to ${terminalText(origin)}\n`);
                return CLI_EXIT.success;
            }
            if (exchanged.status === 'denied' || exchanged.status === 'invalid') {
                return fail(runtime, {
                    command: 'login',
                    code: 'DEVICE_LOGIN_CLOSED',
                    message: 'Erden login was denied or expired',
                    rendered: 'Erden login was denied or expired [DEVICE_LOGIN_CLOSED]\n',
                });
            }
            if (!('intervalSeconds' in exchanged)) {
                throw new Error('The device exchange response is invalid');
            }
            if (
                !Number.isSafeInteger(exchanged.intervalSeconds) ||
                exchanged.intervalSeconds * 1000 < DEVICE_LOGIN_LIMITS.initialPollIntervalMilliseconds ||
                exchanged.intervalSeconds * 1000 > DEVICE_LOGIN_LIMITS.maximumPollIntervalMilliseconds
            ) {
                throw new Error('The device exchange interval is invalid');
            }
            interval = exchanged.intervalSeconds;
            const remaining = challengeDeadline - authenticationTime(authentication.now());
            if (remaining <= 0) {
                break;
            }
            await authentication.sleep(Math.min(interval * 1000, remaining), cancellation.signal);
        }
        if (unanswered !== undefined) {
            // The registry did not answer the last polls: say so, rather than that nobody approved the code.
            throw unanswered;
        }
        return loginExpired(runtime);
    } catch (thrown) {
        if (cancellation.signal.aborted && unanswered === undefined) {
            return loginExpired(runtime);
        }
        const cause = cancellation.signal.aborted ? unanswered : thrown;
        return fail(runtime, {
            command: 'login',
            code: 'DEVICE_LOGIN_FAILED',
            message: 'Erden login could not complete',
            rendered: `Erden login could not complete [DEVICE_LOGIN_FAILED]\n${notARegistryHint(origin, begun, cause)}`,
            relatedCodes: cause instanceof RegistryClientError ? [cause.code] : [],
        });
    } finally {
        clearTimeout(deadlineTimer);
    }
}

function loginExpired(runtime: CliRuntime): number {
    return fail(runtime, {
        command: 'login',
        code: 'DEVICE_LOGIN_EXPIRED',
        message: 'Erden login expired',
        rendered: 'Erden login expired [DEVICE_LOGIN_EXPIRED]\n',
    });
}

/**
 * A first request answered with something that is not a device login challenge (a 404 page, another service's JSON)
 * means the origin is not an Erden registry. Say so, and name the hosted registry, rather than fail with no reason.
 */
function notARegistryHint(origin: string, begun: boolean, cause: unknown): string {
    if (
        begun ||
        !(cause instanceof RegistryClientError) ||
        (cause.code !== 'CLIENT_RESPONSE_INVALID' && cause.code !== 'CLIENT_NOT_FOUND')
    ) {
        return '';
    }
    const hosted =
        origin === DEFAULT_REGISTRY_ORIGIN
            ? ''
            : ` The hosted Erden registry is ${DEFAULT_REGISTRY_ORIGIN}: run erden login --registry ${DEFAULT_REGISTRY_ORIGIN}.`;
    return `${terminalText(origin)} did not answer as an Erden registry.${hosted}\n`;
}

async function logoutCommand(arguments_: ReadonlyArray<string>, runtime: CliRuntime): Promise<number> {
    const explicit = authenticationArguments('logout', arguments_);
    const authentication = runtime.authentication;
    if (authentication === undefined) {
        return unexpectedOperationalFailure(runtime);
    }
    const origin = authenticationOrigin(explicit, runtime);
    try {
        const revision = authentication.read(origin);
        if (revision === null) {
            runtime.stdout.write(`No credential is stored for ${terminalText(origin)}\n`);
            return CLI_EXIT.success;
        }
        if (origin.startsWith('http://')) {
            runtime.stderr.write(`${HTTP_CREDENTIAL_WARNING}\n`);
        }
        await retryCliAuthentication(authentication, async () => {
            await authentication.revoke(origin, revision.value.credential);
        });
        authentication.remove(revision);
        runtime.stdout.write(`Logged out from ${terminalText(origin)}\n`);
        return CLI_EXIT.success;
    } catch (cause) {
        return fail(runtime, {
            command: 'logout',
            code: 'DEVICE_LOGOUT_FAILED',
            message: 'Erden logout could not complete',
            rendered: 'Erden logout could not complete [DEVICE_LOGOUT_FAILED]\n',
            relatedCodes: cause instanceof RegistryClientError ? [cause.code] : [],
        });
    }
}

function requireValue(arguments_: ReadonlyArray<string>, index: number, flag: string): string {
    const value = arguments_[index + 1];
    if (value === undefined || value.startsWith('-')) {
        throw new CliUsageError(`${flag} requires a value`);
    }
    return value;
}

function markOnce(seen: Set<string>, flag: string): void {
    if (seen.has(flag)) {
        throw new CliUsageError(`${flag} may be specified only once`);
    }
    seen.add(flag);
}

function reasonerLimits(runtime: CliRuntime): ReasonerLimits {
    try {
        return parseReasonerLimits(runtime.environment?.() ?? {});
    } catch (cause) {
        throw new CliUsageError(
            cause instanceof ReasonerLimitSettingError ? cause.message : 'a reasoner limit setting is invalid',
        );
    }
}

/**
 * `erden check` and `erden check-native`. Both take the same arguments and write the same report; they differ only in
 * where the report comes from. `check-native` always runs the native gate. `check` runs it when the `nativeGate` future
 * flag is on and falls back to the legacy check as `native-gate.ts` in @erden/project describes.
 */
async function checkCommand(
    arguments_: ReadonlyArray<string>,
    runtime: CliRuntime,
    command: 'check' | 'check-native' = 'check',
): Promise<number> {
    let offline = false;
    let json = false;
    let config: string | undefined;
    const positional: string[] = [];
    const seen = new Set<string>();
    for (let index = 0; index < arguments_.length; index += 1) {
        const argument = arguments_[index] as string;
        if (argument === '--offline') {
            markOnce(seen, argument);
            offline = true;
        } else if (argument === '--json') {
            markOnce(seen, argument);
            json = true;
        } else if (argument === '--config') {
            markOnce(seen, argument);
            config = requireValue(arguments_, index, argument);
            index += 1;
        } else if (argument.startsWith('-')) {
            throw new CliUsageError(`unknown ${command} flag: ${argument}`);
        } else {
            positional.push(argument);
        }
    }
    if (positional.length > 1) {
        throw new CliUsageError(`${command} accepts at most one project directory`);
    }
    if (config !== undefined && positional.length !== 0) {
        throw new CliUsageError(`${command} cannot combine a project directory with --config`);
    }
    if (command === 'check-native' && config !== undefined && basename(config) !== NATIVE_GATE_MANIFEST) {
        throw new CliUsageError(
            `check-native reads ${NATIVE_GATE_MANIFEST} manifests only; run erden check for ${basename(config)}`,
        );
    }
    const limits = reasonerLimits(runtime);
    const environment = runtime.environment?.() ?? {};
    function paths(): { readonly from: string; readonly manifestPath: string | undefined } {
        const cwd = runtime.cwd();
        return {
            from: positional[0] === undefined ? cwd : resolve(cwd, positional[0]),
            manifestPath: config === undefined ? undefined : resolve(cwd, config),
        };
    }
    // `check-native` always runs the gate. `check` runs it when the nativeGate flag is on (its default); where the gate
    // cannot answer, the full check runs, with a note on standard error only when the flag was set on explicitly. Under
    // the default the fallback is silent: an installed CLI ships no gate yet, so a note would print on every check.
    let native: { readonly on: boolean; readonly explicit: boolean };
    try {
        if (command === 'check-native') {
            native = { on: true, explicit: true };
        } else {
            const setting = readFutureFlagSetting('nativeGate', {
                environment,
                // Any failure here (even of the working directory) leaves the flag to its default; the check reports
                // it below.
                manifest: () => {
                    try {
                        const { from, manifestPath } = paths();
                        return projectFutureFlags(from, manifestPath);
                    } catch {
                        return undefined;
                    }
                },
            });
            native = { on: setting.on, explicit: setting.source !== 'default' };
        }
    } catch (cause) {
        throw new CliUsageError(
            cause instanceof FutureFlagSettingError ? cause.message : 'a future flag setting is invalid',
        );
    }
    try {
        const { from, manifestPath } = paths();
        let report: CheckProjectReport | undefined;
        if (native.on) {
            const outcome = await nativeCheckReport(runtime, environment, limits, from, manifestPath);
            // The gate answered, or refused (an integrity failure surfaces as its answer): the native path.
            if (command === 'check' && (outcome.kind === 'report' || outcome.kind === 'refused')) {
                runtime.recordCheckPath?.('native');
            }
            if (outcome.kind === 'report') {
                report = outcome.report;
            } else if (command === 'check-native' || outcome.kind === 'refused') {
                const code = NATIVE_GATE_FAILURE_CODES[outcome.kind];
                const message = `${NATIVE_GATE_FAILURE_MESSAGES[outcome.kind]}: ${outcome.reason}`;
                return fail(runtime, {
                    command,
                    json,
                    code,
                    message,
                    rendered: `${terminalText(message)} [${code}]\n`,
                });
            } else if (native.explicit) {
                runtime.stderr.write(`erden: ${terminalText(outcome.reason)}; running the full check\n`);
            }
        }
        if (report === undefined && command === 'check') {
            runtime.recordCheckPath?.('legacy');
        }
        report ??= await Effect.runPromise(
            runtime.services.check.check({
                from,
                ...(manifestPath === undefined ? {} : { manifestPath }),
                offline,
                reasonerLimits: limits,
            }),
        );
        runtime.stdout.write(json ? encodeCheckProjectReport(report) : renderCheckProjectReport(report));
        if (report.outcome === 'passed') {
            return CLI_EXIT.success;
        }
        // The report is the result and stays as it is; what to do about each failure code goes to standard error.
        return fail(runtime, {
            command,
            json,
            code: 'CHECK_FAILED',
            message: 'The check ran and the project did not pass it',
            exitCode: CLI_EXIT.semanticFailure,
            rendered: '',
            relatedCodes: checkReportFailureCodes(report),
        });
    } catch (cause) {
        const error =
            cause instanceof CheckProjectOperationalError
                ? cause
                : new CheckProjectOperationalError(
                      'CHECK_OPERATION_FAILED',
                      'validation',
                      'The project check could not complete',
                  );
        return fail(runtime, {
            command,
            json,
            code: error.code,
            stage: error.stage,
            message: error.message,
            rendered: renderCheckProjectError(error),
            diagnostics: error.diagnostics.map((diagnostic) => ({
                code: diagnostic.code,
                message: diagnostic.message,
                file: diagnostic.file,
                line: diagnostic.line,
                column: diagnostic.column,
            })),
            cause: error,
        });
    }
}

/** What the native gate's failures are called; an `unavailable` gate is a failure only for `check-native`. */
const NATIVE_GATE_FAILURE_CODES = Object.freeze({
    unavailable: 'CHECK_NATIVE_GATE_UNAVAILABLE',
    unsupported: 'CHECK_NATIVE_GATE_UNSUPPORTED',
    refused: 'CHECK_NATIVE_GATE_REFUSED',
});
const NATIVE_GATE_FAILURE_MESSAGES = Object.freeze({
    unavailable: 'The native gate is not available',
    unsupported: 'The native gate does not check this project',
    refused: 'The native gate refused the check',
});

/** Where the CLI finds and runs the native gate; tests replace it. */
export interface CliNativeGateRuntime {
    readonly locate: (environment: Readonly<Record<string, string | undefined>>) => NativeGateLookup;
    readonly run: (input: {
        readonly gate: string;
        readonly launch?: NativeGateLaunch;
        readonly root: string;
        readonly environment: Readonly<Record<string, string | undefined>>;
    }) => Promise<NativeGateOutcome>;
}

const nodeNativeGateRuntime: CliNativeGateRuntime = Object.freeze({
    locate: (environment: Readonly<Record<string, string | undefined>>) => locateNativeGate({ environment }),
    run: async (input: Parameters<CliNativeGateRuntime['run']>[0]) => await runNativeGate(input),
});

type NativeCheck = NativeGateOutcome | { readonly kind: 'unavailable'; readonly reason: string };

async function nativeCheckReport(
    runtime: CliRuntime,
    environment: Readonly<Record<string, string | undefined>>,
    limits: ReasonerLimits,
    from: string,
    manifestPath: string | undefined,
): Promise<NativeCheck> {
    const gate = runtime.nativeGate ?? nodeNativeGateRuntime;
    const located = gate.locate(environment);
    if (located.kind === 'absent') {
        return { kind: 'unavailable', reason: `the native gate is not available (${located.reason})` };
    }
    const settings = nativeGateUnsupportedSettings(environment, limits) ?? nativeGateMissingCache(environment);
    if (settings !== undefined) {
        return { kind: 'unsupported', reason: settings };
    }
    const project = await nativeGateProject(from, manifestPath);
    if (project.kind === 'unsupported') {
        return { kind: 'unsupported', reason: project.reason };
    }
    try {
        return await gate.run({
            gate: located.path,
            ...(located.launch === undefined ? {} : { launch: located.launch }),
            root: project.root,
            environment,
        });
    } catch (cause) {
        // The engines this CLI checks with are missing or altered. That is an integrity failure, so it surfaces.
        const code =
            cause instanceof Error && 'code' in cause && typeof cause.code === 'string' ? cause.code : 'UNKNOWN';
        return { kind: 'refused', reason: `the qualified engines failed to resolve or verify (${code})` };
    }
}

const RELEASE_VERSION = /^\d+\.\d+\.\d+(?:-[0-9A-Za-z.-]+)?(?:\+[0-9A-Za-z.-]+)?$/u;

async function lintCommand(arguments_: ReadonlyArray<string>, runtime: CliRuntime): Promise<number> {
    let json = false;
    let config: string | undefined;
    let releaseVersion: string | undefined;
    const positional: string[] = [];
    const seen = new Set<string>();
    for (let index = 0; index < arguments_.length; index += 1) {
        const argument = arguments_[index] as string;
        if (argument === '--json') {
            markOnce(seen, argument);
            json = true;
        } else if (argument === '--config') {
            markOnce(seen, argument);
            config = requireValue(arguments_, index, argument);
            index += 1;
        } else if (argument === '--release-version') {
            markOnce(seen, argument);
            releaseVersion = requireValue(arguments_, index, argument);
            index += 1;
            if (!RELEASE_VERSION.test(releaseVersion)) {
                throw new CliUsageError('--release-version requires an exact version such as 1.2.3');
            }
        } else if (argument.startsWith('-')) {
            throw new CliUsageError(`unknown lint flag: ${argument}`);
        } else {
            positional.push(argument);
        }
    }
    if (positional.length > 1) {
        throw new CliUsageError('lint accepts at most one project directory');
    }
    if (config !== undefined && positional.length !== 0) {
        throw new CliUsageError('lint cannot combine a project directory with --config');
    }
    try {
        const cwd = runtime.cwd();
        const report = await Effect.runPromise(
            (runtime.services.lint ?? nodeLintProjectService).lint({
                from: positional[0] === undefined ? cwd : resolve(cwd, positional[0]),
                ...(config === undefined ? {} : { manifestPath: resolve(cwd, config) }),
                ...(releaseVersion === undefined ? {} : { releaseVersion }),
            }),
        );
        runtime.stdout.write(json ? encodeLintReport(report) : renderLintReport(report));
        return report.outcome === 'passed' ? CLI_EXIT.success : CLI_EXIT.semanticFailure;
    } catch (cause) {
        const error =
            cause instanceof LintProjectError
                ? cause
                : new LintProjectError('LINT_OPERATION_FAILED', 'The project lint could not complete');
        runtime.stderr.write(renderLintError(error));
        return CLI_EXIT.operational;
    }
}

const FORMATS = new Set<ManifestSerializationFormat>(['json', 'jsonc', 'yml', 'yaml', 'toml']);

async function initCommand(arguments_: ReadonlyArray<string>, runtime: CliRuntime): Promise<number> {
    let format: ManifestSerializationFormat | undefined;
    let canonicalIri: string | undefined;
    let alias: string | undefined;
    let json = false;
    const ownedIriPrefixes: string[] = [];
    const positional: string[] = [];
    const seen = new Set<string>();
    for (let index = 0; index < arguments_.length; index += 1) {
        const argument = arguments_[index] as string;
        if (argument === '--json') {
            markOnce(seen, argument);
            json = true;
        } else if (argument === '--format') {
            markOnce(seen, argument);
            const value = requireValue(arguments_, index, argument);
            if (!FORMATS.has(value as ManifestSerializationFormat)) {
                throw new CliUsageError(`unsupported manifest format: ${value}`);
            }
            format = value as ManifestSerializationFormat;
            index += 1;
        } else if (argument === '--canonical-iri') {
            markOnce(seen, argument);
            canonicalIri = requireValue(arguments_, index, argument);
            index += 1;
        } else if (argument === '--alias') {
            markOnce(seen, argument);
            alias = requireValue(arguments_, index, argument);
            index += 1;
        } else if (argument === '--owned-prefix') {
            ownedIriPrefixes.push(requireValue(arguments_, index, argument));
            index += 1;
        } else if (argument.startsWith('-')) {
            throw new CliUsageError(`unknown init flag: ${argument}`);
        } else {
            positional.push(argument);
        }
    }
    if (positional.length !== 1) {
        throw new CliUsageError('init requires exactly one target directory');
    }
    try {
        const report = await Effect.runPromise(
            runtime.services.init.init({
                targetDirectory: positional[0] as string,
                from: runtime.cwd(),
                ...(format === undefined ? {} : { format }),
                ...(canonicalIri === undefined ? {} : { canonicalIri }),
                ...(alias === undefined ? {} : { alias }),
                ...(ownedIriPrefixes.length === 0 ? {} : { ownedIriPrefixes }),
            }),
        );
        runtime.stdout.write(json ? encodeInitProjectReport(report) : renderInitProjectReport(report));
        return CLI_EXIT.success;
    } catch (cause) {
        const error =
            cause instanceof InitProjectError
                ? cause
                : new InitProjectError('INIT_TRANSACTION_FAILED', 'The project could not be initialized');
        return fail(runtime, {
            command: 'init',
            json,
            code: error.code,
            message: error.message,
            rendered: withToolchainGuidance(renderInitProjectError(error), error),
            cause: error,
        });
    }
}

/** A failed command's rendering, followed by the next step when this source checkout has no reasoner build. */
function withToolchainGuidance(rendered: string, error: unknown): string {
    const guidance = toolchainGuidance(error);
    return guidance === null ? rendered : `${rendered}Next step: ${guidance}\n`;
}

async function doctorCommand(arguments_: ReadonlyArray<string>, runtime: CliRuntime): Promise<number> {
    let json = false;
    const seen = new Set<string>();
    for (const argument of arguments_) {
        if (argument === '--json') {
            markOnce(seen, argument);
            json = true;
        } else {
            throw new CliUsageError(
                argument.startsWith('-')
                    ? `unknown doctor flag: ${argument}`
                    : 'doctor does not accept positional arguments',
            );
        }
    }
    try {
        const report = await Effect.runPromise(runtime.services.doctor.inspect());
        runtime.stdout.write(json ? encodeDoctorReport(report) : renderDoctorReport(report));
        return report.outcome === 'passed' ? CLI_EXIT.success : CLI_EXIT.semanticFailure;
    } catch (cause) {
        const error = cause instanceof DoctorOperationalError ? cause : new DoctorOperationalError();
        return fail(runtime, {
            command: 'doctor',
            json,
            code: error.code,
            message: error.message,
            rendered: renderDoctorError(error),
            cause: error,
        });
    }
}

async function installCommand(arguments_: ReadonlyArray<string>, runtime: CliRuntime): Promise<number> {
    let offline = false;
    let frozenLockfile = false;
    let json = false;
    let config: string | undefined;
    const positional: string[] = [];
    const seen = new Set<string>();
    for (let index = 0; index < arguments_.length; index += 1) {
        const argument = arguments_[index] as string;
        if (argument === '--offline') {
            markOnce(seen, argument);
            offline = true;
        } else if (argument === '--frozen-lockfile') {
            markOnce(seen, argument);
            frozenLockfile = true;
        } else if (argument === '--json') {
            markOnce(seen, argument);
            json = true;
        } else if (argument === '--config') {
            markOnce(seen, argument);
            config = requireValue(arguments_, index, argument);
            index += 1;
        } else if (argument.startsWith('-')) {
            throw new CliUsageError(`unknown install flag: ${argument}`);
        } else {
            positional.push(argument);
        }
    }
    if (positional.length > 1) {
        throw new CliUsageError('install accepts at most one project directory');
    }
    if (config !== undefined && positional.length !== 0) {
        throw new CliUsageError('install cannot combine a project directory with --config');
    }
    const cwd = runtime.cwd();
    const installSelection =
        config === undefined
            ? { from: positional[0] === undefined ? cwd : resolve(cwd, positional[0]) }
            : { manifestPath: resolve(cwd, config) };
    if (!offline) {
        refuseWebsiteRegistry(installSelection);
    }
    try {
        const report = await Effect.runPromise(
            runtime.services.install.install({
                ...installSelection,
                offline,
                frozenLockfile,
            }),
        );
        runtime.stdout.write(json ? encodeInstallProjectReport(report) : renderInstallProjectReport(report));
        return CLI_EXIT.success;
    } catch (cause) {
        const error =
            cause instanceof InstallProjectError
                ? cause
                : new InstallProjectError('INSTALL_PROJECT_STORE_FAILURE', 'The project install could not complete');
        return fail(runtime, {
            command: 'install',
            json,
            code: error.code,
            message: error.message,
            rendered: withToolchainGuidance(renderInstallProjectError(error), error),
            cause: error,
        });
    }
}

async function dependencyCommand(
    command: 'add' | 'remove',
    arguments_: ReadonlyArray<string>,
    runtime: CliRuntime,
): Promise<number> {
    let json = false;
    let config: string | undefined;
    const positional: string[] = [];
    const seen = new Set<string>();
    for (let index = 0; index < arguments_.length; index += 1) {
        const argument = arguments_[index] as string;
        if (argument === '--json') {
            markOnce(seen, argument);
            json = true;
        } else if (argument === '--config') {
            markOnce(seen, argument);
            config = requireValue(arguments_, index, argument);
            index += 1;
        } else if (argument.startsWith('-')) {
            throw new CliUsageError(`unknown ${command} flag: ${argument}`);
        } else {
            positional.push(argument);
        }
    }
    if (positional.length !== 1) {
        throw new CliUsageError(
            `${command} requires exactly one dependency ${command === 'add' ? 'specification' : 'identifier'}`,
        );
    }
    let addSpec: ReturnType<typeof parseAddDependencySpec> | undefined;
    if (command === 'add') {
        try {
            addSpec = parseAddDependencySpec(positional[0] as string);
        } catch {
            throw new CliUsageError(
                'add requires <identifier>@<range> with a valid authored identifier and semantic-version range',
            );
        }
    }
    const cwd = runtime.cwd();
    const selection = config === undefined ? { from: cwd } : { manifestPath: resolve(cwd, config) };
    if (command === 'add') {
        refuseWebsiteRegistry(selection);
    }
    try {
        const report =
            command === 'add'
                ? await Effect.runPromise(
                      runtime.services.dependencies.add({
                          identifier: (addSpec as NonNullable<typeof addSpec>).identifier,
                          range: (addSpec as NonNullable<typeof addSpec>).range,
                          ...selection,
                      }),
                  )
                : await Effect.runPromise(
                      runtime.services.dependencies.remove({
                          identifier: positional[0] as string,
                          ...selection,
                      }),
                  );
        runtime.stdout.write(json ? encodeProjectDependenciesReport(report) : renderProjectDependenciesReport(report));
        return CLI_EXIT.success;
    } catch (cause) {
        const error = isProjectDependenciesError(cause)
            ? cause
            : new ProjectDependenciesError(
                  'PROJECT_DEPENDENCIES_STATE_UNAVAILABLE',
                  'The project dependency change could not complete',
              );
        return fail(runtime, {
            command: command,
            json,
            code: error.code,
            message: error.message,
            rendered: withToolchainGuidance(renderProjectDependenciesError(error), error),
            cause: error,
        });
    }
}

async function updateCommand(arguments_: ReadonlyArray<string>, runtime: CliRuntime): Promise<number> {
    let json = false;
    let config: string | undefined;
    const positional: string[] = [];
    const seen = new Set<string>();
    for (let index = 0; index < arguments_.length; index += 1) {
        const argument = arguments_[index] as string;
        if (argument === '--json') {
            markOnce(seen, argument);
            json = true;
        } else if (argument === '--config') {
            markOnce(seen, argument);
            config = requireValue(arguments_, index, argument);
            index += 1;
        } else if (argument.startsWith('-')) {
            throw new CliUsageError(`unknown update flag: ${argument}`);
        } else {
            positional.push(argument);
        }
    }
    if (positional.length > 1) {
        throw new CliUsageError('update accepts at most one exact authored dependency identifier');
    }
    const identifier = positional[0];
    if (identifier !== undefined && !isScopedAlias(identifier) && !isCanonicalOntologyIri(identifier)) {
        throw new CliUsageError('update target must be one exact authored alias or canonical IRI');
    }
    const cwd = runtime.cwd();
    const updateSelection = config === undefined ? { from: cwd } : { manifestPath: resolve(cwd, config) };
    refuseWebsiteRegistry(updateSelection);
    try {
        const report = await Effect.runPromise(
            runtime.services.dependencies.update({
                ...(identifier === undefined ? {} : { identifier }),
                ...updateSelection,
            }),
        );
        runtime.stdout.write(
            json ? encodeProjectDependencyUpdateReport(report) : renderProjectDependencyUpdateReport(report),
        );
        return CLI_EXIT.success;
    } catch (cause) {
        const error = isProjectDependenciesError(cause)
            ? cause
            : new ProjectDependenciesError(
                  'PROJECT_DEPENDENCIES_STATE_UNAVAILABLE',
                  'The project dependency update could not complete',
              );
        return fail(runtime, {
            command: 'update',
            json,
            code: error.code,
            message: error.message,
            rendered: withToolchainGuidance(renderProjectDependencyUpdateError(error), error),
            cause: error,
        });
    }
}

async function pathCommand(arguments_: ReadonlyArray<string>, runtime: CliRuntime): Promise<number> {
    let json = false;
    let config: string | undefined;
    const positional: string[] = [];
    const seen = new Set<string>();
    for (let index = 0; index < arguments_.length; index += 1) {
        const argument = arguments_[index] as string;
        if (argument === '--json') {
            markOnce(seen, argument);
            json = true;
        } else if (argument === '--config') {
            markOnce(seen, argument);
            config = requireValue(arguments_, index, argument);
            index += 1;
        } else if (argument.startsWith('-')) {
            throw new CliUsageError(`unknown path flag: ${argument}`);
        } else {
            positional.push(argument);
        }
    }
    if (positional.length !== 1) {
        throw new CliUsageError('path requires exactly one layer identifier');
    }
    try {
        const cwd = runtime.cwd();
        const report = await Effect.runPromise(
            runtime.services.path.path({
                identifier: positional[0] as string,
                ...(config === undefined ? { from: cwd } : { manifestPath: resolve(cwd, config) }),
            }),
        );
        runtime.stdout.write(json ? encodeProjectPathReport(report) : renderProjectPathReport(report));
        return CLI_EXIT.success;
    } catch (cause) {
        const error =
            cause instanceof ProjectPathError
                ? cause
                : new ProjectPathError('PROJECT_PATH_STORE_FAILURE', 'The project layer path could not be resolved');
        return fail(runtime, {
            command: 'path',
            json,
            code: error.code,
            message: error.message,
            rendered: withToolchainGuidance(renderProjectPathError(error), error),
            cause: error,
        });
    }
}

async function packCommand(arguments_: ReadonlyArray<string>, runtime: CliRuntime): Promise<number> {
    const seen = new Set<string>();
    const positional: string[] = [];
    let config: string | undefined;
    let output: string | undefined;
    let json = false;
    for (let index = 0; index < arguments_.length; index += 1) {
        const argument = arguments_[index] as string;
        if (argument === '--json') {
            markOnce(seen, argument);
            json = true;
        } else if (argument === '--config' || argument === '--output') {
            markOnce(seen, argument);
            const value = requireValue(arguments_, index, argument);
            if (argument === '--config') {
                config = value;
            } else {
                output = value;
            }
            index += 1;
        } else if (argument.startsWith('-')) {
            throw new CliUsageError(`unknown pack flag: ${argument}`);
        } else {
            positional.push(argument);
        }
    }
    if (positional.length < 1 || positional.length > 2) {
        throw new CliUsageError('pack requires a version and accepts at most one project directory');
    }
    if (config !== undefined && positional.length === 2) {
        throw new CliUsageError('pack cannot combine a project directory with --config');
    }
    const cwd = runtime.cwd();
    try {
        const report = await Effect.runPromise(
            runtime.services.pack.pack({
                version: positional[0] as string,
                ...(config === undefined
                    ? positional[1] === undefined
                        ? { from: cwd }
                        : { from: resolve(cwd, positional[1]) }
                    : { manifestPath: resolve(cwd, config) }),
                ...(output === undefined ? {} : { outputPath: resolve(cwd, output) }),
            }),
        );
        runtime.stdout.write(json ? encodePackProjectReport(report) : renderPackProjectReport(report));
        return CLI_EXIT.success;
    } catch (cause) {
        const error = isPackProjectError(cause)
            ? cause
            : new PackProjectError('PACK_PROJECT_TRANSACTION_FAILED', 'The project package could not be created');
        return fail(runtime, {
            command: 'pack',
            json,
            code: error.code,
            message: error.message,
            rendered: withToolchainGuidance(renderPackProjectError(error), error),
            cause: error,
        });
    }
}

async function storeCommand(arguments_: ReadonlyArray<string>, runtime: CliRuntime): Promise<number> {
    let json = false;
    let dryRun = false;
    const positional: string[] = [];
    const seen = new Set<string>();
    for (const argument of arguments_) {
        if (argument === '--json') {
            markOnce(seen, argument);
            json = true;
        } else if (argument === '--dry-run') {
            markOnce(seen, argument);
            dryRun = true;
        } else if (argument.startsWith('-')) {
            throw new CliUsageError(`unknown store flag: ${argument}`);
        } else {
            positional.push(argument);
        }
    }
    if (positional.length !== 1 || !['path', 'status', 'prune'].includes(positional[0] as string)) {
        throw new CliUsageError('store requires exactly one path, status, or prune subcommand');
    }
    const command = positional[0] as 'path' | 'status' | 'prune';
    if (dryRun && command !== 'prune') {
        throw new CliUsageError('--dry-run is available only for store prune');
    }
    try {
        if (command === 'path') {
            const report = await Effect.runPromise(runtime.services.storePath.path());
            runtime.stdout.write(json ? encodeStorePathReport(report) : renderStorePathReport(report));
            return CLI_EXIT.success;
        }
        if (command === 'status') {
            const report = await Effect.runPromise(runtime.services.storeMaintenance.status());
            runtime.stdout.write(json ? encodeStoreStatusReport(report) : renderStoreStatusReport(report));
            return report.outcome === 'healthy' ? CLI_EXIT.success : CLI_EXIT.semanticFailure;
        }
        if (!dryRun) {
            runtime.stderr.write(`${STORE_PRUNE_REACQUISITION_WARNING}\n`);
        }
        const report = await Effect.runPromise(runtime.services.storeMaintenance.prune({ dryRun }));
        runtime.stdout.write(json ? encodeStorePruneReport(report) : renderStorePruneReport(report));
        return CLI_EXIT.success;
    } catch (cause) {
        if (command !== 'path') {
            const error = isStoreMaintenanceError(cause)
                ? cause
                : new StoreMaintenanceError(
                      'STORE_MAINTENANCE_INDEX_UNAVAILABLE',
                      'The local store maintenance operation could not complete',
                  );
            return fail(runtime, {
                command: `store ${command}`,
                json,
                code: error.code,
                message: error.message,
                rendered: renderStoreMaintenanceError(error),
                cause: error,
            });
        }
        const error =
            cause instanceof StorePathError
                ? cause
                : new StorePathError(
                      'STORE_PATH_ENVIRONMENT_UNAVAILABLE',
                      'The default local package store path is unavailable',
                  );
        return fail(runtime, {
            command: 'store path',
            json,
            code: error.code,
            message: error.message,
            rendered: renderStorePathError(error),
            cause: error,
        });
    }
}

function telemetryCommand(arguments_: ReadonlyArray<string>, runtime: CliRuntime): number {
    const [action, ...rest] = arguments_;
    if (rest.length > 0 || (action !== 'status' && action !== 'enable' && action !== 'disable')) {
        throw new CliUsageError('telemetry requires exactly one status, enable, or disable subcommand');
    }
    const telemetry = runtime.telemetry;
    if (telemetry === undefined) {
        return unexpectedOperationalFailure(runtime);
    }
    const directory = telemetry.stateDirectory;
    const path = directory === undefined ? undefined : telemetryStatePath(directory);
    const state = path === undefined ? null : readTelemetryState(path);
    if (action !== 'status') {
        if (path === undefined) {
            return fail(runtime, {
                command: 'telemetry',
                code: 'TELEMETRY_NO_STATE',
                message: 'Erden has no home directory to keep the telemetry setting in',
                rendered: 'Erden has no home directory to keep the telemetry setting in [TELEMETRY_NO_STATE]\n',
            });
        }
        try {
            writeTelemetryState(path, newTelemetryState(action === 'enable', true, state));
        } catch {
            return fail(runtime, {
                command: 'telemetry',
                code: 'TELEMETRY_STATE_FAILED',
                message: 'Erden could not save the telemetry setting',
                rendered: 'Erden could not save the telemetry setting [TELEMETRY_STATE_FAILED]\n',
            });
        }
    }
    const saved = path === undefined ? null : readTelemetryState(path);
    const status = telemetryStatus(telemetry.environment, saved, telemetry.installation, directory !== undefined);
    const lines = [`Erden telemetry is ${describeReason(status.reason)}`];
    if (action === 'enable' && !status.enabled) {
        lines.push('Your setting is saved as enabled, but nothing is sent while the reason above applies.');
    }
    if (status.enabled && telemetry.terminal === false) {
        lines.push(
            'This run is not on a terminal, so it sends nothing: only runs whose standard output and standard error are both terminals send telemetry.',
        );
    }
    if (action === 'disable') {
        lines.push('Nothing is sent from now on.');
    }
    if (saved !== null) {
        lines.push(`Install ID: ${saved.installId}`);
    }
    if (path !== undefined) {
        lines.push(`Setting: ${terminalText(path)}`);
    }
    lines.push(`Details: ${TELEMETRY_DOCS_URL}`);
    runtime.stdout.write(`${lines.join('\n')}\n`);
    return CLI_EXIT.success;
}

async function upgradeCommand(arguments_: ReadonlyArray<string>, runtime: CliRuntime): Promise<number> {
    let channel: 'stable' | 'canary' | undefined;
    let check = false;
    const seen = new Set<string>();
    for (let index = 0; index < arguments_.length; index += 1) {
        const argument = arguments_[index] as string;
        if (argument === '--check') {
            markOnce(seen, argument);
            check = true;
        } else if (argument === '--channel') {
            markOnce(seen, argument);
            const value = requireValue(arguments_, index, argument);
            if (value !== 'stable' && value !== 'canary') {
                throw new CliUsageError('--channel must be stable or canary');
            }
            channel = value;
            index += 1;
        } else {
            throw new CliUsageError(
                argument.startsWith('-')
                    ? `unknown upgrade flag: ${argument}`
                    : 'upgrade does not accept positional arguments',
            );
        }
    }
    const configured = runtime.upgrade;
    if (configured === undefined) {
        return unexpectedOperationalFailure(runtime);
    }
    // The session's decision wins: on the notice's run the setting just written says telemetry is on, yet nothing may
    // be counted (the notice says so).
    const counted = runtime.countedRun;
    const upgrade =
        counted === undefined ? configured : Object.freeze({ ...configured, telemetryEnabled: () => counted });
    try {
        return await runUpgrade({ check, ...(channel === undefined ? {} : { channel }) }, upgrade, {
            stdout: (text) => {
                runtime.stdout.write(text);
            },
            stderr: (text) => {
                runtime.stderr.write(text);
            },
        });
    } catch (cause) {
        if (cause instanceof UpgradeError) {
            return fail(runtime, {
                command: 'upgrade',
                code: cause.code,
                message: cause.message,
                exitCode: cause.exit === 1 ? CLI_EXIT.semanticFailure : CLI_EXIT.operational,
                rendered: `${terminalText(cause.message)} [${cause.code}]\n`,
            });
        }
        return fail(runtime, {
            command: 'upgrade',
            code: 'UPGRADE_FAILED',
            message: 'Erden upgrade could not complete',
            rendered: 'Erden upgrade could not complete [UPGRADE_FAILED]\n',
        });
    }
}

function completionsCommand(arguments_: ReadonlyArray<string>, runtime: CliRuntime): number {
    const [shell, ...rest] = arguments_;
    const script = shell === undefined || rest.length > 0 ? undefined : completionScript(shell, CLI_HELP);
    if (script === undefined) {
        throw new CliUsageError(`completions requires one shell: ${COMPLETION_SHELLS.join(', ')}`);
    }
    runtime.stdout.write(script);
    return CLI_EXIT.success;
}

export async function runCli(arguments_: ReadonlyArray<string>, runtime: CliRuntime = nodeCliRuntime): Promise<number> {
    const command = arguments_[0];
    // A manifest that asks for a newer CLI than this one is refused as that, with the release it names.
    declareErdenToolsVersion(cliVersion());
    // `erden query --json` selects the result's encoding; its failures stay text.
    const json = command !== 'query' && arguments_.includes('--json');
    if (command === '--version' || command === '-V' || command === 'version') {
        runtime.stdout.write(`${cliVersion()}\n`);
        return CLI_EXIT.success;
    }
    if (command === undefined || command === 'help' || command === '--help' || command === '-h') {
        if (arguments_.length > 1) {
            return usageFailure(runtime, 'help does not accept additional arguments');
        }
        runtime.stdout.write(CLI_HELP);
        return CLI_EXIT.success;
    }
    try {
        if (command === 'check' || command === 'check-native') {
            return await checkCommand(arguments_.slice(1), runtime, command);
        }
        if (command === 'lint') {
            return await lintCommand(arguments_.slice(1), runtime);
        }
        if (command === 'init') {
            return await initCommand(arguments_.slice(1), runtime);
        }
        if (command === 'doctor') {
            return await doctorCommand(arguments_.slice(1), runtime);
        }
        if (command === 'install') {
            return await installCommand(arguments_.slice(1), runtime);
        }
        if (command === 'add' || command === 'remove') {
            return await dependencyCommand(command, arguments_.slice(1), runtime);
        }
        if (command === 'update') {
            return await updateCommand(arguments_.slice(1), runtime);
        }
        if (command === 'pack') {
            return await packCommand(arguments_.slice(1), runtime);
        }
        if (command === 'publish') {
            return await runPublishCommand(arguments_.slice(1), {
                cwd: runtime.cwd,
                stdout: runtime.stdout,
                stderr: runtime.stderr,
                cliVersion: cliVersion(),
                pack: runtime.services.pack,
                ...(runtime.publication === undefined ? {} : { publication: runtime.publication }),
            });
        }
        if (command === 'publication') {
            return await runPublicationCommand(arguments_.slice(1), {
                cwd: runtime.cwd,
                stdout: runtime.stdout,
                stderr: runtime.stderr,
                cliVersion: cliVersion(),
                pack: runtime.services.pack,
                ...(runtime.publication === undefined ? {} : { publication: runtime.publication }),
            });
        }
        if (command === 'query') {
            const project = runtime.localQuery;
            const localQuery: CliLocalQueryRuntime | undefined =
                project === undefined
                    ? undefined
                    : {
                          project,
                          run: runLocalQuery,
                          runBatch: runLocalQueries,
                          readFile: runtime.query?.readFile ?? readCliQueryFile,
                          readStdin: runtime.query?.readStdin ?? readCliQueryStdin,
                          reasonerLimits: () => reasonerLimits(runtime),
                      };
            return await runQueryCommand(arguments_.slice(1), {
                cwd: runtime.cwd,
                stdout: runtime.stdout,
                stderr: runtime.stderr,
                cliVersion: cliVersion(),
                ...(runtime.query === undefined ? {} : { query: runtime.query }),
                ...(localQuery === undefined ? {} : { localQuery }),
            });
        }
        if (command === 'path') {
            return await pathCommand(arguments_.slice(1), runtime);
        }
        if (command === 'store') {
            return await storeCommand(arguments_.slice(1), runtime);
        }
        if (command === 'login') {
            return await loginCommand(arguments_.slice(1), runtime);
        }
        if (command === 'logout') {
            return await logoutCommand(arguments_.slice(1), runtime);
        }
        if (command === 'telemetry') {
            return telemetryCommand(arguments_.slice(1), runtime);
        }
        if (command === 'upgrade') {
            return await upgradeCommand(arguments_.slice(1), runtime);
        }
        if (command === 'completions') {
            return completionsCommand(arguments_.slice(1), runtime);
        }
        throw new CliUsageError(`unknown command: ${command}`);
    } catch (cause) {
        if (cause instanceof RegistryWebsiteError) {
            return fail(runtime, {
                command,
                json,
                code: cause.code,
                message: cause.message,
                rendered: renderRegistryWebsiteError(cause),
            });
        }
        return cause instanceof CliUsageError || cause instanceof CliRegistryUsageError
            ? usageFailure(runtime, cause.message, command, json)
            : unexpectedOperationalFailure(runtime, command, json);
    }
}
