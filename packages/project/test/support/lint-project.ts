import { join } from 'node:path';

import { parseManifestText, type LockfileV1 } from '@erden/contracts';
import { ontologySourceDescriptorMediaType, type ByteBackedTurtleSource } from '@erden/ontology';

import {
    captureLintInput,
    lintProjectInput,
    ownerFor,
    type LintCapturedDependency,
    type LintReport,
} from '../../src/index.js';

export const LINT_IRI = 'https://example.test/lint';
const ROOT = '/lint-project';
const SHA = 'a'.repeat(64);

export interface LintTestDependency {
    readonly identifier: string | null;
    readonly canonicalIri: string;
    readonly version?: string;
    readonly ownedIriPrefixes?: ReadonlyArray<string>;
    /** The `provides` of the package's manifest. */
    readonly provides?: ReadonlyArray<string>;
    /** Turtle sources of the package, by file name. */
    readonly sources?: Readonly<Record<string, string>>;
    /** The canonical IRIs of the closure packages this one depends on. */
    readonly dependsOn?: ReadonlyArray<string>;
}

export interface LintTestProject {
    /** Ontology sources by path; every one is selected by the manifest. */
    readonly sources: Readonly<Record<string, string>>;
    readonly manifest?: Readonly<Record<string, unknown>>;
    readonly files?: ReadonlyArray<string>;
    readonly auxiliaryTexts?: ReadonlyArray<string>;
    readonly dependencies?: ReadonlyArray<LintTestDependency> | null;
    readonly releaseVersion?: string;
}

function source(root: string, owner: ReturnType<typeof ownerFor>, path: string, text: string): ByteBackedTurtleSource {
    return {
        descriptor: {
            id: `${owner.canonicalIri}:${path}`,
            owner,
            locator: join(root, path),
            baseIri: owner.canonicalIri,
            mediaType: ontologySourceDescriptorMediaType(path),
            provenance: { _tag: 'Asserted' },
        },
        bytes: new TextEncoder().encode(text),
    };
}

/** Lints an in-memory project through the same capture the CLI and the publication validator use. */
export function lintTestProject(project: LintTestProject): LintReport {
    const dependencies = project.dependencies === undefined ? [] : project.dependencies;
    const manifestText = JSON.stringify(
        {
            schemaVersion: 1,
            canonicalIri: LINT_IRI,
            alias: '@example/lint',
            ownedIriPrefixes: [`${LINT_IRI}#`],
            sources: { ontology: Object.keys(project.sources) },
            ...(dependencies === null || dependencies.length === 0
                ? {}
                : {
                      dependencies: Object.fromEntries(
                          dependencies.flatMap((dependency): Array<[string, string]> =>
                              dependency.identifier === null ? [] : [[dependency.identifier, '^1.0.0']],
                          ),
                      ),
                  }),
            ...project.manifest,
        },
        null,
        2,
    );
    const loaded = parseManifestText({ filePath: join(ROOT, 'erden.config.json'), text: manifestText });
    function edge(dependency: LintTestDependency) {
        return {
            requested: '^1.0.0',
            canonicalIri: dependency.canonicalIri,
            version: dependency.version ?? '1.0.0',
            archiveSha256: SHA,
        };
    }
    const lock =
        dependencies === null
            ? null
            : ({
                  directDependencies: dependencies
                      .filter((dependency) => dependency.identifier !== null)
                      .map((dependency) => ({ identifier: dependency.identifier as string, ...edge(dependency) })),
                  packages: dependencies.map((dependency) => ({
                      ...edge(dependency),
                      dependencies: dependencies
                          .filter((other) => dependency.dependsOn?.includes(other.canonicalIri) === true)
                          .map(edge),
                  })),
              } as unknown as LockfileV1);
    const captured: ReadonlyArray<LintCapturedDependency> | null =
        dependencies === null
            ? null
            : dependencies.map((dependency) => {
                  const owner = {
                      canonicalIri: dependency.canonicalIri,
                      role: 'dependency' as const,
                      ownedIriPrefixes: dependency.ownedIriPrefixes ?? [`${dependency.canonicalIri}#`],
                  };
                  return {
                      canonicalIri: owner.canonicalIri,
                      ownedIriPrefixes: owner.ownedIriPrefixes,
                      provides: dependency.provides ?? [],
                      sources: Object.entries(dependency.sources ?? {}).map(([path, text]) =>
                          source(`/dependencies/${encodeURIComponent(owner.canonicalIri)}`, owner, path, text),
                      ),
                  };
              });
    return lintProjectInput(
        captureLintInput({
            loaded,
            manifestText,
            files: project.files ?? ['LICENSE', 'NOTICE.md', 'erden.config.json', ...Object.keys(project.sources)],
            rootSources: Object.entries(project.sources).map(([path, text]) =>
                source(ROOT, ownerFor(loaded), path, text),
            ),
            auxiliaryTexts: project.auxiliaryTexts ?? [],
            lock,
            dependencies: captured,
            dependenciesUnavailableReason: null,
            releaseVersion: project.releaseVersion ?? null,
        }),
    );
}

/** The findings of one rule as `[file, line, message]`, which is what most rule tests assert. */
export function findingsOf(
    report: LintReport,
    rule: string,
): ReadonlyArray<readonly [string | null, number | null, string]> {
    return report.findings
        .filter((finding) => finding.rule === rule)
        .map((finding) => [finding.file, finding.line, finding.message] as const);
}

export const PREFIXES = `@prefix ex: <${LINT_IRI}#> .
@prefix owl: <http://www.w3.org/2002/07/owl#> .
@prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .
`;

/** A project with nothing to report: a header, one owned class, a license and a notice. */
export const CLEAN = `${PREFIXES}<${LINT_IRI}> a owl:Ontology .
ex:Thing a owl:Class ; rdfs:label "Thing" .
`;
