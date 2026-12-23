// The native front in the release (release/build-front.mjs): which platforms ship it, how it is built, how an archive
// build takes it, its notices, and what the pins and npm packages say about it.
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { cpSync, existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join, relative, resolve, sep } from 'node:path';
import { test } from 'node:test';

import {
    NOTICE_SETS,
    cargoLockDigest,
    generateNotices,
    manifestDigests,
    keptLicenseProblems,
    lockedComponents,
    noticeSetOf,
    staleNotices,
    staleNoticesMessage,
} from '../../native-cli/qualification/generate-notices.mjs';
import {
    portedDigest,
    portedEntriesFor,
    portedNoticeProblems,
    citedSourcePaths,
    portedProblems,
    readPorted,
    rustComments,
    mentionsName,
} from '../../native-cli/qualification/ported.mjs';
import { checkedFront } from '../../release/build-cli-archive.mjs';
import {
    FRONT_BUILD_DEFINITION_PATHS,
    FRONT_EXPORT_PATHS,
    FRONT_RECORD_SCHEMA,
    FRONT_SOURCE_DATE_EPOCH,
    builtAsDefined,
    exportSource,
    frontCargoConfiguration,
    FRONT_TARGETS,
    frontRustflagsRecord,
    frontSourceKey,
    frontTargetOf,
    planFrontBuild,
    sha256,
} from '../../release/build-front.mjs';
import { RELEASE_PLATFORMS, archiveName, shipsFront } from '../../release/lib/platforms.mjs';
import { singleExecutablePath } from '../../release/lib/sea.mjs';
import { executables } from '../../release/npm-packages.mjs';
import { frontsOf, pinDifferences, pinsOf } from '../../release/pins.mjs';
import { RUST_TOOLCHAIN } from '../../shacl/qualification/verify-binary-reproducible.mjs';

const root = resolve(import.meta.dirname, '..', '..');

test('every Unix platform ships the front, built for its target, and Windows keeps its single executable', () => {
    for (const [platform, definition] of Object.entries(RELEASE_PLATFORMS)) {
        if (definition.os === 'win32') {
            assert.equal(shipsFront(platform), false);
            assert.equal(frontTargetOf(platform), undefined);
            assert.equal(singleExecutablePath(definition.os), 'bin/erden.exe');
        } else {
            assert.equal(shipsFront(platform), true, platform);
            assert.equal(frontTargetOf(platform), definition.target, platform);
            assert.ok(FRONT_TARGETS.includes(definition.target), platform);
            assert.equal(singleExecutablePath(definition.os), 'lib/erden-node');
        }
    }
    assert.throws(() => frontTargetOf('plan9-x64'), /not a release platform/u);
});

test('a Linux front builds in its pinned image with the engines reproducible-build flags, on its own CPU only', () => {
    const linux = { platform: 'linux', arch: 'x64' };
    const plan = planFrontBuild('x86_64-unknown-linux-gnu', linux, {}, '1700000000');
    assert.equal(plan.kind, 'docker');
    assert.equal(plan.dockerPlatform, 'linux/amd64');
    assert.match(plan.image, /^rust@sha256:[0-9a-f]{64}$/u);
    assert.match(plan.command, /cargo build --release --locked --target x86_64-unknown-linux-gnu --bin erden$/u);
    assert.match(plan.command, /CARGO_INCREMENTAL=0 SOURCE_DATE_EPOCH=1700000000/u);
    assert.match(plan.command, /--build-id=none/u);
    assert.match(plan.command, /--remap-path-prefix=\/work=\/erden --remap-path-prefix=\/usr\/local\/cargo=\/cargo/u);
    assert.equal(plan.rustflagsRecord, frontRustflagsRecord('x86_64-unknown-linux-gnu'));
    const musl = planFrontBuild('x86_64-unknown-linux-musl', linux);
    assert.notEqual(musl.image, plan.image, 'musl builds in the Alpine image');
    assert.throws(() => planFrontBuild('aarch64-unknown-linux-gnu', linux), /builds only on a linux arm64 host/u);
    assert.throws(() => planFrontBuild('aarch64-apple-darwin', linux), /builds only on a darwin arm64 host/u);
    assert.throws(() => planFrontBuild('x86_64-pc-windows-msvc', linux), /no build for x86_64-pc-windows-msvc/u);
});

test('a macOS front builds natively with the pinned toolchain and its paths remapped', () => {
    const plan = planFrontBuild(
        'aarch64-apple-darwin',
        { platform: 'darwin', arch: 'arm64' },
        {
            exportRoot: '/x/export-a',
            cargoHome: '/u/.cargo',
        },
    );
    assert.equal(plan.kind, 'native');
    assert.deepEqual(plan.args.slice(0, 3), ['run', '1.98.0', 'cargo']);
    assert.equal(plan.args.at(-1), '/x/export-a/native-cli/Cargo.toml');
    assert.equal(plan.env.RUSTFLAGS, '--remap-path-prefix=/x/export-a=/erden --remap-path-prefix=/u/.cargo=/cargo');
    assert.throws(
        () => planFrontBuild('aarch64-apple-darwin', { platform: 'darwin', arch: 'arm64' }),
        /needs the export and the Cargo home/u,
    );
});

test('the committed front notices are of native-cli/Cargo.lock and name every target', () => {
    const qualification = join(root, 'native-cli', 'qualification');
    const index = JSON.parse(readFileSync(join(qualification, 'front-notices.json'), 'utf8'));
    assert.equal(
        index.cargoLockSha256,
        cargoLockDigest(join(root, 'native-cli')),
        'native-cli/Cargo.lock changed: run node native-cli/qualification/generate-notices.mjs',
    );
    assert.deepEqual(Object.keys(index.targets).sort(), [...FRONT_TARGETS]);
    for (const target of FRONT_TARGETS) {
        const set = noticeSetOf(target);
        assert.equal(index.targets[target], set, target);
        for (const name of ['THIRD-PARTY-NOTICES.md', 'sbom.json', 'licenses']) {
            assert.ok(existsSync(join(qualification, set, name)), `${set}/${name}`);
        }
        // Each license text is named by its SHA-256, as checked out (LF line endings).
        for (const name of readdirSync(join(qualification, set, 'licenses'))) {
            const bytes = readFileSync(join(qualification, set, 'licenses', name));
            assert.equal(`${sha256(bytes).slice('sha256:'.length)}.txt`, name, `${set}/licenses/${name}`);
        }
        const sbom = JSON.parse(readFileSync(join(qualification, set, 'sbom.json'), 'utf8'));
        assert.equal(sbom.bomFormat, 'CycloneDX');
        assert.ok(sbom.components.length > 0, set);
    }
    assert.equal(NOTICE_SETS['x86_64-unknown-linux-gnu'], 'gate');
});

test('the committed front notices are what the generator writes today, and a changed copy is not', (context) => {
    const qualification = join(root, 'native-cli', 'qualification');
    const { files } = generateNotices();
    const stale = staleNotices(files);
    assert.deepEqual(stale, [], staleNoticesMessage(stale));

    // A copy with a changed index, a changed notice, a missing SBOM and a license text nothing generates.
    const copy = mkdtempSync(join(tmpdir(), 'erden-front-notices-'));
    context.after(() => rmSync(copy, { recursive: true, force: true }));
    for (const name of ['front-notices.json', 'gate', 'launcher']) {
        cpSync(join(qualification, name), join(copy, name), { recursive: true });
    }
    assert.deepEqual(staleNotices(files, copy), []);
    for (const path of ['front-notices.json', 'gate/THIRD-PARTY-NOTICES.md']) {
        writeFileSync(join(copy, path), `${readFileSync(join(copy, path), 'utf8')}\n`);
    }
    rmSync(join(copy, 'launcher', 'sbom.json'));
    writeFileSync(join(copy, 'launcher', 'licenses', 'extra.txt'), 'extra\n');
    const changed = staleNotices(files, copy);
    assert.deepEqual(changed, [
        'front-notices.json',
        'gate/THIRD-PARTY-NOTICES.md',
        'launcher/licenses/extra.txt',
        'launcher/sbom.json',
    ]);
    const message = staleNoticesMessage(changed);
    assert.match(message, /^ {2}native-cli\/qualification\/launcher\/sbom\.json$/mu);
    assert.match(message, /Run `node native-cli\/qualification\/generate-notices\.mjs`/u);
});

/**
 * The crates native-cli builds from paths, transitively (normal and build dependencies, every target), each with the
 * workspace manifest it inherits from, if any: repository-relative.
 */
function frontPathCrates() {
    const crates = new Set();
    const manifests = new Set();
    const pending = ['native-cli'];
    while (pending.length > 0) {
        const crate = pending.pop();
        if (crates.has(crate)) {
            continue;
        }
        crates.add(crate);
        const text = readFileSync(join(root, crate, 'Cargo.toml'), 'utf8');
        if (/^[\w-]+(?:\.[\w-]+)*\.workspace\s*=\s*true/mu.test(text)) {
            let directory = dirname(join(root, crate));
            while (
                !existsSync(join(directory, 'Cargo.toml')) ||
                !/^\[workspace\]/mu.test(readFileSync(join(directory, 'Cargo.toml'), 'utf8'))
            ) {
                assert.notEqual(directory, root, `${crate} inherits from a workspace with no manifest`);
                directory = dirname(directory);
            }
            manifests.add(repositoryPath(join(directory, 'Cargo.toml')));
        }
        let dependencies = false;
        let table = false;
        for (const line of text.split('\n')) {
            const header = /^\[([^\]]+)\]\s*$/u.exec(line);
            if (header !== null) {
                const name = header[1].replace(/^target\.(?:'[^']*'|"[^"]*"|[^.]+)\./u, '');
                dependencies = /^(?:build-)?dependencies$/u.test(name);
                table = /^(?:build-)?dependencies\.[\w-]+$/u.test(name);
                continue;
            }
            const path = /(?:^|[{,]\s*)path\s*=\s*"([^"]+)"/u.exec(line);
            if (path !== null && (dependencies || table)) {
                pending.push(repositoryPath(resolve(root, crate, path[1])));
            }
        }
    }
    return { crates: [...crates].sort(), manifests: [...manifests].sort() };
}

/** `path` relative to the repository, with '/' separators as FRONT_EXPORT_PATHS has them, on Windows too. */
function repositoryPath(path) {
    return relative(root, path).split(sep).join('/');
}

function exported(path) {
    return FRONT_EXPORT_PATHS.some((entry) => path === entry || path.startsWith(`${entry}/`));
}

test('the front export and source key cover every crate native-cli builds from a path', (context) => {
    const { crates, manifests } = frontPathCrates();
    // The crates this guard is known to find: a new one must be exported, or the clean release build cannot resolve it.
    for (const crate of ['native-gate', 'native-package-format', 'native-store']) {
        assert.ok(crates.includes(crate), `${crate} is not found as a path dependency`);
    }
    for (const path of [...crates, ...manifests]) {
        assert.ok(exported(path), `${path} is built by native-cli but missing from FRONT_EXPORT_PATHS`);
    }
    // The source key changes with any of them: a commit that differs from HEAD in one file there.
    const directory = mkdtempSync(join(tmpdir(), 'erden-front-key-'));
    context.after(() => rmSync(directory, { recursive: true, force: true }));
    // A fixed identity for the probe commits: a CI runner has none of its own, and git commit-tree refuses without one.
    const env = {
        ...process.env,
        GIT_INDEX_FILE: join(directory, 'index'),
        GIT_AUTHOR_NAME: 'front key probe',
        GIT_AUTHOR_EMAIL: 'probe@invalid',
        GIT_COMMITTER_NAME: 'front key probe',
        GIT_COMMITTER_EMAIL: 'probe@invalid',
    };
    function git(args, input) {
        return execFileSync('git', args, { cwd: root, env, encoding: 'utf8', input }).trim();
    }
    const head = git(['rev-parse', 'HEAD']);
    const key = frontSourceKey(head);
    const blob = git(['hash-object', '-w', '--stdin'], 'front source key probe\n');
    // A file added in each crate, and each workspace manifest replaced.
    const probes = [...crates.map((crate) => `${crate}/front-key-probe`), ...manifests];
    for (const path of probes) {
        git(['read-tree', head]);
        git(['update-index', '--add', '--cacheinfo', `100644,${blob},${path}`]);
        const tree = git(['write-tree']);
        const commit = git(['commit-tree', tree, '-p', head, '-m', 'probe']);
        assert.notEqual(frontSourceKey(commit), key, `the front source key ignores ${path}`);
    }
});

test('the kept license texts are exactly those PROVENANCE.json lists, with their digests, of locked crates', (context) => {
    const kept = join(root, 'native-cli', 'qualification', 'licenses');
    const locked = lockedComponents(join(root, 'native-cli'));
    assert.deepEqual(keptLicenseProblems(kept, locked), []);

    const copy = mkdtempSync(join(tmpdir(), 'erden-kept-licenses-'));
    context.after(() => rmSync(copy, { recursive: true, force: true }));
    function fresh() {
        rmSync(copy, { recursive: true, force: true });
        cpSync(kept, copy, { recursive: true });
        return JSON.parse(readFileSync(join(copy, 'PROVENANCE.json'), 'utf8'));
    }
    const [component] = Object.keys(fresh());
    const [file] = readdirSync(join(copy, component));

    rmSync(join(copy, component, file));
    assert.deepEqual(keptLicenseProblems(copy, locked), [
        `licenses/PROVENANCE.json lists ${component}/${file}, which is missing`,
    ]);

    fresh();
    writeFileSync(join(copy, component, 'NOTICE'), 'extra\n');
    assert.deepEqual(keptLicenseProblems(copy, locked), [
        `licenses/${component}/NOTICE is not listed in licenses/PROVENANCE.json`,
    ]);

    fresh();
    writeFileSync(join(copy, component, file), 'changed\n');
    assert.deepEqual(keptLicenseProblems(copy, locked), [
        `licenses/${component}/${file} does not have its recorded SHA-256`,
    ]);

    fresh();
    cpSync(join(copy, component), join(copy, 'unlisted@1.0.0'), { recursive: true });
    assert.deepEqual(keptLicenseProblems(copy, locked), [
        'licenses/unlisted@1.0.0/ has no component in licenses/PROVENANCE.json',
    ]);

    fresh();
    const withoutComponent = new Set([...locked].filter((name) => name !== component));
    assert.deepEqual(keptLicenseProblems(copy, withoutComponent), [
        `licenses/PROVENANCE.json names ${component}, which native-cli/Cargo.lock no longer locks`,
    ]);
});

test('Rust comments are read without string, raw string or character literals', () => {
    const source = [
        'let a = "// n3 in a string"; // first',
        'let b = r#"/* rdf-canonize "# in raw"#; let c = \'"\'; let d = \'\\\'\'; let e: &\'static str = "x";',
        '/* outer /* nested */ still */ fn f() {}',
        '/// doc n3',
    ].join('\n');
    assert.deepEqual(rustComments(source), [
        { line: 1, text: '// first' },
        { line: 3, text: '/* outer /* nested */ still */' },
        { line: 4, text: '/// doc n3' },
    ]);
});

test('an upstream name matches unless a name character touches it, in every comment form, and every earlier match still matches', () => {
    // The matcher before npm-name boundaries (d5dfc28): word characters only, over the raw comment text.
    function oldWholeWord(name) {
        return new RegExp(`(?<![A-Za-z0-9_])${name.replaceAll(/[.*+?^${}()|[\]\\]/gu, '\\$&')}(?![A-Za-z0-9_])`, 'u');
    }
    const wrappers = [
        (body) => `// ${body}`,
        (body) => `//${body}`,
        (body) => `/// ${body}`,
        (body) => `//! ${body}`,
        (body) => `////${body}`,
        (body) => `//// ${body}`,
        (body) => `/* ${body} */`,
        (body) => `/*${body}*/`,
        (body) => `/**\n * ${body}\n */`,
        (body) => `// \`${body}\``,
        (body) => `// "${body}"`,
        (body) => `// '${body}'`,
        (body) => `// (${body})`,
        (body) => `// as ${body}'s lexer does`,
    ];
    const rows = [];
    for (const name of ['n3', 'yaml', 'rdf-canonize', '@iarna/toml']) {
        for (const form of [
            name,
            `${name}@1.2.3`,
            `${name}@latest`,
            `${name}@beta`,
            `${name}/lib/x.js`,
            `lib/${name}`,
        ]) {
            for (const period of ['', '.']) {
                for (const wrap of wrappers) {
                    rows.push({ name, comment: wrap(`${form}${period}`), found: true });
                }
            }
        }
    }
    // Other names that contain the name, which the entry must not claim.
    for (const [name, text] of [
        ['yaml', 'js-yaml'],
        ['yaml', 'js-yaml.'],
        ['yaml', 'yaml-language'],
        ['yaml', 'pnpm-lock.yaml'],
        ['toml', '@iarna/toml'],
        ['toml', '@iarna/toml@2.2.5'],
        ['toml', 'toml-edit'],
        ['@iarna/toml', '@iarna/toml-x'],
        ['n3', 'n3x'],
        ['n3', 'n3-<n>'],
        // Unicode look-alikes are not the ASCII letters: fullwidth N, long s for s, dotless i for i.
        ['n3', '\uff2e3'],
        ['n3', '\uff4e3'],
        ['semver', '\u017femver'],
        ['rdf-canonize', 'rdf-canon\u0131ze'],
        ['semver', 'node-semver'],
    ]) {
        for (const wrap of wrappers) {
            rows.push({ name, comment: wrap(text), found: false });
        }
    }
    // Capitalized prose, a `.` that always ends a name, and aliases.
    for (const [name, text] of [
        ['n3', 'N3.js'],
        ['n3', "N3.js's"],
        ['N3.js', 'N3.js'],
        ['N3.js', "N3.js's"],
        ['n3', 'n3.js'],
        ['yaml', 'YAML'],
        ['yaml', 'yaml.v3'],
        ['yaml', 'yaml.parse'],
        ['semver', 'Semver'],
        ['node-semver', 'node-semver'],
        ['node-semver', 'Node-Semver'],
        // Non-ASCII neighbors are boundaries, even ones that fold to ASCII letters under Unicode case folding: the
        // Kelvin sign, long s, the Turkish dotted and dotless i, and fullwidth letters.
        ['n3', '\u212an3'],
        ['n3', 'n3\u017f'],
        ['n3', '\u0130n3'],
        ['n3', 'n3\u0131'],
        ['n3', '\uff2en3'],
        ['n3', 'n3\uff4e'],
        ['semver', '\u212aSemver\u017f'],
    ]) {
        for (const wrap of wrappers) {
            rows.push({ name, comment: wrap(text), found: true });
        }
    }
    for (const { name, comment, found } of rows) {
        const comments = rustComments(comment);
        assert.equal(comments.length, 1, comment);
        const matched = mentionsName(comments[0].text, name);
        assert.equal(matched, found, `${name} in ${JSON.stringify(comment)}`);
        // Every comment the earlier matcher found is still found, unless the table lists it as another name.
        if (oldWholeWord(name).test(comment) && !matched) {
            assert.equal(found, false, `${name} in ${JSON.stringify(comment)} matched before`);
        }
    }
});

test('an upstream name matches exactly where the boundary rule says, for random contexts around every entry name', () => {
    // The rule as plain character checks, case ignored: no name character (A-Z, a-z, 0-9, `.`, `_`, `-`) right before an
    // occurrence and none but `.` right after it; an unscoped name right after `@<scope>/` belongs to the scoped package.
    function nameCharacter(character) {
        const code = character.charCodeAt(0);
        return (
            (code >= 65 && code <= 90) ||
            (code >= 97 && code <= 122) ||
            (code >= 48 && code <= 57) ||
            character === '.' ||
            character === '_' ||
            character === '-'
        );
    }
    // ASCII A-Z lowered one UTF-16 unit at a time; nothing else changes, so indexes stay those of `text`.
    function fold(text) {
        let folded = '';
        for (let index = 0; index < text.length; index += 1) {
            const code = text.charCodeAt(index);
            folded += code >= 65 && code <= 90 ? String.fromCharCode(code + 32) : text[index];
        }
        return folded;
    }
    function oracle(text, name) {
        const lowerText = fold(text);
        const lowerName = fold(name);
        for (let start = lowerText.indexOf(lowerName); start !== -1; start = lowerText.indexOf(lowerName, start + 1)) {
            if (start > 0 && nameCharacter(text[start - 1])) {
                continue;
            }
            if (!name.startsWith('@') && start > 0 && text[start - 1] === '/') {
                let scope = start - 2;
                while (scope >= 0 && nameCharacter(text[scope])) {
                    scope -= 1;
                }
                if (scope < start - 2 && scope >= 0 && text[scope] === '@') {
                    continue;
                }
            }
            const end = start + name.length;
            if (end < text.length && nameCharacter(text[end]) && text[end] !== '.') {
                continue;
            }
            return true;
        }
        return false;
    }
    // A seeded generator (mulberry32), so a failure reproduces.
    let seed = 0x5eed;
    function random() {
        seed = (seed + 0x6d2b79f5) | 0;
        let value = Math.imul(seed ^ (seed >>> 15), 1 | seed);
        value = (value + Math.imul(value ^ (value >>> 7), 61 | value)) ^ value;
        return ((value ^ (value >>> 14)) >>> 0) / 4294967296;
    }
    const printable = Array.from({ length: 95 }, (_, index) => String.fromCharCode(32 + index));
    const unicode = [
        'é',
        'ß',
        'λ',
        '\u212a',
        '\u017f',
        '\u0131',
        '\u0130',
        '\uff2e',
        '\uff4e',
        '\uff13',
        '—',
        '“',
        '”',
        ' ',
        '​',
        '中',
        '🦀',
        '\n',
        '\t',
    ];
    // Characters near the boundary, drawn more often so `@scope/`, dots and touching name characters come up.
    const pointed = ['@', '/', '.', '-', '_', 'a', 'Z', '0', ' ', '`', '*', '!'];
    function context(length, names) {
        let text = '';
        for (let index = 0; index < length; index += 1) {
            const draw = random();
            if (draw < 0.05) {
                text += names[Math.floor(random() * names.length)];
            } else if (draw < 0.45) {
                text += pointed[Math.floor(random() * pointed.length)];
            } else if (draw < 0.9) {
                text += printable[Math.floor(random() * printable.length)];
            } else {
                text += unicode[Math.floor(random() * unicode.length)];
            }
        }
        return text;
    }
    const entries = Object.entries(readPorted(root).entries);
    const names = [
        ...new Set([
            ...entries.flatMap(([key, entry]) => [key.slice(0, key.lastIndexOf('@')), ...(entry.aliases ?? [])]),
            'yaml',
            'toml',
            '@iarna/toml',
        ]),
    ];
    assert.ok(
        ['n3', 'N3.js', 'rdf-canonize', 'semver', 'node-semver'].every((name) => names.includes(name)),
        names.join(),
    );
    // The name as written in prose: each letter upper- or lowercase at random.
    function cased(name) {
        return [...name]
            .map((character) => (random() < 0.5 ? character.toUpperCase() : character.toLowerCase()))
            .join('');
    }
    const seen = { found: 0, missed: 0 };
    for (const name of names) {
        for (let round = 0; round < 5000; round += 1) {
            const text = `${context(Math.floor(random() * 6), names)}${cased(name)}${context(Math.floor(random() * 6), names)}`;
            const expected = oracle(text, name);
            seen[expected ? 'found' : 'missed'] += 1;
            assert.equal(mentionsName(text, name), expected, `${name} in ${JSON.stringify(text)}`);
        }
    }
    // Both outcomes come up often, so the comparison covers each side of the rule.
    assert.ok(seen.found > 1000 && seen.missed > 1000, JSON.stringify(seen));
});

test('every Rust file with third-party code is in PORTED.json, with its license kept, pinned and allowed', (context) => {
    assert.deepEqual(portedProblems(root), []);
    const copy = mkdtempSync(join(tmpdir(), 'erden-ported-'));
    context.after(() => rmSync(copy, { recursive: true, force: true }));
    const portedJson = join(copy, 'native-cli', 'qualification', 'ported', 'PORTED.json');
    function fresh() {
        rmSync(copy, { recursive: true, force: true });
        for (const crate of readdirSync(root).filter((name) => name.startsWith('native-'))) {
            if (existsSync(join(root, crate, 'src'))) {
                cpSync(join(root, crate, 'src'), join(copy, crate, 'src'), { recursive: true });
            }
            if (existsSync(join(root, crate, 'Cargo.toml'))) {
                cpSync(join(root, crate, 'Cargo.toml'), join(copy, crate, 'Cargo.toml'));
            }
        }
        cpSync(
            join(root, 'native-cli', 'qualification', 'ported'),
            join(copy, 'native-cli', 'qualification', 'ported'),
            { recursive: true },
        );
        cpSync(join(root, 'pnpm-lock.yaml'), join(copy, 'pnpm-lock.yaml'));
        cpSync(
            join(root, 'native-cli', 'qualification', 'license-policy.json'),
            join(copy, 'native-cli', 'qualification', 'license-policy.json'),
        );
        return JSON.parse(readFileSync(portedJson, 'utf8'));
    }
    function edit(change) {
        const ported = fresh();
        change(ported);
        writeFileSync(portedJson, `${JSON.stringify(ported, null, 4)}\n`);
    }
    fresh();
    assert.deepEqual(portedProblems(copy, { sourceRoot: root }), []);

    // An unlisted file that names a listed upstream in a comment, but not in a string.
    writeFileSync(
        join(copy, 'native-gate', 'src', 'extra.rs'),
        '// Follows n3\'s lexer.\nconst A: &str = "rdf-canonize";\n',
    );
    assert.deepEqual(portedProblems(copy, { sourceRoot: root }), [
        'native-gate/src/extra.rs:1 names n3, but n3@2.1.1 does not list native-gate/src/extra.rs',
    ]);
    for (const comment of [
        '// Follows n3@2.1.1.',
        '//n3 lexer behavior.',
        '/*n3/src*/',
        '/// `n3`.',
        '////n3 lexer',
        '// Uses n3@latest.',
        "// Follows N3.js's lexer.",
        '// As N3 reads it.',
    ]) {
        writeFileSync(join(copy, 'native-gate', 'src', 'extra.rs'), `${comment}\n`);
        assert.deepEqual(
            portedProblems(copy, { sourceRoot: root }),
            ['native-gate/src/extra.rs:1 names n3, but n3@2.1.1 does not list native-gate/src/extra.rs'],
            comment,
        );
    }
    // An alias counts like the package name: node-semver names semver@7.8.5, though `semver` alone does not match it.
    writeFileSync(join(copy, 'native-gate', 'src', 'extra.rs'), "// Follows node-semver's compare.\n");
    assert.deepEqual(portedProblems(copy, { sourceRoot: root }), [
        'native-gate/src/extra.rs:1 names node-semver, but semver@7.8.5 does not list native-gate/src/extra.rs',
    ]);

    // Port wording for a source no entry names. Only an `@erden/` package or a path that exists in this repository is
    // Erden's own: a third-party module path (js-yaml/lib/loader.js) or a missing Erden-looking path is not. Denials
    // pass.
    fresh();
    writeFileSync(
        join(copy, 'native-gate', 'src', 'extra.rs'),
        [
            "//! Ported from js-yaml's loader.",
            '//! Ported from js-yaml/lib/loader.js.',
            '//! Translated from `lib/loader.js` of the js-yaml package.',
            '//! Ported from packages/project/src/no-such-file.ts.',
            '//! Ported from packages/project/src/project-dependency-state/operation.ts, not ported from V8.',
            '//! A port of `@erden/package-format` (packages/package-format).',
            '//! Ported from `packages/package-format/src/ignore.ts`: the rules.',
        ].join('\n'),
    );
    assert.deepEqual(portedProblems(copy, { sourceRoot: root }), [
        "native-gate/src/extra.rs:2 cites js-yaml/lib/loader.js, which is not Erden's, but no ported/PORTED.json entry lists native-gate/src/extra.rs and mentions does not explain it",
        `native-gate/src/extra.rs:1 says code came from "js-yaml's loader.", which no ported/PORTED.json entry names`,
        'native-gate/src/extra.rs:2 says code came from "js-yaml/lib/loader.js.", which no ported/PORTED.json entry names',
        'native-gate/src/extra.rs:3 says code came from "`lib/loader.js` of the js-yaml package.", which no ported/PORTED.json entry names',
        'native-gate/src/extra.rs:4 says code came from "packages/project/src/no-such-file.ts.", which no ported/PORTED.json entry names',
    ]);

    // A file that cites an upstream source file by path is inventoried, whatever its wording: no port wording, entry
    // name or exact version is needed (native-store/src/node_path.rs once cited lib/path.js of Node.js in prose
    // alone). Each form is found alone, in a file with no other citation: relative, `./`, `../`, absolute, a URL, and
    // with a fragment or a line.
    const extra = join(copy, 'native-gate', 'src', 'extra.rs');
    function unlisted(cited) {
        return `native-gate/src/extra.rs:1 cites ${cited}, which is not Erden's, but no ported/PORTED.json entry lists native-gate/src/extra.rs and mentions does not explain it`;
    }
    for (const [comment, cited] of [
        ['//! Follows deps/uv/src/uv-common.c.', 'deps/uv/src/uv-common.c'],
        ['//! Follows ./deps/uv/src/uv-common.c.', './deps/uv/src/uv-common.c'],
        ['//! Follows ../deps/uv/src/uv-common.c.', '../deps/uv/src/uv-common.c'],
        ['//! Follows /deps/uv/src/uv-common.c.', '/deps/uv/src/uv-common.c'],
        ['//! Follows https://example.com/upstream/src/uv-common.c.', 'https://example.com/upstream/src/uv-common.c'],
        ['//! Follows (`deps/uv/src/uv-common.c#L10`).', 'deps/uv/src/uv-common.c'],
        ["//! As deps/uv/src/uv-common.c:120's table.", 'deps/uv/src/uv-common.c'],
        ['//! Follows [deps/uv/src/uv-common.c](https://example.com).', 'deps/uv/src/uv-common.c'],
        [
            '//! Follows [the table](https://example.com/upstream/src/uv-common.c).',
            'https://example.com/upstream/src/uv-common.c',
        ],
        ['//! Follows <https://example.com/upstream/src/uv-common.c>.', 'https://example.com/upstream/src/uv-common.c'],
        ['//! Follows "deps/uv/src/uv-common.c".', 'deps/uv/src/uv-common.c'],
    ]) {
        fresh();
        writeFileSync(extra, `${comment}\n`);
        assert.deepEqual(portedProblems(copy, { sourceRoot: root }), [unlisted(cited)], comment);
    }
    // Erden's own paths pass, each alone: a path of the repository, also after `./`, `../` or `/`; a path relative to a
    // package or crate root; build output in a directory of the repository; a URL of Erden's repository. A word
    // without a `/` is no citation: product names end like files (`Node.js`).
    for (const comment of [
        '//! Follows packages/project/src/store/operation.ts.',
        '//! Follows ./packages/project/src/store/operation.ts.',
        '//! Follows ../packages/project/src/store/operation.ts.',
        '//! Follows /packages/project/src/store/operation.ts.',
        '//! Follows store/operation.ts.',
        '//! Follows [operation](packages/project/src/store/operation.ts).',
        '//! Follows [packages/project/src/store/operation.ts](https://github.com/erden-sh/erden).',
        "//! Follows 'packages/project/src/store/operation.ts'.",
        '//! As apps/cli/dist/bin.js runs it.',
        '//! Follows https://github.com/erden-sh/erden/blob/main/packages/project/src/store/operation.ts.',
        '//! As Node.js does.',
    ]) {
        fresh();
        writeFileSync(extra, `${comment}\n`);
        assert.deepEqual(portedProblems(copy, { sourceRoot: root }), [], comment);
    }
    assert.deepEqual(citedSourcePaths('See (`./lib/path.js#L3`), https://example.com/a/b.c?raw and Node.js.'), [
        './lib/path.js',
        'https://example.com/a/b.c',
    ]);
    assert.deepEqual(citedSourcePaths('See [lib/path.js](https://example.com/x/y.js), [a](b/c.ts) and <d/e.c>.'), [
        'lib/path.js',
        'https://example.com/x/y.js',
        'b/c.ts',
        'd/e.c',
    ]);
    // Listed in an entry, or explained by `mentions`, the file passes; node_path.rs, unlisted and without the aliases
    // that name its upstream, still fails by its citation; js_string.rs, though listed, fails by its port wording, whose
    // source only the alias named.
    edit((ported) => {
        ported.entries['nodejs@26.13.1'].references['native-gate/src/extra.rs'] = 'a test';
    });
    writeFileSync(extra, '//! Follows deps/uv/src/uv-common.c.\n');
    assert.deepEqual(portedProblems(copy, { sourceRoot: root }), []);
    edit((ported) => {
        ported.mentions.libuv = { 'native-gate/src/extra.rs': 'a test' };
    });
    writeFileSync(extra, '//! Follows deps/uv/src/uv-common.c.\n');
    assert.deepEqual(portedProblems(copy, { sourceRoot: root }), []);
    edit((ported) => {
        ported.entries['nodejs@26.13.1'].aliases = [];
        ported.entries['nodejs@26.13.1'].files = [
            'native-query/src/js_string.rs',
            'native-store/src/store/system_errors.rs',
        ];
    });
    assert.deepEqual(portedProblems(copy, { sourceRoot: root }), [
        'native-query/src/js_string.rs:53 says code came from "lib/path.js of", which no ported/PORTED.json entry names',
        "native-store/src/node_path.rs:1 cites lib/path.js, which is not Erden's, but no ported/PORTED.json entry lists native-store/src/node_path.rs and mentions does not explain it",
    ]);

    // A third-party npm package at an exact version, unless `mentions` explains the file.
    fresh();
    writeFileSync(join(copy, 'native-gate', 'src', 'extra.rs'), '// As typescript 7.0.2 reads it.\n');
    assert.deepEqual(portedProblems(copy, { sourceRoot: root }), [
        'native-gate/src/extra.rs:1 names typescript at an exact version, which no ported/PORTED.json entry names',
    ]);
    edit((ported) => {
        ported.mentions.typescript = { 'native-gate/src/extra.rs': 'a test' };
    });
    writeFileSync(join(copy, 'native-gate', 'src', 'extra.rs'), '// As typescript 7.0.2 reads it.\n');
    assert.deepEqual(portedProblems(copy, { sourceRoot: root }), []);

    // A scoped npm entry keeps its texts one level down, in ported/@scope/name@version/; an unlisted directory there
    // is still found.
    edit((ported) => {
        ported.entries['@example/parser@1.0.0'] = {
            ...structuredClone(ported.entries['semver@7.8.5']),
            project: '@example/parser',
            aliases: [],
            files: ['native-gate/src/extra.rs'],
            references: {},
        };
    });
    const scoped = join(copy, 'native-cli', 'qualification', 'ported', '@example');
    cpSync(join(copy, 'native-cli', 'qualification', 'ported', 'semver@7.8.5'), join(scoped, 'parser@1.0.0'), {
        recursive: true,
    });
    writeFileSync(join(copy, 'native-gate', 'src', 'extra.rs'), '//! A port of @example/parser.\n');
    assert.deepEqual(portedProblems(copy, { sourceRoot: root }), []);
    cpSync(join(scoped, 'parser@1.0.0'), join(scoped, 'other@1.0.0'), { recursive: true });
    assert.deepEqual(portedProblems(copy, { sourceRoot: root }), [
        'ported/@example/other@1.0.0 is not an entry of ported/PORTED.json',
    ]);

    // Aliases, when given, are names.
    edit((ported) => {
        ported.entries['n3@2.1.1'].aliases = ['N3.js', ' '];
    });
    assert.deepEqual(portedProblems(copy, { sourceRoot: root }), ['n3@2.1.1: aliases is not a list of names']);

    // A listed file that is gone.
    fresh();
    rmSync(join(copy, 'native-package-format', 'src', 'semver.rs'));
    assert.deepEqual(portedProblems(copy, { sourceRoot: root }), [
        'semver@7.8.5: native-package-format/src/semver.rs is missing',
    ]);

    // A license text that is altered, missing or not listed.
    fresh();
    writeFileSync(join(copy, 'native-cli', 'qualification', 'ported', 'n3@2.1.1', 'LICENSE.md'), 'changed\n');
    assert.deepEqual(portedProblems(copy, { sourceRoot: root }), [
        'n3@2.1.1: ported/n3@2.1.1/LICENSE.md does not have its recorded SHA-256',
    ]);
    fresh();
    rmSync(join(copy, 'native-cli', 'qualification', 'ported', 'rdf-canonize@5.0.0', 'LICENSE'));
    writeFileSync(join(copy, 'native-cli', 'qualification', 'ported', 'rdf-canonize@5.0.0', 'COPYING'), 'x\n');
    assert.deepEqual(portedProblems(copy, { sourceRoot: root }), [
        'rdf-canonize@5.0.0: ported/rdf-canonize@5.0.0/LICENSE is missing',
        'rdf-canonize@5.0.0: ported/rdf-canonize@5.0.0/COPYING is not listed',
    ]);

    // Licenses ported code may not take, and an entry not pinned to a commit. Ported code is incorporated, so only a
    // permissive license may be selected; a banned license is refused in any position, an unselected alternative
    // included; an unknown identifier, a LicenseRef and a WITH exception are refused; weak copyleft is allowed only as
    // an alternative that is not selected.
    for (const license of [
        'GPL-3.0-only',
        'SSPL-1.0',
        'CC-BY-4.0',
        'LGPL-2.1-or-later',
        'LicenseRef-Mine',
        'MIT OR GPL-3.0-only',
        'MIT OR EPL-2.0',
        'MIT OR BUSL-1.1',
        'MIT OR CC-BY-NC-4.0',
        'MIT OR LicenseRef-Mine',
        'MulanPSL-2.0 OR MIT',
        'Apache-2.0 WITH LLVM-exception',
        'MIT AND MPL-2.0',
        'MIT OR MPL-999.0',
        'MIT OR LGPL-made-up',
        'MIT OR CDDL-not-a-license',
        'MIT OR CC-BY-SA-999.0',
    ]) {
        edit((ported) => {
            ported.entries['n3@2.1.1'].license = license;
        });
        const problems = portedProblems(copy, { sourceRoot: root });
        assert.equal(problems.length, 1, `${license}: ${problems.join('; ')}`);
        assert.ok(problems[0].startsWith(`n3@2.1.1: the license policy refuses ${license} (`), problems[0]);
    }
    for (const license of [
        'MIT',
        'BSD-3-Clause',
        'ISC',
        'MIT OR LGPL-2.1-or-later',
        'MIT OR MPL-2.0',
        'MIT OR CC-BY-4.0',
        'MIT OR CC-BY-SA-4.0',
        'Unlicense',
        'BSL-1.0',
    ]) {
        edit((ported) => {
            ported.entries['n3@2.1.1'].license = license;
        });
        assert.deepEqual(portedProblems(copy, { sourceRoot: root }), [], license);
    }
    // Ported code is incorporated, so only a permissive license may be selected for it, even where the crates' policy
    // admits more: a copyleft license the policy allowed for crates (as a copyleft exception would) stays refused.
    const policyPath = join(copy, 'native-cli', 'qualification', 'license-policy.json');
    const policy = JSON.parse(readFileSync(policyPath, 'utf8'));
    for (const license of ['MPL-2.0', 'LGPL-2.1-or-later', 'CC-BY-4.0']) {
        edit((ported) => {
            ported.entries['n3@2.1.1'].license = license;
        });
        writeFileSync(
            policyPath,
            `${JSON.stringify(
                {
                    ...policy,
                    allowedIdentifiers: [...policy.allowedIdentifiers, license],
                    alternativeOnlyIdentifiers: policy.alternativeOnlyIdentifiers.filter((id) => id !== license),
                    selections: { ...policy.selections, [license]: [license] },
                },
                null,
                4,
            )}\n`,
        );
        const problems = portedProblems(copy, { sourceRoot: root });
        assert.equal(problems.length, 1, `${license}: ${problems.join('; ')}`);
        assert.ok(problems[0].startsWith(`n3@2.1.1: the license policy refuses ${license} (`), problems[0]);
        assert.match(problems[0], /ported code takes only a permissive license|not a classified license/u);
    }
    edit((ported) => {
        ported.entries['semver@7.8.5'].commit = 'v7.8.5';
    });
    assert.deepEqual(portedProblems(copy, { sourceRoot: root }), [
        'semver@7.8.5: no full upstream commit',
        "semver@7.8.5: the URL of LICENSE is not at the entry's commit",
    ]);

    // Ported code outside the native-* crates, whose notices no front carries.
    edit((ported) => {
        ported.entries['rdf-canonize@5.0.0'].files.push('turtle.rs');
    });
    cpSync(join(root, 'native-gate', 'src', 'turtle.rs'), join(copy, 'turtle.rs'));
    assert.deepEqual(portedProblems(copy, { sourceRoot: root }), [
        'rdf-canonize@5.0.0: turtle.rs is outside the native-* crates, whose notices the fronts carry',
    ]);

    // An entry that no longer lists a file with its code.
    edit((ported) => {
        ported.entries['rdf-canonize@5.0.0'].files = [];
    });
    assert.deepEqual(portedProblems(copy, { sourceRoot: root }), [
        'rdf-canonize@5.0.0: no files',
        'native-gate/src/turtle.rs:4 names rdf-canonize, but rdf-canonize@5.0.0 does not list native-gate/src/turtle.rs',
    ]);
});

test('each front notice set carries every ported entry of the crates it links, as the archive copies it', (context) => {
    const qualification = join(root, 'native-cli', 'qualification');
    const index = JSON.parse(readFileSync(join(qualification, 'front-notices.json'), 'utf8'));
    assert.equal(
        index.portedSha256,
        portedDigest(root),
        'ported/PORTED.json changed: run node native-cli/qualification/generate-notices.mjs',
    );
    // Erden's own crates each set links, as generate-notices.mjs read them from `cargo metadata --filter-platform`. Any
    // change to an own crate's Cargo.toml (a new path dependency, a target cfg) or to Cargo.lock needs a regeneration,
    // which reads them again, so a crate newly linked into a front cannot go without its PORTED.json notices.
    assert.deepEqual(
        index.cargoManifests,
        manifestDigests(Object.keys(index.cargoManifests), root),
        'A Cargo.toml of an own crate changed: run node native-cli/qualification/generate-notices.mjs',
    );
    assert.ok(Object.hasOwn(index.cargoManifests, 'native-cli/Cargo.toml'));
    assert.deepEqual(Object.keys(index.ported).sort(), Object.keys(index.linkedCrates).sort());
    for (const [set, crates] of Object.entries(index.linkedCrates)) {
        const entries = portedEntriesFor(Object.keys(crates), root);
        assert.deepEqual(
            index.ported[set],
            Object.fromEntries(entries.map(({ key, entry }) => [key, entry.license])),
            set,
        );
        assert.deepEqual(
            portedNoticeProblems(
                join(qualification, set),
                entries.map(({ key }) => key),
                root,
            ),
            [],
            set,
        );
    }

    // Every release archive with a front (bin/erden) carries its set's notices (release/build-cli-archive.mjs copies
    // the set to THIRD-PARTY-NOTICES/erden-front/; the npm platform packages are the archives). Only linux-x64's front
    // links the native gate (native-cli/Cargo.toml: linux, x86_64, glibc), so only it carries n3 and rdf-canonize.
    const shipsGate = Object.keys(RELEASE_PLATFORMS)
        .filter((platform) => shipsFront(platform))
        .filter((platform) => Object.hasOwn(index.linkedCrates[noticeSetOf(frontTargetOf(platform))], 'erden-gate'));
    assert.deepEqual(shipsGate, ['linux-x64']);
    // The gate set links erden-query (native query) beside erden-gate, so n3's entry reaches it through both crates'
    // ports.
    const gateSet = noticeSetOf(frontTargetOf('linux-x64'));
    assert.ok(Object.hasOwn(index.linkedCrates[gateSet], 'erden-query'), gateSet);
    const n3 = portedEntriesFor(Object.keys(index.linkedCrates[gateSet]), root).find(({ key }) => key === 'n3@2.1.1');
    assert.ok(
        n3.files.some((file) => file.startsWith('native-gate/')),
        JSON.stringify(n3.files),
    );
    assert.ok(
        n3.files.some((file) => file.startsWith('native-query/')),
        JSON.stringify(n3.files),
    );
    for (const platform of Object.keys(RELEASE_PLATFORMS).filter((name) => shipsFront(name))) {
        const set = noticeSetOf(frontTargetOf(platform));
        const keys = portedEntriesFor(Object.keys(index.linkedCrates[set]), root).map(({ key }) => key);
        assert.deepEqual(portedNoticeProblems(join(qualification, set), keys, root), [], platform);
    }
    assert.equal(index.ported.gate['n3@2.1.1'], 'MIT');
    assert.equal(index.ported.gate['rdf-canonize@5.0.0'], 'BSD-3-Clause');
    // Both fronts link erden-store and erden-package-format, so both carry the code they port.
    for (const set of ['gate', 'launcher']) {
        for (const crate of ['erden-package-format', 'erden-store']) {
            assert.ok(Object.hasOwn(index.linkedCrates[set], crate), `${set} ${crate}`);
        }
        assert.equal(index.ported[set]['semver@7.8.5'], 'ISC', set);
        assert.equal(index.ported[set]['@iarna/toml@2.2.5'], 'ISC', set);
        assert.equal(index.ported[set]['jsonc-parser@3.3.1'], 'MIT', set);
        assert.equal(index.ported[set]['yaml@2.9.1'], 'ISC', set);
    }

    // Were a front to link another crate with ported code (the launcher the native gate), its committed notices would
    // lack those entries, and this test fails.
    for (const [set, crate, missing] of [['launcher', 'erden-gate', ['n3@2.1.1', 'rdf-canonize@5.0.0']]]) {
        const keys = portedEntriesFor([...Object.keys(index.linkedCrates[set]), crate], root).map(({ key }) => key);
        assert.deepEqual(
            portedNoticeProblems(join(qualification, set), keys, root).filter((problem) =>
                problem.startsWith('THIRD-PARTY-NOTICES.md has no notice'),
            ),
            missing.map((key) => `THIRD-PARTY-NOTICES.md has no notice of ported ${key}`),
            `${set} + ${crate}`,
        );
    }

    const copy = mkdtempSync(join(tmpdir(), 'erden-ported-notices-'));
    context.after(() => rmSync(copy, { recursive: true, force: true }));
    cpSync(join(qualification, 'gate'), copy, { recursive: true });
    const sha = JSON.parse(readFileSync(join(qualification, 'ported', 'PORTED.json'), 'utf8')).entries[
        'rdf-canonize@5.0.0'
    ].licenseFiles.LICENSE.sha256;
    rmSync(join(copy, 'licenses', `${sha}.txt`));
    const notices = join(copy, 'THIRD-PARTY-NOTICES.md');
    writeFileSync(notices, readFileSync(notices, 'utf8').replace('- N3.js 2.1.1 (', '- N3.js 2.1.0 ('));
    assert.deepEqual(portedNoticeProblems(copy, Object.keys(index.ported.gate), root), [
        'THIRD-PARTY-NOTICES.md has no notice of ported n3@2.1.1',
        `licenses/${sha}.txt (rdf-canonize@5.0.0 LICENSE) is missing or altered`,
    ]);
});

test('an archive build takes a front only with its record, of its target, version and sources', (context) => {
    const directory = mkdtempSync(join(tmpdir(), 'erden-front-test-'));
    context.after(() => rmSync(directory, { recursive: true, force: true }));
    const commit = execFileSync('git', ['rev-parse', 'HEAD'], { cwd: root, encoding: 'utf8' }).trim();
    const binary = join(directory, 'erden');
    writeFileSync(binary, 'front\n');
    const record = {
        schema: FRONT_RECORD_SCHEMA,
        version: '1.0.0',
        target: 'x86_64-unknown-linux-gnu',
        sourceKey: frontSourceKey(commit),
        sourceDateEpoch: Number(FRONT_SOURCE_DATE_EPOCH),
        toolchain: RUST_TOOLCHAIN,
        builderImage: planFrontBuild('x86_64-unknown-linux-gnu', { platform: 'linux', arch: 'x64' }).image,
        rustflags: frontRustflagsRecord('x86_64-unknown-linux-gnu'),
        bytes: 6,
        sha256: sha256(Buffer.from('front\n')),
    };
    let records = 0;
    function values(value) {
        records += 1;
        const path = join(directory, `record-${String(records)}.json`);
        writeFileSync(path, JSON.stringify(value));
        return { front: binary, 'front-record': path };
    }
    assert.equal(checkedFront(values(record), 'linux-x64', '1.0.0', commit).record.sha256, record.sha256);
    assert.equal(checkedFront({}, 'win32-x64', '1.0.0', commit), undefined);
    assert.throws(() => checkedFront(values(record), 'win32-x64', '1.0.0', commit), /ships no native front/u);
    assert.throws(() => checkedFront({}, 'linux-x64', '1.0.0', commit), /--front and --front-record are required/u);
    assert.throws(() => checkedFront(values(record), 'linux-arm64', '1.0.0', commit), /not a front build record/u);
    assert.throws(() => checkedFront(values(record), 'linux-x64', '1.0.1', commit), /not a front build record/u);
    assert.throws(
        () => checkedFront(values({ ...record, sourceKey: 'sha256:0' }), 'linux-x64', '1.0.0', commit),
        /other sources/u,
    );
    assert.throws(() => checkedFront(values({ ...record, bytes: 7 }), 'linux-x64', '1.0.0', commit));
    // A front built with another image, toolchain or epoch than this checkout defines is refused, whatever its sources.
    for (const other of [
        { builderImage: `rust@sha256:${'0'.repeat(64)}` },
        { toolchain: { ...RUST_TOOLCHAIN, rustc: '1.97.0' } },
        { sourceDateEpoch: 1 },
        { rustflags: '' },
    ]) {
        assert.throws(
            () => checkedFront(values({ ...record, ...other }), 'linux-x64', '1.0.0', commit),
            /another image, toolchain, flags or epoch/u,
            JSON.stringify(other),
        );
    }
    assert.equal(builtAsDefined(record, 'x86_64-unknown-linux-gnu'), true);
    assert.equal(builtAsDefined(record, 'x86_64-unknown-linux-musl'), false);
    // The source key names the build definition's scripts, not only the exported sources.
    assert.deepEqual(FRONT_BUILD_DEFINITION_PATHS, [
        'release/build-front.mjs',
        'reasoner/qualification/verify-binary-reproducible.mjs',
        'shacl/qualification/verify-binary-reproducible.mjs',
    ]);
});

function buildRecord(platform, front) {
    const digest = '1';
    return {
        schema: 'erden.cli-archive-build/v1',
        platform,
        version: '1.0.0',
        sourceCommit: 'a'.repeat(40),
        sourceDateEpoch: 1_700_000_000,
        node: { version: '26.15.1', file: `node-${platform}`, sha256: `sha256:${'3'.repeat(64)}` },
        archive: { file: archiveName('1.0.0', platform), bytes: 10, sha256: `sha256:${digest.repeat(64)}` },
        ...(RELEASE_PLATFORMS[platform].xz
            ? {
                  xzArchive: {
                      file: archiveName('1.0.0', platform, 'tar.xz'),
                      bytes: 8,
                      sha256: `sha256:${digest.repeat(64)}`,
                  },
              }
            : {}),
        engines: { reasoner: { sha256: `sha256:${'1'.repeat(64)}` }, shacl: { sha256: `sha256:${'2'.repeat(64)}` } },
        singleExecutable: {},
        ...(front && shipsFront(platform)
            ? { front: { target: RELEASE_PLATFORMS[platform].target, sha256: `sha256:${'4'.repeat(64)}`, bytes: 99 } }
            : {}),
    };
}

test('the pins name each Unix archive front, and a release refuses another front', () => {
    const platforms = Object.keys(RELEASE_PLATFORMS);
    const records = Object.fromEntries(platforms.map((platform) => [platform, buildRecord(platform, true)]));
    const pins = pinsOf(records, { mintRunId: 1 });
    assert.deepEqual(Object.keys(pins.fronts).sort(), platforms.filter(shipsFront).sort());
    assert.equal(pins.fronts['win32-x64'], undefined);
    assert.deepEqual(pinDifferences(pins, records, { release: true }), []);
    const other = {
        ...records,
        'linux-x64': {
            ...records['linux-x64'],
            front: { ...records['linux-x64'].front, sha256: `sha256:${'5'.repeat(64)}` },
        },
    };
    assert.match(pinDifferences(pins, other, { release: true }).join('\n'), /linux-x64: the native front is/u);
    const { front: _, ...without } = records['linux-x64'];
    assert.match(
        pinDifferences(pins, { ...records, 'linux-x64': without }, { release: true }).join('\n'),
        /linux-x64: a native front is pinned but not built/u,
    );
    assert.throws(() => frontsOf({ ...records, 'linux-x64': without }), /linux-x64's build has no native front/u);
    assert.throws(
        () =>
            frontsOf({
                ...records,
                'win32-x64': {
                    ...records['win32-x64'],
                    front: { target: 'x86_64-pc-windows-msvc', sha256: 'x', bytes: 1 },
                },
            }),
        /win32-x64's build has a native front/u,
    );
    // Archives from before the front: no fronts in the pins.
    const before = Object.fromEntries(platforms.map((platform) => [platform, buildRecord(platform, false)]));
    assert.equal(pinsOf(before, { mintRunId: 1 }).fronts, undefined);
});

test('a platform package keeps lib/erden-node executable where the pins name a front', () => {
    assert.deepEqual(executables('linux-x64', { fronts: { 'linux-x64': {} } }), [
        'bin/den',
        'bin/erden',
        'lib/erden-node',
    ]);
    assert.deepEqual(executables('linux-x64', {}), ['bin/den', 'bin/erden']);
    assert.deepEqual(executables('win32-x64', { fronts: { 'linux-x64': {} } }), []);
});

// A front build refuses Cargo configuration that would reach it (release/build-front.mjs). A configuration file in
// the exported tree would fail only there, on the release runners, so the export is made here from HEAD, without
// compiling, and build-front's own discovery is run for every release platform's target.
test('no Cargo configuration reaches a front build for any release target', () => {
    const scratch = mkdtempSync(join(tmpdir(), 'erden-front-export-'));
    try {
        const exported = exportSource('HEAD', scratch, 'export');
        assert.ok(existsSync(join(exported, 'native-query', 'Cargo.toml')), 'the export holds native-query');
        const cargoHome = join(scratch, 'cargo-home');
        const targets = Object.keys(RELEASE_PLATFORMS).map((platform) => RELEASE_PLATFORMS[platform].target);
        for (const target of FRONT_TARGETS) {
            assert.ok(targets.includes(target), `${target} is a release platform's target`);
        }
        // Linux gnu and musl, macOS, and Windows (which ships no front, and is checked all the same).
        assert.deepEqual(
            ['linux', 'apple-darwin', 'windows'].filter((name) => !targets.some((target) => target.includes(name))),
            [],
        );
        for (const target of targets.sort()) {
            assert.deepEqual(frontCargoConfiguration(target, exported, cargoHome), [], target);
        }
        // The guard finds a file there: the check above cannot pass by finding nothing anywhere.
        mkdirSync(join(exported, 'native-cli', '.cargo'));
        writeFileSync(join(exported, 'native-cli', '.cargo', 'config.toml'), '[build]\n');
        for (const target of targets) {
            assert.deepEqual(
                frontCargoConfiguration(target, exported, cargoHome),
                [join(exported, 'native-cli', '.cargo', 'config.toml')],
                target,
            );
        }
    } finally {
        rmSync(scratch, { recursive: true, force: true });
    }
});

// The crates native-query keeps patched (license-policy.json `vendored`, native-query/patches): the Oxigraph license
// texts their READMEs link to ship beside them with the source, as native-query/patches/PROVENANCE.json records them,
// and the gate front's notices and SBOM carry each as the published crate it was copied from, marked as a modified copy.
test('patched crates keep their license texts and reach the gate front notices', () => {
    const vendor = join(root, 'native-query', 'patches');
    const provenance = JSON.parse(readFileSync(join(vendor, 'PROVENANCE.json'), 'utf8'));
    for (const [name, file] of Object.entries(provenance.files)) {
        assert.equal(sha256(readFileSync(join(vendor, name))), `sha256:${file.sha256}`, name);
        assert.ok(file.url.includes(`/${provenance.commit}/${name}`), file.url);
    }
    const policy = JSON.parse(readFileSync(join(root, 'native-cli', 'qualification', 'license-policy.json'), 'utf8'));
    assert.deepEqual(
        Object.keys(provenance.crates).sort(),
        Object.entries(policy.vendored)
            .map(([name, entry]) => `${name}@${entry.version}`)
            .sort(),
    );
    const notices = readFileSync(join(root, 'native-cli', 'qualification', 'gate', 'THIRD-PARTY-NOTICES.md'), 'utf8');
    const sbom = JSON.parse(readFileSync(join(root, 'native-cli', 'qualification', 'gate', 'sbom.json'), 'utf8'));
    for (const [key, crate] of Object.entries(provenance.crates)) {
        const [name, version] = key.split('@');
        const directory = join(vendor, crate.path);
        for (const [file, digest] of Object.entries(crate.unchanged)) {
            assert.equal(sha256(readFileSync(join(directory, file))), `sha256:${digest}`, `${key} ${file}`);
        }
        // The README's links to ../LICENSE-APACHE and ../LICENSE-MIT resolve to the kept texts.
        for (const [, target] of readFileSync(join(directory, 'README.md'), 'utf8').matchAll(
            /\]\((\.\.\/LICENSE-[A-Z]+)\)/gu,
        )) {
            assert.ok(Object.hasOwn(provenance.files, target.slice('../'.length)), `${key} links ${target}`);
        }
        const line = notices.split('\n').find((text) => text.startsWith(`- ${name} ${version}: `));
        assert.ok(line !== undefined, `${key} in the gate notices`);
        assert.ok(line.includes(`declared \`${crate.license}\``), line);
        assert.ok(line.endsWith(`a modified copy kept at ${policy.vendored[name].path}`), line);
        for (const file of Object.values(provenance.files)) {
            assert.ok(line.includes(`licenses/${file.sha256}.txt`), `${key} carries ${file.url}`);
            assert.ok(existsSync(join(root, 'native-cli', 'qualification', 'gate', 'licenses', `${file.sha256}.txt`)));
        }
        const component = sbom.components.find((item) => item.name === name && item.version === version);
        assert.ok(component !== undefined, `${key} in the gate SBOM`);
        assert.deepEqual(component.licenses, [{ expression: crate.license }]);
        const properties = Object.fromEntries(component.properties.map((property) => [property.name, property.value]));
        assert.equal(properties['erden:linked'], 'true');
        assert.equal(properties['erden:vendored-copy'], policy.vendored[name].path);
    }
});
