// The shared third-party IP policy (release/third-party-ip/policy.json and licenses.mjs) and the evaluator's sources:
// the closed banned list, the entry schemas and their pinning, the license-file cross-check, and the pnpm store reader.
// The evaluator itself is proven on a built tree by scripts/test-cli-archive.mjs (release/third-party-ip/mutations.mjs).
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { test } from 'node:test';
import { gzipSync } from 'node:zlib';

import { parseDepInfo } from '../../release/third-party-ip/depinfo.mjs';
import {
    canonicalJson,
    linkedCrates,
    nodeForRebuild,
    npmAuthors,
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
    resolutionBasisProblems,
    staleEntryFor,
} from '../../release/third-party-ip/licenses.mjs';
import { failureSummary } from '../../release/third-party-ip/mutations.mjs';
import { integrityOf, npmTarballs, pinnedNodeExecutable, tarballUrl } from '../../release/third-party-ip/sources.mjs';
import {
    TEMPLATES,
    attributedNoticeText,
    commentBlocks,
    completeLicenses,
    copyrightHolder,
    groundedHolders,
    hasCopyrightLine,
    isCopyrightStatement,
    licenseFileProblems,
    licenseTitles,
    namedLicenses,
    normalize,
    pinnedTextProblems,
    residual,
    reviewedTextProblems,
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
        ['SunPro', 'permissive'],
        ['Unicode-DFS-2016', 'permissive'],
        ['W3C-20150513', 'permissive'],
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
    // A resolution states its basis: the owner's decision, or a record under the approved framework.
    const settled = {
        ecosystem: 'cargo',
        component: 'left@1.2.3',
        checksum: 'abc',
        problem: 'license-contradiction',
        license: '(MIT OR Apache-2.0) AND MIT',
        evidence: 'e',
        basis: 'framework',
        approved: '2026-12-14',
    };
    assert.deepEqual(entryProblems('resolutions', settled, policy), []);
    assert.match(entryProblems('resolutions', { ...settled, basis: undefined }, policy).join(), /has no basis/u);
    assert.match(
        entryProblems('resolutions', { ...settled, basis: 'coordinator' }, policy).join(),
        /not owner or framework/u,
    );
    // A framework resolution adds only permissive licenses; an owner decision is not limited so.
    assert.deepEqual(resolutionBasisProblems(settled, 'MIT OR Apache-2.0', policy), []);
    assert.deepEqual(resolutionBasisProblems(settled, 'Apache-2.0 OR MIT', policy), []);
    assert.deepEqual(
        resolutionBasisProblems(
            { ...settled, license: '(Apache-2.0 OR MIT) AND Apache-2.0 AND MIT' },
            'MIT/Apache-2.0',
            policy,
        ),
        [],
    );
    // It must keep the declaration as a conjunct: the same licenses with an obligation dropped are a change.
    for (const [declared, license] of [
        ['MIT AND MPL-2.0', 'MIT OR MPL-2.0'],
        ['MIT AND Apache-2.0', 'MIT OR Apache-2.0'],
        ['MIT OR Apache-2.0', 'MIT'],
    ]) {
        assert.match(resolutionBasisProblems({ ...settled, license }, declared, policy).join(), /does not keep/u);
        assert.deepEqual(resolutionBasisProblems({ ...settled, license, basis: 'owner' }, declared, policy), []);
    }
    for (const [license, added] of [
        ['MIT AND (MIT OR MPL-2.0)', 'MPL-2.0 (conditional)'],
        ['MIT AND GPL-3.0-only', 'GPL-3.0-only (banned)'],
        ['MIT AND LicenseRef-Example', 'LicenseRef-Example (unknown)'],
    ]) {
        assert.deepEqual(
            resolutionBasisProblems({ ...settled, license }, 'MIT', policy).map((problem) =>
                problem.includes(`adds ${added}`),
            ),
            [true],
        );
        assert.deepEqual(resolutionBasisProblems({ ...settled, license, basis: 'owner' }, 'MIT', policy), []);
    }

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
    const mit = `Copyright (c) 2026 Example Authors\n\n${readFileSync(join(root, 'release/licenses/MIT.txt'), 'utf8').replace(/^[\s\S]*?Copyright.*\n\s*/u, '')}`;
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
            authors: ['Example Authors <authors@example.com>'],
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
    // Naming licenses explains no text: only a reviewed text (policy.reviewedTexts) does, by the SHA-256 of exactly
    // what the templates leave, normalized.
    const pointer = 'This project is dual-licensed under the Unlicense and MIT licenses.';
    const pointerFiles = [
        ['COPYING', pointer],
        ['LICENSE-MIT', mit],
    ];
    assert.deepEqual(problems('Unlicense OR MIT', ['MIT'], pointerFiles), ['license-unknown']);
    const digest = createHash('sha256').update(normalize(pointer)).digest('hex');
    assert.equal(residual(pointer, []).sha256, digest);
    const entry = {
        sha256: digest,
        locations: ['test COPYING'],
        expression: 'Unlicense OR MIT',
        meaning: 'A pointer.',
        reviewed: '2026-12-13',
    };
    function reviewing(entries) {
        return { policy: { ...policy, reviewedTexts: { entries } } };
    }
    assert.deepEqual(problems('Unlicense OR MIT', ['MIT'], pointerFiles, reviewing([entry])), []);
    // An entry without its meaning (or location, or date) reviews nothing.
    assert.deepEqual(problems('Unlicense OR MIT', ['MIT'], pointerFiles, reviewing([{ ...entry, meaning: '' }])), [
        'license-unknown',
    ]);
    // One word more is another text.
    assert.deepEqual(
        problems(
            'Unlicense OR MIT',
            ['MIT'],
            [
                ['COPYING', `${pointer} Commercial use is prohibited.`],
                ['LICENSE-MIT', mit],
            ],
            reviewing([entry]),
        ),
        ['license-unknown'],
    );
    // A bare copyright statement is explained; anything after it on the line is not.
    const holders = groundedHolders(['Kyle E. Mitchell', 'Example, Inc', 'Example Authors <authors@example.com>']);
    for (const line of [
        'Copyright (c) 2015 Kyle E. Mitchell',
        'Copyright (c) 2019, 2020 Example, Inc.',
        '© 2020 Example Authors <authors@example.com>',
        '// SPDX-FileCopyrightText: 2020 Example Authors',
    ]) {
        assert.equal(isCopyrightStatement(line, holders), true, line);
        // A holder is grounded only by the package's authors or a reviewed holder.
        assert.equal(isCopyrightStatement(line), false, line);
    }
    assert.equal(isCopyrightStatement('Copyright 2026 Example Noncommercial Use Only.', holders), false);
    assert.equal(copyrightHolder('Copyright (c) 2016 Example, Inc. All rights reserved.'), 'Example, Inc');
    assert.equal(copyrightHolder('COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM'), undefined);
    for (const line of [
        'Copyright 2026 Example. Commercial use is prohibited.',
        'Copyright 2026 Example, commercial use is prohibited.',
        'Copyright 2026 Example: commercial use is prohibited',
        'Copyright 2026 Example who prohibits commercial use.',
        'Copyright (c) 2015 Kyle E. Mitchell & other authors listed in AUTHORS',
        'Copyright (c) 2016--2023',
        'copyright assignment is required to contribute to the Rand project.',
        'No copyright assignment is required to contribute to the Rand project. Commercial use is prohibited.',
        'Copyright Node.js contributors. All rights reserved.',
    ]) {
        assert.equal(isCopyrightStatement(line), false, line);
    }
    for (const line of [
        'Copyright 2026 Example. Commercial use is prohibited.',
        'Copyright 2026 Example who prohibits commercial use.',
        'No copyright assignment is required to contribute to the Rand project. Commercial use is prohibited.',
    ]) {
        assert.deepEqual(problems('MIT', ['MIT'], [['LICENSE', `${mit}\n${line}\n`]]), ['license-unknown'], line);
    }
    // A copyright line's holder must be grounded: one of the package's authors, or a reviewed holder. Free
    // capitalized words could otherwise state a restriction, after the terms or as the template's own copyright line.
    const restricting = 'Copyright 2026 Example Noncommercial Use Only.';
    const mitTerms = mit.replace(/^Copyright.*\n\s*/u, '');
    for (const text of [`${mit}\n${restricting}\n`, `${restricting}\n\n${mitTerms}`]) {
        assert.deepEqual(problems('MIT', ['MIT'], [['LICENSE', text]]), ['license-unknown'], text.slice(0, 60));
    }
    assert.deepEqual(problems('MIT', ['MIT'], [['LICENSE', mit]], { authors: [] }), ['license-unknown']);
    assert.deepEqual(problems('MIT', ['MIT'], [['LICENSE', mit]], { authors: ['Other Person'] }), ['license-unknown']);
    // A package.json's people ground its holders, as written and by name.
    assert.deepEqual(
        npmAuthors({
            author: 'Example Authors <authors@example.com>',
            contributors: [{ name: 'Example Vendor', url: 'https://example.com' }],
            maintainers: 'not a list',
        }),
        ['Example Authors <authors@example.com>', 'Example Vendor', 'Example Vendor (https://example.com)'],
    );
    const reviewedHolder = { holder: 'Example Authors', locations: ['test LICENSE'], reviewed: '2026-12-13' };
    assert.deepEqual(
        problems('MIT', ['MIT'], [['LICENSE', mit]], {
            authors: [],
            policy: { ...policy, reviewedHolders: { entries: [reviewedHolder] } },
        }),
        [],
    );
    // An entry without its locations grounds nothing.
    assert.deepEqual(
        problems('MIT', ['MIT'], [['LICENSE', mit]], {
            authors: [],
            policy: { ...policy, reviewedHolders: { entries: [{ ...reviewedHolder, locations: [] }] } },
        }),
        ['license-unknown'],
    );
    // BSD's own copyright line explains a grounded holder only.
    const bsd = templateText('BSD-3-Clause').replace(/^Copyright.*$/mu, 'Copyright (c) 2026 Example Authors.');
    assert.deepEqual(problems('BSD-3-Clause', ['BSD-3-Clause'], [['LICENSE', bsd]]), []);
    assert.deepEqual(problems('BSD-3-Clause', ['BSD-3-Clause'], [['LICENSE', bsd]], { authors: [] }), [
        'license-unknown',
    ]);
    // A notice that restricts use, a title with a condition under it, a JSON license file with terms of its own: each
    // is text no template explains.
    assert.deepEqual(
        problems(
            'MIT',
            ['MIT'],
            [
                ['LICENSE', mit],
                ['NOTICE', 'You can use this software only for educational purposes.'],
            ],
        ),
        ['license-unknown'],
    );
    assert.deepEqual(
        problems(
            'MIT OR MPL-2.0',
            ['MIT'],
            [
                ['LICENSE-MIT', mit],
                [
                    'LICENSE-MPL',
                    'Mozilla Public License Version 2.0\n\nAdditional condition: commercial use is prohibited.\n',
                ],
            ],
        ),
        ['license-unknown'],
    );
    assert.deepEqual(
        problems(
            'MIT',
            ['MIT'],
            [
                ['LICENSE', mit],
                ['LICENSE.json', '{"license":"MIT","terms":"Commercial use is prohibited."}'],
            ],
        ),
        ['license-unknown'],
    );
    // A template's variable part takes names, not prose: the MIT copyright line with a condition in it is not MIT's.
    assert.deepEqual(
        problems(
            'MIT',
            ['MIT'],
            [['LICENSE', mit.replace('Example Authors', 'Example Authors who prohibit commercial use')]],
        ),
        ['license-unknown'],
    );
    // Every license a license-like file holds, at any depth, must be one the declaration covers.
    assert.deepEqual(
        problems(
            'MIT',
            ['MIT'],
            [
                ['LICENSE', mit],
                [
                    'licenses/third-party/docs/LICENSE',
                    readFileSync(join(root, 'LICENSES/ISC.txt'), 'utf8'),
                    { own: false },
                ],
            ],
        ),
        ['license-contradiction'],
    );
    // A license's text in a source file: complete terms the declaration does not cover, or a sentence of a template
    // without its complete terms (a 2004 Sun notice, not SunPro's), are reported.
    const sun =
        '/*\n * Copyright (C) 2004 by Sun Microsystems, Inc. All rights reserved.\n *\n * Permission to use, copy, modify, and distribute this\n * software is freely granted, provided that this notice\n * is preserved.\n */\nfn exp() {}\n';
    assert.deepEqual(
        problems(
            'MIT',
            ['MIT'],
            [
                ['LICENSE', mit],
                ['src/exp.rs', sun, { licenseLike: false, own: false }],
            ],
        ),
        // SunPro is permissive (owner decision 2026-12-14), but MIT does not cover it; the header is not its terms.
        ['license-contradiction', 'license-unknown'],
    );
    assert.deepEqual(
        problems(
            'MIT',
            ['MIT'],
            [
                ['LICENSE', mit],
                ['src/vendored.js', templateText('BSD-3-Clause'), { licenseLike: false, own: false }],
            ],
        ),
        // What its terms select needs a file with them: this one.
        ['license-contradiction'],
    );
    // The MIT warranty sentence in an MIT package's source is MIT's.
    assert.deepEqual(
        problems(
            'MIT',
            ['MIT'],
            [
                ['LICENSE', mit],
                ['src/lib.rs', `fn main() {}\n// ${mit.split('\n').at(-2)}\n`, { licenseLike: false, own: false }],
            ],
        ),
        [],
    );
    // A comment block of an incorporated source file that holds a notice marker (a copyright line, an SPDX tag, a
    // license title, a template sentence), wherever it is, is license text, explained to the word; its
    // SPDX-License-Identifier line is judged as the file's expression. A block with no marker is not read: the
    // "educational purposes" header passes (the documented gap).
    // REUSE-IgnoreStart
    const comments = [
        ['// You can use this software only for educational purposes.\nexport const a = 1;\n', []],
        [
            '#!/usr/bin/env node\n/*! Copyright 2026 Example Authors */\n// SPDX-License-Identifier: MIT\nexport const a = 1;\n',
            [],
        ],
        ['/**\n * Parses things.\n */\nexport const a = 1;\n', []],
        [
            'export const a = 1;\n// Copyright 2026 Example Authors.\n// You can use this software only for educational purposes.\n',
            ['license-unknown'],
        ],
        ['export const a = 1;\n/** (c) 2026 Example Authors, for educational use only. */\n', ['license-unknown']],
        ['const url = "// Copyright 2026 Example Authors, for educational use only.";\n', []],
        ['export const a = 1;\n// Copyright 2026 Somebody Else\n', ['license-unknown']],
        ['export const a = 1;\n// (c) double-close: open, close, close again.\n', []],
    ];
    // REUSE-IgnoreEnd
    for (const [text, expected] of comments) {
        assert.deepEqual(
            problems(
                'MIT',
                ['MIT'],
                [
                    ['LICENSE', mit],
                    ['dist/index.js', text, { licenseLike: false, own: false }],
                ],
            ),
            expected,
            text,
        );
    }
    // An unused file's comments are not read.
    assert.deepEqual(
        problems(
            'MIT',
            ['MIT'],
            [
                ['LICENSE', mit],
                ['test/index.js', comments[3][0], { licenseLike: false, own: false, use: 'unused' }],
            ],
        ),
        [],
    );
    assert.deepEqual(
        commentBlocks(
            'src/lib.rs',
            '// a\n/* b /* c */ d */\n#![no_std]\nlet s = "// no"; let r = r#"/* no */"#; fn f<\'a>() {}\n//! e\n',
        ),
        [
            { text: '// a\n/* b /* c */ d */', line: 1, doc: false },
            { text: '//! e', line: 5, doc: true },
        ],
    );
    assert.deepEqual(commentBlocks('data.bin', '// a\n'), []);
    // Complete terms in a source header select their license like an SPDX line: its license file must ship (Astra:
    // `MIT OR BSD-3-Clause`, BSD-3-Clause's terms in a bundled source, its text only at an unused tests/LICENSE-BSD).
    const selecting = licenseFileProblems({
        declared: 'MIT OR BSD-3-Clause',
        selected: ['MIT'],
        files: [
            { name: 'LICENSE', bytes: Buffer.from(mit), own: true, licenseLike: true, use: 'incorporated' },
            {
                name: 'src/vendored.js',
                bytes: Buffer.from(`/*\n${bsd}\n*/\nexport const a = 1;\n`),
                own: false,
                licenseLike: false,
                use: 'incorporated',
            },
            { name: 'tests/LICENSE-BSD', bytes: Buffer.from(bsd), own: false, licenseLike: true, use: 'unused' },
        ],
        policy,
        ported: false,
        authors: ['Example Authors'],
        judgeFile: (expression) => judgeLicense(expression, policy, { use: 'incorporated', hasText: () => true }),
    });
    assert.deepEqual(selecting.problems, []);
    assert.deepEqual(
        selecting.justifying,
        new Map([
            ['MIT', ['LICENSE']],
            ['BSD-3-Clause', ['src/vendored.js', 'tests/LICENSE-BSD']],
        ]),
    );
    // The files whose complete terms select a license are reported, wherever they are, for the notices to ship.
    assert.deepEqual(
        licenseFileProblems({
            declared: 'MIT',
            selected: ['MIT'],
            files: [{ name: 'tests/LICENSE', bytes: Buffer.from(mit), own: false, licenseLike: true, use: 'unused' }],
            policy,
            ported: false,
            judgeFile: () => ({ ok: true }),
        }).justifying,
        new Map([['MIT', ['tests/LICENSE']]]),
    );
    // Fail closed: what a template does not explain is refused, an identifier in no class among it, a condition, or
    // anything that is not a bare copyright statement or a reviewed text.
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
    // A notice of copyright statements of grounded holders alone is explained.
    assert.deepEqual(
        problems(
            'MIT',
            ['MIT'],
            [
                ['LICENSE', mit],
                ['NOTICE', 'Copyright 2026 Example\nCopyright (c) 2025 Example Vendor Inc.'],
            ],
            { authors: ['Example Authors', 'Example Vendor Inc.'] },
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

test('what a crate compiles in is what rustc lists in its dep-info, include!(concat!(...)) and include_bytes! included', () => {
    const work = mkdtempSync(join(tmpdir(), 'erden-third-party-ip-depinfo-'));
    try {
        mkdirSync(join(work, 'src'));
        mkdirSync(join(work, 'vendor'));
        mkdirSync(join(work, 'data'));
        writeFileSync(
            join(work, 'src/lib.rs'),
            'include!(concat!("../vendor/", "part.rs"));\npub const B: &[u8] = include_bytes!("../data/with space.bin");\nmod inner;\n',
        );
        writeFileSync(
            join(work, 'src/inner.rs'),
            'pub const S: &str = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/data/s.txt"));\n',
        );
        writeFileSync(join(work, 'vendor/part.rs'), 'pub fn part() {}\n');
        writeFileSync(join(work, 'data/with space.bin'), Buffer.from([0, 1, 2]));
        writeFileSync(join(work, 'data/s.txt'), 'text');
        writeFileSync(join(work, 'data/unused.txt'), 'not compiled');
        execFileSync(
            'rustc',
            [
                '--edition',
                '2021',
                '--crate-type',
                'lib',
                '--crate-name',
                'fixture',
                '--emit',
                `dep-info=${join(work, 'fixture.d')}`,
                'src/lib.rs',
            ],
            { cwd: work, env: { ...process.env, CARGO_MANIFEST_DIR: work }, stdio: 'pipe' },
        );
        const files = parseDepInfo(readFileSync(join(work, 'fixture.d'), 'utf8')).map((file) => resolve(work, file));
        assert.deepEqual([...new Set(files)].sort(), [
            join(work, 'data/s.txt'),
            join(work, 'data/with space.bin'),
            join(work, 'src/inner.rs'),
            join(work, 'src/lib.rs'),
            join(work, 'vendor/part.rs'),
        ]);
    } finally {
        rmSync(work, { recursive: true, force: true });
    }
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

test('a comment attributing third-party terms counts only as a reviewed text with an expression the declaration includes', () => {
    const mit = `Copyright (c) 2026 Example Authors\n\n${readFileSync(join(root, 'release/licenses/MIT.txt'), 'utf8').replace(/^[\s\S]*?Copyright.*\n\s*/u, '')}`;
    const adapted =
        '//! Adapted in part from Example Lib.\n//! Example Lib is copyright its authors and available under an MIT license.\npub fn f() {}\n';
    function read(declared, entries) {
        return licenseFileProblems({
            declared,
            selected: ['MIT'],
            files: [
                { name: 'LICENSE-MIT', bytes: Buffer.from(mit), own: true, licenseLike: true, use: 'incorporated' },
                {
                    name: 'src/adapted.rs',
                    bytes: Buffer.from(adapted),
                    own: false,
                    licenseLike: false,
                    use: 'incorporated',
                },
            ],
            policy: { ...policy, reviewedTexts: { entries } },
            ported: false,
            authors: ['Example Authors'],
            judgeFile: (expression) => judgeLicense(expression, policy, { use: 'incorporated', hasText: () => true }),
        });
    }
    // With no reviewed text, the block is refused; its digest is the one an entry records.
    const unreviewed = read('MIT OR Apache-2.0', []);
    assert.deepEqual(
        unreviewed.problems.map((problem) => problem.rule),
        ['license-unknown'],
    );
    assert.deepEqual(unreviewed.attributed, []);
    const [, digest] = /sha256:([0-9a-f]{64})/u.exec(unreviewed.problems[0].reason);
    const entry = {
        sha256: digest,
        locations: ['src/adapted.rs'],
        expression: 'MIT OR Apache-2.0',
        meaning: 'a test entry',
        reviewed: '2026-12-14',
    };
    // A reviewed text stating exactly the declared expression (or none) explains the block and adds nothing.
    for (const [declared, expression] of [
        ['MIT OR Apache-2.0', 'MIT OR Apache-2.0'],
        ['MIT OR Apache-2.0', 'Apache-2.0 OR MIT'],
        ['MIT/Apache-2.0', 'MIT OR Apache-2.0'],
        ['MIT OR Apache-2.0', 'none'],
    ]) {
        const plain = read(declared, [{ ...entry, expression }]);
        assert.deepEqual(plain.problems, []);
        assert.deepEqual(plain.attributed, []);
    }
    // One alternative of the declaration (an Apache-only header in an MIT OR Apache-2.0 crate), a part of it or
    // third-party terms: the file is attributed, its notice must ship, and what it states is selected, so its complete
    // terms are needed (the fixture has only an MIT text).
    for (const [declared, expression, problems] of [
        [
            'MIT OR Apache-2.0',
            'Apache-2.0',
            [
                'no file has the complete Apache-2.0 terms (its SPDX template, list 3.29.0), which src/adapted.rs selects',
            ],
        ],
        ['(MIT OR Apache-2.0) AND MIT', 'MIT', []],
    ]) {
        const recorded = read(declared, [{ ...entry, expression }]);
        assert.deepEqual(
            recorded.problems.map((problem) => problem.reason),
            problems,
        );
        // The notices carry the block's own text (comment markers, LF, a final newline), not the whole file.
        assert.deepEqual(recorded.attributed, [
            {
                file: 'src/adapted.rs',
                expression,
                text: '//! Adapted in part from Example Lib.\n//! Example Lib is copyright its authors and available under an MIT license.\n',
            },
        ]);
        assert.equal(
            recorded.attributed[0].text,
            attributedNoticeText(commentBlocks('src/adapted.rs', adapted)[0].text),
        );
        assert.ok(recorded.justifying.has(expression));
    }
    // An expression the declaration does not include contradicts it (beside the MIT license file Apache-2.0 does not
    // name), and the file is not attributed.
    const contradicted = read('Apache-2.0', [{ ...entry, expression: 'MIT' }]);
    assert.deepEqual(
        contradicted.problems
            .filter((problem) => problem.reason.startsWith('src/adapted.rs'))
            .map((problem) => [problem.rule, problem.reason]),
        [
            [
                'license-contradiction',
                'src/adapted.rs has a comment at line 1 that states MIT (a reviewed text), and Apache-2.0 does not include MIT',
            ],
        ],
    );
    assert.deepEqual(contradicted.attributed, []);
    // An entry must say what it states: an SPDX expression, or none.
    assert.deepEqual(reviewedTextProblems({ ...entry, expression: undefined }), [
        'no expression (what it states: an SPDX expression, or none)',
    ]);
    assert.deepEqual(reviewedTextProblems({ ...entry, expression: 'MIT ORR' }), [
        'an expression that is neither an SPDX expression nor none',
    ]);
    // An SPDX tag is a notice marker, and an SPDX line explains itself only when it is the tag and an expression.
    for (const text of [
        // REUSE-IgnoreStart
        '// SPDX-License-Identifier: MIT\n// Commercial use is prohibited.\n',
        '// Copyright 2026 Example Authors.\n// SPDX-License-Identifier: MIT; commercial use is prohibited.\n',
        // REUSE-IgnoreEnd
    ]) {
        assert.deepEqual(
            licenseFileProblems({
                declared: 'MIT',
                selected: ['MIT'],
                files: [
                    { name: 'LICENSE-MIT', bytes: Buffer.from(mit), own: true, licenseLike: true, use: 'incorporated' },
                    { name: 'src/a.rs', bytes: Buffer.from(text), own: false, licenseLike: false, use: 'incorporated' },
                ],
                policy,
                ported: false,
                authors: ['Example Authors'],
                judgeFile: (expression) => judgeLicense(expression, policy, { use: 'incorporated' }),
            }).problems.map((problem) => problem.rule),
            ['license-unknown'],
        );
    }
    // The notice marker is the whole word: "copyrightable" alone is not one.
    assert.deepEqual(
        licenseFileProblems({
            declared: 'MIT',
            selected: ['MIT'],
            files: [
                { name: 'LICENSE-MIT', bytes: Buffer.from(mit), own: true, licenseLike: true, use: 'incorporated' },
                {
                    name: 'src/a.rs',
                    bytes: Buffer.from('//! Algorithms are not copyrightable; use it only for education.\n'),
                    own: false,
                    licenseLike: false,
                    use: 'incorporated',
                },
            ],
            policy,
            ported: false,
            authors: ['Example Authors'],
            judgeFile: (expression) => judgeLicense(expression, policy, { use: 'incorporated' }),
        }).problems,
        [],
    );
});

test('a LicenseRef is permissive only where a file is one of the texts the owner pinned for it', () => {
    const page = 'W3C Document License (LicenseRef-Example-Document)\r\nPermission to copy, with this notice.\r\n';
    const entry = {
        identifier: 'LicenseRef-Example-Document',
        // Pinned with LF line endings: the CRLF copy is the same text.
        sha256: createHash('sha256').update(page.replaceAll('\r\n', '\n')).digest('hex'),
        text: 'an example page',
        basis: 'owner',
        decided: '2026-12-14',
    };
    assert.deepEqual(pinnedTextProblems(entry), []);
    assert.deepEqual(pinnedTextProblems({ ...entry, identifier: 'W3C' }), [
        'identifier must be a LicenseRef- identifier',
    ]);
    assert.deepEqual(pinnedTextProblems({ ...entry, basis: 'framework' }), [
        'basis must be "owner": only the owner classes a text',
    ]);
    const pinned = {
        ...policy,
        classes: { ...policy.classes, permissive: { ...policy.classes.permissive, pinnedTexts: [entry] } },
    };
    function rules(text, using = pinned, others = []) {
        return licenseFileProblems({
            declared: 'MIT',
            selected: [],
            files: [
                ['licenses/third-party/doc/0-license.html', text],
                ['licenses/third-party/doc/NOTICE', 'This data is under LicenseRef-Example-Document.\n'],
                ...others,
            ].map(([name, bytes]) => ({
                name,
                bytes: Buffer.from(bytes),
                own: false,
                licenseLike: true,
                use: 'unused',
            })),
            policy: using,
            ported: false,
            judgeFile: (expression) => judgeLicense(expression, using, { use: 'redistributed' }),
        })
            .problems.filter((problem) => problem.rule === 'license-unknown')
            .map((problem) => problem.reason);
    }
    // The pinned text: the identifier is permissive in this component, and the page is explained by it.
    assert.deepEqual(rules(page), []);
    // Any other text, or no pinned entry: the LicenseRef is in no class, and the page is unexplained.
    assert.ok(
        rules(page.replace('copy', 'copy and sell')).some((reason) =>
            /LicenseRef-Example-Document, which is in no class/u.test(reason),
        ),
    );
    assert.ok(rules(page, policy).some((reason) => /LicenseRef-Example-Document, which is in no class/u.test(reason)));
});

test('a failed evaluation reports the total of each kind and the count of each package before the list, and keeps the list in a file', () => {
    const work = mkdtempSync(join(tmpdir(), 'erden-failure-summary-test-'));
    const previous = process.env.TMPDIR;
    process.env.TMPDIR = join(work, 'temporary');
    mkdirSync(process.env.TMPDIR);
    const tree = join(work, 'work', 'tree');
    mkdirSync(tree, { recursive: true });
    const stderr = [
        'license-unknown: cargo:geo@0.31.0: src/a.rs has a comment with a notice',
        'license-unknown: cargo:geo@0.31.0: src/b.rs has a comment with a notice',
        'license-unknown: cargo:oxttl@0.2.3: src/chunker.rs has a comment with a notice',
        'notice-license-missing: cargo:libm@0.2.16: THIRD-PARTY-NOTICES/cli lacks its LICENSE.txt',
        'not a failure line',
        '',
    ].join('\n');
    try {
        const message = failureSummary(tree, stderr);
        const [head, kept] = /^([\s\S]*?)\nThe whole output: (.*)$/mu.exec(message).slice(1);
        assert.equal(
            head,
            [
                `The third-party IP evaluation of ${tree} fails: 4 failures, by kind:`,
                'license-unknown: 3 (cargo:geo@0.31.0 2, cargo:oxttl@0.2.3 1)',
                'notice-license-missing: 1 (cargo:libm@0.2.16 1)',
            ].join('\n'),
        );
        assert.ok(message.endsWith(`\n\n${stderr}`));
        assert.equal(readFileSync(kept, 'utf8'), stderr);
        // Under the temporary directory, outside the work directory the archive test removes.
        assert.ok(kept.startsWith(`${process.env.TMPDIR}/erden-third-party-ip-failures-`));
        rmSync(join(work, 'work'), { recursive: true, force: true });
        assert.equal(readFileSync(kept, 'utf8'), stderr);
    } finally {
        if (previous === undefined) {
            delete process.env.TMPDIR;
        } else {
            process.env.TMPDIR = previous;
        }
        rmSync(work, { recursive: true, force: true });
    }
});
