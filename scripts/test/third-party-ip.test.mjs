// The shared third-party IP policy (release/third-party-ip/policy.json and licenses.mjs) and the evaluator's sources:
// the closed banned list, the entry schemas and their pinning, the license-file cross-check, and the pnpm store reader.
// The evaluator itself is proven on a built tree by scripts/test-cli-archive.mjs (release/third-party-ip/mutations.mjs).
import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { test } from 'node:test';
import { gzipSync } from 'node:zlib';

import {
    canonicalJson,
    crateUses,
    linkedCrates,
    nodeForRebuild,
    readCargoLock,
} from '../../release/third-party-ip/evaluate.mjs';
import {
    duplicateKeys,
    entryFor,
    entryProblems,
    judgeLicense,
    licenseClass,
    loadPolicy,
    parseStrictJson,
    staleEntryFor,
} from '../../release/third-party-ip/licenses.mjs';
import { integrityOf, npmTarballs, pinnedNodeExecutable, tarballUrl } from '../../release/third-party-ip/sources.mjs';
import {
    TEMPLATES,
    completeLicenses,
    hasCopyrightLine,
    licenseFileProblems,
    licenseTitles,
    namedLicenses,
} from '../../release/third-party-ip/texts.mjs';

const root = resolve(import.meta.dirname, '../..');
const policy = loadPolicy();

/** A license's text as its SPDX template gives it: every variable part as written, every optional part kept. */
function templateText(id) {
    return readFileSync(join(TEMPLATES, `${id}.template.txt`), 'utf8')
        .replaceAll(
            /<<var;(?:[a-zA-Z]+="(?:[^"\\]|\\.)*";?)*?original="((?:[^"\\]|\\.)*)"(?:;[a-zA-Z]+="(?:[^"\\]|\\.)*")*>>/gu,
            '$1',
        )
        .replaceAll(/<<(?:beginOptional|endOptional)(?:;[^>]*)?>>/gu, '');
}

test('the banned class is the closed list the owner approved, in any case and any position', () => {
    for (const id of [
        'GPL-2.0-only',
        'GPL-3.0-or-later',
        'AGPL-3.0-only',
        'SSPL-1.0',
        'EPL-2.0',
        'EUPL-1.2',
        'OSL-3.0',
        'CPAL-1.0',
        'RPL-1.5',
        'FSL-1.1-MIT',
        'FSL-1.1-ALv2',
        'BUSL-1.1',
        'Elastic-2.0',
        'Commons-Clause',
        'LicenseRef-Sustainable-Use-License',
        'CC-BY-NC-4.0',
        'CC-BY-ND-4.0',
        'CC-BY-NC-SA-4.0',
        'CC-BY-NC-ND-3.0-IGO',
        'gpl-3.0-only',
    ]) {
        assert.equal(licenseClass(id, policy), 'banned', id);
    }
    for (const [id, kind] of [
        ['LGPL-2.1-or-later', 'conditional'],
        ['MPL-2.0', 'conditional'],
        ['CDDL-1.1', 'conditional'],
        ['CC-BY-SA-4.0', 'conditional'],
        ['CC-BY-4.0', 'permissive'],
        ['CC-BY-3.0', 'permissive'],
        ['MIT', 'permissive'],
        ['MulanPSL-2.0', 'alternativeOnly'],
        ['LicenseRef-foo', 'unknown'],
        ['WTFPL', 'unknown'],
    ]) {
        assert.equal(licenseClass(id, policy), kind, id);
    }
    // An unselected banned alternative still refuses; an unselected conditional one does not.
    assert.equal(judgeLicense('MIT OR GPL-3.0-only', policy).rule, 'license-banned');
    assert.equal(judgeLicense('MIT OR EPL-2.0', policy).rule, 'license-banned');
    assert.deepEqual(judgeLicense('MIT OR LGPL-2.1-or-later', policy).selected, ['MIT']);
    assert.equal(judgeLicense('LicenseRef-foo', policy).rule, 'license-unknown');
    // Ported code can have no exception, even one that would match.
    const entry = { component: 'x@1.0.0' };
    assert.equal(
        judgeLicense('MPL-2.0', policy, { ported: true, use: 'redistributed', copyleftException: () => entry }).rule,
        'copyleft-incorporated',
    );
    assert.deepEqual(judgeLicense('MPL-2.0', policy, { copyleftException: () => entry }).via, [
        'copyleftException x@1.0.0',
    ]);
});

test('the Creative Commons and weak copyleft identifiers are those of the pinned SPDX license list', () => {
    const policy = loadPolicy();
    const { package: name, version } = policy.spdxLicenseList;
    assert.match(
        readFileSync(join(root, 'pnpm-lock.yaml'), 'utf8'),
        new RegExp(`^  ${name}@${version.replaceAll('.', '\\.')}:`, 'mu'),
    );
    const list = JSON.parse(
        readFileSync(
            join(root, 'node_modules/.pnpm', `${name}@${version}`, 'node_modules', name, 'index.json'),
            'utf8',
        ),
    );
    assert.deepEqual(
        policy.classes.permissive.ccBy,
        list.filter((id) => /^CC-BY-[0-9]/u.test(id)),
    );
    assert.deepEqual(
        policy.classes.conditional.ccBySa,
        list.filter((id) => /^CC-BY-SA-/u.test(id)),
    );
    assert.deepEqual(
        policy.classes.conditional.identifiers,
        list.filter((id) => /^(?:LGPL|MPL|CDDL)-/u.test(id)),
    );
    for (const [id, expected] of [
        ['CC-BY-3.0-DE', 'permissive'],
        ['CC-BY-3.0-IGO', 'permissive'],
        ['CC-BY-SA-3.0-DE', 'conditional'],
        ['CC-BY-SA-2.1-JP', 'conditional'],
        ['CC-BY-3.0-XX', 'unknown'],
        ['CC-BY-SA-9.0', 'unknown'],
        ['CC-BY-NC-SA-2.0-FR', 'banned'],
        ['MPL-2.0-no-copyleft-exception', 'conditional'],
        ['MPL-999.0', 'unknown'],
        ['LGPL-made-up', 'unknown'],
    ]) {
        assert.equal(licenseClass(id, policy), expected, id);
    }
});

test('a policy file that gives a key twice is refused, wherever the key is', () => {
    // JSON.parse keeps the last of a repeated key silently: ISC twice in completeTextMarkers would lose a marker.
    assert.deepEqual(
        duplicateKeys(
            '{"completeTextMarkers": {"ISC": ["a"], "MIT": ["\\"ISC\\""], "ISC": ["b"]}, "list": [{"a": 1, "a": 2}]}',
        ),
        ['completeTextMarkers.ISC', 'list.a'],
    );
    assert.deepEqual(duplicateKeys('{"a": {"b": 1}, "c": {"b": 2}, "d": ["a", "a"]}'), []);
    assert.throws(() => parseStrictJson('{"a": 1, "a": 2}', 'policy.json'), /policy\.json repeats the key a/u);
    for (const path of [
        'release/third-party-ip/policy.json',
        'release/license-policy.json',
        'native-cli/qualification/license-policy.json',
    ]) {
        assert.deepEqual(duplicateKeys(readFileSync(join(root, path), 'utf8')), [], path);
    }
});

test('an entry needs every field of its schema and applies only to its exact component', () => {
    const complete = {
        ecosystem: 'cargo',
        component: 'left@1.2.3',
        checksum: 'abc',
        license: 'MPL-2.0',
        noAlternative: 'n',
        replacementNotRealistic: 'r',
        copyleftNotTriggered: 'c',
        approved: '2026-12-13',
    };
    assert.deepEqual(entryProblems('copyleftExceptions', complete, policy), []);
    for (const field of Object.keys(complete)) {
        const partial = { ...complete };
        delete partial[field];
        assert.match(
            entryProblems('copyleftExceptions', partial, policy).join('\n'),
            new RegExp(`has no ${field}`, 'u'),
        );
    }
    assert.match(entryProblems('copyleftExceptions', { ...complete, extra: 'x' }, policy).join(), /unknown field/u);
    assert.match(
        entryProblems('copyleftExceptions', { ...complete, license: 'MIT' }, policy).join(),
        /not a conditional/u,
    );
    assert.match(entryProblems('copyleftExceptions', { ...complete, approved: 'today' }, policy).join(), /YYYY-MM-DD/u);
    assert.match(entryProblems('ccByOnCode', { ...complete }, policy).join(), /has no reason/u);
    assert.match(entryProblems('resolutions', { ...complete }, policy).join(), /has no evidence/u);

    const pinned = { ...policy, copyleftExceptions: [complete] };
    const resolved = { ecosystem: 'cargo', name: 'left', version: '1.2.3', checksum: 'abc' };
    assert.equal(entryFor(pinned, 'copyleftExceptions', resolved, 'MPL-2.0'), complete);
    // A bumped version, or another checksum, no longer matches: the entry is stale.
    for (const changed of [{ version: '1.2.4' }, { checksum: 'abd' }]) {
        const other = { ...resolved, ...changed };
        assert.equal(entryFor(pinned, 'copyleftExceptions', other, 'MPL-2.0'), undefined);
        assert.equal(staleEntryFor(pinned, 'copyleftExceptions', other, 'MPL-2.0'), complete);
        assert.equal(
            judgeLicense('MPL-2.0', pinned, {
                copyleftException: (license) => entryFor(pinned, 'copyleftExceptions', other, license),
                staleException: (license) => staleEntryFor(pinned, 'copyleftExceptions', other, license),
            }).rule,
            'entry-stale',
        );
    }
});

test('license files are read by SPDX template, title and name, and every license-like file is classified', () => {
    const mit = `Copyright (c) 2026 Example Authors\n\n${readFileSync(join(root, 'release/licenses/MIT.txt'), 'utf8').replace(/^Copyright.*\n/mu, '')}`;
    const apache = readFileSync(join(root, 'LICENSES/Apache-2.0.txt'), 'utf8');
    function problems(declared, selected, files, options = {}) {
        return licenseFileProblems({
            declared,
            selected,
            files: files.map(([name, text, extra = {}]) => ({
                name,
                bytes: Buffer.from(text),
                own: true,
                licenseLike: true,
                use: 'incorporated',
                ...extra,
            })),
            policy,
            ported: false,
            judgeFile: (expression, file) =>
                judgeLicense(expression, policy, {
                    use: file.use === 'incorporated' ? 'incorporated' : 'redistributed',
                    data: file.use === 'unused',
                }),
            ...options,
        }).problems.map((problem) => problem.rule);
    }
    assert.deepEqual(completeLicenses(mit), ['MIT']);
    assert.deepEqual(completeLicenses(apache), ['Apache-2.0']);
    assert.deepEqual(problems('MIT', ['MIT'], [['LICENSE', mit]]), []);
    assert.deepEqual(problems('MIT OR LGPL-2.1-or-later', ['MIT'], [['LICENSE', mit]]), []);
    // Another license's text contradicts the declaration, and the selected one's terms are missing.
    assert.deepEqual(problems('Apache-2.0', ['Apache-2.0'], [['LICENSE', mit]]), [
        'license-contradiction',
        'license-text-missing',
    ]);
    // A fragment is not the complete terms, has no copyright line, and is a license file in no class.
    assert.deepEqual(problems('MIT', ['MIT'], [['LICENSE', 'Permission is hereby granted, free of charge']]), [
        'license-unknown',
        'license-text-missing',
        'license-text-missing',
    ]);
    // MIT needs its copyright line kept.
    assert.deepEqual(problems('MIT', ['MIT'], [['LICENSE', mit.replace(/^Copyright.*\n/mu, '')]]), [
        'license-text-missing',
    ]);
    assert.equal(hasCopyrightLine('Copyright (c) Microsoft'), true);
    assert.equal(hasCopyrightLine('The above copyright notice and this permission notice'), false);
    // An extra license file of a banned family, or an SPDX line in no class, is refused.
    const gpl = 'GNU GENERAL PUBLIC LICENSE\nVersion 3, 29 June 2007\n\nEveryone is permitted to copy...';
    assert.deepEqual(
        problems(
            'MIT',
            ['MIT'],
            [
                ['LICENSE', mit],
                ['LICENSE-GPL', gpl],
            ],
        ),
        ['license-banned'],
    );
    // REUSE-IgnoreStart
    assert.deepEqual(
        problems(
            'MIT',
            ['MIT'],
            [
                ['LICENSE', mit],
                [
                    'src/lib.rs',
                    '// SPDX-License-Identifier: LicenseRef-Proprietary\n',
                    { licenseLike: false, own: false },
                ],
            ],
        ),
        ['license-unknown'],
    );
    // REUSE-IgnoreEnd
    // The MPL text names the GNU GPL in passing: it is not a GPL text.
    assert.deepEqual(
        licenseTitles(
            'Mozilla Public License Version 2.0\n...either the GNU General Public License, Version 2.0, the GNU Lesser',
            policy,
        ).map((title) => title.identifier),
        ['MPL-2.0'],
    );
    assert.deepEqual(
        licenseTitles('GNU LESSER GENERAL PUBLIC LICENSE\nVersion 2.1, February 1999', policy).map(
            (title) => title.identifier,
        ),
        ['LGPL-2.1-only'],
    );
    // A pointer file names the licenses it refers to.
    assert.deepEqual(namedLicenses('This project is dual-licensed under the Unlicense and MIT licenses.', policy), [
        'MIT',
        'Unlicense',
    ]);
    assert.deepEqual(
        problems(
            'Unlicense OR MIT',
            ['MIT'],
            [
                ['COPYING', 'This project is dual-licensed under the Unlicense and MIT licenses.'],
                ['LICENSE-MIT', mit],
            ],
        ),
        [],
    );
    // Fail closed: what a template does not explain is refused, an identifier in no class among it, a condition, or
    // anything that is not an attribution line or words pointing to a license.
    assert.deepEqual(
        problems(
            'MIT',
            ['MIT'],
            [
                ['LICENSE', mit],
                ['LICENSE-other', 'This software is available under MIT OR LicenseRef-Proprietary.'],
            ],
        ),
        ['license-unknown'],
    );
    assert.deepEqual(
        problems('MIT', ['MIT'], [['LICENSE', `${mit}\nAdditional condition: commercial use is prohibited.\n`]]),
        ['license-unknown'],
    );
    assert.deepEqual(problems('MIT', ['MIT'], [['LICENSE', `MIT License\n\n${mit}`]]), []);
    // A placeholder in braces is the template's in brackets (Apache's appendix as many crates ship it).
    assert.deepEqual(
        problems(
            'Apache-2.0',
            ['Apache-2.0'],
            [['LICENSE', apache.replaceAll('[yyyy]', '{yyyy}').replaceAll('"[]"', '"{}"')]],
        ),
        [],
    );
    // A source file's own SPDX expression governs it: MPL-2.0 alone is not MIT's alternative, and incorporated it
    // needs an exception; the same file unused is judged by class only.
    // REUSE-IgnoreStart
    const mplSource = '// SPDX-License-Identifier: MPL-2.0\n';
    // REUSE-IgnoreEnd
    assert.deepEqual(
        problems(
            'MIT OR MPL-2.0',
            ['MIT'],
            [
                ['LICENSE', mit],
                ['src/lib.rs', mplSource, { licenseLike: false, own: false }],
            ],
        ),
        ['copyleft-incorporated'],
    );
    assert.deepEqual(
        problems(
            'MIT OR MPL-2.0',
            ['MIT'],
            [
                ['LICENSE', mit],
                ['tests/fixture.rs', mplSource, { licenseLike: false, own: false, use: 'unused' }],
            ],
        ),
        [],
    );
    // The complete LGPL-3.0 text, with the GNU GPL it incorporates, is one LGPL-3.0 text: an unselected alternative.
    assert.deepEqual(
        problems(
            'MIT OR LGPL-3.0-only',
            ['MIT'],
            [
                ['LICENSE-MIT', mit],
                ['LICENSE-LGPL', templateText('LGPL-3.0-only')],
            ],
        ),
        [],
    );
    // A notice may attribute and point, but not state a condition.
    assert.deepEqual(
        problems(
            'MIT',
            ['MIT'],
            [
                ['LICENSE', mit],
                ['vendor/NOTICE', 'Portions by Example Vendor.\nCommercial use is prohibited.', { own: false }],
            ],
        ),
        ['license-unknown'],
    );
    // A notice file is read for titles and SPDX lines only.
    assert.deepEqual(
        problems(
            'MIT',
            ['MIT'],
            [
                ['LICENSE', mit],
                ['NOTICE', 'Example\nCopyright 2026 Example'],
            ],
        ),
        [],
    );
});

test('a package is read from its tarball only when the tarball is of the lockfile integrity', (context) => {
    /** A one-entry-per-file ustar archive, as npm packs one. */
    function tar(files) {
        const blocks = [];
        for (const [path, text] of files) {
            const body = Buffer.from(text);
            const header = Buffer.alloc(512);
            header.write(path, 0);
            header.write('0000644\0', 100);
            header.write('0000000\0', 108);
            header.write('0000000\0', 116);
            header.write(`${body.length.toString(8).padStart(11, '0')}\0`, 124);
            header.write('00000000000\0', 136);
            header.write('        ', 148);
            header.write('0', 156);
            header.write('ustar\0', 257);
            header.write('00', 263);
            const sum = header.reduce((total, byte) => total + byte, 0);
            header.write(`${sum.toString(8).padStart(6, '0')}\0 `, 148);
            blocks.push(header, body, Buffer.alloc((512 - (body.length % 512)) % 512));
        }
        return Buffer.concat([...blocks, Buffer.alloc(1024)]);
    }
    const tarball = gzipSync(
        tar([
            ['package/package.json', '{"name":"fixture","version":"1.0.0"}'],
            ['package/LICENSE', 'MIT'],
        ]),
    );
    const integrity = integrityOf(tarball);
    const cache = mkdtempSync(join(tmpdir(), 'erden-npm-cache-'));
    context.after(() => rmSync(cache, { recursive: true, force: true }));
    const hex = Buffer.from(integrity.slice('sha512-'.length), 'base64').toString('hex');
    // Not cached, and no fetch: refused (the evaluation never touches the network).
    assert.throws(() => npmTarballs({ cache }).files('fixture', '1.0.0', integrity), /is not in/u);
    writeFileSync(join(cache, `${hex}.tgz`), tarball);
    const files = npmTarballs({ cache }).files('fixture', '1.0.0', integrity);
    assert.deepEqual([...files.keys()], ['package.json', 'LICENSE']);
    // One byte changed in the cached tarball: not of its integrity.
    const flipped = Buffer.from(tarball);
    flipped[flipped.length - 20] ^= 1;
    writeFileSync(join(cache, `${hex}.tgz`), flipped);
    assert.throws(() => npmTarballs({ cache }).files('fixture', '1.0.0', integrity), /not of its lockfile integrity/u);
    // Only SHA-512 is accepted.
    assert.throws(() => npmTarballs({ cache }).files('fixture', '1.0.0', 'sha1-AAAA'), /not a SHA-512/u);
    assert.equal(
        tarballUrl('@scope/name', '1.2.3', 'https://registry.npmjs.org/'),
        'https://registry.npmjs.org/@scope/name/-/name-1.2.3.tgz',
    );
});

test('linked crates follow normal edges only, and mark what only a procedural macro reaches', () => {
    function crate(name, kind = 'lib') {
        return {
            id: name,
            name,
            version: '1.0.0',
            source: name === 'bin' ? null : 'registry+x',
            targets: [{ kind: [kind] }],
        };
    }
    function edge(pkg, kind = null) {
        return { pkg, dep_kinds: [{ kind, target: null }] };
    }
    const metadata = {
        packages: [
            crate('bin'),
            crate('lib'),
            crate('derive', 'proc-macro'),
            crate('syn'),
            crate('dev'),
            crate('build'),
        ],
        resolve: {
            nodes: [
                { id: 'bin', deps: [edge('lib'), edge('derive'), edge('dev', 'dev'), edge('build', 'build')] },
                { id: 'derive', deps: [edge('syn')] },
                { id: 'lib', deps: [] },
                { id: 'syn', deps: [] },
            ],
        },
    };
    assert.deepEqual(
        linkedCrates(metadata, 'bin').map(({ item, procMacro }) => [item.name, procMacro]),
        [
            ['derive', true],
            ['lib', false],
            ['syn', true],
        ],
    );
    assert.deepEqual(
        readCargoLock('[[package]]\nname = "a"\nversion = "1.0.0"\nsource = "s"\nchecksum = "c"\n'),
        new Map([['a@1.0.0@s', { checksum: 'c' }]]),
    );
    assert.equal(
        canonicalJson({ b: 1, a: [{ d: 1, c: 2 }] }),
        '{\n  "a": [\n    {\n      "c": 2,\n      "d": 1\n    }\n  ],\n  "b": 1\n}\n',
    );
});

test('what a crate compiles in: its library directory, build script, and what they include', () => {
    const files = new Map([
        [
            'src/lib.rs',
            Buffer.from('const S: &str = include_str!("../spec/shapes.ttl");\n#[path = "../gen/tables.rs"]\nmod t;\n'),
        ],
        ['gen/tables.rs', Buffer.from('pub const T: &[u8] = include_bytes!("data.bin");\n')],
        ['gen/data.bin', Buffer.from('')],
        ['spec/shapes.ttl', Buffer.from('')],
        [
            'build.rs',
            Buffer.from('fn main() { println!("{}", std::fs::read_to_string("grammar/rules.txt").unwrap()); }\n'),
        ],
        ['grammar/rules.txt', Buffer.from('')],
        ['tests/fixture.rs', Buffer.from('')],
        ['examples/demo.rs', Buffer.from('')],
        ['README.md', Buffer.from('')],
    ]);
    const used = crateUses(
        [
            { kind: ['lib'], path: 'src/lib.rs' },
            { kind: ['custom-build'], path: 'build.rs' },
            { kind: ['test'], path: 'tests/fixture.rs' },
            { kind: ['example'], path: 'examples/demo.rs' },
        ],
        files,
    );
    assert.deepEqual([...used].sort(), [
        'build.rs',
        'gen/data.bin',
        'gen/tables.rs',
        'grammar/rules.txt',
        'spec/shapes.ttl',
        'src/lib.rs',
    ]);
});

test('the Node.js executable a rebuild uses is the pinned one, by archive or by image', () => {
    // linux-arm64-musl pins the image's executable: its SHA-256, which the build's copy (facts/node) must have.
    const musl = pinnedNodeExecutable({ source: root, platform: 'linux-arm64-musl' });
    const pin = JSON.parse(readFileSync(join(root, 'release/node-runtime.json'), 'utf8')).platforms['linux-arm64-musl'];
    assert.equal(`sha256:${musl.sha256}`, pin.imageExecutable.sha256);
    assert.equal(musl.bytes, undefined);
    const work = mkdtempSync(join(tmpdir(), 'erden-third-party-ip-node-'));
    try {
        assert.throws(() => nodeForRebuild(musl, work), /facts\/node/u);
        writeFileSync(join(work, 'node'), 'not the pinned executable');
        assert.throws(() => nodeForRebuild(musl, work), /is not/u);
        const bytes = Buffer.from('an executable');
        const pinned = { sha256: createHash('sha256').update(bytes).digest('hex'), file: 'image:/node' };
        writeFileSync(join(work, 'node'), bytes);
        assert.deepEqual(nodeForRebuild(pinned, work), bytes);
        // An archive's pin rebuilds from the bytes extracted from the verified archive, not from any file.
        assert.equal(nodeForRebuild({ ...pinned, bytes: Buffer.from('x') }, work).toString(), 'x');
    } finally {
        rmSync(work, { recursive: true, force: true });
    }
});
