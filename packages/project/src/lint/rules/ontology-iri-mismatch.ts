import { comparisonIri, located } from '../facts.js';
import { defineLintRule } from '../model.js';

/**
 * The sources declare ontologies, and none of them is the one the manifest names. One trailing `#` or `/` is not a
 * difference, as for imports: a published project cannot change its canonical IRI to add or drop it.
 */
export const ontologyIriMismatch = defineLintRule({
    meta: {
        name: 'erden/ontology-iri-mismatch',
        defaultSeverity: 'error',
        summary: "One owl:Ontology in the sources is the manifest's canonicalIri.",
        fix: 'source',
        needsDependencies: false,
    },
    check: (input, facts) => {
        const canonicalIri = input.manifest.canonicalIri;
        const first = facts.ontologies[0];
        if (
            first === undefined ||
            facts.ontologies.some((item) => comparisonIri(item.quad.subject.value) === comparisonIri(canonicalIri))
        ) {
            return [];
        }
        const declared = [...new Set(facts.ontologies.map((item) => item.quad.subject.value))];
        return [
            {
                message: `The sources declare ${declared.length === 1 ? 'the owl:Ontology' : `${String(declared.length)} owl:Ontology IRIs, first`} <${first.quad.subject.value}>, but none is the manifest's canonicalIri <${canonicalIri}>`,
                ...located(first),
                hint: `Make canonicalIri in ${input.manifestFile} the ontology IRI, or declare "<${canonicalIri}> a owl:Ontology ." in a source.`,
                data: { canonicalIri, declared: first.quad.subject.value },
            },
        ];
    },
});
