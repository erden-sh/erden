// The `query` cases (native-cli/src/commands/query.rs): a local query with --file or --questions, answered natively
// from the asserted dataset or the entailment cache, and what the front leaves to the Node.js CLI.
import { mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';

const PREFIX = 'PREFIX gate: <https://example.invalid/erden/latency-gate/pass#>\n';
const SELECT = `${PREFIX}SELECT ?module ?name WHERE { ?module a gate:Module ; gate:moduleName ?name } ORDER BY ?name\n`;
const FUNCTIONS = `${PREFIX}SELECT ?function WHERE { ?function a gate:Function } ORDER BY ?function\n`;
const ASK = `${PREFIX}ASK { ?module a gate:Module }\n`;
const CONSTRUCT = `${PREFIX}CONSTRUCT { ?module a gate:Module } WHERE { ?module a gate:Module }\n`;
const UPDATE = `${PREFIX}INSERT DATA { gate:x a gate:Module }\n`;
const SERVICE = 'SELECT * WHERE { SERVICE <https://example.invalid/sparql> { ?s ?p ?o } }\n';
// The registry's query language refuses an unbounded property path; the local engine answers it.
const PATH = `${PREFIX}SELECT ?caller ?callee WHERE { ?caller gate:calls+ ?callee } ORDER BY ?caller ?callee\n`;
// No ORDER BY: the rows may come in another order on each side (native-query/DIVERGENCES.md 1), so the cases that
// run these compare them as unordered answers (`unordered` in diff.mjs).
const GROUPS = 'SELECT ?type (COUNT(?s) AS ?n) WHERE { ?s a ?type } GROUP BY ?type\n';
const PREDICATES = 'SELECT ?p (COUNT(*) AS ?n) (SAMPLE(?o) AS ?any) WHERE { ?s ?p ?o } GROUP BY ?p\n';
const CLOSURE = 'SELECT * WHERE { ?s (!<http://www.w3.org/1999/02/22-rdf-syntax-ns#type>)* ?o }\n';
// Variables named like array indices: JSON.parse puts them first, in numeric order, wherever they were bound; the
// engine's own SPARQL JSON keeps the projection's order.
const INDEX_NAMES = 'SELECT (1 AS ?2) (2 AS ?1) (3 AS ?b) (4 AS ?a) (5 AS ?01) (6 AS ?10) WHERE {}\n';
// A triple term: an expected .srj compares its value as JSON.stringify writes it, keys in the order the file has.
const TRIPLE =
    'SELECT (<<( <https://example.invalid/a> <https://example.invalid/b> "c"@en--ltr )>> AS ?t) ("x"@ar--rtl AS ?d) WHERE {}\n';
const SUBJECT = { type: 'uri', value: 'https://example.invalid/a' };
const PREDICATE = { type: 'uri', value: 'https://example.invalid/b' };
const OBJECT = { type: 'literal', value: 'c', 'xml:lang': 'en', 'its:dir': 'ltr' };
const DIRECTED = { type: 'literal', value: 'x', 'xml:lang': 'ar', 'its:dir': 'rtl' };
/** The triple-term answer with the triple's value and the binding as given. */
function tripleResults(value, binding = (t) => ({ t, d: DIRECTED }), vars = ['t', 'd']) {
    return JSON.stringify({ head: { vars }, results: { bindings: [binding({ type: 'triple', value })] } });
}
const LITERAL_RESULTS = '{"head":{"vars":["x"]},"results":{"bindings":[{"x":{"type":"literal","value":"a"}}]}}';
const SYNTAX = 'SELEC ?x WHERE { ?x ?p ?o }\n';
// dateTime + dayTimeDuration in both operand orders: native-query evaluates every sum (a correctness fix,
// native-query/patches); the Node.js CLI leaves some unbound (bench/cli/divergences.md).
const DATETIME_SUMS = `PREFIX xsd: <http://www.w3.org/2001/XMLSchema#>
SELECT ?zoned ?offset ?local ?cast ?commuted WHERE {
  BIND("2023-03-10T12:30:00Z"^^xsd:dateTime + "PT1S"^^xsd:dayTimeDuration AS ?zoned)
  BIND("2024-02-29T12:30:00+05:30"^^xsd:dateTime + "P1DT2H"^^xsd:dayTimeDuration AS ?offset)
  BIND("2023-03-10T12:30:00"^^xsd:dateTime + "PT1S"^^xsd:dayTimeDuration AS ?local)
  BIND(xsd:dateTime("2024-02-29T12:30:00Z") + xsd:dayTimeDuration("PT1S") AS ?cast)
  BIND("PT1S"^^xsd:dayTimeDuration + "2023-03-10T12:30:00Z"^^xsd:dateTime AS ?commuted)
}
`;
// Nine copies of the dataset joined: no answer within a second on either side.
const SLOW = `SELECT (COUNT(*) AS ?n) WHERE { ${Array.from({ length: 9 }, (_, index) => `?s${String(index)} ?p${String(index)} ?o${String(index)} .`).join(' ')} }\n`;

/** A `prepare` that writes `text` as the project's `name`. */
function query(text, name = 'q.rq') {
    return (project) => writeFileSync(join(project, name), text);
}

/** A `prepare` that makes the project's question `text`, judged against `expected` as the file `file`. */
function judged(text, expected, file = 'expected.srj') {
    return (project) => {
        writeFileSync(
            join(project, 'question.rq'),
            `# @ask     Does the answer match its expected file?\n# @expect  results ${file}\n# @from    the case's own expected file.\n# @regime  asserted\n${text}`,
        );
        writeFileSync(join(project, file), expected);
    };
}

/** A `prepare` that declares the directory `questions` as the project's questions, holding `files`. */
function questionDirectory(files) {
    return (project) => {
        const manifest = join(project, 'erden.config.json');
        const config = JSON.parse(readFileSync(manifest, 'utf8'));
        config.sources.competencyQuestions = ['questions'];
        writeFileSync(manifest, `${JSON.stringify(config, null, 4)}\n`);
        mkdirSync(join(project, 'questions'));
        for (const [name, text] of Object.entries(files)) {
            writeFileSync(join(project, 'questions', name), text);
        }
    };
}

const ROW_QUESTION =
    '# @ask     What?\n# @expect  rows == 1\n# @from    here.\n# @regime  asserted\nSELECT ("a" AS ?x) WHERE {}\n';

/** The question without its `# @regime asserted` line: it asks for the entailed regime. */
function entailedQuestion(project) {
    const path = join(project, 'question.rq');
    writeFileSync(path, readFileSync(path, 'utf8').replace('# @regime  asserted\n', ''));
}

const FILE = ['query', '--file', 'q.rq'];
const ASSERTED = [...FILE, '--regime', 'asserted'];

export const CASES = [
    // The project's asserted question: the regime is asserted, so no reasoning is needed.
    { name: 'query questions', args: ['query', '--questions'], expect: 'native' },
    { name: 'query questions json', args: ['query', '--questions', '--json'], expect: 'native' },
    {
        name: 'query questions selected by path',
        args: ['query', '--questions', 'question.rq', '--json'],
        expect: 'native',
    },
    {
        name: 'query questions selected by id',
        args: ['query', '--questions', 'root:competency-questions:0000', '--allow-incomplete'],
        expect: 'native',
    },
    { name: 'query questions from the root', cwd: '.', args: ['query', 'project', '--questions'], expect: 'native' },
    { name: 'query questions of the fail fixture', fixture: 'fail', args: ['query', '--questions'], expect: 'native' },
    // An entailed question reasons on the first run (the CLI's), and is answered from the cache after it.
    {
        name: 'query entailed question, cold',
        prepare: entailedQuestion,
        args: ['query', '--questions'],
        expect: 'node',
    },
    {
        name: 'query entailed question, warm',
        prepare: entailedQuestion,
        args: ['query', '--questions', '--json'],
        prewarm: true,
        expect: 'native',
    },
    {
        name: 'query entailed question, asserted regime',
        prepare: entailedQuestion,
        args: ['query', '--questions', '--regime', 'asserted'],
        expect: 'native',
    },

    // Expected .srj files: the Node.js CLI's judge compares JSON.stringify of each term's value, so key order counts
    // inside a nested value and nowhere else (bindings and terms are read by name).
    ...[
        ['as answered', tripleResults({ subject: SUBJECT, predicate: PREDICATE, object: OBJECT })],
        ['triple keys reordered', tripleResults({ object: OBJECT, predicate: PREDICATE, subject: SUBJECT })],
        [
            'nested term keys reordered',
            tripleResults({ subject: { value: SUBJECT.value, type: 'uri' }, predicate: PREDICATE, object: OBJECT }),
        ],
        [
            'binding and term keys reordered',
            tripleResults(
                { subject: SUBJECT, predicate: PREDICATE, object: OBJECT },
                (t) => ({ d: { 'its:dir': 'rtl', 'xml:lang': 'ar', value: 'x', type: 'literal' }, t }),
                ['d', 't'],
            ),
        ],
        [
            'a number in the value',
            tripleResults({ subject: SUBJECT, predicate: PREDICATE, object: { ...OBJECT, value: 1e21 } }),
        ],
    ].map(([label, expected]) => ({
        name: `query question triple term, ${label}`,
        prepare: judged(TRIPLE, expected),
        args: ['query', '--questions'],
        expect: 'native',
    })),
    ...[
        ['boolean first', '{"boolean":true,"head":{}}'],
        ['boolean last', '{"head":{},"boolean":true}'],
        ['boolean as a number', '{"head":{},"boolean":1}'],
        ['boolean as an object', '{"boolean":{"a":true}}'],
    ].map(([label, expected]) => ({
        name: `query question ask, ${label}`,
        prepare: judged('ASK { ?module a <https://example.invalid/erden/latency-gate/pass#Module> }\n', expected),
        args: ['query', '--questions'],
        expect: 'native',
    })),
    // Line ends, a byte order mark and JavaScript's white space in expected files: split(/\r?\n/u) keeps a carriage
    // return no line feed follows, and a cell keeps any white space.
    ...[
        ['tsv, trailing newline', 'e.tsv', '?x\n"a"\n'],
        ['tsv, no trailing newline', 'e.tsv', '?x\n"a"'],
        ['tsv, bare CR at the end', 'e.tsv', '?x\n"a"\r'],
        ['tsv, bare CR line ends', 'e.tsv', '?x\r"a"\r'],
        ['tsv, CRLF', 'e.tsv', '?x\r\n"a"\r\n'],
        ['tsv, BOM', 'e.tsv', '\ufeff?x\n"a"\n'],
        ['tsv, NBSP', 'e.tsv', '?x\n"a"\u00a0\n'],
        ['tsv, U+FEFF in a cell', 'e.tsv', '?x\n"a"\ufeff\n'],
        ['tsv, U+2028', 'e.tsv', '?x\n"a"\u2028\n'],
        ['csv, CRLF', 'e.csv', 'x\r\na\r\n'],
        ['csv, bare CR', 'e.csv', 'x\ra\r'],
        ['csv, no trailing newline', 'e.csv', 'x\r\na'],
        ['csv, BOM', 'e.csv', '\ufeffx\r\na\r\n'],
        ['csv, NBSP', 'e.csv', 'x\r\na\u00a0\r\n'],
        ['csv, U+2028', 'e.csv', 'x\r\na\u2028\r\n'],
        ['srj, trailing CR', 'e.srj', `${LITERAL_RESULTS}\r`],
        ['srj, BOM', 'e.srj', `\ufeff${LITERAL_RESULTS}\n`],
        ['srj, two BOMs', 'e.srj', `\ufeff\ufeff${LITERAL_RESULTS}`],
        ['srj, NBSP', 'e.srj', `\u00a0${LITERAL_RESULTS}`],
        ['srj, U+2028', 'e.srj', `\u2028${LITERAL_RESULTS}`],
    ].map(([label, file, expected]) => ({
        name: `query question expected ${label}`,
        prepare: judged('SELECT ("a" AS ?x) WHERE {}\n', expected, file),
        args: ['query', '--questions'],
        expect: 'native',
    })),
    // The question's own metadata lines, split the same way.
    ...[
        ['CRLF', '# @ask     What?\r\n# @expect  rows == 1\r\n# @from    here.\r\n# @regime  asserted\r\n'],
        ['bare CR', '# @ask     What?\r# @expect  rows == 1\n# @from    here.\n# @regime  asserted\n'],
        [
            'NBSP',
            '# @ask\u00a0What?\n# @expect  rows ==\u00a01\u00a0\n# @from    here.\n# @regime \u00a0asserted\u2028\n',
        ],
    ].map(([label, metadata]) => ({
        name: `query question metadata ${label}`,
        prepare: query(`${metadata}SELECT ("a" AS ?x) WHERE {}\n`, 'question.rq'),
        args: ['query', '--questions'],
        expect: 'native',
    })),
    // discovery.ts names a directory's questions by portableLocator(basename): a backslash reads as a slash, in the
    // id and in the order.
    {
        name: 'query question directory with a backslash name',
        prepare: questionDirectory({ 'a\\b.rq': ROW_QUESTION, 'aZ.rq': ROW_QUESTION }),
        args: ['query', '--questions', '--json'],
        expect: 'native',
    },
    // A placeholder named like an Object.prototype property: the Node.js CLI substitutes the inherited property (a
    // bug), so the front hands such a question to it.
    ...['toString', '__proto__', 'constructor'].map((key) => ({
        name: `query question placeholder ${key}`,
        prepare: query(`# {{${key}}}\n${ROW_QUESTION}`, 'question.rq'),
        args: ['query', '--questions'],
        expect: 'node',
    })),
    {
        name: 'query question index names, keys reordered',
        prepare: judged(
            'SELECT (1 AS ?2) (2 AS ?1) WHERE {}\n',
            '{"results":{"bindings":[{"2":{"value":"1","datatype":"http://www.w3.org/2001/XMLSchema#integer","type":"literal"},"1":{"type":"literal","datatype":"http://www.w3.org/2001/XMLSchema#integer","value":"2"}}]},"head":{"vars":["2","1"]}}',
        ),
        args: ['query', '--questions', '--json'],
        expect: 'native',
    },
    { name: 'query asserted table', prepare: query(SELECT), args: ASSERTED, expect: 'native' },
    { name: 'query asserted json', prepare: query(SELECT), args: [...ASSERTED, '--json'], expect: 'native' },
    {
        name: 'query asserted sparql-json',
        prepare: query(SELECT),
        args: [...ASSERTED, '--sparql-json'],
        expect: 'native',
    },
    { name: 'query asserted csv', prepare: query(SELECT), args: [...ASSERTED, '--csv'], expect: 'native' },
    { name: 'query asserted tsv', prepare: query(SELECT), args: [...ASSERTED, '--tsv'], expect: 'native' },
    { name: 'query asserted ask', prepare: query(ASK), args: ASSERTED, expect: 'native' },
    {
        name: 'query group by unordered csv',
        prepare: query(GROUPS),
        args: [...ASSERTED, '--csv'],
        expect: 'native',
        unordered: 'csv',
    },
    {
        name: 'query group by unordered sparql-json',
        prepare: query(PREDICATES),
        args: [...ASSERTED, '--sparql-json'],
        expect: 'native',
        unordered: 'sparql-json',
    },
    {
        name: 'query group by unordered table',
        prepare: query(PREDICATES),
        args: ASSERTED,
        expect: 'native',
        unordered: 'table',
    },
    {
        name: 'query closure unordered tsv',
        prepare: query(CLOSURE),
        args: [...ASSERTED, '--tsv'],
        expect: 'native',
        unordered: 'tsv',
    },
    {
        name: 'query datetime duration sums csv',
        prepare: query(DATETIME_SUMS),
        args: [...ASSERTED, '--csv'],
        expect: 'native',
    },
    { name: 'query index names json', prepare: query(INDEX_NAMES), args: [...ASSERTED, '--json'], expect: 'native' },
    {
        name: 'query index names sparql-json',
        prepare: query(INDEX_NAMES),
        args: [...ASSERTED, '--sparql-json'],
        expect: 'native',
    },
    { name: 'query asserted construct', prepare: query(CONSTRUCT), args: ASSERTED, expect: 'native' },
    {
        name: 'query asserted construct json',
        prepare: query(CONSTRUCT),
        args: [...ASSERTED, '--json'],
        expect: 'native',
    },
    {
        name: 'query asserted from a subdirectory',
        prepare: (project) => {
            mkdirSync(join(project, 'sub'));
            writeFileSync(join(project, 'sub', 'q.rq'), SELECT);
        },
        cwd: 'project/sub',
        args: ['query', '..', '--file', 'q.rq', '--regime', 'asserted', '--timeout', '30'],
        expect: 'native',
    },
    {
        name: 'query registry warning',
        prepare: query(PATH),
        args: [...ASSERTED, '--allow-incomplete'],
        expect: 'native',
    },
    {
        name: 'query registry warning json',
        prepare: query(PATH),
        args: [...ASSERTED, '--json'],
        expect: 'native',
    },

    // The entailed regime (the default): the first run reasons (the CLI's), a later one reads the cache.
    { name: 'query entailed, cold', prepare: query(FUNCTIONS), args: FILE, expect: 'node' },
    { name: 'query entailed, warm', prepare: query(FUNCTIONS), args: FILE, prewarm: true, expect: 'native' },
    {
        name: 'query entailed json, warm',
        prepare: query(FUNCTIONS),
        args: [...FILE, '--regime', 'entailed', '--json'],
        prewarm: true,
        expect: 'native',
    },
    {
        name: 'query entailed csv, warm',
        prepare: query(FUNCTIONS),
        args: [...FILE, '--csv'],
        prewarm: true,
        expect: 'native',
    },

    // Refusals before the dataset, and the engine's own.
    { name: 'query update refused', prepare: query(UPDATE), args: FILE, expect: 'native' },
    { name: 'query service refused', prepare: query(SERVICE), args: FILE, expect: 'native' },
    { name: 'query construct as csv refused', prepare: query(CONSTRUCT), args: [...FILE, '--csv'], expect: 'native' },
    {
        name: 'query registry-compatible refused',
        prepare: query(PATH),
        args: [...FILE, '--registry-compatible'],
        expect: 'native',
    },
    {
        name: 'query not UTF-8 refused',
        prepare: (project) => writeFileSync(join(project, 'q.rq'), Buffer.from([0x53, 0xff, 0x0a])),
        args: FILE,
        expect: 'native',
    },
    {
        name: 'query too large refused',
        prepare: query(`# ${'x'.repeat(1_048_576)}\nASK {}\n`),
        args: FILE,
        expect: 'native',
    },
    { name: 'query syntax error', prepare: query(SYNTAX), args: ASSERTED, expect: 'native' },
    { name: 'query missing file', args: ASSERTED, expect: 'native' },
    { name: 'query time limit', prepare: query(SLOW), args: [...ASSERTED, '--timeout', '1'], expect: 'native' },

    // Left to the Node.js CLI.
    // The worker's argument typed by hand: without the launch token the front runs no worker (native-query worker.rs).
    { name: 'query worker argument by hand', args: ['--erden-internal-query-worker'], expect: 'node' },
    { name: 'query usage, no source', args: ['query'], expect: 'node' },
    { name: 'query usage, questions as csv', args: ['query', '--questions', '--csv'], expect: 'node' },
    { name: 'query usage, empty file', prepare: query(''), args: FILE, expect: 'node' },
    { name: 'query stdin', args: ['query', '--stdin', '--regime', 'asserted'], expect: 'node' },
    {
        name: 'query config',
        prepare: query(SELECT),
        args: [...ASSERTED, '--config', 'erden.config.json'],
        expect: 'node',
    },
    {
        name: 'query reasoner setting',
        prepare: query(SELECT),
        args: ASSERTED,
        env: { ERDEN_REASONER_MAX_INFERENCES: '1000' },
        expect: 'node',
    },
];
