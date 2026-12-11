import { atManifest, comparisonIri } from '../facts.js';
import { defineLintRule, type LintDependency } from '../model.js';

/**
 * A declared dependency none of whose ontologies the project imports and none of whose terms it names. Shapes and
 * competency questions count as uses when their text contains one of the package's owned prefixes. A dependency
 * kept only for its axioms or its shapes is a legitimate reason to turn the rule off for a project.
 */
export const unusedDependency = defineLintRule({
    meta: {
        name: 'erden/unused-dependency',
        defaultSeverity: 'warn',
        summary: 'Every declared dependency is imported or has a term the project uses.',
        fix: 'manifest',
        needsDependencies: true,
    },
    check: (input, facts) => {
        const imported = new Set<LintDependency>();
        for (const statement of facts.imports) {
            for (const provider of facts.providers.get(comparisonIri(statement.quad.object.value)) ?? []) {
                imported.add(provider);
            }
        }
        return (input.dependencies ?? [])
            .filter(
                (dependency) =>
                    dependency.direct &&
                    !imported.has(dependency) &&
                    !facts.termUses.has(dependency) &&
                    ![...dependency.ownedIriPrefixes, dependency.canonicalIri].some((needle) =>
                        input.auxiliaryTexts.some((text) => text.includes(needle)),
                    ),
            )
            .map((dependency) => {
                const identifier = dependency.identifier ?? dependency.canonicalIri;
                return {
                    message: `Dependency ${identifier} (<${dependency.canonicalIri}>) is declared, but this project imports none of its ontologies and uses none of its terms`,
                    ...atManifest(input, identifier),
                    hint: `Remove it with erden remove ${identifier}, or, if it is needed only for its axioms or shapes, set "erden/unused-dependency" to "off" under lint.rules.`,
                    data: { dependency: identifier, canonicalIri: dependency.canonicalIri },
                };
            });
    },
});
