import { collectFacts, compareText, comparisonIri } from './facts.js';
import type { LintInput, LintRule, LintSeverity } from './model.js';
import { decodeLintReport, LINT_FINDINGS_PER_RULE, LINT_REPORT_VERSION, type LintReport } from './report.js';
import { LINT_RULES } from './rules/index.js';

type Finding = LintReport['findings'][number];

function compareNullable(left: number | null, right: number | null): number {
    return (left ?? Number.MAX_SAFE_INTEGER) - (right ?? Number.MAX_SAFE_INTEGER);
}

function compareFindings(left: Finding, right: Finding): number {
    if ((left.file === null) !== (right.file === null)) {
        return left.file === null ? 1 : -1;
    }
    return (
        compareText(left.file ?? '', right.file ?? '') ||
        compareNullable(left.line, right.line) ||
        compareNullable(left.column, right.column) ||
        compareText(left.rule, right.rule) ||
        compareText(left.message, right.message)
    );
}

/** The severity a rule runs at: the manifest's override when it has one, else the rule's default. */
export function lintRuleSeverity(input: LintInput, rule: LintRule): LintSeverity {
    const overrides = input.manifest.lint?.rules ?? {};
    return Object.hasOwn(overrides, rule.meta.name)
        ? (overrides[rule.meta.name] as LintSeverity)
        : rule.meta.defaultSeverity;
}

/**
 * Runs every rule that is not off over one captured project. A pure function of its input: the same project gives
 * the same report bytes wherever it runs, so `erden lint` predicts what a registry decides at publication.
 */
export function lintProjectInput(input: LintInput, rules: ReadonlyArray<LintRule> = LINT_RULES): LintReport {
    const facts = collectFacts(input, new Set(rules.map((rule) => rule.meta.name)));
    const findings: Finding[] = [];
    const skipped: Array<{ rule: string; reason: string }> = [];
    const summaries = rules.map((rule) => {
        const severity = lintRuleSeverity(input, rule);
        let findingCount = 0;
        if (severity !== 'off') {
            if (rule.meta.needsDependencies && input.dependencies === null) {
                skipped.push({
                    rule: rule.meta.name,
                    reason: input.dependenciesUnavailableReason ?? 'The dependency closure is not available',
                });
            } else {
                const found = rule.check(input, facts);
                findingCount = found.length;
                for (const finding of found.slice(0, LINT_FINDINGS_PER_RULE)) {
                    findings.push({
                        rule: rule.meta.name,
                        severity,
                        message: finding.message,
                        file: finding.file,
                        line: finding.line,
                        column: finding.column,
                        hint: finding.hint,
                        ...(finding.data === undefined ? {} : { data: finding.data }),
                    });
                }
            }
        }
        return {
            name: rule.meta.name,
            severity,
            defaultSeverity: rule.meta.defaultSeverity,
            fix: rule.meta.fix,
            summary: rule.meta.summary,
            findingCount,
        };
    });
    const errors = summaries
        .filter((rule) => rule.severity === 'error')
        .reduce((total, rule) => total + rule.findingCount, 0);
    const warnings = summaries
        .filter((rule) => rule.severity === 'warn')
        .reduce((total, rule) => total + rule.findingCount, 0);
    return decodeLintReport({
        schema: LINT_REPORT_VERSION,
        project: {
            canonicalIri: input.manifest.canonicalIri,
            alias: input.manifest.alias,
            manifest: input.manifestFile,
            releaseVersion: input.releaseVersion,
        },
        findings: findings.sort(compareFindings),
        allowed: Object.entries(input.manifest.lint?.allowedImports ?? {})
            .sort(([left], [right]) => compareText(left, right))
            .map(([iri, reason]) => ({
                rule: 'erden/import-without-dependency',
                subject: iri,
                reason,
                used: facts.imports.some((item) => comparisonIri(item.quad.object.value) === comparisonIri(iri)),
            })),
        rules: summaries,
        skipped,
        summary: { errors, warnings },
        outcome: errors === 0 ? 'passed' : 'failed',
    });
}
