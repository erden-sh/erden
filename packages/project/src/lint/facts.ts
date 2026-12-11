import type {
    LintDependency,
    LintFacts,
    LintInput,
    LintPosition,
    LintQuad,
    LintRuleFinding,
    LintStatement,
    LintTermUse,
} from './model.js';

export const RDF = 'http://www.w3.org/1999/02/22-rdf-syntax-ns#';
export const RDFS = 'http://www.w3.org/2000/01/rdf-schema#';
export const OWL = 'http://www.w3.org/2002/07/owl#';
export const XSD = 'http://www.w3.org/2001/XMLSchema#';
export const RDF_TYPE = `${RDF}type`;
export const OWL_ONTOLOGY = `${OWL}Ontology`;
export const OWL_IMPORTS = `${OWL}imports`;
export const OWL_VERSION_IRI = `${OWL}versionIRI`;
export const OWL_VERSION_INFO = `${OWL}versionInfo`;
/** Namespaces every project may use without owning them or depending on a package for them. */
export const RESERVED_NAMESPACES = [RDF, RDFS, OWL, XSD] as const;

export function compareText(left: string, right: string): number {
    return left < right ? -1 : left > right ? 1 : 0;
}

/**
 * The form two ontology IRIs are compared in: without one trailing `#` or `/`. An `owl:imports` names the document
 * an ontology is published at, and upstream files differ from their ontology IRI by exactly that character often
 * enough (`http://purl.org/dc/terms/` and `http://purl.org/dc/terms`) that an exact match would refuse sound imports.
 */
export function comparisonIri(iri: string): string {
    return iri.endsWith('#') || iri.endsWith('/') ? iri.slice(0, -1) : iri;
}

/** The namespace of a term: everything up to and including its last `#`, else its last `/`, else its last `:`. */
export function namespaceOf(iri: string): string {
    const hash = iri.lastIndexOf('#');
    if (hash >= 0) {
        return iri.slice(0, hash + 1);
    }
    const slash = iri.lastIndexOf('/');
    if (slash >= 0) {
        return iri.slice(0, slash + 1);
    }
    return iri.slice(0, iri.lastIndexOf(':') + 1);
}

export function startsWithAny(value: string, prefixes: ReadonlyArray<string>): boolean {
    return prefixes.some((prefix) => value.startsWith(prefix));
}

export function isNamed(term: LintQuad['subject']): boolean {
    return term.termType === 'NamedNode';
}

/** Every IRI a statement names: its subject, predicate and object, and the datatype of a literal object. */
export function namedIris(quad: LintQuad): ReadonlyArray<string> {
    const iris: string[] = [quad.predicate.value];
    if (isNamed(quad.subject)) {
        iris.push(quad.subject.value);
    }
    if (isNamed(quad.object)) {
        iris.push(quad.object.value);
    } else if (quad.object.termType === 'Literal' && quad.object.datatype !== undefined) {
        iris.push(quad.object.datatype.value);
    }
    return iris;
}

export function located(statement: LintStatement): { file: string; line: number | null; column: number | null } {
    const position: LintPosition | null = statement.source.position(statement.quad);
    return { file: statement.source.file, line: position?.line ?? null, column: position?.column ?? null };
}

export function atManifest(input: LintInput, needle: string | null): Pick<LintRuleFinding, 'file' | 'line' | 'column'> {
    return {
        file: input.manifestFile,
        line: needle === null ? null : input.manifestLine(needle),
        column: null,
    };
}

/** How a finding names a closure package: by its manifest identifier when it has one, and always by its IRI. */
export function describeDependency(dependency: LintDependency): string {
    return dependency.identifier === null || dependency.identifier === dependency.canonicalIri
        ? `<${dependency.canonicalIri}>@${dependency.version}`
        : `${dependency.identifier} (<${dependency.canonicalIri}>@${dependency.version})`;
}

function ownerLookup(input: LintInput): LintFacts['owner'] {
    const entries: Array<readonly [string, LintDependency | 'self']> = [
        ...input.manifest.ownedIriPrefixes.map((prefix) => [prefix, 'self'] as const),
        ...(input.dependencies ?? []).flatMap((dependency) =>
            dependency.ownedIriPrefixes.map((prefix) => [prefix, dependency] as const),
        ),
    ];
    // Longest prefix first, so a package that owns a namespace inside another's wins it.
    entries.sort((left, right) => right[0].length - left[0].length || compareText(left[0], right[0]));
    const known = new Map<string, LintDependency | 'self' | null>();
    return (iri) => {
        const cached = known.get(iri);
        if (cached !== undefined) {
            return cached;
        }
        const owner = entries.find(([prefix]) => iri.startsWith(prefix))?.[1] ?? null;
        known.set(iri, owner);
        return owner;
    };
}

export function collectFacts(input: LintInput, ruleNames: ReadonlySet<string>): LintFacts {
    const ontologies: LintStatement[] = [];
    const versionIris: LintStatement[] = [];
    const imports: LintStatement[] = [];
    for (const source of input.sources) {
        for (const quad of source.quads) {
            const predicate = quad.predicate.value;
            if (predicate === RDF_TYPE) {
                if (quad.object.value === OWL_ONTOLOGY && isNamed(quad.object) && isNamed(quad.subject)) {
                    ontologies.push({ source, quad });
                }
            } else if (predicate === OWL_VERSION_IRI) {
                if (isNamed(quad.subject) && isNamed(quad.object)) {
                    versionIris.push({ source, quad });
                }
            } else if (predicate === OWL_IMPORTS && isNamed(quad.object)) {
                imports.push({ source, quad });
            }
        }
    }
    const declared = new Set(ontologies.map((item) => item.quad.subject.value));
    const ownIris = new Set<string>(
        [input.manifest.canonicalIri, ...(input.manifest.provides ?? [])].map(comparisonIri),
    );
    for (const iri of declared) {
        ownIris.add(comparisonIri(iri));
    }
    for (const item of versionIris) {
        if (declared.has(item.quad.subject.value) || item.quad.subject.value === input.manifest.canonicalIri) {
            ownIris.add(comparisonIri(item.quad.object.value));
        }
    }
    const providers = new Map<string, LintDependency[]>();
    for (const dependency of input.dependencies ?? []) {
        for (const iri of dependency.ontologyIris) {
            const key = comparisonIri(iri);
            const known = providers.get(key);
            if (known === undefined) {
                providers.set(key, [dependency]);
            } else if (!known.includes(dependency)) {
                known.push(dependency);
            }
        }
    }
    const owner = ownerLookup(input);
    const termUses = new Map<LintDependency, LintTermUse>();
    if ((input.dependencies ?? []).length > 0) {
        for (const source of input.sources) {
            for (const quad of source.quads) {
                if (quad.predicate.value === OWL_IMPORTS) {
                    continue;
                }
                for (const iri of namedIris(quad)) {
                    const owned = owner(iri);
                    if (owned === null || owned === 'self') {
                        continue;
                    }
                    const use = termUses.get(owned);
                    termUses.set(
                        owned,
                        use === undefined
                            ? { count: 1, firstIri: iri, first: { source, quad } }
                            : { ...use, count: use.count + 1 },
                    );
                }
            }
        }
    }
    return Object.freeze({ ontologies, versionIris, imports, ownIris, providers, owner, termUses, ruleNames });
}
