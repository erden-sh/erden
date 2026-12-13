import assert from 'node:assert/strict';
import { test } from 'node:test';

import { skippedNativeCliSources, staleNativeCliSources } from '../generate-native-cli.mjs';

// The native front's and the native gate's generated Rust sources (the recovery catalog, the help text, the empty
// lock, the engine pins and the session texts) must be what the generator writes from the built packages today.
test('the generated native CLI sources are current', async () => {
    assert.deepEqual(
        await staleNativeCliSources(),
        [],
        'run `node scripts/generate-native-cli.mjs` and commit the result',
    );
});

// On Windows only the areas that capture POSIX file-system behavior are skipped; every other output still compares.
test('on Windows only the POSIX captures are skipped', async () => {
    const platform = Object.getOwnPropertyDescriptor(process, 'platform');
    Object.defineProperty(process, 'platform', { value: 'win32' });
    try {
        assert.deepEqual(Object.keys(await skippedNativeCliSources()), ['native-cli/src/generated/init.rs']);
        assert.deepEqual(await staleNativeCliSources(), []);
    } finally {
        Object.defineProperty(process, 'platform', platform);
    }
    assert.deepEqual(await skippedNativeCliSources(), {});
});
