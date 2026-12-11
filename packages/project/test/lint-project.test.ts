import { mkdirSync, rmSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';

import { Effect } from 'effect';
import { afterEach, describe, expect, it } from 'vitest';

import {
    makeEmptyLockfile,
    nodeCurrentToolchainService,
    normalizeManifestV1,
    serializeLockfile,
    serializeManifestV1,
} from '@erden/contracts';
import { encodePackage } from '@erden/package-format';

import { cleanupTestTempRoot, makeTestTempRoot } from '../../../scripts/lib/test-temp-root.mjs';
import {
    LintProjectError,
    makeFixtureDependencyRegistry,
    makeNodeInstallProjectService,
    nodeLintProjectService,
    renderLintError,
    type LintReport,
} from '../src/index.js';

const TOOLCHAIN = Effect.runSync(nodeCurrentToolchainService.inspect());
const DEPENDENCY = 'https://example.test/lint-dependency';
const ROOT = 'https://example.test/lint-consumer';
const OWL = '@prefix owl: <http://www.w3.org/2002/07/owl#> .\n';
const roots: string[] = [];

afterEach(() => {
    for (const root of roots.splice(0)) {
        cleanupTestTempRoot(root);
    }
});

function tempRoot(): string {
    const root = makeTestTempRoot('erden-lint-project-');
    roots.push(root);
    return root;
}

function write(root: string, files: Readonly<Record<string, string>>): void {
    for (const [path, text] of Object.entries(files)) {
        mkdirSync(join(root, path, '..'), { recursive: true });
        writeFileSync(join(root, path), text, { mode: 0o644 });
    }
}

function manifest(extra: Readonly<Record<string, unknown>> = {}) {
    return normalizeManifestV1({
        schemaVersion: 1,
        canonicalIri: ROOT,
        alias: '@example/lint-consumer',
        ownedIriPrefixes: [`${ROOT}#`],
        registry: 'https://registry.example',
        sources: { ontology: ['ontology.ttl'] },
        ...extra,
    });
}

const ONTOLOGY = `${OWL}@prefix root: <${ROOT}#> .\n<${ROOT}> a owl:Ontology .\nroot:A a owl:Class .\n`;

async function lint(from: string, releaseVersion?: string): Promise<LintReport> {
    return await Effect.runPromise(
        nodeLintProjectService.lint({ from, ...(releaseVersion === undefined ? {} : { releaseVersion }) }),
    );
}

/** A consumer with one installed dependency whose sources also declare a second ontology. */
async function installedProject(rootOntology: string) {
    const workspace = tempRoot();
    const projectRoot = join(workspace, 'consumer');
    mkdirSync(projectRoot, { recursive: true });
    const dependencyManifest = normalizeManifestV1({
        schemaVersion: 1,
        canonicalIri: DEPENDENCY,
        alias: '@example/lint-dependency',
        ownedIriPrefixes: [`${DEPENDENCY}#`],
        dependencies: {},
        sources: { ontology: ['ontology.ttl'] },
    });
    const encoded = encodePackage({
        canonicalIri: DEPENDENCY,
        version: '1.0.0',
        dependencies: [],
        validator: TOOLCHAIN.validator,
        reasoner: TOOLCHAIN.reasoner,
        files: [
            { path: 'erden.config.json', bytes: serializeManifestV1(dependencyManifest, 'json'), executable: false },
            {
                path: 'erden.lock',
                bytes: serializeLockfile(makeEmptyLockfile(dependencyManifest, TOOLCHAIN)),
                executable: false,
            },
            {
                path: 'ontology.ttl',
                bytes: `${OWL}@prefix dep: <${DEPENDENCY}#> .\n<${DEPENDENCY}> a owl:Ontology ; owl:versionIRI <${DEPENDENCY}/1.0.0> .\ndep:Thing a owl:Class .\n`,
                executable: false,
            },
        ],
    });
    const registry = makeFixtureDependencyRegistry({
        registryOrigin: 'https://registry.example',
        aliases: [{ alias: '@example/lint-dependency', canonicalIri: DEPENDENCY }],
        packages: [
            {
                canonicalIri: DEPENDENCY,
                version: '1.0.0',
                archiveSha256: encoded.archiveSha256,
                manifest: encoded.manifest,
                archive: encoded.archiveBytes,
            },
        ],
    });
    write(projectRoot, {
        'erden.config.json': serializeManifestV1(
            manifest({ dependencies: { '@example/lint-dependency': '^1.0.0' } }),
            'json',
        ),
        'ontology.ttl': rootOntology,
        LICENSE: 'license\n',
        NOTICE: 'notice\n',
    });
    await Effect.runPromise(
        makeNodeInstallProjectService(registry).install({ from: projectRoot, storeRoot: join(workspace, 'store') }),
    );
    return projectRoot;
}

describe('LintProject on a project directory', () => {
    it('lints a dependency-free project without a lock, a registry or the reasoner', async () => {
        const root = tempRoot();
        write(root, { 'erden.config.json': serializeManifestV1(manifest(), 'json'), 'ontology.ttl': ONTOLOGY });
        const report = await lint(root);
        expect(report.outcome).toBe('passed');
        expect(report.skipped).toEqual([]);
        expect(report.project).toEqual({
            canonicalIri: ROOT,
            alias: '@example/lint-consumer',
            manifest: 'erden.config.json',
            releaseVersion: null,
        });
        expect(report.findings.map((finding) => finding.rule)).toEqual([
            'erden/missing-license',
            'erden/missing-notice',
        ]);
        write(root, { LICENSE: 'license\n', 'NOTICE.md': 'notice\n' });
        expect((await lint(root)).findings).toEqual([]);
    });

    it('finds the manifest from a subdirectory and reads a directory selector', async () => {
        const root = tempRoot();
        write(root, {
            'erden.config.json': serializeManifestV1(manifest({ sources: { ontology: ['ontology'] } }), 'json'),
            'ontology/a.ttl': ONTOLOGY,
            'ontology/b.ttl': `${OWL}<https://example.test/elsewhere/b> a owl:Ontology ; owl:imports <https://example.test/missing> .\n`,
            LICENSE: 'license\n',
            NOTICE: 'notice\n',
        });
        const report = await lint(join(root, 'ontology'));
        expect(report.outcome).toBe('failed');
        expect(report.findings.map((finding) => [finding.rule, finding.file, finding.line])).toEqual([
            ['erden/import-without-dependency', 'ontology/b.ttl', 2],
        ]);
    });

    it('resolves imports and terms against the installed closure', async () => {
        const root = await installedProject(
            `${OWL}@prefix dep: <${DEPENDENCY}#> .\n@prefix root: <${ROOT}#> .\n<${ROOT}> a owl:Ontology ; owl:imports <${DEPENDENCY}/1.0.0> .\nroot:A a owl:Class ; owl:equivalentClass dep:Thing .\n`,
        );
        const report = await lint(root, '1.0.0');
        expect(report.skipped).toEqual([]);
        expect(report.findings).toEqual([]);
        expect(report.project.releaseVersion).toBe('1.0.0');
    });

    it('warns about the installed dependency when nothing uses it', async () => {
        const root = await installedProject(ONTOLOGY);
        const report = await lint(root);
        expect(report.outcome).toBe('passed');
        expect(report.findings.map((finding) => [finding.rule, finding.file, finding.line])).toEqual([
            ['erden/unused-dependency', 'erden.config.json', 16],
        ]);
    });

    it('skips the dependency rules, with the reason, when the lock or the installation is missing', async () => {
        const root = await installedProject(ONTOLOGY);
        rmSync(join(root, '.erden'), { recursive: true, force: true });
        const uninstalled = await lint(root);
        expect(uninstalled.outcome).toBe('passed');
        expect(uninstalled.skipped.map((item) => item.rule)).toEqual([
            'erden/import-without-dependency',
            'erden/transitive-dependency-use',
            'erden/unused-dependency',
            'erden/term-outside-owned-prefix',
        ]);
        expect(uninstalled.skipped[0]?.reason).toBe(
            'The locked dependencies are not installed, or the installation is not valid; run erden install',
        );
        rmSync(join(root, 'erden.lock'));
        expect((await lint(root)).skipped[0]?.reason).toBe(
            'There is no erden.lock, so the dependencies are unknown; run erden install',
        );
    });

    it('skips the dependency rules when the lock was resolved for other dependencies', async () => {
        const root = await installedProject(ONTOLOGY);
        write(root, {
            'erden.config.json': serializeManifestV1(
                manifest({ dependencies: { '@example/lint-dependency': '^2.0.0' } }),
                'json',
            ),
        });
        expect((await lint(root)).skipped[0]?.reason).toBe(
            'erden.lock does not match the dependencies in the manifest; run erden install',
        );
    });

    it('fails operationally, with the diagnostics, on an invalid manifest or an unreadable source', async () => {
        const root = tempRoot();
        write(root, {
            'erden.config.json': JSON.stringify({
                schemaVersion: 1,
                canonicalIri: ROOT,
                alias: '@example/lint-consumer',
                ownedIriPrefixes: [`${ROOT}#`],
                sources: { ontology: ['ontology.ttl'] },
                lint: { rules: { 'erden/unused-prefix': 'loud' } },
            }),
            'ontology.ttl': ONTOLOGY,
        });
        const invalid = await Effect.runPromise(Effect.flip(nodeLintProjectService.lint({ from: root })));
        expect(invalid).toBeInstanceOf(LintProjectError);
        expect(invalid.code).toBe('LINT_MANIFEST_INVALID');
        expect(renderLintError(invalid)).toBe(
            'Erden lint could not complete [LINT_MANIFEST_INVALID]: The project manifest could not be read\n  line 1, column 243: A lint rule severity is "off", "warn" or "error"\n',
        );
        write(root, { 'erden.config.json': serializeManifestV1(manifest(), 'json'), 'ontology.ttl': 'not turtle' });
        const unreadable = await Effect.runPromise(Effect.flip(nodeLintProjectService.lint({ from: root })));
        expect(unreadable.code).toBe('LINT_SOURCE_UNREADABLE');
        expect(renderLintError(unreadable)).toBe(
            'Erden lint could not complete [LINT_SOURCE_UNREADABLE]: A source the manifest names could not be read or parsed; erden check reports the details\n  ontology.ttl:1:1 Unexpected "not" on line 1.\n',
        );
    });
});
