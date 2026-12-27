import { readFileSync } from 'node:fs';
import { join } from 'node:path';

// native-cli/src/generated/check_text.rs: what the text report of `erden check` (src/commands/check/text.rs) takes
// from the TypeScript CLI: the code a refused SHACL stage carries, and render cases, reports with the text
// `renderCheckProjectReport` prints for them and what `writeCliFailure` writes for a check that did not pass, which the
// front's tests render and compare. The recovery text itself is the recovery area's.

/**
 * A report as the native gate writes it, with only the fields the text rendering reads, for the render cases below:
 * a pass with every stage empty.
 */
function baseReport() {
    return {
        manifest: {
            file: 'erden.config.json',
            canonicalIri: 'https://example.invalid/sample',
            alias: '@example/sample',
        },
        reasoning: {
            outcome: 'decided',
            consistency: 'consistent',
            tool: { name: 'erden-reasoner', version: '0.1.0' },
            diagnostics: [],
            unsatisfiableClasses: [],
            completeness: { checkedAt: 'qualification' },
        },
        stages: {
            sources: { status: 'passed', failureCodes: [] },
            reasoning: { status: 'passed', failureCodes: [] },
            core: {
                status: 'passed',
                failureCodes: [],
                borrowedTerms: { missing: [] },
                propertyDomainRange: { findings: [] },
            },
            shacl: {
                status: 'passed',
                failureCodes: [],
                details: { conforms: true, counts: { violation: 0 }, findings: [], selfTest: [] },
            },
            competencyQuestions: { status: 'passed', failureCodes: [], details: { questions: [] } },
            citations: { status: 'passed', failureCodes: [], details: { citations: [] } },
        },
        warnings: [],
        outcome: 'passed',
    };
}

/** Text that `terminalText` escapes: a backslash, controls, a bidirectional override and a line separator. */
const AWKWARD = 'a\\b\tc\nd\re\u0007f\u009bg‮h i؜j⁦k';

/** Makes `report` fail its SHACL stage. */
function shaclFailed(report, violation = 0) {
    report.outcome = 'failed';
    report.stages.shacl.status = 'failed';
    report.stages.shacl.failureCodes = ['shacl-conformance'];
    report.stages.shacl.details.conforms = false;
    report.stages.shacl.details.counts.violation = violation;
}

/**
 * The render cases: a name, an edit of the base report (given the contracts package), and `handoff` for what the
 * native gate never writes, which the front leaves to the Node.js CLI.
 */
const RENDER_CASES = [
    ['pass', () => {}],
    [
        'no completeness, no consistency, no SHACL details',
        (report) => {
            delete report.reasoning.completeness;
            report.reasoning.consistency = null;
            report.stages.shacl.details = null;
        },
    ],
    [
        'escaped identity',
        (report) => {
            report.manifest.alias = `@example/${AWKWARD}`;
            report.manifest.canonicalIri = `https://example.invalid/${AWKWARD}`;
            report.reasoning.tool.version = AWKWARD;
        },
    ],
    [
        'core failures',
        (report) => {
            report.outcome = 'failed';
            report.stages.core.status = 'failed';
            report.stages.core.failureCodes = ['borrowed-terms', 'property-domain-range'];
            report.stages.core.borrowedTerms.missing = ['https://example.org/a', `https://example.org/${AWKWARD}`];
            report.stages.core.propertyDomainRange.findings = [
                { property: 'https://example.invalid/sample#p', missing: 'domain' },
                { property: `https://example.invalid/sample#${AWKWARD}`, missing: 'range' },
            ];
        },
    ],
    [
        'core without details',
        (report) => {
            delete report.stages.core.borrowedTerms;
            report.stages.core.propertyDomainRange = null;
        },
    ],
    [
        'SHACL violations',
        (report) => {
            shaclFailed(report, 2);
            report.stages.shacl.details.findings = [
                { severity: 'Violation', message: 'Less than 1 values', focus: 'https://example.invalid/sample#x' },
                { severity: 'Warning', message: 'not shown', focus: null },
                { severity: 'Violation', message: AWKWARD, focus: null },
            ];
            report.stages.shacl.details.selfTest = [
                { shape: 'https://example.invalid/s#A', fired: true, reason: null },
            ];
        },
    ],
    [
        'SHACL one violation, one self-test did not fire',
        (report) => {
            shaclFailed(report, 1);
            report.stages.shacl.details.findings = [{ severity: 'Violation', message: 'm', focus: 'f' }];
            report.stages.shacl.details.selfTest = [
                { shape: 'https://example.invalid/s#A', fired: true, reason: null },
                { shape: `https://example.invalid/s#${AWKWARD}`, fired: false, reason: 'no fixture' },
            ];
        },
    ],
    [
        'SHACL self-tests did not fire, no violation',
        (report) => {
            shaclFailed(report);
            report.stages.shacl.details.selfTest = [
                { shape: 'https://example.invalid/s#A', fired: false, reason: null },
                { shape: 'https://example.invalid/s#B', fired: false, reason: AWKWARD },
                { shape: 'https://example.invalid/s#C', fired: true, reason: null },
            ];
        },
    ],
    ['SHACL not conforming without a cause', (report) => shaclFailed(report)],
    [
        'refused stage word',
        (report, contracts) => {
            report.stages.sources.status = 'failed';
            report.stages.sources.failureCodes = ['other', contracts.SHACL_UNSUPPORTED_CONSTRUCT_CODE, AWKWARD];
        },
    ],
    [
        'competency questions',
        (report) => {
            report.outcome = 'failed';
            report.stages.competencyQuestions.status = 'failed';
            report.stages.competencyQuestions.failureCodes = ['competency-question-conformance'];
            report.stages.competencyQuestions.details.questions = [
                { id: 'root:competency-questions:0000', blocking: true, reason: '0 rows, expected == 1' },
                { id: 'root:competency-questions:0001', blocking: false, reason: 'not shown' },
                { id: AWKWARD, blocking: true, reason: AWKWARD },
            ];
        },
    ],
    [
        'every failure at once',
        (report) => {
            shaclFailed(report, 3);
            report.stages.core.status = 'failed';
            report.stages.core.failureCodes = ['borrowed-terms'];
            report.stages.core.borrowedTerms.missing = ['https://example.org/a'];
            report.stages.shacl.details.findings = [{ severity: 'Violation', message: 'm', focus: 'f' }];
            report.stages.shacl.details.selfTest = [{ shape: 'A', fired: false, reason: null }];
            report.stages.competencyQuestions.status = 'failed';
            report.stages.competencyQuestions.failureCodes = ['competency-question-conformance', 'no-such-code'];
            report.stages.competencyQuestions.details.questions = [{ id: 'q', blocking: true, reason: 'r' }];
            report.stages.citations.details.citations = [{ observation: 'o', blocking: false, status: 'ok' }];
        },
    ],
    [
        'more related codes than are listed',
        (report) => {
            report.outcome = 'failed';
            report.stages.core.status = 'failed';
            report.stages.core.failureCodes = [
                'borrowed-terms',
                'CHECK_FAILED',
                'shacl-conformance',
                'competency-question-conformance',
                'CLI_USAGE',
                'borrowed-terms',
                'CHECK_MANIFEST_INVALID',
                'CHECK_OPERATION_FAILED',
                'CLI_OPERATIONAL_FAILURE',
                'unknown-field',
            ];
        },
    ],
    [
        'warnings',
        (report) =>
            report.warnings.push(
                {
                    stage: 'citations',
                    code: 'no-commit-cited',
                    message: 'o could not be fully checked: no-commit-cited',
                },
                { stage: 'sources', code: AWKWARD, message: AWKWARD },
            ),
    ],
    [
        'reasoning failed',
        (report) => {
            report.stages.reasoning.status = 'failed';
            report.stages.reasoning.failureCodes = ['wall-time-budget'];
        },
        'handoff',
    ],
    [
        'reasoning diagnostics',
        (report) => report.reasoning.diagnostics.push({ severity: 'warning', code: 'c', message: 'm', axiomIds: [] }),
        'handoff',
    ],
    ['unsatisfiable classes', (report) => report.reasoning.unsatisfiableClasses.push({ classIri: 'c' }), 'handoff'],
    ['unreasoned', (report) => (report.unreasoned = null), 'handoff'],
    ['advisory questions', (report) => (report.advisoryCompetencyQuestions = null), 'handoff'],
    ['SHACL unsupported', (report) => (report.stages.shacl.details.unsupported = []), 'handoff'],
    [
        'blocking citations',
        (report) => {
            report.outcome = 'failed';
            report.stages.citations.status = 'failed';
            report.stages.citations.failureCodes = ['citation-conformance'];
            report.stages.citations.details.citations.push(
                { observation: 'o', blocking: true, status: 'missing-file', metadataDiagnostics: [] },
                { observation: 'p', blocking: false, status: 'not-in-git', metadataDiagnostics: [] },
                {
                    observation: AWKWARD,
                    blocking: true,
                    status: 'ambiguous-metadata',
                    metadataDiagnostics: [{ predicate: AWKWARD, values: ['a', AWKWARD] }],
                },
            );
            report.warnings.push({ stage: 'citations', code: 'not-in-git', message: 'p could not be fully checked' });
        },
    ],
    ['outcome not text', (report) => (report.outcome = 1), 'handoff'],
    ['count not an integer', (report) => shaclFailed(report, 1.5), 'handoff'],
    [
        'finding without focus',
        (report) => report.stages.shacl.details.findings.push({ severity: 'Violation', message: 'm' }),
        'handoff',
    ],
];

/** JSON with every character outside printable ASCII escaped: a bidirectional control in Rust source is an error. */
function asciiJson(value) {
    return JSON.stringify(value).replace(
        /[^\x20-\x7e]/gu,
        (character) => `\\u${character.charCodeAt(0).toString(16).padStart(4, '0')}`,
    );
}

export async function render({ repository, load, rustRaw, HEADER, CLI_VERSION_PLACEHOLDER }) {
    const contracts = await load('packages/contracts/dist/index.js');
    const project = await load('packages/project/dist/index.js');
    const recovery = await load('apps/cli/dist/recovery.js');
    function option(value) {
        return value === null ? 'None' : `Some(${rustRaw(value)})`;
    }
    // The whole report the native gate writes for examples/erden-demo (check_report/erden-demo.json), as it is.
    const demo = JSON.parse(
        readFileSync(join(repository, 'scripts/native-cli-generated/check_report/erden-demo.json'), 'utf8'),
    );
    const all = [
        ...RENDER_CASES.map(([name, edit, handoff]) => [
            name,
            () => {
                const report = baseReport();
                edit(report, contracts);
                return report;
            },
            handoff,
        ]),
        ['erden-demo, the whole report', () => structuredClone(demo)],
    ];
    const cases = all
        .map(([name, make, handoff]) => {
            const report = make();
            let stdout = null;
            let stderr = null;
            if (handoff === undefined) {
                stdout = project.renderCheckProjectReport(report);
                if (report.outcome !== 'passed') {
                    // What `fail` in apps/cli/src/main.ts passes for a check that did not pass.
                    stderr = '';
                    recovery.writeCliFailure(
                        { write: (chunk) => (stderr += chunk) },
                        {
                            command: 'check',
                            json: false,
                            code: 'CHECK_FAILED',
                            message: 'The check ran and the project did not pass it',
                            exitCode: 1,
                            cliVersion: CLI_VERSION_PLACEHOLDER,
                            rendered: '',
                            relatedCodes: recovery.checkReportFailureCodes(report),
                        },
                    );
                }
            }
            return `    RenderCase {
        name: ${rustRaw(name)},
        report: ${rustRaw(asciiJson(report))},
        stdout: ${option(stdout)},
        stderr: ${option(stderr)},
    },`;
        })
        .join('\n');
    return {
        'native-cli/src/generated/check_text.rs': `${HEADER}
//! What the text report of \`erden check\` takes from the TypeScript CLI (src/commands/check/text.rs).

/// \`SHACL_UNSUPPORTED_CONSTRUCT_CODE\` of packages/contracts/src/check/report.ts: a stage that carries it reads
/// \`refused\`.
pub const SHACL_UNSUPPORTED_CONSTRUCT_CODE: &str = ${rustRaw(contracts.SHACL_UNSUPPORTED_CONSTRUCT_CODE)};

/// A report with the text \`renderCheckProjectReport\` prints for it and, for a failed check, what \`writeCliFailure\`
/// writes (with the version placeholder of the recovery area); None where the front leaves the report to the Node.js
/// CLI.
pub struct RenderCase {
    pub name: &'static str,
    pub report: &'static str,
    pub stdout: Option<&'static str>,
    pub stderr: Option<&'static str>,
}

pub static RENDER_CASES: &[RenderCase] = &[
${cases}
];
`,
    };
}
