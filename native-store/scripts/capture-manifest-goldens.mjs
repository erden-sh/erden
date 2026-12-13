#!/usr/bin/env node
// Captures the manifest differential goldens of native-store from packages/contracts (parseManifestText,
// normalizeManifestV1, serializeManifestV1).
//
//   node native-store/scripts/capture-manifest-goldens.mjs          # rewrite tests/goldens/manifest-NN.jsonl
//   node native-store/scripts/capture-manifest-goldens.mjs --check  # regenerate in memory, fail if it differs
//
// It needs the contracts dist (`pnpm run build:runtime`). Text inputs whose JavaScript strings would not survive
// UTF-8 (lone surrogates) are written as UTF-16 code unit arrays; every output string is passed through UTF-8 the
// way Node.js writes it to a stream (a lone surrogate becomes U+FFFD).

import { spawnSync } from 'node:child_process';
import { readdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';

const here = dirname(fileURLToPath(import.meta.url));
const crateRoot = resolve(here, '..');
const repoRoot = resolve(crateRoot, '..');
const contracts = await import(pathToFileURL(join(repoRoot, 'packages/contracts/dist/index.js')).href);

const check = process.argv.includes('--check');
const goldenDir = join(crateRoot, 'tests/goldens');
const CWD = '/work/cwd';
process.chdir('/');
const realCwd = process.cwd;
process.cwd = () => CWD;

// The repository audit's email rule (scripts/audit-open-tree.mjs): a flip that spells a non-example address is skipped.
const EMAIL =
    /(?<![A-Za-z0-9._%+-])[A-Za-z0-9._%+-]{1,64}@[A-Za-z0-9-]{1,63}(?:\.[A-Za-z0-9-]{1,63}){0,8}\.[A-Za-z]{2,24}(?![A-Za-z])/gu;
const ANONYMOUS_EMAIL =
    /^(?:no-?reply@.+|.+@users\.noreply\.github\.com|.+@(?:[a-z0-9-]+\.)*(?:example(?:\.com|\.org|\.net)?|invalid|test|localhost))$/iu;

function namesEmail(text) {
    return [...text.matchAll(EMAIL)].some(([hit]) => !ANONYMOUS_EMAIL.test(hit));
}

function utf8(value) {
    return Buffer.from(value, 'utf8').toString('utf8');
}
function wellFormed(value) {
    return value.isWellFormed();
}
function encodeText(text) {
    return wellFormed(text) ? { text } : { units: Array.from({ length: text.length }, (_, i) => text.charCodeAt(i)) };
}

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
    citationRoots: { b: 'cite/b', 10: 'ten', 2: '.', a: '/abs/a' },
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
    function add(label, value) {
        return out.push({ label, value });
    }
    add('base', BASE);
    add('minimal', MINIMAL);
    for (const key of Object.keys(BASE)) {
        add(`base-without-${key}`, without(BASE, key));
    }
    function set(label, patch) {
        return add(label, { ...structuredClone(BASE), ...patch });
    }
    set('schema-wrong', { $schema: 'https://erden.dev/schemas/manifest/v2.json' });
    set('schema-number', { $schema: 1 });
    for (const [name, value] of [
        ['two', 2],
        ['float', 1.5],
        ['string', '1'],
        ['null', null],
        ['zero', 0],
        ['negative-zero', -0],
        ['big', 1e21],
        ['negative', -3],
        ['true', true],
    ]) {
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
    for (const [name, value] of [
        ['empty', ''],
        ['space', ' x'],
        ['trailing', 'x '],
        ['nbsp', 'x '],
        ['feff', '﻿x'],
        ['number', 3],
        ['null', null],
        ['nul', 'a\u0000b'],
    ]) {
        set(`title-${name}`, { title: value });
        set(`description-${name}`, { description: value });
    }
    for (const [name, value] of [
        ['ftp', 'ftp://x.org'],
        ['path', 'https://x.org/p'],
        ['user', 'https://user@example.com'],
        ['query', 'https://x.org/?a'],
        ['hash', 'https://x.org/#'],
        ['ok', 'http://[::1]:8080'],
        ['idn', 'https://bücher.example/'],
        ['number', 1],
    ]) {
        set(`registry-${name}`, { registry: value });
    }
    for (const value of ['refuse', 'REPORT', '', 1]) {
        set(`outside-${String(value)}`, { outsideProfile: value });
    }
    set('provides-empty', { provides: [] });
    set('provides-dup', { provides: ['urn:a', 'urn:a'] });
    set('provides-bad', { provides: ['a b', 'x:y\n', 'nocolon', 'x:'] });
    set('provides-unsorted', { provides: ['urn:z', 'urn:a', 'urn:é'] });
    for (const [name, value] of [
        ['string', 'x'],
        ['empty', {}],
        ['bad', { cli: '1.0' }],
        ['v', { cli: 'v0.4.0' }],
        ['extra', { cli: '0.4.0', extra: 1 }],
        ['low', { cli: '0.3.0' }],
        ['prerelease', { cli: '0.4.0-rc.1' }],
        ['number', { cli: 4 }],
    ]) {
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
        [
            'bad-imports',
            { allowedImports: { 'not an iri': 'x', 'urn:a': '', 'urn:b': ' ', 'urn:c': 3, 'urn:d': ' padded ' } },
        ],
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
        cases.push(
            parseCase(
                `tools-${tools}/unknown-fields`,
                file,
                JSON.stringify({ ...BASE, foo: 1, bar: 2, requires: { cli: '0.9.0' } }, null, 2),
                tools,
            ),
        );
        cases.push(
            parseCase(
                `tools-${tools}/unknown-field`,
                file,
                JSON.stringify({ ...BASE, foo: 1, requires: { cli: '0.9.0' } }, null, 2),
                tools,
            ),
        );
        cases.push(
            parseCase(
                `tools-${tools}/new-cli`,
                file,
                JSON.stringify({ ...MINIMAL, requires: { cli: '1.0.0' } }),
                tools,
            ),
        );
        cases.push(
            parseCase(
                `tools-${tools}/bad-cli`,
                file,
                JSON.stringify({ ...MINIMAL, requires: { cli: '1.0' }, foo: 1 }),
                tools,
            ),
        );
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
        [
            'huge-sources',
            JSON.stringify({
                ...MINIMAL,
                sources: { ontology: Array.from({ length: 5000 }, (_, i) => `src/file-${i}.ttl`) },
            }),
        ],
        ['huge-string', JSON.stringify({ ...MINIMAL, title: 'x'.repeat(100_000) })],
        [
            'huge-bad',
            JSON.stringify({
                ...MINIMAL,
                sources: { ontology: Array.from({ length: 500 }, (_, i) => (i % 2 ? '' : `ok${i}`)) },
            }),
        ],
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
        cases.push({
            label: 'special',
            format,
            value: JSON.stringify(special),
            result: { ok: utf8(contracts.serializeManifestV1(special, format)) },
        });
    }
    return cases;
}

// ---------------------------------------------------------------------------------------------------------------
// TOML

const BARE_KEY = /^[A-Za-z0-9_-]+$/u;

function tomlValue(value) {
    if (typeof value === 'string') {
        return JSON.stringify(value);
    }
    if (typeof value === 'number') {
        return Object.is(value, -0) ? '-0.0' : String(value);
    }
    if (typeof value === 'boolean') {
        return String(value);
    }
    if (Array.isArray(value)) {
        return `[${value.map(tomlValue).join(', ')}]`;
    }
    if (value === null) {
        throw new Error('TOML has no null');
    }
    return `{ ${Object.entries(value)
        .map(([key, child]) => `${JSON.stringify(key)} = ${tomlValue(child)}`)
        .join(', ')} }`;
}

// A manifest value as TOML: inline (every key quoted, objects inline) or with [table] headers and bare keys.
function toToml(value, headers) {
    function key(name) {
        return headers && BARE_KEY.test(name) ? name : JSON.stringify(name);
    }
    const lines = [];
    const tables = [];
    for (const [name, child] of Object.entries(value)) {
        if (headers && child !== null && typeof child === 'object' && !Array.isArray(child)) {
            tables.push([name, child]);
        } else {
            lines.push(`${key(name)} = ${tomlValue(child)}`);
        }
    }
    for (const [name, child] of tables) {
        lines.push('', `[${key(name)}]`);
        for (const [inner, grandchild] of Object.entries(child)) {
            lines.push(`${key(inner)} = ${tomlValue(grandchild)}`);
        }
    }
    return `${lines.join('\n')}\n`;
}

// A case that touches Object.prototype members runs in its own process: @iarna/toml mutates the shared built-in
// functions it reaches, which would leak into later cases.
function isolatedParseCase(label, filePath, text, tools = null) {
    const child = spawnSync(process.execPath, [fileURLToPath(import.meta.url), '--isolated'], {
        input: JSON.stringify({ label, filePath, text, tools }),
        encoding: 'utf8',
    });
    if (child.status !== 0) {
        throw new Error(`isolated case ${label} failed: ${child.stderr}`);
    }
    return JSON.parse(child.stdout);
}

const TOML_FILE = '/project/erden.config.toml';
const TOML_HEAD = 'schemaVersion = 1\ncanonicalIri = "urn:x:y"\nalias = "@x/y"\nownedIriPrefixes = ["urn:x:"]\n';
const TOML_TAIL = '[sources]\nontology = ["a.ttl"]\n';
const TOML_MINIMAL = `${TOML_HEAD}${TOML_TAIL}`;

function tomlRawTexts(text) {
    const head = TOML_HEAD;
    const tail = TOML_TAIL;
    const minimal = TOML_MINIMAL;
    function titled(value) {
        return `title = ${value}\n${minimal}`;
    }
    const tq = "'''";
    return [
        ['bom', `\ufeff${text}`],
        ['double-bom', `\ufeff\ufeff${text}`],
        ['empty', ''],
        ['whitespace', ' \n\t \n'],
        ['comment-only', '# x\n'],
        ['comment-eof', `${minimal}# tail`],
        ['crlf', text.replaceAll('\n', '\r\n')],
        ['crlf-unknown-late', `${text.replaceAll('\n', '\r\n')}\r\n[extra]\r\nx = 1\r\n`],
        ['cr-only', text.replaceAll('\n', '\r')],
        ['cr-mid-line', `a = 1\rb = 2\n${minimal}`],
        ['duplicate-key', text.replace('title = "Acme ontology"', 'title = "Acme ontology"\ntitle = "Again"')],
        ['duplicate-table', `${text}\n[sources]\n`],
        ['duplicate-nested', text.replace('cli = "0.4.0"', 'cli = "0.4.0"\ncli = "0.4.0"')],
        ['duplicate-indented', `${minimal}  title = "a"\n    title = "b"\n`],
        ['duplicate-crlf', `${minimal}title = "a"\r\ntitle = "b"\r\n`],
        ['dotted-redefine', `a = 1\na.b = 2\n${minimal}`],
        ['dotted-then-table', `${minimal}[x]\na.b = 1\n[x.a]\nc = 2\n`],
        ['table-twice', `${minimal}[x]\nb = 1\n[x]\n`],
        ['array-of-tables', `${minimal}[[x]]\na = 1\n[[x]]\na = 2\n[x.b]\nc = 1\n`],
        ['array-of-tables-dup', `${minimal}[[x]]\na = 1\n[x]\n`],
        ['extend-inline-array', `x = [1]\n${minimal}[[x]]\n`],
        ['extend-inline-array-dotted', `x = [1]\n${minimal}[[x.y]]\n`],
        ['extend-inline-table', `x = { a = 1 }\n${minimal}[[x.y]]\n`],
        ['redefine-inline-table', `x = { a = 1 }\n${minimal}[x.b]\n`],
        ['list-over-scalar', `x = 1\n${minimal}[[x]]\n`],
        ['list-dotted-over-scalar', `x = 1\n${minimal}[[x.y]]\n`],
        ['table-dotted-over-scalar', `x = 1\n${minimal}[x.y]\n`],
        ['header-spaces', `${head}[ sources ]\nontology = ["a.ttl"]\nextra = 1\n`],
        ['header-dotted-spaces', `${head}[ sources . deep ]\nx = 1\n${tail}`],
        ['header-comment', `${head}[sources] # c\nontology = ["a.ttl"]\n`],
        ['header-garbage', `${head}[sources] x\n`],
        ['header-unclosed', `${head}[sources\n`],
        ['header-empty', `${head}[]\n`],
        ['header-quoted', `${head}["sources"]\nontology = ["a.ttl"]\n"ex\\"tra" = 1\n`],
        ['list-header-unclosed', `${head}[[x]\n`],
        ['list-header-garbage', `${head}[[x]] y\n`],
        ['unterminated-string', `${head}title = "abc\n${tail}`],
        ['unterminated-string-eof', `${minimal}title = "abc`],
        ['unterminated-literal-eof', `${minimal}title = 'abc`],
        ['unterminated-multiline', `${minimal}title = """abc\n`],
        ['unterminated-multiline-literal', `${minimal}title = ${tq}abc\n`],
        ['missing-equals', `title "x"\n${minimal}`],
        ['missing-value', `title =\n${minimal}`],
        ['missing-value-eof', `${minimal}title =`],
        ['key-eof', `${minimal}title`],
        ['dot-eof', `${minimal}title.`],
        ['empty-bare-key', ` = 1\n${minimal}`],
        ['empty-dotted-part', `a. = 1\n${minimal}`],
        ['unknown-char', `@x = 1\n${minimal}`],
        ['unknown-char-astral', `\u{1d4b3} = 1\n${minimal}`],
        ['unknown-char-latin', `\u00e9 = 1\n${minimal}`],
        ['astral-in-string', titled('"a \u{1d4b3} b"')],
        ['astral-then-error', `title = "\u{1d4b3}\u{1d4b3}" x\n${minimal}`],
        ['astral-comment-then-error', `# \u{1d4b3}\u{1d4b3}\n@\n${minimal}`],
        ['escape-unknown', titled('"a\\qb"')],
        ['escape-short-unicode', titled('"\\u12"')],
        ['escape-unicode-bad-hex', titled('"\\u12G4"')],
        ['escape-surrogate', titled('"\\uD800"')],
        ['escape-big', titled('"\\U00110000"')],
        ['escape-huge', titled('"\\UFFFFFFFF"')],
        ['escape-astral', titled('"\\U0001F600"')],
        ['escape-all', titled('"\\b\\t\\n\\f\\r\\"\\\\ \\u00e9"')],
        ['escape-eof', `${minimal}title = "\\`],
        ['control-in-string', titled('"a\u0001b"')],
        ['del-in-string', titled('"a\u007fb"')],
        ['tab-in-string', titled('"a\tb"')],
        ['nul-in-literal', titled("'a\u0000b'")],
        ['control-in-multiline', titled('"""a\u0002b"""')],
        ['cr-in-string', titled('"a\rb"')],
        ['literal', titled("'C:\\path'")],
        ['literal-multiline', titled(`${tq}\nline one\nit's ''two''\n${tq}`)],
        ['literal-multiline-quotes', titled(`${tq}a${tq}'`)],
        ['multiline', titled('"""\nline one\nline two"""')],
        ['multiline-quotes', titled('"""a""b"""""')],
        ['multiline-line-ending-backslash', titled('"""a \\\n    b"""')],
        ['multiline-backslash-space', titled('"""a \\   \n  b"""')],
        ['multiline-backslash-bad', titled('"""a \\ x"""')],
        ['multiline-crlf', titled('"""\r\na\r\nb"""')],
        ['empty-string', titled('""')],
        ['empty-literal', titled("''")],
        ['string-then-garbage', titled('"a" b')],
        ['string-then-comment', titled('"a" # b')],
        ['redefine-word-near-error', `title = "please redefine me"\nx = @\n${minimal}`],
        ['duplicate-word-near-error', `description = "a Duplicate"\n@\n${minimal}`],
        ['long-s-near-error', `title = "already exi\u017fts"\n@\n${minimal}`],
        ['already-defined-in-key', `"already defined" = 1\nx = \n${minimal}`],
        [
            'integer-keys',
            `${minimal}[citationRoots]\n"10" = "a"\n"2" = "b"\nz = "c"\n"01" = "d"\n4294967295 = "e"\n4294967294 = "f"\n`,
        ],
        ['proto-key', `"__proto__" = 1\n${minimal}`],
        ['proto-table', `${minimal}[__proto__]\nx = 1\n`],
        ['proto-cite', `${minimal}[citationRoots]\n__proto__ = "p"\n`],
        ['proto-dotted', `__proto__.x = 1\n${minimal}`],
        ['proto-twice', `__proto__.x = 1\n__proto__.y = 2\n${minimal}`],
        ['dotted-keys', `${head}sources.ontology = ["a.ttl"]\nsources.shapes = ["s"]\n`],
        ['dotted-spaces', `${head}sources . ontology = ["a.ttl"]\n`],
        ['dotted-quoted', `${head}"sources"."ontology" = ["a.ttl"]\n'sources'.shapes = ["s"]\n`],
        ['quoted-dot-key', `"a.b" = 1\n${minimal}`],
        ['empty-quoted-key', `"" = 1\n${minimal}`],
        [
            'tabs',
            `schemaVersion\t=\t1\t\ncanonicalIri = "urn:x:y"\nalias = "@x/y"\nownedIriPrefixes = ["urn:x:"]\n${tail}`,
        ],
        ['trailing-garbage', `${minimal}x = 1 y\n`],
        ['two-values', `x = 1 2\n${minimal}`],
        ['value-then-eof-no-newline', minimal.trimEnd()],
        ['inline-table', `${head}sources = { ontology = ["a.ttl"], shapes = ["s"] }\n`],
        ['inline-table-trailing-comma', `${head}sources = { ontology = ["a.ttl"], }\n`],
        ['inline-table-empty', `${head}sources = {}\n`],
        ['inline-table-dotted', `${head}x = { a.b = 1, a.c = 2 }\n${tail}`],
        ['inline-table-dup', `${head}x = { a = 1, a = 2 }\n${tail}`],
        ['inline-table-newline', `${head}x = { a = 1\n}\n${tail}`],
        ['inline-table-comment', `${head}x = { a = 1 # c\n}\n${tail}`],
        ['inline-table-unclosed', `${head}x = { a = 1`],
        ['inline-table-bad-sep', `${head}x = { a = 1; b = 2 }\n${tail}`],
        ['inline-table-nested', `${head}x = { a = { b = { c = [1, 2] } } }\n${tail}`],
        ['inline-array-mixed', titled('[1, "a"]')],
        ['inline-array-int-float', titled('[1, 2.0]')],
        ['inline-array-int-inf', titled('[1, inf]')],
        ['inline-array-nested-mixed', titled('[[1], ["a"]]')],
        ['inline-array-tables', titled('[{a = 1}, {b = "x"}]')],
        ['inline-array-dates', titled('[1979-05-27, 1979-05-27T07:32:00Z]')],
        ['inline-array-bools', titled('[true, false]')],
        ['inline-array-empty', titled('[]')],
        ['inline-array-trailing-comma', `${head.replace('["urn:x:"]', '["urn:x:",]')}${tail}`],
        ['inline-array-double-comma', `${head.replace('["urn:x:"]', '["urn:x:",,]')}${tail}`],
        ['inline-array-leading-comma', `${head.replace('["urn:x:"]', '[,"urn:x:"]')}${tail}`],
        ['inline-array-no-comma', `${head.replace('["urn:x:"]', '["urn:x:" "urn:y:"]')}${tail}`],
        ['inline-array-multiline', `${head.replace('["urn:x:"]', '[\n  "urn:x:", # one\n  "urn:y:",\n]')}${tail}`],
        ['inline-array-unclosed', `${minimal}x = [1, 2`],
        ['inline-array-comment-eof', `${minimal}x = [1, # c`],
        [
            'integers',
            `a = 1_000\nb = 0x1F\nc = 0o17\nd = 0b101\ne = -0\nf = +0\ng = +17\nh = 9007199254740991\ni = 9007199254740992\nj = 99999999999999999999\nk = -99999999999999999999\nl = 0xFFFFFFFFFFFFFFFFFF\nm = 0x_1\n${minimal}`,
        ],
        [
            'integers-valid',
            `a = 1_000\nb = 0x1F\nc = 0o17\nd = 0b101\ne = -0\nf = +0\ng = +17\nh = 9007199254740991\ni = 9007199254740992\nj = 99999999999999999999\nk = -99999999999999999999\nl = 0xFFFFFFFFFFFFFFFFFF\n${minimal}`,
        ],
        ['integer-double-underscore', `a = 1__0\n${minimal}`],
        ['integer-trailing-underscore', `a = 1_\n${minimal}`],
        ['integer-leading-zero', `a = 01\n${minimal}`],
        ['integer-double-zero', `a = 00\n${minimal}`],
        ['integer-bad-binary', `a = 0b2\n${minimal}`],
        ['integer-empty-hex', `a = 0x\n${minimal}`],
        ['integer-signed-hex', `a = +0x1\n${minimal}`],
        ['integer-sign-only', `a = +\n${minimal}`],
        ['integer-sign-garbage', `a = -x\n${minimal}`],
        [
            'floats',
            `a = 1.5\nb = 1e5\nc = 1E5\nd = 1e+5\ne = -1.5e-3\nf = 1_0.5\ng = inf\nh = +inf\ni = -inf\nj = nan\nk = -nan\nl = 0.0\nm = -0.0\nn = 1e400\n${minimal}`,
        ],
        ['float-dot-eof', `a = 1.\n${minimal}`],
        ['float-dot-letter', `a = 1.x\n${minimal}`],
        ['float-exp-bad', `a = 1e\n${minimal}`],
        ['float-exp-sign-bad', `a = 1e+x\n${minimal}`],
        ['float-dot-exp', `a = 1.e5\n${minimal}`],
        ['float-leading-dot', `a = .5\n${minimal}`],
        ['infinity-word', `a = infinity\n${minimal}`],
        ['inf-bad', `a = ix\n${minimal}`],
        ['nan-bad', `a = nax\n${minimal}`],
        ['booleans', `a = true\nb = false\n${minimal}`],
        ['boolean-capital', `a = True\n${minimal}`],
        ['boolean-short', `a = tru\n${minimal}`],
        ['boolean-long', `a = falsy\n${minimal}`],
        ['date', titled('1979-05-27')],
        ['date-unknown-field', `when = 1979-05-27\n${minimal}`],
        ['date-time-z', titled('1979-05-27T07:32:00Z')],
        ['date-time-offset', titled('1979-05-27T07:32:00.999-07:00')],
        ['date-time-space', titled('1979-05-27 07:32:00')],
        ['date-space-comment', titled('1979-05-27 # c')],
        ['date-space-garbage', titled('1979-05-27 x')],
        ['date-time-floating', titled('1979-05-27T07:32:00')],
        ['date-time-floating-fraction', titled('1979-05-27T07:32:00.5')],
        ['time', titled('07:32:00')],
        ['time-fraction', titled('07:32:00.5')],
        ['time-then-newline', `when = 07:32:00\n${minimal}`],
        ['time-short', titled('07:32')],
        ['time-bad-hour', titled('7:32:00')],
        ['time-three-digit-hour', titled('007:32:00')],
        ['time-fraction-empty', titled('07:32:00. ')],
        ['date-bad-month', titled('2021-13-01')],
        ['date-feb-31', titled('2021-02-31')],
        ['date-long-day', titled('2021-01-001')],
        ['date-long-month', titled('2021-001-01')],
        ['date-long-month-bad', titled('2021-123-01')],
        ['date-zero-day', titled('2021-01-00')],
        ['date-time-25', titled('2021-01-01T25:00:00Z')],
        ['date-time-24', titled('2021-01-01T24:00:00Z')],
        ['date-time-long-day', titled('2021-01-001T00:00:00Z')],
        ['date-short-year', titled('123-01-01')],
        ['date-short-month', titled('1979-5-27')],
        ['date-short-day', titled('1979-05-7')],
        ['date-short-hour', titled('1979-05-27T7:32:00Z')],
        ['date-time-minute-short', titled('1979-05-27T07:3:00Z')],
        ['date-time-second-short', titled('1979-05-27T07:32:0Z')],
        ['date-fraction-empty', titled('1979-05-27T07:32:00.Z')],
        ['date-zone-short', titled('1979-05-27T07:32:00+7:00')],
        ['date-zone-no-colon', titled('1979-05-27T07:32:00+0700')],
        ['date-zone-bad-minute', titled('1979-05-27T07:32:00+07:0x')],
        ['date-zone-range', titled('1979-05-27T07:32:00+24:00')],
        ['date-garbage', titled('1979-05-27x')],
        ['date-time-garbage', titled('1979-05-27T07:32:00x')],
        ['date-year-letter', titled('19x9-05-27')],
        ['date-zero-year', titled('0000-01-01')],
        ['date-from-zero', titled('0979-05-27')],
        ['date-from-zero-short', titled('09-05-27')],
        ['date-from-zero-letter', titled('09x')],
        ['big-schema-version', minimal.replace('schemaVersion = 1', 'schemaVersion = 99999999999999999999')],
        ['float-schema-version', minimal.replace('schemaVersion = 1', 'schemaVersion = 1.0')],
        ['inf-schema-version', minimal.replace('schemaVersion = 1', 'schemaVersion = inf')],
        ['big-title', titled('99999999999999999999')],
        ['big-cite', `${minimal}[citationRoots]\na = 99999999999999999999\n`],
        ['big-flag', `${minimal}[requires]\ncli = "0.4.0"\n[futureFlags]\nnativeGate = 99999999999999999999\n`],
        ['big-unknown', `foo = 99999999999999999999\n${minimal}`],
        ['date-flag', `${minimal}[requires]\ncli = "0.4.0"\n[futureFlags]\nnativeGate = 1979-05-27\n`],
        ['schema-key', `"$schema" = "https://erden.dev/schemas/manifest/v1.json"\n${minimal}`],
        ['unknown-nested', `${minimal}extra = 1\n[requires]\ncli = "0.4.0"\nextra = 2\n[lint]\nrule = 1\n`],
        ['unknown-suggestion', `aliass = 1\nsorces = 2\n${minimal}`],
        ['deep-array-1000', `x = ${'['.repeat(1000)}${']'.repeat(1000)}\n${minimal}`],
        ['deep-array-20000', `x = ${'['.repeat(20000)}${']'.repeat(20000)}\n${minimal}`],
        ['deep-inline-table-1000', `x = ${'{a='.repeat(1000)}1${'}'.repeat(1000)}\n${minimal}`],
        ['deep-inline-table-20000', `x = ${'{a='.repeat(20000)}1${'}'.repeat(20000)}\n${minimal}`],
        ['deep-header-500', `${minimal}[${Array.from({ length: 500 }, () => 'a').join('.')}]\nx = 1\n`],
        ['deep-dotted-500', `${Array.from({ length: 500 }, () => 'a').join('.')} = 1\n${minimal}`],
        ['deep-unclosed', `x = ${'['.repeat(1000)}`],
        [
            'huge-sources',
            `${head}[sources]\nontology = [${Array.from({ length: 5000 }, (_, i) => `"src/file-${i}.ttl"`).join(', ')}]\n`,
        ],
        ['huge-string', titled(JSON.stringify('x'.repeat(100_000)))],
        [
            'huge-bad',
            `${head}[sources]\nontology = [${Array.from({ length: 500 }, (_, i) => (i % 2 ? '""' : `"ok${i}"`)).join(', ')}]\n`,
        ],
        ['many-lines-error', `${'# filler\n'.repeat(120)}@\n${minimal}`],
        ['line-width-boundary', `${'# filler\n'.repeat(8)}@\n${minimal}`],
    ];
}

const TOML_PROTOTYPE_TEXTS = [
    ['ctor-table', `${TOML_MINIMAL}[constructor]\nx = 1\n`],
    ['ctor-dotted', `constructor.x = 1\n${TOML_MINIMAL}`],
    ['tostring-dotted', `toString.y = 1\n${TOML_MINIMAL}`],
    ['tostring-own-name', `${TOML_MINIMAL}[toString]\nname = 1\n`],
    ['tostring-call', `${TOML_MINIMAL}[toString]\ncall = 1\n`],
    ['ctor-own-keys', `${TOML_MINIMAL}[constructor]\nkeys = 1\n`],
    ['tostring-caller', `toString.caller = 1\n${TOML_MINIMAL}`],
    ['tostring-arguments', `toString.arguments.x = 1\n${TOML_MINIMAL}`],
    ['hasown-call', `hasOwnProperty.call = 1\nb = 2\n${TOML_MINIMAL}`],
    ['hasown-call-dotted', `hasOwnProperty.call.x = 1\nb = 2\n${TOML_MINIMAL}`],
    ['shared-call', `toString.call.x = 1\nvalueOf.call.x = 2\n${TOML_MINIMAL}`],
    ['function-tostring', `toString.toString.x = 1\n${TOML_MINIMAL}`],
    ['function-ctor', `valueOf.constructor.y = 1\n${TOML_MINIMAL}`],
    ['inline-tostring', `a = { toString.x = 1 }\n${TOML_MINIMAL}`],
    ['cite-tostring', `${TOML_MINIMAL}[citationRoots]\ntoString.z = "a"\n`],
    ['tostring-proto', `toString.__proto__ = 1\n${TOML_MINIMAL}`],
    ['tostring-final', `toString = 1\n${TOML_MINIMAL}`],
    ['tostring-final-then-dotted', `toString = 1\ntoString.x = 2\n${TOML_MINIMAL}`],
    ['tostring-table-twice', `${TOML_MINIMAL}[toString]\n[toString]\n`],
    ['tostring-list', `${TOML_MINIMAL}[[toString]]\nx = 1\n`],
    ['tostring-header-dotted', `${TOML_MINIMAL}[toString.x]\ny = 1\n`],
    ['tostring-dotted-then-header', `toString.x = 1\n${TOML_MINIMAL}[toString.y]\n`],
    ['flags-valueof', `${TOML_MINIMAL}[requires]\ncli = "0.4.0"\n[futureFlags]\nvalueOf.x = true\n`],
];

function tomlCases() {
    const cases = [];
    const file = TOML_FILE;
    for (const { label, value } of valueVariants()) {
        if (value === null || typeof value !== 'object' || Array.isArray(value)) {
            continue;
        }
        for (const headers of [false, true]) {
            let text;
            try {
                text = toToml(value, headers);
            } catch {
                continue;
            }
            cases.push(parseCase(`toml${headers ? '-tables' : ''}/${label}`, file, text));
        }
    }
    const text = contracts.serializeManifestV1(BASE, 'toml');
    for (const tools of ['0.3.5', '0.4.0', '0.5.0', '0.4.0-rc.1']) {
        cases.push(parseCase(`toml-tools-${tools}/base`, file, text, tools));
        cases.push(
            parseCase(`toml-tools-${tools}/new-cli`, file, text.replace('cli = "0.4.0"', 'cli = "1.0.0"'), tools),
        );
        cases.push(
            parseCase(
                `toml-tools-${tools}/unknown`,
                file,
                `foo = 1\n${text.replace('cli = "0.4.0"', 'cli = "0.9.0"')}`,
                tools,
            ),
        );
    }
    for (const [name, value] of tomlRawTexts(text)) {
        cases.push(parseCase(`raw-toml/${name}`, file, value));
    }
    for (const [name, value] of TOML_PROTOTYPE_TEXTS) {
        cases.push(isolatedParseCase(`proto-toml/${name}`, file, value));
    }
    for (let end = 0; end < text.length; end += 3) {
        cases.push(parseCase(`toml-truncate/${end}`, file, text.slice(0, end)));
    }
    const next = generator(0x70a1);
    const alphabet = ' \n\t="\'[]{}.,#\\0aZu-e:_+T';
    for (let index = 0; index < 500; index += 1) {
        const chars = [...text];
        const flips = 1 + (next() % 3);
        for (let flip = 0; flip < flips; flip += 1) {
            chars[next() % chars.length] = alphabet[next() % alphabet.length];
        }
        cases.push(parseCase(`toml-flip/${index}`, file, chars.join('')));
    }
    for (const [name, path] of [
        ['explicit-toml', '/p/manifest.toml'],
        ['relative', 'sub/erden.config.toml'],
    ]) {
        cases.push(parseCase(`toml-path/${name}`, path, text));
    }
    return cases;
}

// `!isNaN(new Date(text))` over the shapes @iarna/toml's date constructors receive.
function dateCases() {
    const out = [];
    function add(text) {
        return out.push([text, !Number.isNaN(new Date(text).getTime())]);
    }
    const months = ['00', '01', '02', '12', '13', '001', '012', '013', '0001', '00012'];
    const days = ['00', '01', '28', '29', '30', '31', '32', '001', '031', '032', '0031', '000001'];
    for (const year of ['0000', '0001', '0009', '0012', '0013', '0049', '0050', '0999', '1979', '9999']) {
        for (const month of months) {
            for (const day of days) {
                add(`${year}-${month}-${day}`);
            }
        }
    }
    for (const year of ['0000', '0001', '0012', '1979']) {
        for (const month of months) {
            for (const day of days) {
                add(`${year}-${month}-${day}T12:30:45Z`);
            }
        }
    }
    const hours = ['00', '09', '23', '24', '25', '99', '000', '009', '023', '0009'];
    const minutes = ['00', '59', '60', '99'];
    const fractions = ['', '.0', '.000', '.0000', '.0001', '.5', '.999', '.123456789'];
    const zones = ['Z', '+00:00', '-00:00', '+23:59', '-23:59', '+24:00', '+23:60', '+99:99'];
    for (const hour of hours) {
        for (const minute of minutes) {
            for (const second of minutes) {
                for (const fraction of fractions) {
                    add(`2021-02-28T${hour}:${minute}:${second}${fraction}Z`);
                    add(`0000-01-01T${hour}:${minute}:${second}${fraction}Z`);
                }
            }
        }
    }
    for (const hour of ['00', '23', '24', '25']) {
        for (const fraction of fractions) {
            for (const zone of zones) {
                add(`1979-05-27T${hour}:00:00${fraction}${zone}`);
            }
        }
    }
    for (const day of ['29', '30', '31']) {
        add(`2021-02-${day}T00:00:00Z`);
        add(`2020-02-${day}T00:00:00+01:00`);
        add(`2021-04-${day}T23:59:59.999-07:00`);
    }
    return out;
}

// ---------------------------------------------------------------------------------------------------------------
// YAML

const PLAIN_KEY = /^[A-Za-z][A-Za-z0-9_-]*$/u;

// A manifest value as block YAML: strings double-quoted, keys quoted unless `plainKeys` and plain-safe.
function toYaml(value, plainKeys) {
    function key(name) {
        return plainKeys && PLAIN_KEY.test(name) && !['true', 'false', 'null', 'yes', 'no'].includes(name)
            ? name
            : JSON.stringify(name);
    }
    function scalar(item) {
        return typeof item === 'string'
            ? JSON.stringify(item)
            : item === null
              ? 'null'
              : Object.is(item, -0)
                ? '-0'
                : String(item);
    }
    const lines = [];
    function emit(item, indent) {
        const pad = ' '.repeat(indent);
        if (Array.isArray(item)) {
            if (item.length === 0) {
                return false;
            }
            for (const child of item) {
                if (
                    child !== null &&
                    typeof child === 'object' &&
                    (Array.isArray(child) ? child.length > 0 : Object.keys(child).length > 0)
                ) {
                    lines.push(`${pad}-`);
                    emit(child, indent + 2);
                } else {
                    lines.push(`${pad}- ${inline(child)}`);
                }
            }
            return true;
        }
        if (item !== null && typeof item === 'object') {
            if (Object.keys(item).length === 0) {
                return false;
            }
            for (const [name, child] of Object.entries(item)) {
                if (
                    child !== null &&
                    typeof child === 'object' &&
                    (Array.isArray(child) ? child.length > 0 : Object.keys(child).length > 0)
                ) {
                    lines.push(`${pad}${key(name)}:`);
                    emit(child, indent + 2);
                } else {
                    lines.push(`${pad}${key(name)}: ${inline(child)}`);
                }
            }
            return true;
        }
        lines.push(`${pad}${scalar(item)}`);
        return true;
    }
    function inline(item) {
        return Array.isArray(item) ? '[]' : item !== null && typeof item === 'object' ? '{}' : scalar(item);
    }
    if (!emit(value, 0)) {
        lines.push(inline(value));
    }
    return `${lines.join('\n')}\n`;
}

const YAML_HEAD = 'schemaVersion: 1\ncanonicalIri: "urn:x:y"\nalias: "@x/y"\nownedIriPrefixes: ["urn:x:"]\n';
const YAML_TAIL = 'sources:\n  ontology: [a.ttl]\n';
const YAML_MINIMAL = `${YAML_HEAD}${YAML_TAIL}`;

function yamlRawTexts(text) {
    const head = YAML_HEAD;
    const tail = YAML_TAIL;
    const minimal = YAML_MINIMAL;
    function titled(value) {
        return `title: ${value}\n${minimal}`;
    }
    return [
        ['bom', `\ufeff${text}`],
        ['double-bom', `\ufeff\ufeff${text}`],
        ['empty', ''],
        ['whitespace', ' \n\t \n'],
        ['comment-only', '# x\n'],
        ['document-marker-only', '---\n'],
        ['document-end-only', '...\n'],
        ['explicit-document', `---\n${minimal}...\n`],
        ['two-documents', `${minimal}---\nb: 2\n`],
        ['directive-1.1', `%YAML 1.1\n---\n${minimal}`],
        ['directive-1.2', `%YAML 1.2\n---\n${minimal}`],
        ['directive-bad', `%YAML 2.0\n---\n${minimal}`],
        ['directive-unknown', `%FOO bar\n---\n${minimal}`],
        ['tag-directive', `%TAG !e! tag:example.com,2000:\n---\n${minimal}`],
        ['crlf', text.replaceAll('\n', '\r\n')],
        ['cr-only', text.replaceAll('\n', '\r')],
        ['tab-indent', `${head}sources:\n\tontology: [a.ttl]\n`],
        ['tab-after-key', `${head}sources:\t\n  ontology:\t[a.ttl]\n`],
        ['bad-indent', `${head}sources:\n  ontology: [a.ttl]\n shapes: [s]\n`],
        ['over-indent', `${head}sources:\n  ontology: [a.ttl]\n    shapes: [s]\n`],
        ['duplicate-key', text.replace('title: "Acme ontology"', 'title: "Acme ontology"\ntitle: "Again"')],
        ['duplicate-nested', text.replace('cli: "0.4.0"', 'cli: "0.4.0"\n  cli: "0.4.0"')],
        ['duplicate-quoted', `title: a\n"title": b\n${minimal}`],
        ['duplicate-flow', `${head}x: {a: 1, a: 2}\n${tail}`],
        ['key-number', `1: a\n${minimal}`],
        ['key-bool', `true: a\n${minimal}`],
        ['key-null', `null: a\n${minimal}`],
        ['key-tilde', `~: a\n${minimal}`],
        ['key-empty', `: a\n${minimal}`],
        ['key-float', `1.5: a\n${minimal}`],
        ['key-seq', `[a]: b\n${minimal}`],
        ['key-map', `{a: 1}: b\n${minimal}`],
        ['key-complex', `? a\n: b\n${minimal}`],
        ['key-complex-seq', `? [a, b]\n: c\n${minimal}`],
        ['key-alias', `x: &k key\n*k : v\n${minimal}`],
        ['key-nested-number', `${minimal}citationRoots:\n  10: ten\n`],
        [
            'key-quoted-number',
            `${minimal}citationRoots:\n  "10": ten\n  "2": two\n  z: zed\n  "01": one\n  "4294967295": big\n  "4294967294": max\n`,
        ],
        ['anchor-alias', `${head}sources:\n  ontology: &o [a.ttl]\n  shapes: *o\n`],
        ['alias-undefined', `title: *nope\n${minimal}`],
        [
            'alias-bomb',
            `a: &a [x, x, x, x, x, x, x, x, x, x]\nb: &b [*a, *a, *a, *a, *a, *a, *a, *a, *a, *a]\nc: &c [*b, *b, *b, *b, *b, *b, *b, *b, *b, *b]\n${minimal}`,
        ],
        ['alias-many', `t: &t x\nl: [${Array.from({ length: 120 }, () => '*t').join(', ')}]\n${minimal}`],
        ['merge-key', `base: &base\n  ontology: [a.ttl]\n${head}sources:\n  <<: *base\n  shapes: [s]\n`],
        ['merge-key-1.1', `%YAML 1.1\n---\nbase: &base\n  ontology: [a.ttl]\n${head}sources:\n  <<: *base\n`],
        ['tag-str', titled('!!str 1')],
        ['tag-int', `${head.replace('schemaVersion: 1', 'schemaVersion: !!int "1"')}${tail}`],
        ['tag-float', titled('!!float 1')],
        ['tag-custom', titled('!custom x')],
        ['tag-unknown-core', titled('!!binary aGVsbG8=')],
        ['tag-binary-1.1', `%YAML 1.1\n---\ntitle: !!binary aGVsbG8=\n${minimal}`],
        // A Buffer shows its bytes as index properties, which the rules then read.
        ['tag-binary-dependencies', `dependencies: !!binary QQ==\n${minimal}`],
        ['tag-binary-dependencies-1.1', `%YAML 1.1\n---\ndependencies: !!binary QQ==\n${minimal}`],
        ['tag-binary-lenient', `dependencies: !!binary "QU JD\\n-_8@=QQ"\n${minimal}`],
        ['tag-binary-short', `dependencies: !!binary Q\n${minimal}`],
        ['tag-binary-empty', `dependencies: !!binary ""\n${minimal}`],
        ['tag-binary-provides', `provides: !!binary AAEC\n${minimal}`],
        ['tag-binary-key', `!!binary QUI=: x\n${minimal}`],
        ['tag-binary-key-invalid-utf8', `${minimal}citationRoots:\n  !!binary /w==: x\n`],
        ['tag-binary-sources', `${head}sources: !!binary QUJD\n`],
        ['tag-timestamp-1.1', `%YAML 1.1\n---\ntitle: !!timestamp 2001-12-14\n${minimal}`],
        ['tag-set-1.1', `%YAML 1.1\n---\ntitle: !!set {a, b}\n${minimal}`],
        ['tag-omap-1.1', `%YAML 1.1\n---\ntitle: !!omap [a: 1]\n${minimal}`],
        ['yes-no-1.1', `%YAML 1.1\n---\n${minimal}requires:\n  cli: "0.4.0"\nfutureFlags:\n  nativeGate: yes\n`],
        ['yes-no-1.2', `${minimal}requires:\n  cli: "0.4.0"\nfutureFlags:\n  nativeGate: yes\n`],
        ['flow-pair', `${head}sources:\n  ontology: [a: b]\n`],
        ['flow-pair-unknown', `x: [a: b, c]\n${minimal}`],
        ['block-literal', titled('|\n  line one\n  line two\n')],
        ['block-folded', titled('>\n  line one\n  line two\n')],
        ['block-strip', titled('|-\n  text\n')],
        ['block-keep', titled('|+\n  text\n\n')],
        ['block-indent-indicator', titled('|2\n   text\n')],
        ['block-bad', titled('|x\n  text\n')],
        ['plain-multiline', titled('line one\n  line two')],
        ['single-quoted', titled("'it''s'")],
        ['double-escapes', titled('"\\x41 \\u00e9 \\U0001F600 \\t \\n \\0 \\a \\e \\N \\_ \\L \\P"')],
        ['double-bad-escape', titled('"\\q"')],
        ['double-lone-surrogate', titled('"\\ud800"')],
        ['double-lone-low-surrogate', titled('"a\\udc00b"')],
        ['double-surrogate-pair-escapes', titled('"\\ud83d\\ude00"')],
        ['lone-surrogate-key', `"x\\ud800": 1\n${minimal}`],
        ['lone-surrogate-dependency-id', `dependencies: { "@a/\\ud800": "^1.0.0" }\n${minimal}`],
        ['lone-surrogate-dependency-range', `dependencies: { "@a/b": "^1.0.0\\ud800" }\n${minimal}`],
        ['lone-surrogate-provides', `provides: ["\\udc00"]\n${minimal}`],
        ['lone-surrogate-citation-key', `${minimal}citationRoots:\n  "\\ud800": x\n`],
        ['lone-surrogate-source', `${head}sources:\n  ontology: ["a\\ud800.ttl"]\n`],
        // Effect reports each filter a value fails, so one value can earn several issues.
        ['filters-path-untrimmed-nul', `${head}sources:\n  ontology: [" \\0"]\n`],
        ['filters-path-all', `${head}sources:\n  ontology: [" \\0\\ud800"]\n`],
        ['filters-range-untrimmed-invalid', `dependencies: { "@a/b": " foo" }\n${minimal}`],
        ['filters-range-all', `dependencies: { "@a/b": " foo\\ud800" }\n${minimal}`],
        ['filters-title-untrimmed-surrogate', titled('" \\ud800"')],
        ['filters-allowed-import', `${minimal}lint:\n  allowedImports:\n    "urn:a": " \\ud800"\n`],
        ['double-unclosed', titled('"abc')],
        ['single-unclosed', titled("'abc")],
        ['flow-unclosed', `${head.replace('["urn:x:"]', '["urn:x:"')}${tail}`],
        ['flow-trailing-comma', `${head.replace('["urn:x:"]', '["urn:x:",]')}${tail}`],
        ['flow-double-comma', `${head.replace('["urn:x:"]', '["urn:x:",,]')}${tail}`],
        ['flow-map-unclosed', `${head}x: {a: 1\n${tail}`],
        ['no-space-after-colon', `title:value\n${minimal}`],
        ['colon-in-plain', titled('a:b')],
        ['hash-in-plain', titled('a#b')],
        ['comment-after-value', titled('x # comment')],
        ['comments-everywhere', `# head\n${head}# mid\nsources: # c\n  ontology: [a.ttl] # c\n# tail\n`],
        [
            'scalars',
            `a: yes\nb: on\nc: 0o17\nd: 0x1F\ne: .inf\nf: -.inf\ng: .nan\nh: 1e3\ni: ~\nj: null\nk: Null\nl: NULL\nm: True\nn: 1_000\no: +12\np: 012\n${minimal}`,
        ],
        ['schema-version-string', `${head.replace('schemaVersion: 1', 'schemaVersion: "1"')}${tail}`],
        ['schema-version-float', `${head.replace('schemaVersion: 1', 'schemaVersion: 1.0')}${tail}`],
        ['schema-version-hex', `${head.replace('schemaVersion: 1', 'schemaVersion: 0x1')}${tail}`],
        ['schema-key', `$schema: "https://erden.dev/schemas/manifest/v1.json"\n${minimal}`],
        ['proto-key', `__proto__: x\n${minimal}`],
        ['proto-cite', `${minimal}citationRoots:\n  __proto__: p\n  constructor: c\n`],
        ['root-seq', '- a\n- b\n'],
        ['root-scalar', 'hello\n'],
        ['root-null', '~\n'],
        [
            'root-flow-map',
            `{schemaVersion: 1, canonicalIri: "urn:x:y", alias: "@x/y", ownedIriPrefixes: ["urn:x:"], sources: {ontology: [a.ttl]}}`,
        ],
        ['null-value', `title:\n${minimal}`],
        ['null-in-seq', `${head}sources:\n  ontology:\n    -\n    - a.ttl\n`],
        ['unknown-nested', `${minimal}extra: 1\nrequires:\n  cli: "0.4.0"\n  extra: 2\nlint:\n  rule: 1\n`],
        ['unknown-suggestion', `aliass: 1\nsorces: 2\n${minimal}`],
        ['long-implicit-key', `${'k'.repeat(1100)}: v\n${minimal}`],
        ['astral', titled('"a \u{1d4b3} b"')],
        ['astral-key', `\u{1d4b3}: x\n${minimal}`],
        ['nbsp', titled('a\u00a0b')],
        ['control-char', titled('"a\u0001b"')],
        ['control-char-plain', titled('a\u0001b')],
        ['deep-flow-100', `x: ${'['.repeat(100)}${']'.repeat(100)}\n${minimal}`],
        ['deep-flow-500', `x: ${'['.repeat(500)}${']'.repeat(500)}\n${minimal}`],
        ['deep-flow-map-500', `x: ${'{a: '.repeat(500)}1${'}'.repeat(500)}\n${minimal}`],
        [
            'deep-block-100',
            `${minimal}x:\n${Array.from({ length: 100 }, (_, i) => `${' '.repeat(2 * i + 2)}a:`).join('\n')} 1\n`,
        ],
        [
            'huge-sources',
            `${head}sources:\n  ontology:\n${Array.from({ length: 5000 }, (_, i) => `    - src/file-${i}.ttl`).join('\n')}\n`,
        ],
        ['huge-string', titled(JSON.stringify('x'.repeat(100_000)))],
        [
            'huge-bad',
            `${head}sources:\n  ontology:\n${Array.from({ length: 500 }, (_, i) => (i % 2 ? '    - ""' : `    - ok${i}`)).join('\n')}\n`,
        ],
    ];
}

function yamlCases() {
    const cases = [];
    const file = '/project/erden.config.yaml';
    const fileYml = '/project/erden.config.yml';
    for (const { label, value } of valueVariants()) {
        cases.push(parseCase(`yaml/${label}`, file, toYaml(value, false)));
        cases.push(parseCase(`yaml-plain/${label}`, fileYml, toYaml(value, true)));
        cases.push(parseCase(`yaml-flow/${label}`, file, JSON.stringify(value, null, 2)));
    }
    const text = contracts.serializeManifestV1(BASE, 'yaml');
    for (const tools of ['0.3.5', '0.4.0', '0.5.0', '0.4.0-rc.1']) {
        cases.push(parseCase(`yaml-tools-${tools}/base`, file, text, tools));
        cases.push(parseCase(`yaml-tools-${tools}/new-cli`, file, text.replace('cli: "0.4.0"', 'cli: "1.0.0"'), tools));
        cases.push(
            parseCase(
                `yaml-tools-${tools}/unknown`,
                file,
                `foo: 1\n${text.replace('cli: "0.4.0"', 'cli: "0.9.0"')}`,
                tools,
            ),
        );
    }
    for (const [name, value] of yamlRawTexts(text)) {
        cases.push(parseCase(`raw-yaml/${name}`, name.length % 2 ? file : fileYml, value));
    }
    for (let end = 0; end < text.length; end += 5) {
        cases.push(parseCase(`yaml-truncate/${end}`, file, text.slice(0, end)));
    }
    const next = generator(0x7a31);
    const alphabet = ' \n\t:-"\'[]{},#&*!|>?%@`0aZ.';
    for (let index = 0; index < 500; index += 1) {
        const chars = [...text];
        const flips = 1 + (next() % 3);
        for (let flip = 0; flip < flips; flip += 1) {
            chars[next() % chars.length] = alphabet[next() % alphabet.length];
        }
        const flipped = chars.join('');
        if (namesEmail(flipped)) {
            continue;
        }
        cases.push(parseCase(`yaml-flip/${index}`, index % 2 ? file : fileYml, flipped));
    }
    for (const [name, path] of [
        ['explicit-yaml', '/p/manifest.yaml'],
        ['explicit-yml', '/p/m.yml'],
        ['relative', 'sub/erden.config.yml'],
    ]) {
        cases.push(parseCase(`yaml-path/${name}`, path, text));
    }
    return cases;
}

if (process.argv[2] === '--isolated') {
    const input = JSON.parse(readFileSync(0, 'utf8'));
    process.stdout.write(JSON.stringify(parseCase(input.label, input.filePath, input.text, input.tools)));
    process.exit(0);
}

const golden = {
    cwd: CWD,
    parse: [...jsonCases(), ...tomlCases(), ...yamlCases()],
    serialize: serializeCases(),
    dates: dateCases(),
};
process.cwd = realCwd;
// One JSON value per line: the shared cwd, then each parse, serialize and date case.
const lines = [
    { kind: 'meta', cwd: golden.cwd },
    ...golden.parse.map((entry) => ({ kind: 'parse', ...entry })),
    ...golden.serialize.map((entry) => ({ kind: 'serialize', ...entry })),
    ...golden.dates.map(([text, valid]) => ({ kind: 'date', text, valid })),
];
// The repository audit bounds every file at 5 MB, so the lines are written as shards of at most 4 MB each.
const SHARD_BYTES = 4_000_000;
const shards = [];
let shard = '';
for (const line of lines) {
    const text = `${JSON.stringify(line)}\n`;
    if (shard.length > 0 && Buffer.byteLength(shard) + Buffer.byteLength(text) > SHARD_BYTES) {
        shards.push(shard);
        shard = '';
    }
    shard += text;
}
shards.push(shard);
function shardName(index) {
    return `manifest-${String(index + 1).padStart(2, '0')}.jsonl`;
}
if (check) {
    const stale = [];
    for (const [index, expected] of shards.entries()) {
        let current = '';
        try {
            current = readFileSync(join(goldenDir, shardName(index)), 'utf8');
        } catch {}
        if (current !== expected) {
            stale.push(shardName(index));
        }
    }
    const extra = readdirSync(goldenDir).filter(
        (name) => /^manifest-\d{2}\.jsonl$/u.test(name) && name > shardName(shards.length - 1),
    );
    if (stale.length !== 0 || extra.length !== 0) {
        console.error(`stale goldens: ${[...stale, ...extra].join(', ')}`);
        process.exit(1);
    }
    console.log('goldens are current');
} else {
    for (const name of readdirSync(goldenDir).filter((entry) => /^manifest(-\d{2})?\.jsonl$/u.test(entry))) {
        rmSync(join(goldenDir, name));
    }
    for (const [index, text] of shards.entries()) {
        writeFileSync(join(goldenDir, shardName(index)), text);
    }
    console.log(
        `wrote ${golden.parse.length} parse cases, ${golden.serialize.length} serialize cases and ${golden.dates.length} date cases`,
    );
}
