import { Result, Schema } from 'effect';

export const LINT_REPORT_VERSION = 'erden.lint-report/v1' as const;
/** How many findings of one rule a report lists; the rule's `findingCount` still counts them all. */
export const LINT_FINDINGS_PER_RULE = 200;

const NonNegativeInteger = Schema.Number.check(Schema.isInt(), Schema.isGreaterThanOrEqualTo(0));
const PositiveInteger = Schema.Number.check(Schema.isInt(), Schema.isGreaterThanOrEqualTo(1));
const Severity = Schema.Literals(['error', 'warn', 'off']);

const Finding = Schema.Struct({
    rule: Schema.NonEmptyString,
    severity: Schema.Literals(['error', 'warn']),
    message: Schema.NonEmptyString,
    /** The portable path of the file, relative to the project root; null for a finding about the project as a whole. */
    file: Schema.NullOr(Schema.NonEmptyString),
    line: Schema.NullOr(PositiveInteger),
    column: Schema.NullOr(PositiveInteger),
    hint: Schema.NonEmptyString,
    data: Schema.optionalKey(Schema.Record(Schema.String, Schema.String)),
});

export const LintReportSchema = Schema.Struct({
    schema: Schema.Literal(LINT_REPORT_VERSION),
    project: Schema.Struct({
        canonicalIri: Schema.NonEmptyString,
        alias: Schema.NonEmptyString,
        manifest: Schema.NonEmptyString,
        releaseVersion: Schema.NullOr(Schema.NonEmptyString),
    }),
    /** Sorted by file, line, column, rule and message; findings without a file come last. */
    findings: Schema.Array(Finding),
    /** Every rule of this release, in its listing order, with the severity it ran at. */
    rules: Schema.Array(
        Schema.Struct({
            name: Schema.NonEmptyString,
            severity: Severity,
            defaultSeverity: Severity,
            fix: Schema.Literals(['manifest', 'source', 'file']),
            summary: Schema.NonEmptyString,
            findingCount: NonNegativeInteger,
        }),
    ),
    /**
     * Every exception the manifest grants a rule, with its reason: today the `lint.allowedImports` of
     * `erden/import-without-dependency`. `used` is false when no source has the import any more.
     */
    allowed: Schema.Array(
        Schema.Struct({
            rule: Schema.NonEmptyString,
            subject: Schema.NonEmptyString,
            reason: Schema.NonEmptyString,
            used: Schema.Boolean,
        }),
    ),
    /** Rules that did not run because what they read was unavailable, and why. */
    skipped: Schema.Array(Schema.Struct({ rule: Schema.NonEmptyString, reason: Schema.NonEmptyString })),
    summary: Schema.Struct({ errors: NonNegativeInteger, warnings: NonNegativeInteger }),
    outcome: Schema.Literals(['passed', 'failed']),
});

export type LintReport = typeof LintReportSchema.Type;
export type LintReportFinding = LintReport['findings'][number];

function deepFreeze<A>(value: A): A {
    if (value !== null && typeof value === 'object' && !Object.isFrozen(value)) {
        for (const child of Object.values(value)) {
            deepFreeze(child);
        }
        Object.freeze(value);
    }
    return value;
}

export function decodeLintReport(input: unknown): LintReport {
    const result = Schema.decodeUnknownResult(LintReportSchema, {
        errors: 'all',
        onExcessProperty: 'error',
        reportInput: false,
    })(input);
    if (Result.isFailure(result)) {
        throw new TypeError(`Invalid ${LINT_REPORT_VERSION} document`, { cause: result.failure });
    }
    const report = result.success;
    const errors = report.rules
        .filter((rule) => rule.severity === 'error')
        .reduce((total, rule) => total + rule.findingCount, 0);
    const warnings = report.rules
        .filter((rule) => rule.severity === 'warn')
        .reduce((total, rule) => total + rule.findingCount, 0);
    if (report.summary.errors !== errors || report.summary.warnings !== warnings) {
        throw new TypeError('Lint summary contradicts its rule counts');
    }
    if (report.outcome !== (errors === 0 ? 'passed' : 'failed')) {
        throw new TypeError('Lint outcome contradicts its error count');
    }
    return deepFreeze(report);
}

function sortedKeys(value: unknown): unknown {
    if (Array.isArray(value)) {
        return (value as ReadonlyArray<unknown>).map(sortedKeys);
    }
    if (value !== null && typeof value === 'object') {
        const record = value as Record<string, unknown>;
        return Object.fromEntries(
            Object.keys(record)
                .sort((left, right) => (left < right ? -1 : left > right ? 1 : 0))
                .map((key) => [key, sortedKeys(record[key])]),
        );
    }
    return value;
}

/** Canonical JSON: sorted keys and one trailing line feed, like the other Erden reports. */
export function encodeLintReport(report: LintReport): string {
    return `${JSON.stringify(sortedKeys(decodeLintReport(report)))}\n`;
}
