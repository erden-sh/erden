#!/usr/bin/env node
// Captures the manifest differential goldens of native-store from packages/contracts (parseManifestText,
// normalizeManifestV1, serializeManifestV1).
//
//   node native-store/scripts/capture-manifest-goldens.mjs          # rewrite tests/goldens/manifest.json
//   node native-store/scripts/capture-manifest-goldens.mjs --check  # regenerate in memory, fail if it differs
//
// It needs the contracts dist (`pnpm run build:runtime`). Text inputs whose JavaScript strings would not survive
// UTF-8 (lone surrogates) are written as UTF-16 code unit arrays; every output string is passed through UTF-8 the
// way Node.js writes it to a stream (a lone surrogate becomes U+FFFD).

import { readFileSync, writeFileSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';

const here = dirname(fileURLToPath(import.meta.url));
const crateRoot = resolve(here, '..');
const repoRoot = resolve(crateRoot, '..');
const contracts = await import(pathToFileURL(join(repoRoot, 'packages/contracts/dist/index.js')).href);

const check = process.argv.includes('--check');
const goldenPath = join(crateRoot, 'tests/goldens/manifest.json');
const CWD = '/work/cwd';
process.chdir('/');
const realCwd = process.cwd;
process.cwd = () => CWD;

const utf8 = (value) => Buffer.from(value, 'utf8').toString('utf8');
const wellFormed = (value) => value.isWellFormed();
const encodeText = (text) => (wellFormed(text) ? { text } : { units: Array.from(text, (_, i) => text.charCodeAt(i)) });

function generator(seed) {
    let state = seed >>> 0;
    return () => {
        state = (Math.imul(state, 1664525) + 1013904223) >>> 0;
        return state;
    };
}

function errorResult(error) {
    if (error instanceof contracts.ManifestParseError) {
        return {
            error: {
                name: 'ManifestParseError',
                message: utf8(error.message),
                diagnostics: error.diagnostics.map((d) => ({
                    code: d.code,
                    message: utf8(d.message),
                    path: d.path.map((segment) => (typeof segment === 'number' ? segment : utf8(segment))),
                    location: d.location,
                    ...(d.suggestion === undefined ? {} : { suggestion: d.suggestion }),
                    ...(d.minimumCliVersion === undefined ? {} : { minimumCliVersion: d.minimumCliVersion }),
                })),
            },
        };
    }
    return { error: { name: error?.name ?? 'unknown', message: utf8(String(error?.message ?? error)) } };
}

function withTools(tools, fn) {
    contracts.declareErdenToolsVersion(tools ?? undefined);
    try {
        return fn();
    } finally {
        contracts.declareErdenToolsVersion(undefined);
    }
}

function parseCase(label, filePath, text, tools = null) {
    const result = withTools(tools, () => {
        try {
            const loaded = contracts.parseManifestText({ filePath, text });
            return { ok: utf8(JSON.stringify(loaded)) };
        } catch (error) {
            return errorResult(error);
        }
    });
    return { label, filePath, ...encodeText(text), tools, result };
}

// ---------------------------------------------------------------------------------------------------------------

const BASE = {
    $schema: 'https://erden.dev/schemas/manifest/v1.json',
    schemaVersion: 1,
    canonicalIri: 'https://example.org/onto/',
    alias: '@acme/onto',
    ownedIriPrefixes: ['https://example.org/onto/', 'https://example.org/b/', 'urn:acme:'],
    title: 'Acme ontology',
    description: 'An ontology.',
    registry: 'HTTPS://Registry.Example.org:443/',
    outsideProfile: 'report',
    provides: ['https://example.org/onto.ttl', 'http://old.example.org/onto'],
    requires: { cli: '0.4.0' },
    sources: { ontology: ['ontology', 'b.ttl', '/abs/c.ttl'], shapes: ['shapes/'], competencyQuestions: ['../q.rq'] },
    citationRoots: { b: 'cite/b', '10': 'ten', '2': '.', a: '/abs/a' },
    dependencies: { '@z/z': '^1.0.0', 'https://example.org/dep/': '1.x', '@a/a': '>=2 <3' },
    lint: { rules: { 'erden/b-rule': 'off', 'erden/a': 'warn' }, allowedImports: { 'https://x.org/y': 'needed' } },
    futureFlags: { nativeGate: false, zeta: true },
};
const MINIMAL = {
    schemaVersion: 1,
    canonicalIri: 'urn:x:y',
    alias: '@x/y',
    ownedIriPrefixes: ['urn:x:'],
    sources: { ontology: ['a.ttl'] },
};

function without(object, key) {
    const copy = structuredClone(object);
    delete copy[key];
    return copy;
}

function valueVariants() {
    const out = [];
    const add = (label, value) => out.push({ label, value });
    add('base', BASE);
    add('minimal', MINIMAL);
    for (const key of Object.keys(BASE)) {
        add(`base-without-${key}`, without(BASE, key));
    }
    const set = (label, patch) => add(label, { ...structuredClone(BASE), ...patch });
    set('schema-wrong', { $schema: 'https://erden.dev/schemas/manifest/v2.json' });
    set('schema-number', { $schema: 1 });
    for (const [name, value] of [['two', 2], ['float', 1.5], ['string', '1'], ['null', null], ['zero', 0], ['negative-zero', -0], ['big', 1e21], ['negative', -3], ['true', true]]) {
        set(`schema-version-${name}`, { schemaVersion: value });
    }
    for (const [name, value] of [
        ['upper-scheme', 'HTTPS://example.org/onto/'],
        ['host-case', 'https://Example.ORG/onto/'],
        ['relative', 'onto'],
        ['number', 5],
        ['space', 'https://example.org/a b'],
        ['unicode', 'https://example.org/ü'],
        ['urn', 'urn:isbn:1'],
        ['port', 'https://example.org:443/'],
    ]) {
        set(`canonical-${name}`, { canonicalIri: value });
    }
    for (const value of ['@Acme/onto', 'acme/onto', '@a/', '@-a/b', '@a/b-', 7]) {
        set(`alias-${String(value)}`, { alias: value });
    }
    set('owned-empty', { ownedIriPrefixes: [] });
    set('owned-dup', { ownedIriPrefixes: ['urn:a', 'urn:a'] });
    set('owned-bad-dup', { ownedIriPrefixes: ['x', 'x'] });
    set('owned-mixed', { ownedIriPrefixes: ['x', 3, 'urn:b'] });
    set('owned-string', { ownedIriPrefixes: 'urn:a' });
    set('owned-unsorted', { ownedIriPrefixes: ['urn:𝒳', 'urn:￿', 'urn:a'] });
    for (const [name, value] of [['empty', ''], ['space', ' x'], ['trailing', 'x '], ['nbsp', 'x '], ['feff', '﻿x'], ['number', 3], ['null', null], ['nul', 'a\u0000b']]) {
        set(`title-${name}`, { title: value });
        set(`description-${name}`, { description: value });
    }
    for (const [name, value] of [['ftp', 'ftp://x.org'], ['path', 'https://x.org/p'], ['user', 'https://u@x.org'], ['query', 'https://x.org/?a'], ['hash', 'https://x.org/#'], ['ok', 'http://[::1]:8080'], ['idn', 'https://bücher.example/'], ['number', 1]]) {
        set(`registry-${name}`, { registry: value });
    }
    for (const value of ['refuse', 'REPORT', '', 1]) {
        set(`outside-${String(value)}`, { outsideProfile: value });
    }
    set('provides-empty', { provides: [] });
    set('provides-dup', { provides: ['urn:a', 'urn:a'] });
    set('provides-bad', { provides: ['a b', 'x:y\n', 'nocolon', 'x:'] });
    set('provides-unsorted', { provides: ['urn:z', 'urn:a', 'urn:é'] });
    for (const [name, value] of [['string', 'x'], ['empty', {}], ['bad', { cli: '1.0' }], ['v', { cli: 'v0.4.0' }], ['extra', { cli: '0.4.0', extra: 1 }], ['low', { cli: '0.3.0' }], ['prerelease', { cli: '0.4.0-rc.1' }], ['number', { cli: 4 }]]) {
        set(`requires-${name}`, { requires: value });
    }
    set('no-requires-new-fields', without(BASE, 'requires'));
    for (const [name, value] of [
        ['string', 'x'],
        ['array', []],
        ['empty', {}],
        ['ontology-empty', { ontology: [] }],
        ['ontology-bad', { ontology: ['', ' a', 'a\u0000b', 'ok', 7] }],
        ['shapes-string', { ontology: ['a'], shapes: 'x' }],
        ['questions-null', { ontology: ['a'], competencyQuestions: null }],
        ['unknown', { ontology: ['a'], shape: [], extra: 1 }],
    ]) {
        set(`sources-${name}`, { sources: value });
    }
    for (const [name, value] of [
        ['array', ['a']],
        ['bad-names', { '': 'a', ' x': 'b', 'y ': 'c', ok: 'd' }],
        ['bad-values', { a: '', b: 3, c: ' d', e: 'x\u0000' }],
        ['integer-keys', { 4294967294: 'a', 4294967295: 'b', '01': 'c', 0: 'd', 1: 'e', z: 'f' }],
        ['proto', { ['__proto__']: 'p', constructor: 'c' }],
    ]) {
        set(`cite-${name}`, { citationRoots: value });
    }
    for (const [name, value] of [
        ['bad-ids', { 'acme/x': '1', 'HTTPS://x/': '1', '@ok/ok': '1' }],
        ['bad-ranges', { '@a/a': '', '@a/b': ' ^1', '@a/c': 'latest', '@a/d': 3, '@a/e': '^1.0.0 ' }],
        ['null', null],
        ['array', []],
        ['sorted', { 'urn:x:2': '1', '@z/a': '2', '@a/a': '^1', 'https://a.org/': '*' }],
    ]) {
        set(`deps-${name}`, { dependencies: value });
    }
    for (const [name, value] of [
        ['string', 'x'],
        ['empty', {}],
        ['empty-maps', { rules: {}, allowedImports: {} }],
        ['bad-rule-names', { rules: { 'erden/A': 'off', 'other/x': 'off', 'erden/a--b': 'off', 'erden/1a': 'off' } }],
        ['bad-severity', { rules: { 'erden/a': 'fatal', 'erden/b': 2 } }],
        ['bad-imports', { allowedImports: { 'not an iri': 'x', 'urn:a': '', 'urn:b': ' ', 'urn:c': 3, 'urn:d': ' padded ' } }],
        ['rules-string', { rules: 'x' }],
        ['unknown', { rule: {} }],
    ]) {
        set(`lint-${name}`, { lint: value });
    }
    for (const [name, value] of [
        ['string', 'x'],
        ['empty', {}],
        ['bad-names', { NativeGate: true, '1x': true, 'a-b': true }],
        ['bad-values', { nativeGate: 'yes', other: 1 }],
    ]) {
        set(`flags-${name}`, { futureFlags: value });
    }
    set('unknown-fields', { aliass: 1, sorces: 2, zzzzzzzzzz: 3, Title: 'x', '': 1 });
    set('many-wrong-types', { canonicalIri: 1, alias: 2, ownedIriPrefixes: 3, sources: 4, title: 5 });
    add('root-array', []);
    add('root-null', null);
    add('root-string', 'x');
    add('root-number', 1);
    add('lint-old-cli', { ...MINIMAL, lint: { rules: { 'erden/a': 'off' } } });
    add('flags-old-cli', { ...MINIMAL, futureFlags: { nativeGate: true }, requires: { cli: '0.3.0' } });
    add('flags-no-requires', { ...MINIMAL, futureFlags: { nativeGate: true } });
    return out;
}

function jsonCases() {
    const cases = [];
    const file = '/project/erden.config.json';
    const filec = '/project/erden.config.jsonc';
    for (const { label, value } of valueVariants()) {
        cases.push(parseCase(`json/${label}`, file, JSON.stringify(value, null, 2)));
        cases.push(parseCase(`json-compact/${label}`, file, JSON.stringify(value)));
    }
    for (const tools of ['0.3.5', '0.4.0', '0.5.0', '0.4.0-rc.1']) {
        cases.push(parseCase(`tools-${tools}/base`, file, JSON.stringify(BASE, null, 2), tools));
        cases.push(parseCase(`tools-${tools}/unknown-fields`, file, JSON.stringify({ ...BASE, foo: 1, bar: 2, requires: { cli: '0.9.0' } }, null, 2), tools));
        cases.push(parseCase(`tools-${tools}/unknown-field`, file, JSON.stringify({ ...BASE, foo: 1, requires: { cli: '0.9.0' } }, null, 2), tools));
        cases.push(parseCase(`tools-${tools}/new-cli`, file, JSON.stringify({ ...MINIMAL, requires: { cli: '1.0.0' } }), tools));
        cases.push(parseCase(`tools-${tools}/bad-cli`, file, JSON.stringify({ ...MINIMAL, requires: { cli: '1.0' }, foo: 1 }), tools));
    }
    const text = JSON.stringify(BASE, null, 2);
    const raw = [
        ['bom', `﻿${text}`],
        ['double-bom', `﻿﻿${text}`],
        ['empty', ''],
        ['whitespace', ' \n\t '],
        ['comment-only', '// x\n'],
        ['line-comment', `// head\n${text}`],
        ['block-comment', `/* head */${text}`],
        ['unterminated-comment', `${text}/* tail`],
        ['unterminated-comment-short', '/*'],
        ['trailing-comma-object', text.replace('"report"', '"report",').replace(/\n\}$/u, ',\n}')],
        ['trailing-comma-array', text.replace('"urn:acme:"', '"urn:acme:",')],
        ['duplicate-key', text.replace('"title": "Acme ontology",', '"title": "Acme ontology",\n  "title": "Again",')],
        ['duplicate-nested', text.replace('"cli": "0.4.0"', '"cli": "0.4.0", "cli": "0.4.0"')],
        ['duplicate-with-error', `${text.replace('"title": "Acme ontology",', '"title": 1,\n  "title": 2,')}x`],
        ['invalid-escape', text.replace('Acme ontology', 'Acme \\q ontology')],
        ['invalid-unicode', text.replace('Acme ontology', 'Acme \\u12 ontology')],
        ['lone-surrogate-value', text.replace('Acme ontology', 'Acme \\ud800 ontology')],
        ['lone-surrogate-key', text.replace('"title"', '"ti\\udc00tle"')],
        ['lone-surrogate-cite', text.replace('"b": "cite/b"', '"\\ud800b": "cite/b"')],
        ['control-in-string', text.replace('Acme ontology', 'Acme\u0001ontology')],
        ['newline-in-string', text.replace('Acme ontology', 'Acme\nontology')],
        ['cr-in-string', text.replace('Acme ontology', 'Acme\rontology')],
        ['crlf', text.replaceAll('\n', '\r\n')],
        ['cr-only', text.replaceAll('\n', '\r')],
        ['single-quotes', text.replaceAll('"', "'")],
        ['unquoted-key', text.replace('"title"', 'title')],
        ['number-forms', text.replace('"schemaVersion": 1', '"schemaVersion": 1.0')],
        ['number-exp', text.replace('"schemaVersion": 1', '"schemaVersion": 1e0')],
        ['number-dot', text.replace('"schemaVersion": 1', '"schemaVersion": 1.')],
        ['number-leading-zero', text.replace('"schemaVersion": 1', '"schemaVersion": 01')],
        ['number-minus', text.replace('"schemaVersion": 1', '"schemaVersion": -')],
        ['number-plus', text.replace('"schemaVersion": 1', '"schemaVersion": +1')],
        ['number-exp-bad', text.replace('"schemaVersion": 1', '"schemaVersion": 1e+')],
        ['number-hex', text.replace('"schemaVersion": 1', '"schemaVersion": 0x1')],
        ['number-negative-zero', text.replace('"schemaVersion": 1', '"schemaVersion": -0')],
        ['number-huge', text.replace('"schemaVersion": 1', '"schemaVersion": 1e400')],
        ['true-word', text.replace('"schemaVersion": 1', '"schemaVersion": True')],
        ['nan', text.replace('"schemaVersion": 1', '"schemaVersion": NaN')],
        ['missing-colon', text.replace('"title": ', '"title" ')],
        ['missing-value', text.replace('"title": "Acme ontology"', '"title": ')],
        ['missing-comma', text.replace('"Acme ontology",', '"Acme ontology"')],
        ['extra-comma', text.replace('"Acme ontology",', '"Acme ontology",,')],
        ['leading-comma', text.replace('{', '{,')],
        ['two-roots', `${text}${text}`],
        ['trailing-garbage', `${text} x`],
        ['slash', `${text}/`],
        ['unclosed-object', text.slice(0, -2)],
        ['unclosed-array', '{"schemaVersion": 1, "x": [1, 2'],
        ['bracket-mismatch', '{"a": [1}'],
        ['brace-mismatch', '[{"a": 1]'],
        ['property-name-number', '{1: 2}'],
        ['root-scalar', '"x"'],
        ['nested-dup-in-array', '{"x": [{"a": 1, "a": 2}]}'],
        ['astral', text.replace('Acme ontology', 'Acme 𝒳 ontology')],
        ['astral-key', text.replace('"title"', '"t𝒳"')],
        ['tab-indent', text.replaceAll('  ', '\t')],
        ['nbsp-space', text.replace('{\n', '{ \n')],
        ['form-feed', text.replace('{\n', '{\f\n')],
        ['deep-array-100', `{"schemaVersion":1,"x":${'['.repeat(100)}${']'.repeat(100)}}`],
        ['deep-array-1000', `{"schemaVersion":1,"x":${'['.repeat(1000)}${']'.repeat(1000)}}`],
        ['deep-object-1000', `{"schemaVersion":1,"x":${'{"a":'.repeat(1000)}1${'}'.repeat(1000)}}`],
        ['deep-array-50000', `{"schemaVersion":1,"x":${'['.repeat(50000)}${']'.repeat(50000)}}`],
        ['deep-object-50000', `{"schemaVersion":1,"x":${'{"a":'.repeat(50000)}1${'}'.repeat(50000)}}`],
        ['deep-unclosed-1000', `{"schemaVersion":1,"x":${'['.repeat(1000)}`],
        ['huge-sources', JSON.stringify({ ...MINIMAL, sources: { ontology: Array.from({ length: 5000 }, (_, i) => `src/file-${i}.ttl`) } })],
        ['huge-string', JSON.stringify({ ...MINIMAL, title: 'x'.repeat(100_000) })],
        ['huge-bad', JSON.stringify({ ...MINIMAL, sources: { ontology: Array.from({ length: 500 }, (_, i) => (i % 2 ? '' : `ok${i}`)) } })],
    ];
    for (const [name, value] of raw) {
        cases.push(parseCase(`raw-json/${name}`, file, value));
        cases.push(parseCase(`raw-jsonc/${name}`, filec, value));
    }
    for (let end = 0; end < text.length; end += 7) {
        cases.push(parseCase(`truncate/${end}`, file, text.slice(0, end)));
    }
    const next = generator(0xc0ffee);
    const alphabet = ' \n\t:,"{}[]/*\\0aZu.-e';
    for (let index = 0; index < 600; index += 1) {
        const chars = [...text];
        const flips = 1 + (next() % 3);
        for (let flip = 0; flip < flips; flip += 1) {
            chars[next() % chars.length] = alphabet[next() % alphabet.length];
        }
        cases.push(parseCase(`flip/${index}`, index % 2 ? filec : file, chars.join('')));
    }
    for (const [name, path] of [
        ['explicit-json', '/p/manifest.json'],
        ['explicit-jsonc', '/p/m.jsonc'],
        ['relative', 'sub/erden.config.json'],
        ['relative-dots', '../x/./erden.config.json'],
        ['root-dir', '/erden.config.json'],
        ['double-slash', '//p//erden.config.json'],
        ['unsupported', '/p/erden.config.txt'],
        ['no-name', '/'],
        ['trailing-slash', '/p/erden.config.json/'],
    ]) {
        cases.push(parseCase(`path/${name}`, path, JSON.stringify(BASE)));
    }
    return cases;
}

function serializeCases() {
    const cases = [];
    for (const { label, value } of valueVariants()) {
        for (const format of ['json', 'jsonc', 'yml', 'yaml', 'toml']) {
            let result;
            try {
                result = { ok: utf8(contracts.serializeManifestV1(value, format)) };
            } catch (error) {
                result = errorResult(error);
            }
            cases.push({ label, format, value: JSON.stringify(value), result });
        }
    }
    const special = { ...BASE, title: 'del\u007f c1\u0085 nonchar￾￿ tab\t quote" back\\ ctl\u0001 𝒳' };
    for (const format of ['json', 'yaml', 'toml']) {
        cases.push({ label: 'special', format, value: JSON.stringify(special), result: { ok: utf8(contracts.serializeManifestV1(special, format)) } });
    }
    return cases;
}

// TOML and YAML corpora are appended as their ports land.
const golden = { cwd: CWD, parse: jsonCases(), serialize: serializeCases() };
process.cwd = realCwd;
const output = `${JSON.stringify(golden)}\n`;
if (check) {
    let current = '';
    try {
        current = readFileSync(goldenPath, 'utf8');
    } catch {}
    if (current !== output) {
        console.error('stale golden: manifest.json');
        process.exit(1);
    }
    console.log('goldens are current');
} else {
    writeFileSync(goldenPath, output);
    console.log(`wrote ${golden.parse.length} parse cases and ${golden.serialize.length} serialize cases`);
}
