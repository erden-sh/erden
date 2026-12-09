import { ERROR_RECOVERY_CATALOG, type ErrorRecoveryEntry, type RecoveryStep } from './catalog.js';

export type { ErrorRecoveryEntry, RecoveryStep } from './catalog.js';

/** Where every error code's advisory lives. The page for a code is this address, a slash, and the code's slug. */
export const ERROR_DOCS_BASE_URL = 'https://erden.sh/docs/errors';

/**
 * How to move to the newest Erden CLI on every platform. The install script replaces an installed release of any
 * age, which is why it comes first: 0.1.0 has no `erden upgrade`.
 */
export const ERDEN_UPGRADE_COMMANDS = Object.freeze({
    posix: 'curl -fsSL https://erden.sh/install | sh',
    windows: 'irm https://erden.sh/install.ps1 | iex',
    homebrew: 'brew upgrade erden',
    scoop: 'scoop update erden',
});

/** What a reader, human or agent, needs to recover from one error: all of it travels with the error. */
export interface ErrorRecovery {
    readonly code: string;
    /** One line: what happened and the usual reason. */
    readonly cause: string;
    /** Ordered steps; a step's command runs as written. */
    readonly fix: ReadonlyArray<RecoveryStep>;
    /** The oldest Erden CLI release that gets past this error, when a newer release is the fix. */
    readonly minimumCliVersion?: string;
    /** This CLI's own release, beside `minimumCliVersion`, when the process declared one. */
    readonly cliVersion?: string;
    /** The upgrade commands, present exactly when `minimumCliVersion` is. */
    readonly upgrade?: typeof ERDEN_UPGRADE_COMMANDS;
    /** The code's advisory page. Stable: a code keeps its address. */
    readonly docs: string;
}

/**
 * The last path segment of a code's advisory page: the code in lower case with every run of other characters as one
 * hyphen, so `CHECK_MANIFEST_INVALID` is `check-manifest-invalid` and `unknown-field` stays as it is.
 */
export function errorDocsSlug(code: string): string {
    return code
        .toLowerCase()
        .replace(/[^a-z0-9]+/gu, '-')
        .replace(/^-+|-+$/gu, '');
}

export function errorDocsUrl(code: string): string {
    const slug = errorDocsSlug(code);
    return slug === '' || !hasErrorRecovery(code) ? ERROR_DOCS_BASE_URL : `${ERROR_DOCS_BASE_URL}/${slug}`;
}

export function hasErrorRecovery(code: string): boolean {
    return Object.hasOwn(ERROR_RECOVERY_CATALOG, code);
}

function entryFor(code: string): ErrorRecoveryEntry | undefined {
    return hasErrorRecovery(code) ? ERROR_RECOVERY_CATALOG[code] : undefined;
}

export interface ErrorRecoveryContext {
    /** A minimum CLI release learned from the failing input, such as a manifest's `requires.cli`. */
    readonly minimumCliVersion?: string;
    /** This CLI's release. */
    readonly cliVersion?: string;
}

const UPGRADE_STEP: RecoveryStep = Object.freeze({
    description: 'Upgrade the Erden CLI to the newest release, then run the command again',
    command: ERDEN_UPGRADE_COMMANDS.posix,
});

/**
 * The recovery details for a code. A code this release has no entry for still gets an answer: it names the docs
 * index and the upgrade, because the usual reason is a registry or a package newer than this CLI.
 */
export function errorRecovery(code: string, context: ErrorRecoveryContext = {}): ErrorRecovery {
    const entry = entryFor(code);
    const minimumCliVersion = context.minimumCliVersion ?? entry?.minimumCliVersion;
    const versioned =
        minimumCliVersion === undefined
            ? {}
            : {
                  minimumCliVersion,
                  ...(context.cliVersion === undefined ? {} : { cliVersion: context.cliVersion }),
                  upgrade: ERDEN_UPGRADE_COMMANDS,
              };
    if (entry === undefined) {
        return Object.freeze({
            code,
            cause: 'This Erden release has no recovery details for this code; a newer registry, package or CLI may have introduced it.',
            fix: Object.freeze([
                UPGRADE_STEP,
                Object.freeze({ description: `Look the code up in the error reference: ${ERROR_DOCS_BASE_URL}` }),
            ]),
            ...versioned,
            docs: ERROR_DOCS_BASE_URL,
        });
    }
    const fix =
        minimumCliVersion !== undefined && !entry.fix.some((step) => step.command === ERDEN_UPGRADE_COMMANDS.posix)
            ? [UPGRADE_STEP, ...entry.fix]
            : entry.fix;
    return Object.freeze({
        code,
        cause: entry.cause,
        fix: Object.freeze(fix.map((step) => Object.freeze({ ...step }))),
        ...versioned,
        docs: errorDocsUrl(code),
    });
}

function singleLine(value: string): string {
    return value.replace(/[\u0000-\u001f\u007f-\u009f\u2028\u2029]+/gu, ' ').trim();
}

/** The recovery details as terminal lines, ending in a newline, to print under an error's own lines. */
export function renderErrorRecovery(recovery: ErrorRecovery): string {
    const lines = [`Cause: ${singleLine(recovery.cause)}`];
    if (recovery.minimumCliVersion !== undefined) {
        lines.push(
            `Needs: Erden CLI ${recovery.minimumCliVersion} or newer` +
                (recovery.cliVersion === undefined ? '' : ` (this is ${recovery.cliVersion})`),
        );
    }
    if (recovery.fix.length > 0) {
        lines.push('Fix:');
        recovery.fix.forEach((step, index) => {
            lines.push(`  ${String(index + 1)}. ${singleLine(step.description)}`);
            if (step.command !== undefined) {
                lines.push(`     $ ${singleLine(step.command)}`);
            }
        });
    }
    lines.push(`Docs: ${recovery.docs}`);
    return `${lines.join('\n')}\n`;
}

export interface CliErrorDiagnostic {
    readonly code: string;
    readonly message: string;
    readonly file?: string | null;
    readonly line?: number | null;
    readonly column?: number | null;
}

/**
 * What `--json` writes to standard error when a command does not succeed: one line, the last one. Standard output
 * keeps only result documents, so it is empty or holds the command's report exactly as before.
 */
export interface CliErrorDocument {
    readonly schema: 'erden.error/v1';
    readonly command: string;
    readonly code: string;
    readonly message: string;
    readonly exitCode: number;
    readonly cliVersion?: string;
    readonly stage?: string;
    readonly diagnostics: ReadonlyArray<CliErrorDiagnostic>;
    /** The coded errors below this one, outermost first: which of the situations behind `code` this was. */
    readonly causes?: ReadonlyArray<Readonly<{ code: string; message: string }>>;
    readonly recovery: ErrorRecovery;
    /**
     * The more specific codes inside this error, most specific first, each with its own recovery: a diagnostic's code,
     * a failed check's failure codes, a refused publication's reason.
     */
    readonly related?: ReadonlyArray<ErrorRecovery>;
}

export function encodeCliErrorDocument(document: CliErrorDocument): string {
    return `${JSON.stringify(document)}\n`;
}

/** Every code with an advisory page, sorted, for the docs generator and the guards. */
export function errorRecoveryCodes(): ReadonlyArray<string> {
    return Object.keys(ERROR_RECOVERY_CATALOG).sort((left, right) => (left < right ? -1 : left > right ? 1 : 0));
}
