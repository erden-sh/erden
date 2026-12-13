#!/usr/bin/env node
// Captures what Node.js answers for the string operations and question helpers native-query ports
// (src/js_string.rs, src/questions.rs), for their table-driven tests.
//
//   node native-query/scripts/capture-js-strings.mjs
//
// Needs packages/ontology built (`pnpm run build:runtime`). Writes native-query/tests/goldens/js-strings.json:
//
// - strings: each input with `split(/\r?\n/u)`, `trim`, `trimStart`, `trimEnd`, `toLowerCase`, `posix.extname` and
//   `/EXPECTED TO FAIL/iu.test`;
// - objectPrototype: the own property names of Object.prototype;
// - whitespace: each code point of the Basic Multilingual Plane's candidates with `/^\s$/u.test`;
// - metadata, expectations: `parseCompetencyQuestionMetadata` and `parseCompetencyQuestionExpectation`;
// - judged: `judgeQuestionAnswer` of an answer against an expected file, for the delimited and JSON formats.
import { spawnSync } from 'node:child_process';
import { writeFileSync } from 'node:fs';
import { join, posix, resolve } from 'node:path';

import {
    judgeQuestionAnswer,
    parseCompetencyQuestionExpectation,
    parseCompetencyQuestionMetadata,
} from '../../packages/ontology/dist/questions.js';

const REPO = resolve(import.meta.dirname, '..', '..');
const OUT = join(REPO, 'native-query/tests/goldens/js-strings.json');

const SPACES = ['\t', '\v', '\f', ' ', ' ', ' ', ' ', ' ', ' ', ' ', ' '];
const STRINGS = [
    '',
    'a',
    'a\n',
    'a\r\n',
    'a\r',
    '\r',
    '\n',
    '\r\n',
    'a\rb',
    'a\r\r\n',
    '\r\n\r\n',
    '\n\r',
    '?x\n"a"\r',
    '?x\r\n"a"\r\n',
    '﻿?x\n"a"',
    '  a﻿ ',
    '\u0085a᠎',
    ' 　x ',
    ...SPACES.map((space) => `${space}a${space}`),
    'a.SRJ',
    'dir/a.TSV',
    '.srj',
    '..',
    '..srj',
    'a..',
    'a.srj/',
    'a/.csv',
    'a.b.Csv',
    'İ.SRJ',
    'ΟΔΟΣ',
    'expected to fail',
    'Status: Expected To Fail (#12)',
    'EXPECTED  TO FAIL',
    'expected to faiL',
    'expected to faıl',
    'ſexpected to fail',
    'exKpected',
];

const METADATA = [
    '# @ask  What?\n# @expect rows == 1\n# @from x\n# @regime asserted\nSELECT * {}',
    '# @ask  What?\r\n# @expect rows == 1\r\n# @from x\r\nSELECT * {}',
    '# @ask  What?\r# @expect rows == 1\n# @from x\n',
    '# @ask  What?\n#           more\n#  no\n# @from x\n# @expect rows == 1\r',
    '# @ask  What?\n#          more\n# @from x\n# @expect results e.tsv ',
    '# @ask What?\n# @expect ﻿results e.tsv﻿\n# @from x',
    '# @ask What?\n# @expect results e.tsv\n# @from x\n# @status expected to fail\n# @regime  asserted ',
    '# @ask What?\n# @expect rows >= 2\r\n# @from x\n# @regime asserted\r',
];
const EXPECTATIONS = [
    'rows == 1',
    ' rows>=2 ',
    'rows == ١',
    'rows == 1\r',
    'results e.tsv\r',
    'results e.srj',
    'results e.SRJ',
    'results ..srj',
    'results .srj',
    'contains a/b.csv',
    'results a/../b.csv',
    '﻿results e.csv',
];

/** A question answer for `SELECT ("a" AS ?x) WHERE {}` and how the CLI's engine gives it. */
const ANSWER = {
    json: '{"head":{"vars":["x"]},"results":{"bindings":[{"x":{"type":"literal","value":"a"}}]}}',
    tsv: '?x\n"a"\n',
    csv: 'x\r\na\r\n',
};
const JUDGED = [
    ['e.tsv', '?x\n"a"\n'],
    ['e.tsv', '?x\n"a"'],
    ['e.tsv', '?x\n"a"\r'],
    ['e.tsv', '?x\r\n"a"\r\n'],
    ['e.tsv', '?x\r"a"\r'],
    ['e.tsv', '﻿?x\n"a"\n'],
    ['e.tsv', '?x\n"a"\n\n\n'],
    ['e.tsv', '?x\n"a" \n'],
    ['e.tsv', '?x\n"a" \n'],
    ['e.tsv', '?x\n"a"﻿\n'],
    ['e.tsv', '?x\n"a" \n'],
    ['e.csv', 'x\r\na\r\n'],
    ['e.csv', 'x\na\n'],
    ['e.csv', 'x\ra\r'],
    ['e.csv', 'x\r\na'],
    ['e.csv', '﻿x\r\na\r\n'],
    ['e.csv', 'x\r\na\r\n\r\n'],
    ['e.csv', 'x\r\n"a"\r\n'],
    ['e.csv', 'x\r\na \r\n'],
    ['e.csv', 'x\r\na \r\n'],
    ['e.srj', `${ANSWER.json}\r`],
    ['e.srj', `﻿${ANSWER.json}\n`],
    ['e.srj', ` ${ANSWER.json}`],
    ['e.srj', `﻿﻿${ANSWER.json}`],
    ['e.srj', ` ${ANSWER.json}`],
];

const golden = {
    strings: STRINGS.map((input) => ({
        input,
        splitLines: input.split(/\r?\n/u),
        trim: input.trim(),
        trimStart: input.trimStart(),
        trimEnd: input.trimEnd(),
        toLowerCase: input.toLowerCase(),
        extname: posix.extname(input),
        expectedToFail: /EXPECTED TO FAIL/iu.test(input),
    })),
    whitespace: [
        ...Array.from({ length: 0x80 }, (_, code) => code),
        0x85,
        0xa0,
        0x1680,
        0x180e,
        ...Array.from({ length: 0x10 }, (_, offset) => 0x2000 + offset),
        0x2028,
        0x2029,
        0x202f,
        0x205f,
        0x3000,
        0xfeff,
        0xfffe,
    ].map((code) => [code, /^\s$/u.test(String.fromCodePoint(code))]),
    // The keys a plain object's look-up finds without owning them (questions.rs OBJECT_PROTOTYPE_PROPERTIES).
    objectPrototype: Object.getOwnPropertyNames(Object.prototype).sort(),
    metadata: METADATA.map((text) => {
        const { metadata, diagnostics } = parseCompetencyQuestionMetadata(text);
        return { text, metadata, codes: diagnostics.map((diagnostic) => diagnostic.code) };
    }),
    expectations: EXPECTATIONS.map((value) => ({ value, expectation: parseCompetencyQuestionExpectation(value) })),
    judged: JUDGED.map(([file, expected]) => {
        const verdict = judgeQuestionAnswer(`results ${file}`, ANSWER, new TextEncoder().encode(expected), false);
        return { file, expected, ok: verdict.ok, reason: verdict.reason };
    }),
};
writeFileSync(OUT, `${JSON.stringify(golden, null, 4)}\n`);
// The golden is committed, so it takes the repository's formatting.
const formatted = spawnSync(join(REPO, 'node_modules/.bin/oxfmt'), [OUT], { stdio: 'inherit' });
if (formatted.status !== 0) {
    process.stderr.write(`oxfmt exited with ${String(formatted.status)}\n`);
    process.exit(1);
}
