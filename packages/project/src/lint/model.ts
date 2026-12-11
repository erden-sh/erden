import type { LintSeverityV1, ManifestV1 } from '@erden/contracts';
import type { OntologyMediaType, TurtlePrefixScan } from '@erden/ontology';

export type LintSeverity = LintSeverityV1;

/** An RDF term as the rules read it; n3's terms have this shape. */
export interface LintTerm {
    readonly termType: string;
    readonly value: string;
    readonly datatype?: { readonly value: string };
}

export interface LintQuad {
    readonly subject: LintTerm;
    readonly predicate: LintTerm;
    readonly object: LintTerm;
}

export interface LintPosition {
    readonly line: number;
    readonly column: number;
}

/** One ontology source of the project being linted, parsed the way `erden check` parses it. */
export interface LintSource {
    /** The portable path of the file, relative to the project root. */
    readonly file: string;
    readonly mediaType: OntologyMediaType;
    readonly quads: ReadonlyArray<LintQuad>;
    /** Where a statement of this source is written; null when its position cannot be established. */
    readonly position: (quad: LintQuad) => LintPosition | null;
    /** The prefix directives of a Turtle source; null for every other format. */
    readonly prefixes: TurtlePrefixScan | null;
}

/** One package of the locked dependency closure. */
export interface LintDependency {
    /** The identifier the manifest declares it under; null for a package that is only reached transitively. */
    readonly identifier: string | null;
    readonly canonicalIri: string;
    readonly version: string;
    readonly direct: boolean;
    readonly ownedIriPrefixes: ReadonlyArray<string>;
    /**
     * Every IRI an import may name it by: its canonical IRI, the `provides` of its manifest, every `owl:Ontology` its
     * sources declare, and their `owl:versionIRI` values.
     */
    readonly ontologyIris: ReadonlyArray<string>;
    /** For a transitive package, the manifest identifiers of the direct dependencies that reach it. */
    readonly requiredBy: ReadonlyArray<string>;
}

/**
 * Everything the rules read. An adapter captures it once (from a project directory, or from the authenticated
 * package snapshots of a publication candidate); the rules themselves touch no filesystem, registry or reasoner.
 */
export interface LintInput {
    readonly manifest: ManifestV1;
    /** The manifest's portable file name, such as `erden.config.json`. */
    readonly manifestFile: string;
    /** The 1-based line of the first occurrence of a string in the manifest text; null when it is not found. */
    readonly manifestLine: (needle: string) => number | null;
    /** The version being released, when the caller knows it (publication, `erden lint --release-version`). */
    readonly releaseVersion: string | null;
    /** The portable paths of the project's files, relative to its root. */
    readonly files: ReadonlyArray<string>;
    readonly sources: ReadonlyArray<LintSource>;
    /** The text of the project's shapes and competency questions, which may use a dependency's terms. */
    readonly auxiliaryTexts: ReadonlyArray<string>;
    /** The locked dependency closure; null when it could not be read, with the reason in the next field. */
    readonly dependencies: ReadonlyArray<LintDependency> | null;
    readonly dependenciesUnavailableReason: string | null;
}

/** Where the fix for a rule's findings goes. */
export type LintFixTarget = 'manifest' | 'source' | 'file';

export interface LintRuleMeta {
    readonly name: string;
    readonly defaultSeverity: LintSeverity;
    /** One sentence saying what the rule requires. */
    readonly summary: string;
    readonly fix: LintFixTarget;
    /** Whether the rule reads the dependency closure; such a rule is skipped when the closure is unavailable. */
    readonly needsDependencies: boolean;
}

export interface LintRuleFinding {
    readonly message: string;
    readonly file: string | null;
    readonly line: number | null;
    readonly column: number | null;
    /** What to change so the finding goes away. */
    readonly hint: string;
    /** Machine-readable details of the finding, such as the IRI and the package involved. */
    readonly data?: Readonly<Record<string, string>>;
}

export interface LintRule {
    readonly meta: LintRuleMeta;
    readonly check: (input: LintInput, facts: LintFacts) => ReadonlyArray<LintRuleFinding>;
}

export interface LintStatement {
    readonly source: LintSource;
    readonly quad: LintQuad;
}

/** Facts every rule would otherwise recompute: the ontology headers of the project's own sources. */
export interface LintFacts {
    /** Every `?s a owl:Ontology` with a named subject, in source order. */
    readonly ontologies: ReadonlyArray<LintStatement>;
    /** Every `owl:versionIRI` statement with a named subject and object. */
    readonly versionIris: ReadonlyArray<LintStatement>;
    /** Every `owl:imports` statement with a named object. */
    readonly imports: ReadonlyArray<LintStatement>;
    /** The canonical IRI, the declared ontology IRIs and their version IRIs, each in its comparison form. */
    readonly ownIris: ReadonlySet<string>;
    /** Every package of the closure that provides an IRI, by the IRI's comparison form. */
    readonly providers: ReadonlyMap<string, ReadonlyArray<LintDependency>>;
    /**
     * Who owns a term by the longest owned IRI prefix that matches it: this project (`'self'`), a package of the
     * closure, or nobody known (null).
     */
    readonly owner: (iri: string) => LintDependency | 'self' | null;
    /** For each closure package, how many statements of this project name a term it owns, and the first one. */
    readonly termUses: ReadonlyMap<LintDependency, LintTermUse>;
    /** The names of the rules this release knows. */
    readonly ruleNames: ReadonlySet<string>;
}

export interface LintTermUse {
    readonly count: number;
    readonly firstIri: string;
    readonly first: LintStatement;
}

/** Freezes a rule; the parameter gives its `check` function the rule's types. */
export function defineLintRule(rule: LintRule): LintRule {
    return Object.freeze({ meta: Object.freeze({ ...rule.meta }), check: rule.check });
}
