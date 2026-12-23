import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import {
    chmodSync,
    cpSync,
    existsSync,
    mkdirSync,
    mkdtempSync,
    readFileSync,
    readdirSync,
    rmSync,
    symlinkSync,
    writeFileSync,
} from 'node:fs';
import { createRequire } from 'node:module';
import { tmpdir } from 'node:os';
import { join, posix, resolve, win32 } from 'node:path';
import { test } from 'node:test';

import { selectLicenses } from '../../reasoner/qualification/license-policy.mjs';
import { releaseNotes, versionNotes } from '../../release/assemble-assets.mjs';
import { MUSL_BUILD_IMAGE } from '../../release/build-musl-archive.mjs';
import {
    collectEntries,
    gzipBytes,
    tarBytes,
    writeArchive,
    writeArchives,
    zipBytes,
} from '../../release/lib/archive.mjs';
import { builderCpus, nicedShell } from '../../release/lib/builder.mjs';
import { SIDECAR_URL_MODULES, sidecarPackages } from '../../release/lib/bundle.mjs';
import { normalizeDeployedWorkspace, prepareLockedDeployment } from '../../release/lib/deploy.mjs';
import {
    assertNoticeTexts,
    copyEngineNotices,
    dataOnlyProblems,
    declaredLicense,
    installedPackages,
    keptLicenseFiles,
    noticeTextProblems,
    packagePath,
    writeNpmNotices,
} from '../../release/lib/notices.mjs';
import { RELEASE_PLATFORMS, archiveName, assertPinned, hostPlatform, sha256 } from '../../release/lib/platforms.mjs';
import { pruneDeployedTree } from '../../release/lib/prune.mjs';
import { removeAuthenticodeSignature } from '../../release/lib/sea.mjs';
import { UNREACHABLE_NODE_STATUS, unreachableNodeTree } from '../../release/lib/smoke.mjs';
import { acceptedBuildResult, pinDifferences, pinsOf } from '../../release/pins.mjs';

const root = resolve(import.meta.dirname, '../..');
const YAML = createRequire(join(root, 'packages/contracts/package.json'))('yaml');

function temporary(prefix) {
    return mkdtempSync(join(tmpdir(), `erden-release-${prefix}-`));
}

function deploymentFixture(context, buildPath) {
    const directory = temporary('locked-deploy');
    context.after(() => rmSync(directory, { recursive: true, force: true }));
    const source = join(directory, 'source');
    const lib = join(directory, 'lib');
    function manifest(path, value) {
        mkdirSync(path, { recursive: true });
        writeFileSync(join(path, 'package.json'), JSON.stringify(value));
    }
    mkdirSync(source);
    writeFileSync(join(source, 'pnpm-workspace.yaml'), "packages:\n  - 'apps/*'\n  - 'packages/*'\n");
    const cli = {
        name: '@erden/cli',
        version: '0.1.0',
        license: 'Apache-2.0',
        dependencies: { '@erden/client': 'workspace:0.0.0', effect: '4.0.0-rc.111' },
    };
    const client = { name: '@erden/client', version: '0.0.0', license: 'Apache-2.0' };
    manifest(join(source, 'apps/cli'), cli);
    manifest(join(source, 'packages/client'), client);
    manifest(lib, {
        ...cli,
        dependencies: { '@erden/client': `@erden/client@file://${buildPath}/client`, effect: '4.0.0-rc.111' },
        pnpm: { patchedDependencies: { unused: `${buildPath}/patch` } },
    });
    manifest(join(lib, 'node_modules/@erden/client'), client);
    manifest(join(lib, 'node_modules/effect'), { name: 'effect', version: '4.0.0-rc.111', license: 'MIT' });
    writeFileSync(join(lib, 'pnpm-lock.yaml'), `temporary: ${buildPath}\n`);
    return {
        source,
        lib,
        manifest,
        lockfile: { packages: { 'effect@4.0.0-rc.111': { resolution: { integrity: 'fixture' } } } },
    };
}

test('locked deployment keeps the pnpm environment document and sets injection on the dependency lockfile', (context) => {
    const source = temporary('lockfile-documents');
    context.after(() => rmSync(source, { recursive: true, force: true }));
    mkdirSync(join(source, 'packages/contracts'), { recursive: true });
    writeFileSync(join(source, 'packages/contracts/package.json'), '{}');
    symlinkSync(join(root, 'packages/contracts/node_modules'), join(source, 'packages/contracts/node_modules'), 'dir');
    const environment = [
        '---',
        "lockfileVersion: '9.0'",
        '',
        'importers:',
        '',
        '  .:',
        '    packageManagerDependencies:',
        '      pnpm:',
        '        specifier: 12.21.0',
        '        version: 12.21.0',
        '',
        'packages:',
        '',
        '  pnpm@12.21.0:',
        '    resolution: {integrity: sha512-fixture}',
        '',
        '---',
        '',
    ].join('\n');
    const dependencies = [
        "lockfileVersion: '9.0'",
        '',
        'settings:',
        '  autoInstallPeers: true',
        '',
        'importers:',
        '',
        '  .: {}',
        '',
        'packages:',
        '',
        '  effect@4.0.0-rc.111:',
        '    resolution: {integrity: sha512-effect}',
        '',
    ].join('\n');
    const text = `${environment}${dependencies}`;
    writeFileSync(join(source, 'pnpm-lock.yaml'), text);
    const prepared = prepareLockedDeployment(source);
    assert.equal(prepared.digest, sha256(text));
    assert.deepEqual(Object.keys(prepared.lockfile.packages), ['effect@4.0.0-rc.111']);
    const written = readFileSync(join(source, 'pnpm-lock.yaml'), 'utf8');
    assert.ok(written.startsWith(environment));
    const documents = YAML.parseAllDocuments(written).map((document) => document.toJS());
    assert.equal(documents.length, 2);
    assert.equal(documents[0].packages['pnpm@12.21.0'].resolution.integrity, 'sha512-fixture');
    assert.deepEqual(documents[1].settings, { autoInstallPeers: true, injectWorkspacePackages: true });
});

test('locked deployment produces portable metadata independent of its temporary build path', (context) => {
    const first = deploymentFixture(context, '/build/a');
    const second = deploymentFixture(context, '/build/b');
    for (const fixture of [first, second]) {
        normalizeDeployedWorkspace(fixture.source, fixture.lib, fixture.lockfile);
        const manifest = JSON.parse(readFileSync(join(fixture.lib, 'package.json'), 'utf8'));
        assert.deepEqual(manifest.dependencies, { '@erden/client': '0.0.0', effect: '4.0.0-rc.111' });
        assert.equal(manifest.pnpm, undefined);
        assert.equal(existsSync(join(fixture.lib, 'pnpm-lock.yaml')), false);
    }
    assert.equal(
        readFileSync(join(first.lib, 'package.json'), 'utf8'),
        readFileSync(join(second.lib, 'package.json'), 'utf8'),
    );
});

test('locked deployment rejects a dependency version absent from the committed graph', (context) => {
    const fixture = deploymentFixture(context, '/build/a');
    fixture.manifest(join(fixture.lib, 'node_modules/effect'), { name: 'effect', version: '5.0.0', license: 'MIT' });
    assert.throws(
        () => normalizeDeployedWorkspace(fixture.source, fixture.lib, fixture.lockfile),
        /effect@5.0.0 outside its source lockfile/u,
    );
});

test('locked deployment refuses proprietary workspace packages before archiving', (context) => {
    const fixture = deploymentFixture(context, '/build/a');
    const application = { name: '@erden/application', version: '0.0.0', license: 'UNLICENSED' };
    fixture.manifest(join(fixture.source, 'packages/application'), application);
    fixture.manifest(join(fixture.lib, 'node_modules/@erden/application'), application);
    assert.throws(
        () => normalizeDeployedWorkspace(fixture.source, fixture.lib, fixture.lockfile),
        /non-open.*@erden\/application/u,
    );
});

function tree() {
    const directory = temporary('tree');
    mkdirSync(join(directory, 'bin'));
    mkdirSync(join(directory, 'lib', 'node_modules', 'deep', 'a'.repeat(60), 'b'.repeat(60)), { recursive: true });
    writeFileSync(join(directory, 'bin', 'erden'), '#!/bin/sh\n');
    chmodSync(join(directory, 'bin', 'erden'), 0o775);
    writeFileSync(join(directory, 'LICENSE'), 'license\n');
    writeFileSync(join(directory, 'lib', 'node_modules', 'deep', 'a'.repeat(60), 'b'.repeat(60), 'index.js'), 'x\n');
    return directory;
}

test('archives of the same tree are byte-identical, sorted, with fixed owners, modes and times', () => {
    const directory = tree();
    const out = temporary('out');
    try {
        const first = writeArchive(directory, 'erden-1.0.0-linux-x64', join(out, 'a.tar.gz'), 1_700_000_000);
        chmodSync(join(directory, 'LICENSE'), 0o600);
        const second = writeArchive(directory, 'erden-1.0.0-linux-x64', join(out, 'b.tar.gz'), 1_700_000_000);
        assert.deepEqual(first, second);
        const listing = spawnSync('tar', ['-tvzf', join(out, 'a.tar.gz')], { encoding: 'utf8' });
        assert.equal(listing.status, 0, listing.stderr);
        const lines = listing.stdout.trim().split(/\r?\n/u);
        // GNU tar lists owner and group as `0/0`; bsdtar, on macOS and Windows, as link count, owner and group columns.
        const rootOwned = String.raw`\s+(?:0\/0|\d+\s+0\s+0)\s`;
        assert.match(
            lines.find((line) => line.endsWith('bin/erden')),
            // Windows has no executable bit to read, and it ships the zip, whose modes nothing there uses.
            new RegExp(`^${process.platform === 'win32' ? '-rw-r--r--' : '-rwxr-xr-x'}${rootOwned}`, 'u'),
        );
        assert.match(
            lines.find((line) => line.endsWith('/LICENSE')),
            new RegExp(`^-rw-r--r--${rootOwned}`, 'u'),
        );
        assert.ok(
            lines.some((line) => line.endsWith(`${'b'.repeat(60)}/index.js`)),
            'a long path survives as a pax record',
        );
        const gzip = readFileSync(join(out, 'a.tar.gz'));
        assert.deepEqual([...gzip.subarray(4, 10)], [0, 0, 0, 0, 2, 255]);
        const zip = zipBytes(collectEntries(directory, 'erden-1.0.0-win32-x64'), 1_700_000_000);
        assert.deepEqual(zip, zipBytes(collectEntries(directory, 'erden-1.0.0-win32-x64'), 1_700_000_000));
        assert.equal(zip.readUInt32LE(zip.length - 22), 0x06054b50);
        assert.equal(
            gzipBytes(tarBytes(collectEntries(directory, 'p'), 1)).equals(
                gzipBytes(tarBytes(collectEntries(directory, 'p'), 2)),
            ),
            false,
        );
    } finally {
        rmSync(directory, { recursive: true, force: true });
        rmSync(out, { recursive: true, force: true });
    }
});

const HAS_XZ = spawnSync('xz', ['--version']).status === 0;

test(
    'a .tar.xz holds the same tar as the .tar.gz and is byte-identical on every run',
    { skip: !HAS_XZ && 'no xz' },
    () => {
        const directory = tree();
        const out = temporary('xz');
        try {
            const outputs = ['a.tar.gz', 'a.tar.xz', 'b.tar.xz'].map((name) => join(out, name));
            const [, first, second] = writeArchives(directory, 'erden-1.0.0-linux-x64', outputs, 1_700_000_000);
            assert.deepEqual(first, second);
            const xz = spawnSync('xz', ['-dc', outputs[1]]);
            const gz = spawnSync('gzip', ['-dc', outputs[0]]);
            assert.equal(xz.status, 0);
            assert.ok(xz.stdout.equals(gz.stdout), 'both archives hold the same tar');
            const list = spawnSync('xz', ['--list', '--robot', outputs[1]], { encoding: 'utf8' });
            assert.match(list.stdout, /^file\t1\t1\t/mu, 'one stream, one block: written on one thread');
            assert.match(list.stdout, /\tCRC64\t/u);
        } finally {
            rmSync(directory, { recursive: true, force: true });
            rmSync(out, { recursive: true, force: true });
        }
    },
);

test('the archive leaves out what the CLI never loads and keeps what it does', () => {
    const lib = temporary('prune');
    try {
        const files = {
            'package.json': '{}',
            'dist/main.js': '',
            'src/main.ts': '',
            'node_modules/effect/src/Effect.ts': '',
            'node_modules/effect/dist/Effect.js': '',
            'node_modules/effect/dist/Effect.d.ts': '',
            'node_modules/effect/dist/Effect.js.map': '',
            'node_modules/effect/dist/Effect.d.cts': '',
            'node_modules/oxigraph/node.js': '',
            'node_modules/oxigraph/node_bg.wasm': '',
            'node_modules/oxigraph/web.js': '',
            'node_modules/oxigraph/web_bg.wasm': '',
            'node_modules/oxigraph/LICENSE': '',
            'node_modules/@erden/reasoner-distribution/src/index.js': '',
            'node_modules/@erden/reasoner-linux-x64-gnu/bin/erden-reasoner': '',
            'node_modules/@erden/reasoner-linux-arm64-gnu/metadata.json': '',
            'node_modules/@erden/shacl-win32-x64-msvc/metadata.json': '',
            'node_modules/@erden/shacl-linux-x64-gnu/metadata.json': '',
        };
        for (const [path, text] of Object.entries(files)) {
            mkdirSync(join(lib, path, '..'), { recursive: true });
            writeFileSync(join(lib, path), text);
        }
        const removed = pruneDeployedTree(lib, [
            'node_modules/@erden/reasoner-linux-x64-gnu',
            'node_modules/@erden/shacl-linux-x64-gnu',
        ]);
        assert.deepEqual(removed, [
            'node_modules/@erden/reasoner-linux-arm64-gnu/',
            'node_modules/@erden/shacl-win32-x64-msvc/',
            'node_modules/effect/dist/Effect.d.cts',
            'node_modules/effect/dist/Effect.d.ts',
            'node_modules/effect/dist/Effect.js.map',
            'node_modules/effect/src/Effect.ts',
            'node_modules/oxigraph/web.js',
            'node_modules/oxigraph/web_bg.wasm',
            'src/main.ts',
        ]);
        const kept = collectEntries(lib, 'lib')
            .filter((entry) => !entry.directory)
            .map((entry) => entry.name.slice('lib/'.length));
        assert.deepEqual(kept, [
            'dist/main.js',
            'node_modules/@erden/reasoner-distribution/src/index.js',
            'node_modules/@erden/reasoner-linux-x64-gnu/bin/erden-reasoner',
            'node_modules/@erden/shacl-linux-x64-gnu/metadata.json',
            'node_modules/effect/dist/Effect.js',
            'node_modules/oxigraph/LICENSE',
            'node_modules/oxigraph/node.js',
            'node_modules/oxigraph/node_bg.wasm',
            'package.json',
        ]);
        assert.equal(existsSync(join(lib, 'src')), false, 'an emptied directory goes too');
    } finally {
        rmSync(lib, { recursive: true, force: true });
    }
});

test('a Windows executable loses its Authenticode signature before the CLI is injected', () => {
    const directory = temporary('pe');
    try {
        // A minimal PE32+ header: 'MZ', e_lfanew at 0x3c, 'PE\0\0', a file header and the optional header magic.
        const pe = 0x80;
        const directories = pe + 24 + 112;
        const body = Buffer.alloc(directories + 16 * 8 + 64);
        body.write('MZ', 0, 'latin1');
        body.writeUInt32LE(pe, 0x3c);
        body.writeUInt32LE(0x00004550, pe);
        body.writeUInt16LE(0x20b, pe + 24);
        const signature = Buffer.alloc(40, 7);
        body.writeUInt32LE(body.length, directories + 4 * 8);
        body.writeUInt32LE(signature.length, directories + 4 * 8 + 4);
        const path = join(directory, 'node.exe');
        writeFileSync(path, Buffer.concat([body, signature]));
        assert.equal(removeAuthenticodeSignature(path), 40);
        const unsigned = readFileSync(path);
        assert.equal(unsigned.length, body.length);
        assert.equal(unsigned.readUInt32LE(directories + 4 * 8), 0);
        assert.equal(unsigned.readUInt32LE(directories + 4 * 8 + 4), 0);
        assert.equal(removeAuthenticodeSignature(path), 0, 'an unsigned file is left as it is');
    } finally {
        rmSync(directory, { recursive: true, force: true });
    }
});

test('the sidecar holds the engines, n3 and rdf-canonize with what they import, and nothing else', () => {
    const lib = temporary('sidecar');
    try {
        const manifests = {
            n3: { dependencies: { 'readable-stream': '1' } },
            'readable-stream': { dependencies: { buffer: '1' } },
            buffer: {},
            'rdf-canonize': { dependencies: { setimmediate: '1' } },
            setimmediate: {},
            effect: {},
        };
        for (const [name, manifest] of Object.entries(manifests)) {
            mkdirSync(join(lib, 'node_modules', name), { recursive: true });
            writeFileSync(join(lib, 'node_modules', name, 'package.json'), JSON.stringify({ name, ...manifest }));
        }
        assert.deepEqual(sidecarPackages(lib, ['@erden/shacl-linux-x64-gnu']), [
            '@erden/reasoner-distribution',
            '@erden/shacl-distribution',
            '@erden/shacl-linux-x64-gnu',
            'buffer',
            'n3',
            'rdf-canonize',
            'readable-stream',
            'setimmediate',
        ]);
        assert.ok(SIDECAR_URL_MODULES.includes('dist/installation.js'));
    } finally {
        rmSync(lib, { recursive: true, force: true });
    }
});

test('an archive refuses symbolic links', () => {
    const directory = tree();
    try {
        symlinkSync('LICENSE', join(directory, 'link'));
        assert.throws(() => collectEntries(directory, 'p'), /symbolic link/u);
    } finally {
        rmSync(directory, { recursive: true, force: true });
    }
});

test('a pinned input is refused when one byte or its size differs', () => {
    const directory = temporary('pin');
    try {
        const path = join(directory, 'node.tar.xz');
        writeFileSync(path, 'runtime');
        const pin = { bytes: 7, sha256: sha256(Buffer.from('runtime')) };
        assertPinned(path, pin, 'Node.js');
        writeFileSync(path, 'runtimf');
        assert.throws(() => assertPinned(path, pin, 'Node.js'), /Node\.js is not the pinned file/u);
        writeFileSync(path, 'runtime!');
        assert.throws(() => assertPinned(path, pin, 'Node.js'), /is not the pinned file/u);
        assert.throws(() => assertPinned(path, { bytes: null, sha256: null }, 'The reasoner'), /has no pin/u);
    } finally {
        rmSync(directory, { recursive: true, force: true });
    }
});

test('the Node.js runtime pins name the Node.js archive of each release platform', () => {
    const runtime = JSON.parse(readFileSync(join(root, 'release/node-runtime.json'), 'utf8'));
    assert.equal(runtime.version, readFileSync(join(root, '.node-version'), 'utf8').trim());
    assert.deepEqual(Object.keys(runtime.platforms).sort(), Object.keys(RELEASE_PLATFORMS).sort());
    for (const [platform, pin] of Object.entries(runtime.platforms)) {
        assert.match(pin.sha256, /^sha256:[0-9a-f]{64}$/u, platform);
        assert.ok(Number.isSafeInteger(pin.bytes) && pin.bytes > 0, platform);
        assert.ok(pin.file.startsWith(`node-v${runtime.version}`), platform);
    }
    assert.equal(hostPlatform({ platform: 'linux', arch: 'x64' }), 'linux-x64');
    assert.equal(hostPlatform({ platform: 'linux', arch: 'x64', libc: 'musl' }), 'linux-x64-musl');
    assert.equal(hostPlatform({ platform: 'linux', arch: 'arm64', libc: 'musl' }), 'linux-arm64-musl');
    assert.equal(hostPlatform({ platform: 'darwin', arch: 'x64' }), undefined);
    // nodejs.org publishes no musl build: linux-x64-musl ships the Node.js project's unofficial build. linux-arm64-musl
    // ships the Node.js of the pinned musl build image, as postject cannot inject into the unofficial non-PIE build,
    // with the LICENSE of the official source tarball, its pinned file.
    for (const [platform, pin] of Object.entries(runtime.platforms)) {
        if (platform === 'linux-arm64-musl') {
            assert.equal(pin.baseUrl, undefined);
            assert.equal(pin.file, `node-v${runtime.version}.tar.xz`);
            assert.equal(pin.executable, undefined);
            assert.deepEqual(Object.keys(pin.imageExecutable).sort(), ['bytes', 'image', 'path', 'sha256']);
            assert.equal(pin.imageExecutable.image, MUSL_BUILD_IMAGE);
            assert.equal(pin.imageExecutable.path, '/usr/local/bin/node');
            assert.match(pin.imageExecutable.sha256, /^sha256:[0-9a-f]{64}$/u);
            assert.ok(Number.isSafeInteger(pin.imageExecutable.bytes) && pin.imageExecutable.bytes > 0);
            continue;
        }
        const musl = RELEASE_PLATFORMS[platform].libc === 'musl';
        assert.equal(pin.imageExecutable, undefined, platform);
        assert.equal(
            pin.baseUrl,
            musl ? `https://unofficial-builds.nodejs.org/download/release/v${runtime.version}/` : undefined,
        );
        assert.equal(pin.file.includes('-musl.'), musl, platform);
    }
    assert.equal(archiveName('1.0.0', 'win32-x64'), 'erden-1.0.0-win32-x64.zip');
});

function record(platform, digest = 'a') {
    return {
        version: '1.0.0',
        platform,
        sourceCommit: 'c'.repeat(40),
        sourceDateEpoch: 1_700_000_000,
        node: {
            version: '26.15.1',
            file: `node-v26.15.1-${platform}`,
            sha256: `sha256:${platform.length.toString(16).repeat(64)}`,
        },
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
    };
}

test('a release accepts only the pinned archives and engines, on every release platform', () => {
    const records = Object.fromEntries(Object.keys(RELEASE_PLATFORMS).map((platform) => [platform, record(platform)]));
    const pins = pinsOf(records, { mintRunId: 123 });
    assert.equal(pins.complete, true);
    assert.equal(pins.mintRunId, 123);
    assert.deepEqual(pinDifferences(pins, records, { release: true }), []);
    assert.match(
        pinDifferences(pinsOf(records), records, { release: true }).join('\n'),
        /name no mint run/u,
        'a release publishes the archives of the mint run its pins name',
    );
    const changed = { ...records, 'linux-x64': record('linux-x64', 'b') };
    assert.match(
        pinDifferences(pins, changed, { release: true })[0],
        /^linux-x64: erden-1\.0\.0-linux-x64\.tar\.gz is sha256:b+ /u,
    );
    assert.deepEqual(Object.keys(pins.xzArchives).sort(), [
        'darwin-arm64',
        'linux-arm64',
        'linux-arm64-musl',
        'linux-x64',
        'linux-x64-musl',
    ]);
    assert.equal(pins.xzArchives['linux-x64'].file, 'erden-1.0.0-linux-x64.tar.xz');
    const xzChanged = {
        ...records,
        'linux-arm64': {
            ...records['linux-arm64'],
            xzArchive: { ...records['linux-arm64'].xzArchive, bytes: 9 },
        },
    };
    assert.match(
        pinDifferences(pins, xzChanged, { release: true }).join('\n'),
        /^linux-arm64: erden-1\.0\.0-linux-arm64\.tar\.xz is sha256:a+ \(9 bytes\)/mu,
    );
    const { xzArchive: _xz, ...noXz } = records['darwin-arm64'];
    assert.match(
        pinDifferences(pins, { ...records, 'darwin-arm64': noXz }, { release: true }).join('\n'),
        /darwin-arm64: erden-1\.0\.0-darwin-arm64\.tar\.xz pinned but not built/u,
    );
    const { xzArchives: _pinned, ...gzOnly } = pins;
    assert.match(
        pinDifferences(gzOnly, records, { release: true }).join('\n'),
        /linux-x64: no \.tar\.xz archive pinned/u,
        'a release ships a .tar.xz on every platform that has one',
    );
    assert.equal(archiveName('1.0.0', 'linux-x64', 'tar.xz'), 'erden-1.0.0-linux-x64.tar.xz');
    assert.throws(() => archiveName('1.0.0', 'win32-x64', 'tar.xz'), /ships no \.tar\.xz/u);
    const engine = {
        ...records,
        'darwin-arm64': {
            ...record('darwin-arm64'),
            engines: { ...record('darwin-arm64').engines, shacl: { sha256: `sha256:${'3'.repeat(64)}` } },
        },
    };
    assert.match(pinDifferences(pins, engine, { release: true }).join('\n'), /darwin-arm64: the shacl is/u);
    const { 'win32-x64': _, ...three } = records;
    assert.match(pinDifferences(pins, three, { release: true }).join('\n'), /win32-x64: not built/u);
    assert.throws(() => pinsOf(three), /No build for win32-x64/u);
    const partial = pinsOf({ 'linux-x64': records['linux-x64'] }, { allowPartial: true });
    assert.deepEqual(pinDifferences(partial, { 'linux-x64': records['linux-x64'] }), []);
    assert.match(
        pinDifferences(partial, { 'linux-x64': records['linux-x64'] }, { release: true }).join('\n'),
        /fewer than every release platform/u,
    );
    assert.throws(
        () => pinsOf({ ...records, 'linux-x64': { ...records['linux-x64'], sourceDateEpoch: 1 } }),
        /disagree on sourceDateEpoch/u,
    );
    assert.equal(pins.node, '26.15.1');
    assert.throws(
        () =>
            pinsOf({
                ...records,
                'linux-x64': { ...records['linux-x64'], node: { ...records['linux-x64'].node, version: '26.14.0' } },
            }),
        /disagree on node/u,
    );
});

test("an archive's notices must carry every license text they name, with its digest", () => {
    const directory = temporary('notice-texts');
    try {
        const text = 'Permission is hereby granted.\n';
        const digest = sha256(Buffer.from(text)).slice('sha256:'.length);
        assert.match(digest, /^[0-9a-f]{64}$/u);
        const missing = 'a'.repeat(64);
        const wrong = 'b'.repeat(64);
        mkdirSync(join(directory, 'npm', 'licenses'), { recursive: true });
        writeFileSync(join(directory, 'npm', 'licenses', `${digest}.txt`), text);
        writeFileSync(
            join(directory, 'npm', 'THIRD-PARTY-NOTICES.md'),
            `- a 1.0.0: declared \`MIT\`; selected \`MIT\`; licenses/${digest}.txt (LICENSE, sha256:${digest})\n`,
        );
        assert.deepEqual(noticeTextProblems(directory), []);
        const valid = join(directory, 'npm', 'licenses', `${digest}.txt`);
        writeFileSync(valid, 'Permission is not granted.\n');
        assert.deepEqual(noticeTextProblems(directory), [
            `npm/THIRD-PARTY-NOTICES.md names licenses/${digest}.txt, whose bytes have another digest`,
        ]);
        rmSync(valid);
        assert.deepEqual(noticeTextProblems(directory), [
            `npm/THIRD-PARTY-NOTICES.md names licenses/${digest}.txt, which is not beside it`,
        ]);
        writeFileSync(valid, text);
        assert.deepEqual(noticeTextProblems(directory), []);
        mkdirSync(join(directory, 'erden-shacl', 'licenses'), { recursive: true });
        writeFileSync(join(directory, 'erden-shacl', 'licenses', `${wrong}.txt`), text);
        writeFileSync(
            join(directory, 'erden-shacl', 'THIRD-PARTY-NOTICES.md'),
            `- b 1.0.0: licenses/${missing}.txt (LICENSE-MIT, sha256:${missing}), licenses/${wrong}.txt (COPYING)\n`,
        );
        assert.deepEqual(noticeTextProblems(directory), [
            `erden-shacl/THIRD-PARTY-NOTICES.md names licenses/${missing}.txt, which is not beside it`,
            `erden-shacl/THIRD-PARTY-NOTICES.md names licenses/${wrong}.txt, whose bytes have another digest`,
        ]);
        assert.throws(() => assertNoticeTexts(directory, 'The archive'), /do(?:es)? not carry[\s\S]*not beside it/u);
        assert.deepEqual(noticeTextProblems(join(directory, 'absent')), [`${join(directory, 'absent')} is missing`]);
    } finally {
        rmSync(directory, { recursive: true, force: true });
    }
});

test("the engines' committed notices carry every license text they name, as the archive copies them", () => {
    const directory = temporary('engine-notice-texts');
    try {
        copyEngineNotices(join(root, 'reasoner/qualification'), directory, 'erden-reasoner');
        copyEngineNotices(join(root, 'shacl/qualification'), directory, 'erden-shacl');
        assert.deepEqual(noticeTextProblems(directory), []);
    } finally {
        rmSync(directory, { recursive: true, force: true });
    }
});

test('third-party notices list every package with its license files and refuse unknown licenses', () => {
    const directory = temporary('notices');
    const policy = JSON.parse(readFileSync(join(root, 'release/license-policy.json'), 'utf8'));
    try {
        const modules = join(directory, 'node_modules');
        mkdirSync(join(modules, 'left', 'node_modules', 'nested'), { recursive: true });
        mkdirSync(join(modules, '@erden', 'cli'), { recursive: true });
        writeFileSync(
            join(modules, 'left', 'package.json'),
            JSON.stringify({ name: 'left', version: '1.0.0', license: 'MIT' }),
        );
        writeFileSync(join(modules, 'left', 'LICENSE'), 'MIT text\n');
        writeFileSync(
            join(modules, 'left', 'node_modules', 'nested', 'package.json'),
            JSON.stringify({ name: 'nested', version: '2.0.0', license: { type: 'ISC' } }),
        );
        writeFileSync(join(modules, 'left', 'node_modules', 'nested', 'LICENCE.md'), 'ISC text\n');
        writeFileSync(
            join(modules, '@erden', 'cli', 'package.json'),
            JSON.stringify({ name: '@erden/cli', version: '0.0.0', license: 'Apache-2.0' }),
        );
        assert.equal(writeNpmNotices(modules, join(directory, 'out'), policy), 2);
        const notices = readFileSync(join(directory, 'out', 'npm', 'THIRD-PARTY-NOTICES.md'), 'utf8');
        assert.match(
            notices,
            /- left 1\.0\.0: declared `MIT`; selected `MIT`; licenses\/[0-9a-f]{64}\.txt \(LICENSE, /u,
        );
        assert.match(notices, /- nested 2\.0\.0: declared `ISC`/u);
        assert.doesNotMatch(notices, /@erden/u);
        assert.equal(declaredLicense({ licenses: [{ type: 'MIT' }, 'Apache-2.0'] }), 'MIT OR Apache-2.0');
        writeFileSync(
            join(modules, 'left', 'package.json'),
            JSON.stringify({ name: 'left', version: '1.0.0', license: 'SSPL-1.0' }),
        );
        assert.throws(
            () => writeNpmNotices(modules, join(directory, 'out2'), policy),
            /Denied license SSPL-1\.0: left 1\.0\.0/u,
        );
        writeFileSync(
            join(modules, 'left', 'package.json'),
            JSON.stringify({ name: 'left', version: '1.0.0', license: 'WTFPL' }),
        );
        assert.throws(() => writeNpmNotices(modules, join(directory, 'out3'), policy), /Unknown license WTFPL/u);
        writeFileSync(
            join(modules, 'left', 'package.json'),
            JSON.stringify({ name: 'left', version: '1.0.0', license: 'MIT' }),
        );
        rmSync(join(modules, 'left', 'LICENSE'));
        assert.throws(
            () => writeNpmNotices(modules, join(directory, 'out4'), policy),
            /No license file in left 1\.0\.0/u,
        );
    } finally {
        rmSync(directory, { recursive: true, force: true });
    }
});

test('content-only licenses pass only for data-only packages, and kept texts stand in for a missing license file', () => {
    const directory = temporary('content-notices');
    const policy = JSON.parse(readFileSync(join(root, 'release/license-policy.json'), 'utf8'));
    try {
        const modules = join(directory, 'node_modules');
        const data = join(modules, 'data');
        mkdirSync(join(data, 'lists'), { recursive: true });
        function manifest(license, extra = {}) {
            writeFileSync(
                join(data, 'package.json'),
                JSON.stringify({ name: 'data', version: '1.0.0', license, main: 'index.json', ...extra }),
            );
        }
        writeFileSync(join(data, 'index.json'), '[]\n');
        writeFileSync(join(data, 'lists', 'more.json'), '[]\n');
        writeFileSync(join(data, 'README.md'), 'data\n');
        writeFileSync(join(data, 'LICENSE'), 'CC text\n');
        let run = 0;
        function notices() {
            run += 1;
            writeNpmNotices(modules, join(directory, `out${String(run)}`), policy);
            return readFileSync(join(directory, `out${String(run)}`, 'npm', 'THIRD-PARTY-NOTICES.md'), 'utf8');
        }
        for (const license of ['CC-BY-4.0', 'CC-BY-3.0', 'CC-BY-SA-4.0', 'CC-BY-SA-3.0-IGO', 'CC0-1.0']) {
            manifest(license);
            assert.deepEqual(dataOnlyProblems(data, JSON.parse(readFileSync(join(data, 'package.json'), 'utf8'))), []);
            assert.match(
                notices(),
                new RegExp(`- data 1\\.0\\.0: declared \`${license}\`; selected \`${license}\``, 'u'),
            );
        }
        for (const license of ['CC-BY-NC-4.0', 'CC-BY-ND-4.0', 'CC-BY-NC-SA-4.0', 'CC-BY-NC-ND-4.0']) {
            manifest(license);
            assert.throws(notices, new RegExp(`Unknown license ${license}: data 1\\.0\\.0`, 'u'), license);
        }
        // A content-only license on a package that ships code is refused, naming why it is not data-only.
        manifest('CC-BY-4.0');
        writeFileSync(join(data, 'lists', 'index.js'), 'module.exports = [];\n');
        assert.throws(
            notices,
            /License CC-BY-4\.0 is allowed for data only, and data 1\.0\.0 is not data-only: it ships lists\/index\.js, which is not a data file/u,
        );
        // CC0-1.0 is a code license too, so the same package passes under it.
        manifest('CC0-1.0');
        assert.match(notices(), /- data 1\.0\.0: declared `CC0-1\.0`/u);
        rmSync(join(data, 'lists', 'index.js'));
        for (const [extra, problem] of [
            [{ main: 'index.js' }, /its package\.json main names index\.js, which is not a \.json file/u],
            [{ bin: { data: 'index.json' } }, /its package\.json has bin, which a data-only package may not have/u],
            [
                { exports: { '.': { require: './index.cjs', default: './index.json' } } },
                /exports names \.\/index\.cjs/u,
            ],
            [{ scripts: { postinstall: 'node -e 1' } }, /its package\.json has scripts/u],
            [{ scripts: { start: 'node -e "console.log(1)"' } }, /its package\.json has scripts/u],
            [{ imports: { '#data': './index.json' } }, /its package\.json has imports/u],
            [{ directories: { bin: './lists' } }, /its package\.json has directories/u],
            [{ gypfile: true }, /its package\.json has gypfile/u],
            [{ binary: { module_name: 'addon' } }, /its package\.json has binary/u],
            [{ type: 'module' }, /its package\.json has type/u],
            [{ module: 'index.json' }, /its package\.json has module/u],
            [{ browser: 'index.json' }, /its package\.json has browser/u],
            [{ dependencies: { left: '1.0.0' } }, /its package\.json has dependencies/u],
        ]) {
            manifest('CC-BY-SA-4.0', extra);
            assert.throws(notices, problem);
        }
        manifest('CC-BY-4.0');
        chmodSync(join(data, 'index.json'), 0o755);
        if (process.platform === 'win32') {
            // Windows has no executable bit: chmod sets no mode bits that lstat reports, so the mode check passes.
            assert.match(notices(), /- data 1\.0\.0: declared `CC-BY-4\.0`/u);
        } else {
            assert.throws(notices, /it ships index\.json as an executable/u);
        }
        chmodSync(join(data, 'index.json'), 0o644);
        for (const name of ['addon.node', 'module.wasm', 'tool', 'index.mjs']) {
            writeFileSync(join(data, name), 'x');
            assert.throws(
                notices,
                new RegExp(`it ships ${name.replace('.', '\\.')}, which is not a data file`, 'u'),
                name,
            );
            rmSync(join(data, name));
        }
        assert.match(notices(), /- data 1\.0\.0: declared `CC-BY-4\.0`/u);

        // Every entry point must name a .json file in the package that parses: Node.js loads anything else as code.
        writeFileSync(join(data, 'index.txt'), 'module.exports = 42;\n');
        writeFileSync(join(data, 'notes.md'), '# notes\n');
        writeFileSync(join(data, 'README'), 'data\n');
        writeFileSync(join(data, 'broken.json.txt'), '{\n');
        for (const [extra, problem] of [
            [{ main: 'index.txt' }, /main names index\.txt, which is not a \.json file/u],
            [{ main: 'notes.md' }, /main names notes\.md, which is not a \.json file/u],
            [{ main: 'README' }, /main names README, which is not a \.json file/u],
            [{ main: 'lists' }, /main names lists, which is not a \.json file/u],
            [{ main: 'missing.json' }, /main names missing\.json, which is not a file in the package/u],
            [{ main: '../index.json' }, /main names \.\.\/index\.json, which is not a file in the package/u],
            [{ exports: './index.txt' }, /exports names \.\/index\.txt, which is not a \.json file/u],
            [
                { exports: { '.': { node: { default: './lists' } } } },
                /exports names \.\/lists, which is not a \.json file/u,
            ],
            [
                { exports: { './*': './lists/*.json' } },
                /exports names \.\/lists\/\*\.json, which is not a \.json file/u,
            ],
        ]) {
            manifest('CC-BY-4.0', extra);
            assert.throws(notices, problem, JSON.stringify(extra));
        }
        manifest('CC-BY-4.0', { exports: { '.': './index.json', './more': { default: './lists/more.json' } } });
        assert.match(notices(), /- data 1\.0\.0: declared `CC-BY-4\.0`/u);
        for (const name of ['index.txt', 'notes.md', 'README', 'broken.json.txt']) {
            rmSync(join(data, name));
        }
        manifest('CC-BY-4.0');

        // Every physical copy of a name and version is checked, though its notice is written once.
        const copy = join(data, 'assets', 'node_modules', 'data');
        mkdirSync(copy, { recursive: true });
        manifest('MIT');
        cpSync(join(data, 'package.json'), join(copy, 'package.json'));
        cpSync(join(data, 'LICENSE'), join(copy, 'LICENSE'));
        assert.equal((notices().match(/- data 1\.0\.0/gu) ?? []).length, 1);
        // Copies must agree on their declared license and on the bytes of their license files.
        writeFileSync(join(copy, 'LICENSE'), 'other MIT text\n');
        assert.throws(notices, /Copies of data 1\.0\.0 differ in their declared license or license files/u);
        cpSync(join(data, 'LICENSE'), join(copy, 'LICENSE'));
        writeFileSync(
            join(copy, 'package.json'),
            JSON.stringify({ name: 'data', version: '1.0.0', license: 'BSD-3-Clause', main: 'index.json' }),
        );
        assert.throws(notices, /Copies of data 1\.0\.0 differ in their declared license or license files/u);
        manifest('CC-BY-4.0');
        cpSync(join(data, 'package.json'), join(copy, 'package.json'));
        cpSync(join(data, 'index.json'), join(copy, 'index.json'));
        writeFileSync(join(copy, 'index.js'), 'module.exports = 1;\n');
        rmSync(join(data, 'assets'), { recursive: true });
        mkdirSync(join(modules, 'other', 'node_modules'), { recursive: true });
        writeFileSync(
            join(modules, 'other', 'package.json'),
            JSON.stringify({ name: 'other', version: '1.0.0', license: 'MIT' }),
        );
        writeFileSync(join(modules, 'other', 'LICENSE'), 'MIT text\n');
        mkdirSync(join(modules, 'other', 'node_modules', 'data'), { recursive: true });
        for (const file of ['package.json', 'index.json', 'LICENSE']) {
            cpSync(join(data, file), join(modules, 'other', 'node_modules', 'data', file));
        }
        assert.match(notices(), /- data 1\.0\.0: declared `CC-BY-4\.0`/u);
        writeFileSync(join(modules, 'other', 'node_modules', 'data', 'index.js'), 'module.exports = 1;\n');
        assert.throws(notices, /data 1\.0\.0 is not data-only: it ships index\.js, which is not a data file/u);
        rmSync(join(modules, 'other'), { recursive: true });

        // Contents, not names, decide what is data: executable formats, binary bytes and broken JSON are refused.
        for (const [name, bytes, problem] of [
            [
                'payload.txt',
                Buffer.from([0x00, 0x61, 0x73, 0x6d, 0x01, 0x00, 0x00, 0x00]),
                /payload\.txt, which is WebAssembly code/u,
            ],
            ['notes.md', Buffer.from([0x7f, 0x45, 0x4c, 0x46, 0x02, 0x01]), /notes\.md, which is ELF code/u],
            ['table.csv', Buffer.from('MZ\u0090\u0000'), /table\.csv, which is PE code/u],
            ['list.json', Buffer.from([0xcf, 0xfa, 0xed, 0xfe, 0x07]), /list\.json, which is Mach-O code/u],
            ['run.txt', Buffer.from('#!/bin/sh\necho 1\n'), /run\.txt, which is script \(#!\) code/u],
            ['latin.txt', Buffer.from([0x63, 0x61, 0x66, 0xe9]), /latin\.txt, which is not UTF-8 text/u],
            ['nul.txt', Buffer.from('a\u0000b'), /nul\.txt, which holds a NUL byte/u],
            ['broken.json', Buffer.from('{"a":'), /broken\.json, which is not JSON/u],
        ]) {
            writeFileSync(join(data, name), bytes);
            assert.throws(notices, problem, name);
            rmSync(join(data, name));
        }

        // A nested package.json is refused in a data-only package, whatever entry point it names.
        for (const nested of [{ main: 'more.json' }, { main: 'index.txt' }]) {
            writeFileSync(join(data, 'lists', 'package.json'), JSON.stringify(nested));
            assert.throws(notices, /it ships lists\/package\.json, a nested package\.json/u, JSON.stringify(nested));
        }
        rmSync(join(data, 'lists', 'package.json'));

        // An Unlicense package whose text is in UNLICENSE goes through end to end.
        const free = join(modules, 'free');
        mkdirSync(free);
        writeFileSync(
            join(free, 'package.json'),
            JSON.stringify({ name: 'free', version: '1.0.0', license: 'Unlicense' }),
        );
        writeFileSync(join(free, 'index.js'), 'module.exports = 1;\n');
        writeFileSync(
            join(free, 'UNLICENSE'),
            'This is free and unencumbered software released into the public domain.\n',
        );
        assert.match(
            notices(),
            /- free 1\.0\.0: declared `Unlicense`; selected `Unlicense`; licenses\/[0-9a-f]{64}\.txt \(UNLICENSE, /u,
        );
        rmSync(free, { recursive: true });

        // A node_modules directory anywhere in a data-only package is refused.
        mkdirSync(join(data, 'assets', 'node_modules', 'helper'), { recursive: true });
        writeFileSync(
            join(data, 'assets', 'node_modules', 'helper', 'package.json'),
            JSON.stringify({ name: 'helper', version: '1.0.0', license: 'MIT' }),
        );
        writeFileSync(join(data, 'assets', 'node_modules', 'helper', 'index.js'), 'module.exports = 1;\n');
        writeFileSync(join(data, 'assets', 'node_modules', 'helper', 'LICENSE'), 'MIT text\n');
        assert.throws(notices, /it has a node_modules directory, assets\/node_modules/u);
        // And under any license, a package in such a directory is found and checked like any other.
        manifest('MIT');
        assert.match(notices(), /- helper 1\.0\.0: declared `MIT`/u);
        writeFileSync(
            join(data, 'assets', 'node_modules', 'helper', 'package.json'),
            JSON.stringify({ name: 'helper', version: '1.0.0', license: 'GPL-3.0-only' }),
        );
        assert.throws(notices, /Denied license GPL-3\.0-only: helper 1\.0\.0/u);
        rmSync(join(data, 'assets'), { recursive: true });
        mkdirSync(join(modules, 'stray'));
        writeFileSync(join(modules, 'stray', 'index.js'), 'module.exports = 1;\n');
        assert.throws(notices, /stray is in a node_modules directory but is not a package/u);
        rmSync(join(modules, 'stray'), { recursive: true });

        // Compound expressions are evaluated: OR takes any allowed branch, AND needs every part, code licenses first.
        for (const [license, selected] of [
            ['CC-BY-4.0 AND MIT', 'CC-BY-4.0, MIT'],
            ['CC-BY-4.0 OR CC-BY-SA-4.0', 'CC-BY-4.0'],
            ['CC-BY-SA-4.0 OR MIT', 'MIT'],
            ['MIT OR CC-BY-NC-4.0', 'MIT'],
            ['(CC-BY-4.0 OR GPL-3.0-only) AND ISC', 'CC-BY-4.0, ISC'],
        ]) {
            manifest(license);
            const escaped = selected.replace(/[.()]/gu, '\\$&');
            assert.match(
                notices(),
                new RegExp(`- data 1\\.0\\.0: declared \`[^\`]+\`; selected \`${escaped}\``, 'u'),
                license,
            );
        }
        for (const [license, problem] of [
            [
                'CC-BY-4.0 AND GPL-3.0-only',
                /CC-BY-4\.0 AND GPL-3\.0-only has no allowed choice: data 1\.0\.0 \(Denied license GPL-3\.0-only/u,
            ],
            ['CC-BY-4.0 WITH LLVM-exception', /Unknown license exception LLVM-exception: data 1\.0\.0/u],
            [
                'CC-BY-NC-4.0 OR CC-BY-ND-4.0',
                /has no allowed choice: data 1\.0\.0 \(Unknown license CC-BY-NC-4\.0: data 1\.0\.0; Unknown license CC-BY-ND-4\.0/u,
            ],
            ['MIT AND', /License expression does not parse and has no approved selection: MIT AND: data 1\.0\.0/u],
        ]) {
            manifest(license);
            assert.throws(notices, problem, license);
        }
        // With code in the package, AND with a content-only license is refused and OR falls back to the code license.
        writeFileSync(join(data, 'index.js'), 'module.exports = [];\n');
        manifest('CC-BY-4.0 AND MIT');
        assert.throws(notices, /has no allowed choice: data 1\.0\.0 \(License CC-BY-4\.0 is allowed for data only/u);
        manifest('CC-BY-4.0 OR MIT');
        assert.match(notices(), /- data 1\.0\.0: declared `CC-BY-4\.0 OR MIT`; selected `MIT`/u);
        rmSync(join(data, 'index.js'));

        // A package with no license file that the policy keeps texts for: the kept texts, checked against PROVENANCE.json.
        rmSync(data, { recursive: true });
        const exceptions = join(modules, 'spdx-exceptions');
        mkdirSync(exceptions, { recursive: true });
        writeFileSync(
            join(exceptions, 'package.json'),
            JSON.stringify({ name: 'spdx-exceptions', version: '2.5.0', license: 'CC-BY-3.0' }),
        );
        writeFileSync(join(exceptions, 'index.json'), '[]\n');
        const text = notices();
        assert.match(
            text,
            /- spdx-exceptions 2\.5\.0: declared `CC-BY-3\.0`; selected `CC-BY-3\.0`; licenses\/[0-9a-f]{64}\.txt \(kept CC-BY-3\.0\.txt from https:\/\/raw\.githubusercontent\.com\/spdx\/license-list-data\//u,
        );
        assert.equal(keptLicenseFiles('spdx-license-ids@3.0.24').length, 2);
        writeFileSync(
            join(exceptions, 'package.json'),
            JSON.stringify({ name: 'spdx-exceptions', version: '2.6.0', license: 'CC-BY-3.0' }),
        );
        assert.throws(
            notices,
            /kept license texts are for spdx-exceptions@2\.5\.0, and spdx-exceptions@2\.6\.0 is installed/u,
        );
        const kept = join(directory, 'kept');
        cpSync(join(root, 'release/licenses/kept'), kept, { recursive: true });
        writeFileSync(join(kept, 'spdx-exceptions@2.5.0', 'README.md'), 'changed\n');
        assert.throws(() => keptLicenseFiles('spdx-exceptions@2.5.0', kept), /does not have its recorded SHA-256/u);
        writeFileSync(join(kept, 'spdx-exceptions@2.5.0', 'extra.txt'), 'x\n');
        assert.throws(
            () => keptLicenseFiles('spdx-exceptions@2.5.0', kept),
            /not the ones licenses\/kept\/PROVENANCE\.json lists/u,
        );
    } finally {
        rmSync(directory, { recursive: true, force: true });
    }
});

test('data-only problems name package paths with / on every platform', () => {
    assert.equal(packagePath('C:\\pkg', 'C:\\pkg\\lists\\index.js', win32), 'lists/index.js');
    assert.equal(packagePath('/pkg', '/pkg/lists/index.js', posix), 'lists/index.js');
    const directory = temporary('win32-walk');
    try {
        mkdirSync(join(directory, 'lists', 'deep'), { recursive: true });
        writeFileSync(join(directory, 'lists', 'deep', 'index.js'), 'module.exports = 1;\n');
        mkdirSync(join(directory, 'assets', 'node_modules'), { recursive: true });
        // The walker as it runs on Windows: relative paths come back with backslashes.
        // Host paths are written the Windows way (C:\\... stays as it is, /tmp/... becomes \\tmp\\...) and compared by
        // path.win32, so the test behaves the same on every OS.
        const windowsLike = {
            relative: (from, to) => win32.relative(from.replaceAll('/', '\\'), to.replaceAll('/', '\\')),
            sep: win32.sep,
        };
        const problems = dataOnlyProblems(directory, { name: 'data', version: '1.0.0' }, {}, windowsLike);
        assert.deepEqual(problems, [
            'it has a node_modules directory, assets/node_modules',
            'it ships lists/deep/index.js, which is not a data file',
        ]);
    } finally {
        rmSync(directory, { recursive: true, force: true });
    }
});

test('data-only names are compared without regard to case', () => {
    const directory = temporary('case-walk');
    try {
        function problemsWith(files) {
            rmSync(directory, { recursive: true, force: true });
            for (const [file, text] of Object.entries(files)) {
                mkdirSync(join(directory, file, '..'), { recursive: true });
                writeFileSync(join(directory, file), text);
            }
            return dataOnlyProblems(directory, { name: 'data', version: '1.0.0' });
        }
        assert.deepEqual(problemsWith({ 'index.json': '[]', 'lists/Package.json': '{}' }), [
            'it ships lists/Package.json, a nested package.json',
        ]);
        assert.deepEqual(problemsWith({ 'index.json': '[]', 'Node_Modules/x/a.json': '{}' }), [
            'it has a node_modules directory, Node_Modules',
        ]);
        assert.deepEqual(problemsWith({ 'index.json': '[]', '.BIN/a.json': '{}' }), ['it has a .bin directory, .BIN']);
        assert.deepEqual(
            problemsWith({ LICENSE: 'x', Copying: 'x', UNLICENSE: 'x', notice: 'x', 'a.json': '[]', 'b.Md': 'x' }),
            [],
        );
        assert.deepEqual(problemsWith({ 'a.JS': 'x' }), ['it ships a.JS, which is not a data file']);
        // Node.js's loader matches extensions exactly: index.JSON is JavaScript to it.
        assert.deepEqual(problemsWith({ 'index.JSON': '{}' }), [
            'it ships index.JSON, whose .json extension is not lowercase (Node.js loads it as JavaScript)',
        ]);
        assert.deepEqual(dataOnlyProblems(directory, { name: 'data', version: '1.0.0', main: 'index.JSON' }), [
            'it ships index.JSON, whose .json extension is not lowercase (Node.js loads it as JavaScript)',
            'its package.json main names index.JSON, which is not a .json file',
        ]);
        // Names that differ only by case: one file on Windows and macOS, so the listing is mocked there; the real
        // file system is used too when the temporary directory tells case apart.
        problemsWith({ 'Data.json': '[]' });
        function withTwin(path, options) {
            const entries = readdirSync(path, options);
            const twin = entries.find((entry) => entry.name === 'Data.json');
            return twin === undefined
                ? entries
                : [...entries, Object.assign(Object.create(twin), { name: 'data.json' })];
        }
        assert.deepEqual(dataOnlyProblems(directory, { name: 'data', version: '1.0.0' }, {}, undefined, withTwin), [
            'it ships Data.json and data.json, whose names differ only by case',
        ]);
        writeFileSync(join(directory, 'probe'), '');
        if (!existsSync(join(directory, 'PROBE'))) {
            assert.deepEqual(problemsWith({ 'data.json': '[]', 'Data.json': '[]' }), [
                'it ships Data.json and data.json, whose names differ only by case',
            ]);
        }
        // A file in a directory named NODE_MODULES is found as a package and checked like any other.
        rmSync(directory, { recursive: true, force: true });
        const modules = join(directory, 'node_modules');
        mkdirSync(join(modules, 'outer', 'assets', 'NODE_MODULES', 'inner'), { recursive: true });
        mkdirSync(join(modules, 'outer', 'Node_Modules', 'root'), { recursive: true });
        writeFileSync(join(modules, 'outer', 'package.json'), JSON.stringify({ name: 'outer', version: '1.0.0' }));
        writeFileSync(join(modules, 'outer', 'Node_Modules', 'root', 'PACKAGE.JSON'), '{}');
        writeFileSync(
            join(modules, 'outer', 'assets', 'NODE_MODULES', 'inner', 'package.json'),
            JSON.stringify({ name: 'inner', version: '1.0.0' }),
        );
        assert.deepEqual(
            installedPackages(modules).map((path) => packagePath(modules, path)),
            ['outer', 'outer/Node_Modules/root', 'outer/assets/NODE_MODULES/inner'],
        );
    } finally {
        rmSync(directory, { recursive: true, force: true });
    }
});

test('license selection vectors hold under the release and the native front policies', () => {
    const vectors = JSON.parse(readFileSync(join(root, 'release/license-selection-vectors.json'), 'utf8')).vectors;
    const policies = {
        release: JSON.parse(readFileSync(join(root, 'release/license-policy.json'), 'utf8')),
        native: JSON.parse(readFileSync(join(root, 'native-cli/qualification/license-policy.json'), 'utf8')),
    };
    let checked = 0;
    for (const vector of vectors) {
        for (const [name, policy] of Object.entries(policies)) {
            const expected = vector[name];
            if (expected === undefined) {
                continue;
            }
            // The release passes an inspection of the package; the native front's generate-notices.mjs passes none.
            function select() {
                if (name === 'native') {
                    return selectLicenses(vector.expression, policy, 'component');
                }
                return selectLicenses(vector.expression, policy, 'component', {
                    codeIn: () => (vector.dataOnly === true ? [] : ['it ships index.js, which is not a data file']),
                });
            }
            if (Array.isArray(expected)) {
                assert.deepEqual(select(), expected, `${name}: ${vector.expression}`);
            } else {
                assert.throws(select, new RegExp(expected.error, 'u'), `${name}: ${vector.expression}`);
            }
            checked += 1;
        }
    }
    assert.ok(checked >= 30);
    // Every expression a policy lists selects, when evaluated, what it lists.
    for (const [name, policy] of Object.entries(policies)) {
        for (const [expression, listed] of Object.entries(policy.selections)) {
            assert.deepEqual(selectLicenses(expression, policy, 'listed'), listed, `${name}: ${expression}`);
        }
    }
});

/**
 * Evaluates a workflow `if:` that is a conjunction of `github.<path> == <literal>` terms (the only form the publish
 * guard uses) against a `github` context; anything else is refused, so the guard cannot grow untested.
 */
function evaluateGuard(expression, github) {
    const body = expression
        .trim()
        .replace(/^\$\{\{/u, '')
        .replace(/\}\}$/u, '');
    return body.split('&&').every((term) => {
        const match = /^\s*github\.([\w.]+) == ('[^']*'|true|false)\s*$/u.exec(term);
        if (match === null) {
            throw new Error(`Unsupported guard term: ${term}`);
        }
        const actual = match[1].split('.').reduce((value, key) => value?.[key], github);
        const expected = match[2].startsWith("'") ? match[2].slice(1, -1) : match[2] === 'true';
        return actual === expected;
    });
}

test('a tag builds nothing: it publishes the archives of the mint run its pins name, checked against the pins', () => {
    const workflow = YAML.parse(readFileSync(join(root, '.github/workflows/release.yml'), 'utf8'));
    function onTag(job) {
        return !/github\.event_name == 'workflow_dispatch'/u.test(job.if ?? '');
    }
    const tagJobs = Object.entries(workflow.jobs)
        .filter(([, job]) => onTag(job))
        .map(([name]) => name)
        .sort();
    assert.deepEqual(tagJobs, ['npm', 'packages', 'publish', 'published-archives', 'verify']);
    // The package managers are updated only from a verified release, from the committed pins, with no build.
    assert.deepEqual(workflow.jobs.packages.needs, 'verify');
    assert.ok(workflow.jobs.packages.steps.some((step) => step.run?.includes('release/write-package-manifests.mjs')));
    assert.ok(!workflow.jobs.packages.steps.some((step) => step.run?.includes('build-cli-archive.mjs')));
    // The npm packages too: from the verified release's own archives, which npm-packages.mjs checks against the pins.
    const npm = workflow.jobs.npm;
    assert.deepEqual(npm.needs, 'verify');
    assert.equal(npm.environment, 'npm');
    const downloadAt = npm.steps.findIndex((step) => step.run?.includes('gh release download "$GITHUB_REF_NAME"'));
    const publishAt = npm.steps.findIndex((step) =>
        /node release\/npm-packages\.mjs .*--pack .*--publish --provenance/su.test(step.run ?? ''),
    );
    assert.ok(downloadAt !== -1 && publishAt > downloadAt, 'npm publishes the downloaded release archives');
    assert.ok(!npm.steps.some((step) => step.run?.includes('build-cli-archive.mjs')), 'npm builds no archive');
    assert.ok(!npm.steps.some((step) => /NODE_AUTH_TOKEN|NPM_TOKEN|secrets\./u.test(JSON.stringify(step))), 'no token');
    for (const step of npm.steps.slice(1)) {
        assert.equal(
            step.if,
            "${{ vars.NPM_PUBLISH == 'true' }}",
            `${step.name ?? step.uses} runs only with NPM_PUBLISH`,
        );
    }
    for (const name of ['published-archives', 'publish']) {
        const steps = workflow.jobs[name].steps;
        const download = steps.findIndex((step) => step.uses?.startsWith('actions/download-artifact@'));
        assert.notEqual(download, -1, name);
        assert.equal(steps[download].with['run-id'] !== undefined && steps[download].with.pattern, 'archive-*', name);
        const verify = steps.findIndex((step) =>
            step.run?.includes('release/pins.mjs verify --artifacts release-build --release --tag'),
        );
        assert.ok(verify > download, `${name} checks the fetched archives against the pins`);
        assert.ok(!steps.some((step) => step.run?.includes('build-cli-archive.mjs')), `${name} builds no archive`);
    }
    const publishSteps = workflow.jobs.publish.steps;
    const verifyAt = publishSteps.findIndex((step) => step.run?.includes('release/pins.mjs verify'));
    const createAt = publishSteps.findIndex((step) => step.run?.includes('gh release create'));
    assert.ok(verifyAt < createAt, 'the pins are checked before anything is published');
});

test('a native (Windows, macOS) archive whose two builds differed is accepted with its first build; Linux is not', () => {
    for (const platform of ['win32-x64', 'darwin-arm64']) {
        assert.equal(acceptedBuildResult(platform, { result: 'native-builds-differ' }), true, platform);
    }
    for (const platform of ['linux-x64', 'linux-arm64']) {
        assert.equal(acceptedBuildResult(platform, { result: 'native-builds-differ' }), false, platform);
        assert.equal(acceptedBuildResult(platform, { result: 'byte-identical' }), true, platform);
    }
});

test('the release workflow pins every action, and only its publish job and the jobs that fetch a mint, can write or read actions', () => {
    const workflow = YAML.parse(readFileSync(join(root, '.github/workflows/release.yml'), 'utf8'));
    assert.deepEqual(workflow.permissions, { contents: 'read' });
    assert.deepEqual(Object.keys(workflow.on).sort(), ['push', 'workflow_dispatch']);
    // A release candidate tag is a canary: release-canary.yml publishes it, never this workflow.
    assert.deepEqual(workflow.on.push.tags, ['v*', '!v*-rc.*']);
    for (const [name, job] of Object.entries(workflow.jobs)) {
        if (name === 'publish') {
            // actions: read fetches the mint run's archive artifacts; id-token and attestations sign their provenance.
            assert.deepEqual(job.permissions, {
                contents: 'write',
                actions: 'read',
                'id-token': 'write',
                attestations: 'write',
            });
            const publishes = evaluateGuard.bind(undefined, job.if);
            const tag = {
                event_name: 'push',
                repository: 'erden-sh/erden',
                event: { repository: { private: false } },
            };
            assert.equal(publishes(tag), true);
            assert.equal(
                publishes({ ...tag, event: { repository: { private: true } } }),
                false,
                'the private repository',
            );
            assert.equal(publishes({ ...tag, repository: 'someone/erden' }), false, 'a fork');
            assert.equal(publishes({ ...tag, event_name: 'workflow_dispatch' }), false, 'a mint');
        } else if (name === 'archive') {
            // It fetches the engine mint's binaries and attests the provenance of the archive it builds.
            assert.deepEqual(
                job.permissions,
                { contents: 'read', actions: 'read', 'id-token': 'write', attestations: 'write' },
                name,
            );
        } else if (name === 'published-archives') {
            // It fetches the mint's archives; nothing more.
            assert.deepEqual(job.permissions, { contents: 'read', actions: 'read' }, name);
        } else if (name === 'npm') {
            // id-token is npm trusted publishing's OIDC token, which also signs the packages' provenance.
            assert.deepEqual(job.permissions, { contents: 'read', 'id-token': 'write' }, name);
        } else {
            assert.equal(job.permissions, undefined, `${name} must not raise permissions`);
        }
        if (typeof job.uses === 'string') {
            assert.match(job.uses, /^\.\/\.github\/workflows\/[a-z-]+\.yml$/u, name);
        }
        for (const step of job.steps ?? []) {
            if (step.uses !== undefined) {
                assert.match(step.uses, /^[\w.-]+\/[\w.-]+@[0-9a-f]{40}$/u, `${name}: ${step.uses}`);
            }
        }
    }
    for (const engine of ['reasoner-build.yml', 'shacl-build.yml']) {
        const called = YAML.parse(readFileSync(join(root, '.github/workflows', engine), 'utf8'));
        assert.equal(called.on.workflow_call.inputs.commit.type, 'string', engine);
    }
});

test('a canary tag publishes the pinned mint archives as a prerelease that is never the latest release', () => {
    const workflow = YAML.parse(readFileSync(join(root, '.github/workflows/release-canary.yml'), 'utf8'));
    const stable = YAML.parse(readFileSync(join(root, '.github/workflows/release.yml'), 'utf8'));
    assert.deepEqual(workflow.permissions, { contents: 'read' });
    assert.deepEqual(Object.keys(workflow.on), ['push']);
    assert.deepEqual(workflow.on.push.tags, ['v*-rc.*']);
    assert.deepEqual(Object.keys(workflow.jobs).sort(), ['publish', 'published-archives', 'verify']);
    // The canary's fetch-and-check steps are the stable release's, step for step, after its tag check.
    for (const name of ['published-archives', 'publish']) {
        const steps = workflow.jobs[name].steps;
        const download = steps.findIndex((step) => step.uses?.startsWith('actions/download-artifact@'));
        assert.notEqual(download, -1, name);
        assert.equal(steps[download].with.pattern, 'archive-*', name);
        assert.ok(steps[download].with['run-id'] !== undefined, name);
        const verify = steps.findIndex((step) =>
            step.run?.includes('release/pins.mjs verify --artifacts release-build --release --tag'),
        );
        assert.ok(verify > download, `${name} checks the fetched archives against the pins`);
        assert.ok(!steps.some((step) => step.run?.includes('build-cli-archive.mjs')), `${name} builds no archive`);
        const stableSteps = stable.jobs[name].steps.filter((step) => step.uses !== undefined).map((step) => step.uses);
        const canarySteps = steps.filter((step) => step.uses !== undefined).map((step) => step.uses);
        assert.deepEqual(canarySteps, stableSteps, `${name} pins the same actions as the stable release`);
    }
    assert.match(workflow.jobs['published-archives'].steps[0].run, /\^v\[0-9\]\+/u);
    // The stable release refuses any tag but v<x.y.z>, whatever its trigger lets through.
    assert.match(stable.jobs['published-archives'].steps[0].run, /=~ \^v\[0-9\]\+\\\.\[0-9\]\+\\\.\[0-9\]\+\$ \]\]/u);
    const publish = workflow.jobs.publish;
    assert.deepEqual(publish.permissions, {
        contents: 'write',
        actions: 'read',
        'id-token': 'write',
        attestations: 'write',
    });
    assert.deepEqual(workflow.jobs['published-archives'].permissions, { contents: 'read', actions: 'read' });
    const publishes = evaluateGuard.bind(undefined, publish.if);
    const tag = { event_name: 'push', repository: 'erden-sh/erden', event: { repository: { private: false } } };
    assert.equal(publishes(tag), true);
    assert.equal(publishes({ ...tag, event: { repository: { private: true } } }), false, 'the private repository');
    assert.equal(publishes({ ...tag, repository: 'someone/erden' }), false, 'a fork');
    const create = publish.steps.find((step) => step.run?.includes('gh release create'));
    assert.match(create.run, /gh release create "\$GITHUB_REF_NAME" --draft --prerelease --latest=false --verify-tag/u);
    assert.match(create.run, /gh release edit "\$GITHUB_REF_NAME" --draft=false --prerelease --latest=false/u);
    const verifyAt = publish.steps.findIndex((step) => step.run?.includes('release/pins.mjs verify'));
    assert.ok(verifyAt < publish.steps.indexOf(create), 'the pins are checked before anything is published');
    assert.equal(workflow.jobs.verify.uses, './.github/workflows/verify-release.yml');
    for (const job of Object.values(workflow.jobs)) {
        for (const step of job.steps ?? []) {
            if (step.uses !== undefined) {
                assert.match(step.uses, /^[\w.-]+\/[\w.-]+@[0-9a-f]{40}$/u, step.uses);
            }
        }
    }
});

test('the Homebrew formula and the Scoop manifest name the pinned archives', async () => {
    const { homebrewFormula, scoopManifest } = await import('../../release/write-package-manifests.mjs');
    const records = Object.fromEntries(Object.keys(RELEASE_PLATFORMS).map((platform) => [platform, record(platform)]));
    const pins = pinsOf(records, { mintRunId: 1 });
    const formula = homebrewFormula(pins);
    for (const platform of ['darwin-arm64', 'linux-arm64', 'linux-x64']) {
        // The .tar.xz, which Homebrew extracts (with xz, which it installs where it is missing).
        const pin = pins.xzArchives[platform];
        assert.ok(pin.file.endsWith('.tar.xz'), platform);
        assert.ok(
            formula.includes(
                `url "https://github.com/erden-sh/erden/releases/download/v1.0.0/${pin.file}"\n      sha256 "${pin.sha256.slice(7)}"`,
            ),
            platform,
        );
    }
    assert.doesNotMatch(formula, /musl|win32/u);
    assert.doesNotMatch(formula, /^  version /mu, 'Homebrew reads the version from the URL');
    assert.match(formula, /generate_completions_from_executable\(bin\/"erden", "completions"/u);
    const manifest = JSON.parse(scoopManifest(pins));
    assert.equal(manifest.version, '1.0.0');
    assert.deepEqual(manifest.architecture['64bit'], {
        url: 'https://github.com/erden-sh/erden/releases/download/v1.0.0/erden-1.0.0-win32-x64.zip',
        hash: pins.archives['win32-x64'].sha256.slice(7),
        extract_dir: 'erden-1.0.0-win32-x64',
    });
    assert.deepEqual(manifest.bin, ['bin\\erden.cmd', 'bin\\den.cmd'], 'an archive from before the single executable');
    assert.equal(pins.layout, undefined);
    const single = pinsOf(
        Object.fromEntries(
            Object.entries(records).map(([platform, value]) => [platform, { ...value, singleExecutable: {} }]),
        ),
        { mintRunId: 1 },
    );
    assert.equal(single.layout, 'single-executable');
    assert.deepEqual(JSON.parse(scoopManifest(single)).bin, ['bin\\erden.exe', 'bin\\den.cmd']);
    assert.throws(
        () => pinsOf({ ...records, 'linux-x64': { ...records['linux-x64'], singleExecutable: {} } }),
        /disagree on the archive layout/u,
    );
    const { xzArchives: _xz, ...gzOnly } = pins;
    assert.match(homebrewFormula(gzOnly), /linux-x64\.tar\.gz"/u, 'a release without .tar.xz archives keeps .tar.gz');
    assert.equal(manifest.autoupdate.architecture['64bit'].hash.url, '$baseurl/SHA256SUMS');
    const { 'linux-arm64': _, ...partial } = pins.archives;
    assert.throws(() => homebrewFormula({ ...pins, archives: partial }), /has no linux-arm64 archive/u);
});

test(
    "the smoke's native check runs where a hand-off to the Node.js CLI fails",
    { skip: process.platform === 'win32' },
    (context) => {
        const work = mkdtempSync(join(tmpdir(), 'erden-unreachable-node-'));
        context.after(() => rmSync(work, { recursive: true, force: true }));
        const tree = join(work, 'tree');
        mkdirSync(join(tree, 'bin'), { recursive: true });
        mkdirSync(join(tree, 'lib', 'node_modules'), { recursive: true });
        writeFileSync(join(tree, 'bin', 'erden'), 'front\n', { mode: 0o755 });
        writeFileSync(join(tree, 'lib', 'erden-node'), 'single executable\n', { mode: 0o755 });
        writeFileSync(join(tree, 'lib', 'node_modules', 'kept.txt'), 'kept\n');
        symlinkSync('kept.txt', join(tree, 'lib', 'node_modules', 'link'));

        const copy = unreachableNodeTree(tree, work);
        // The tree itself is untouched, and the copy keeps everything but lib/erden-node, links as links.
        assert.equal(readFileSync(join(tree, 'lib', 'erden-node'), 'utf8'), 'single executable\n');
        assert.equal(readFileSync(join(copy, 'bin', 'erden'), 'utf8'), 'front\n');
        assert.equal(readFileSync(join(copy, 'lib', 'node_modules', 'link'), 'utf8'), 'kept\n');
        const ran = spawnSync(join(copy, 'lib', 'erden-node'), ['check', '--json'], { encoding: 'utf8' });
        assert.equal(ran.status, UNREACHABLE_NODE_STATUS);
        assert.equal(ran.stdout, '');
        assert.match(ran.stderr, /the front handed the command off/u);
    },
);

test("a release build's container gets a CPU cap and runs at the lowest priority", () => {
    assert.equal(builderCpus({}, 32), '4');
    assert.equal(builderCpus({}, 2), '2');
    assert.equal(builderCpus({ ERDEN_BUILDER_CPUS: '' }, 8), '4');
    assert.equal(builderCpus({ ERDEN_BUILDER_CPUS: '1.5' }, 8), '1.5');
    for (const value of ['0', '-1', 'four', '1e3']) {
        assert.throws(() => builderCpus({ ERDEN_BUILDER_CPUS: value }, 8), /positive number of CPUs/u);
    }
    assert.deepEqual(nicedShell('cargo build'), ['nice', '-n', '19', 'sh', '-c', 'cargo build']);
});

test("a release's notes carry its version notes, and a canary's leave out the channels it is not published on", () => {
    const directory = temporary('version-notes');
    try {
        writeFileSync(join(directory, '0.9.0.md'), '## Next\n\n- More.\n\n');
        assert.equal(versionNotes('0.9.0', directory), '## Next\n\n- More.\n\n');
        assert.equal(versionNotes('0.9.0-rc.2', directory), '## Next\n\n- More.\n\n');
        assert.equal(versionNotes('0.9.1', directory), undefined);
        assert.throws(() => versionNotes('0.9.0-beta', directory), /Not a release or canary version/u);
        const pins = { node: '26.15.1', sourceCommit: 'c'.repeat(40) };
        const stable = releaseNotes({ ...pins, version: '0.9.0' }, versionNotes('0.9.0', directory));
        assert.match(
            stable,
            /own machine is what you can do with this release today\.\n\n## Next\n\n- More\.\n\n## Install\n/u,
        );
        assert.match(stable, /pnpm add -D @erden-sh\/cli@0\.9\.0\n/u);
        const canary = releaseNotes({ ...pins, version: '0.9.0-rc.2' }, versionNotes('0.9.0-rc.2', directory));
        assert.match(canary, /## Next\n\n- More\.\n\n## Install\n/u);
        assert.match(canary, /releases\/download\/v0\.9\.0-rc\.2\/install\.sh/u);
        assert.doesNotMatch(canary, /npm/u);
        assert.doesNotMatch(releaseNotes({ ...pins, version: '0.9.1' }, undefined), /## Next/u);
    } finally {
        rmSync(directory, { recursive: true, force: true });
    }
});

test('the 0.4.0 notes exist for its canaries and its release', () => {
    assert.match(versionNotes('0.4.0-rc.1') ?? '', /^## What's new in 0\.4\.0\n[\s\S]*\n## Next\n/u);
});
