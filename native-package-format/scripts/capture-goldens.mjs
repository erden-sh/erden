#!/usr/bin/env node
// Captures the differential goldens of native-package-format from the TypeScript package (packages/package-format).
//
//   node native-package-format/scripts/capture-goldens.mjs          # rewrite tests/goldens/*.json
//   node native-package-format/scripts/capture-goldens.mjs --check  # regenerate in memory, fail if a golden differs
//
// It needs the package's dist (`pnpm --filter @erden/package-format build`). Every case's input and the TypeScript's
// answer (bytes as hex, or error code and message) go into the goldens; tests/differential.rs replays the inputs
// through the Rust port and compares. Inputs are JSON rather than trees on disk so that NFD/NFC spellings, case twins,
// backslashes, control characters and modes survive exactly.

import { createHash } from 'node:crypto';
import {
    chmodSync,
    mkdtempSync,
    mkdirSync,
    readFileSync,
    readdirSync,
    renameSync,
    lstatSync,
    rmSync,
    symlinkSync,
    writeFileSync,
} from 'node:fs';
import { createRequire } from 'node:module';
import { tmpdir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';
import { gzipSync } from 'node:zlib';

const here = dirname(fileURLToPath(import.meta.url));
const crateRoot = resolve(here, '..');
const packageRoot = resolve(crateRoot, '../packages/package-format');
const pf = await import(pathToFileURL(join(packageRoot, 'dist/index.js')).href);
const requireFromPackage = createRequire(join(packageRoot, 'package.json'));
const { Effect, Exit, Cause } = await import(pathToFileURL(requireFromPackage.resolve('effect')).href);

const check = process.argv.includes('--check');
const goldensDir = join(crateRoot, 'tests/goldens');

const encoder = new TextEncoder();
function hex(bytes) {
    return Buffer.from(bytes).toString('hex');
}
function sha(bytes) {
    return createHash('sha256').update(bytes).digest('hex');
}
function digest(label) {
    return sha(encoder.encode(label));
}

function failure(error) {
    if (error && typeof error === 'object' && 'code' in error && typeof error.code === 'string') {
        return { error: { code: error.code, message: error.message } };
    }
    return { error: { code: 'exception', message: String(error?.name ?? error) } };
}

function attempt(fn) {
    try {
        return { ok: fn() };
    } catch (error) {
        return failure(error);
    }
}

async function attemptAsync(fn) {
    try {
        return { ok: await fn() };
    } catch (error) {
        return failure(error);
    }
}

// ---------------------------------------------------------------------------------------------------------------
// Paths and collisions

const pathInputs = [
    'a.ttl',
    'dir/file.ttl',
    'dir\\file.ttl',
    'cafe\u0301.ttl',
    'caf\u00e9.ttl',
    '',
    '/abs',
    '\\abs',
    '//unc/share',
    'C:/x',
    'c:x',
    '../x',
    'a/../b',
    './a',
    'a/./b',
    'a//b',
    'a/',
    'x.',
    'x ',
    'a<b',
    'a>b',
    'a:b',
    'a"b',
    'a|b',
    'a?b',
    'a*b',
    'a\u0001b',
    'a\u007fb',
    'con',
    'CON.txt',
    'con.tar.gz',
    'aux/x',
    'nul',
    'prn.md',
    'COM1',
    'com\u00b9.txt',
    'LPT\u00b3',
    'COM0',
    'LPT10',
    'CONIN$',
    'conout$.log',
    'console',
    'con.\u2028x',
    'con.\u2029',
    'a\u2028b',
    'données/été.ttl',
    '日本語/ファイル.ttl',
    '\u{1F981}/lion.txt',
    'x'.repeat(240),
    'x'.repeat(241),
    'é'.repeat(120),
    'é'.repeat(121),
    Array.from({ length: 32 }, () => 'd').join('/'),
    Array.from({ length: 33 }, () => 'd').join('/'),
    'Ω/ﬃ.txt',
    'ß',
    'İ',
    '\u212b',
    'A\u030a',
];

const collisionKeyInputs = [
    'Σ',
    'ς',
    'σ',
    'ΣΑΣ',
    'ß',
    'SS',
    'İ',
    'i\u0307',
    'ﬃ',
    'Å',
    '\u212b',
    'A\u030a',
    'Ǆ',
    'ǅ',
    'ǆ',
    'ꭰ',
    'Ꭰ',
];

const conflictSets = [
    [
        ['a', 'file'],
        ['b', 'file'],
    ],
    [
        ['a', 'file'],
        ['a', 'file'],
    ],
    [
        ['A', 'file'],
        ['a', 'file'],
    ],
    [
        ['caf\u00e9', 'file'],
        ['cafe\u0301', 'file'],
    ],
    [
        ['Σ.txt', 'file'],
        ['ς.txt', 'file'],
    ],
    [
        ['ß.txt', 'file'],
        ['SS.txt', 'file'],
    ],
    [
        ['İ.txt', 'file'],
        ['i\u0307.txt', 'file'],
    ],
    [
        ['a', 'file'],
        ['a/b', 'file'],
    ],
    [
        ['a/b', 'file'],
        ['a', 'file'],
    ],
    [
        ['a', 'directory'],
        ['a/b', 'file'],
    ],
    [
        ['x/Y/z', 'file'],
        ['x/y', 'directory'],
    ],
    [
        ['\u212b', 'file'],
        ['\u00c5', 'file'],
    ],
];

function capturePaths() {
    return {
        normalize: pathInputs.map((input) => ({ input, result: attempt(() => pf.normalizePackagePath(input)) })),
        collisionKeys: collisionKeyInputs.map((input) => ({ input, key: pf.portablePathCollisionKey(input) })),
        conflicts: conflictSets.map((records) => {
            const typed = records.map(([path, kind]) => ({ path, kind }));
            const tracker = new pf.PortablePathConflictTracker();
            return {
                records: typed,
                batch: attempt(() => {
                    pf.assertNoPortablePathConflicts(typed);
                    return true;
                }),
                tracker: attempt(() => {
                    for (const record of typed) {
                        tracker.add(record);
                    }
                    return true;
                }),
            };
        }),
    };
}

// ---------------------------------------------------------------------------------------------------------------
// Ignore rules

const ignoreQueryPaths = [
    'a.ttl',
    'build/out.ttl',
    'build',
    'src/build/x.ttl',
    'docs/readme.md',
    'docs/keep.md',
    'x.log',
    'deep/nested/x.log',
    'keep.log',
    'notes.tmp',
    '#hash.txt',
    '!bang.txt',
    'trailing ',
    'trailing',
    'sp ace.txt',
    'a?c.txt',
    'abc.txt',
    'a/b/c/d.txt',
    'a/x/y/d.txt',
    'root.txt',
    'sub/root.txt',
    'caf\u00e9/x.txt',
    'cafe\u0301/x.txt',
    'dir\\win.txt',
    '.git/config',
    '.gitignore',
    '.erdenignore',
    '.erden/x',
    '.erden',
    '.git',
    '.github/workflow.yml',
    '.erdenx',
    'line\u2028sep/x.txt',
    'lib/[abc].txt',
    'lib/b.txt',
    'z/a.txt',
];

const packageIgnoreCases = [
    { name: 'none' },
    { name: 'gitignore-only', gitIgnore: 'build/\n*.log\n!keep.log\n' },
    { name: 'erden-precedence', erdenIgnore: '*.tmp\n', gitIgnore: '*.log\n' },
    { name: 'empty-erden-overrides-git', erdenIgnore: '', gitIgnore: '*\n' },
    {
        name: 'syntax',
        erdenIgnore:
            '# comment\n\n/root.txt\ndocs/\n!docs/keep.md\n\\#hash.txt\n\\!bang.txt\ntrailing\\ \nsp\\ ace.txt\na?c.txt\na/**/d.txt\n**/x.log\nlib/[abc].txt\nline\u2028sep/**\n',
    },
    { name: 'crlf', erdenIgnore: 'build/\r\n*.log\r\n!keep.log\r\n' },
    { name: 'trailing-spaces', erdenIgnore: 'trailing   \nsp\\ ace.txt  \n' },
    { name: 'reinclude-under-ignored-parent', erdenIgnore: 'docs/\n!docs/keep.md\n!docs/\n' },
    { name: 'nfd-pattern', erdenIgnore: 'cafe\u0301/\n' },
    { name: 'double-star', erdenIgnore: '**\n!a.ttl\n' },
    { name: 'triple-star', erdenIgnore: 'a/***/d.txt\n' },
    { name: 'bom', erdenIgnore: '\ufeffbuild/\n' },
    { name: 'invalid-utf8', erdenIgnoreHex: 'ff0a' },
    { name: 'invalid-utf8-unselected', erdenIgnore: 'x\n', gitIgnoreHex: 'ff0a' },
    { name: 'bang-only', erdenIgnore: '!\n/\n\\\n' },
    { name: 'regex-metachars', erdenIgnore: 'a+b(c)|d{1}^$.txt\n' },
];

function ignoreBytes(text, hexText) {
    if (hexText !== undefined) {
        return Uint8Array.from(Buffer.from(hexText, 'hex'));
    }
    return text === undefined ? undefined : encoder.encode(text);
}

function capturePackageIgnore() {
    return packageIgnoreCases.map((testCase) => {
        const erden = ignoreBytes(testCase.erdenIgnore, testCase.erdenIgnoreHex);
        const git = ignoreBytes(testCase.gitIgnore, testCase.gitIgnoreHex);
        const input = {};
        if (erden !== undefined) {
            input.erdenIgnore = erden;
        }
        if (git !== undefined) {
            input.gitIgnore = git;
        }
        const result = attempt(() => {
            const policy = pf.makePackageIgnorePolicy(input);
            return {
                selected: policy.selectedIgnoreFile,
                paths: ignoreQueryPaths.map((path) => [policy.isAlwaysExcluded(path), policy.isIgnored(path)]),
            };
        });
        return {
            name: testCase.name,
            erdenIgnoreHex: erden === undefined ? null : hex(erden),
            gitIgnoreHex: git === undefined ? null : hex(git),
            paths: ignoreQueryPaths,
            result,
        };
    });
}

const gitQueries = [
    ['a.ttl', false],
    ['build', true],
    ['build', false],
    ['build/out.ttl', false],
    ['src/build', true],
    ['x.log', false],
    ['deep/nested/x.log', false],
    ['keep.log', false],
    ['root.txt', false],
    ['sub/root.txt', false],
    ['docs/a.md', false],
    ['a/b', false],
    ['a/x/b', false],
    ['a/x/y/b', false],
    ['abc', false],
    ['a-c', false],
    ['a]c', false],
    ['a/c', false],
    ['a\\c', false],
    ['[x', false],
    ['foo/bar', true],
    ['foo/bar/baz', false],
    ['x/foo', false],
    ['star*', false],
    ['qm?', false],
    ['#c', false],
    ['!n', false],
    ['t ', false],
    ['t', false],
    ['caf\u00e9', false],
    ['cafe\u0301', false],
    ['line\u2028sep/x', false],
    ['bé', false],
    ['b/', false],
    ['m-', false],
    ['m!', false],
    ['m^', false],
    ['m/', false],
];

const gitIgnoreCases = [
    { name: 'basic', text: 'build/\n*.log\n!keep.log\n/root.txt\n' },
    { name: 'middle-slash', text: 'docs/*.md\na/**/b\n' },
    { name: 'brackets', text: 'a[bc]c\na[!b]c\na[^b]c\na[]]c\na[a-c]c\n[x\n' },
    { name: 'bracket-escapes', text: 'a[\\]]c\na[\\-]c\nm[-]\nm[!-]\nm[\\^]\n' },
    { name: 'bracket-dash-ranges', text: 'a[!--z]c\nb[a-é]\n' },
    { name: 'reversed-range', text: 'a[z-a]c\n' },
    { name: 'double-dash-range', text: 'a[a--]c\n' },
    { name: 'escapes', text: 'star\\*\nqm\\?\n\\#c\n\\!n\nt\\ \n' },
    { name: 'trailing-backslash', text: 'abc\\\n' },
    { name: 'leading-double-star', text: '**/foo\nfoo/**\n' },
    { name: 'directory-only', text: 'foo/bar/\n' },
    { name: 'escaped-slash-dir', text: 'b\\/\n' },
    { name: 'multiple-slashes', text: '//root.txt\nbuild//\n' },
    { name: 'nfd', text: 'cafe\u0301\n' },
    { name: 'line-sep', text: 'line\u2028sep/**\n' },
    { name: 'crlf', text: 'build/\r\n*.log\r\n' },
    { name: 'bom', hex: 'efbbbf6275696c640a' },
    { name: 'invalid-utf8', hex: 'c30a' },
    { name: 'empty', text: '# only a comment\n\n' },
    { name: 'classes-negated-slash', text: 'm[!a]\nm[/]\n' },
];

function captureGitIgnore() {
    return gitIgnoreCases.map((testCase) => {
        const bytes = testCase.hex !== undefined ? Buffer.from(testCase.hex, 'hex') : encoder.encode(testCase.text);
        const result = attempt(() => {
            const rules = pf.makeGitIgnoreRules(Uint8Array.from(bytes));
            return {
                isEmpty: rules.isEmpty,
                matches: gitQueries.map(([path, isDirectory]) => rules.match(path, isDirectory) ?? null),
            };
        });
        return { name: testCase.name, hex: hex(bytes), queries: gitQueries, result };
    });
}

// ---------------------------------------------------------------------------------------------------------------
// Semantic versions

const versions = [
    '1.0.0',
    '1.2.3',
    '1.2.3-alpha',
    '1.2.3-alpha.1',
    '1.2.3-alpha.beta',
    '1.2.3-0',
    '1.2.3-beta.11',
    '1.2.3-beta.2',
    '1.2.4',
    '1.3.0',
    '2.0.0',
    '2.0.0-rc.1',
    '0.0.1',
    '0.0.2',
    '0.1.0',
    '0.1.5',
    '0.2.0',
    '3.0.1+erden.1',
    '3.0.1+erden.10',
    '3.0.1+erden.2',
    '3.0.1+build.5',
    '3.0.1',
    '3.0.2',
    'v1.2.3',
    ' 1.2.3 ',
    '01.2.3',
    '1.2',
    '1.2.3-01',
    '1.2.3-',
    '9007199254740991.0.0',
    '9007199254740992.0.0',
    '1.2.3-9007199254740993',
    '1.2.3-x.9007199254740993',
    '1.2.3-x.9007199254740992',
    '\ufeff1.2.3',
    '1.2.3\u00a0',
    '',
    `1.2.3-${'a'.repeat(300)}`,
    '1.0.0-alpha.1+build',
];

const ranges = [
    '*',
    '',
    '1.2.3',
    '=1.2.3',
    'v1.2.3',
    '>=1.2.3',
    '>1.2.3',
    '<2.0.0',
    '<=1.2.3',
    '^1.2.3',
    '^0.1.0',
    '^0.0.1',
    '^1.2.3-alpha',
    '^0.0.1-beta',
    '^1.x',
    '^0.x',
    '^0.1.x',
    '~1.2.3',
    '~1.2',
    '~1',
    '~1.2.3-alpha.1',
    '~>1.2.3',
    '1.x',
    '1.2.x',
    'x',
    'X.x.x',
    '1.2.*',
    '>1.x',
    '>1.2.x',
    '<=1.x',
    '<=1.2.x',
    '<1.x',
    '>=1.x',
    '>x',
    '<*',
    '1.2.3 - 2.0.0',
    '1.2 - 2',
    '1.2.3-alpha - 2.0.0-rc.1',
    'x - 2',
    '1.2.3 - x',
    '>=1.2.3 <2.0.0',
    '>= 1.2.3 < 2.0.0',
    '>=1.2.3 || <0.1.0',
    '1.2.3-beta || *',
    '<0.0.0-0',
    '<0.0.0-0 || 1.x',
    '>=0.0.0',
    '>=1.2.3-alpha.1 <1.2.4',
    '^ 1.2.3',
    '~ 1.2.3',
    '1.2.3+build',
    '1.2.3 +build',
    '3.0.1+erden.2',
    '3.0.1-rc.1+erden.2',
    '^3.0.1+erden.2',
    '  ^1.2.3  ',
    '^1.2.3\u3000',
    '\ufeff^1.2.3',
    'not a range',
    '>>1.2.3',
    '1.2.3.4',
    '^9007199254740991.0.0',
    '~9007199254740990',
    '>9007199254740990.x',
    '^99999999999999999999.0.0',
    '1.x.3',
    '*.1',
    '>=1.0.0 || not',
    '||',
    '1.2.3 ||',
    `^1.2.3-${'a'.repeat(260)}`,
];

const comparePairs = [
    ['1.0.0', '2.0.0'],
    ['1.2.3-alpha', '1.2.3'],
    ['1.2.3-alpha.1', '1.2.3-alpha.beta'],
    ['1.2.3-beta.2', '1.2.3-beta.11'],
    ['1.2.3-0', '1.2.3-alpha'],
    ['3.0.1', '3.0.1+erden.1'],
    ['3.0.1+erden.2', '3.0.1+erden.10'],
    ['3.0.1+erden.10', '3.0.1+build.5'],
    ['3.0.1+zeta', '3.0.1+alpha'],
    ['3.0.1+erden.9', '3.0.2'],
    ['1.2.3-x.9007199254740993', '1.2.3-x.9007199254740992'],
    ['1.2.3', '1.2.3'],
    ['v1.2.3', '1.2.3'],
    ['nope', '1.2.3'],
];

function captureSemver() {
    return {
        versions,
        ranges,
        publishable: versions.map((version) => pf.isPublishableVersion(version)),
        supportedRanges: ranges.map((range) => pf.isSupportedRange(range)),
        satisfies: ranges.map((range) => versions.map((version) => pf.satisfiesRange(version, range))),
        compare: comparePairs.map(([left, right]) => ({
            left,
            right,
            result: attempt(() => Math.sign(pf.compareVersions(left, right))),
        })),
    };
}

// ---------------------------------------------------------------------------------------------------------------
// Encoding

const validator = { version: '2.1.0', sha256: digest('validator') };
const reasoner = { version: '0.9.4', sha256: digest('reasoner') };

function baseInput(files, overrides = {}) {
    return {
        canonicalIri: 'https://example.org/ontologies/demo',
        version: '1.0.0',
        dependencies: [],
        validator,
        reasoner,
        files,
        ...overrides,
    };
}

function text(path, body, executable = false) {
    return { path, bytes: encoder.encode(body), executable };
}

/** Deterministic bytes (a 32-bit LCG's high bytes); goldens record `{ length, seed }` instead of the bytes. */
function generated(path, length, seed, executable = false) {
    return { path, bytes: bigBytes(length, seed), executable, generator: { length, seed } };
}

function bigBytes(length, seed) {
    const bytes = new Uint8Array(length);
    let value = seed;
    for (let index = 0; index < length; index += 1) {
        value = (Math.imul(value, 1103515245) + 12345) >>> 0;
        bytes[index] = value >>> 24;
    }
    return bytes;
}

function dep(canonicalIri, version, requested) {
    return {
        canonicalIri,
        version,
        requested,
        archiveSha256: digest(`${canonicalIri}@${version}`),
    };
}

const longPath = `${'a'.repeat(60)}/${'b'.repeat(60)}/${'c'.repeat(50)}.ttl`;

const encodeCases = [
    { name: 'minimal', input: baseInput([text('ontology.ttl', '@prefix ex: <https://example.org/> .\n')]) },
    { name: 'empty-package', input: baseInput([]) },
    {
        name: 'nested-and-executable',
        input: baseInput([
            text('src/a/b/c.ttl', 'c'),
            text('bin/run.sh', '#!/bin/sh\necho hi\n', true),
            text('README.md', '# Demo\n'),
            text('src/a/z.ttl', 'z'),
        ]),
    },
    {
        name: 'unicode-names',
        input: baseInput([
            text('données/été.ttl', 'fr'),
            text('日本語/ファイル.ttl', 'ja'),
            text('\u{1F981}/lion.txt', 'lion'),
            text('Ω.txt', 'omega'),
            text('Z.txt', 'Z'),
            text('a\u2028b.txt', 'line separator'),
        ]),
    },
    { name: 'nfd-input-normalized', input: baseInput([text('cafe\u0301.ttl', 'nfd')]) },
    { name: 'nfd-nfc-duplicate', input: baseInput([text('cafe\u0301.ttl', 'nfd'), text('caf\u00e9.ttl', 'nfc')]) },
    { name: 'case-twins', input: baseInput([text('A.txt', 'A'), text('a.txt', 'a')]) },
    { name: 'sigma-twins', input: baseInput([text('Σ.txt', '1'), text('ς.txt', '2')]) },
    { name: 'eszett-twins', input: baseInput([text('ß.txt', '1'), text('SS.txt', '2')]) },
    { name: 'dotted-i-twins', input: baseInput([text('İ.txt', '1'), text('i\u0307.txt', '2')]) },
    { name: 'backslash-separators', input: baseInput([text('dir\\file.txt', 'win')]) },
    { name: 'backslash-duplicate', input: baseInput([text('dir\\file.txt', 'win'), text('dir/file.txt', 'posix')]) },
    { name: 'file-vs-directory', input: baseInput([text('a', 'file'), text('a/b', 'nested')]) },
    { name: 'long-path-prefix-split', input: baseInput([text(longPath, 'long')]) },
    { name: 'path-240-bytes', input: baseInput([text(`${'p'.repeat(119)}/${'q'.repeat(120)}`, 'max')]) },
    { name: 'path-241-bytes', input: baseInput([text(`${'p'.repeat(120)}/${'q'.repeat(120)}`, 'over')]) },
    { name: 'segment-unsplittable', input: baseInput([text('s'.repeat(150), 'one long segment')]) },
    { name: 'depth-32', input: baseInput([text(Array.from({ length: 32 }, (_, i) => `d${i}`).join('/'), 'deep')]) },
    { name: 'depth-33', input: baseInput([text(Array.from({ length: 33 }, (_, i) => `d${i}`).join('/'), 'deeper')]) },
    { name: 'traversal', input: baseInput([text('../escape.txt', 'x')]) },
    { name: 'absolute', input: baseInput([text('/etc/passwd', 'x')]) },
    { name: 'drive', input: baseInput([text('C:\\evil.txt', 'x')]) },
    { name: 'unc', input: baseInput([text('\\\\server\\share\\x', 'x')]) },
    { name: 'reserved', input: baseInput([text('docs/con.txt', 'x')]) },
    { name: 'control-character', input: baseInput([text('a\u0007.txt', 'x')]) },
    { name: 'trailing-dot', input: baseInput([text('dir./x.txt', 'x')]) },
    { name: 'empty-path', input: baseInput([text('', 'x')]) },
    { name: 'generated-path', input: baseInput([text('.erden/package-manifest.json', '{}')]) },
    {
        name: 'always-excluded',
        input: baseInput([
            text('.git/config', 'x'),
            text('.erden/cache', 'x'),
            text('.gitignore', ''),
            text('.github/ci.yml', 'kept'),
            text('ok.ttl', 'ok'),
        ]),
    },
    { name: 'erden-case-twin', input: baseInput([text('.Erden/x', 'x'), text('ok.ttl', 'ok')]) },
    {
        name: 'gitignore-selected',
        input: baseInput([
            text('.gitignore', 'build/\n*.log\n!keep.log\n'),
            text('build/out.ttl', 'x'),
            text('x.log', 'x'),
            text('keep.log', 'kept'),
            text('src/a.ttl', 'a'),
        ]),
    },
    {
        name: 'erdenignore-precedence',
        input: baseInput([
            text('.gitignore', '*.ttl\n'),
            text('.erdenignore', 'docs/\n!docs/keep.md\n'),
            text('docs/drop.md', 'x'),
            text('docs/keep.md', 'still dropped: parent ignored'),
            text('a.ttl', 'kept'),
        ]),
    },
    { name: 'ignore-bom', input: baseInput([text('.erdenignore', '\ufeffx\n'), text('a.ttl', 'a')]) },
    {
        name: 'ignore-invalid-utf8',
        input: baseInput([{ path: '.erdenignore', bytes: Uint8Array.of(0xff), executable: false }, text('a.ttl', 'a')]),
    },
    {
        name: 'ignore-everything',
        input: baseInput([text('.erdenignore', '*\n'), text('a.ttl', 'a'), text('b/c.ttl', 'c')]),
    },
    {
        name: 'binary-and-empty-files',
        input: baseInput([
            { path: 'empty.bin', bytes: new Uint8Array(), executable: false },
            { path: 'zeros.bin', bytes: new Uint8Array(1024), executable: true },
            { path: 'bytes.bin', bytes: Uint8Array.from({ length: 256 }, (_, i) => i), executable: false },
        ]),
    },
    {
        name: 'multi-block-file',
        large: true,
        input: baseInput([generated('big.bin', 200_000, 7), text('z.ttl', 'z')]),
    },
    {
        name: 'many-files',
        input: baseInput(
            Array.from({ length: 60 }, (_, i) => text(`f/${String(60 - i).padStart(3, '0')}.ttl`, `${i}`)),
        ),
    },
    {
        name: 'dependencies-sorted',
        input: baseInput([text('a.ttl', 'a')], {
            dependencies: [
                dep('https://example.org/z', '2.0.0', '^2.0.0'),
                dep('https://example.org/a', '1.4.0', '~1.4'),
                dep('https://example.org/m', '1.0.0-rc.2', '>=1.0.0-rc.1 <1.0.0'),
                dep('https://example.org/e', '3.0.1+erden.2', '3.0.1+erden.2'),
                dep('https://example.org/f', '3.0.1+erden.3', '^3.0.1'),
                dep('urn:isbn:0451450523', '1.0.0', '*'),
            ],
        }),
    },
    {
        name: 'dependency-self',
        input: baseInput([], { dependencies: [dep('https://example.org/ontologies/demo', '1.0.0', '1.0.0')] }),
    },
    {
        name: 'dependency-duplicate',
        input: baseInput([], {
            dependencies: [
                dep('https://example.org/x', '1.0.0', '1.0.0'),
                dep('https://example.org/x', '1.1.0', '^1.0.0'),
            ],
        }),
    },
    {
        name: 'dependency-unsatisfied',
        input: baseInput([], { dependencies: [dep('https://example.org/x', '2.0.0', '^1.0.0')] }),
    },
    {
        name: 'dependency-prerelease-star',
        input: baseInput([], { dependencies: [dep('https://example.org/x', '1.0.0-rc.1', '*')] }),
    },
    {
        name: 'dependency-bad-range',
        input: baseInput([], { dependencies: [dep('https://example.org/x', '1.0.0', 'not a range')] }),
    },
    {
        name: 'dependency-padded-range',
        input: baseInput([], { dependencies: [dep('https://example.org/x', '1.0.0', ' 1.0.0')] }),
    },
    {
        name: 'dependency-build-range',
        input: baseInput([], { dependencies: [dep('https://example.org/x', '1.0.0+erden.1', '^1.0.0+erden.1')] }),
    },
    {
        name: 'dependency-bad-digest',
        input: baseInput([], {
            dependencies: [{ ...dep('https://example.org/x', '1.0.0', '1.0.0'), archiveSha256: 'ABC' }],
        }),
    },
    { name: 'version-prerelease', input: baseInput([], { version: '1.0.0-alpha.1' }) },
    { name: 'version-build', input: baseInput([], { version: '1.0.0+erden.4' }) },
    { name: 'version-leading-zero', input: baseInput([], { version: '01.0.0' }) },
    { name: 'version-v-prefix', input: baseInput([], { version: 'v1.0.0' }) },
    { name: 'version-unsafe-integer', input: baseInput([], { version: '9007199254740992.0.0' }) },
    { name: 'version-empty', input: baseInput([], { version: '' }) },
    { name: 'tool-version-invalid', input: baseInput([], { validator: { version: '2.1', sha256: digest('v') } }) },
    {
        name: 'tool-digest-uppercase',
        input: baseInput([], { reasoner: { version: '1.0.0', sha256: digest('r').toUpperCase() } }),
    },
    ...[
        'https://EXAMPLE.org/x',
        'https://Example.Org:8443/x?q=1#f',
        'https://example.org',
        'http://example.org:80/x',
        'https://example.org:443/x',
        'urn:isbn:0451450523',
        'https://bücher.example/x',
        'https://xn--bcher-kva.example/x',
        'https://user@example.org/x',
        'https://example.org/a b',
        'https://example.org/a%20b',
        'HTTPS://example.org/x',
        'https://example.org/./a/../b',
        'https://[::1]/x',
        'https://[0:0::1]/x',
        'https://127.1/x',
        'file:///etc/x',
        'mailto:someone@example.org',
        'not a url',
        'https://exa mple.org/',
        'https://example.org/é',
        'https://example.org/%C3%A9',
        'https://EXAMPLE.org:8080/x',
        'https://ÉXAMPLE.org/x',
        'tag:example.org,2026:demo',
        '',
    ].map((iri, index) => ({ name: `iri-${index}`, input: baseInput([], { canonicalIri: iri }) })),
];

const kindCases = [
    { name: 'kind-symlink', input: baseInput([{ path: 'link', kind: 'symlink', linkTarget: '/etc/passwd' }]) },
    { name: 'kind-hardlink', input: baseInput([{ path: 'hard', kind: 'hardlink', linkTarget: 'x' }]) },
    { name: 'kind-device', input: baseInput([{ path: 'dev', kind: 'device' }]) },
    {
        name: 'kind-symlink-ignored-still-refused',
        input: baseInput([text('.erdenignore', 'link\n'), { path: 'link', kind: 'symlink', linkTarget: 'x' }]),
    },
    {
        name: 'kind-after-bad-path',
        input: baseInput([text('../x', 'x'), { path: 'link', kind: 'symlink', linkTarget: 'x' }]),
    },
];

function serializeInput(input) {
    return {
        ...input,
        files: input.files.map((file) => ({
            path: file.path,
            ...(file.generator === undefined
                ? { bytesHex: file.bytes === undefined ? '' : hex(file.bytes) }
                : { generator: file.generator }),
            executable: file.executable ?? false,
            kind: file.kind ?? 'file',
        })),
    };
}

function encodedSummary(result, large) {
    return {
        archiveHex: large || result.archiveBytes.length > 32_768 ? null : hex(result.archiveBytes),
        archiveLength: result.archiveBytes.length,
        archiveSha256: result.archiveSha256,
        manifestHex: hex(result.manifestBytes),
        manifestSha256: result.manifestSha256,
    };
}

function captureEncode() {
    const codecCases = encodeCases.map((testCase) => ({
        name: testCase.name,
        api: 'codec',
        input: serializeInput(testCase.input),
        result: attempt(() => encodedSummary(pf.encodePackage(testCase.input), testCase.large === true)),
        reference: attempt(() => {
            const fixture = pf.encodeReferencePackageFixture(testCase.input);
            return { ...encodedSummary(fixture, true), selectedIgnoreFile: fixture.selectedIgnoreFile };
        }),
    }));
    const referenceCases = kindCases.map((testCase) => ({
        name: testCase.name,
        api: 'reference',
        input: serializeInput(testCase.input),
        result: null,
        reference: attempt(() => {
            const fixture = pf.encodeReferencePackageFixture(testCase.input);
            return { ...encodedSummary(fixture, false), selectedIgnoreFile: fixture.selectedIgnoreFile };
        }),
    }));
    return [...codecCases, ...referenceCases];
}

// ---------------------------------------------------------------------------------------------------------------
// Archives for validation and extraction

function encodeOk(files, overrides) {
    return pf.encodePackage(baseInput(files, overrides)).archiveBytes;
}

function crc32(bytes) {
    let value = 0xffffffff;
    for (const byte of bytes) {
        value ^= byte;
        for (let bit = 0; bit < 8; bit += 1) {
            value = value & 1 ? 0xedb88320 ^ (value >>> 1) : value >>> 1;
        }
    }
    return (value ^ 0xffffffff) >>> 0;
}

/** The stored payload of a V1-profile member (any block lengths). */
function gunzipStored(archive) {
    const parts = [];
    let offset = 10;
    for (;;) {
        const final = archive[offset] & 1;
        const length = archive[offset + 1] | (archive[offset + 2] << 8);
        parts.push(archive.subarray(offset + 5, offset + 5 + length));
        offset += 5 + length;
        if (final) {
            break;
        }
    }
    return Buffer.concat(parts);
}

/** A member of stored blocks of `blockSize` (and optionally an empty block inserted after the first). */
function gzipStoredWith(tar, blockSize, emptyBlock = false) {
    const chunks = [Uint8Array.of(0x1f, 0x8b, 0x08, 0x00, 0, 0, 0, 0, 0x00, 0xff)];
    const pieces = [];
    for (let offset = 0; offset < tar.length; offset += blockSize) {
        pieces.push(tar.subarray(offset, Math.min(tar.length, offset + blockSize)));
    }
    if (emptyBlock) {
        pieces.splice(1, 0, new Uint8Array());
    }
    pieces.forEach((piece, index) => {
        const final = index === pieces.length - 1 ? 1 : 0;
        const complement = ~piece.length & 0xffff;
        chunks.push(Uint8Array.of(final, piece.length & 0xff, piece.length >>> 8, complement & 0xff, complement >>> 8));
        chunks.push(piece);
    });
    const footer = Buffer.alloc(8);
    footer.writeUInt32LE(crc32(tar), 0);
    footer.writeUInt32LE(tar.length >>> 0, 4);
    chunks.push(footer);
    return Buffer.concat(chunks);
}

function regzip(tar) {
    return pf.gzipReferenceBytes(Uint8Array.from(tar));
}

/** Patch a USTAR header (block index in the tar) and fix its checksum. */
function patchHeader(tar, blockIndex, patches) {
    const copy = Buffer.from(tar);
    const start = blockIndex * 512;
    for (const [offset, bytes] of patches) {
        Buffer.from(bytes).copy(copy, start + offset);
    }
    copy.fill(0x20, start + 148, start + 156);
    let sum = 0;
    for (let i = 0; i < 512; i += 1) {
        sum += copy[start + i];
    }
    Buffer.from(sum.toString(8).padStart(6, '0')).copy(copy, start + 148);
    copy[start + 154] = 0;
    copy[start + 155] = 0x20;
    return copy;
}

function headerIndexOf(tar, archivePath) {
    for (let offset = 0; offset + 512 <= tar.length; offset += 512) {
        const name = tar.subarray(offset, offset + 100);
        const end = name.indexOf(0);
        const value = Buffer.from(name.subarray(0, end === -1 ? 100 : end)).toString('utf8');
        if (value === archivePath) {
            return offset / 512;
        }
    }
    throw new Error(`no header ${archivePath}`);
}

function manifestFor(files) {
    return {
        formatVersion: 1,
        archiveRoot: 'package/',
        generatedManifestPath: '.erden/package-manifest.json',
        canonicalIri: 'https://example.org/ontologies/demo',
        version: '1.0.0',
        dependencies: [],
        toolchain: { validator, reasoner },
        files,
    };
}

function unsafeWithManifest(entries, manifestText, unsorted = false) {
    const manifestBytes = typeof manifestText === 'string' ? encoder.encode(manifestText) : manifestText;
    // Canonical (bytewise) entry order, so only the defect under test is wrong; the sort is stable for duplicates.
    return pf.encodeUnsafeTarGzipFixture(
        [
            { path: 'package/', typeFlag: '5', mode: 0o755 },
            ...entries,
            { path: 'package/.erden/', typeFlag: '5', mode: 0o755 },
            { path: 'package/.erden/package-manifest.json', bytes: manifestBytes },
        ].sort((left, right) => (unsorted ? 0 : Buffer.compare(Buffer.from(left.path), Buffer.from(right.path)))),
    );
}

function canonical(manifest) {
    return `${JSON.stringify(manifest, null, 2)}\n`;
}

function buildArchives() {
    const minimal = encodeOk([text('ontology.ttl', 'ttl\n')]);
    const nested = encodeOk([
        text('src/a/b/c.ttl', 'c'),
        text('bin/run.sh', '#!/bin/sh\n', true),
        text('README.md', '# Demo\n'),
        text('données/été.ttl', 'fr'),
    ]);
    const bigFiles = [generated('big.bin', 150_000, 3), text('a.ttl', 'a')];
    const big = encodeOk(bigFiles);
    const minimalTar = gunzipStored(minimal);
    const nestedTar = gunzipStored(nested);
    const fileBlock = headerIndexOf(minimalTar, 'package/ontology.ttl');
    const rootBlock = headerIndexOf(minimalTar, 'package/');
    const oneFile = [{ path: 'ontology.ttl', byteSize: 4, sha256: sha(encoder.encode('ttl\n')), executable: false }];
    const archives = [
        { name: 'valid-minimal', bytes: minimal },
        { name: 'valid-nested', bytes: nested, chunkings: [1, 7, 512, 4096] },
        { name: 'valid-big', bytes: big, recipe: serializeInput(baseInput(bigFiles)), chunkings: [65536, 1000] },
        { name: 'valid-small-blocks', bytes: gzipStoredWith(nestedTar, 100) },
        { name: 'valid-empty-block', bytes: gzipStoredWith(nestedTar, 1000, true) },
        { name: 'empty-input', bytes: new Uint8Array() },
        { name: 'truncated-header', bytes: minimal.subarray(0, 5) },
        { name: 'truncated-footer', bytes: minimal.subarray(0, minimal.length - 3) },
        { name: 'truncated-body', bytes: minimal.subarray(0, 600) },
        { name: 'trailing-byte', bytes: Buffer.concat([minimal, Uint8Array.of(0)]) },
        { name: 'concatenated-members', bytes: Buffer.concat([minimal, minimal]) },
        { name: 'header-mtime', bytes: Buffer.concat([minimal.subarray(0, 4), Uint8Array.of(1), minimal.subarray(5)]) },
        { name: 'header-os', bytes: Buffer.concat([minimal.subarray(0, 9), Uint8Array.of(3), minimal.subarray(10)]) },
        { name: 'zlib-compressed', bytes: gzipSync(minimalTar) },
        { name: 'zlib-bomb', bytes: gzipSync(new Uint8Array(4 * 1024 * 1024)) },
        {
            name: 'bad-complement',
            bytes: (() => {
                const copy = Buffer.from(minimal);
                copy[13] ^= 0xff;
                return copy;
            })(),
        },
        {
            name: 'bad-crc',
            bytes: (() => {
                const copy = Buffer.from(minimal);
                copy[copy.length - 8] ^= 1;
                return copy;
            })(),
        },
        {
            name: 'bad-isize',
            bytes: (() => {
                const copy = Buffer.from(minimal);
                copy[copy.length - 4] ^= 1;
                return copy;
            })(),
        },
        {
            name: 'isize-ratio-bomb',
            bytes: (() => {
                const copy = Buffer.from(minimal);
                copy.writeUInt32LE(200 * copy.length + 1, copy.length - 4);
                return copy;
            })(),
        },
        {
            name: 'tar-symlink',
            bytes: unsafeWithManifest([{ path: 'package/link', typeFlag: '2', linkTarget: '/etc/passwd' }], '{}'),
        },
        {
            name: 'tar-hardlink',
            bytes: unsafeWithManifest([{ path: 'package/hard', typeFlag: '1', linkTarget: 'package/x' }], '{}'),
        },
        { name: 'tar-char-device', bytes: unsafeWithManifest([{ path: 'package/tty', typeFlag: '3' }], '{}') },
        { name: 'tar-block-device', bytes: unsafeWithManifest([{ path: 'package/sda', typeFlag: '4' }], '{}') },
        { name: 'tar-fifo', bytes: unsafeWithManifest([{ path: 'package/fifo', typeFlag: '6' }], '{}') },
        {
            name: 'tar-pax',
            bytes: unsafeWithManifest([{ path: 'package/pax', typeFlag: 'x', bytes: '20 path=evil\n' }], '{}'),
        },
        { name: 'tar-pax-global', bytes: unsafeWithManifest([{ path: 'package/g', typeFlag: 'g' }], '{}') },
        {
            name: 'tar-gnu-longname',
            bytes: unsafeWithManifest([{ path: 'package/L', typeFlag: 'L', bytes: 'x' }], '{}'),
        },
        { name: 'tar-contiguous', bytes: unsafeWithManifest([{ path: 'package/c', typeFlag: '7' }], '{}') },
        { name: 'tar-nul-typeflag', bytes: unsafeWithManifest([{ path: 'package/n', typeFlag: '' }], '{}') },
        { name: 'tar-link-target-on-file', bytes: unsafeWithManifest([{ path: 'package/f', linkTarget: 'x' }], '{}') },
        { name: 'tar-traversal', bytes: unsafeWithManifest([{ path: 'package/../evil', bytes: 'x' }], '{}') },
        { name: 'tar-outside-root', bytes: pf.encodeUnsafeTarGzipFixture([{ path: 'evil.txt', bytes: 'x' }]) },
        { name: 'tar-absolute', bytes: pf.encodeUnsafeTarGzipFixture([{ path: '/etc/passwd', bytes: 'x' }]) },
        { name: 'tar-dot-segment', bytes: unsafeWithManifest([{ path: 'package/./x', bytes: 'x' }], '{}') },
        { name: 'tar-non-nfc', bytes: unsafeWithManifest([{ path: 'package/cafe\u0301', bytes: 'x' }], '{}') },
        { name: 'tar-reserved-name', bytes: unsafeWithManifest([{ path: 'package/aux.txt', bytes: 'x' }], '{}') },
        { name: 'tar-backslash', bytes: unsafeWithManifest([{ path: 'package/a\\b', bytes: 'x' }], '{}') },
        {
            name: 'tar-duplicate',
            bytes: unsafeWithManifest(
                [
                    { path: 'package/x', bytes: 'a' },
                    { path: 'package/x', bytes: 'b' },
                ],
                '{}',
            ),
        },
        {
            name: 'tar-case-conflict',
            bytes: unsafeWithManifest(
                [
                    { path: 'package/X', bytes: 'a' },
                    { path: 'package/x', bytes: 'b' },
                ],
                '{}',
            ),
        },
        {
            name: 'tar-file-then-descendant',
            bytes: unsafeWithManifest(
                [
                    { path: 'package/a', bytes: 'a' },
                    { path: 'package/a/b', bytes: 'b' },
                ],
                '{}',
            ),
        },
        {
            name: 'tar-unsorted',
            bytes: unsafeWithManifest(
                [
                    { path: 'package/b', bytes: 'b' },
                    { path: 'package/a', bytes: 'a' },
                ],
                '{}',
                true,
            ),
        },
        {
            name: 'tar-dir-mode-0700',
            bytes: unsafeWithManifest([{ path: 'package/d/', typeFlag: '5', mode: 0o700 }], '{}'),
        },
        {
            name: 'tar-dir-no-slash',
            bytes: unsafeWithManifest([{ path: 'package/d', typeFlag: '5', mode: 0o755 }], '{}'),
        },
        {
            name: 'tar-dir-with-size',
            bytes: unsafeWithManifest([{ path: 'package/d/', typeFlag: '5', mode: 0o755, bytes: 'x' }], '{}'),
        },
        {
            name: 'tar-file-mode-0777',
            bytes: unsafeWithManifest([{ path: 'package/f', bytes: 'x', mode: 0o777 }], '{}'),
        },
        { name: 'tar-file-setuid', bytes: unsafeWithManifest([{ path: 'package/f', bytes: 'x', mode: 0o4755 }], '{}') },
        {
            name: 'tar-declared-larger',
            bytes: unsafeWithManifest([{ path: 'package/f', bytes: 'x', declaredSize: 2000 }], '{}'),
        },
        {
            name: 'tar-declared-huge',
            bytes: unsafeWithManifest([{ path: 'package/f', bytes: 'x', declaredSize: 70 * 1024 * 1024 }], '{}'),
        },
        { name: 'tar-mtime', bytes: regzip(patchHeader(minimalTar, fileBlock, [[136, '00000000001\0']])) },
        { name: 'tar-uid', bytes: regzip(patchHeader(minimalTar, fileBlock, [[108, '0001750\0']])) },
        { name: 'tar-uname', bytes: regzip(patchHeader(minimalTar, fileBlock, [[265, 'root']])) },
        { name: 'tar-magic-gnu', bytes: regzip(patchHeader(minimalTar, fileBlock, [[257, 'ustar  \0']])) },
        { name: 'tar-octal-space', bytes: regzip(patchHeader(minimalTar, fileBlock, [[100, '000644 \0']])) },
        { name: 'tar-octal-no-nul', bytes: regzip(patchHeader(minimalTar, fileBlock, [[100, '00006444']])) },
        { name: 'tar-hidden-name-bytes', bytes: regzip(patchHeader(minimalTar, fileBlock, [[60, 'hidden']])) },
        { name: 'tar-invalid-utf8-name', bytes: regzip(patchHeader(minimalTar, fileBlock, [[8, [0xff]]])) },
        { name: 'tar-tail-bytes', bytes: regzip(patchHeader(minimalTar, fileBlock, [[505, 'x']])) },
        {
            name: 'tar-bad-checksum',
            bytes: (() => {
                const copy = Buffer.from(minimalTar);
                copy[fileBlock * 512 + 150] = 0x37;
                return regzip(copy);
            })(),
        },
        { name: 'tar-root-mode', bytes: regzip(patchHeader(minimalTar, rootBlock, [[100, '0000700\0']])) },
        {
            name: 'tar-nonzero-padding',
            bytes: (() => {
                const copy = Buffer.from(minimalTar);
                copy[(fileBlock + 1) * 512 + 100] = 1;
                return regzip(copy);
            })(),
        },
        { name: 'tar-one-zero-block', bytes: regzip(minimalTar.subarray(0, minimalTar.length - 512)) },
        { name: 'tar-no-terminator', bytes: regzip(minimalTar.subarray(0, minimalTar.length - 1024)) },
        { name: 'tar-data-after-terminator', bytes: regzip(Buffer.concat([minimalTar, new Uint8Array(512)])) },
        {
            name: 'tar-zero-then-header',
            bytes: regzip(
                Buffer.concat([
                    minimalTar.subarray(0, (fileBlock + 2) * 512),
                    new Uint8Array(512),
                    minimalTar.subarray((fileBlock + 2) * 512),
                ]),
            ),
        },
        {
            name: 'tar-prefix-not-canonical',
            bytes: (() => {
                const tar = gunzipStored(
                    encodeOk([text(`${'a'.repeat(40)}/${'b'.repeat(40)}/${'c'.repeat(30)}`, 'long')]),
                );
                const block = headerIndexOf(tar, 'c'.repeat(30));
                const name = Buffer.alloc(100);
                Buffer.from(`${'b'.repeat(40)}/${'c'.repeat(30)}`).copy(name);
                const prefix = Buffer.alloc(155);
                Buffer.from(`package/${'a'.repeat(40)}`).copy(prefix);
                return regzip(
                    patchHeader(tar, block, [
                        [0, name],
                        [345, prefix],
                    ]),
                );
            })(),
        },
        {
            name: 'missing-manifest',
            bytes: pf.encodeUnsafeTarGzipFixture([{ path: 'package/', typeFlag: '5', mode: 0o755 }]),
        },
        {
            name: 'manifest-canonical-minimal',
            bytes: unsafeWithManifest(
                [{ path: 'package/ontology.ttl', bytes: 'ttl\n' }],
                canonical(manifestFor(oneFile)),
            ),
        },
        {
            name: 'manifest-compact-json',
            bytes: unsafeWithManifest(
                [{ path: 'package/ontology.ttl', bytes: 'ttl\n' }],
                JSON.stringify(manifestFor(oneFile)),
            ),
        },
        {
            name: 'manifest-bom',
            bytes: unsafeWithManifest(
                [{ path: 'package/ontology.ttl', bytes: 'ttl\n' }],
                `\ufeff${canonical({ ...manifestFor(oneFile), formatVersion: 2 })}`,
            ),
        },
        {
            name: 'manifest-format-2',
            bytes: unsafeWithManifest([], canonical({ ...manifestFor([]), formatVersion: 2 })),
        },
        {
            name: 'manifest-format-string',
            bytes: unsafeWithManifest([], canonical({ ...manifestFor([]), formatVersion: '1' })),
        },
        {
            name: 'manifest-format-missing',
            bytes: unsafeWithManifest([], canonical({ ...manifestFor([]), formatVersion: undefined })),
        },
        {
            name: 'manifest-duplicate-key-last-wins',
            bytes: unsafeWithManifest(
                [],
                canonical(manifestFor([])).replace('"formatVersion": 1', '"formatVersion": 2, "formatVersion": 1'),
            ),
        },
        {
            name: 'manifest-duplicate-key-format-2-last',
            bytes: unsafeWithManifest(
                [],
                canonical(manifestFor([])).replace('"formatVersion": 1', '"formatVersion": 1, "formatVersion": 2'),
            ),
        },
        { name: 'manifest-extra-field', bytes: unsafeWithManifest([], canonical({ ...manifestFor([]), extra: true })) },
        { name: 'manifest-not-json', bytes: unsafeWithManifest([], 'not json') },
        { name: 'manifest-invalid-utf8', bytes: unsafeWithManifest([], Uint8Array.of(0x7b, 0xff, 0x7d)) },
        {
            name: 'manifest-deep-nesting',
            bytes: unsafeWithManifest([], `{"formatVersion":2,"x":${'['.repeat(5000)}${']'.repeat(5000)}}`),
        },
        {
            name: 'manifest-lone-surrogate-path',
            bytes: unsafeWithManifest(
                [],
                canonical(
                    manifestFor([{ path: 'a\ud800', byteSize: 0, sha256: sha(new Uint8Array()), executable: false }]),
                ),
            ),
        },
        {
            name: 'manifest-unsorted-files',
            bytes: unsafeWithManifest(
                [
                    { path: 'package/a', bytes: '' },
                    { path: 'package/b', bytes: '' },
                ],
                canonical(
                    manifestFor([
                        { path: 'b', byteSize: 0, sha256: sha(new Uint8Array()), executable: false },
                        { path: 'a', byteSize: 0, sha256: sha(new Uint8Array()), executable: false },
                    ]),
                ),
            ),
        },
        {
            name: 'manifest-wrong-digest',
            bytes: unsafeWithManifest(
                [{ path: 'package/ontology.ttl', bytes: 'ttl\n' }],
                canonical(manifestFor([{ ...oneFile[0], sha256: sha(encoder.encode('other')) }])),
            ),
        },
        {
            name: 'manifest-wrong-mode',
            bytes: unsafeWithManifest(
                [{ path: 'package/ontology.ttl', bytes: 'ttl\n' }],
                canonical(manifestFor([{ ...oneFile[0], executable: true }])),
            ),
        },
        {
            name: 'manifest-unmanifested-file',
            bytes: unsafeWithManifest(
                [
                    { path: 'package/extra.ttl', bytes: 'x' },
                    { path: 'package/ontology.ttl', bytes: 'ttl\n' },
                ],
                canonical(manifestFor(oneFile)),
            ),
        },
        {
            name: 'manifest-extra-directory',
            bytes: unsafeWithManifest(
                [
                    { path: 'package/empty/', typeFlag: '5', mode: 0o755 },
                    { path: 'package/ontology.ttl', bytes: 'ttl\n' },
                ],
                canonical(manifestFor(oneFile)),
            ),
        },
        {
            name: 'manifest-missing-directory',
            bytes: pf.encodeUnsafeTarGzipFixture([
                { path: 'package/', typeFlag: '5', mode: 0o755 },
                { path: 'package/.erden/package-manifest.json', bytes: canonical(manifestFor([])) },
            ]),
        },
        {
            name: 'manifest-mode-755',
            bytes: pf.encodeUnsafeTarGzipFixture([
                { path: 'package/', typeFlag: '5', mode: 0o755 },
                { path: 'package/.erden/', typeFlag: '5', mode: 0o755 },
                { path: 'package/.erden/package-manifest.json', bytes: canonical(manifestFor([])), mode: 0o755 },
            ]),
        },
        {
            name: 'manifest-bad-dependency-range',
            bytes: unsafeWithManifest(
                [],
                canonical({ ...manifestFor([]), dependencies: [dep('https://example.org/x', '1.0.0', '^2.0.0')] }),
            ),
        },
        {
            name: 'manifest-negative-zero-size',
            bytes: unsafeWithManifest(
                [{ path: 'package/a', bytes: '' }],
                canonical(
                    manifestFor([{ path: 'a', byteSize: 0, sha256: sha(new Uint8Array()), executable: false }]),
                ).replace('"byteSize": 0', '"byteSize": -0'),
            ),
        },
    ];
    return archives.filter(({ bytes }) => bytes !== null);
}

const limitCases = [
    { name: 'max-entries-3', limits: { maxEntries: 3 } },
    { name: 'max-entry-bytes-3', limits: { maxEntryBytes: 3 } },
    { name: 'max-decompressed-2048', limits: { maxDecompressedBytes: 2048 } },
    { name: 'max-depth-1', limits: { maxPathDepth: 1 } },
    { name: 'max-path-bytes-8', limits: { maxPathBytes: 8 } },
    { name: 'max-compressed-100', limits: { maxCompressedBytes: 100 } },
    { name: 'max-ratio-1', limits: { maxCompressionRatio: 1 } },
    { name: 'invalid-zero', limits: { maxEntries: 0 } },
    { name: 'invalid-fraction', limits: { maxPathDepth: 1.5 } },
    { name: 'invalid-ratio', limits: { maxCompressionRatio: -1 } },
];

function chunked(bytes, size) {
    const chunks = [];
    for (let offset = 0; offset < bytes.length; offset += size) {
        chunks.push(Uint8Array.from(bytes.subarray(offset, offset + size)));
    }
    return chunks;
}

async function* iterate(chunks) {
    for (const chunk of chunks) {
        yield chunk;
    }
}

function summarizeValidated(validated) {
    return {
        archiveSha256: validated.archiveSha256,
        manifestSha256: validated.manifestSha256,
        compressedBytes: validated.compressedBytes,
        decompressedBytes: validated.decompressedBytes,
        manifestHex: hex(pf.encodeCanonicalPackageManifest(validated.manifest)),
        files: validated.files.map((file) => [file.path, file.byteSize, file.sha256, file.executable, file.mode]),
    };
}

async function validateWithTrace(source, limits) {
    const trace = [];
    const sink = {
        directory: async (path) => void trace.push(['d', path]),
        startFile: async (path, mode) => void trace.push(['s', path, mode]),
        writeFile: async (path, bytes, offset) => void trace.push(['w', path, bytes.length, offset]),
        endFile: async (path, size, digestValue) => void trace.push(['e', path, size, digestValue]),
    };
    const result = await attemptAsync(async () =>
        summarizeValidated(await pf.validatePackageArchiveStream(source, limits, sink)),
    );
    return { result, trace };
}

async function captureValidate(archives) {
    const out = [];
    for (const archive of archives) {
        const bytes = Uint8Array.from(archive.bytes);
        const whole = await validateWithTrace(bytes, {});
        const reference = attempt(() => {
            const validated = pf.validateReferenceArchiveFixture(bytes);
            return { archiveSha256: validated.archiveSha256, files: validated.files.length };
        });
        const chunkings = [];
        for (const size of archive.chunkings ?? []) {
            chunkings.push({ size, ...(await validateWithTrace(iterate(chunked(bytes, size)), {})) });
        }
        const large = bytes.length > 100_000;
        out.push({
            name: archive.name,
            archiveHex: large ? null : hex(bytes),
            recipe: archive.recipe ?? null,
            archiveSha256: sha(bytes),
            ...whole,
            trace: large ? null : whole.trace,
            reference,
            chunkings: chunkings.map((entry) => ({ ...entry, trace: large ? null : entry.trace })),
        });
    }
    return out;
}

async function captureLimits(archives) {
    const byName = new Map(archives.map((archive) => [archive.name, archive.bytes]));
    const out = [];
    for (const limitCase of limitCases) {
        for (const archiveName of ['valid-nested', 'zlib-compressed']) {
            const bytes = Uint8Array.from(byName.get(archiveName));
            const { result } = await validateWithTrace(bytes, limitCase.limits);
            const reference =
                'maxCompressedBytes' in limitCase.limits || limitCase.name.startsWith('invalid')
                    ? null
                    : attempt(() => {
                          pf.validateReferenceArchiveFixture(bytes, limitCase.limits);
                          return true;
                      });
            out.push({ name: limitCase.name, archive: archiveName, limits: limitCase.limits, result, reference });
        }
    }
    return out;
}

// ---------------------------------------------------------------------------------------------------------------
// Extraction

function listTree(root) {
    const entries = [];
    function walk(directory, prefix) {
        for (const name of readdirSync(directory).sort()) {
            const path = join(directory, name);
            const logical = prefix === '' ? name : `${prefix}/${name}`;
            const stats = lstatSync(path);
            if (stats.isDirectory()) {
                entries.push([logical, 'directory', stats.mode & 0o7777, null]);
                walk(path, logical);
            } else if (stats.isFile()) {
                entries.push([logical, 'file', stats.mode & 0o7777, sha(readFileSync(path))]);
            } else {
                entries.push([logical, 'other', stats.mode & 0o7777, null]);
            }
        }
    }
    walk(root, '');
    return entries;
}

const extractionSetups = [
    { name: 'fresh', destination: 'pkg' },
    { name: 'exists', destination: 'pkg', before: [['dir', 'pkg']] },
    { name: 'exists-file', destination: 'pkg', before: [['file', 'pkg']] },
    { name: 'case-twin', destination: 'pkg', before: [['dir', 'PKG']] },
    { name: 'nfd-twin', destination: 'caf\u00e9', before: [['dir', 'cafe\u0301']] },
    {
        name: 'symlinked-parent',
        destination: 'link/pkg',
        before: [
            ['dir', 'real'],
            ['symlink', 'link', 'real'],
        ],
    },
    { name: 'missing-parent', destination: 'missing/pkg' },
    {
        name: 'nested-parent',
        destination: 'a/b/pkg',
        before: [
            ['dir', 'a'],
            ['dir', 'a/b'],
        ],
    },
    { name: 'dot-destination', destination: 'x/..', before: [['dir', 'x']] },
    { name: 'unicode-destination', destination: 'paquet-été' },
];

const extractionArchives = [
    'valid-minimal',
    'valid-nested',
    'valid-big',
    'valid-small-blocks',
    'tar-symlink',
    'tar-traversal',
    'tar-case-conflict',
    'tar-file-then-descendant',
    'tar-declared-larger',
    'manifest-wrong-digest',
    'manifest-unmanifested-file',
    'manifest-extra-directory',
    'manifest-mode-755',
    'bad-crc',
    'truncated-body',
    'missing-manifest',
];

/**
 * Injected filesystem faults, counted per operation name in call order (`open` counts both read and exclusive opens),
 * so the Rust run must make the same calls in the same order to fail at the same step.
 */
const faultScenarios = [
    // A path swapped for a symlink to a victim file right before its mode is set: the staging root (chmod 1), a staged
    // file (4), the renamed target root (13) and a target directory (16).
    { name: 'swap-staging-root', faults: [{ op: 'chmod', call: 1, action: 'swap' }] },
    { name: 'swap-staged-file', faults: [{ op: 'chmod', call: 4, action: 'swap' }] },
    { name: 'swap-target-root', faults: [{ op: 'chmod', call: 13, action: 'swap' }] },
    { name: 'swap-target-directory', faults: [{ op: 'chmod', call: 16, action: 'swap' }] },
    { name: 'token-unsafe', faults: [{ op: 'token', value: 'short' }] },
    { name: 'enforce-off', enforcePosixModes: false, faults: [] },
    { name: 'realpath-fails', faults: [{ op: 'realpath', call: 1, action: 'throw' }] },
    { name: 'first-rename-fails', faults: [{ op: 'rename', call: 1, action: 'throw' }] },
    { name: 'manifest-rename-fails', faults: [{ op: 'rename', call: 5, action: 'throw' }] },
    { name: 'third-chmod-fails', faults: [{ op: 'chmod', call: 3, action: 'throw' }] },
    { name: 'sixth-chmod-fails', faults: [{ op: 'chmod', call: 6, action: 'throw' }] },
    { name: 'write-no-progress', faults: [{ op: 'write', call: 1, action: 'zero' }] },
    { name: 'second-sync-fails', faults: [{ op: 'sync', call: 2, action: 'throw' }] },
    { name: 'staging-mkdir-race', faults: [{ op: 'mkdir', call: 1, action: 'after' }] },
    { name: 'target-mkdir-race', faults: [{ op: 'mkdir', call: 5, action: 'after' }] },
    { name: 'fourth-readdir-fails', faults: [{ op: 'readdir', call: 4, action: 'throw' }] },
    { name: 'late-readdir-fails', faults: [{ op: 'readdir', call: 9, action: 'throw' }] },
    { name: 'lstat-fails-mid', faults: [{ op: 'lstat', call: 12, action: 'throw' }] },
    { name: 'lstat-fails-late', faults: [{ op: 'lstat', call: 60, action: 'throw' }] },
    { name: 'open-fails', faults: [{ op: 'open', call: 2, action: 'throw' }] },
    { name: 'stat-fails', faults: [{ op: 'stat', call: 3, action: 'throw' }] },
    { name: 'read-fails', faults: [{ op: 'read', call: 1, action: 'throw' }] },
    {
        name: 'rename-and-rm-fail',
        faults: [
            { op: 'rename', call: 2, action: 'throw' },
            { op: 'rm', call: 'all', action: 'throw' },
        ],
    },
    {
        name: 'rename-and-rmdir-fail',
        faults: [
            { op: 'rename', call: 5, action: 'throw' },
            { op: 'rmdir', call: 'all', action: 'throw' },
        ],
    },
];

function faultOperations(scenario) {
    const node = pf.makeNodePackageExtractionOperations();
    const counts = new Map();
    const overrides = {};
    if (scenario.enforcePosixModes !== undefined) {
        overrides.enforcePosixModes = scenario.enforcePosixModes;
    }
    for (const fault of scenario.faults) {
        if (fault.op === 'token') {
            overrides.token = () => fault.value;
        }
    }
    const names = [
        'lstat',
        'mkdir',
        'open',
        'read',
        'write',
        'stat',
        'sync',
        'readdir',
        'realpath',
        'rename',
        'rm',
        'rmdir',
        'chmod',
    ];
    // A `swap` due at chmod call N happens just before the directory is opened to set its mode (an open with numeric
    // flags), or for a staged file just before its mode is set, once.
    let swapped = 0;
    function swapDue() {
        const next = (counts.get('chmod') ?? 0) + 1;
        const due = scenario.faults.some(
            (fault) => fault.op === 'chmod' && fault.action === 'swap' && fault.call === next,
        );
        return due && swapped !== next ? next : undefined;
    }
    function swap(path) {
        // An attacker with write access to the parent swaps the path for a symlink to a victim file; `victimMode` in
        // the golden records whether the victim's mode changed.
        renameSync(path, `${path}.moved`);
        symlinkSync(resolve('victim'), path);
    }
    for (const name of names) {
        const original = node[name];
        overrides[name] = async (...args) => {
            const due = swapDue();
            if (due !== undefined && ((name === 'open' && typeof args[1] === 'number') || name === 'chmod')) {
                swapped = due;
                swap(String(name === 'open' ? args[0] : args[1]));
            }
            // lstat calls are counted from the parent's realpath on, so the count does not depend on how deep the
            // temporary directory is.
            if (name === 'lstat' && !counts.has('realpath')) {
                return await original(...args);
            }
            const call = (counts.get(name) ?? 0) + 1;
            counts.set(name, call);
            const fault = scenario.faults.find(
                (candidate) => candidate.op === name && (candidate.call === 'all' || candidate.call === call),
            );
            if (fault === undefined) {
                return await original(...args);
            }
            const injected = Object.assign(new Error(`injected ${name} failure`), { code: 'EIO' });
            if (fault.action === 'throw') {
                throw injected;
            }
            if (fault.action === 'zero') {
                return { bytesWritten: 0 };
            }
            if (fault.action === 'swap') {
                return await original(...args);
            }
            await original(...args);
            throw Object.assign(new Error(`injected ${name} race`), { code: 'EEXIST' });
        };
    }
    return pf.makeNodePackageExtractionOperations(overrides);
}

function makeSetup(parent, setup) {
    for (const [kind, path, target] of setup.before ?? []) {
        const full = join(parent, path);
        if (kind === 'dir') {
            mkdirSync(full);
        } else if (kind === 'file') {
            writeFileSync(full, 'x');
        } else {
            symlinkSync(target, full);
        }
    }
}

async function captureExtract(archives) {
    const byName = new Map(archives.map((archive) => [archive.name, archive.bytes]));
    const base = mkdtempSync(join(process.env.TMPDIR ?? tmpdir(), 'pf-goldens-'));
    const out = [];
    try {
        const runs = [];
        for (const name of extractionArchives) {
            runs.push({ archive: name, setup: extractionSetups[0] });
        }
        for (const setup of extractionSetups.slice(1)) {
            runs.push({ archive: 'valid-nested', setup });
        }
        runs.push({ archive: 'tar-symlink', setup: extractionSetups.find(({ name }) => name === 'nested-parent') });
        for (const scenario of faultScenarios) {
            runs.push({ archive: 'valid-nested', setup: extractionSetups[0], scenario });
        }
        let index = 0;
        for (const run of runs) {
            const parent = join(base, String(index));
            index += 1;
            mkdirSync(parent);
            makeSetup(parent, run.setup);
            const swaps = run.scenario?.faults.some((fault) => fault.action === 'swap') ?? false;
            if (swaps) {
                writeFileSync(join(parent, 'victim'), 'victim');
                chmodSync(join(parent, 'victim'), 0o640);
            }
            const before = readdirSync(parent).sort();
            const previous = process.cwd();
            process.chdir(parent);
            let result;
            try {
                const exit = await Effect.runPromiseExit(
                    pf.extractPackageArchive(
                        Uint8Array.from(byName.get(run.archive)),
                        { destination: run.setup.destination },
                        run.scenario === undefined ? undefined : faultOperations(run.scenario),
                    ),
                );
                result = Exit.isSuccess(exit)
                    ? { ok: summarizeValidated(exit.value) }
                    : failure(Cause.squash(exit.cause));
            } finally {
                process.chdir(previous);
            }
            const destination = resolve(parent, run.setup.destination);
            const tree = 'ok' in result ? listTree(destination) : null;
            out.push({
                archive: run.archive,
                setup: run.setup,
                scenario: run.scenario ?? null,
                victimMode: swaps ? lstatSync(join(parent, 'victim')).mode & 0o7777 : null,
                result,
                tree,
                parentBefore: before,
                parentAfter: listTree(parent).map(([path]) =>
                    path.replace(/[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}/u, '<token>'),
                ),
            });
        }
    } finally {
        rmSync(base, { recursive: true, force: true });
    }
    return out;
}

// ---------------------------------------------------------------------------------------------------------------
// Locations

function captureLocations() {
    const sequences = [
        [],
        [[100, 10]],
        [
            [100, 10],
            [110, 5],
        ],
        [
            [100, 10],
            [115, 20],
        ],
        [
            [100, 10],
            [125, 20],
        ],
        [
            [100, 10],
            [112, 20],
        ],
        [
            [100, 10],
            [100, 20],
        ],
        [
            [100, 65535],
            [65640, 65535],
            [131180, 65535],
            [196720, 3],
        ],
        [
            [100, 0],
            [100, 5],
        ],
    ];
    return sequences.map((pieces) => {
        const result = attempt(() => {
            const builder = new pf.PackageFileLocationBuilder();
            for (const [offset, length] of pieces) {
                builder.add(offset, length);
            }
            const location = builder.finish();
            return {
                offset: location.offset,
                runs: location.runs.map(([bytes, count]) => [bytes, count]),
                span: pf.packageFileSpan(location),
            };
        });
        return { pieces, result };
    });
}

// ---------------------------------------------------------------------------------------------------------------
// Sweeps: every code point through the Unicode-dependent rules, and seeded random globs and ranges

/** Per 4096-code-point block, the SHA-256 of each rule's answers, one line per code point. */
function captureCodePoints() {
    const blocks = [];
    for (let start = 0; start < 0x110000; start += 0x1000) {
        const keys = [];
        const nfc = [];
        const paths = [];
        for (let cp = start; cp < start + 0x1000; cp += 1) {
            if (cp >= 0xd800 && cp <= 0xdfff) {
                continue;
            }
            const character = String.fromCodePoint(cp);
            keys.push(pf.portablePathCollisionKey(character));
            nfc.push(`${character}\u0301`.normalize('NFC'));
            const normalized = attempt(() => pf.normalizePackagePath(`a${character}b/${character}`));
            paths.push('ok' in normalized ? normalized.ok : normalized.error.code);
        }
        blocks.push({
            start,
            collision: sha(encoder.encode(keys.join('\n'))),
            nfc: sha(encoder.encode(nfc.join('\n'))),
            paths: sha(encoder.encode(paths.join('\n'))),
        });
    }
    return blocks;
}

function seeded(seed) {
    let value = seed >>> 0;
    return (limit) => {
        value = (Math.imul(value, 1103515245) + 12345) >>> 0;
        return (value >>> 8) % limit;
    };
}

function randomStrings(seed, alphabet, count, maxTokens) {
    const next = seeded(seed);
    const out = [];
    for (let index = 0; index < count; index += 1) {
        const length = 1 + next(maxTokens);
        let value = '';
        for (let token = 0; token < length; token += 1) {
            value += alphabet[next(alphabet.length)];
        }
        out.push(value);
    }
    return out;
}

const globAlphabet = ['a', 'b', '-', '!', '^', ']', '[', '\\', '*', '?', '/', 'é', ' ', '#', '.'];
const globQueries = [
    'a',
    'b',
    '-',
    'ab',
    'a/b',
    '[',
    '\\',
    ']',
    'é',
    'a-b',
    '!',
    '^',
    'x/a',
    'a/b/c',
    '.a',
    'a ',
    '#',
    'b/a',
];
const rangeAlphabet = [
    '1',
    '0',
    '2',
    '.',
    'x',
    '*',
    '^',
    '~',
    '>',
    '<',
    '=',
    '-',
    ' ',
    '||',
    '+',
    'a',
    'v',
    '1.2.3',
    ' - ',
    '0.0',
    'X',
    'b.1',
];
const rangeVersions = [
    '0.0.0',
    '0.0.1',
    '0.1.0',
    '1.0.0',
    '1.2.3',
    '1.2.3-a',
    '1.2.3-a.1',
    '1.2.4-0',
    '2.0.0',
    '2.0.0-b.1',
    '10.0.0',
];

function answers(fn) {
    try {
        return fn();
    } catch (error) {
        return `error:${error?.code ?? error?.name}`;
    }
}

/**
 * The random globs and ranges are stored as their generator (seed, alphabet, count, token bound), not as literals,
 * so the golden holds no random-looking strings for the secret scanners; the Rust test regenerates them.
 */
const globSweep = { seed: 11, alphabet: globAlphabet, count: 3000, maxTokens: 7 };
const rangeSweep = { seed: 23, alphabet: rangeAlphabet, count: 4000, maxTokens: 7 };

function captureSweeps() {
    const globs = randomStrings(globSweep.seed, globSweep.alphabet, globSweep.count, globSweep.maxTokens);
    const ranges = randomStrings(rangeSweep.seed, rangeSweep.alphabet, rangeSweep.count, rangeSweep.maxTokens);
    return {
        codePoints: captureCodePoints(),
        globQueries,
        globSweep,
        globs: globs.map((glob) => ({
            git: answers(() => {
                const rules = pf.makeGitIgnoreRules(encoder.encode(glob));
                return globQueries
                    .flatMap((path) => [rules.match(path, false), rules.match(path, true)])
                    .map((value) => {
                        if (value === undefined) {
                            return 'n';
                        }
                        return value ? '1' : '0';
                    })
                    .join('');
            }),
            package: answers(() => {
                const policy = pf.makePackageIgnorePolicy({ erdenIgnore: encoder.encode(glob) });
                return globQueries.map((path) => (policy.isIgnored(path) ? '1' : '0')).join('');
            }),
        })),
        rangeVersions,
        rangeSweep,
        ranges: ranges.map((range) => ({
            supported: pf.isSupportedRange(range),
            satisfies: rangeVersions.map((version) => (pf.satisfiesRange(version, range) ? '1' : '0')).join(''),
        })),
    };
}

// ---------------------------------------------------------------------------------------------------------------

const archives = buildArchives();
const goldens = {
    'paths.json': capturePaths(),
    'ignore.json': { package: capturePackageIgnore(), git: captureGitIgnore() },
    'semver.json': captureSemver(),
    'encode.json': captureEncode(),
    'validate.json': await captureValidate(archives),
    'limits.json': await captureLimits(archives),
    'extract.json': await captureExtract(archives),
    'location.json': captureLocations(),
    'sweeps.json': captureSweeps(),
};

let stale = 0;
mkdirSync(goldensDir, { recursive: true });
for (const [file, value] of Object.entries(goldens)) {
    const body = `${JSON.stringify(value, null, 1)}\n`;
    const path = join(goldensDir, file);
    if (check) {
        let current = '';
        try {
            current = readFileSync(path, 'utf8');
        } catch {
            // missing counts as stale
        }
        if (current !== body) {
            stale += 1;
            console.error(`stale golden: ${file}`);
        }
    } else {
        writeFileSync(path, body);
    }
}
if (check && stale > 0) {
    process.exitCode = 1;
} else {
    console.log(check ? 'goldens are current' : `wrote ${Object.keys(goldens).length} golden files to ${goldensDir}`);
}
