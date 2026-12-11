import { compareText, describeDependency, located } from '../facts.js';
import { defineLintRule } from '../model.js';

/** A term owned by a package that is only a transitive dependency: the term-level sibling of the import rule. */
export const transitiveDependencyUse = defineLintRule({
    meta: {
        name: 'erden/transitive-dependency-use',
        defaultSeverity: 'warn',
        summary: 'Terms come from packages the manifest declares, not from packages only another dependency needs.',
        fix: 'manifest',
        needsDependencies: true,
    },
    check: (_input, facts) =>
        [...facts.termUses.entries()]
            .filter(([dependency]) => !dependency.direct)
            .sort(([left], [right]) => compareText(left.canonicalIri, right.canonicalIri))
            .map(([dependency, use]) => ({
                message: `${String(use.count)} statement${use.count === 1 ? ' uses' : 's use'} terms owned by ${describeDependency(dependency)} (first: <${use.firstIri}>), which is not a declared dependency; it is installed only because ${dependency.requiredBy.join(', ')} depends on it`,
                ...located(use.first),
                hint: `Declare it: erden add ${dependency.canonicalIri}@^${dependency.version}`,
                data: {
                    provider: dependency.canonicalIri,
                    providerVersion: dependency.version,
                    firstIri: use.firstIri,
                    statements: String(use.count),
                },
            })),
});
