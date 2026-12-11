import type { LintProjectError } from './errors.js';
import type { LintReport } from './report.js';

function terminalText(value: string): string {
    return value
        .replaceAll('\\', '\\\\')
        .replace(
            /[\u0000-\u001f\u007f-\u009f\u061c\u200e\u200f\u2028\u2029\u202a-\u202e\u2066-\u206f]/gu,
            (character) => `\\u${character.charCodeAt(0).toString(16).padStart(4, '0')}`,
        );
}

function plural(count: number, noun: string): string {
    return `${String(count)} ${noun}${count === 1 ? '' : 's'}`;
}

function place(finding: LintReport['findings'][number]): string {
    if (finding.file === null) {
        return '';
    }
    const line = finding.line === null ? '' : `:${String(finding.line)}`;
    const column = finding.line === null || finding.column === null ? '' : `:${String(finding.column)}`;
    return ` ${terminalText(finding.file)}${line}${column}`;
}

export function renderLintReport(report: LintReport): string {
    const lines = [
        `Erden lint: ${report.outcome.toUpperCase()} (${plural(report.summary.errors, 'error')}, ${plural(report.summary.warnings, 'warning')})`,
    ];
    for (const finding of report.findings) {
        lines.push(
            '',
            `${finding.severity === 'error' ? 'error' : 'warning'}[${terminalText(finding.rule)}]${place(finding)}`,
            `  ${terminalText(finding.message)}`,
            `  fix: ${terminalText(finding.hint)}`,
        );
    }
    const listed = new Map<string, number>();
    for (const finding of report.findings) {
        listed.set(finding.rule, (listed.get(finding.rule) ?? 0) + 1);
    }
    const unlisted = report.rules.filter((rule) => rule.findingCount > (listed.get(rule.name) ?? 0));
    if (unlisted.length > 0 || report.skipped.length > 0 || report.allowed.length > 0) {
        lines.push('');
    }
    for (const allowed of report.allowed) {
        lines.push(
            `allowed[${terminalText(allowed.rule)}] <${terminalText(allowed.subject)}>: ${terminalText(allowed.reason)}${allowed.used ? '' : ' (no source imports it any more; remove the entry)'}`,
        );
    }
    for (const rule of unlisted) {
        lines.push(
            `${terminalText(rule.name)}: ${String(rule.findingCount - (listed.get(rule.name) ?? 0))} more findings are not listed`,
        );
    }
    for (const skipped of report.skipped) {
        lines.push(`skipped[${terminalText(skipped.rule)}] ${terminalText(skipped.reason)}`);
    }
    lines.push('');
    return lines.join('\n');
}

export function renderLintError(error: LintProjectError): string {
    return [
        `Erden lint could not complete [${error.code}]: ${terminalText(error.message)}`,
        ...error.details.map((detail) => `  ${terminalText(detail)}`),
        '',
    ].join('\n');
}
