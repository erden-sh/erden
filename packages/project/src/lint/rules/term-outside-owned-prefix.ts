import {
    compareText,
    isNamed,
    located,
    namespaceOf,
    OWL,
    RDF,
    RDF_TYPE,
    RDFS,
    RESERVED_NAMESPACES,
    startsWithAny,
} from '../facts.js';
import { defineLintRule, type LintStatement } from '../model.js';

const SKOS = 'http://www.w3.org/2004/02/skos/core#';
/** Types that describe an individual rather than declare a vocabulary term. */
const NOT_A_DECLARATION = new Set([`${OWL}Ontology`, `${OWL}NamedIndividual`, `${OWL}Thing`]);

/** Whether a type makes its subject a vocabulary term: a class, a property, a datatype or a SKOS concept. */
function declaresTerm(type: string): boolean {
    return (
        (startsWithAny(type, [OWL, RDFS, RDF]) && !NOT_A_DECLARATION.has(type)) ||
        type === `${SKOS}Concept` ||
        type === `${SKOS}ConceptScheme`
    );
}

/**
 * Terms the project declares (types as a class, a property, a datatype or a SKOS concept) in a namespace that neither it nor any package of its dependency
 * closure owns, one finding per namespace. A term in a dependency's namespace is a borrowed term, which a project in
 * `refuse` mode has to declare, so it is never a finding. A project in `report` mode is not asked to declare what it
 * borrows and may be an upstream file that cannot be edited, so there a bare declaration (a term whose only
 * statements are its types) is not a finding either.
 */
export const termOutsideOwnedPrefix = defineLintRule({
    meta: {
        name: 'erden/term-outside-owned-prefix',
        defaultSeverity: 'warn',
        summary: 'Every term the project declares is under one of its ownedIriPrefixes, or is owned by a dependency.',
        fix: 'manifest',
        needsDependencies: true,
    },
    check: (input, facts) => {
        const reportMode = input.manifest.outsideProfile === 'report';
        const ontologies = new Set(facts.ontologies.map((item) => item.quad.subject.value));
        const described = new Set<string>();
        if (reportMode) {
            for (const source of input.sources) {
                for (const quad of source.quads) {
                    if (quad.predicate.value !== RDF_TYPE && isNamed(quad.subject)) {
                        described.add(quad.subject.value);
                    }
                }
            }
        }
        const namespaces = new Map<string, { readonly terms: Set<string>; readonly first: LintStatement }>();
        for (const source of input.sources) {
            for (const quad of source.quads) {
                const iri = quad.subject.value;
                if (
                    quad.predicate.value !== RDF_TYPE ||
                    !isNamed(quad.subject) ||
                    !isNamed(quad.object) ||
                    !declaresTerm(quad.object.value) ||
                    ontologies.has(iri) ||
                    iri === input.manifest.canonicalIri ||
                    startsWithAny(iri, RESERVED_NAMESPACES) ||
                    facts.owner(iri) !== null ||
                    (reportMode && !described.has(iri))
                ) {
                    continue;
                }
                const namespace = namespaceOf(iri);
                const known = namespaces.get(namespace);
                if (known === undefined) {
                    namespaces.set(namespace, { terms: new Set([iri]), first: { source, quad } });
                } else {
                    known.terms.add(iri);
                }
            }
        }
        return [...namespaces.entries()]
            .sort(([left], [right]) => compareText(left, right))
            .map(([namespace, { terms, first }]) => ({
                message: `${String(terms.size)} term${terms.size === 1 ? ' is' : 's are'} declared under <${namespace}> (first: <${first.quad.subject.value}>), which is not under ownedIriPrefixes and which no dependency owns`,
                ...located(first),
                hint: `If this project owns <${namespace}>, add it to ownedIriPrefixes in ${input.manifestFile}. If another package owns it, add that package to dependencies.`,
                data: { namespace, terms: String(terms.size), firstIri: first.quad.subject.value },
            }));
    },
});
