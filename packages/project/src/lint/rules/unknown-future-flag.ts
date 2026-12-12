import { KNOWN_FUTURE_FLAGS, unknownFutureFlags } from '@erden/contracts';

import { atManifest, compareText } from '../facts.js';
import { defineLintRule } from '../model.js';

/**
 * The manifest schema checks the shape of a future flag name only, so that a manifest setting a newer release's flag
 * still parses. This rule is where a misspelled or unknown flag is reported instead of silently ignored. It warns
 * rather than fails: a flag changes no check result, so an unknown one cannot make a package wrong.
 */
export const unknownFutureFlag = defineLintRule({
    meta: {
        name: 'erden/unknown-future-flag',
        defaultSeverity: 'warn',
        summary: 'futureFlags names only flags this release of Erden has.',
        fix: 'manifest',
        needsDependencies: false,
    },
    check: (input) =>
        unknownFutureFlags(input.manifest).map((name) => ({
            message: `futureFlags names "${name}", which is not a future flag of this release of Erden, so it has no effect`,
            ...atManifest(input, name),
            hint: `Remove it or correct the name, or upgrade Erden if a newer release has it. The flags are: ${[...KNOWN_FUTURE_FLAGS].sort(compareText).join(', ')}.`,
            data: { flag: name },
        })),
});
