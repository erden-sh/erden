// Refuses an unpinned reasoner (the state `pnpm engine:unpin` leaves). CI's required `check` job runs this last, so a
// pull request opened from the unpinned commit cannot merge until its pin commit lands. The local gate does not run it:
// the unpinned commit must pass the gate to be pushed. See docs/engine-pins.md.
import { dirname, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

import { ENGINE_PINS_DOC, reasonerUnpinned } from './lib/engine-pins.mjs';

const root = resolve(dirname(fileURLToPath(import.meta.url)), '..');
if (reasonerUnpinned(root)) {
    console.error(
        [
            'The reasoner is unpinned, so this commit cannot merge. When the engine-mint run on this pull request has',
            'finished: pnpm engine:apply-mint, then commit and push the pins.',
            `More: ${ENGINE_PINS_DOC}`,
        ].join('\n'),
    );
    process.exit(1);
}
console.log('The engine pins are present.');
