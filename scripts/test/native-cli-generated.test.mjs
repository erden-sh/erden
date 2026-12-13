import assert from 'node:assert/strict';
import { test } from 'node:test';

import { reportSkipped, staleNativeCliSources } from '../generate-native-cli.mjs';

const POSIX_CAPTURES = Object.freeze(['native-cli/src/generated/init.rs']);

// The native front's and the native gate's generated Rust sources (the recovery catalog, the help text, the empty
// lock, the engine pins and the session texts) must be what the generator writes from the built packages today. On
// Windows the areas that capture POSIX file-system behavior are skipped, and said to be.
test('the generated native CLI sources are current', async () => {
    const { stale, skipped } = await staleNativeCliSources();
    reportSkipped(skipped);
    assert.deepEqual(stale, [], 'run `node scripts/generate-native-cli.mjs` and commit the result');
    assert.deepEqual(
        skipped.map(({ path }) => path),
        process.platform === 'win32' ? POSIX_CAPTURES : [],
    );
});

// On Windows only the POSIX captures are skipped, each with its reason; every other output still compares. On Linux
// nothing is skipped. The platform is an argument: the generator runs here as it would on each.
test('only the POSIX captures are skipped on Windows', async () => {
    const windows = await staleNativeCliSources(undefined, 'win32');
    reportSkipped(windows.skipped);
    assert.deepEqual(windows.stale, []);
    assert.deepEqual(
        windows.skipped.map(({ path }) => path),
        POSIX_CAPTURES,
    );
    for (const { reason } of windows.skipped) {
        assert.match(reason, /captures posix file-system behavior, not win32's/u);
    }
    if (process.platform !== 'win32') {
        const linux = await staleNativeCliSources(undefined, 'linux');
        assert.deepEqual(linux, { stale: [], skipped: [] });
    }
});
