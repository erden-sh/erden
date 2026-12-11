import { createHash } from 'node:crypto';
import type { BigIntStats } from 'node:fs';
import { type FileHandle, lstat, open, realpath } from 'node:fs/promises';
import { resolve } from 'node:path';
import { createInterface } from 'node:readline/promises';

import { Effect } from 'effect';

import {
    getExactRegistryRelease,
    getPublicationAttempt,
    getPublicationReport,
    listRegistryReleases,
    openRegistryArchive,
    readStoredCliCredential,
    RegistryClientError,
    resolveRegistryAlias,
    uploadPublication,
    type GetExactRegistryReleaseRequest,
    type ListRegistryReleasesRequest,
    type OpenRegistryArchiveRequest,
    type PublicationUploadInput,
    type RegistryArchiveReadLease,
    type ResolveRegistryAliasRequest,
    type StoredCliCredentialRevision,
} from '@erden/client';
import {
    decodePublicationExactVersion,
    decodePublicationOpaqueId,
    encodePublicationAttemptView,
    encodePublicationReportSummary,
    normalizeRegistryOrigin,
    parseCliCredential,
    type PublicationAttemptView,
    type PublicationReportSummaryV1,
    type RegistryReleaseIndexReaderShape,
    ManifestNotFoundError,
} from '@erden/contracts';
import {
    decodePackProjectReport,
    DEFAULT_REGISTRY_ORIGIN,
    loadManifest,
    PackProjectError,
    renderPackIgnoreNotes,
    renderPackProjectError,
    toolchainGuidance,
    type DependencyArchiveReaderShape,
    type PackProjectReport,
    type PackProjectServiceShape,
} from '@erden/project';

import { writeCliFailure, type CliFailure } from './recovery.js';

export const HTTP_CREDENTIAL_WARNING =
    'WARNING: This registry uses HTTP. Authentication secrets may be intercepted or altered in transit.';
const PUBLICATION_POLL_INTERVAL_MILLISECONDS = 1_000;
const PUBLICATION_WAIT_MILLISECONDS = 5 * 60 * 1_000;
const PUBLICATION_MAXIMUM_POLLS = PUBLICATION_WAIT_MILLISECONDS / PUBLICATION_POLL_INTERVAL_MILLISECONDS + 1;
// The bytes go straight to object storage, at the publisher's own bandwidth, so this only bounds a stuck run.
const PUBLICATION_UPLOAD_MILLISECONDS = 2 * 60 * 60 * 1_000;
const ARCHIVE_CHUNK_BYTES = 64 * 1_024;
// `erden publish` stays until the registry decides. A large package can take an hour on a small host, so the bound is
// generous and only stops a run that would otherwise wait forever on a registry with no worker.
const PUBLISH_WAIT_MILLISECONDS = 2 * 60 * 60 * 1_000;
const PUBLISH_POLL_MILLISECONDS = 2_000;
const PUBLISH_PROGRESS_MILLISECONDS = 60_000;
// A registry restart answers errors for a while without saying anything about the publication.
const PUBLISH_POLL_FAILURE_MILLISECONDS = 5 * 60 * 1_000;
const PUBLISH_POLL_REQUEST_MILLISECONDS = 30_000;

// erden.sh is the Erden website and its documentation. The hosted registry, with its API and its sign-in, is only at
// registry.erden.sh, and erden.sh answers every /api/v1 path with a 404. People and agents type the website anyway.
const WEBSITE_HOSTNAMES: ReadonlySet<string> = new Set(['erden.sh', 'www.erden.sh']);

/** Whether a canonical origin is the Erden website rather than a registry. */
export function isErdenWebsiteOrigin(origin: string): boolean {
    try {
        const url = new URL(origin);
        return (
            (url.protocol === 'https:' || url.protocol === 'http:') &&
            url.port === '' &&
            WEBSITE_HOSTNAMES.has(url.hostname)
        );
    } catch {
        return false;
    }
}

/**
 * A `--registry` value typed on the command line. The Erden website means the hosted registry, so it becomes
 * `https://registry.erden.sh` before any request is made: a credential is only ever sent to, and stored for, the
 * registry itself. Any other value must already be one canonical origin; `undefined` means it is not.
 */
export function typedRegistryOrigin(raw: string): string | undefined {
    let origin: string;
    try {
        origin = normalizeRegistryOrigin(raw);
    } catch {
        return undefined;
    }
    if (isErdenWebsiteOrigin(origin)) {
        return DEFAULT_REGISTRY_ORIGIN;
    }
    return origin === raw ? origin : undefined;
}

/** The message for a typed `--registry` value that is not one origin, naming the hosted registry as the example. */
export const REGISTRY_ORIGIN_USAGE = `--registry must be one canonical HTTP(S) origin, such as ${DEFAULT_REGISTRY_ORIGIN}`;

/** A project manifest whose `registry` names the Erden website. */
export class RegistryWebsiteError extends Error {
    readonly code = 'REGISTRY_IS_WEBSITE' as const;

    constructor(readonly origin: string) {
        super(
            `The project manifest's registry, ${origin}, is the Erden website, not a registry. Set "registry" to "${DEFAULT_REGISTRY_ORIGIN}".`,
        );
        this.name = 'RegistryWebsiteError';
    }
}

/**
 * A registry origin read from a project manifest. Naming the website is refused with the fix rather than rewritten:
 * the manifest is committed and published, and the registry accepts a publication only when the manifest names that
 * registry exactly.
 */
export function projectRegistryOrigin<Origin extends string | undefined>(origin: Origin): Origin {
    if (origin !== undefined && isErdenWebsiteOrigin(origin)) {
        throw new RegistryWebsiteError(origin);
    }
    return origin;
}

/** The two lines a command prints for a manifest that names the website. */
export function renderRegistryWebsiteError(error: RegistryWebsiteError): string {
    return `Erden could not complete [${error.code}]\n${error.message}\n`;
}

export class CliRegistryUsageError extends Error {
    constructor(message: string) {
        super(message);
        this.name = 'CliRegistryUsageError';
    }
}

export interface CliRegistryTextSink {
    readonly write: (text: string) => void;
}

export interface CliDependencyRegistryRuntime {
    readonly readCredential: (registryOrigin: string) => StoredCliCredentialRevision | null;
    readonly resolveAlias: (input: ResolveRegistryAliasRequest) => ReturnType<typeof resolveRegistryAlias>;
    readonly listReleases: (input: ListRegistryReleasesRequest) => ReturnType<typeof listRegistryReleases>;
    readonly getExactRelease: (input: GetExactRegistryReleaseRequest) => ReturnType<typeof getExactRegistryRelease>;
    readonly openArchive: (input: OpenRegistryArchiveRequest) => Promise<RegistryArchiveReadLease>;
    readonly now: () => number;
}

export interface CliDependencyRegistryComposition {
    readonly releaseIndex: RegistryReleaseIndexReaderShape;
    readonly archives: DependencyArchiveReaderShape;
}

export interface CliPublicationRuntime {
    readonly readCredential: (registryOrigin: string) => StoredCliCredentialRevision | null;
    readonly upload: (input: PublicationUploadInput) => Promise<PublicationAttemptView>;
    readonly getAttempt: (
        input: Readonly<{
            readonly registryOrigin: string;
            readonly attemptId: string;
            readonly bearer: string;
            readonly signal?: AbortSignal;
        }>,
    ) => Promise<PublicationAttemptView>;
    readonly getReport: (
        input: Readonly<{
            readonly registryOrigin: string;
            readonly attemptId: string;
            readonly bearer: string;
            readonly signal?: AbortSignal;
        }>,
    ) => Promise<PublicationReportSummaryV1>;
    readonly archiveSource: (report: PackProjectReport) => Promise<PublicationUploadInput['open']>;
    readonly interactive: () => boolean;
    readonly confirmCreate: (
        input: Readonly<{
            readonly alias: string;
            readonly canonicalIri: string;
            readonly visibility: 'private' | 'public';
        }>,
    ) => Promise<boolean>;
    readonly now: () => number;
    readonly sleep: (milliseconds: number, signal?: AbortSignal) => Promise<void>;
}

export interface CliRegistryCommandContext {
    readonly cwd: () => string;
    readonly stdout: CliRegistryTextSink;
    readonly stderr: CliRegistryTextSink;
    readonly pack: PackProjectServiceShape;
    readonly publication?: CliPublicationRuntime;
    /** This CLI's release, named beside a minimum version in recovery details. */
    readonly cliVersion?: string;
}

/**
 * Why a registry command stopped before or after talking to the registry, as its own code. The first line a command
 * prints keeps its one code (`CLI_PUBLISH_FAILED`, `CLI_PUBLICATION_FAILED`); this names which of the situations
 * behind that code it was, so the recovery details can be exact.
 */
export type CliRegistryStopCode =
    | 'CLI_NOT_SIGNED_IN'
    | 'CLI_PUBLICATION_RESPONSE_MISMATCH'
    | 'CLI_PUBLISH_PROJECT_CHANGED'
    | 'CLI_REGISTRY_UNNAMED'
    | 'CLI_RUNTIME_UNAVAILABLE';

export class CliRegistryStop extends Error {
    readonly code: CliRegistryStopCode;

    constructor(code: CliRegistryStopCode) {
        super(code);
        this.name = 'CliRegistryStop';
        this.code = code;
    }
}

/** The codes below a failed registry command, most specific first. */
function stopCodes(cause: unknown): ReadonlyArray<string> {
    if (cause instanceof CliRegistryStop || cause instanceof RegistryClientError || cause instanceof PackProjectError) {
        return [cause.code];
    }
    const code =
        cause !== null && typeof cause === 'object'
            ? (Object.getOwnPropertyDescriptor(cause, 'code')?.value as unknown)
            : undefined;
    return typeof code === 'string' && /^[A-Z][A-Z0-9_]{2,127}$/u.test(code) ? [code] : [];
}

function failRegistry(
    context: Pick<CliRegistryCommandContext, 'cliVersion' | 'stderr'>,
    failure: Omit<CliFailure, 'cliVersion' | 'exitCode'> & { readonly exitCode?: number },
): number {
    const exitCode = failure.exitCode ?? 3;
    writeCliFailure(context.stderr, {
        ...failure,
        exitCode,
        ...(context.cliVersion === undefined ? {} : { cliVersion: context.cliVersion }),
    });
    return exitCode;
}

interface FileIdentity {
    readonly dev: bigint;
    readonly ino: bigint;
    readonly mode: bigint;
    readonly nlink: bigint;
    readonly size: bigint;
    readonly mtimeNs: bigint;
    readonly ctimeNs: bigint;
}

function identity(value: BigIntStats): FileIdentity {
    return Object.freeze({
        dev: value.dev,
        ino: value.ino,
        mode: value.mode,
        nlink: value.nlink,
        size: value.size,
        mtimeNs: value.mtimeNs,
        ctimeNs: value.ctimeNs,
    });
}

function sameIdentity(left: FileIdentity, right: FileIdentity): boolean {
    return (
        left.dev === right.dev &&
        left.ino === right.ino &&
        left.mode === right.mode &&
        left.nlink === right.nlink &&
        left.size === right.size &&
        left.mtimeNs === right.mtimeNs &&
        left.ctimeNs === right.ctimeNs
    );
}

function safeArchiveIdentity(value: BigIntStats, report: PackProjectReport): FileIdentity {
    if (
        !value.isFile() ||
        value.isSymbolicLink() ||
        value.nlink !== 1n ||
        value.size !== BigInt(report.archive.byteSize)
    ) {
        throw new Error('unsafe publication archive');
    }
    return identity(value);
}

async function closeHandle(handle: FileHandle | undefined): Promise<void> {
    if (handle !== undefined) {
        await handle.close();
    }
}

export async function makeNodePublicationArchiveSource(
    rawReport: PackProjectReport,
): Promise<PublicationUploadInput['open']> {
    const report = decodePackProjectReport(rawReport);
    const path = report.output.path;
    const canonicalPath = await realpath(path);
    if (canonicalPath !== resolve(path)) {
        throw new Error('unsafe publication archive path');
    }
    const snapshot = safeArchiveIdentity(await lstat(path, { bigint: true }), report);
    return () =>
        Object.freeze({
            [Symbol.asyncIterator]: async function* (): AsyncGenerator<Uint8Array> {
                if (
                    (await realpath(path)) !== canonicalPath ||
                    !sameIdentity(snapshot, safeArchiveIdentity(await lstat(path, { bigint: true }), report))
                ) {
                    throw new Error('publication archive changed');
                }
                let handle: FileHandle | undefined;
                try {
                    handle = await open(path, 'r');
                    const opened = safeArchiveIdentity(await handle.stat({ bigint: true }), report);
                    if (!sameIdentity(snapshot, opened)) {
                        throw new Error('publication archive changed');
                    }
                    const buffer = new Uint8Array(ARCHIVE_CHUNK_BYTES);
                    let position = 0;
                    while (position < report.archive.byteSize) {
                        const length = Math.min(buffer.byteLength, report.archive.byteSize - position);
                        const { bytesRead } = await handle.read(buffer, 0, length, position);
                        if (bytesRead < 1 || bytesRead > length) {
                            throw new Error('publication archive read failed');
                        }
                        position += bytesRead;
                        yield buffer.slice(0, bytesRead);
                    }
                    const afterHandle = safeArchiveIdentity(await handle.stat({ bigint: true }), report);
                    const afterPath = safeArchiveIdentity(await lstat(path, { bigint: true }), report);
                    if (
                        !sameIdentity(snapshot, afterHandle) ||
                        !sameIdentity(snapshot, afterPath) ||
                        (await realpath(path)) !== canonicalPath
                    ) {
                        throw new Error('publication archive changed');
                    }
                } finally {
                    await closeHandle(handle);
                }
            },
        });
}

function safeTime(value: unknown): number {
    if (typeof value !== 'number' || !Number.isSafeInteger(value) || value < 0 || Object.is(value, -0)) {
        throw new Error('invalid CLI clock');
    }
    return value;
}

function optionalReadCredential(
    runtime: CliDependencyRegistryRuntime,
    registryOrigin: string,
    stderr: CliRegistryTextSink,
): string | undefined {
    const revision = runtime.readCredential(registryOrigin);
    if (revision === null) {
        return undefined;
    }
    if (
        revision.value.origin !== registryOrigin ||
        parseCliCredential(revision.value.credential) === null ||
        revision.value.expiresAt <= safeTime(runtime.now())
    ) {
        throw new RegistryClientError('CLIENT_UNAUTHORIZED');
    }
    if (registryOrigin.startsWith('http://')) {
        stderr.write(`${HTTP_CREDENTIAL_WARNING}\n`);
    }
    return revision.value.credential;
}

async function notFoundAsNull<Value>(operation: () => Promise<Value>): Promise<Value | null> {
    try {
        return await operation();
    } catch (cause) {
        if (cause instanceof RegistryClientError && cause.code === 'CLIENT_NOT_FOUND') {
            return null;
        }
        throw cause;
    }
}

export function makeCliDependencyRegistryComposition(
    runtime: CliDependencyRegistryRuntime,
    stderr: CliRegistryTextSink,
): CliDependencyRegistryComposition {
    function bearer(registryOrigin: string): string | undefined {
        return optionalReadCredential(runtime, registryOrigin, stderr);
    }
    const releaseIndex = Object.freeze<RegistryReleaseIndexReaderShape>({
        resolveAlias: async (registryOrigin, alias, signal) => {
            const credentialValue = bearer(registryOrigin);
            return await notFoundAsNull(
                async () =>
                    await runtime.resolveAlias({
                        registryOrigin,
                        alias,
                        ...(credentialValue === undefined ? {} : { bearer: credentialValue }),
                        ...(signal === undefined ? {} : { signal }),
                    }),
            );
        },
        listPage: async (registryOrigin, canonicalIri, cursor, signal) => {
            const credentialValue = bearer(registryOrigin);
            return await notFoundAsNull(
                async () =>
                    await runtime.listReleases({
                        registryOrigin,
                        canonicalIri,
                        cursor,
                        ...(credentialValue === undefined ? {} : { bearer: credentialValue }),
                        ...(signal === undefined ? {} : { signal }),
                    }),
            );
        },
        getExactRelease: async (registryOrigin, canonicalIri, version, signal) => {
            const credentialValue = bearer(registryOrigin);
            return await notFoundAsNull(
                async () =>
                    await runtime.getExactRelease({
                        registryOrigin,
                        canonicalIri,
                        version,
                        ...(credentialValue === undefined ? {} : { bearer: credentialValue }),
                        ...(signal === undefined ? {} : { signal }),
                    }),
            );
        },
    });
    const archives = Object.freeze<DependencyArchiveReaderShape>({
        fetchArchive: async (registryOrigin, locked, signal) => {
            const credentialValue = bearer(registryOrigin);
            const lease = await notFoundAsNull(
                async () =>
                    await runtime.openArchive({
                        registryOrigin,
                        canonicalIri: locked.canonicalIri,
                        version: locked.version,
                        archiveSha256: locked.archiveSha256,
                        ...(credentialValue === undefined ? {} : { bearer: credentialValue }),
                        ...(signal === undefined ? {} : { signal }),
                    }),
            );
            if (lease === null) {
                return null;
            }
            return Object.freeze({
                [Symbol.asyncIterator]: async function* (): AsyncGenerator<Uint8Array> {
                    try {
                        for await (const chunk of lease.bytes) {
                            yield chunk;
                        }
                    } finally {
                        await lease.close();
                    }
                },
            });
        },
    });
    return Object.freeze({ releaseIndex, archives });
}

export function makeNodeCliDependencyRegistryComposition(
    stderr: CliRegistryTextSink,
): CliDependencyRegistryComposition {
    return makeCliDependencyRegistryComposition(
        Object.freeze({
            readCredential: (registryOrigin: string) => readStoredCliCredential(registryOrigin),
            resolveAlias: async (input: ResolveRegistryAliasRequest) => await resolveRegistryAlias(input),
            listReleases: async (input: ListRegistryReleasesRequest) => await listRegistryReleases(input),
            getExactRelease: async (input: GetExactRegistryReleaseRequest) => await getExactRegistryRelease(input),
            openArchive: async (input: OpenRegistryArchiveRequest) => await openRegistryArchive(input),
            now: () => Date.now(),
        }),
        stderr,
    );
}

async function sleep(milliseconds: number, signal?: AbortSignal): Promise<void> {
    await new Promise<void>((resolvePromise, reject) => {
        function aborted(): void {
            clearTimeout(timer);
            signal?.removeEventListener('abort', aborted);
            reject(new Error('publication wait cancelled'));
        }
        const timer = setTimeout(() => {
            signal?.removeEventListener('abort', aborted);
            resolvePromise();
        }, milliseconds);
        if (signal?.aborted === true) {
            aborted();
        } else {
            signal?.addEventListener('abort', aborted, { once: true });
        }
    });
}

export const nodeCliPublicationRuntime: CliPublicationRuntime = Object.freeze({
    readCredential: (registryOrigin: string) => readStoredCliCredential(registryOrigin),
    upload: async (input: PublicationUploadInput) => await uploadPublication(input),
    getAttempt: async (input: Parameters<CliPublicationRuntime['getAttempt']>[0]) => await getPublicationAttempt(input),
    getReport: async (input: Parameters<CliPublicationRuntime['getReport']>[0]) => await getPublicationReport(input),
    archiveSource: makeNodePublicationArchiveSource,
    interactive: () => process.stdin.isTTY && process.stderr.isTTY,
    confirmCreate: async ({
        alias,
        canonicalIri,
        visibility,
    }: Parameters<CliPublicationRuntime['confirmCreate']>[0]) => {
        function terminal(value: string): string {
            return terminalText(value);
        }
        const prompt = `Create registry project?\nAlias: ${terminal(alias)}\nCanonical IRI: ${terminal(canonicalIri)}\nVisibility: ${visibility}\nContinue? [y/N] `;
        const interface_ = createInterface({ input: process.stdin, output: process.stderr });
        try {
            return /^(?:y|yes)$/iu.test((await interface_.question(prompt)).trim());
        } finally {
            interface_.close();
        }
    },
    now: () => Date.now(),
    sleep,
});

export function terminalText(value: string): string {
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

function markOnce(seen: Set<string>, flag: string): void {
    if (seen.has(flag)) {
        throw new CliRegistryUsageError(`${flag} may be specified only once`);
    }
    seen.add(flag);
}

function requireValue(arguments_: ReadonlyArray<string>, index: number, flag: string): string {
    const value = arguments_[index + 1];
    if (value === undefined || value.startsWith('-')) {
        throw new CliRegistryUsageError(`${flag} requires a value`);
    }
    return value;
}

interface PublishArguments {
    readonly version: string;
    readonly projectDirectory?: string;
    readonly config?: string;
    readonly output?: string;
    readonly create: boolean;
    readonly visibility?: 'private' | 'public';
    readonly yes: boolean;
    readonly json: boolean;
    readonly wait: boolean;
}

function parsePublishArguments(arguments_: ReadonlyArray<string>): PublishArguments {
    const positional: string[] = [];
    const seen = new Set<string>();
    let config: string | undefined;
    let output: string | undefined;
    let create = false;
    let visibility: 'private' | 'public' | undefined;
    let yes = false;
    let json = false;
    let wait = true;
    for (let index = 0; index < arguments_.length; index += 1) {
        const argument = arguments_[index] as string;
        if (argument === '--create' || argument === '--yes' || argument === '--json' || argument === '--no-wait') {
            markOnce(seen, argument);
            if (argument === '--create') {
                create = true;
            } else if (argument === '--yes') {
                yes = true;
            } else if (argument === '--no-wait') {
                wait = false;
            } else {
                json = true;
            }
        } else if (argument === '--config' || argument === '--output' || argument === '--visibility') {
            markOnce(seen, argument);
            const value = requireValue(arguments_, index, argument);
            if (argument === '--config') {
                config = value;
            } else if (argument === '--output') {
                output = value;
            } else {
                if (value !== 'private' && value !== 'public') {
                    throw new CliRegistryUsageError('--visibility must be public or private');
                }
                visibility = value;
            }
            index += 1;
        } else if (argument.startsWith('-')) {
            throw new CliRegistryUsageError(`unknown publish flag: ${argument}`);
        } else {
            positional.push(argument);
        }
    }
    if (positional.length < 1 || positional.length > 2) {
        throw new CliRegistryUsageError('publish requires a version and accepts at most one project directory');
    }
    let version: string;
    try {
        version = decodePublicationExactVersion(positional[0]);
    } catch {
        throw new CliRegistryUsageError('publish requires one exact semantic version');
    }
    if (config !== undefined && positional.length === 2) {
        throw new CliRegistryUsageError('publish cannot combine a project directory with --config');
    }
    if (!create && (visibility !== undefined || yes)) {
        throw new CliRegistryUsageError('--visibility and --yes require --create');
    }
    if (yes && visibility === undefined) {
        throw new CliRegistryUsageError('--yes requires an explicit --visibility');
    }
    return Object.freeze({
        version,
        ...(positional[1] === undefined ? {} : { projectDirectory: positional[1] }),
        ...(config === undefined ? {} : { config }),
        ...(output === undefined ? {} : { output }),
        create,
        ...(visibility === undefined ? {} : { visibility }),
        yes,
        json,
        wait,
    });
}

interface PublicationArguments {
    readonly attemptId: string;
    readonly registry?: string;
    readonly wait: boolean;
    readonly report: boolean;
    readonly json: boolean;
}

function parsePublicationArguments(arguments_: ReadonlyArray<string>): PublicationArguments {
    const positional: string[] = [];
    const seen = new Set<string>();
    let registry: string | undefined;
    let wait = false;
    let report = false;
    let json = false;
    for (let index = 0; index < arguments_.length; index += 1) {
        const argument = arguments_[index] as string;
        if (argument === '--wait' || argument === '--report' || argument === '--json') {
            markOnce(seen, argument);
            if (argument === '--wait') {
                wait = true;
            } else if (argument === '--report') {
                report = true;
            } else {
                json = true;
            }
        } else if (argument === '--registry') {
            markOnce(seen, argument);
            registry = requireValue(arguments_, index, argument);
            index += 1;
        } else if (argument.startsWith('-')) {
            throw new CliRegistryUsageError(`unknown publication flag: ${argument}`);
        } else {
            positional.push(argument);
        }
    }
    if (positional.length !== 1) {
        throw new CliRegistryUsageError('publication requires exactly one attempt id');
    }
    let attemptId: string;
    try {
        attemptId = decodePublicationOpaqueId(positional[0]);
    } catch {
        throw new CliRegistryUsageError('publication requires one canonical attempt id');
    }
    if (registry !== undefined) {
        const canonical = typedRegistryOrigin(registry);
        if (canonical === undefined) {
            throw new CliRegistryUsageError(REGISTRY_ORIGIN_USAGE);
        }
        registry = canonical;
    }
    return Object.freeze({ attemptId, ...(registry === undefined ? {} : { registry }), wait, report, json });
}

function selection(
    cwd: string,
    projectDirectory: string | undefined,
    config: string | undefined,
): Readonly<{
    readonly from?: string;
    readonly explicitPath?: string;
}> {
    return config === undefined
        ? Object.freeze({ from: projectDirectory === undefined ? cwd : resolve(cwd, projectDirectory) })
        : Object.freeze({ explicitPath: resolve(cwd, config) });
}

function registryFromManifest(manifest: ReturnType<typeof loadManifest>): string {
    const registry = projectRegistryOrigin(manifest.manifest.registry);
    if (registry === undefined || normalizeRegistryOrigin(registry) !== registry) {
        throw new CliRegistryStop('CLI_REGISTRY_UNNAMED');
    }
    return registry;
}

function credential(runtime: CliPublicationRuntime, registryOrigin: string): string {
    const revision = runtime.readCredential(registryOrigin);
    if (
        revision === null ||
        revision.value.origin !== registryOrigin ||
        parseCliCredential(revision.value.credential) === null ||
        revision.value.expiresAt <= safeTime(runtime.now())
    ) {
        throw new CliRegistryStop('CLI_NOT_SIGNED_IN');
    }
    return revision.value.credential;
}

function appendIdempotencyPart(hash: ReturnType<typeof createHash>, value: string): void {
    const bytes = Buffer.from(value, 'utf8');
    hash.update(String(bytes.byteLength)).update(':').update(bytes).update(';');
}

export function publicationIdempotencyKey(
    registryOrigin: string,
    report: PackProjectReport,
    create: false | 'private' | 'public',
): string {
    if (normalizeRegistryOrigin(registryOrigin) !== registryOrigin) {
        throw new TypeError('publication registry origin is not canonical');
    }
    const value = decodePackProjectReport(report);
    const hash = createHash('sha256').update('erden.cli-publish-idempotency/v1\0');
    for (const part of [
        registryOrigin,
        value.project.canonicalIri,
        value.project.alias,
        value.version,
        value.archive.sha256,
        String(value.archive.byteSize),
        value.archive.manifestSha256,
        create === false ? 'existing' : `create:${create}`,
    ]) {
        appendIdempotencyPart(hash, part);
    }
    return `publish:${hash.digest('hex')}`;
}

function emitWarning(origin: string, stderr: CliRegistryTextSink): void {
    if (origin.startsWith('http://')) {
        stderr.write(`${HTTP_CREDENTIAL_WARNING}\n`);
    }
}

// The attempt carries a closed code and not the check's message, so the CLI says what the code means.
const REASONER_SIZE_REFUSALS: Readonly<Record<string, string>> = Object.freeze({
    CHECK_REQUEST_TOO_LARGE:
        "The ontology is too large to reason on this registry: its reasoner request is over the registry's size limit, ERDEN_REASONER_MAX_REQUEST_BYTES. Only the registry's operator can raise it, and `erden check` here may pass under a higher limit.",
    CHECK_STDOUT_OVERFLOW:
        "The ontology is too large to reason on this registry: the reasoner's answer is over the registry's size limit, ERDEN_REASONER_MAX_REQUEST_BYTES. Only the registry's operator can raise it, and `erden check` here may pass under a higher limit.",
});

/**
 * A candidate the validator refused before it could write a report. The code names no finding, and both causes can be
 * reproduced locally: statements outside the profile (`erden check`) and packaging lint errors (`erden lint`).
 */
const CANDIDATE_VALIDATION_REFUSAL =
    'The registry refused the package before reasoning. Run `erden check` and `erden lint --release-version <version>` on the project: one of them lists what the registry found, with the fix.';

function renderAttempt(attempt: PublicationAttemptView): string {
    const refusal =
        attempt.failure === null
            ? undefined
            : attempt.failure.code === 'PUBLICATION_CANDIDATE_VALIDATION_FAILED'
              ? CANDIDATE_VALIDATION_REFUSAL
              : (Object.getOwnPropertyDescriptor(REASONER_SIZE_REFUSALS, attempt.failure.code)?.value as
                    | string
                    | undefined);
    const failure =
        attempt.failure === null
            ? ''
            : `\nFailure: ${terminalText(attempt.failure.kind)}/${terminalText(attempt.failure.code)}${refusal === undefined ? '' : `\n${refusal}`}`;
    return `Publication ${terminalText(attempt.attemptId)}: ${terminalText(attempt.state)}\nProject: ${terminalText(attempt.project.preferredAlias)}@${terminalText(attempt.version)} (${terminalText(attempt.project.canonicalIri)})\nVisibility: ${attempt.project.visibility}${failure}\n`;
}

/**
 * The members-only browser report for an attempt, in the canonical `%3A` form the registry serves directly. Human
 * output only: `--json` stays the closed `erden.publication-attempt/v1` and `erden.cli-publication/v1` encodings.
 */
export function publicationReportPageUrl(registryOrigin: string, attemptId: string): string {
    return `${registryOrigin}/publications/${encodeURIComponent(attemptId)}/report`;
}

function renderReportPage(registryOrigin: string, attempt: PublicationAttemptView): string {
    return `Report page: ${terminalText(publicationReportPageUrl(registryOrigin, attempt.attemptId))}\n`;
}

function renderReport(report: PublicationReportSummaryV1): string {
    const validation = report.validation;
    if (validation === null) {
        return `Report: ${report.outcome}\n`;
    }
    const stages = Object.entries(validation.stages)
        .map(([name, status]) => `${terminalText(name)}=${terminalText(status)}`)
        .join(', ');
    const shacl =
        validation.shaclCounts === null
            ? ''
            : `\nSHACL: violation=${String(validation.shaclCounts.violation)}, warning=${String(validation.shaclCounts.warning)}, info=${String(validation.shaclCounts.info)}${
                  validation.stages.shacl === 'failed' && validation.shaclCounts.violation === 0
                      ? '\nSHACL failed with no violation: shapes did not fire on their self-test fixtures, or the shapes use SHACL the engine cannot run. erden check on the project names the shapes, as does the report page.'
                      : ''
              }`;
    const questions =
        validation.competencyQuestionCounts === null
            ? ''
            : `\nCompetency questions: executed=${String(validation.competencyQuestionCounts.executed)}, dormant=${String(validation.competencyQuestionCounts.dormant)}`;
    return `Report: ${report.outcome}\nValidation: ${validation.status}\nStages: ${stages}\nWarnings: ${String(validation.warningCount)}${shacl}${questions}\n`;
}

function canonicalCombinedOutput(attempt: PublicationAttemptView, report: PublicationReportSummaryV1): string {
    const attemptValue: unknown = JSON.parse(new TextDecoder().decode(encodePublicationAttemptView(attempt)));
    const reportValue: unknown = JSON.parse(new TextDecoder().decode(encodePublicationReportSummary(report)));
    return `${JSON.stringify({ attempt: attemptValue, report: reportValue, schema: 'erden.cli-publication/v1' })}\n`;
}

/** The next step when packing failed because this source checkout has no reasoner build. */
function publishGuidance(cause: unknown): string {
    const guidance = toolchainGuidance(cause);
    return guidance === null ? '' : `Next step: ${guidance}\n`;
}

/**
 * Follows an accepted publication until the registry decides. Progress goes to stderr, so stdout stays the one final
 * result, and `--json` stays quiet. A failed poll is not a failed publication: it says nothing about the job, so polling
 * continues until the failures alone have lasted too long. If the wait runs out, it returns the last state it knows.
 */
async function followPublication(
    runtime: CliPublicationRuntime,
    accepted: PublicationAttemptView,
    registryOrigin: string,
    bearer: string,
    stderr: CliRegistryTextSink,
    quiet: boolean,
): Promise<Readonly<{ attempt: PublicationAttemptView; finished: boolean }>> {
    let attempt = accepted;
    const started = safeTime(runtime.now());
    const deadline = safeTime(started + PUBLISH_WAIT_MILLISECONDS);
    let lastAnswer = started;
    let lastProgress = started;
    function progress(text: string): void {
        if (!quiet) {
            stderr.write(`${text}\n`);
        }
    }
    if (active(attempt)) {
        progress(`Waiting for ${attempt.attemptId} (${attempt.state}). Use --no-wait to return without waiting.`);
    }
    while (active(attempt)) {
        const now = safeTime(runtime.now());
        if (now >= deadline || now - lastAnswer >= PUBLISH_POLL_FAILURE_MILLISECONDS) {
            return Object.freeze({ attempt, finished: false });
        }
        await runtime.sleep(Math.min(PUBLISH_POLL_MILLISECONDS, deadline - now));
        let next: PublicationAttemptView;
        try {
            next = await runtime.getAttempt(
                Object.freeze({
                    registryOrigin,
                    attemptId: accepted.attemptId,
                    bearer,
                    signal: AbortSignal.timeout(PUBLISH_POLL_REQUEST_MILLISECONDS),
                }),
            );
        } catch {
            continue;
        }
        if (next.attemptId !== accepted.attemptId) {
            throw new CliRegistryStop('CLI_PUBLICATION_RESPONSE_MISMATCH');
        }
        const answered = safeTime(runtime.now());
        lastAnswer = answered;
        if (next.state !== attempt.state) {
            progress(`${accepted.attemptId}: ${next.state}`);
            lastProgress = answered;
        } else if (answered - lastProgress >= PUBLISH_PROGRESS_MILLISECONDS) {
            progress(
                `${accepted.attemptId}: still ${next.state} after ${String(Math.round((answered - started) / 1_000))} s`,
            );
            lastProgress = answered;
        }
        attempt = next;
    }
    return Object.freeze({ attempt, finished: true });
}

export async function runPublishCommand(
    arguments_: ReadonlyArray<string>,
    context: CliRegistryCommandContext,
): Promise<number> {
    const options = parsePublishArguments(arguments_);
    const runtime = context.publication;
    if (runtime === undefined) {
        return failRegistry(context, {
            command: 'publish',
            json: options.json,
            code: 'CLI_PUBLISH_FAILED',
            message: 'Erden publish could not complete',
            rendered: 'Erden publish could not complete [CLI_PUBLISH_FAILED]\n',
            relatedCodes: ['CLI_RUNTIME_UNAVAILABLE'],
        });
    }
    if (options.create && !options.yes && !runtime.interactive()) {
        throw new CliRegistryUsageError('noninteractive creation requires --visibility and --yes');
    }
    const cwd = context.cwd();
    const selected = selection(cwd, options.projectDirectory, options.config);
    try {
        const before = loadManifest(selected);
        const registryOrigin = registryFromManifest(before);
        const visibility = options.create ? (options.visibility ?? 'private') : undefined;
        if (options.create && !options.yes) {
            const confirmed = await runtime.confirmCreate(
                Object.freeze({
                    alias: before.manifest.alias,
                    canonicalIri: before.manifest.canonicalIri,
                    visibility: visibility as 'private' | 'public',
                }),
            );
            if (!confirmed) {
                context.stdout.write('Publication cancelled.\n');
                return 0;
            }
        }
        const bearer = credential(runtime, registryOrigin);
        const report = decodePackProjectReport(
            await Effect.runPromise(
                context.pack.pack({
                    version: options.version,
                    registryOrigin,
                    ...(options.config === undefined
                        ? options.projectDirectory === undefined
                            ? { from: cwd }
                            : { from: resolve(cwd, options.projectDirectory) }
                        : { manifestPath: resolve(cwd, options.config) }),
                    ...(options.output === undefined ? {} : { outputPath: resolve(cwd, options.output) }),
                }),
            ),
        );
        const after = loadManifest({ explicitPath: before.filePath });
        if (
            after.filePath !== before.filePath ||
            after.projectRoot !== before.projectRoot ||
            registryFromManifest(after) !== registryOrigin ||
            after.manifest.alias !== before.manifest.alias ||
            after.manifest.canonicalIri !== before.manifest.canonicalIri ||
            report.project.alias !== before.manifest.alias ||
            report.project.canonicalIri !== before.manifest.canonicalIri ||
            report.version !== options.version
        ) {
            throw new CliRegistryStop('CLI_PUBLISH_PROJECT_CHANGED');
        }
        const ignoreNotes = options.json ? '' : renderPackIgnoreNotes(report);
        if (ignoreNotes.length > 0) {
            // Before upload, so the publisher sees which files .gitignore and .erdenignore rules kept out or let in.
            context.stderr.write(ignoreNotes);
        }
        const create = options.create ? (visibility as 'private' | 'public') : false;
        const openArchive = await runtime.archiveSource(report);
        const idempotencyKey = publicationIdempotencyKey(registryOrigin, report, create);
        const cancellation = new AbortController();
        const timer = setTimeout(() => {
            cancellation.abort();
        }, PUBLICATION_UPLOAD_MILLISECONDS);
        timer.unref();
        let attempt: PublicationAttemptView;
        try {
            emitWarning(registryOrigin, context.stderr);
            attempt = await runtime.upload(
                Object.freeze({
                    registryOrigin,
                    bearer,
                    create,
                    idempotencyKey,
                    archiveSha256: report.archive.sha256,
                    byteSize: report.archive.byteSize,
                    canonicalIri: report.project.canonicalIri,
                    preferredAlias: report.project.alias,
                    version: report.version,
                    open: openArchive,
                    signal: cancellation.signal,
                }),
            );
        } finally {
            clearTimeout(timer);
        }
        if (
            attempt.project.preferredAlias !== report.project.alias ||
            attempt.project.canonicalIri !== report.project.canonicalIri ||
            attempt.version !== report.version ||
            (create !== false && attempt.project.visibility !== create)
        ) {
            throw new CliRegistryStop('CLI_PUBLICATION_RESPONSE_MISMATCH');
        }
        const followed = options.wait
            ? await followPublication(runtime, attempt, registryOrigin, bearer, context.stderr, options.json)
            : Object.freeze({ attempt, finished: true });
        context.stdout.write(
            options.json
                ? new TextDecoder().decode(encodePublicationAttemptView(followed.attempt))
                : `${renderAttempt(followed.attempt)}${renderReportPage(registryOrigin, followed.attempt)}`,
        );
        if (!followed.finished) {
            return failRegistry(context, {
                command: 'publish',
                json: options.json,
                code: 'CLI_PUBLICATION_TIMEOUT',
                message: `The wait for publication ${followed.attempt.attemptId} expired; it may still finish`,
                rendered: `Erden publication wait expired [CLI_PUBLICATION_TIMEOUT]\nThe publication may still finish. Check it with: erden publication ${followed.attempt.attemptId} --registry ${registryOrigin} --wait\n`,
            });
        }
        return followed.attempt.state === 'failed'
            ? failedAttempt(context, 'publish', options.json, followed.attempt)
            : 0;
    } catch (cause) {
        if (cause instanceof RegistryWebsiteError) {
            return failRegistry(context, {
                command: 'publish',
                json: options.json,
                code: cause.code,
                message: cause.message,
                rendered: renderRegistryWebsiteError(cause),
            });
        }
        // A local packing refusal (for example a stale erden.lock) is the author's to fix, so it keeps its own
        // message and remedy; nothing has been uploaded.
        return failRegistry(context, {
            command: 'publish',
            json: options.json,
            code: 'CLI_PUBLISH_FAILED',
            message:
                cause instanceof PackProjectError || cause instanceof RegistryClientError
                    ? cause.message
                    : 'Erden publish could not complete',
            rendered:
                cause instanceof PackProjectError
                    ? `Erden publish could not complete [CLI_PUBLISH_FAILED]\n${renderPackProjectError(cause)}${publishGuidance(cause)}`
                    : 'Erden publish could not complete [CLI_PUBLISH_FAILED]\n',
            relatedCodes: stopCodes(cause),
            cause,
        });
    }
}

function publicationOrigin(explicit: string | undefined, cwd: string): string {
    if (explicit !== undefined) {
        return explicit;
    }
    let manifest: ReturnType<typeof loadManifest>;
    try {
        manifest = loadManifest({ from: cwd });
    } catch (cause) {
        if (cause instanceof ManifestNotFoundError) {
            return DEFAULT_REGISTRY_ORIGIN;
        }
        throw cause;
    }
    return manifest.manifest.registry === undefined ? DEFAULT_REGISTRY_ORIGIN : registryFromManifest(manifest);
}

function active(attempt: PublicationAttemptView): boolean {
    return attempt.state === 'queued' || attempt.state === 'validating';
}

function publicationWaitExpired(context: CliRegistryCommandContext, json: boolean): number {
    return failRegistry(context, {
        command: 'publication',
        json,
        code: 'CLI_PUBLICATION_TIMEOUT',
        message: 'Erden publication wait expired; the publication may still finish',
        rendered: 'Erden publication wait expired [CLI_PUBLICATION_TIMEOUT]\n',
    });
}

/** A publication the registry decided against: its failure code. */
function failedAttempt(
    context: Pick<CliRegistryCommandContext, 'cliVersion' | 'stderr'>,
    command: string,
    json: boolean,
    attempt: PublicationAttemptView,
): number {
    return failRegistry(context, {
        command,
        json,
        code: attempt.failure?.code ?? 'CLI_PUBLICATION_FAILED',
        message: `Publication ${attempt.attemptId} failed`,
        exitCode: 1,
        rendered: '',
    });
}

export async function runPublicationCommand(
    arguments_: ReadonlyArray<string>,
    context: CliRegistryCommandContext,
): Promise<number> {
    const options = parsePublicationArguments(arguments_);
    const runtime = context.publication;
    if (runtime === undefined) {
        return failRegistry(context, {
            command: 'publication',
            json: options.json,
            code: 'CLI_PUBLICATION_FAILED',
            message: 'Erden publication query could not complete',
            rendered: 'Erden publication query could not complete [CLI_PUBLICATION_FAILED]\n',
            relatedCodes: ['CLI_RUNTIME_UNAVAILABLE'],
        });
    }
    const cancellation = new AbortController();
    const deadlineTimer = setTimeout(() => {
        cancellation.abort();
    }, PUBLICATION_WAIT_MILLISECONDS);
    deadlineTimer.unref();
    try {
        const registryOrigin = publicationOrigin(options.registry, context.cwd());
        const bearer = credential(runtime, registryOrigin);
        const started = safeTime(runtime.now());
        const deadline = safeTime(started + PUBLICATION_WAIT_MILLISECONDS);
        emitWarning(registryOrigin, context.stderr);
        let attempt = await runtime.getAttempt(
            Object.freeze({
                registryOrigin,
                attemptId: options.attemptId,
                bearer,
                signal: cancellation.signal,
            }),
        );
        let polls = 1;
        while (options.wait && active(attempt) && polls < PUBLICATION_MAXIMUM_POLLS) {
            const now = safeTime(runtime.now());
            if (now >= deadline) {
                break;
            }
            await runtime.sleep(Math.min(PUBLICATION_POLL_INTERVAL_MILLISECONDS, deadline - now), cancellation.signal);
            attempt = await runtime.getAttempt(
                Object.freeze({
                    registryOrigin,
                    attemptId: options.attemptId,
                    bearer,
                    signal: cancellation.signal,
                }),
            );
            polls += 1;
        }
        if (options.wait && active(attempt)) {
            return publicationWaitExpired(context, options.json);
        }
        let report: PublicationReportSummaryV1 | undefined;
        if (options.report) {
            if (active(attempt)) {
                return failRegistry(context, {
                    command: 'publication',
                    json: options.json,
                    code: 'CLI_PUBLICATION_ACTIVE',
                    message: 'Erden publication report is not ready',
                    rendered: 'Erden publication report is not ready [CLI_PUBLICATION_ACTIVE]\n',
                });
            }
            report = await runtime.getReport(
                Object.freeze({
                    registryOrigin,
                    attemptId: options.attemptId,
                    bearer,
                    signal: cancellation.signal,
                }),
            );
            if (
                report.attemptId !== attempt.attemptId ||
                report.outcome !== (attempt.state === 'succeeded' ? 'succeeded' : 'failed')
            ) {
                throw new CliRegistryStop('CLI_PUBLICATION_RESPONSE_MISMATCH');
            }
        }
        context.stdout.write(
            options.json
                ? report === undefined
                    ? new TextDecoder().decode(encodePublicationAttemptView(attempt))
                    : canonicalCombinedOutput(attempt, report)
                : `${renderAttempt(attempt)}${report === undefined ? '' : renderReport(report)}${renderReportPage(registryOrigin, attempt)}`,
        );
        return attempt.state === 'failed' ? failedAttempt(context, 'publication', options.json, attempt) : 0;
    } catch (cause) {
        if (cause instanceof RegistryWebsiteError) {
            return failRegistry(context, {
                command: 'publication',
                json: options.json,
                code: cause.code,
                message: cause.message,
                rendered: renderRegistryWebsiteError(cause),
            });
        }
        if (cancellation.signal.aborted) {
            return publicationWaitExpired(context, options.json);
        }
        return failRegistry(context, {
            command: 'publication',
            json: options.json,
            code: 'CLI_PUBLICATION_FAILED',
            message:
                cause instanceof RegistryClientError ? cause.message : 'Erden publication query could not complete',
            rendered: 'Erden publication query could not complete [CLI_PUBLICATION_FAILED]\n',
            relatedCodes: stopCodes(cause),
            cause,
        });
    } finally {
        clearTimeout(deadlineTimer);
    }
}
