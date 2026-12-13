// The native front in the release (release/build-front.mjs): which platforms ship it, how it is built, how an archive
// build takes it, its notices, and what the pins and npm packages say about it.
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { cpSync, existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join, relative, resolve } from 'node:path';
import { test } from 'node:test';

import {
    NOTICE_SETS,
    cargoLockDigest,
    keptLicenseProblems,
    lockedComponents,
    noticeSetOf,
} from '../../native-cli/qualification/generate-notices.mjs';
import {
    ALLOWED_CODE_LICENSES,
    portedDigest,
    portedEntriesFor,
    portedNoticeProblems,
    portedProblems,
    rustComments,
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
            manifests.add(relative(root, join(directory, 'Cargo.toml')));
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
                pending.push(relative(root, resolve(root, crate, path[1])));
            }
        }
    }
    return { crates: [...crates].sort(), manifests: [...manifests].sort() };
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
    const env = { ...process.env, GIT_INDEX_FILE: join(directory, 'index') };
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

test('every Rust file with third-party code is in PORTED.json, with its license kept, pinned and allowed', (context) => {
    assert.deepEqual(portedProblems(root), []);
    assert.deepEqual([...ALLOWED_CODE_LICENSES].sort(), [
        '0BSD',
        'Apache-2.0',
        'BSD-2-Clause',
        'BSD-3-Clause',
        'BSL-1.0',
        'CC0-1.0',
        'CDLA-Permissive-2.0',
        'ISC',
        'MIT',
        'MIT-0',
        'Unicode-3.0',
        'Unlicense',
        'Zlib',
    ]);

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
        return JSON.parse(readFileSync(portedJson, 'utf8'));
    }
    function edit(change) {
        const ported = fresh();
        change(ported);
        writeFileSync(portedJson, `${JSON.stringify(ported, null, 4)}\n`);
    }
    fresh();
    assert.deepEqual(portedProblems(copy), []);

    // An unlisted file that names a listed upstream in a comment, but not in a string.
    writeFileSync(
        join(copy, 'native-gate', 'src', 'extra.rs'),
        '// Follows n3\'s lexer.\nconst A: &str = "rdf-canonize";\n',
    );
    assert.deepEqual(portedProblems(copy), [
        'native-gate/src/extra.rs:1 names n3, but n3@2.1.1 does not list native-gate/src/extra.rs',
    ]);

    // Port wording for a source no entry names; Erden's own sources and denials pass.
    fresh();
    writeFileSync(
        join(copy, 'native-gate', 'src', 'extra.rs'),
        [
            "//! Ported from serde_yml's loader.",
            '//! Ported from packages/project/src/check.ts, not ported from V8.',
            '//! A port of `@erden/package-format`.',
        ].join('\n'),
    );
    assert.deepEqual(portedProblems(copy), [
        `native-gate/src/extra.rs:1 says code came from "serde_yml's loader.", which no ported/PORTED.json entry names`,
    ]);

    // A third-party npm package at an exact version, unless `mentions` explains the file.
    fresh();
    writeFileSync(join(copy, 'native-gate', 'src', 'extra.rs'), '// As typescript 7.0.2 reads it.\n');
    assert.deepEqual(portedProblems(copy), [
        'native-gate/src/extra.rs:1 names typescript at an exact version, which no ported/PORTED.json entry names',
    ]);
    edit((ported) => {
        ported.mentions.typescript = { 'native-gate/src/extra.rs': 'a test' };
    });
    writeFileSync(join(copy, 'native-gate', 'src', 'extra.rs'), '// As typescript 7.0.2 reads it.\n');
    assert.deepEqual(portedProblems(copy), []);

    // A listed file that is gone.
    fresh();
    rmSync(join(copy, 'native-package-format', 'src', 'semver.rs'));
    assert.deepEqual(portedProblems(copy), ['semver@7.8.5: native-package-format/src/semver.rs is missing']);

    // A license text that is altered, missing or not listed, a scoped package's included.
    fresh();
    writeFileSync(join(copy, 'native-cli', 'qualification', 'ported', '@iarna', 'toml@2.2.5', 'LICENSE'), 'changed\n');
    mkdirSync(join(copy, 'native-cli', 'qualification', 'ported', '@iarna', 'toml@2.2.4'));
    assert.deepEqual(portedProblems(copy), [
        'ported/@iarna/toml@2.2.4 is not an entry of ported/PORTED.json',
        '@iarna/toml@2.2.5: ported/@iarna/toml@2.2.5/LICENSE does not have its recorded SHA-256',
    ]);
    fresh();
    writeFileSync(join(copy, 'native-cli', 'qualification', 'ported', 'n3@2.1.1', 'LICENSE.md'), 'changed\n');
    assert.deepEqual(portedProblems(copy), ['n3@2.1.1: ported/n3@2.1.1/LICENSE.md does not have its recorded SHA-256']);
    fresh();
    rmSync(join(copy, 'native-cli', 'qualification', 'ported', 'rdf-canonize@5.0.0', 'LICENSE'));
    writeFileSync(join(copy, 'native-cli', 'qualification', 'ported', 'rdf-canonize@5.0.0', 'COPYING'), 'x\n');
    assert.deepEqual(portedProblems(copy), [
        'rdf-canonize@5.0.0: ported/rdf-canonize@5.0.0/LICENSE is missing',
        'rdf-canonize@5.0.0: ported/rdf-canonize@5.0.0/COPYING is not listed',
    ]);

    // A license off the allowed code list, and an entry not pinned to a commit.
    edit((ported) => {
        ported.entries['n3@2.1.1'].license = 'GPL-3.0-only';
        ported.entries['semver@7.8.5'].commit = 'v7.8.5';
    });
    assert.deepEqual(portedProblems(copy), [
        'n3@2.1.1: GPL-3.0-only is not on the allowed code license list',
        'semver@7.8.5: no full upstream commit',
        "semver@7.8.5: the URL of LICENSE is not at the entry's commit",
    ]);

    // An entry that no longer lists a file with its code.
    edit((ported) => {
        ported.entries['rdf-canonize@5.0.0'].files = [];
    });
    assert.deepEqual(portedProblems(copy), [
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
    // Both fronts link the store and the package format; the gate front also links the native gate, native query and
    // the engines.
    const linked = {
        gate: [
            'erden-front',
            'erden-gate',
            'erden-package-format',
            'erden-query',
            'erden-reasoner',
            'erden-shacl',
            'erden-store',
        ],
        launcher: ['erden-front', 'erden-package-format', 'erden-store'],
    };
    assert.deepEqual(Object.keys(index.ported).sort(), Object.keys(linked).sort());
    for (const [set, crates] of Object.entries(linked)) {
        const entries = portedEntriesFor(crates, root);
        const keys = entries.map(({ key }) => key);
        assert.deepEqual(
            index.ported[set],
            Object.fromEntries(entries.map(({ key, entry }) => [key, entry.license])),
            set,
        );
        assert.deepEqual(portedNoticeProblems(join(qualification, set), keys, root), [], set);
    }
    assert.equal(index.ported.gate['n3@2.1.1'], 'MIT');
    assert.equal(index.ported.gate['rdf-canonize@5.0.0'], 'BSD-3-Clause');
    for (const set of ['gate', 'launcher']) {
        assert.equal(index.ported[set]['@iarna/toml@2.2.5'], 'ISC', set);
        assert.equal(index.ported[set]['jsonc-parser@3.3.1'], 'MIT', set);
        assert.equal(index.ported[set]['yaml@2.9.1'], 'ISC', set);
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
        node: { version: '26.13.1', file: `node-${platform}`, sha256: `sha256:${'3'.repeat(64)}` },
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

// The crates native-query vendors (license-policy.json `vendored`): the Oxigraph license texts their READMEs link to
// ship beside them with the source, as native-query/vendor/PROVENANCE.json records them, and the gate front's notices
// and SBOM carry each as the published crate it was copied from, marked as a modified copy.
test('vendored crates keep their license texts and reach the gate front notices', () => {
    const vendor = join(root, 'native-query', 'vendor');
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
