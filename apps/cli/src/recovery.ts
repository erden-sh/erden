import { basename } from 'node:path';

import {
    encodeCliErrorDocument,
    errorRecovery,
    hasErrorRecovery,
    ManifestParseError,
    renderErrorRecovery,
    type CheckProjectReport,
    type CliErrorDiagnostic,
    type ErrorRecovery,
} from '@erden/contracts';

export interface CliRecoverySink {
    readonly write: (text: string) => void;
}

/** One failed command, as both the lines a person reads and the document `--json` prints. */
export interface CliFailure {
    readonly command: string;
    readonly json: boolean;
    /** The stable code in the first line, such as `INSTALL_PROJECT_MANIFEST_UNAVAILABLE`. */
    readonly code: string;
    readonly message: string;
    readonly exitCode: number;
    readonly cliVersion?: string;
    readonly stage?: string;
    /** The command's own rendering, ending in a newline. Printed first, unchanged, unless `--json` is set. */
    readonly rendered: string;
    /** Diagnostics the rendering already lists. */
    readonly diagnostics?: ReadonlyArray<CliErrorDiagnostic>;
    /** The error, searched for the manifest diagnostics an outer error hides. */
    readonly cause?: unknown;
    /** More codes that explain this failure, most specific first: a publication's reason, a client's code. */
    readonly relatedCodes?: ReadonlyArray<string>;
}

const MAXIMUM_RELATED = 6;
const MAXIMUM_CAUSE_DEPTH = 8;

function terminalText(value: string): string {
    return value
        .replaceAll('\\', '\\\\')
        .replace(
            /[\u0000-\u001f\u007f-\u009f\u061c\u200e\u200f\u2028\u2029\u202a-\u202e\u2066-\u206f]/gu,
            (character) => `\\u${character.charCodeAt(0).toString(16).padStart(4, '0')}`,
        );
}

interface HiddenManifestDiagnostics {
    readonly diagnostics: ReadonlyArray<CliErrorDiagnostic>;
    readonly minimumCliVersion: string | undefined;
}

/**
 * The manifest diagnostics below an error. Install, pack, add, remove, update, path and publish all report an invalid
 * manifest as "unavailable"; the parse error that says which field is at fault is the cause below it.
 */
export function manifestDiagnosticsBelow(error: unknown): HiddenManifestDiagnostics | undefined {
    let current: unknown = error;
    const seen = new Set<unknown>();
    for (let depth = 0; depth < MAXIMUM_CAUSE_DEPTH; depth += 1) {
        if (current === null || typeof current !== 'object' || seen.has(current)) {
            return undefined;
        }
        seen.add(current);
        if (current instanceof ManifestParseError) {
            return {
                diagnostics: current.diagnostics.map((diagnostic) => ({
                    code: diagnostic.code,
                    message: diagnostic.message,
                    file: basename(diagnostic.location.file),
                    line: diagnostic.location.line,
                    column: diagnostic.location.column,
                })),
                minimumCliVersion: current.diagnostics.find((item) => item.minimumCliVersion !== undefined)
                    ?.minimumCliVersion,
            };
        }
        try {
            current = (current as { readonly cause?: unknown }).cause;
        } catch {
            return undefined;
        }
    }
    return undefined;
}

export interface CliFailureCause {
    readonly code: string;
    readonly message: string;
}

const MAXIMUM_CAUSES = 4;
const MAXIMUM_CAUSE_MESSAGE = 300;
const CAUSE_CODE = /^[A-Za-z][A-Za-z0-9_-]{2,127}$/u;
/** An absolute POSIX or Windows path anywhere in a message. */
const ABSOLUTE_PATH = /(?:^|[\s'"(=:])(?:\/[^\s/]|[A-Za-z]:[\\/]|\\\\)/u;

/**
 * The coded errors below a failed command's error, outermost first. A command reports one code for many situations
 * ("the manifest is unavailable" for a missing file, a wrong file mode, a symbolic link); the error below it says
 * which one it was. Only errors that carry a code are listed, so an arbitrary thrown value is never printed, and a
 * message that holds an absolute path is left out: command output names files relative to the project, never where
 * the project is on this computer.
 */
export function causesBelow(error: unknown): ReadonlyArray<CliFailureCause> {
    const causes: CliFailureCause[] = [];
    const seen = new Set<unknown>([error]);
    let current: unknown = error;
    for (let depth = 0; depth < MAXIMUM_CAUSE_DEPTH && causes.length < MAXIMUM_CAUSES; depth += 1) {
        try {
            current = (current as { readonly cause?: unknown } | null | undefined)?.cause;
            if (current === null || typeof current !== 'object' || seen.has(current)) {
                break;
            }
            seen.add(current);
            if (current instanceof ManifestParseError) {
                // Its diagnostics are listed line by line instead.
                break;
            }
            const { code, message } = current as { readonly code?: unknown; readonly message?: unknown };
            if (typeof code === 'string' && CAUSE_CODE.test(code) && typeof message === 'string') {
                const last = causes.at(-1);
                if (last === undefined || last.code !== code || last.message !== message) {
                    causes.push({
                        code,
                        message: ABSOLUTE_PATH.test(message) ? '' : message.slice(0, MAXIMUM_CAUSE_MESSAGE),
                    });
                }
            }
        } catch {
            break;
        }
    }
    return causes;
}

function diagnosticLine(diagnostic: CliErrorDiagnostic): string {
    const location =
        diagnostic.file === undefined || diagnostic.file === null
            ? ''
            : `${terminalText(diagnostic.file)}${diagnostic.line === undefined || diagnostic.line === null ? '' : `:${String(diagnostic.line)}:${String(diagnostic.column ?? 1)}`} `;
    return `- ${location}[${terminalText(diagnostic.code)}] ${terminalText(diagnostic.message)}`;
}

function minimumCliVersionIn(message: string): string | undefined {
    return /^This manifest needs Erden CLI (\S+) or newer/u.exec(message)?.[1];
}

/**
 * Writes a failed command to standard error. Without `--json`: the command's own lines, any manifest diagnostics
 * they left out, then the cause, the fix as commands, and the advisory page. With `--json`: one `erden.error/v1` line
 * and nothing else, so standard output stays empty or exactly the command's result document.
 */
export function writeCliFailure(stderr: CliRecoverySink, failure: CliFailure): void {
    const hidden =
        failure.diagnostics === undefined || failure.diagnostics.length === 0
            ? manifestDiagnosticsBelow(failure.cause)
            : undefined;
    const diagnostics = [...(failure.diagnostics ?? []), ...(hidden?.diagnostics ?? [])];
    const minimumCliVersion =
        hidden?.minimumCliVersion ??
        diagnostics
            .filter((diagnostic) => diagnostic.code === 'cli-too-old')
            .map((diagnostic) => minimumCliVersionIn(diagnostic.message))
            .find((version) => version !== undefined);
    const version = failure.cliVersion === undefined ? {} : { cliVersion: failure.cliVersion };
    const context = { ...version, ...(minimumCliVersion === undefined ? {} : { minimumCliVersion }) };
    const causes = causesBelow(failure.cause);
    const relatedCodes: string[] = [];
    for (const code of [
        ...(failure.relatedCodes ?? []),
        ...diagnostics.map((diagnostic) => diagnostic.code),
        ...causes.map((cause) => cause.code).reverse(),
    ]) {
        if (code !== failure.code && hasErrorRecovery(code) && !relatedCodes.includes(code)) {
            relatedCodes.push(code);
        }
    }
    const related: ReadonlyArray<ErrorRecovery> = relatedCodes
        .slice(0, MAXIMUM_RELATED)
        .map((code) => errorRecovery(code, code === 'cli-too-old' ? context : version));
    const recovery = errorRecovery(failure.code, context);
    if (failure.json) {
        stderr.write(
            encodeCliErrorDocument({
                schema: 'erden.error/v1',
                command: failure.command,
                code: failure.code,
                message: failure.message,
                exitCode: failure.exitCode,
                ...version,
                ...(failure.stage === undefined ? {} : { stage: failure.stage }),
                diagnostics,
                ...(causes.length === 0 ? {} : { causes }),
                recovery,
                ...(related.length === 0 ? {} : { related }),
            }),
        );
        return;
    }
    // The command's own lines go out first and alone, exactly as they always have; what follows them is new.
    if (failure.rendered !== '') {
        stderr.write(failure.rendered);
    }
    const lines: string[] = [];
    if (hidden !== undefined) {
        lines.push(`${hidden.diagnostics.map(diagnosticLine).join('\n')}\n`);
    }
    for (const cause of causes) {
        lines.push(
            `Caused by: [${terminalText(cause.code)}]${cause.message === '' ? '' : ` ${terminalText(cause.message)}`}\n`,
        );
    }
    if (related.length === 0) {
        lines.push(renderErrorRecovery(recovery));
    } else {
        for (const item of related) {
            lines.push(`\n[${terminalText(item.code)}]\n${renderErrorRecovery(item)}`);
        }
        lines.push(`\n[${terminalText(failure.code)}]\nDocs: ${recovery.docs}\n`);
    }
    stderr.write(lines.join(''));
}

/** Every failure code a check report that did not pass names: each stage's codes, then the reasoner's errors. */
export function checkReportFailureCodes(report: CheckProjectReport): ReadonlyArray<string> {
    const codes: string[] = [];
    function add(code: string): void {
        if (!codes.includes(code)) {
            codes.push(code);
        }
    }
    for (const diagnostic of report.reasoning.diagnostics) {
        if (diagnostic.severity === 'error') {
            add(diagnostic.code);
        }
    }
    for (const stage of Object.values(report.stages)) {
        for (const code of stage.failureCodes) {
            add(code);
        }
    }
    return codes;
}
