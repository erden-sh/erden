import { posix, relative, sep } from 'node:path';

import type { LoadedManifestV1, LockfileV1 } from '@erden/contracts';
import {
    locateSourceStatements,
    parseOntologySource,
    quadKey,
    scanTurtlePrefixes,
    type ByteBackedTurtleSource,
    type LoadedTurtleSource,
} from '@erden/ontology';

import { comparisonIri, OWL_IMPORTS, OWL_ONTOLOGY, OWL_VERSION_IRI, RDF_TYPE } from './facts.js';
import type { LintDependency, LintInput, LintPosition, LintQuad, LintSource } from './model.js';

type ParsedQuad = ReturnType<typeof parseOntologySource>['quads'][number];

/** One package of the dependency closure as an adapter read it: its manifest's identity and its ontology sources. */
export interface LintCapturedDependency {
    readonly canonicalIri: string;
    readonly ownedIriPrefixes: ReadonlyArray<string>;
    /** The `provides` of its manifest: the other IRIs an import may name it by. */
    readonly provides: ReadonlyArray<string>;
    readonly sources: ReadonlyArray<ByteBackedTurtleSource>;
}

export interface LintCaptureInput {
    readonly loaded: LoadedManifestV1;
    /** The manifest's text, for the line of a finding about it; null when the adapter does not hold it. */
    readonly manifestText: string | null;
    /** The portable paths of the project's files, relative to its root. */
    readonly files: ReadonlyArray<string>;
    readonly rootSources: ReadonlyArray<ByteBackedTurtleSource>;
    readonly auxiliaryTexts: ReadonlyArray<string>;
    /** The project's lock; null when there is none, which is complete evidence only without dependencies. */
    readonly lock: LockfileV1 | null;
    /** Every package of the lock's closure; null when the closure could not be read. */
    readonly dependencies: ReadonlyArray<LintCapturedDependency> | null;
    readonly dependenciesUnavailableReason: string | null;
    readonly releaseVersion: string | null;
}

function portablePath(projectRoot: string, locator: string): string {
    return relative(projectRoot, locator).split(sep).join(posix.sep);
}

function captureSource(projectRoot: string, source: ByteBackedTurtleSource): LintSource {
    const { text, quads } = parseOntologySource(source.descriptor, source.bytes);
    let positions: ReadonlyMap<string, LintPosition> | undefined;
    function position(quad: LintQuad): LintPosition | null {
        if (positions === undefined) {
            const loaded: LoadedTurtleSource = {
                descriptor: source.descriptor,
                sourceIndex: 0,
                tripleCount: quads.length,
                contentDigest: '',
                bytes: source.bytes,
                text,
            };
            positions = locateSourceStatements(loaded, new Set(quads.map(quadKey)));
        }
        return positions.get(quadKey(quad as ParsedQuad)) ?? null;
    }
    return Object.freeze({
        file: portablePath(projectRoot, source.descriptor.locator),
        mediaType: source.descriptor.mediaType,
        quads,
        position,
        prefixes: source.descriptor.mediaType === 'text/turtle' ? (scanTurtlePrefixes(text) ?? null) : null,
    });
}

/** The ontology IRIs a package's sources declare, and their version IRIs. A source that does not parse adds none. */
function declaredOntologyIris(sources: ReadonlyArray<ByteBackedTurtleSource>): ReadonlyArray<string> {
    const ontologies = new Set<string>();
    const versions: Array<readonly [string, string]> = [];
    for (const source of sources) {
        let quads: ReadonlyArray<ParsedQuad>;
        try {
            quads = parseOntologySource(source.descriptor, source.bytes).quads;
        } catch {
            continue;
        }
        for (const quad of quads) {
            if (quad.subject.termType !== 'NamedNode' || quad.object.termType !== 'NamedNode') {
                continue;
            }
            if (quad.predicate.value === RDF_TYPE && quad.object.value === OWL_ONTOLOGY) {
                ontologies.add(quad.subject.value);
            } else if (quad.predicate.value === OWL_VERSION_IRI) {
                versions.push([quad.subject.value, quad.object.value]);
            }
        }
    }
    return [...ontologies, ...versions.filter(([subject]) => ontologies.has(subject)).map(([, version]) => version)];
}

function lintDependencies(
    input: LintCaptureInput,
    sources: ReadonlyArray<LintSource>,
): ReadonlyArray<LintDependency> | null {
    const lock = input.lock;
    if (lock === null) {
        return Object.keys(input.loaded.manifest.dependencies).length === 0 ? [] : null;
    }
    if (lock.packages.length === 0) {
        return [];
    }
    if (input.dependencies === null) {
        return null;
    }
    const captured = new Map(input.dependencies.map((dependency) => [dependency.canonicalIri, dependency]));
    const direct = new Map(lock.directDependencies.map((edge) => [edge.canonicalIri, edge.identifier]));
    const nodes = new Map(lock.packages.map((node) => [node.canonicalIri, node]));
    const requiredBy = new Map<string, Set<string>>();
    for (const edge of lock.directDependencies) {
        const pending = [edge.canonicalIri];
        const seen = new Set<string>();
        for (let next = pending.pop(); next !== undefined; next = pending.pop()) {
            if (seen.has(next)) {
                continue;
            }
            seen.add(next);
            if (next !== edge.canonicalIri) {
                const reached = requiredBy.get(next) ?? new Set<string>();
                reached.add(edge.identifier);
                requiredBy.set(next, reached);
            }
            pending.push(...(nodes.get(next)?.dependencies ?? []).map((child) => child.canonicalIri));
        }
    }
    // Dependency sources are parsed only when an import needs more than the closure's canonical IRIs to resolve.
    const cheap = new Set([
        comparisonIri(input.loaded.manifest.canonicalIri),
        ...(input.loaded.manifest.provides ?? []).map(comparisonIri),
        ...Object.keys(input.loaded.manifest.lint?.allowedImports ?? {}).map(comparisonIri),
        ...lock.packages.map((node) => comparisonIri(node.canonicalIri)),
        ...input.dependencies.flatMap((dependency) => dependency.provides.map(comparisonIri)),
    ]);
    // The project's own IRIs exactly as the rule counts them: the ontologies it declares and their version IRIs. A
    // version IRI the project states about another ontology (a dependency, say) is not its own, so an import of it
    // still needs the dependency's headers.
    const declared = new Set<string>();
    const versions: Array<readonly [string, string]> = [];
    const imports: string[] = [];
    for (const source of sources) {
        for (const quad of source.quads) {
            if (quad.object.termType !== 'NamedNode') {
                continue;
            }
            if (quad.predicate.value === OWL_IMPORTS) {
                imports.push(quad.object.value);
            } else if (quad.predicate.value === RDF_TYPE && quad.object.value === OWL_ONTOLOGY) {
                declared.add(quad.subject.value);
            } else if (quad.predicate.value === OWL_VERSION_IRI) {
                versions.push([quad.subject.value, quad.object.value]);
            }
        }
    }
    const own = new Set<string>([...declared].map(comparisonIri));
    for (const [subject, version] of versions) {
        if (declared.has(subject) || subject === input.loaded.manifest.canonicalIri) {
            own.add(comparisonIri(version));
        }
    }
    const readHeaders = imports.some((iri) => !cheap.has(comparisonIri(iri)) && !own.has(comparisonIri(iri)));
    return lock.packages.map((node) => {
        const dependency = captured.get(node.canonicalIri);
        return Object.freeze({
            identifier: direct.get(node.canonicalIri) ?? null,
            canonicalIri: node.canonicalIri,
            version: node.version,
            direct: direct.has(node.canonicalIri),
            ownedIriPrefixes: Object.freeze([...(dependency?.ownedIriPrefixes ?? [])]),
            ontologyIris: Object.freeze([
                node.canonicalIri,
                ...(dependency?.provides ?? []),
                ...(readHeaders && dependency !== undefined ? declaredOntologyIris(dependency.sources) : []),
            ]),
            requiredBy: Object.freeze([...(requiredBy.get(node.canonicalIri) ?? [])].sort()),
        });
    });
}

function lineFinder(text: string | null): LintInput['manifestLine'] {
    return (needle) => {
        if (text === null || needle === '') {
            return null;
        }
        // A quoted occurrence first: `@erden/skos` must not be found inside `@erden/skos-extras`.
        const quoted = [`"${needle}"`, `'${needle}'`].map((form) => text.indexOf(form)).find((at) => at >= 0);
        const offset = quoted ?? text.indexOf(needle);
        if (offset < 0) {
            return null;
        }
        let line = 1;
        for (let index = text.indexOf('\n'); index >= 0 && index < offset; index = text.indexOf('\n', index + 1)) {
            line += 1;
        }
        return line;
    };
}

/**
 * Turns what an adapter captured into the rules' input: parses the project's ontology sources through the one
 * source-format port and joins the lock with the closure's manifests. Throws what `parseOntologySource` throws when
 * a source of the project does not parse.
 */
export function captureLintInput(input: LintCaptureInput): LintInput {
    const projectRoot = input.loaded.projectRoot;
    const sources = input.rootSources.map((source) => captureSource(projectRoot, source));
    const dependencies = lintDependencies(input, sources);
    return Object.freeze({
        manifest: input.loaded.manifest,
        manifestFile: portablePath(projectRoot, input.loaded.filePath),
        manifestLine: lineFinder(input.manifestText),
        releaseVersion: input.releaseVersion,
        files: Object.freeze([...input.files]),
        sources: Object.freeze(sources),
        auxiliaryTexts: Object.freeze([...input.auxiliaryTexts]),
        dependencies,
        dependenciesUnavailableReason:
            dependencies === null
                ? (input.dependenciesUnavailableReason ??
                  'erden.lock is missing or the dependencies are not installed; run erden install')
                : null,
    });
}
