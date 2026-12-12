import assert from 'node:assert/strict';
import { test } from 'node:test';

import { staleNativeCliSources } from '../generate-native-cli.mjs';

// The native front's and the native gate's generated Rust sources (the recovery catalog, the help text, the empty
// lock, the engine pins and the session texts) must be what the generator writes from the built packages today.
test('the generated native CLI sources are current', async () => {
    assert.deepEqual(
        await staleNativeCliSources(),
        [],
        'run `node scripts/generate-native-cli.mjs` and commit the result',
    );
});
