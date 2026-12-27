// The verdict cases of the check_report area (../check_report.mjs): base reports `decodeCheckProjectReport` accepts,
// and edits of them, valid and not, each run through the TypeScript decoder for its verdict. The bases cover every
// part of the report a semantic check reads; the edits reach each check, the structural ones and every `throw` of the
// semantic assertions in packages/contracts/src/check/report.ts.

const PASS_IRI = 'https://example.invalid/erden/latency-gate/pass';
const ROOT_OWNER = { role: 'root', canonicalIri: PASS_IRI, ownedIriPrefixes: [`${PASS_IRI}#`] };
const DEPENDENCY_OWNER = {
    role: 'dependency',
    canonicalIri: 'https://example.invalid/dependency',
    ownedIriPrefixes: ['https://example.invalid/dependency#'],
};
const DIGEST = `sha256:${'a'.repeat(64)}`;

function digest(character) {
    return `sha256:${character.repeat(64)}`;
}

/** Makes `report` a reasoning failure: `refused` with a diagnostic, every downstream stage not run. */
function refuse(report, reason = 'unsupported-construct') {
    report.reasoning.outcome = 'refused';
    report.reasoning.negativeOutcome = { outcome: 'refused', reason };
    report.reasoning.consistency = null;
    delete report.reasoning.completeness;
    report.reasoning.diagnostics = [
        {
            severity: 'error',
            code: 'unsupported-construct',
            message: 'the reasoner does not support this construct',
            axiomIds: ['axiom:1'],
            locations: [{ file: 'ontology.ttl', line: 3, column: 1 }],
        },
    ];
    report.reasoning.inferred = [];
    report.reasoning.inferredStatementCount = 0;
    report.reasoning.materializedStatementCount = 0;
    report.stages.reasoning = { status: 'failed', failureCodes: [reason] };
    for (const name of ['core', 'shacl', 'competencyQuestions', 'citations']) {
        report.stages[name].status = 'not-run';
        report.stages[name].failureCodes = [];
    }
    report.stages.core.borrowedTerms = null;
    report.stages.core.propertyDomainRange = null;
    report.stages.shacl.details = null;
    report.stages.competencyQuestions.details = null;
    report.stages.citations.details = null;
    report.warnings = [];
    report.outcome = 'failed';
}

function question(id, file, fields = {}) {
    return {
        id,
        owner: ROOT_OWNER,
        file,
        execution: 'executed',
        rows: 1,
        ok: true,
        expectedToFail: false,
        closes: null,
        blocking: false,
        reason: '1 rows, expected == 1',
        metadataDiagnostics: [],
        regime: 'asserted',
        ...fields,
    };
}

function citation(observation, fields = {}) {
    return {
        observation,
        label: null,
        commit: 'abc123',
        repository: null,
        root: 'src',
        affectedFacts: [],
        metadataDiagnostics: [],
        files: [{ path: 'src/a.ts', exists: true, gitState: 'unchanged' }],
        status: 'unchanged',
        blocking: false,
        warning: false,
        ...fields,
    };
}

/** Puts `report`'s warnings in the order and form the decoder projects them. */
function projectWarnings(report, contracts) {
    const rows = [
        ...report.reasoning.diagnostics
            .filter((item) => item.severity === 'warning')
            .map((item) => ({ stage: 'reasoning', code: item.code, message: item.message })),
        ...report.reasoning.unsatisfiableClasses.map((item) => ({
            stage: 'reasoning',
            code: 'unsatisfiable-class',
            message: `${item.classIri} is unsatisfiable`,
        })),
        ...(report.undeclaredAnnotationProperties ?? []).map((item) => ({
            stage: 'reasoning',
            code: contracts.UNDECLARED_ANNOTATION_PROPERTY_WARNING,
            message: contracts.undeclaredAnnotationPropertyWarning(item),
        })),
        ...(report.stages.shacl.details?.findings ?? [])
            .filter((item) => item.severity !== 'Violation')
            .map((item) => ({
                stage: 'shacl',
                code:
                    item.severity === 'Warning'
                        ? 'shacl-warning'
                        : item.severity === 'Info'
                          ? 'shacl-info'
                          : 'shacl-non-violation',
                message: `[${item.severity}] ${item.message}${item.focus === null ? '' : ` (focus: ${item.focus})`}`,
            })),
        ...(report.stages.citations.details?.citations ?? [])
            .filter((item) => item.warning)
            .map((item) => ({
                stage: 'citations',
                code: item.status,
                message: `${item.observation} has citation status ${item.status}`,
            })),
        ...(report.stages.citations.details?.citations ?? [])
            .filter((item) =>
                ['no-source-root', 'git-unavailable', 'not-in-git', 'no-commit-cited'].includes(item.status),
            )
            .map((item) => ({
                stage: 'citations',
                code: item.status,
                message: `${item.observation} could not be fully checked: ${item.status}`,
            })),
    ];
    function key(item) {
        return `${item.stage}\u0000${item.code}\u0000${item.message}`;
    }
    report.warnings = [...new Map(rows.map((item) => [key(item), item])).entries()]
        .sort(([left], [right]) => (left < right ? -1 : left > right ? 1 : 0))
        .map(([, item]) => item);
}

/** The base reports, by name: each must decode. */
export const BASES = [
    ['pass', ({ golden }) => golden('pass.stdout.json')],
    ['fail', ({ golden }) => golden('fail.stdout.json')],
    [
        'refused',
        ({ golden }) => {
            const report = golden('pass.stdout.json');
            refuse(report);
            return report;
        },
    ],
    [
        'advisory',
        ({ golden }) => {
            const report = golden('pass.stdout.json');
            refuse(report);
            report.advisoryCompetencyQuestions = {
                regime: 'asserted',
                entailmentUnavailable: 'unsupported-construct',
                conforms: true,
                executed: 1,
                dormant: 0,
                questions: [question('root:competency-questions:0000', 'question.rq')],
            };
            return report;
        },
    ],
    [
        'inconsistent',
        ({ golden }) => {
            const report = golden('pass.stdout.json');
            refuse(report);
            report.reasoning.outcome = 'decided';
            report.reasoning.negativeOutcome = null;
            report.reasoning.consistency = 'inconsistent';
            report.reasoning.diagnostics = [];
            report.stages.reasoning.failureCodes = ['global-inconsistency'];
            return report;
        },
    ],
    [
        'shacl-unsupported',
        ({ golden }) => {
            const report = golden('pass.stdout.json');
            const shacl = report.stages.shacl;
            shacl.status = 'failed';
            shacl.failureCodes = ['shacl-unsupported-construct'];
            delete shacl.details.engine;
            shacl.details.conforms = false;
            shacl.details.shapes = [];
            shacl.details.selfTest = [];
            shacl.details.unsupported = [
                {
                    kind: 'owl-imports',
                    shape: null,
                    construct: 'http://www.w3.org/2002/07/owl#imports',
                    message: 'owl:imports is not supported',
                    sourceId: 'root:shapes:0000',
                    file: 'shapes.ttl',
                    location: { file: 'shapes.ttl', line: 2, column: 1 },
                },
                {
                    kind: 'sparql-constraint',
                    shape: `${PASS_IRI}#FunctionShape`,
                    construct: 'http://www.w3.org/ns/shacl#sparql',
                    message: 'SPARQL constraints are not supported',
                    sourceId: 'root:shapes:0000',
                    file: 'shapes.ttl',
                    location: { file: 'shapes.ttl', line: 9, column: 5 },
                },
            ];
            report.outcome = 'failed';
            return report;
        },
    ],
    [
        'warnings',
        ({ golden, contracts }) => {
            const report = golden('pass.stdout.json');
            report.manifest.outsideProfile = 'report';
            report.reasoning.diagnostics = [
                {
                    severity: 'warning',
                    code: 'ignored-annotation',
                    message: 'an annotation was ignored',
                    axiomIds: ['axiom:1', 'axiom:2'],
                    locations: [
                        { file: 'ontology.ttl', line: 4, column: 1 },
                        { file: 'ontology.ttl', line: 7, column: 3 },
                    ],
                },
            ];
            report.reasoning.unsatisfiableClasses = [
                {
                    classIri: `${PASS_IRI}#Nothing`,
                    premiseIds: ['axiom:3', 'axiom:4'],
                    contributingSourceIds: ['root:ontology:0000'],
                    contributingOwners: [ROOT_OWNER],
                    justificationDigest: digest('b'),
                },
            ];
            report.reasoning.lemmas = [
                {
                    id: 'lemma:1',
                    rule: 'exists-intro',
                    premiseIds: ['axiom:1'],
                    conclusion: {
                        kind: 'SubClassOf',
                        subClass: { kind: 'NamedClass', iri: `${PASS_IRI}#Function` },
                        superClass: {
                            kind: 'ObjectIntersectionOf',
                            operands: [
                                { kind: 'NamedClass', iri: `${PASS_IRI}#Module` },
                                {
                                    kind: 'ObjectSomeValuesFrom',
                                    property: { kind: 'ObjectInverseOf', property: `${PASS_IRI}#declares` },
                                    filler: {
                                        kind: 'ObjectComplementOf',
                                        operand: { kind: 'CyclicClassExpression', expressionId: 'expr:1' },
                                    },
                                },
                            ],
                        },
                    },
                    justificationDigest: digest('c'),
                },
                {
                    id: 'lemma:2',
                    rule: 'told',
                    premiseIds: [],
                    conclusion: {
                        kind: 'ClassAssertion',
                        individual: `${PASS_IRI}#login`,
                        classExpression: {
                            kind: 'ObjectMaxCardinality',
                            cardinality: 1,
                            property: `${PASS_IRI}#calls`,
                            filler: { kind: 'ObjectUnionOf', operands: [`${PASS_IRI}#A`, `${PASS_IRI}#B`] },
                        },
                    },
                    justificationDigest: digest('d'),
                },
            ];
            report.unreasoned = {
                rules: { id: 'erden-unreasoned-v1', digest: digest('e') },
                note: contracts.UNREASONED_NOTE,
                findingCount: 3,
                statementCount: 5,
                constructs: [
                    {
                        group: 'annotation',
                        construct: 'annotation-assertion',
                        findingCount: 1,
                        statementCount: 1,
                        examples: [
                            {
                                subject: `${PASS_IRI}#login`,
                                predicate: 'http://www.w3.org/2000/01/rdf-schema#seeAlso',
                                object: null,
                                datatype: 'http://www.w3.org/2001/XMLSchema#string',
                                statementCount: 1,
                                files: ['ontology.ttl'],
                                location: { file: 'ontology.ttl', line: 12, column: 1 },
                            },
                        ],
                    },
                    {
                        group: 'unreasoned',
                        construct: 'has-key',
                        findingCount: 2,
                        statementCount: 4,
                        owlConstructs: [
                            { name: 'HasKey', findingCount: 1 },
                            { name: 'ObjectHasValue', findingCount: 1 },
                        ],
                        examples: [
                            {
                                subject: `${PASS_IRI}#Function`,
                                predicate: 'http://www.w3.org/2002/07/owl#hasKey',
                                object: null,
                                statementCount: 2,
                                files: ['ontology.ttl'],
                                owlConstruct: 'HasKey',
                                description: 'HasKey( :Function () ( :functionName ) )',
                            },
                            {
                                subject: null,
                                predicate: 'http://www.w3.org/2002/07/owl#hasValue',
                                object: `${PASS_IRI}#login`,
                                statementCount: 2,
                                files: ['ontology.ttl'],
                            },
                        ],
                    },
                ],
                imports: [
                    {
                        ontology: PASS_IRI,
                        iri: 'https://example.invalid/imported',
                        status: 'unresolved',
                        files: ['ontology.ttl'],
                    },
                ],
            };
            report.undeclaredAnnotationProperties = [
                {
                    property: `${PASS_IRI}#note`,
                    statementCount: 2,
                    files: ['ontology.ttl'],
                    firstUse: { file: 'ontology.ttl', line: 20, column: 5 },
                },
                { property: `${PASS_IRI}#tag`, statementCount: 1, files: ['ontology.ttl'] },
            ];
            const details = report.stages.shacl.details;
            details.findings = [
                {
                    focus: null,
                    path: null,
                    severity: 'Info',
                    message: 'an informational result',
                    shape: `${PASS_IRI}#ModuleShape`,
                    shapeSourceIds: ['root:shapes:0000'],
                    shapeOwners: [ROOT_OWNER],
                },
                {
                    focus: `${PASS_IRI}#login`,
                    path: `${PASS_IRI}#functionName`,
                    severity: 'Warning',
                    message: 'a function should have a name',
                    shape: `${PASS_IRI}#FunctionShape`,
                    shapeSourceIds: ['root:shapes:0000'],
                    shapeOwners: [ROOT_OWNER],
                    value: '"login"',
                    component: 'http://www.w3.org/ns/shacl#MinCountConstraintComponent',
                    sourceShape: 'n3-1',
                    sourceConstraint: 'n3-2',
                },
            ];
            details.counts = { violation: 0, warning: 1, info: 1 };
            details.shapes[0].resultCount = 1;
            details.shapes[1].resultCount = 1;
            report.stages.citations.details = {
                conforms: true,
                warnings: 1,
                citations: [
                    citation('obs:changed', {
                        files: [{ path: 'src/a.ts', exists: true, gitState: 'changed-since' }],
                        status: 'changed-since',
                        warning: true,
                        affectedFacts: ['fact:1', 'fact:2'],
                    }),
                    citation('obs:no-root', {
                        commit: null,
                        root: '',
                        files: [{ path: 'src/b.ts', exists: null, gitState: null }],
                        status: 'no-source-root',
                    }),
                    citation('obs:unchanged'),
                ],
            };
            report.sources.citationRoots = [{ name: 'src', selector: 'src' }];
            projectWarnings(report, contracts);
            return report;
        },
    ],
    [
        'citations-failed',
        ({ golden, contracts }) => {
            const report = golden('pass.stdout.json');
            report.stages.citations = {
                status: 'failed',
                failureCodes: ['citation-conformance'],
                details: {
                    conforms: false,
                    warnings: 0,
                    citations: [
                        citation('obs:ambiguous', {
                            metadataDiagnostics: [
                                {
                                    predicate: 'https://example.invalid/vocab#commit',
                                    values: ['abc', 'def'],
                                },
                            ],
                            files: [{ path: 'src/a.ts', exists: null, gitState: null }],
                            status: 'ambiguous-metadata',
                            blocking: true,
                        }),
                        citation('obs:missing', {
                            files: [
                                { path: 'src/a.ts', exists: false, gitState: null },
                                { path: 'src/b.ts', exists: true, gitState: 'unchanged' },
                            ],
                            status: 'missing-source-path',
                            blocking: true,
                        }),
                        citation('obs:not-in-repo', {
                            files: [{ path: 'src/a.ts', exists: true, gitState: 'commit-not-in-repo' }],
                            status: 'commit-not-in-repo',
                            blocking: true,
                        }),
                    ],
                },
            };
            report.stages.competencyQuestions.details.questions = [
                question('root:competency-questions:0000', 'question.rq', {
                    rows: 0,
                    ok: false,
                    expectedToFail: true,
                    closes: 'issue 12',
                    reason: '0 rows, expected == 1',
                }),
            ];
            report.outcome = 'failed';
            projectWarnings(report, contracts);
            return report;
        },
    ],
    [
        'dependency-questions',
        ({ golden }) => {
            const report = golden('pass.stdout.json');
            report.sources.selectors.splice(1, 0, {
                id: 'root:competency-questions-selector:0001',
                kind: 'directory',
                selector: 'deps',
                stage: 'competency-questions',
            });
            report.sources.files.splice(1, 0, {
                contentDigest: DIGEST,
                file: 'z/dependency.rq',
                id: 'dep:competency-questions:0000',
                stage: 'competency-questions',
            });
            report.stages.sources.competencyQuestionFiles = 2;
            const details = report.stages.competencyQuestions.details;
            details.dormant = 1;
            details.questions.unshift({
                ...question('dep:competency-questions:0000', 'z/dependency.rq'),
                owner: DEPENDENCY_OWNER,
                execution: 'dormant-dependency',
                rows: null,
                ok: null,
                reason: 'a dependency question',
                regime: undefined,
            });
            delete details.questions[0].regime;
            return report;
        },
    ],
    // What the native gate writes for examples/erden-demo in this repository (a citation root, and a citation of a
    // file in git with no commit cited, so one warning): erden-demo.json beside this file.
    ['erden-demo', ({ demo }) => demo()],
];

/** Sets `value` at the dotted `path` of `report` (numbers index arrays). */
function at(report, path, value) {
    const keys = path.split('.');
    let target = report;
    for (const key of keys.slice(0, -1)) {
        target = target[key];
    }
    target[keys.at(-1)] = value;
}

/** Removes the member at the dotted `path`. */
function without(report, path) {
    const keys = path.split('.');
    let target = report;
    for (const key of keys.slice(0, -1)) {
        target = target[key];
    }
    delete target[keys.at(-1)];
}

/** A case that sets one value: [name, base, edit]. */
function set(name, base, path, value) {
    return [name, base, (report) => at(report, path, value)];
}

function remove(name, base, path) {
    return [name, base, (report) => without(report, path)];
}

/** Cases for one string field: an empty string, a wrong type, and a value that breaks its pattern, if given. */
function strings(base, path, broken) {
    return [
        set(`${path}: a number`, base, path, 1),
        set(`${path}: null`, base, path, null),
        ...broken.map((value) => set(`${path}: ${JSON.stringify(value)}`, base, path, value)),
    ];
}

const IRI_BREAKS = [
    '',
    'no-scheme',
    '1http://x',
    'http:',
    'http://a b',
    'http://a\tb',
    'http://a\u00a0b',
    'http://a\u2028b',
    'http://a\ufeffb',
    'http://a\u0085b',
    'http://a\u3000b',
    'http://a\nb',
    'h_t://x',
];
const IRI_KEEPS = ['urn:x', 'a+b-c.d:x:y', 'http://a\u00e9b', 'x:\u{1f600}', 'http://a\u200bb'];
const PATH_BREAKS = ['', '/abs', 'a\\b', 'a//b', './a', 'a/../b', 'a/.', 'C:x', 'c:/x', 'a\u0000b', 'a\u0085b', 'a/'];
const PATH_KEEPS = ['a/b.ttl', '.hidden', 'a/..b', 'é/ü.ttl', '1:x'];
const IDENTIFIER_BREAKS = ['', '-a', '.a', 'a b', 'a\u00e9', 'a\n', 'a@b'];
const IDENTIFIER_KEEPS = ['a', '0', 'a._:/#-b', 'A9'];

export const VERDICT_CASES = [
    // Every base, unchanged but for a harmless edit, stays accepted.
    set('pass: a title', 'pass', 'manifest.title', 'A title'),
    ['erden-demo: its citation warning dropped', 'erden-demo', (report) => report.warnings.splice(0, 1)],
    set('erden-demo: the citation counted as a warning', 'erden-demo', 'stages.citations.details.warnings', 1),
    set('erden-demo: the citation blocking', 'erden-demo', 'stages.citations.details.citations.0.blocking', true),
    set('fail: a title', 'fail', 'manifest.title', 'A title'),
    set('refused: a title', 'refused', 'manifest.title', 'A title'),
    set('advisory: a title', 'advisory', 'manifest.title', 'A title'),
    set('inconsistent: a title', 'inconsistent', 'manifest.title', 'A title'),
    set('shacl-unsupported: a title', 'shacl-unsupported', 'manifest.title', 'A title'),
    set('warnings: a title', 'warnings', 'manifest.title', 'A title'),
    set('citations-failed: a title', 'citations-failed', 'manifest.title', 'A title'),
    set('dependency-questions: a title', 'dependency-questions', 'manifest.title', 'A title'),

    // The structure: the schema id, missing and excess members, types, literals, patterns and lengths.
    set('a schema id from elsewhere', 'pass', 'schema', 'erden.check-report/v2'),
    remove('no schema id', 'pass', 'schema'),
    set('a schema id of the wrong type', 'pass', 'schema', 1),
    set('an excess member', 'pass', 'extra', true),
    set('an excess member deep down', 'pass', 'stages.reasoning.extra', []),
    set('an excess member in a union member', 'refused', 'reasoning.negativeOutcome.expected', 'x'),
    remove('no outcome', 'pass', 'outcome'),
    set('an unknown outcome', 'pass', 'outcome', 'unknown'),
    set('an outcome of the wrong type', 'pass', 'outcome', true),
    remove('no stages', 'pass', 'stages'),
    remove('no manifest file', 'pass', 'manifest.file'),
    set('a manifest of the wrong type', 'pass', 'manifest', []),
    set('the report an array', 'pass', 'sources', [1]),
    set('a schema version 2', 'pass', 'manifest.schemaVersion', 2),
    set('a schema version as text', 'pass', 'manifest.schemaVersion', '1'),
    set('an optional member null', 'pass', 'manifest.outsideProfile', null),
    set('an optional member with its value', 'pass', 'manifest.outsideProfile', 'report'),
    set('an optional member with another value', 'pass', 'manifest.outsideProfile', 'refuse'),
    set('a nullable member of the wrong type', 'pass', 'manifest.title', 1),
    set('an empty title', 'pass', 'manifest.title', ''),
    set('a title with controls', 'pass', 'manifest.title', 'a\u0000b\nc'),
    set('a lone surrogate title', 'pass', 'manifest.title', '\ud800'),
    set('an alias', 'pass', 'manifest.alias', '@a-1/b-2'),
    set('an alias in capitals', 'pass', 'manifest.alias', '@A/b'),
    set('an alias without a scope', 'pass', 'manifest.alias', 'a/b'),
    set('an alias with a dash first', 'pass', 'manifest.alias', '@-a/b'),
    set('an alias with two slashes', 'pass', 'manifest.alias', '@a/b/c'),
    set('an alias with a newline', 'pass', 'manifest.alias', '@a/b\n'),
    ...strings('pass', 'manifest.canonicalIri', IRI_BREAKS),
    ...IRI_KEEPS.map((value) => set(`an IRI ${JSON.stringify(value)}`, 'pass', 'manifest.canonicalIri', value)),
    ...strings('pass', 'manifest.file', PATH_BREAKS),
    ...PATH_KEEPS.map((value) => set(`a path ${JSON.stringify(value)}`, 'pass', 'manifest.file', value)),
    ...strings('pass', 'reasoning.requestId', IDENTIFIER_BREAKS),
    ...IDENTIFIER_KEEPS.map((value) =>
        set(`an identifier ${JSON.stringify(value)}`, 'pass', 'reasoning.requestId', value),
    ),
    set('a digest in capitals', 'pass', 'reasoning.inputDigest', `sha256:${'A'.repeat(64)}`),
    set('a short digest', 'pass', 'reasoning.inputDigest', `sha256:${'a'.repeat(63)}`),
    set('a long digest', 'pass', 'reasoning.inputDigest', `sha256:${'a'.repeat(65)}`),
    set('a digest of another algorithm', 'pass', 'reasoning.inputDigest', `sha512:${'a'.repeat(64)}`),
    set('a parser', 'warnings', 'sources.files.1.parser', 'n3-x.y@1.0.0+build'),
    set('a parser in capitals', 'warnings', 'sources.files.1.parser', 'N3@2.1.1'),
    set('a parser without a version', 'warnings', 'sources.files.1.parser', 'n3@'),
    set('a parser with two at signs', 'warnings', 'sources.files.1.parser', 'n3@1@2'),
    set('a media type', 'pass', 'sources.files.1.mediaType', 'application/rdf+xml'),
    set('an unknown media type', 'pass', 'sources.files.1.mediaType', 'text/plain'),
    set('a protocol version from elsewhere', 'pass', 'reasoning.protocolVersion', 2),
    set('a count of the wrong type', 'pass', 'reasoning.inputAxiomCount', '25'),
    set('a negative count', 'pass', 'reasoning.inputAxiomCount', -1),
    set('a fractional count', 'pass', 'reasoning.inputAxiomCount', 2.5),
    set('an unsafe count', 'pass', 'reasoning.inputAxiomCount', 2 ** 53),
    set('a large safe count', 'pass', 'reasoning.inputAxiomCount', 2 ** 53 - 1),
    set('a zero limit', 'pass', 'reasoning.limits.maxWallTimeMs', 0),
    remove('no optional limit', 'pass', 'reasoning.limits.maxRequestBytes'),
    remove('no required limit', 'pass', 'reasoning.limits.maxInferences'),
    set('an unknown proof rule', 'fail', 'reasoning.inferred.0.rule', 'modus-ponens'),
    set('a Horn proof rule', 'fail', 'reasoning.inferred.0.rule', 'chain-edge'),
    set('no premises', 'fail', 'reasoning.inferred.0.premiseIds', []),
    set('an empty owned prefix list', 'fail', 'reasoning.inferred.0.contributingOwners.0.ownedIriPrefixes', []),
    set('an unknown owner role', 'fail', 'reasoning.inferred.0.contributingOwners.0.role', 'other'),
    set('a refusal reason from the incompatible list', 'refused', 'reasoning.negativeOutcome.reason', 'tool-name'),
    set('an incompatible outcome', 'refused', 'reasoning.negativeOutcome', {
        outcome: 'incompatible',
        reason: 'tool-name',
        expected: 'a',
        actual: 'b',
    }),
    set('an incompatible outcome without its actual value', 'refused', 'reasoning.negativeOutcome', {
        outcome: 'incompatible',
        reason: 'tool-name',
        expected: 'a',
    }),
    set('a lemma with a bad class expression', 'warnings', 'reasoning.lemmas.0.conclusion.subClass.kind', 'Class'),
    set('a lemma with an excess class expression member', 'warnings', 'reasoning.lemmas.0.conclusion.subClass.x', 1),
    set('a lemma with one intersection operand', 'warnings', 'reasoning.lemmas.0.conclusion.superClass.operands', [
        { kind: 'NamedClass', iri: `${PASS_IRI}#Module` },
    ]),
    set('a lemma with cardinality 2', 'warnings', 'reasoning.lemmas.1.conclusion.classExpression.cardinality', 2),
    set(
        'a lemma with a property IRI that is not one',
        'warnings',
        'reasoning.lemmas.1.conclusion.classExpression.property',
        'calls',
    ),
    set('a lemma with an opaque expression', 'warnings', 'reasoning.lemmas.0.conclusion.subClass', {
        kind: 'OpaqueClassExpression',
        constructIri: 'http://www.w3.org/2002/07/owl#hasSelf',
        canonicalForm: 'ObjectHasSelf( :p )',
    }),
    set('a lemma with an empty opaque form', 'warnings', 'reasoning.lemmas.0.conclusion.subClass', {
        kind: 'OpaqueClassExpression',
        constructIri: 'http://www.w3.org/2002/07/owl#hasSelf',
        canonicalForm: '',
    }),
    set('no lemmas listed', 'warnings', 'reasoning.lemmas', []),
    set('an unknown SHACL construct kind', 'shacl-unsupported', 'stages.shacl.details.unsupported.0.kind', 'other'),
    set('an empty unsupported list', 'shacl-unsupported', 'stages.shacl.details.unsupported', []),
    set('a line zero', 'warnings', 'reasoning.diagnostics.0.locations.0.line', 0),
    set('no locations listed', 'warnings', 'reasoning.diagnostics.0.locations', []),
    set(
        '21 unreasoned examples',
        'warnings',
        'unreasoned.constructs.1.examples',
        new Array(21).fill(null).map(() => ({
            subject: null,
            predicate: 'http://www.w3.org/2002/07/owl#hasValue',
            object: null,
            statementCount: 1,
            files: ['ontology.ttl'],
        })),
    ),
    set('an unreasoned example without files', 'warnings', 'unreasoned.constructs.0.examples.0.files', []),
    set('another unreasoned note', 'warnings', 'unreasoned.note', 'Not checked.'),
    set('no undeclared annotation properties listed', 'warnings', 'undeclaredAnnotationProperties', []),
    set('a warning of an unknown stage', 'warnings', 'warnings.0.stage', 'sources'),
    set('a citation status unknown', 'citations-failed', 'stages.citations.details.citations.0.status', 'fine'),
    set('a git state unknown', 'warnings', 'stages.citations.details.citations.0.files.0.gitState', 'dirty'),
    set(
        'ambiguous metadata without values',
        'citations-failed',
        'stages.citations.details.citations.0.metadataDiagnostics.0.values',
        [],
    ),
    set('an advisory regime other than asserted', 'advisory', 'advisoryCompetencyQuestions.regime', 'entailed'),
    set(
        'a question regime other than asserted',
        'pass',
        'stages.competencyQuestions.details.questions.0.regime',
        'entailed',
    ),
    set(
        'a question with an unavailable entailment',
        'pass',
        'stages.competencyQuestions.details.questions.0.entailmentUnavailable',
        'unsupported-construct',
    ),
    set(
        'a question metadata diagnostic code unknown',
        'pass',
        'stages.competencyQuestions.details.questions.0.metadataDiagnostics',
        [{ code: 'missing-everything', message: 'x' }],
    ),
    set('a SHACL target kind unknown', 'pass', 'stages.shacl.details.shapes.0.targetKind', 'targetNode'),
    remove('a SHACL engine absent', 'pass', 'stages.shacl.details.engine'),
    set('a SHACL engine of the wrong digest', 'pass', 'stages.shacl.details.engine.engineDigest', 'sha256:x'),

    // Canonical ordering.
    ['selectors out of order', 'pass', (report) => report.sources.selectors.reverse()],
    ['source files out of order', 'pass', (report) => report.sources.files.reverse()],
    ['a duplicate selector', 'pass', (report) => report.sources.selectors.splice(1, 0, report.sources.selectors[0])],
    [
        'citation roots out of order',
        'warnings',
        (report) => report.sources.citationRoots.unshift({ name: 'zz', selector: 'zz' }),
    ],
    [
        'diagnostics out of order',
        'warnings',
        (report) => report.reasoning.diagnostics.unshift({ ...report.reasoning.diagnostics[0], code: 'zz-last' }),
    ],
    ['diagnostic axiom IDs out of order', 'warnings', (report) => report.reasoning.diagnostics[0].axiomIds.reverse()],
    ['diagnostic locations out of order', 'warnings', (report) => report.reasoning.diagnostics[0].locations.reverse()],
    [
        'diagnostic locations ordered by number, not text',
        'warnings',
        (report) => {
            report.reasoning.diagnostics[0].locations[0].line = 9;
            report.reasoning.diagnostics[0].locations[1].line = 10;
        },
    ],
    [
        'a duplicate diagnostic location',
        'warnings',
        (report) => {
            report.reasoning.diagnostics[0].locations[1] = { ...report.reasoning.diagnostics[0].locations[0] };
        },
    ],
    ['locations without axioms', 'warnings', (report) => (report.reasoning.diagnostics[0].axiomIds = [])],
    [
        'a location in another file',
        'warnings',
        (report) => (report.reasoning.diagnostics[0].locations[1].file = 'shapes.ttl'),
    ],
    [
        'inferences out of order',
        'fail',
        (report) => report.reasoning.inferred.push({ ...report.reasoning.inferred[0], id: 'inferred:0' }),
    ],
    ['premises out of order', 'fail', (report) => report.reasoning.inferred[0].premiseIds.reverse()],
    [
        'duplicate premises',
        'fail',
        (report) => report.reasoning.inferred[0].premiseIds.push(report.reasoning.inferred[0].premiseIds[1]),
    ],
    [
        'contributing sources out of order',
        'fail',
        (report) => report.reasoning.inferred[0].contributingSourceIds.unshift('root:ontology:0001'),
    ],
    [
        'contributing owners out of order',
        'fail',
        (report) =>
            report.reasoning.inferred[0].contributingOwners.unshift({
                ...ROOT_OWNER,
                role: 'root',
                canonicalIri: 'zz:x',
            }),
    ],
    [
        'owner prefixes out of order',
        'fail',
        (report) => report.reasoning.inferred[0].contributingOwners[0].ownedIriPrefixes.push('a:b'),
    ],
    ['lemmas out of order', 'warnings', (report) => report.reasoning.lemmas.reverse()],
    ['lemma premises out of order', 'warnings', (report) => (report.reasoning.lemmas[0].premiseIds = ['b', 'a'])],
    [
        'unsatisfiable classes out of order',
        'warnings',
        (report) => {
            report.reasoning.unsatisfiableClasses.unshift({
                ...report.reasoning.unsatisfiableClasses[0],
                classIri: `${PASS_IRI}#Zzz`,
            });
            report.warnings = [];
        },
    ],
    [
        'unsatisfiable classes ordered by their owners as written',
        'warnings',
        (report, contracts) => {
            const first = report.reasoning.unsatisfiableClasses[0];
            report.reasoning.unsatisfiableClasses.push({
                ...first,
                contributingOwners: [{ ...ROOT_OWNER, canonicalIri: `${PASS_IRI}/a` }],
            });
            projectWarnings(report, contracts);
        },
    ],
    [
        'unsatisfiable classes ordered by their owners, reversed',
        'warnings',
        (report, contracts) => {
            const first = report.reasoning.unsatisfiableClasses[0];
            report.reasoning.unsatisfiableClasses.unshift({
                ...first,
                contributingOwners: [{ ...ROOT_OWNER, canonicalIri: `${PASS_IRI}/a` }],
            });
            projectWarnings(report, contracts);
        },
    ],
    [
        'unsatisfiable-class premises out of order',
        'warnings',
        (report) => report.reasoning.unsatisfiableClasses[0].premiseIds.reverse(),
    ],
    ['borrowed used terms out of order', 'pass', (report) => (report.stages.core.borrowedTerms.used = ['b:x', 'a:x'])],
    ['borrowed declared terms out of order', 'pass', (report) => report.stages.core.borrowedTerms.declared.reverse()],
    [
        'domain/range properties out of order',
        'pass',
        (report) => report.stages.core.propertyDomainRange.properties.reverse(),
    ],
    [
        'domain/range findings out of order',
        'pass',
        (report) => {
            const range = report.stages.core.propertyDomainRange;
            range.findings = [
                { property: range.properties[1], missing: 'domain' },
                { property: range.properties[0], missing: 'range' },
            ];
        },
    ],
    ['SHACL findings out of order', 'warnings', (report) => report.stages.shacl.details.findings.reverse()],
    [
        'SHACL findings in equal order',
        'fail',
        (report) => {
            const details = report.stages.shacl.details;
            details.findings.push({ ...details.findings[0] });
            details.counts.violation = 2;
            details.shapes[0].resultCount = 2;
        },
    ],
    ['SHACL shapes out of order', 'pass', (report) => report.stages.shacl.details.shapes.reverse()],
    ['SHACL self-tests out of order', 'pass', (report) => report.stages.shacl.details.selfTest.reverse()],
    [
        'SHACL shape source IDs out of order',
        'pass',
        (report) => report.stages.shacl.details.shapes[0].sourceIds.unshift('root:shapes:0001'),
    ],
    [
        'SHACL source digests out of order',
        'dependency-questions',
        (report) => report.stages.shacl.details.sourceDigests.unshift({ sourceId: 'zz', contentDigest: DIGEST }),
    ],
    [
        'unsupported SHACL constructs out of order',
        'shacl-unsupported',
        (report) => report.stages.shacl.details.unsupported.reverse(),
    ],
    [
        'unsupported SHACL constructs equal',
        'shacl-unsupported',
        (report) => report.stages.shacl.details.unsupported.push({ ...report.stages.shacl.details.unsupported[1] }),
    ],
    [
        'unsupported SHACL constructs without a location first',
        'shacl-unsupported',
        (report) => delete report.stages.shacl.details.unsupported[0].location,
    ],
    [
        'unsupported SHACL constructs without a location last',
        'shacl-unsupported',
        (report) => delete report.stages.shacl.details.unsupported[1].location,
    ],
    [
        'questions out of order',
        'dependency-questions',
        (report) => report.stages.competencyQuestions.details.questions.reverse(),
    ],
    [
        'question metadata diagnostics out of order',
        'pass',
        (report) => {
            const item = report.stages.competencyQuestions.details.questions[0];
            item.metadataDiagnostics = [
                { code: 'missing-expect', message: 'b' },
                { code: 'missing-ask', message: 'a' },
            ];
            item.blocking = true;
            report.stages.competencyQuestions.details.conforms = false;
        },
    ],
    [
        'a question owner with prefixes out of order',
        'pass',
        (report) => report.stages.competencyQuestions.details.questions[0].owner.ownedIriPrefixes.unshift('zz:x'),
    ],
    ['citations out of order', 'warnings', (report) => report.stages.citations.details.citations.reverse()],
    [
        'citation facts out of order',
        'warnings',
        (report) => report.stages.citations.details.citations[0].affectedFacts.reverse(),
    ],
    [
        'citation ambiguous values out of order',
        'citations-failed',
        (report) => report.stages.citations.details.citations[0].metadataDiagnostics[0].values.reverse(),
    ],
    [
        'citation files out of order',
        'citations-failed',
        (report) => report.stages.citations.details.citations[1].files.reverse(),
    ],
    ['warnings out of order', 'warnings', (report) => report.warnings.reverse()],

    // Unreasoned statements and undeclared annotation properties.
    ['unreasoned constructs out of order', 'warnings', (report) => report.unreasoned.constructs.reverse()],
    [
        'unreasoned files out of order',
        'warnings',
        (report) => (report.unreasoned.imports[0].files = ['ontology.ttl', 'a.ttl']),
    ],
    ['unreasoned files elsewhere', 'warnings', (report) => (report.unreasoned.imports[0].files = ['shapes.ttl'])],
    [
        'an unreasoned location elsewhere',
        'warnings',
        (report) => (report.unreasoned.constructs[0].examples[0].location.file = 'shapes.ttl'),
    ],
    ['too few unreasoned examples', 'warnings', (report) => report.unreasoned.constructs[1].examples.pop()],
    [
        'unreasoned example statements over the count',
        'warnings',
        (report) => (report.unreasoned.constructs[1].examples[0].statementCount = 3),
    ],
    [
        'unreasoned statements too few for the findings',
        'warnings',
        (report) => {
            const construct = report.unreasoned.constructs[0];
            construct.findingCount = 2;
            report.unreasoned.findingCount = 4;
            construct.examples.push({ ...construct.examples[0] });
        },
    ],
    ['OWL constructs out of order', 'warnings', (report) => report.unreasoned.constructs[1].owlConstructs.reverse()],
    [
        'OWL constructs over the count',
        'warnings',
        (report) => (report.unreasoned.constructs[1].owlConstructs[0].findingCount = 2),
    ],
    ['an unreasoned total off', 'warnings', (report) => (report.unreasoned.statementCount = 6)],
    ['an unreasoned finding total off', 'warnings', (report) => (report.unreasoned.findingCount = 2)],
    [
        'unreasoned imports out of order',
        'warnings',
        (report) =>
            report.unreasoned.imports.push({ ...report.unreasoned.imports[0], iri: 'https://example.invalid/a' }),
    ],
    [
        'unreasoned imports in order',
        'warnings',
        (report) =>
            report.unreasoned.imports.push({ ...report.unreasoned.imports[0], iri: 'https://example.invalid/z' }),
    ],
    ['undeclared properties out of order', 'warnings', (report) => report.undeclaredAnnotationProperties.reverse()],
    [
        'undeclared property files out of order',
        'warnings',
        (report) => (report.undeclaredAnnotationProperties[1].files = ['ontology.ttl', 'a.ttl']),
    ],
    [
        'an undeclared property first used elsewhere',
        'warnings',
        (report) => (report.undeclaredAnnotationProperties[0].firstUse.file = 'shapes.ttl'),
    ],
    [
        'an undeclared property counted again',
        'warnings',
        (report, contracts) => {
            report.undeclaredAnnotationProperties[0].statementCount = 1;
            projectWarnings(report, contracts);
        },
    ],
    [
        'an undeclared property without its first use',
        'warnings',
        (report, contracts) => {
            delete report.undeclaredAnnotationProperties[0].firstUse;
            projectWarnings(report, contracts);
        },
    ],

    // Stage semantics.
    ['a failed stage without codes', 'fail', (report) => (report.stages.shacl.failureCodes = [])],
    ['a passed stage with codes', 'pass', (report) => (report.stages.core.failureCodes = ['borrowed-terms'])],
    [
        'stage codes out of order',
        'citations-failed',
        (report) => (report.stages.citations.failureCodes = ['z', 'citation-conformance']),
    ],
    ['an extra stage code', 'fail', (report) => (report.stages.shacl.failureCodes = ['shacl-conformance', 'zzz'])],
    [
        'a failed source stage',
        'pass',
        (report) => (report.stages.sources = { ...report.stages.sources, status: 'failed', failureCodes: ['x'] }),
    ],
    ['a skipped source stage', 'pass', (report) => (report.stages.sources.status = 'skipped')],
    ['a source count off', 'pass', (report) => (report.stages.sources.ontologyFiles = 2)],
    ['a shape count off', 'pass', (report) => (report.stages.sources.shapeFiles = 0)],
    ['a question count off', 'pass', (report) => (report.stages.sources.competencyQuestionFiles = 2)],
    [
        'a shapes source with a parser',
        'pass',
        (report) => Object.assign(report.sources.files[2], { mediaType: 'text/turtle', parser: 'n3@2.1.1' }),
    ],
    ['an ontology source with a parser only', 'pass', (report) => delete report.sources.files[1].mediaType],
    [
        'an ontology source with a graph hash only',
        'pass',
        (report) => {
            delete report.sources.files[1].mediaType;
            delete report.sources.files[1].parser;
        },
    ],
    ['an ontology source without a graph hash', 'pass', (report) => delete report.sources.files[1].graphHash],
    [
        'an ontology source without identification',
        'pass',
        (report) => {
            delete report.sources.files[1].mediaType;
            delete report.sources.files[1].parser;
            delete report.sources.files[1].graphHash;
        },
    ],
    ['duplicate source IDs', 'pass', (report) => (report.sources.files[2].id = 'root:ontology:0000')],
    [
        'no ontology source',
        'pass',
        (report) => {
            report.sources.files[1].stage = 'shapes';
            report.sources.files[1].id = 'root:shapes:0001';
        },
    ],
    ['duplicate selector IDs', 'pass', (report) => (report.sources.selectors[2].id = report.sources.selectors[0].id)],
    ['no ontology selector', 'pass', (report) => (report.sources.selectors[1].stage = 'shapes')],
    ['no shape selector', 'pass', (report) => report.sources.selectors.pop()],
    ['no question selector', 'pass', (report) => report.sources.selectors.shift()],
    [
        'inferences from an unreported source',
        'fail',
        (report) => (report.reasoning.inferred[0].contributingSourceIds = ['root:shapes:0000']),
    ],
    ['an inferred count off', 'fail', (report) => (report.reasoning.inferredStatementCount = 2)],
    ['a materialized count over', 'fail', (report) => (report.reasoning.materializedStatementCount = 2)],
    ['a materialized count under', 'fail', (report) => (report.reasoning.materializedStatementCount = 0)],
    [
        'a decided outcome with refusal evidence',
        'pass',
        (report) => (report.reasoning.negativeOutcome = { outcome: 'refused', reason: 'named-graph' }),
    ],
    ['a refusal without evidence', 'refused', (report) => (report.reasoning.negativeOutcome = null)],
    [
        'a refusal with incompatibility evidence',
        'refused',
        (report) =>
            (report.reasoning.negativeOutcome = {
                outcome: 'incompatible',
                reason: 'tool-name',
                expected: 'a',
                actual: 'b',
            }),
    ],
    ['a refusal without diagnostics', 'refused', (report) => (report.reasoning.diagnostics = [])],
    [
        'completeness on a refusal',
        'refused',
        (report, contracts) => (report.reasoning.completeness = contracts.REASONING_COMPLETENESS),
    ],
    ['no completeness on a pass', 'pass', (report) => delete report.reasoning.completeness],
    [
        'a consistent decision with a failed reasoning stage',
        'pass',
        (report) => (report.stages.reasoning = { status: 'failed', failureCodes: ['x'] }),
    ],
    [
        'a consistent decision with a skipped reasoning stage',
        'pass',
        (report) => (report.stages.reasoning.status = 'skipped'),
    ],
    [
        'a refusal with a passed reasoning stage',
        'refused',
        (report) => (report.stages.reasoning = { status: 'passed', failureCodes: [] }),
    ],
    ['a refusal with a passed report', 'refused', (report) => (report.outcome = 'passed')],
    ['a refusal claiming consistency', 'refused', (report) => (report.reasoning.consistency = 'consistent')],
    [
        'a consistent decision with an error diagnostic',
        'inconsistent',
        (report) => {
            report.reasoning.consistency = 'consistent';
            report.reasoning.diagnostics = [{ severity: 'error', code: 'internal', message: 'it broke', axiomIds: [] }];
            report.stages.reasoning.failureCodes = ['reasoner-error-diagnostic'];
        },
    ],
    [
        'a consistent decision with an error diagnostic and the wrong code',
        'inconsistent',
        (report) => {
            report.reasoning.consistency = 'consistent';
            report.reasoning.diagnostics = [{ severity: 'error', code: 'internal', message: 'it broke', axiomIds: [] }];
        },
    ],
    ['an undecided consistency on a decision', 'inconsistent', (report) => (report.reasoning.consistency = null)],
    [
        'an inconsistent decision with inferences',
        'inconsistent',
        (report) => (report.reasoning.inferredStatementCount = 1),
    ],
    [
        'a refusal with lemmas',
        'refused',
        (report) =>
            (report.reasoning.lemmas = [
                {
                    id: 'l',
                    rule: 'told',
                    premiseIds: [],
                    conclusion: {
                        kind: 'ClassAssertion',
                        individual: 'a:b',
                        classExpression: { kind: 'NamedClass', iri: 'a:c' },
                    },
                    justificationDigest: DIGEST,
                },
            ]),
    ],
    [
        'a refusal with unsatisfiable classes',
        'refused',
        (report) =>
            (report.reasoning.unsatisfiableClasses = [
                {
                    classIri: 'a:b',
                    premiseIds: ['p'],
                    contributingSourceIds: ['root:ontology:0000'],
                    contributingOwners: [ROOT_OWNER],
                    justificationDigest: DIGEST,
                },
            ]),
    ],
    ['a refusal with the wrong code', 'refused', (report) => (report.stages.reasoning.failureCodes = ['named-graph'])],
    [
        'an inconsistency with the wrong code',
        'inconsistent',
        (report) => (report.stages.reasoning.failureCodes = ['reasoner-error-diagnostic']),
    ],
    ['a refusal with a downstream stage run', 'refused', (report) => (report.stages.core.status = 'skipped')],
    [
        'a pass with core not run',
        'pass',
        (report) =>
            (report.stages.core = {
                status: 'not-run',
                failureCodes: [],
                borrowedTerms: null,
                propertyDomainRange: null,
            }),
    ],
    [
        'a pass with citations skipped',
        'pass',
        (report) => (report.stages.citations = { status: 'skipped', failureCodes: [], details: null }),
    ],
    [
        'a pass with SHACL skipped',
        'pass',
        (report) => (report.stages.shacl = { status: 'skipped', failureCodes: [], details: null }),
    ],
    [
        'a pass with SHACL run without shapes',
        'pass',
        (report) => {
            report.sources.files.splice(2, 1);
            report.sources.selectors.pop();
            report.stages.sources.shapeFiles = 0;
        },
    ],
    [
        'a pass with questions not run',
        'pass',
        (report) => (report.stages.competencyQuestions = { status: 'not-run', failureCodes: [], details: null }),
    ],
    [
        'a pass with questions run without questions',
        'pass',
        (report) => {
            report.sources.files.splice(0, 1);
            report.sources.selectors.shift();
            report.stages.sources.competencyQuestionFiles = 0;
        },
    ],
    [
        'SHACL details without a run',
        'refused',
        (report) =>
            (report.stages.shacl.details = {
                conforms: true,
                counts: { violation: 0, warning: 0, info: 0 },
                findings: [],
                shapes: [],
                selfTest: [],
                sourceDigests: [],
            }),
    ],
    ['SHACL without details', 'pass', (report) => (report.stages.shacl.details = null)],
    ['SHACL conformance against its status', 'fail', (report) => (report.stages.shacl.details.conforms = true)],
    [
        'core details without a run',
        'refused',
        (report) => (report.stages.core.borrowedTerms = { conforms: true, used: [], declared: [], missing: [] }),
    ],
    ['core details partial', 'pass', (report) => (report.stages.core.propertyDomainRange = null)],
    ['borrowed terms missing off', 'pass', (report) => (report.stages.core.borrowedTerms.used = ['a:x'])],
    [
        'borrowed terms missing',
        'pass',
        (report) => {
            report.stages.core.borrowedTerms = {
                conforms: false,
                used: ['a:x', 'b:x'],
                declared: ['b:x'],
                missing: ['a:x'],
            };
            report.stages.core.status = 'failed';
            report.stages.core.failureCodes = ['borrowed-terms'];
            report.outcome = 'failed';
        },
    ],
    [
        'borrowed terms missing in conformance',
        'pass',
        (report) =>
            (report.stages.core.borrowedTerms = { conforms: true, used: ['a:x'], declared: [], missing: ['a:x'] }),
    ],
    [
        'a domain/range finding',
        'pass',
        (report) => {
            const range = report.stages.core.propertyDomainRange;
            range.conforms = false;
            range.findings = [{ property: range.properties[0], missing: 'domain+range' }];
            report.stages.core.status = 'failed';
            report.stages.core.failureCodes = ['property-domain-range'];
            report.outcome = 'failed';
        },
    ],
    [
        'both core failures',
        'pass',
        (report) => {
            const range = report.stages.core.propertyDomainRange;
            range.conforms = false;
            range.findings = [{ property: range.properties[0], missing: 'range' }];
            report.stages.core.borrowedTerms = { conforms: false, used: ['a:x'], declared: [], missing: ['a:x'] };
            report.stages.core.status = 'failed';
            report.stages.core.failureCodes = ['borrowed-terms', 'property-domain-range'];
            report.outcome = 'failed';
        },
    ],
    [
        'a domain/range finding of an unlisted property',
        'pass',
        (report) => {
            const range = report.stages.core.propertyDomainRange;
            range.conforms = false;
            range.findings = [{ property: 'a:x', missing: 'domain' }];
            report.stages.core.status = 'failed';
            report.stages.core.failureCodes = ['property-domain-range'];
            report.outcome = 'failed';
        },
    ],
    [
        'a core failure without codes to match',
        'pass',
        (report) =>
            (report.stages.core = { ...report.stages.core, status: 'failed', failureCodes: ['borrowed-terms'] }),
    ],
    ['a SHACL count off', 'fail', (report) => (report.stages.shacl.details.counts.violation = 2)],
    ['a SHACL warning count off', 'warnings', (report) => (report.stages.shacl.details.counts.warning = 0)],
    [
        'a SHACL self-test that did not fire',
        'pass',
        (report) => Object.assign(report.stages.shacl.details.selfTest[0], { fired: false, reason: 'no focus nodes' }),
    ],
    [
        'a failed SHACL self-test',
        'pass',
        (report) => {
            Object.assign(report.stages.shacl.details.selfTest[0], { fired: false, reason: 'no focus nodes' });
            Object.assign(report.stages.shacl, { status: 'failed', failureCodes: ['shacl-conformance'] });
            report.stages.shacl.details.conforms = false;
            report.outcome = 'failed';
        },
    ],
    ['a self-test reason when fired', 'pass', (report) => (report.stages.shacl.details.selfTest[0].reason = 'why')],
    [
        'a SHACL finding from no source',
        'fail',
        (report) => (report.stages.shacl.details.findings[0].shapeSourceIds = []),
    ],
    [
        'a SHACL finding from an ontology source',
        'fail',
        (report) => (report.stages.shacl.details.findings[0].shapeSourceIds = ['root:ontology:0000']),
    ],
    ['a SHACL finding without owners', 'fail', (report) => (report.stages.shacl.details.findings[0].shapeOwners = [])],
    ['a SHACL shape without sources', 'pass', (report) => (report.stages.shacl.details.shapes[0].sourceIds = [])],
    ['a SHACL shape without owners', 'pass', (report) => (report.stages.shacl.details.shapes[0].owners = [])],
    ['a SHACL result count off', 'fail', (report) => (report.stages.shacl.details.shapes[0].resultCount = 0)],
    [
        'a SHACL target term without a target',
        'pass',
        (report) => (report.stages.shacl.details.shapes[0].targetKind = 'none'),
    ],
    ['a SHACL target without a term', 'pass', (report) => (report.stages.shacl.details.shapes[0].targetTerm = null)],
    [
        'SHACL self-tests for other shapes',
        'pass',
        (report) => (report.stages.shacl.details.selfTest[1].shape = `${PASS_IRI}#Zzz`),
    ],
    ['a SHACL finding of no shape', 'fail', (report) => (report.stages.shacl.details.findings[0].shape = null)],
    [
        'a SHACL finding of an unlisted shape',
        'fail',
        (report) => (report.stages.shacl.details.findings[0].shape = `${PASS_IRI}#Other`),
    ],
    [
        'a SHACL source digest off',
        'pass',
        (report) => (report.stages.shacl.details.sourceDigests[0].contentDigest = DIGEST),
    ],
    ['SHACL source digests missing', 'pass', (report) => (report.stages.shacl.details.sourceDigests = [])],
    [
        'a refused SHACL step with shapes',
        'shacl-unsupported',
        (report) => (report.stages.shacl.details.selfTest = [{ shape: 'a', fired: true, reason: null }]),
    ],
    [
        'an unsupported construct in another file',
        'shacl-unsupported',
        (report) => (report.stages.shacl.details.unsupported[0].file = 'ontology.ttl'),
    ],
    [
        'an unsupported construct located elsewhere',
        'shacl-unsupported',
        (report) => (report.stages.shacl.details.unsupported[0].location.file = 'other.ttl'),
    ],
    [
        'an unsupported construct of another source',
        'shacl-unsupported',
        (report) => (report.stages.shacl.details.unsupported[0].sourceId = 'root:ontology:0000'),
    ],
    [
        'a refused SHACL step that conforms',
        'shacl-unsupported',
        (report) => (report.stages.shacl.details.conforms = true),
    ],
    [
        'a refused SHACL step with the conformance code',
        'shacl-unsupported',
        (report) => (report.stages.shacl.failureCodes = ['shacl-conformance']),
    ],
    [
        'a SHACL failure with the refusal code',
        'fail',
        (report) => (report.stages.shacl.failureCodes = ['shacl-unsupported-construct']),
    ],
    ['a question count of executed off', 'pass', (report) => (report.stages.competencyQuestions.details.executed = 0)],
    ['a question count of dormant off', 'pass', (report) => (report.stages.competencyQuestions.details.dormant = 1)],
    [
        'question conformance off',
        'pass',
        (report) => (report.stages.competencyQuestions.details.questions[0].blocking = true),
    ],
    [
        'a question of an unreported file',
        'pass',
        (report) => (report.stages.competencyQuestions.details.questions[0].file = 'other.rq'),
    ],
    [
        'a question missing',
        'dependency-questions',
        (report) => {
            report.stages.competencyQuestions.details.questions.shift();
            report.stages.competencyQuestions.details.dormant = 0;
        },
    ],
    [
        'a dormant root question',
        'dependency-questions',
        (report) => (report.stages.competencyQuestions.details.questions[0].owner = ROOT_OWNER),
    ],
    [
        'a dormant question with rows',
        'dependency-questions',
        (report) => (report.stages.competencyQuestions.details.questions[0].rows = 0),
    ],
    [
        'a dormant question that blocks',
        'dependency-questions',
        (report) => (report.stages.competencyQuestions.details.questions[0].blocking = true),
    ],
    [
        'an executed dependency question',
        'pass',
        (report) => (report.stages.competencyQuestions.details.questions[0].owner = DEPENDENCY_OWNER),
    ],
    [
        'an executed question without a result',
        'pass',
        (report) => (report.stages.competencyQuestions.details.questions[0].ok = null),
    ],
    [
        'a failing question that does not block',
        'pass',
        (report) => Object.assign(report.stages.competencyQuestions.details.questions[0], { ok: false, rows: 0 }),
    ],
    [
        'a failing question that blocks',
        'pass',
        (report) => {
            Object.assign(report.stages.competencyQuestions.details.questions[0], {
                ok: false,
                rows: 0,
                blocking: true,
            });
            report.stages.competencyQuestions.details.conforms = false;
            Object.assign(report.stages.competencyQuestions, {
                status: 'failed',
                failureCodes: ['competency-question-conformance'],
            });
            report.outcome = 'failed';
        },
    ],
    [
        'a failing question with no rows that blocks',
        'pass',
        (report) => {
            Object.assign(report.stages.competencyQuestions.details.questions[0], {
                ok: false,
                rows: null,
                blocking: true,
            });
            report.stages.competencyQuestions.details.conforms = false;
            Object.assign(report.stages.competencyQuestions, {
                status: 'failed',
                failureCodes: ['competency-question-conformance'],
            });
            report.outcome = 'failed';
        },
    ],
    [
        'a passing question with no rows',
        'pass',
        (report) => (report.stages.competencyQuestions.details.questions[0].rows = null),
    ],
    [
        'an expected failure without what closes it',
        'citations-failed',
        (report) => (report.stages.competencyQuestions.details.questions[0].closes = null),
    ],
    [
        'a question failure without its code',
        'citations-failed',
        (report) => {
            Object.assign(report.stages.competencyQuestions.details.questions[0], {
                expectedToFail: false,
                blocking: true,
            });
            report.stages.competencyQuestions.details.conforms = false;
            report.stages.competencyQuestions.status = 'failed';
        },
    ],
    [
        'advisory questions on a pass',
        'pass',
        (report) =>
            (report.advisoryCompetencyQuestions = {
                regime: 'asserted',
                entailmentUnavailable: 'unsupported-construct',
                ...report.stages.competencyQuestions.details,
            }),
    ],
    [
        'an advisory question without its regime',
        'advisory',
        (report) => delete report.advisoryCompetencyQuestions.questions[0].regime,
    ],
    ['an advisory count off', 'advisory', (report) => (report.advisoryCompetencyQuestions.executed = 2)],
    [
        'an advisory question of another file',
        'advisory',
        (report) => (report.advisoryCompetencyQuestions.questions[0].file = 'x.rq'),
    ],
    ['a citation warning count off', 'warnings', (report) => (report.stages.citations.details.warnings = 0)],
    ['citation conformance off', 'citations-failed', (report) => (report.stages.citations.details.conforms = true)],
    ['a citation without files', 'warnings', (report) => (report.stages.citations.details.citations[2].files = [])],
    [
        'a citation that blocks without cause',
        'warnings',
        (report) => (report.stages.citations.details.citations[2].blocking = true),
    ],
    [
        'a citation warning without cause',
        'warnings',
        (report) => (report.stages.citations.details.citations[2].warning = true),
    ],
    [
        'ambiguous metadata without diagnostics',
        'citations-failed',
        (report) => (report.stages.citations.details.citations[0].metadataDiagnostics = []),
    ],
    [
        'metadata diagnostics on a clean citation',
        'warnings',
        (report) =>
            (report.stages.citations.details.citations[2].metadataDiagnostics = [{ predicate: 'a:b', values: ['x'] }]),
    ],
    [
        'git evidence for a missing file',
        'citations-failed',
        (report) => (report.stages.citations.details.citations[1].files[0].gitState = 'unchanged'),
    ],
    [
        'ambiguous citations with file evidence',
        'citations-failed',
        (report) => (report.stages.citations.details.citations[0].files[0].exists = true),
    ],
    [
        'an unsafe citation with file evidence',
        'citations-failed',
        (report) =>
            Object.assign(report.stages.citations.details.citations[0], {
                status: 'unsafe-source-path',
                metadataDiagnostics: [],
                files: [{ path: 'src/a.ts', exists: false, gitState: null }],
            }),
    ],
    [
        'an unsafe citation',
        'citations-failed',
        (report) =>
            Object.assign(report.stages.citations.details.citations[0], {
                status: 'unsafe-source-path',
                metadataDiagnostics: [],
            }),
    ],
    ['an ok citation', 'warnings', (report) => (report.stages.citations.details.citations[2].status = 'ok')],
    [
        'a missing citation without a missing file',
        'citations-failed',
        (report) => report.stages.citations.details.citations[1].files.shift(),
    ],
    [
        'a rootless citation with file evidence',
        'warnings',
        (report) => (report.stages.citations.details.citations[1].files[0].exists = false),
    ],
    [
        'a rooted citation without evidence',
        'warnings',
        (report) =>
            (report.stages.citations.details.citations[2].files[0] = {
                path: 'src/a.ts',
                exists: null,
                gitState: null,
            }),
    ],
    [
        'a rooted citation of a missing file',
        'warnings',
        (report) =>
            (report.stages.citations.details.citations[2].files[0] = {
                path: 'src/a.ts',
                exists: false,
                gitState: null,
            }),
    ],
    [
        'a citation status below its evidence',
        'warnings',
        (report) =>
            report.stages.citations.details.citations[2].files.push({
                path: 'src/b.ts',
                exists: true,
                gitState: 'not-in-git',
            }),
    ],
    [
        'a citation status with lower evidence',
        'warnings',
        (report) =>
            report.stages.citations.details.citations[0].files.push({
                path: 'src/b.ts',
                exists: true,
                gitState: 'unchanged',
            }),
    ],
    [
        'a citation not in git',
        'warnings',
        (report, contracts) => {
            Object.assign(report.stages.citations.details.citations[2], {
                files: [{ path: 'src/a.ts', exists: true, gitState: 'not-in-git' }],
                status: 'not-in-git',
            });
            projectWarnings(report, contracts);
        },
    ],
    [
        'a citation not in git without its warning',
        'warnings',
        (report) =>
            Object.assign(report.stages.citations.details.citations[2], {
                files: [{ path: 'src/a.ts', exists: true, gitState: 'not-in-git' }],
                status: 'not-in-git',
            }),
    ],
    [
        'a citation failure without its code',
        'citations-failed',
        (report) => (report.stages.citations.failureCodes = ['other']),
    ],
    ['no warnings', 'warnings', (report) => (report.warnings = [])],
    ['a warning extra', 'pass', (report) => (report.warnings = [{ stage: 'reasoning', code: 'x', message: 'y' }])],
    ['a warning reworded', 'warnings', (report) => (report.warnings[0].message += '.')],
    ['a warning duplicated', 'warnings', (report) => report.warnings.splice(1, 0, report.warnings[1])],
    [
        'a SHACL warning without a focus',
        'warnings',
        (report, contracts) => {
            report.stages.shacl.details.findings[1].focus = null;
            projectWarnings(report, contracts);
        },
    ],
    [
        'a SHACL finding of another severity',
        'warnings',
        (report, contracts) => {
            report.stages.shacl.details.findings[0].severity = 'Debug';
            report.stages.shacl.details.counts.info = 0;
            report.stages.shacl.details.findings.reverse();
            projectWarnings(report, contracts);
        },
    ],
    [
        'two equal warning rows',
        'warnings',
        (report, contracts) => {
            report.reasoning.diagnostics.push({
                ...report.reasoning.diagnostics[0],
                axiomIds: ['axiom:3'],
                locations: undefined,
            });
            delete report.reasoning.diagnostics[1].locations;
            projectWarnings(report, contracts);
        },
    ],
    [
        'warnings ordered by UTF-16, not code point',
        'warnings',
        (report, contracts) => {
            report.reasoning.diagnostics = [
                { severity: 'warning', code: 'w', message: '\u{1f600}', axiomIds: [] },
                { severity: 'warning', code: 'w', message: '\uff61', axiomIds: [] },
            ];
            projectWarnings(report, contracts);
        },
    ],
    [
        'warnings ordered by code point, not UTF-16',
        'warnings',
        (report, contracts) => {
            report.reasoning.diagnostics = [
                { severity: 'warning', code: 'w', message: '\uff61', axiomIds: [] },
                { severity: 'warning', code: 'w', message: '\u{1f600}', axiomIds: [] },
            ];
            projectWarnings(report, contracts);
        },
    ],
    ['a failed report of passed stages', 'pass', (report) => (report.outcome = 'failed')],
    ['a passed report of a failed stage', 'fail', (report) => (report.outcome = 'passed')],
];
