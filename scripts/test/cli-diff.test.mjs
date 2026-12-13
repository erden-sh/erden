// bench/cli/diff.mjs's comparisons: an unordered query answer (bench/cli/unordered.mjs) and a case's verdict with the
// deliberate divergences (bench/cli/verdict.mjs).
import assert from 'node:assert/strict';
import { test } from 'node:test';

import { sameUnordered } from '../../bench/cli/unordered.mjs';
import { parseDivergences, settle, StdoutDifference } from '../../bench/cli/verdict.mjs';

function same(left, right, format) {
    return sameUnordered(Buffer.from(left, 'utf8'), Buffer.from(right, 'utf8'), format);
}

test('an unordered CSV answer is compared by its records, not its physical lines', () => {
    assert.ok(same('s,n\r\na,1\r\nb,2\r\n', 's,n\r\nb,2\r\na,1\r\n', 'csv'));
    assert.ok(same('x\r\n"a\nb"\r\n"c\nd"\r\n', 'x\r\n"c\nd"\r\n"a\nb"\r\n', 'csv'));
    // Both field values change, while the multiset of physical lines stays the same.
    assert.ok(!same('x\r\n"a\nb"\r\n"c\nd"\r\n', 'x\r\n"a\nd"\r\n"c\nb"\r\n', 'csv'));
    // The header is compared exactly, not as a record.
    assert.ok(!same('s\r\na\r\nb\r\n', 'a\r\ns\r\nb\r\n', 'csv'));
    assert.ok(!same('s,n\r\na,1\r\nb,2\r\n', 's,n\r\na,1\r\na,1\r\n', 'csv'));
});

test('an unordered answer keeps its terminators and line endings', () => {
    assert.ok(!same('s,n\r\na,1\r\nb,2\r\n', 's,n\r\nb,2\r\na,1', 'csv'));
    assert.ok(!same('s,n\r\na,1\r\nb,2\r\n', 's,n\n', 'csv'));
    assert.ok(!same('?s\n<a>\n<b>\n', '?s\n<b>\n<a>', 'tsv'));
    assert.ok(same('?s\n<a>\n<b>\n', '?s\n<b>\n<a>\n', 'tsv'));
});

test('an output that does not parse in its format is compared byte for byte', () => {
    // An unclosed quote, a bare LF between records, a quote in an unquoted field.
    for (const [left, right] of [
        ['x\r\n"a\r\nb\r\n', 'x\r\nb\r\n"a\r\n'],
        ['x\na\nb\n', 'x\nb\na\n'],
        ['x\r\na"b\r\nc\r\n', 'x\r\nc\r\na"b\r\n'],
    ]) {
        assert.ok(!same(left, right, 'csv'), JSON.stringify(left));
        assert.ok(same(left, left, 'csv'));
    }
    assert.ok(same('{"head":', '{"head":', 'sparql-json'));
    assert.ok(!same('not json\n', 'json not\n', 'sparql-json'));
    // A table whose row count does not match its rows.
    assert.ok(!same('?s\n<a>\n<b>\n3 rows\n', '?s\n<b>\n<a>\n3 rows\n', 'table'));
});

test('SPARQL JSON results compare their bindings as a multiset and the rest exactly', () => {
    const a = '{"s":{"type":"uri","value":"a"}}';
    const b = '{"s":{"type":"uri","value":"b"}}';
    function results(bindings, vars = '["s"]', tail = '\n') {
        return `{"head":{"vars":${vars}},"results":{"bindings":[${bindings.join(',')}]}}${tail}`;
    }
    assert.ok(same(results([a, b]), results([b, a]), 'sparql-json'));
    assert.ok(!same(results([a, b]), results([a, a]), 'sparql-json'));
    assert.ok(!same(results([a, b]), results([b, a], '["t"]'), 'sparql-json'));
    assert.ok(!same(results([a, b]), results([b, a], '["s"]', ''), 'sparql-json'));
    // Only the order of the bindings is free: keys, whitespace and escapes are compared byte for byte.
    const swappedKeys = '{"s":{"value":"b","type":"uri"}}';
    assert.ok(!same(results([a, b]), results([swappedKeys, a]), 'sparql-json'));
    assert.ok(!same(results([a, b]), results([b, a], '[ "s" ]'), 'sparql-json'));
    assert.ok(
        !same(
            `{"head":{"vars":["s"]},"results":{"bindings":[${a}]}}\n`,
            `{"results":{"bindings":[${a}]},"head":{"vars":["s"]}}\n`,
            'sparql-json',
        ),
    );
    const e = '{"s":{"type":"literal","value":"é"}}';
    const escaped = '{"s":{"type":"literal","value":"\\u00e9"}}';
    assert.ok(!same(results([a, e]), results([escaped, a]), 'sparql-json'));
    // Pretty-printed results, and a binding holding a comma, a bracket and a quote.
    const odd = '{"s":{"type":"literal","value":"x, ] \\" ["}}';
    function pretty(bindings) {
        return `{\n  "head": {"vars": ["s"]},\n  "results": {"bindings": [\n    ${bindings.join(',\n    ')}\n  ]}\n}\n`;
    }
    assert.ok(same(pretty([a, odd, b]), pretty([odd, b, a]), 'sparql-json'));
    assert.ok(!same(pretty([a, odd, b]), pretty([odd, b, b]), 'sparql-json'));
    // Two bindings arrays, or none, have no unordered form.
    assert.ok(!same('{"results":{"bindings":[1,2]}}', '{"results":{"bindings":[2,1]}}\n', 'sparql-json'));
    assert.ok(!same('{"head":{},"boolean":true}\n', '{"boolean":true,"head":{}}\n', 'sparql-json'));
    // A repeated key has no unordered form.
    const repeated = '{"s":{"type":"uri","value":"a","value":"c"}}';
    assert.ok(!same(results([repeated, b]), results([b, repeated]), 'sparql-json'));
});

test("the CLI's table compares its rows as a multiset and its header and footer exactly", () => {
    function table(rows, footer = 'Complete\n') {
        return `?s   | ?n\n${rows.join('')}${String(rows.length)} row${rows.length === 1 ? '' : 's'}\n${footer}`;
    }
    assert.ok(same(table(['<a> | 1\n', '<b> | 2\n']), table(['<b> | 2\n', '<a> | 1\n']), 'table'));
    assert.ok(!same(table(['<a> | 1\n', '<b> | 2\n']), table(['<b> | 1\n', '<a> | 2\n']), 'table'));
    assert.ok(!same(table(['<a> | 1\n']), table(['<a> | 1\n'], 'Incomplete\n'), 'table'));
});

const APPROVED = { node: Buffer.from('n\r\n,\r\n'), native: Buffer.from('n\r\n1\r\n') };

function stdouts(node = APPROVED.node, native = APPROVED.native) {
    return { node: [Buffer.from(node)], native: [Buffer.from(native)] };
}

test('a listed divergence passes only with its two approved standard outputs and nothing else different', () => {
    const stdout = new StdoutDifference('case #1: stdout differs');
    const failures = [];
    assert.equal(settle('case', [stdout], APPROVED, failures, stdouts()), 'DIVERGES');
    assert.deepEqual(failures, []);
    for (const fatal of [
        'case: the front tried to start the Node.js CLI in a --no-hand-off case',
        'case #1: status 0 != 97',
        'case #1: stderr differs',
        'case: project files differ',
        'case: the front answered as node, expected native',
    ]) {
        const counted = [];
        assert.equal(settle('case', [stdout, fatal], APPROVED, counted, stdouts()), 'DIFF', fatal);
        assert.equal(counted.length, 1);
        assert.ok(counted[0].startsWith(fatal));
    }
    // Empty, altered or swapped standard output on either side, identical outputs, or no runs to check.
    for (const [node, native] of [
        ['n\r\n,\r\n', ''],
        ['n\r\n,\r\n', 'n\r\n2\r\n'],
        ['n\r\n,\r\n', 'n\r\n1\n'],
        ['', 'n\r\n1\r\n'],
        ['n\r\n1\r\n', 'n\r\n,\r\n'],
        ['n\r\n1\r\n', 'n\r\n1\r\n'],
    ]) {
        const counted = [];
        const differences = node === native ? [] : [stdout];
        assert.equal(settle('case', differences, APPROVED, counted, stdouts(node, native)), 'DIFF', node + native);
        assert.match(counted.join('\n'), /stdout is not the approved one/u);
    }
    assert.equal(settle('case', [stdout], APPROVED, [], { node: [], native: [] }), 'DIFF');
    const unlisted = [];
    assert.equal(settle('case', [stdout], undefined, unlisted), 'DIFF');
    assert.deepEqual(unlisted, ['case #1: stdout differs']);
    assert.equal(settle('case', [], undefined, []), 'same');
});

test('a divergences.md entry gives both approved outputs exactly', () => {
    function entry(blocks) {
        return `# Divergences\n\n<!--\n## example\n-->\n\n## case\n\nWhy.\n\n${blocks}`;
    }
    const node = '```node-stdout crlf\nn\n,\n```\n';
    const native = '```native-stdout lf\nn\n1\n```\n';
    const parsed = parseDivergences(entry(`${node}\n${native}`));
    assert.deepEqual([...parsed.keys()], ['case']);
    assert.ok(parsed.get('case').node.equals(Buffer.from('n\r\n,\r\n')));
    assert.ok(parsed.get('case').native.equals(Buffer.from('n\n1\n')));
    for (const markdown of [
        entry(node),
        entry(native),
        entry(`${node}${node}${native}`),
        entry(`${node}\n${node.replace('node-stdout', 'native-stdout')}`),
        entry(`${node}${native.replace(' lf', '')}`),
        entry(`${node}${native.replace(' lf', ' cr')}`),
        entry(`${node}${native.replace('\n```\n', '\n')}`),
    ]) {
        assert.throws(() => parseDivergences(markdown), /divergences\.md/u, markdown);
    }
});
