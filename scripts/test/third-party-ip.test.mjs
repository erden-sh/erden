// The shared third-party IP policy (release/third-party-ip/policy.json and licenses.mjs) and the evaluator's sources:
// the closed banned list, the entry schemas and their pinning, the license-file cross-check, and the pnpm store reader.
// The evaluator itself is proven on a built tree by scripts/test-cli-archive.mjs (release/third-party-ip/mutations.mjs).
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { join, resolve } from 'node:path';
import { test } from 'node:test';

import { canonicalJson, linkedCrates, readCargoLock } from '../../release/third-party-ip/evaluate.mjs';
import {
    contradictionProblems,
    duplicateKeys,
    entryFor,
    entryProblems,
    judgeLicense,
    licenseClass,
    loadPolicy,
    parseStrictJson,
    staleEntryFor,
} from '../../release/third-party-ip/licenses.mjs';
import { pnpmStore, pnpmStorePath } from '../../release/third-party-ip/sources.mjs';

const root = resolve(import.meta.dirname, '../..');
const policy = loadPolicy();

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

test('license files are cross-checked with the declared expression', () => {
    const mit = readFileSync(join(root, 'release/licenses/MIT.txt'), 'utf8');
    assert.deepEqual(contradictionProblems('MIT', ['MIT'], [['LICENSE', mit]], policy), []);
    assert.deepEqual(contradictionProblems('MIT OR LGPL-2.1-or-later', ['MIT'], [['LICENSE', mit]], policy), []);
    assert.deepEqual(contradictionProblems('Apache-2.0', ['Apache-2.0'], [['LICENSE', mit]], policy), [
        'LICENSE is MIT or MIT-0 text, which Apache-2.0 does not name',
        'no license file has the complete Apache-2.0 text',
    ]);
});

test('the pnpm store gives a locked package its verified files, and nothing for another integrity', () => {
    const store = pnpmStorePath(root);
    const lock = readFileSync(join(root, 'pnpm-lock.yaml'), 'utf8');
    const integrity = /^ {2}n3@2\.1\.1:\n {4}resolution: \{integrity: (\S+)\}/mu.exec(lock)?.[1];
    assert.ok(integrity !== undefined, 'pnpm-lock.yaml locks n3@2.1.1');
    const npm = pnpmStore({ store, source: root });
    const files = npm.files('n3', '2.1.1', integrity);
    assert.equal(JSON.parse(files.get('package.json').toString('utf8')).version, '2.1.1');
    assert.ok(files.has('LICENSE.md'));
    assert.throws(() => npm.files('n3', '2.1.1', `sha512-${'A'.repeat(86)}==`), /no package indexed/u);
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
