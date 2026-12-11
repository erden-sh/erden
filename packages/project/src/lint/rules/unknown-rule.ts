import { atManifest, compareText } from '../facts.js';
import { defineLintRule } from '../model.js';

/**
 * The manifest schema checks the shape of a rule name only, so that a manifest naming a newer release's rule still
 * parses as a dependency. This rule is where a misspelled or unknown name is reported instead of silently ignored.
 */
export const unknownRule = defineLintRule({
    meta: {
        name: 'erden/unknown-rule',
        defaultSeverity: 'error',
        summary: 'lint.rules names only rules this release of Erden has.',
        fix: 'manifest',
        needsDependencies: false,
    },
    check: (input, facts) =>
        Object.keys(input.manifest.lint?.rules ?? {})
            .filter((name) => !facts.ruleNames.has(name))
            .sort(compareText)
            .map((name) => ({
                message: `lint.rules names "${name}", which is not a rule of this release of Erden`,
                ...atManifest(input, name),
                hint: `Remove it or correct the name. The rules are: ${[...facts.ruleNames].sort(compareText).join(', ')}.`,
                data: { rule: name },
            })),
});
