import assert from 'node:assert/strict';
import {
    chmodSync,
    existsSync,
    mkdirSync,
    mkdtempSync,
    readFileSync,
    readdirSync,
    rmSync,
    writeFileSync,
} from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { test } from 'node:test';

import {
    cacheKey,
    entryDirectory,
    hostTarget,
    inputPaths,
    restoreEntry,
    sha256File,
    storeEntry,
    verifyEntry,
} from '../engine-cache.mjs';

const KEY_PARTS = {
    engine: 'reasoner',
    variant: 'gnu',
    target: 'x86_64-unknown-linux-gnu',
    inputs: { 'reasoner/Cargo.lock': 'aaa', 'reasoner/erden-reasoner': 'bbb' },
    builderImage: 'rust@sha256:111',
};

function scratch() {
    return mkdtempSync(join(tmpdir(), 'engine-cache-test-'));
}

test('the key is stable, and changes with each input, the builder image, the target and the variant', function () {
    const key = cacheKey(KEY_PARTS);
    assert.match(key, /^[0-9a-f]{64}$/u);
    assert.equal(
        cacheKey({ ...KEY_PARTS, inputs: { 'reasoner/erden-reasoner': 'bbb', 'reasoner/Cargo.lock': 'aaa' } }),
        key,
    );
    for (const change of [
        { inputs: { ...KEY_PARTS.inputs, 'reasoner/Cargo.lock': 'ccc' } },
        { builderImage: 'rust@sha256:222' },
        { target: 'aarch64-unknown-linux-gnu' },
        { variant: 'musl' },
        { engine: 'shacl' },
    ]) {
        assert.notEqual(cacheKey({ ...KEY_PARTS, ...change }), key, JSON.stringify(change));
    }
});

test('the inputs name the crate, the manifest, the lock, the toolchain, the build scripts and the pins', function () {
    assert.deepEqual(inputPaths('shacl'), [
        'shacl/erden-shacl',
        'shacl/Cargo.toml',
        'shacl/Cargo.lock',
        'shacl/rust-toolchain.toml',
        'shacl/qualification/verify-binary-reproducible.mjs',
        'shacl/qualification/build-from-source.mjs',
        'shacl/distribution/src/artifacts.js',
    ]);
});

test('host targets follow the architecture and refuse other platforms', function () {
    assert.equal(hostTarget('gnu', 'linux', 'x64'), 'x86_64-unknown-linux-gnu');
    assert.equal(hostTarget('musl', 'linux', 'arm64'), 'aarch64-unknown-linux-musl');
    assert.throws(() => hostTarget('gnu', 'darwin', 'arm64'), /Linux x64 and arm64/u);
});

test('an entry is stored atomically, verified and restored with its modes', function () {
    const root = scratch();
    const base = scratch();
    const target = scratch();
    try {
        mkdirSync(join(base, 'reasoner/source-build/t'), { recursive: true });
        writeFileSync(join(base, 'reasoner/source-build/t/erden-reasoner'), 'binary');
        chmodSync(join(base, 'reasoner/source-build/t/erden-reasoner'), 0o755);
        writeFileSync(join(base, 'reasoner/source-build/t.json'), '{}');
        const files = ['reasoner/source-build/t/erden-reasoner', 'reasoner/source-build/t.json'];
        const entry = storeEntry({ root, engine: 'reasoner', key: 'k1', base, files });
        assert.equal(entry, entryDirectory(root, 'reasoner', 'k1'));
        assert.deepEqual(
            readdirSync(join(root, 'reasoner')).filter((name) => name.startsWith('.tmp-')),
            [],
        );
        // A second store keeps the first entry.
        writeFileSync(join(base, 'reasoner/source-build/t.json'), '{"changed":true}');
        storeEntry({ root, engine: 'reasoner', key: 'k1', base, files });
        assert.equal(readFileSync(join(entry, 'files/reasoner/source-build/t.json'), 'utf8'), '{}');
        const manifest = restoreEntry({ entry, base: target });
        assert.deepEqual(Object.keys(manifest.files).sort(), [...files].sort());
        assert.equal(readFileSync(join(target, files[0]), 'utf8'), 'binary');
        assert.equal(sha256File(join(target, files[0])), manifest.files[files[0]]);
        assert.ok(existsSync(join(target, files[1])));
    } finally {
        for (const directory of [root, base, target]) {
            rmSync(directory, { recursive: true, force: true });
        }
    }
});

test('a corrupt entry is a hard error that names the entry and how to drop it', function () {
    const root = scratch();
    const base = scratch();
    try {
        writeFileSync(join(base, 'bin'), 'binary');
        const entry = storeEntry({ root, engine: 'shacl', key: 'k2', base, files: ['bin'] });
        verifyEntry(entry);
        writeFileSync(join(entry, 'files/bin'), 'tampered');
        assert.throws(
            () => verifyEntry(entry),
            (error) => error.message.includes(entry) && /delete the directory/u.test(error.message),
        );
        assert.throws(() => restoreEntry({ entry, base }), /does not match its recorded digest/u);
    } finally {
        for (const directory of [root, base]) {
            rmSync(directory, { recursive: true, force: true });
        }
    }
});
