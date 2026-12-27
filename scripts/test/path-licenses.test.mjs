// The licenses crates carry for some of their paths (scripts/lib/path-licenses.mjs) are in the notices of every binary
// that links them, each as its complete text by its SPDX template (license-list-data v3.29.0, exact apart from the
// template's variable parts): regex-syntax's Unicode-DFS-2016 (erden-shacl and the native front's gate set), libm's
// SunPro and BSD-2-Clause (the gate set) and purrdf-shapes' W3C-20150513 (both), each with its copyright notice (for
// purrdf-shapes, W3C's, kept in scripts/lib/path-notices/). The notices of their sources ship exactly as the license
// policy's reviewed list (reviewedSources) records them, and that list holds every file rustc compiles (its dep-info),
// each of its exact SHA-256; and every PurRDF crate's notices carry PurRDF's NOTICE.txt.
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { cpSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, symlinkSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join, posix, win32 } from 'node:path';
import { test } from 'node:test';

import { hasCompleteText, hasCopyrightLine } from '../lib/license-texts.mjs';
import { PATH_LICENSES, effectivePolicy, licenseText, pathLicensesOf } from '../lib/path-licenses.mjs';

const ROOT = join(import.meta.dirname, '..', '..');
// Each notice set and the crates it lists (linked or used to build: a notices file names both).
const SETS = ['shacl/qualification', 'native-cli/qualification/gate', 'native-cli/qualification/check'];

/** The crates a notices file lists, each with its line and the texts of the license files the line references. */
function listed(directory) {
    const lines = readFileSync(join(ROOT, directory, 'THIRD-PARTY-NOTICES.md'), 'utf8')
        .split('\n')
        .filter((line) => line.startsWith('- '));
    return lines.map((line) => ({
        name: line.slice(2).split(' ')[0],
        line,
        files: [...line.matchAll(/licenses\/([0-9a-f]{64})\.txt \(([^,]+), /gu)].map((match) => ({
            originalName: match[2],
            text: readFileSync(join(ROOT, directory, 'licenses', `${match[1]}.txt`), 'utf8'),
        })),
    }));
}

test('every notice set that lists regex-syntax, libm or purrdf-shapes carries the complete text of its path license', () => {
    const found = new Map();
    for (const directory of SETS) {
        for (const crate of listed(directory).filter((entry) => Object.hasOwn(PATH_LICENSES, entry.name))) {
            const perPath = [...crate.line.matchAll(/`([^`]+)` for ([^;`]+?)(?=; |,? licenses\/|$)/gu)].map(
                (match) => match[1],
            );
            found.set(`${directory} ${crate.name}`, perPath.join(', '));
            for (const entry of PATH_LICENSES[crate.name]) {
                assert.ok(
                    crate.line.includes(`per path \`${entry.license}\` for ${entry.path}`),
                    `${directory}: ${crate.name} lists ${entry.license} for ${entry.path}`,
                );
            }
            for (const license of perPath) {
                const texts = crate.files.flatMap((file) =>
                    noticeBlocks(file).length > 0
                        ? noticeBlocks(file).map((block) => block.text)
                        : [licenseText(file.originalName, file.text)],
                );
                assert.ok(
                    texts.some((text) => hasCompleteText(license, text)),
                    `${directory}: ${crate.name} carries the complete ${license} text`,
                );
                assert.ok(
                    carriesAttributedText(license, texts),
                    `${directory}: ${crate.name} carries a copyright line with its ${license} text`,
                );
            }
        }
    }
    // The binaries that link them: erden-shacl (every platform), the front's gate set (Linux x64 glibc) and its check
    // set (every other front target), which links the engines without native-query.
    assert.deepEqual(Object.fromEntries(found), {
        'native-cli/qualification/check purrdf-shapes': 'W3C-20150513',
        'native-cli/qualification/check regex-syntax': 'Unicode-DFS-2016',
        'native-cli/qualification/gate libm': 'BSD-2-Clause, SunPro',
        'native-cli/qualification/gate purrdf-shapes': 'W3C-20150513',
        'native-cli/qualification/gate regex-syntax': 'Unicode-DFS-2016',
        'shacl/qualification purrdf-shapes': 'W3C-20150513',
        'shacl/qualification regex-syntax': 'Unicode-DFS-2016',
    });
});

/**
 * Whether one of `texts` is the complete `license` text with its own copyright line: a copyright line in another of
 * the crate's files (its MIT license, say) is not the attribution this license requires.
 */
function carriesAttributedText(license, texts) {
    return texts.some((text) => hasCompleteText(license, text) && hasCopyrightLine(text));
}

test("a path license's copyright line must be in its own text, not in another of the crate's files", () => {
    const unicode = readFileSync(
        join(ROOT, 'shacl/qualification/licenses/74db5baf44a41b1000312c673544b3374e4198af5605c7f9080a402cec42cfa3.txt'),
        'utf8',
    );
    const withoutCopyright = unicode
        .split('\n')
        .filter((line) => !/copyright\s+(?:©|\(c\)|\d)/iu.test(line))
        .join('\n');
    const mit = 'Copyright (c) 2014 The Rust Project Developers\n\nPermission is hereby granted, free of charge, ...\n';
    assert.equal(hasCompleteText('Unicode-DFS-2016', withoutCopyright), true);
    assert.equal(carriesAttributedText('Unicode-DFS-2016', [unicode]), true);
    assert.equal(carriesAttributedText('Unicode-DFS-2016', [withoutCopyright, mit]), false);
});

/** The notices of an in-source notices file (`<crate>-notices-in-sources.txt`): `{ text, license, files }` each. */
function noticeBlocks(file) {
    if (!file.originalName.endsWith('-notices-in-sources.txt')) {
        return [];
    }
    return file.text
        .split(/^----$/mu)
        .slice(1)
        .map((block) => {
            const match = /^([\s\S]*?)\n\nLicense: (.+)\nCarried by: (.+)\n*$/u.exec(`${block.trim()}\n`);
            assert.ok(match !== null, `a notice block of ${file.originalName} has its license and files`);
            return { text: match[1], license: match[2], files: match[3].split(', ') };
        });
}

/** The notice sets, each with its license policy and the crate versions its reviewed list holds. */
const REVIEWED = [
    { set: 'native-cli/qualification/gate', policy: 'native-cli/qualification/license-policy.json' },
    { set: 'native-cli/qualification/check', policy: 'native-cli/qualification/license-policy.json' },
    { set: 'shacl/qualification', policy: 'shacl/qualification/license-policy.json' },
];

function policyOf(path) {
    return effectivePolicy(JSON.parse(readFileSync(join(ROOT, path), 'utf8')));
}

test('each reviewed notice of a compiled file ships exactly, with the files that carry it', () => {
    for (const { set, policy } of REVIEWED) {
        const reviewedSources = policyOf(policy).reviewedSources;
        for (const crate of listed(set).filter((entry) => Object.hasOwn(PATH_LICENSES, entry.name))) {
            const reviewed = reviewedSources[`${crate.name}@${crate.line.split(' ')[2].replace(/:$/u, '')}`];
            assert.ok(reviewed !== undefined, `${set}: ${crate.name} has a reviewed list`);
            const expected = new Map();
            for (const [path, entry] of Object.entries(reviewed.files)) {
                if (entry.compiled === false || !Array.isArray(entry.notices)) {
                    continue;
                }
                for (const id of entry.notices) {
                    expected.set(reviewed.notices[id], [...(expected.get(reviewed.notices[id]) ?? []), path].sort());
                }
            }
            const shipped = new Map(
                crate.files.flatMap(noticeBlocks).map((block) => [block.text, [...block.files].sort()]),
            );
            assert.deepEqual(shipped, expected, `${set}: ${crate.name}'s shipped notices are the reviewed ones`);
        }
    }
});

/**
 * The package path of a dep-info `path` in `crate`'s package, with the component it belongs to, or undefined: a path
 * written with either separator (Windows' dep-info uses backslashes) and with `..` segments (purrdf-shapes'
 * include_str!) is read the same.
 */
function packagePath(crate, path) {
    const match = new RegExp(`/(${crate}-(\\d+\\.\\d+\\.\\d+))/(.+)$`, 'u').exec(
        posix.normalize(path.replaceAll('\\', '/')),
    );
    return match === null ? undefined : { component: `${crate}@${match[2]}`, path: match[3] };
}

test('a dep-info path is read the same with either separator', () => {
    const registry = ['index.crates.io-1949cf8c6b5b557f', 'purrdf-shapes-3.0.1'];
    const expected = { component: 'purrdf-shapes@3.0.1', path: 'spec/shacl.ttl' };
    assert.deepEqual(
        packagePath(
            'purrdf-shapes',
            win32.join('C:\\', 'cargo', 'registry', 'src', ...registry, 'src', '..', 'spec', 'shacl.ttl'),
        ),
        expected,
    );
    assert.deepEqual(
        packagePath(
            'purrdf-shapes',
            posix.join('/cargo', 'registry', 'src', ...registry, 'src', '..', 'spec', 'shacl.ttl'),
        ),
        expected,
    );
    assert.equal(
        packagePath('purrdf-shapes', win32.join('C:\\', 'cargo', 'regex-syntax-0.8.12', 'src', 'lib.rs')),
        undefined,
    );
});

/**
 * The dep-info files (`deps/<crate>-<hash>.d`) of the artifacts one `cargo check --message-format=json` reports, fresh
 * or rebuilt: only what that invocation compiles, never a `.d` an earlier build with other features left in deps/.
 */
function depInfoNames(cargoJson) {
    const names = new Set();
    for (const line of cargoJson.split('\n').filter((entry) => entry.startsWith('{'))) {
        const message = JSON.parse(line);
        if (message.reason !== 'compiler-artifact') {
            continue;
        }
        for (const filename of message.filenames) {
            const match = /[\\/]deps[\\/]lib([^\\/]+)\.(?:rmeta|rlib)$/u.exec(filename);
            if (match !== null) {
                names.add(`${match[1]}.d`);
            }
        }
    }
    return names;
}

/** The files rustc's dep-info lists for each crate in scope, by `name@version`, as package paths. */
function depInfo(targetDirectory, triple, names) {
    const deps = join(targetDirectory, triple, 'release', 'deps');
    const found = new Map();
    for (const name of readdirSync(deps).filter((file) => file.endsWith('.d') && names.has(file))) {
        const crate = Object.keys(PATH_LICENSES).find((candidate) =>
            name.startsWith(`${candidate.replaceAll('-', '_')}-`),
        );
        if (crate === undefined) {
            continue;
        }
        const first = readFileSync(join(deps, name), 'utf8').split('\n')[0];
        for (const path of first
            .slice(first.indexOf(': ') + 2)
            .split(' ')
            .filter(Boolean)) {
            const file = packagePath(crate, path);
            if (file !== undefined) {
                found.set(file.component, new Set([...(found.get(file.component) ?? []), file.path]));
            }
        }
    }
    return found;
}

/** The targets of each binary these crates are compiled into, with the crates in scope each links. */
const FRONT_LINUX_RUSTFLAGS = '--cfg getrandom_backend="custom"';
/** The check set links the engines' crates in scope without native-query's (no libm). */
const CHECK = ['purrdf-shapes@3.0.1', 'regex-syntax@0.8.12'];
const SHACL = ['purrdf-shapes@3.0.1', 'regex-syntax@0.8.11'];
const BUILDS = [
    // The native front (release/build-front.mjs): the gate set on Linux x64 glibc, the check set elsewhere.
    ...[
        ['x86_64-unknown-linux-gnu', ['libm@0.2.16', 'purrdf-shapes@3.0.1', 'regex-syntax@0.8.12'], 'gate'],
        ['aarch64-unknown-linux-gnu', CHECK, 'check'],
        ['x86_64-unknown-linux-musl', CHECK, 'check'],
        ['aarch64-unknown-linux-musl', CHECK, 'check'],
        ['aarch64-apple-darwin', CHECK, 'check'],
    ].map(([triple, crates, set]) => ({
        workspace: 'native-cli',
        policy: 'native-cli/qualification/license-policy.json',
        triple,
        crates,
        set: `native-cli/qualification/${set}`,
        rustflags: triple.includes('-linux-') ? FRONT_LINUX_RUSTFLAGS : '',
    })),
    // erden-shacl (.github/workflows/shacl-build.yml): six targets.
    ...[
        'x86_64-unknown-linux-gnu',
        'aarch64-unknown-linux-gnu',
        'x86_64-unknown-linux-musl',
        'aarch64-unknown-linux-musl',
        'x86_64-pc-windows-msvc',
        'aarch64-apple-darwin',
    ].map((triple) => ({
        workspace: 'shacl',
        policy: 'shacl/qualification/license-policy.json',
        triple,
        crates: SHACL,
        set: 'shacl/qualification',
        rustflags: '',
    })),
];

/** The targets the toolchain of `workspace` has a standard library for (rustup's installed targets). */
function installedTargets(workspace) {
    try {
        return execFileSync('rustup', ['target', 'list', '--installed'], {
            cwd: join(ROOT, workspace),
            encoding: 'utf8',
            stdio: ['ignore', 'pipe', 'ignore'],
        })
            .split('\n')
            .filter(Boolean);
    } catch {
        // Without rustup, the host's own target (rustc -vV), whose standard library a toolchain always has.
        const host = /^host: (\S+)$/mu.exec(
            execFileSync('rustc', ['-vV'], { cwd: join(ROOT, workspace), encoding: 'utf8' }),
        );
        return host === null ? [] : [host[1]];
    }
}

test('the reviewed lists hold every file rustc compiles into each binary, by its dep-info, on every target', (context) => {
    try {
        execFileSync('cargo', ['--version'], { stdio: 'ignore' });
    } catch {
        context.skip('cargo is not installed');
        return;
    }
    // cargo check needs only each target's standard library (rustup target add), not its SDK or linker. A target whose
    // standard library is not installed is reported and skipped; every file under a reviewed crate's roots is listed
    // whatever compiles it, so this checks that the files marked compiled are exactly what the targets compile.
    const compiledBy = new Map();
    const skipped = [];
    for (const build of BUILDS) {
        if (!installedTargets(build.workspace).includes(build.triple)) {
            skipped.push(`${build.workspace} ${build.triple}`);
            continue;
        }
        // One target directory per lock, kept so that reruns are incremental. deps/ keeps the dep-info of every earlier
        // build in it, so only the artifacts this invocation reports are read (depInfoNames).
        const lock = createHash('sha256')
            .update(readFileSync(join(ROOT, build.workspace, 'Cargo.lock')))
            .digest('hex')
            .slice(0, 16);
        const target = join(tmpdir(), 'erden-path-licenses-dep-info', `${build.workspace}-${lock}`);
        const cargoJson = execFileSync(
            'cargo',
            [
                'check',
                '--release',
                '--locked',
                '--message-format=json',
                '--manifest-path',
                join(ROOT, build.workspace, 'Cargo.toml'),
                '--target',
                build.triple,
                '--target-dir',
                target,
            ],
            {
                // From the workspace, so that its rust-toolchain.toml picks the toolchain.
                cwd: join(ROOT, build.workspace),
                stdio: ['ignore', 'pipe', 'pipe'],
                encoding: 'utf8',
                maxBuffer: 256 * 1024 * 1024,
                env: { ...process.env, RUSTFLAGS: build.rustflags },
            },
        );
        const compiled = depInfo(target, build.triple, depInfoNames(cargoJson));
        const name = `${build.workspace} ${build.triple}`;
        assert.deepEqual([...compiled.keys()].sort(), build.crates, `${name}: the crates in scope it compiles`);
        // The notice set of the target lists each crate in scope it compiles.
        const listedNames = listed(build.set).map(
            (entry) => `${entry.name}@${entry.line.split(' ')[2].replace(/:$/u, '')}`,
        );
        for (const component of compiled.keys()) {
            assert.ok(listedNames.includes(component), `${name}: ${build.set} lists ${component}`);
        }
        for (const [component, paths] of compiled) {
            const reviewed = policyOf(build.policy).reviewedSources[component];
            assert.ok(reviewed !== undefined, `${name}: ${component} has a reviewed list`);
            const marked = new Set(
                Object.entries(reviewed.files)
                    .filter(([, entry]) => entry.compiled !== false)
                    .map(([path]) => path),
            );
            const unmarked = [...paths].filter((path) => !marked.has(path));
            assert.deepEqual(
                unmarked,
                [],
                `${name}: ${component} compiles only files its reviewed list marks compiled`,
            );
            const key = `${build.policy} ${component}`;
            compiledBy.set(key, { marked, paths: new Set([...(compiledBy.get(key)?.paths ?? []), ...paths]) });
        }
    }
    // Every CI runner (Linux x64 and arm64, macOS arm64, Windows x64) has its host's target among BUILDS; a host with
    // none of them (an Intel Mac) checks nothing, and says so rather than passing.
    if (skipped.length === BUILDS.length) {
        context.skip(`no target of these binaries has its standard library installed here: ${skipped.join(', ')}`);
        return;
    }
    // A file marked compiled must be compiled by some target (when every target was checked).
    if (skipped.length === 0) {
        for (const [key, { marked, paths }] of compiledBy) {
            assert.deepEqual([...marked].sort(), [...paths].sort(), `${key}: the files marked compiled are compiled`);
        }
    } else {
        context.diagnostic(`targets without a standard library, not checked: ${skipped.join(', ')}`);
    }
});

// Sun's 1993 notice as libm's sources carry it, as a person reads it, and a source that carries it.
const SUN_TEXT = [
    'Copyright (C) 1993 by Sun Microsystems, Inc. All rights reserved.',
    '',
    'Developed at SunPro, a Sun Microsystems, Inc. business.',
    'Permission to use, copy, modify, and distribute this',
    'software is freely granted, provided that this notice',
    'is preserved.',
].join('\n');
const SUN_SOURCE = `/*\n${SUN_TEXT.split('\n')
    .map((line) => ` * ${line}`.trimEnd())
    .join('\n')}\n */\n\npub fn f() {}\n`;

function digest(text) {
    return createHash('sha256').update(text).digest('hex');
}

/**
 * pathLicensesOf for a libm-shaped package of `sources` (path → text, or { link } for a symbolic link), with libm's
 * own license file, under the front's policy with a reviewed list of `files` (path → entry, sha256 defaulting to the
 * source's), the crate's reviewed `expression` and its `declared` (Cargo) license.
 */
function libmWith(sources, files, expression = '(MIT OR Apache-2.0) AND MIT AND SunPro', declared = 'MIT') {
    const base = policyOf('native-cli/qualification/license-policy.json');
    const licenseFile = listed('native-cli/qualification/gate')
        .find((entry) => entry.name === 'libm')
        .files.find((file) => file.originalName === 'LICENSE.txt');
    const reviewed = {
        expression,
        roots: ['src/'],
        notices: { sun: SUN_TEXT },
        files: Object.fromEntries(
            Object.entries(files).map(([path, entry]) => [
                path,
                { sha256: typeof sources[path] === 'string' ? digest(sources[path]) : undefined, ...entry },
            ]),
        ),
    };
    const policy = { ...base, reviewedSources: { 'libm@0.2.16': reviewed } };
    const directory = mkdtempSync(join(tmpdir(), 'reviewed-sources-'));
    try {
        writeFileSync(join(directory, 'LICENSE.txt'), licenseFile.text);
        mkdirSync(join(directory, 'src/math'), { recursive: true });
        for (const [path, source] of Object.entries(sources)) {
            if (typeof source === 'string') {
                writeFileSync(join(directory, path), source);
            } else {
                symlinkSync(source.link, join(directory, path));
            }
        }
        const { pathLicenses, files: shipped } = pathLicensesOf(
            { name: 'libm', version: '0.2.16', license: declared },
            policy,
            directory,
        );
        return { pathLicenses, text: shipped.at(-1)?.bytes.toString('utf8') ?? '' };
    } finally {
        rmSync(directory, { recursive: true, force: true });
    }
}

test('the generator ships exactly the reviewed notices, and fails on any file the reviewed list does not match', () => {
    const sun = { spdx: 'MIT AND SunPro', notices: ['sun'] };
    const plain = { spdx: 'MIT', notices: 'none' };
    const result = libmWith(
        { 'src/math/acos.rs': SUN_SOURCE, 'src/lib.rs': 'pub mod math;\n' },
        { 'src/math/acos.rs': sun, 'src/lib.rs': plain },
    );
    assert.deepEqual(result.pathLicenses, [{ license: 'SunPro', paths: ['src/math/'] }]);
    assert.ok(result.text.includes(`----\n\n${SUN_TEXT}\n\nLicense: MIT AND SunPro\nCarried by: src/math/acos.rs\n`));
    // A changed file fails, whatever the change.
    assert.throws(
        () =>
            libmWith(
                { 'src/math/acos.rs': SUN_SOURCE.replace('is preserved.', '') },
                { 'src/math/acos.rs': { ...sun, sha256: digest(SUN_SOURCE) } },
            ),
        /src\/math\/acos\.rs is not the file the reviewed list records/u,
    );
    // An unlisted file fails, and so does a listed file the package lacks.
    assert.throws(
        () => libmWith({ 'src/math/acos.rs': SUN_SOURCE, 'src/math/new.rs': '' }, { 'src/math/acos.rs': sun }),
        /src\/math\/new\.rs is not in the reviewed list/u,
    );
    assert.throws(
        () =>
            libmWith(
                { 'src/math/acos.rs': SUN_SOURCE },
                { 'src/math/acos.rs': sun, 'src/math/gone.rs': { ...plain, sha256: digest('') } },
            ),
        /src\/math\/gone\.rs, in the reviewed list, is not in the package/u,
    );
    // A symbolic link the list does not record fails, even to a listed file.
    assert.throws(
        () =>
            libmWith(
                { 'src/math/acos.rs': SUN_SOURCE, 'src/math/cbrt.rs': { link: 'acos.rs' } },
                { 'src/math/acos.rs': sun, 'src/math/cbrt.rs': { ...plain, sha256: digest(SUN_SOURCE) } },
            ),
        /src\/math\/cbrt\.rs is a symbolic link to src\/math\/acos\.rs, and the reviewed list records a regular file/u,
    );
    // The expression read for a file is evaluated under the policy, and must agree with the crate's.
    assert.throws(
        () =>
            libmWith(
                { 'src/math/acos.rs': SUN_SOURCE },
                { 'src/math/acos.rs': { ...sun, spdx: 'SunPro AND GPL-3.0-only' } },
            ),
        /src\/math\/acos\.rs under `SunPro AND GPL-3\.0-only`, which the license policy does not allow/u,
    );
    // Every identifier and exception is checked wherever it stands, before a branch is selected: banned and
    // unclassified ones are refused even as an alternative; weak copyleft only as an alternative not selected.
    for (const [spdx, why] of [
        ['MIT OR GPL-3.0-only', /GPL-3\.0-only is banned, in any position of an expression/u],
        ['MIT OR LicenseRef-Unclassified', /LicenseRef-Unclassified is not a classified license/u],
        ['MIT OR MIT WITH LicenseRef-Unclassified', /LicenseRef-Unclassified is not a classified license exception/u],
        ['MPL-2.0', /MPL-2\.0 is allowed only as an alternative that is not selected|MPL-2\.0/u],
    ]) {
        assert.throws(
            () =>
                libmWith(
                    { 'src/math/acos.rs': SUN_SOURCE, 'src/lib.rs': 'pub mod math;\n' },
                    { 'src/math/acos.rs': sun, 'src/lib.rs': { ...plain, spdx } },
                ),
            why,
            spdx,
        );
    }
    // The crate's declared license (Cargo metadata) is checked the same way.
    for (const [license, why] of [
        ['MIT OR GPL-3.0-only', /GPL-3\.0-only is banned, in any position of an expression/u],
        ['MIT OR LicenseRef-Unclassified', /LicenseRef-Unclassified is not a classified license/u],
        ['MIT OR MIT WITH LicenseRef-Unclassified', /LicenseRef-Unclassified is not a classified license exception/u],
    ]) {
        assert.throws(
            () => libmWith({ 'src/math/acos.rs': SUN_SOURCE }, { 'src/math/acos.rs': sun }, undefined, license),
            why,
            license,
        );
    }
    assert.deepEqual(
        libmWith(
            { 'src/math/acos.rs': SUN_SOURCE, 'src/lib.rs': 'pub mod math;\n' },
            { 'src/math/acos.rs': sun, 'src/lib.rs': { ...plain, spdx: 'MIT OR MPL-2.0' } },
        ).pathLicenses,
        [{ license: 'SunPro', paths: ['src/math/'] }],
    );
    assert.throws(
        () => libmWith({ 'src/math/acos.rs': SUN_SOURCE }, { 'src/math/acos.rs': sun }, 'MIT'),
        /the reviewed expression `MIT` selects MIT, and its declared license and files select MIT, SunPro/u,
    );
    // A license whose complete text no reviewed notice or license file holds fails.
    assert.throws(
        () => libmWith({ 'src/math/acos.rs': SUN_SOURCE }, { 'src/math/acos.rs': { ...sun, notices: 'none' } }),
        /no license file or reviewed notice that ships holds the complete SunPro terms/u,
    );
});

// W3C's copyright notices for the vocabularies purrdf-shapes 3.0.1 compiles in from spec/, which carry none: the W3C
// Software and Document Short Notice (2023 form), filled in from w3c/data-shapes (scripts/lib/path-notices/PROVENANCE.json).
const W3C_NOTICES = [
    [
        'W3C Shapes Constraint Language (SHACL) Vocabulary: https://github.com/w3c/data-shapes/blob/323182230793fdc396973cd260f36805781d411e/shacl12-vocabularies/shacl.ttl',
        '2016-2026',
    ],
    [
        'W3C SHACL for SHACL Validator: https://github.com/w3c/data-shapes/blob/c96652b7311eaba2c7f18f81affd73af31b53fc1/shacl12-vocabularies/shacl-shacl.ttl',
        '2017-2026',
    ],
    [
        'W3C SHACL Node Expressions Vocabulary: https://github.com/w3c/data-shapes/blob/408466c25beaabdf805b07423fef2a00d0dc2c2a/shacl12-vocabularies/shnex.ttl',
        '2025-2026',
    ],
    [
        'W3C SHACL Node Expressions SPARQL Vocabulary: https://github.com/w3c/data-shapes/blob/15cba55543ee62eff8811408b8bc6e32d450f7c7/shacl12-vocabularies/shnex-sparql.ttl',
        '2025-2026',
    ],
];

test("every notice set that lists purrdf-shapes carries W3C's copyright notice for each vocabulary it compiles in", () => {
    const sets = [];
    for (const directory of SETS) {
        const crate = listed(directory).find((entry) => entry.name === 'purrdf-shapes');
        if (crate === undefined) {
            continue;
        }
        sets.push(directory);
        const notice = crate.files.find((file) => file.originalName === 'purrdf-shapes-spec-W3C.txt');
        assert.ok(notice !== undefined, `${directory}: purrdf-shapes carries W3C's copyright notice`);
        const text = notice.text.replaceAll(/\s+/gu, ' ');
        for (const [title, years] of W3C_NOTICES) {
            assert.ok(
                text.includes(
                    `${title} Copyright © ${years} World Wide Web Consortium. All Rights Reserved. This work is distributed under the W3C® Software and Document License [1] in the hope that it will be useful, but WITHOUT ANY WARRANTY; without even the implied warranty of MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE. [1] https://www.w3.org/Consortium/Legal/copyright-software`,
                ),
                `${directory}: ${title.split(':')[0]}`,
            );
        }
    }
    assert.deepEqual(sets, ['shacl/qualification', 'native-cli/qualification/gate', 'native-cli/qualification/check']);
});

test('the kept W3C notice fails closed when the vocabularies it was derived for change', () => {
    const base = policyOf('shacl/qualification/license-policy.json');
    const item = { name: 'purrdf-shapes', version: '3.0.1', license: 'MIT OR Apache-2.0 OR MulanPSL-2.0' };
    // A package with the shipped W3C-20150513 text and spec/ files that are not the ones the notice was derived for,
    // under a reviewed list that matches them.
    const directory = mkdtempSync(join(tmpdir(), 'path-notices-'));
    try {
        mkdirSync(join(directory, 'licenses/third-party/shacl'), { recursive: true });
        cpSync(
            join(
                ROOT,
                'shacl/qualification/licenses/6ab846deec0c5554a4885b57737bf0455b189ae518f6786adb53d1983c14a400.txt',
            ),
            join(directory, 'licenses/third-party/shacl/0-W3C-software-document-2015.html'),
        );
        mkdirSync(join(directory, 'spec'));
        const files = {};
        for (const name of ['shacl.ttl', 'shacl-shacl.ttl', 'shnex.ttl', 'shnex-sparql.ttl']) {
            writeFileSync(join(directory, 'spec', name), '# changed\n');
            files[`spec/${name}`] = { sha256: digest('# changed\n'), spdx: 'W3C-20150513', notices: 'none' };
        }
        function reviewed(version) {
            return {
                ...base,
                reviewedSources: {
                    [`purrdf-shapes@${version}`]: {
                        ...base.reviewedSources['purrdf-shapes@3.0.1'],
                        expression: '(MIT OR Apache-2.0 OR MulanPSL-2.0) AND W3C-20150513',
                        roots: ['spec/'],
                        files,
                    },
                },
            };
        }
        assert.throws(() => pathLicensesOf(item, reviewed('3.0.1'), directory), /spec\/\S+\.ttl is not the file/u);
        assert.throws(
            () => pathLicensesOf({ ...item, version: '3.0.2' }, reviewed('3.0.2'), directory),
            /has no purrdf-shapes-spec-W3C\.txt for it/u,
        );
    } finally {
        rmSync(directory, { recursive: true, force: true });
    }
});

test("every PurRDF crate's notices carry PurRDF's NOTICE.txt", () => {
    for (const directory of SETS) {
        for (const crate of listed(directory).filter((entry) => entry.name.startsWith('purrdf-'))) {
            // The reasoner's PurRDF 0.12 crates (a git dependency) ship no NOTICE.txt; PurRDF 3 crates do.
            if (!/^- purrdf-\S+ 3\./u.test(crate.line)) {
                continue;
            }
            assert.ok(
                crate.files.some(
                    (file) => file.originalName === 'NOTICE.txt' && file.text.startsWith('PurRDF recipient notices'),
                ),
                `${directory}: ${crate.name} carries PurRDF's NOTICE.txt`,
            );
        }
    }
});

test('a partial text is not the complete terms', () => {
    const full = readFileSync(
        join(ROOT, 'shacl/qualification/licenses/74db5baf44a41b1000312c673544b3374e4198af5605c7f9080a402cec42cfa3.txt'),
        'utf8',
    );
    assert.ok(hasCompleteText('Unicode-DFS-2016', full));
    const fragment = [
        'UNICODE, INC. LICENSE AGREEMENT - DATA FILES AND SOFTWARE',
        'COPYRIGHT AND PERMISSION NOTICE',
        '(a) this copyright and permission notice appear with all copies',
    ].join('\n');
    assert.equal(hasCompleteText('Unicode-DFS-2016', fragment), false);
    assert.equal(
        hasCompleteText('Unicode-DFS-2016', full.replace('NONINFRINGEMENT OF THIRD PARTY RIGHTS.', '')),
        false,
    );
});

test("every crate's declared license is classified whole, even a crate with no path licenses", () => {
    const policy = policyOf('native-cli/qualification/license-policy.json');
    function crate(license) {
        return { name: 'some-crate', version: '1.0.0', license };
    }
    for (const license of [
        'MIT OR GPL-3.0-only',
        'MIT OR GPL-2.0+',
        'MIT OR (Apache-2.0 AND AGPL-3.0-only)',
        'MIT OR LicenseRef-Private',
        'MIT OR Not-A-License',
        'MIT/GPL-3.0-only',
    ]) {
        assert.throws(() => pathLicensesOf(crate(license), policy, '/nonexistent'), /does not allow/u, license);
    }
    // Cargo's deprecated `/` is read as OR, so these classify as their SPDX equivalents do.
    for (const license of ['MIT OR Apache-2.0', 'MIT/Apache-2.0', 'Unlicense/MIT']) {
        assert.deepEqual(pathLicensesOf(crate(license), policy, '/nonexistent'), { pathLicenses: [], files: [] });
    }
});
