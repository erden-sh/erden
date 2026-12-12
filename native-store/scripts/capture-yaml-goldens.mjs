// Captures the differential corpus for the YAML port (native-store/src/yaml) from the `yaml` package Erden uses
// (packages/contracts/node_modules/yaml, 2.9.1): for each input, the errors, warnings, document decorations, the
// node tree with anchors, tags, comments and ranges, and `toJS` with the two alias limits Erden passes.
//
// usage: node native-store/scripts/capture-yaml-goldens.mjs   (writes native-store/tests/goldens/yaml.jsonl)

import { createHash } from 'node:crypto';
import { writeFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

const here = dirname(fileURLToPath(import.meta.url));
const require = createRequire(join(here, '../../packages/contracts/package.json'));
const YAML = require('yaml');
const { isAlias, isMap, isPair, isScalar, isSeq } = YAML;
if (require('yaml/package.json').version !== '2.9.1') {
    throw new Error('expected yaml 2.9.1');
}

const OPTIONS = { prettyErrors: false, strict: true, uniqueKeys: true, version: '1.2' };

// ---------------------------------------------------------------------------------------------------------------
// Projection

function num(value) {
    return { n: Object.is(value, -0) ? '-0' : String(value) };
}
function str(value) {
    return value.toWellFormed();
}

function scalarValue(value) {
    if (value === null || typeof value === 'boolean') {
        return value;
    }
    if (typeof value === 'number') {
        return num(value);
    }
    if (typeof value === 'string') {
        return str(value);
    }
    return { other: Object.prototype.toString.call(value) };
}

function projectNode(node) {
    if (node === null || node === undefined) {
        return null;
    }
    const out = {};
    if (isScalar(node)) {
        out.k = 'scalar';
        out.v = scalarValue(node.value);
    } else if (isAlias(node)) {
        out.k = 'alias';
        out.source = node.source;
    } else if (isMap(node)) {
        out.k = 'map';
        out.items = node.items.map(projectPair);
    } else if (isSeq(node)) {
        out.k = 'seq';
        out.items = node.items.map((item) => (isPair(item) ? projectPair(item) : projectNode(item)));
    } else {
        out.k = 'unknown';
    }
    out.anchor = node.anchor ?? null;
    out.tag = node.tag ?? null;
    out.comment = node.comment ?? null;
    out.commentBefore = node.commentBefore ?? null;
    out.range = node.range;
    out.flow = node.flow === true;
    return out;
}

function projectPair(pair) {
    return {
        k: 'pair',
        key: projectNode(pair.key),
        value: projectNode(pair.value),
        comment: pair.comment ?? null,
        commentBefore: pair.commentBefore ?? null,
    };
}

function projectValue(value, seen) {
    if (value === null || typeof value === 'boolean') {
        return value;
    }
    if (typeof value === 'number') {
        return num(value);
    }
    if (typeof value === 'string') {
        return str(value);
    }
    if (typeof value !== 'object') {
        return { other: typeof value };
    }
    if (seen.has(value)) {
        return { other: 'cycle' };
    }
    seen.add(value);
    let out;
    if (Array.isArray(value)) {
        out = { s: value.map((item) => projectValue(item, seen)) };
    } else if (Object.getPrototypeOf(value) === Object.prototype) {
        out = { m: Object.keys(value).map((key) => [str(key), projectValue(value[key], seen)]) };
    } else {
        out = { other: Object.prototype.toString.call(value) };
    }
    seen.delete(value);
    return out;
}

function projectError(error) {
    return { code: error.code, message: str(error.message), pos: error.pos };
}

function toJs(doc, maxAliasCount) {
    try {
        return { ok: projectValue(doc.toJS({ maxAliasCount }), new Set()) };
    } catch (error) {
        return { error: str(error instanceof Error ? error.message : String(error)) };
    }
}

function capture(label, text) {
    let doc;
    try {
        doc = YAML.parseDocument(text, OPTIONS);
    } catch (error) {
        return { label, text, threw: String(error) };
    }
    const js100 = toJs(doc, 100);
    const js0 = toJs(doc, 0);
    return {
        label,
        text,
        errors: compact(doc.errors.map(projectError)),
        // Kept outside the digest, for the test to recognize V8's stack running out.
        resourceExhausted: doc.errors.some((error) => error.code === 'RESOURCE_EXHAUSTION'),
        warnings: compact(doc.warnings.map(projectError)),
        comment: doc.comment ?? null,
        commentBefore: doc.commentBefore ?? null,
        contents: compact(projectNode(doc.contents)),
        js100: compact(js100),
        // Absent where it is the same as with 100.
        ...(canonical(js0) === canonical(js100) ? {} : { js0: compact(js0) }),
    };
}

// JSON with object keys sorted, which the Rust test rebuilds byte for byte. Iterative, for deep projections.
function canonical(root) {
    const out = [];
    const work = [root];
    while (work.length > 0) {
        const item = work.pop();
        if (item instanceof Raw) {
            out.push(item.text);
        } else if (Array.isArray(item)) {
            const parts = [new Raw('[')];
            item.forEach((child, index) => {
                if (index > 0) {
                    parts.push(new Raw(','));
                }
                parts.push(child);
            });
            parts.push(new Raw(']'));
            for (let i = parts.length - 1; i >= 0; i -= 1) {
                work.push(parts[i]);
            }
        } else if (item !== null && typeof item === 'object') {
            const parts = [new Raw('{')];
            Object.keys(item)
                .sort()
                .forEach((key, index) => {
                    parts.push(new Raw(`${index > 0 ? ',' : ''}${JSON.stringify(key)}:`));
                    parts.push(item[key]);
                });
            parts.push(new Raw('}'));
            for (let i = parts.length - 1; i >= 0; i -= 1) {
                work.push(parts[i]);
            }
        } else {
            out.push(JSON.stringify(item));
        }
    }
    return out.join('');
}
class Raw {
    constructor(text) {
        this.text = text;
    }
}

// Large projections are kept as the SHA-256 of their canonical JSON, so the corpus stays small.
const FULL_LIMIT = 400;
function depth(root) {
    let max = 0;
    const work = [[root, 0]];
    while (work.length > 0) {
        const [value, level] = work.pop();
        if (value !== null && typeof value === 'object') {
            max = Math.max(max, level + 1);
            for (const child of Object.values(value)) {
                work.push([child, level + 1]);
            }
        }
    }
    return max;
}
function compact(value) {
    const text = canonical(value);
    // serde_json reads at most 128 levels.
    if (text.length <= FULL_LIMIT && depth(value) < 100) {
        return value;
    }
    return { sha256: createHash('sha256').update(text).digest('hex') };
}

// A seeded generator, so the corpus is the same on every capture.
function generator(seed) {
    let state = seed >>> 0;
    return () => {
        state = (Math.imul(state, 1664525) + 1013904223) >>> 0;
        return state;
    };
}

// ---------------------------------------------------------------------------------------------------------------
// Suite-style cases

const SUITE = [
    '',
    '\n',
    ' ',
    '#',
    '# c\n',
    '---',
    '---\n',
    '...',
    '...\n',
    '--- ...',
    '---\n...\n---\n',
    'a',
    'a\n',
    '"a"',
    "'a'",
    '"',
    "'",
    '"a',
    "'a",
    '"a\\"',
    "'it''s'",
    '"\\"',
    'a: b',
    'a: b\n',
    'a:b',
    'a :b',
    'a  :  b',
    'a:',
    'a:\n',
    ':',
    ': b',
    '? a',
    '? a\n: b',
    '?\n:',
    '? a\n? b',
    '- a',
    '-',
    '- ',
    '-a',
    '--',
    '- - a',
    '- a\n- b',
    '- a\n  - b',
    '- a\n -b',
    '- a\n-b',
    'a:\n  - b\n  - c',
    'a:\n- b\n- c',
    'a:\n  b: c\n  d: e',
    'a:\n  b: c\n d: e',
    'a:\n  b: c\n   d: e',
    'a: b\na: c',
    'a: 1\n"a": 2',
    '1: a\n1.0: b',
    '0x1: a\n1: b',
    '.nan: a\n.nan: b',
    '-0: a\n0: b',
    'null: a\n~: b',
    'true: a\nTrue: b',
    '[a, b]',
    '[a, b',
    '[a, b]]',
    '[a,b,]',
    '[,]',
    '[,a]',
    '[a,,b]',
    '[]',
    '[ ]',
    '{}',
    '{ }',
    '{a: b}',
    '{a: b',
    '{a: b}}',
    '{a, b}',
    '{a: b, a: c}',
    '{a:b}',
    '{"a":b}',
    '{"a":1, "b":[1,2]}',
    '[a: b]',
    '[a: b, c: d]',
    '[? a: b]',
    '[a:]',
    '[:a]',
    '[: a]',
    '[a\n: b]',
    '[a, {b: c}, [d]]',
    '{a: [b, c], d: {e: f}}',
    '[\na,\nb\n]',
    '{\na: b\n}',
    'a: [b,\nc]',
    'a: [b,\n  c]',
    'a: {b: c,\nd: e}',
    '- [a, b]\n- {c: d}',
    '[a] : b',
    '{a: b}: c',
    '[a]: b',
    '"a": b',
    "'a': b",
    '"a\nb": c',
    'a\nb: c',
    'a b: c d',
    'a: b c\n  d e',
    'a: b\n c',
    'a: "b\n  c"',
    'a: "b\n\n  c"',
    "a: 'b\n  c'",
    "a: 'b\n\n\n  c'",
    'a: b #c',
    'a: b#c',
    'a: b # c\n# d',
    '# a\nb: c',
    '# a\n\nb: c',
    '#a\n#b\nc: d',
    'a: b\n# c',
    'a: b\n\n# c\n',
    '- a # b\n- c',
    '- # a\n  b',
    'a: # b\n  c',
    'a: # b\n',
    'a:\n  # b\n  c: d',
    '? # a\n  b\n: c',
    '[a, # b\n c]',
    '[a # b\n, c]',
    '{a: b # c\n}',
    '--- # c\na',
    '--- a # c',
    'a\n... # c',
    '# c\n---\na',
    '# c\n\n---\na',
    '%YAML 1.2\n---\na',
    '%YAML 1.1\n---\na',
    '%YAML 1.3\n---\na',
    '%YAML 2.0\n---\na',
    '%YAML x\n---\na',
    '%YAML\n---\na',
    '%YAML 1.2 1\n---\na',
    '%YAML 1.2\n%YAML 1.2\n---\na',
    '%TAG ! tag:e.com,2000:\n---\n!a b',
    '%TAG !e! tag:e.com,2000:app/\n---\n!e!foo "bar"',
    '%TAG !e!\n---\na',
    '%TAG !e! a b\n---\na',
    '%FOO bar\n---\na',
    '%YAML 1.2\na',
    '%YAML 1.2\n',
    '%YAML 1.2',
    '%YAML 1.2\n...\n',
    '%YAML 1.2\n# c\n---\na',
    '# c\n%YAML 1.2\n---\na',
    'a\n---\nb',
    'a\n---\nb\n---\nc',
    '---\na\n---\nb',
    'a\n...\nb',
    'a\n...\n---\nb',
    '...\na',
    'a\n...\n...\n',
    '--- a\n--- b',
    '---a',
    '--- |\n  a',
    '--- >\n  a\n',
    '--- [a]',
    '--- {a: b}',
    '--- - a',
    '--- a: b',
    '---\n- a',
    '&a a',
    '&a',
    '& a',
    '&a\na',
    '&a [b]',
    '&a {b: c}',
    '&a\n- b',
    '&a - b',
    '- &a\n  - b',
    '&a b: c',
    'a: &b c',
    'a: &b\n  c: d',
    'a: &b\n- c',
    '&a &b c',
    '!!str &a b',
    '&a !!str b',
    '*a',
    '* a',
    '&a b\n',
    'a: &x 1\nb: *x',
    'a: *x\nb: &x 1',
    'a: &x 1\nb: *y',
    '[&a a, *a]',
    '[*a, &a a]',
    '{&a a: b, *a : c}',
    '&a a: b\n*a : c',
    'a: &x [1, 2]\nb: *x\nc: *x',
    'a: &x {b: 1}\nc: *x',
    'a: &x\nb: *x',
    '&a: b',
    '*a: b',
    'a: *b:',
    'a: &b: c',
    '- *a\n- &a b',
    '- &a b\n- *a',
    '- &a [b]\n- *a\n- *a',
    '- &a b\n- &a c\n- *a',
    '&a !!str a: *a',
    'a: &a\n  b: *a',
    '!!str a',
    '!!int 1',
    '!!int a',
    '!!float 1',
    '!!float a',
    '!!bool true',
    '!!bool yes',
    '!!null ~',
    '!!null a',
    '!!map {a: b}',
    '!!seq [a]',
    '!!map [a]',
    '!!seq {a: b}',
    '!!str [a]',
    '!!str {a: b}',
    '! a',
    '!a a',
    '!a [a]',
    '!a {a: b}',
    '!<tag:yaml.org,2002:str> a',
    '!<!> a',
    '!<a',
    '!e!a b',
    '!!int 0x1F',
    '!!int 0o17',
    '!!int +1',
    '!!float .inf',
    '!!float 1e3',
    '!!binary aGk=',
    '!!timestamp 2001-12-14',
    '!!set {a, b}',
    '!!omap [a: 1]',
    '!!pairs [a: 1]',
    '!!set [a]',
    '!!omap {a: 1}',
    '!!merge <<',
    '!!foo a',
    '!!str',
    '!!int',
    '!a',
    '!!str\n',
    'a: !!str',
    'a: !!int',
    '- !!str',
    '!%41 a',
    '!a%41 b',
    '!a%zz b',
    '!a%E2%82%AC b',
    '!a%E2%82 b',
    '!a! b',
    '!a!b c',
    '!!a!b c',
    'a: !!str\n  b',
    'null',
    'Null',
    'NULL',
    'nULL',
    '~',
    'true',
    'True',
    'TRUE',
    'tRUE',
    'false',
    'False',
    'FALSE',
    'yes',
    'no',
    'on',
    'off',
    'y',
    'n',
    '0',
    '-0',
    '+0',
    '00',
    '01',
    '0o7',
    '0o8',
    '0O7',
    '0x1f',
    '0X1F',
    '0xg',
    '0x',
    '0o',
    '-0x1',
    '+0x1',
    '1_000',
    '1,000',
    '123456789012345678901234567890',
    '9007199254740993',
    '0x1fffffffffffffff',
    '0xFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFF',
    '0o777777777777777777777777',
    '1.0',
    '1.',
    '.1',
    '.',
    '-.',
    '+.1',
    '-1.5',
    '1e3',
    '1E3',
    '1e+3',
    '1e-3',
    '1.e3',
    '.1e3',
    '1.5e300',
    '1e400',
    '-1e400',
    '1e-400',
    '.inf',
    '.Inf',
    '.INF',
    '+.inf',
    '-.inf',
    '.nan',
    '.NaN',
    '.NAN',
    '-.nan',
    '.iNF',
    'inf',
    'nan',
    '0.1',
    '0.30000000000000004',
    '1e21',
    '1e-7',
    '123e-20',
    '5e-324',
    '1.7976931348623157e308',
    '2.5e-5',
    '12:30',
    '2001-12-14',
    '0b101',
    '+',
    '-',
    '.5.',
    '1e',
    'e1',
    '1e3.5',
    ' 1',
    '1 ',
    '"1"',
    "'true'",
    '|\n  a\n  b\n',
    '|\n  a\n  b',
    '|-\n  a\n',
    '|+\n  a\n\n',
    '|\n  a\n\n\n',
    '|+\n  a\n\n\n',
    '|-\n  a\n\n',
    '>\n  a\n  b\n',
    '>\n  a\n\n  b\n',
    '>\n  a\n    b\n  c\n',
    '>\n a\n  b\n\n c',
    '>-\n  a\n  b',
    '>+\n  a\n',
    '|2\n   a\n',
    '|1\n  a\n',
    '|2-\n  a\n',
    '|-2\n  a\n',
    '|0\n  a',
    '|10\n a',
    '|a\n  b',
    '| # c\n  a',
    '|#c\n  a',
    '|\n\n  a',
    '|\n    \n  a',
    '|\n  \n    a',
    '|\n  a\n b',
    '|\n',
    '|',
    '>',
    '|-',
    '|+',
    '|+\n',
    '|\n  a\n  ',
    '- |\n  a\n- b',
    'a: |\n  b\n  c\nd: e',
    'a: |\nb',
    'a: |\n b\n',
    'a: >\n\n  b\n',
    '|\n\ta',
    '>\n  a\n\t b\n',
    '>\n  a\n  \tb\n',
    '|\r\n  a\r\n  b\r\n',
    '>\r\n  a\r\n\r\n  b\r\n',
    'a: |-\r\n  b\r\n',
    '"a\\tb"',
    '"a\\nb"',
    '"\\0\\a\\b\\e\\f\\n\\r\\t\\v\\N\\_\\L\\P\\ \\"\\/\\\\"',
    '"\\\tb"',
    '"\\x41"',
    '"\\x4"',
    '"\\x4g"',
    '"\\u00e9"',
    '"\\u00e"',
    '"\\U0001F600"',
    '"\\U0011FFFF"',
    '"\\uD83D\\uDE00"',
    '"\\q"',
    '"\\',
    '"a\\\n  b"',
    '"a\\\r\n  b"',
    '"a \n b"',
    '"a  \n\n  b"',
    '"a\t\n\tb"',
    '"a  b"',
    '"a \\\n b"',
    '" a "',
    "'a  b'",
    "'a\\nb'",
    "' a '",
    "'a\n\n\n b'",
    "'a\r\n b'",
    'a\tb',
    'a: b\tc',
    'a:\tb',
    'a: \tb',
    '\ta: b',
    'a:\n\tb: c',
    'a:\n  \tb: c',
    '- \ta',
    '-\ta',
    '[\ta]',
    '{\ta: b}',
    '"\ta"',
    '\t',
    'a: b\t',
    'a: b \t# c',
    '@a',
    '`a',
    '%a',
    ',a',
    '|a',
    '>a',
    'a: @b',
    'a: `b',
    'a: %b',
    '- @a',
    '[@a]',
    'a,b',
    'a[b]',
    'a{b}',
    'a]',
    'a}',
    ']',
    '}',
    '[a]b',
    '{a}b',
    '"a"b',
    '"a" b',
    "'a'b",
    '"a":b',
    '"a" : b',
    '[a]x: b',
    'a: "b" c',
    'a: [b] c',
    'a: {b: c} d',
    'a: b: c',
    'a: - b',
    '- a: b\n  c: d',
    '- a: b\n c: d',
    '- a: b\n   c: d',
    '- - a\n  - b',
    '-\n  a',
    '-\n- a',
    '- a\n-',
    'a:\n  -\n  - b',
    '? - a\n: - b',
    '? a\n  b\n: c',
    '? |\n  a\n: b',
    '? a: b\n: c',
    '?\n- a',
    'a: b\n? c\n: d',
    '? a\n:',
    '?a',
    '? a\n? a',
    '? a: b',
    'a: b\n  c: d',
    'a: b\n- c',
    '- a\nb: c',
    'a:\n- b\nc: d',
    'a:\n  b\nc: d',
    'a\n  b: c',
    'a: b\n\n\nc: d',
    'a:    \n  b',
    'a: b\n...',
    'a: b\n---',
    'a: b\n--- c',
    'a: b\n---c: d',
    '- a\n---\n- b',
    'a: b\n %c',
    "a: 'b\n---\nc'",
    'a: "b\n---\nc"',
    'a: "b\n...\nc"',
    'a: |\n  b\n---\n',
    '"a\n---"',
    'key: value\n  # c\n',
    '\uFEFFa',
    '\uFEFF\uFEFFa',
    'a\uFEFF',
    '\uFEFF',
    '\uFEFF# c\na',
    '\uFEFF---\na',
    '\uFEFF%YAML 1.2\n---\na',
    'a\rb',
    'a: b\r\nc: d\r\n',
    'a: b\rc: d',
    '- a\r\n- b\r\n',
    '"a\r\nb"',
    '\r\n',
    '\r',
    'a: \u0085b',
    'a: b\u2028c',
    '\u00a0a: b',
    'a:\u00a0b',
    'a\u0000b',
    'a: \u0007',
    '"\u0007"',
    '\u007f',
    '"\u0085"',
    'a: 😀',
    '😀: a',
    '- 😀\n- 😀😀',
    '"😀\\u00e9😀"',
    '[😀, 😀: 😀]',
    '{😀: 😀}',
    '# 😀\na: 😀 # 😀',
    '|\n  😀\n  😀\n',
    '😀😀😀: [😀, &😀 😀, *😀]',
    '!😀 a',
    '"\u{10FFFF}"',
    '"😀\\x41"',
    '😀 a: b\n😀 a: c',
    'a: "😀\n  b"',
    "'😀\n\n  😀'",
    '😀\n  😀: a',
    '😀: "',
    '[😀',
    '{😀',
    '😀: [',
    'é: é',
    'ａ: ｂ',
    '__proto__: 1',
    '__proto__: {a: 1}',
    '"__proto__": 1',
    'constructor: 1',
    'toString: 1',
    '<<: {a: 1}',
    'a: 1\n<<: {a: 2}',
    '1: a\n0: b\n-1: c\nb: d\n2: e',
    '10: a\n9: b\n01: c',
    '4294967295: a\n4294967294: b',
    '1.5: a\n1e3: b\n0x10: c',
    'null: a\n"": b',
    'true: a\nfalse: b',
    '.inf: a\n-.inf: b',
    '[a]: b\n{c: d}: e',
    '!!map a',
    '!!seq a',
    'a: !!set {b}\nc: !!set d',
    'a: !!omap [b: 1]\nc: !!omap d',
    'a: !!pairs [b: 1]\nc: !!pairs d',
    '!!set {a: 1}',
    '!!set {a: ~, b: null}',
    '!!set {a: !!null ~}',
    '!!set\n? a\n? b\n',
    '!!omap [a: 1, a: 2]',
    '!!omap [a: 1, b: 2]',
    '!!omap [{a: 1, b: 2}]',
    '!!omap [a, b]',
    '!!omap [.nan: 1, .NaN: 2]',
    '!!pairs [a, {b: c}]',
    '!!omap\n- a: 1\n- b: 2\n',
    '!!pairs\n- a: 1\n  b: 2\n',
    '!!timestamp 2001-12-14t21:59:43.10-05:00',
    '!!timestamp 2001-12-14 21:59:43.10 -5',
    '!!timestamp 2001-12-14 21:59:43.10 Z',
    '!!timestamp 2001-12-14T21:59:43',
    '!!timestamp 2001-12-145',
    '!!timestamp 2001-1-1',
    '!!timestamp x',
    '!!timestamp 2001-12-14 21:59:43. Z',
    '!!timestamp 2001-12-14 21:59:43 +12:30',
    '!!timestamp 2001-12-14 21:59:43 +123',
    '!!binary',
    '!!binary |\n  aGk=\n',
    'a: &a {x: 1}\nb:\n  !!merge <<: *a\n  y: 2',
    'b:\n  !!merge <<: [{x: 1}, {x: 2, z: 3}]\n  x: 0',
    '!!merge <<: 1',
    '!!merge <<: *nope',
    'a: !!merge <<',
    '{!!merge <<: {1: a, null: b}}',
    'a: &a !!set {x}\nb: *a',
    '[a, [b]]: c',
    '{a: [b]}: c',
    '? [a, b]\n: c',
    '? {a: b, c: [d]}\n: e',
    '&x [a]: b\n*x : c',
    'a: 1\nA: 2',
];

const LONG = [
    `a: ${'x'.repeat(5000)}`,
    `"${'y'.repeat(3000)}": 1`,
    `${'k'.repeat(1030)}: v`,
    `${'k'.repeat(1020)}: v`,
    `[${'k'.repeat(1030)}: v]`,
    `? ${'k'.repeat(1030)}\n: v`,
    `a: "${'\\u00e9'.repeat(500)}"`,
    `a: |\n${'  line\n'.repeat(500)}`,
    `a: >\n${'  word word\n\n'.repeat(300)}`,
    `${Array.from({ length: 500 }, (_, i) => `k${i}: v${i}`).join('\n')}\n`,
    `${Array.from({ length: 300 }, (_, i) => `- ${i}`).join('\n')}\n`,
    `[${Array.from({ length: 500 }, (_, i) => String(i)).join(', ')}]`,
    `a: ${'😀'.repeat(2000)}`,
    `a: "${'😀'.repeat(2000)}`,
    `${'# comment\n'.repeat(200)}a: b`,
    `a: &x [${'1, '.repeat(50)}1]\n${Array.from({ length: 50 }, (_, i) => `b${i}: *x`).join('\n')}\n`,
];

function billionLaughs(levels, width) {
    const lines = ['a0: &a0 [x]'];
    for (let level = 1; level < levels; level += 1) {
        lines.push(
            `a${level}: &a${level} [${Array(width)
                .fill(`*a${level - 1}`)
                .join(', ')}]`,
        );
    }
    return `${lines.join('\n')}\n`;
}

function nesting() {
    const cases = [];
    for (const depth of [1, 2, 10, 50, 100, 200, 500, 1000, 1400, 1500, 3000]) {
        cases.push([`flow-seq-${depth}`, `${'['.repeat(depth)}a${']'.repeat(depth)}`]);
        cases.push([`flow-map-${depth}`, `${'{a: '.repeat(depth)}b${'}'.repeat(depth)}`]);
        cases.push([`flow-seq-open-${depth}`, '['.repeat(depth)]);
    }
    for (const depth of [1, 2, 10, 50, 100, 200, 1000, 1500, 3000]) {
        if (depth <= 200) {
            cases.push([
                `block-map-dedent-${depth}`,
                `${Array.from({ length: depth }, (_, i) => `${' '.repeat(i)}k${i}:`).join('\n')} v\ntop: x\n`,
            ]);
            cases.push([
                `block-map-${depth}`,
                `${Array.from({ length: depth }, (_, i) => `${' '.repeat(i)}k:`).join('\n')} v\n`,
            ]);
        }
        if (depth <= 200) {
            cases.push([
                `block-seq-${depth}`,
                `${Array.from({ length: depth }, (_, i) => `${'  '.repeat(i)}-`).join('\n')} v\n`,
            ]);
        }
        cases.push([`compact-seq-${depth}`, `${'- '.repeat(depth)}v\n`]);
        if (depth > 1500) {
            continue;
        }
        cases.push([`compact-seq-dedent-${depth}`, `${'- '.repeat(depth)}v\n- w\n`]);
        // The package's toJS stringifies each nested collection key again at every level, so stay shallow.
        if (depth <= 100) {
            cases.push([`explicit-key-${depth}`, `${'? '.repeat(depth)}a\n: b\n`]);
        }
    }
    cases.push(['laughs-small', billionLaughs(3, 3)]);
    cases.push(['laughs-10x10', billionLaughs(10, 10)]);
    cases.push(['laughs-4x5', billionLaughs(4, 5)]);
    cases.push(['laughs-3x10', billionLaughs(3, 10)]);
    cases.push(['alias-scalar-200', `a: &a x\nb: [${Array(200).fill('*a').join(', ')}]`]);
    cases.push(['alias-scalar-100', `a: &a x\nb: [${Array(99).fill('*a').join(', ')}]`]);
    cases.push(['alias-scalar-101', `a: &a x\nb: [${Array(100).fill('*a').join(', ')}]`]);
    cases.push(['alias-empty-map', `a: &a {}\nb: [${Array(300).fill('*a').join(', ')}]`]);
    return cases;
}

// Every scalar of the suite under the YAML 1.1 schema, which `%YAML 1.1` selects.
const YAML11 = [
    'yes',
    'no',
    'on',
    'off',
    'y',
    'n',
    'Y',
    'N',
    'Yes',
    'NO',
    'On',
    'OFF',
    'true',
    'False',
    '0b101',
    '-0b1_0',
    '+0b',
    '0b',
    '010',
    '-017',
    '0_7',
    '08',
    '0o7',
    '1_000',
    '-1_0',
    '+1',
    '0x_1F',
    '-0x1f',
    '0x',
    '1.5',
    '1_0.5',
    '.5',
    '.',
    '-.',
    '+._',
    '1.',
    '1e3',
    '1E+3',
    'e3',
    '.e3',
    '1_0e1',
    '1.0_0e-1',
    '.inf',
    '-.Inf',
    '.nan',
    '12:30',
    '-1:30',
    '1:2:3',
    '190:20:30',
    '1:60',
    '1:5_0',
    '20:30.15',
    '1:30.',
    '-1_0:20.5_0',
    '2001-12-14',
    '2001-12-14t21:59:43.10-05:00',
    '2001-12-14 21:59:43.10 -5',
    '2001-12-15 2:59:43.10',
    '2002-12-14x',
    '<<',
    '~',
    'null',
    '',
    '!!int 010',
    '!!int 0b11',
    '!!int 1:30',
    '!!int x',
    '!!float 1:30.5',
    '!!float 1',
    '!!float x',
    '!!bool yes',
    '!!bool x',
    '!!timestamp 2001-12-14',
    '!!timestamp x',
    '!!merge <<',
    '!!merge x',
    '!!binary aGk=',
    '!!null x',
    '!!str yes',
    '!!set [a]',
    '!!omap {a: 1}',
    '!!set {a, b}',
    '!!omap [a: 1]',
    '!!pairs [a: 1]',
    '!!foo x',
    '!!map a',
].map((value) => `%YAML 1.1\n---\n${value}\n`);
YAML11.push(
    '%YAML 1.1\n---\na: &a {x: 1, y: 2}\nb:\n  <<: *a\n  y: 3\n',
    '%YAML 1.1\n---\nb:\n  <<: [{x: 1}, {x: 2, z: 3}]\n  x: 0\n',
    '%YAML 1.1\n---\n{<<: {a: 1}, "<<": 2}\n',
    '%YAML 1.1\n---\n<<: 1\n',
    '%YAML 1.1\n---\n- <<\n- <<: x\n',
    '%YAML 1.1\n---\nyes: 1\ntrue: 2\n',
    '%YAML 1.1\n---\n010: a\n8: b\n',
    '%YAML 1.1\n---\na\n---\nyes\n',
    '%YAML 1.1\n---\na\n...\n%YAML 1.2\n---\nyes\n',
    '%YAML 1.1\n%YAML 1.2\n---\nyes\n',
    '%YAML 1.1 x\n---\nyes\n',
    '%YAML 1.3\n---\nyes\n',
);

// ---------------------------------------------------------------------------------------------------------------
// Lock- and manifest-shaped documents

function HEX(seed) {
    const next = generator(seed);
    let out = '';
    while (out.length < 64) {
        out += (next() >>> 4).toString(16).padStart(7, '0');
    }
    return out.slice(0, 64);
}

const LOCK_EMPTY = [
    'lockfileVersion: 1',
    'registryOrigin: null',
    `manifestDependencySha256: "${HEX(1)}"`,
    'root:',
    '  canonicalIri: "https://example.org/onto/"',
    '  alias: "@acme/onto"',
    'directDependencies: []',
    'aliasMappings: []',
    'packages: []',
    'toolchain:',
    '  validator:',
    '    version: "1.0.0"',
    `    sha256: "${HEX(2)}"`,
    '  reasoner:',
    '    version: "0.3.0"',
    `    sha256: "${HEX(3)}"`,
    'counts:',
    '  directDependencies: 0',
    '  aliasMappings: 0',
    '  packages: 0',
    '  edges: 0',
    '',
].join('\n');

const LOCK_FULL = [
    'lockfileVersion: 1',
    'registryOrigin: "https://registry.example.org"',
    `manifestDependencySha256: "${HEX(4)}"`,
    'root:',
    '  canonicalIri: "https://example.org/onto/"',
    '  alias: "@acme/onto"',
    'directDependencies:',
    '  - identifier: "@acme/base"',
    '    requested: "^1.0.0"',
    '    canonicalIri: "https://example.org/base/"',
    '    version: "1.2.0"',
    `    archiveSha256: "${HEX(5)}"`,
    '  - identifier: "https://example.org/util/"',
    '    requested: "~2.0.0"',
    '    canonicalIri: "https://example.org/util/"',
    '    version: "2.0.3"',
    `    archiveSha256: "${HEX(6)}"`,
    'aliasMappings:',
    '  - alias: "@acme/base"',
    '    canonicalIri: "https://example.org/base/"',
    'packages:',
    '  - canonicalIri: "https://Example.ORG/leaf#"',
    '    version: "1.0.0-rc.1+build.5"',
    `    archiveSha256: "${HEX(7)}"`,
    '    dependencies: []',
    '  - canonicalIri: "https://example.org/base/"',
    '    version: "1.2.0"',
    `    archiveSha256: "${HEX(5)}"`,
    '    dependencies:',
    '      - requested: ">=1.0.0-rc.1"',
    '        canonicalIri: "https://Example.ORG/leaf#"',
    '        version: "1.0.0-rc.1+build.5"',
    `        archiveSha256: "${HEX(7)}"`,
    '      - requested: "^2.0.0"',
    '        canonicalIri: "https://example.org/util/"',
    '        version: "2.0.3"',
    `        archiveSha256: "${HEX(6)}"`,
    '  - canonicalIri: "https://example.org/util/"',
    '    version: "2.0.3"',
    `    archiveSha256: "${HEX(6)}"`,
    '    dependencies: []',
    'toolchain:',
    '  validator:',
    '    version: "1.0.0"',
    `    sha256: "${HEX(2)}"`,
    '  reasoner:',
    '    version: "0.3.0"',
    `    sha256: "${HEX(3)}"`,
    'counts:',
    '  directDependencies: 2',
    '  aliasMappings: 1',
    '  packages: 3',
    '  edges: 2',
    '',
].join('\n');

const MANIFEST = [
    'schemaVersion: 1',
    'canonicalIri: "https://example.test/ontology/notes#"',
    'alias: "@acme/notes"',
    'ownedIriPrefixes: ["https://example.test/ontology/notes#", "urn:acme:notes:"]',
    'title: "Notes ontology"',
    'description: "A portable manifest fixture."',
    'registry: "HTTPS://REGISTRY.EXAMPLE.TEST:443/"',
    'sources: { ontology: [ontology, imports/shared.ttl], shapes: [shapes], competencyQuestions: [questions] }',
    'citationRoots: { repository: ".", shared: ../shared-citations }',
    'dependencies:',
    '  "https://example.test/ontology/vocab": "~3.4.0"',
    '  "@erden/core": "^1.2.0"',
    '',
].join('\n');

const MANIFEST_BLOCK = [
    '# Erden project manifest',
    'schemaVersion: 1',
    'canonicalIri: https://example.test/ontology/notes#',
    "alias: '@acme/notes'",
    'ownedIriPrefixes:',
    '  - https://example.test/ontology/notes#   # main',
    '  - urn:acme:notes:',
    'title: >-',
    '  Notes',
    '  ontology',
    'description: |',
    '  A portable manifest fixture.',
    '  Second line: with colon.',
    'sources:',
    '  ontology:',
    '    - ontology',
    '    - imports/shared.ttl',
    '  shapes: [shapes]',
    'dependencies:',
    '  ? "https://example.test/ontology/vocab"',
    '  : "~3.4.0"',
    '  "@erden/core": ^1.2.0',
    'lint:',
    '  rules: { naming: error, labels: warn }',
    '',
].join('\n');

function textMutations(label, text) {
    const cases = [];
    function add(name, value) {
        cases.push([`${label}/${name}`, value]);
    }
    const lines = text.slice(0, -1).split('\n');
    function join(items) {
        return `${items.join('\n')}\n`;
    }
    const firstKey = lines[0].split(':')[0];
    add('canonical', text);
    add('bom', `\uFEFF${text}`);
    add('crlf', text.replaceAll('\n', '\r\n'));
    add('cr', text.replaceAll('\n', '\r'));
    add('no-final-newline', text.slice(0, -1));
    add('extra-final-newline', `${text}\n`);
    add('leading-newline', `\n${text}`);
    add('document-start', `---\n${text}`);
    add('document-start-inline', `--- ${text}`);
    add('document-end', `${text}...\n`);
    add('document-end-start', `${text}...\n---\n`);
    add('directive', `%YAML 1.2\n---\n${text}`);
    add('directive-1.1', `%YAML 1.1\n---\n${text}`);
    add('directive-no-start', `%YAML 1.2\n${text}`);
    add('tag-directive', `%TAG ! tag:example.com,2000:\n---\n${text}`);
    add('second-document', `${text}---\n${text}`);
    add('third-document', `${text}---\na\n---\nb\n`);
    add('empty-second-document', `${text}---\n`);
    add('comment-first', `# lock\n${text}`);
    add('comment-first-blank', `# lock\n\n${text}`);
    add('comment-last', `${text}# end\n`);
    add('comment-after-value', text.replace('\n', ' # x\n'));
    add('comment-no-space', text.replace('\n', '# x\n'));
    add('comment-indented', text.replace('\n', '\n  # x\n'));
    add('leading-space', ` ${text}`);
    add('tab-in-value', text.replace(': ', ':\t'));
    add('tab-indent-first', `\t${text}`);
    add(
        'flow-mapping-root',
        `{${lines.filter((line) => !line.startsWith(' ') && !line.startsWith('-')).join(', ')}}\n`,
    );
    add('flow-mapping-root-multiline', `{\n${lines.filter((line) => !line.startsWith(' ')).join(',\n')}\n}\n`);
    add('as-json', `${JSON.stringify(YAML.parse(text))}\n`);
    add('as-json-pretty', `${JSON.stringify(YAML.parse(text), null, 2)}\n`);
    add('as-json-pretty-crlf', `${JSON.stringify(YAML.parse(text), null, 2).replaceAll('\n', '\r\n')}\r\n`);
    add('as-yaml', YAML.stringify(YAML.parse(text)));
    add('extra-key', `${text}extra: 1\n`);
    add('proto-key', `${text}__proto__: 1\n`);
    add('duplicate-key', `${text}${firstKey}: {}\n`);
    add('anchor-alias', `${text.replace(':\n', ': &r\n')}again: *r\n`);
    add('alias-unknown', `${text}again: *r\n`);
    add('tag-str', text.replace(': ', ': !!str '));
    add('tag-custom', text.replace(': ', ': !x '));
    add('tag-key', `!!str ${text}`);
    add('complex-key', text.replace(`${firstKey}:`, `? ${firstKey}\n:`));
    add('non-string-key', `${text}1: x\n`);
    add('flow-key', `${text}[a]: x\n`);
    add('empty-flow-spaced', text.replaceAll(': []', ': [ ]'));
    add('empty-flow-map', text.replaceAll(': []', ': {}'));
    add('empty-block-null', text.replaceAll(': []', ':'));
    add('flow-seq-trailing-comma', text.replaceAll(': []', ': [,]'));
    add('nul-byte', text.replace(':', '\u0000:'));
    add('non-bmp-values', text.replaceAll('"1', '"😀1'));
    add('non-bmp-keys', text.replaceAll('version', 've😀rsion'));
    add('non-bmp-comment', text.replaceAll('\n', ' # 😀\n'));
    for (let index = 0; index < lines.length; index += 1) {
        const line = lines[index];
        function at(replacement) {
            return join([...lines.slice(0, index), ...replacement, ...lines.slice(index + 1)]);
        }
        add(`line-${index}/delete`, at([]));
        add(`line-${index}/duplicate`, at([line, line]));
        if (index + 1 < lines.length) {
            add(
                `line-${index}/swap`,
                join([...lines.slice(0, index), lines[index + 1], line, ...lines.slice(index + 2)]),
            );
        }
        add(`line-${index}/indent+1`, at([` ${line}`]));
        add(`line-${index}/indent+2`, at([`  ${line}`]));
        if (line.startsWith(' ')) {
            add(`line-${index}/indent-1`, at([line.slice(1)]));
            add(`line-${index}/indent-tab`, at([`\t${line.trimStart()}`]));
            add(`line-${index}/indent-tab-after`, at([`${line.match(/^ */u)[0]}\t${line.trimStart()}`]));
        }
        add(`line-${index}/trailing-space`, at([`${line} `]));
        add(`line-${index}/trailing-tab`, at([`${line}\t`]));
        add(`line-${index}/trailing-comment`, at([`${line} # c`]));
        add(`line-${index}/comment-before`, at([`${line.match(/^ */u)[0]}# c`, line]));
        add(`line-${index}/blank-after`, at([line, '']));
        add(`line-${index}/spaced-colon`, at([line.replace(': ', '  : ')]));
        add(`line-${index}/no-space-colon`, at([line.replace(': ', ':')]));
        const quoted = /^(\s*(?:- )?[A-Za-z0-9]+: )"(.*)"$/u.exec(line);
        if (quoted !== null) {
            const inner = JSON.parse(`"${quoted[2]}"`);
            add(`line-${index}/single`, at([`${quoted[1]}'${inner.replaceAll("'", "''")}'`]));
            add(`line-${index}/plain`, at([`${quoted[1]}${inner}`]));
            add(`line-${index}/flow-seq`, at([`${quoted[1]}["${quoted[2]}"]`]));
            add(`line-${index}/literal`, at([`${quoted[1]}|-`, `${line.match(/^ */u)[0]}  ${inner}`]));
            add(`line-${index}/folded`, at([`${quoted[1]}>`, `${line.match(/^ */u)[0]}  ${inner}`]));
            add(`line-${index}/unterminated`, at([`${quoted[1]}"${quoted[2]}`]));
            add(
                `line-${index}/split`,
                at([`${quoted[1]}"${quoted[2].slice(0, 3)}`, `${line.match(/^ */u)[0]}  ${quoted[2].slice(3)}"`]),
            );
        }
        const keyed = /^(\s*(?:- )?)([A-Za-z0-9]+)(:.*)$/u.exec(line);
        if (keyed !== null) {
            add(`line-${index}/quoted-key`, at([`${keyed[1]}"${keyed[2]}"${keyed[3]}`]));
            add(`line-${index}/single-key`, at([`${keyed[1]}'${keyed[2]}'${keyed[3]}`]));
            add(`line-${index}/anchor`, at([`${keyed[1]}${keyed[2]}: &a${index}${keyed[3].slice(1)}`]));
        }
    }
    return cases;
}

function truncations(label, text, step) {
    const cases = [];
    for (let end = 0; end < text.length; end += step) {
        cases.push([`${label}/truncate-${end}`, text.slice(0, end)]);
    }
    return cases;
}

function flips(label, text, count, seed) {
    const next = generator(seed);
    const alphabet = ' \n\t\r:-#"\'[]{},&*!|>%@`?0aZ\\.~😀';
    const chars = [...text];
    const pieces = [...alphabet];
    const cases = [];
    for (let index = 0; index < count; index += 1) {
        const copy = [...chars];
        const n = 1 + (next() % 3);
        for (let flip = 0; flip < n; flip += 1) {
            const position = next() % copy.length;
            const kind = next() % 4;
            const piece = pieces[next() % pieces.length];
            if (kind === 0) {
                copy.splice(position, 1);
            } else if (kind === 1) {
                copy.splice(position, 0, piece);
            } else {
                copy[position] = piece;
            }
        }
        cases.push([`${label}/flip-${index}`, copy.join('')]);
    }
    return cases;
}

// ---------------------------------------------------------------------------------------------------------------

const corpus = [];
SUITE.forEach((text, index) => corpus.push([`suite/${index}`, text]));
SUITE.forEach((text, index) => {
    if (text.includes('\n')) {
        corpus.push([`suite-crlf/${index}`, text.replaceAll('\n', '\r\n')]);
    }
});
SUITE.forEach((text, index) => corpus.push([`suite-in-map/${index}`, `k:\n  ${text.replaceAll('\n', '\n  ')}\n`]));
SUITE.forEach((text, index) => corpus.push([`suite-in-seq/${index}`, `- ${text.replaceAll('\n', '\n  ')}\n`]));
SUITE.forEach((text, index) => corpus.push([`suite-in-flow/${index}`, `[${text}]`]));
LONG.forEach((text, index) => corpus.push([`long/${index}`, text]));
YAML11.forEach((text, index) => corpus.push([`yaml11/${index}`, text]));
corpus.push(...nesting());
for (const [label, text] of [
    ['lock-empty', LOCK_EMPTY],
    ['lock-full', LOCK_FULL],
    ['manifest', MANIFEST],
    ['manifest-block', MANIFEST_BLOCK],
]) {
    corpus.push(...textMutations(label, text));
}
corpus.push(...truncations('lock-empty', LOCK_EMPTY, 1));
corpus.push(...truncations('lock-full', LOCK_FULL, 5));
corpus.push(...truncations('manifest', MANIFEST, 1));
corpus.push(...truncations('manifest-block', MANIFEST_BLOCK, 1));
corpus.push(...truncations('lock-full-crlf', LOCK_FULL.replaceAll('\n', '\r\n'), 9));
corpus.push(...flips('lock-full', LOCK_FULL, 400, 11));
corpus.push(...flips('lock-empty', LOCK_EMPTY, 300, 12));
corpus.push(...flips('manifest', MANIFEST, 300, 13));
corpus.push(...flips('manifest-block', MANIFEST_BLOCK, 300, 14));
corpus.push(...flips('suite-mix', SUITE.slice(0, 300).join('\n'), 60, 15));

// Inputs derived from a base document are stored as one splice of it: the UTF-16 lengths of the common prefix and
// suffix, and the text between them.
const BASES = {
    'lock-empty': LOCK_EMPTY,
    'lock-full': LOCK_FULL,
    'lock-full-crlf': LOCK_FULL.replaceAll('\n', '\r\n'),
    manifest: MANIFEST,
    'manifest-block': MANIFEST_BLOCK,
};
function isLow(code) {
    return code >= 0xdc00 && code <= 0xdfff;
}
function splice(base, text) {
    let prefix = 0;
    const max = Math.min(base.length, text.length);
    while (prefix < max && base.charCodeAt(prefix) === text.charCodeAt(prefix)) {
        prefix += 1;
    }
    if (prefix > 0 && isLow(text.charCodeAt(prefix))) {
        prefix -= 1;
    }
    let suffix = 0;
    while (
        suffix < max - prefix &&
        base.charCodeAt(base.length - 1 - suffix) === text.charCodeAt(text.length - 1 - suffix)
    ) {
        suffix += 1;
    }
    if (suffix > 0 && isLow(text.charCodeAt(text.length - suffix))) {
        suffix -= 1;
    }
    return { prefix, suffix, middle: text.slice(prefix, text.length - suffix) };
}

// The repository audit refuses email addresses outside the reserved example domains, home directory paths and
// private IPv4 addresses; random flips can spell one, so such inputs are left out.
const EMAIL =
    /(?<![A-Za-z0-9._%+-])[A-Za-z0-9._%+-]{1,64}@[A-Za-z0-9-]{1,63}(?:\.[A-Za-z0-9-]{1,63}){0,8}\.[A-Za-z]{2,24}(?![A-Za-z])/gu;
const ANONYMOUS_EMAIL =
    /^(?:no-?reply@.+|.+@users\.noreply\.github\.com|.+@(?:[a-z0-9-]+\.)*(?:example(?:\.com|\.org|\.net)?|invalid|test|localhost))$/iu;
const PRIVATE =
    /(?:\/home\/|\/Users\/|(?<![\d.])(?:10|192\.168|172\.(?:1[6-9]|2\d|3[01])|100\.(?:6[4-9]|[7-9]\d|1[01]\d|12[0-7]))\.\d)/u;
function publishable(text) {
    return !PRIVATE.test(text) && [...text.matchAll(EMAIL)].every(([hit]) => ANONYMOUS_EMAIL.test(hit));
}

const out = corpus
    .filter(([, text]) => publishable(text))
    .map(([label, text]) => {
        const result = capture(label, text);
        const family = label.split('/')[0];
        if (family in BASES) {
            delete result.text;
            result.base = family;
            result.splice = splice(BASES[family], text);
        }
        return result;
    });
// JSONL: a header with the base documents, then one case per line.
const target = join(here, '../tests/goldens/yaml.jsonl');
const lines = [JSON.stringify({ yaml: '2.9.1', bases: BASES }), ...out.map((item) => JSON.stringify(item))];
writeFileSync(target, `${lines.join('\n')}\n`);
console.log(`wrote ${out.length} cases to ${target}`);
