import { comparisonIri, describeDependency, located } from '../facts.js';
import { defineLintRule, type LintRuleFinding } from '../model.js';

/**
 * Every `owl:imports` names this project or a package the manifest declares, by any IRI that package answers to:
 * its canonical IRI, an ontology or version IRI its sources declare, or an entry of its manifest's `provides` (the
 * file URL an upstream imports it by, which a mirror cannot rewrite). An import listed with its reason under
 * `lint.allowedImports` is accepted too, and the report lists it, so the exception is never silent. A package that is only installed
 * because another dependency needs it does not count: the registry's layer page and its dependency graph show the
 * declared dependencies, so an import through an undeclared package is an edge they cannot draw.
 */
export const importWithoutDependency = defineLintRule({
    meta: {
        name: 'erden/import-without-dependency',
        defaultSeverity: 'error',
        summary: 'Every owl:imports IRI resolves to this project or to a dependency the manifest declares.',
        fix: 'manifest',
        needsDependencies: true,
    },
    check: (input, facts) => {
        const findings: LintRuleFinding[] = [];
        const seen = new Set<string>();
        const allowed = new Set(Object.keys(input.manifest.lint?.allowedImports ?? {}).map(comparisonIri));
        for (const statement of facts.imports) {
            const iri = statement.quad.object.value;
            const key = `${statement.source.file}\u0000${iri}`;
            if (seen.has(key) || facts.ownIris.has(comparisonIri(iri)) || allowed.has(comparisonIri(iri))) {
                continue;
            }
            seen.add(key);
            const providers = facts.providers.get(comparisonIri(iri)) ?? [];
            if (providers.some((provider) => provider.direct)) {
                continue;
            }
            const transitive = providers[0];
            // A declared dependency whose canonical IRI the import extends: most likely another version's IRI.
            const near = (input.dependencies ?? []).find(
                (dependency) =>
                    dependency.direct &&
                    ['/', '#'].some((separator) =>
                        iri.startsWith(`${comparisonIri(dependency.canonicalIri)}${separator}`),
                    ),
            );
            const nearName = near === undefined ? '' : (near.identifier ?? near.canonicalIri);
            findings.push(
                transitive === undefined && near !== undefined
                    ? {
                          message: `owl:imports <${iri}> does not resolve to this project or to any declared dependency; ${nearName} is declared, but the locked release ${near.version} does not answer to that IRI`,
                          ...located(statement),
                          hint: `If <${iri}> is another version of ${nearName}, depend on the version that declares it (erden add ${nearName}@<range>) or import the IRI release ${near.version} declares. Otherwise list it under provides in that package's manifest, or under lint.allowedImports in ${input.manifestFile} with the reason.`,
                          data: {
                              iri,
                              resolution: 'unresolved',
                              near: near.canonicalIri,
                              nearVersion: near.version,
                          },
                      }
                    : transitive === undefined
                      ? {
                            message: `owl:imports <${iri}> does not resolve to this project or to any declared dependency`,
                            ...located(statement),
                            hint: `Add the package that publishes <${iri}> to dependencies in ${input.manifestFile} (erden add <identifier>@<range>). If a declared dependency is that ontology under another IRI (a file URL, say), list <${iri}> under provides in that dependency's manifest, or under lint.allowedImports here with the reason. If no package publishes it, publish it first, or allow it under lint.allowedImports with the reason.`,
                            data: { iri, resolution: 'unresolved' },
                        }
                      : {
                            message: `owl:imports <${iri}> is provided by ${describeDependency(transitive)}, which is not a declared dependency; it is installed only because ${transitive.requiredBy.join(', ')} depends on it`,
                            ...located(statement),
                            hint: `Declare it: erden add ${transitive.canonicalIri}@^${transitive.version}`,
                            data: {
                                iri,
                                resolution: 'transitive',
                                provider: transitive.canonicalIri,
                                providerVersion: transitive.version,
                            },
                        },
            );
        }
        return findings;
    },
});
