import { readdirSync, readFileSync } from 'node:fs';
import { join, sep } from 'node:path';

import { Context, Effect } from 'effect';

import { ManifestParseError, parseLockfile, type LoadedManifestV1, type LockfileV1 } from '@erden/contracts';
import { makeNodeOntologyPorts, makeOntologyService, OntologyService } from '@erden/ontology';

import {
    loadDependencyProjects,
    ownerFor,
    sourceLocationsForProject,
    type CheckSourceProject,
} from '../check/index.js';
import type { ApplicationOperation } from '../index.js';
import { ManifestService, makeManifestService } from '../manifest/index.js';
import { nodeInstalledClosureReader, type InstalledClosureReaderShape } from '../store/index.js';

import { captureLintInput, type LintCapturedDependency } from './capture.js';
import { lintProjectInput } from './engine.js';
import { LintProjectError } from './errors.js';
import type { LintReport } from './report.js';

export interface LintProjectOptions {
    readonly from?: string;
    readonly manifestPath?: string;
    /** The version about to be released, for the rules that compare it with what the sources state. */
    readonly releaseVersion?: string;
}

/** The few plain files `erden lint` reads beside the manifest and the sources. */
export interface LintProjectFilesPort {
    /** The bytes of a file; null when it does not exist. */
    readonly read: (path: string) => Uint8Array | null;
    /** The names in a directory, a folder's name ending in `/`. */
    readonly list: (directory: string) => ReadonlyArray<string>;
}

export const nodeLintProjectFilesPort: LintProjectFilesPort = Object.freeze({
    read: (path: string) => {
        try {
            return readFileSync(path);
        } catch (cause) {
            if ((cause as { code?: unknown }).code === 'ENOENT') {
                return null;
            }
            throw cause;
        }
    },
    list: (directory: string) =>
        readdirSync(directory, { withFileTypes: true })
            .map((entry) => (entry.isDirectory() ? `${entry.name}/` : entry.name))
            .sort(),
});

function operational(message: string) {
    return (cause: unknown) =>
        cause instanceof LintProjectError ? cause : new LintProjectError('LINT_OPERATION_FAILED', message, [], cause);
}

function manifestError(cause: unknown): LintProjectError {
    return new LintProjectError(
        'LINT_MANIFEST_INVALID',
        'The project manifest could not be read',
        cause instanceof ManifestParseError
            ? cause.diagnostics
                  .slice(0, 20)
                  .map(
                      (diagnostic) =>
                          `line ${String(diagnostic.location.line)}, column ${String(diagnostic.location.column)}: ${diagnostic.message}`,
                  )
            : cause instanceof Error
              ? [cause.message]
              : [],
        cause,
    );
}

/** A source failure, with the project root taken out of its text so the report names project-relative files. */
function sourceError(projectRoot: string) {
    return (cause: unknown): LintProjectError =>
        new LintProjectError(
            'LINT_SOURCE_UNREADABLE',
            'A source the manifest names could not be read or parsed; erden check reports the details',
            cause instanceof Error
                ? [cause.message.replaceAll(`${projectRoot}${sep}`, '').replaceAll(projectRoot, '.').slice(0, 500)]
                : [],
            cause,
        );
}

/** Whether the lock was resolved from the dependencies the manifest declares now. */
function lockMatchesManifest(loaded: LoadedManifestV1, lock: LockfileV1): boolean {
    const declared = loaded.manifest.dependencies;
    return (
        lock.directDependencies.length === Object.keys(declared).length &&
        lock.directDependencies.every(
            (edge) => Object.hasOwn(declared, edge.identifier) && declared[edge.identifier] === edge.requested,
        )
    );
}

interface DependencyEvidence {
    readonly lock: LockfileV1 | null;
    readonly dependencies: ReadonlyArray<LintCapturedDependency> | null;
    readonly reason: string | null;
}

/**
 * Reads the lock and the installed closure, without a registry and without the reasoner. Anything short of a lock
 * that matches the manifest and an authenticated installation is not an error: the rules that need the closure are
 * skipped, and the report says why.
 */
function dependencyEvidence(
    loaded: LoadedManifestV1,
    manifestService: Context.Service.Shape<typeof ManifestService>,
    reader: InstalledClosureReaderShape,
    files: LintProjectFilesPort,
): Effect.Effect<DependencyEvidence> {
    return Effect.gen(function* () {
        let lock: LockfileV1 | null = null;
        try {
            const bytes = files.read(join(loaded.projectRoot, 'erden.lock'));
            lock = bytes === null ? null : parseLockfile(bytes);
        } catch {
            return { lock: null, dependencies: null, reason: 'erden.lock could not be read; run erden install' };
        }
        if (lock === null) {
            return {
                lock,
                dependencies: null,
                reason: 'There is no erden.lock, so the dependencies are unknown; run erden install',
            };
        }
        if (!lockMatchesManifest(loaded, lock)) {
            return {
                lock: null,
                dependencies: null,
                reason: 'erden.lock does not match the dependencies in the manifest; run erden install',
            };
        }
        if (lock.packages.length === 0) {
            return { lock, dependencies: [], reason: null };
        }
        const exact = lock;
        const captured = yield* reader.resolve({ projectRoot: loaded.projectRoot, lock: exact }).pipe(
            Effect.flatMap((closure) =>
                loadDependencyProjects(exact, closure, exact.toolchain, manifestService, reader),
            ),
            Effect.map((closure): ReadonlyArray<LintCapturedDependency> =>
                closure.projects.map((project) => ({
                    canonicalIri: project.owner.canonicalIri,
                    ownedIriPrefixes: project.owner.ownedIriPrefixes,
                    provides: project.loaded.manifest.provides ?? [],
                    sources: closure.dataSources.filter(
                        (source) => source.descriptor.owner.canonicalIri === project.owner.canonicalIri,
                    ),
                })),
            ),
            Effect.catch(() => Effect.succeed(null)),
        );
        return captured === null
            ? {
                  lock,
                  dependencies: null,
                  reason: 'The locked dependencies are not installed, or the installation is not valid; run erden install',
              }
            : { lock, dependencies: captured, reason: null };
    });
}

function runLintProject(
    options: LintProjectOptions,
    manifestService: Context.Service.Shape<typeof ManifestService>,
    ontologyService: Context.Service.Shape<typeof OntologyService>,
    reader: InstalledClosureReaderShape,
    files: LintProjectFilesPort,
): Effect.Effect<LintReport, LintProjectError> {
    return Effect.gen(function* () {
        const loaded = yield* manifestService
            .load({
                ...(options.from === undefined ? {} : { from: options.from }),
                ...(options.manifestPath === undefined ? {} : { explicitPath: options.manifestPath }),
            })
            .pipe(Effect.mapError(manifestError));
        const project = Object.freeze({
            loaded,
            owner: ownerFor(loaded),
            idNamespace: 'root',
            logicalPrefix: null,
        }) satisfies CheckSourceProject;
        const locations = sourceLocationsForProject(project);
        const descriptors = yield* ontologyService
            .discoverDataSources(locations.ontology, true)
            .pipe(Effect.mapError(sourceError(loaded.projectRoot)));
        const rootSources = yield* ontologyService
            .captureDataSources(descriptors)
            .pipe(Effect.mapError(sourceError(loaded.projectRoot)));
        const shapes = yield* ontologyService
            .discoverShapeSources(locations.shapes, locations.shapes.length > 0)
            .pipe(Effect.mapError(sourceError(loaded.projectRoot)));
        const questions = yield* ontologyService
            .discoverCompetencyQuestions(locations.competencyQuestions, locations.competencyQuestions.length > 0)
            .pipe(Effect.mapError(sourceError(loaded.projectRoot)));
        const evidence = yield* dependencyEvidence(loaded, manifestService, reader, files);
        return yield* Effect.try({
            try: () => {
                const manifestBytes = files.read(loaded.filePath);
                return lintProjectInput(
                    captureLintInput({
                        loaded,
                        manifestText: manifestBytes === null ? null : new TextDecoder().decode(manifestBytes),
                        files: files.list(loaded.projectRoot),
                        rootSources,
                        auxiliaryTexts: [...shapes.map((shape) => shape.text), ...questions.map((item) => item.text)],
                        lock: evidence.lock,
                        dependencies: evidence.dependencies,
                        dependenciesUnavailableReason: evidence.reason,
                        releaseVersion: options.releaseVersion ?? null,
                    }),
                );
            },
            catch: sourceError(loaded.projectRoot),
        });
    }).pipe(Effect.mapError(operational('The project lint could not complete')));
}

export interface LintProjectServiceShape {
    readonly lint: (options?: LintProjectOptions) => Effect.Effect<LintReport, LintProjectError>;
}

export const LintProjectService = Context.Service<LintProjectServiceShape>('@erden/project/LintProjectService');

export function makeLintProjectService(
    manifest: Context.Service.Shape<typeof ManifestService>,
    ontology: Context.Service.Shape<typeof OntologyService>,
    installedClosureReader: InstalledClosureReaderShape = nodeInstalledClosureReader,
    files: LintProjectFilesPort = nodeLintProjectFilesPort,
): LintProjectServiceShape {
    return Object.freeze({
        lint: (options = {}) => runLintProject(options, manifest, ontology, installedClosureReader, files),
    });
}

export function lintProject(
    options: LintProjectOptions = {},
): Effect.Effect<LintReport, LintProjectError, Context.Service.Identifier<typeof LintProjectService>> {
    return Effect.gen(function* () {
        const service = yield* Effect.service(LintProjectService);
        return yield* service.lint(options);
    });
}

export function defineLintProjectOperation(
    options: LintProjectOptions = {},
): ApplicationOperation<
    'LintProject',
    LintReport,
    LintProjectError,
    Context.Service.Identifier<typeof LintProjectService>
> {
    return Object.freeze({ name: 'LintProject', effect: lintProject(options) });
}

export const nodeLintProjectService = makeLintProjectService(
    makeManifestService(),
    makeOntologyService(makeNodeOntologyPorts()),
    nodeInstalledClosureReader,
    nodeLintProjectFilesPort,
);
