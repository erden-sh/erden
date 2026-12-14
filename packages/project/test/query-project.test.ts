import { existsSync, mkdirSync, readdirSync, readFileSync, writeFileSync } from 'node:fs';
import { homedir } from 'node:os';
import { join, posix, win32 } from 'node:path';

import { Effect } from 'effect';
import { afterEach, describe, expect, it } from 'vitest';

import {
    makeEmptyLockfile,
    nodeCurrentToolchainService,
    normalizeManifestV1,
    serializeLockfile,
    serializeManifestV1,
    type LoadedManifestV1,
} from '@erden/contracts';
import {
    makeNodeOntologyPorts,
    makeOntologyService,
    nodeReasonerService,
    type ReasonerServiceShape,
} from '@erden/ontology';
import { encodePackage } from '@erden/package-format';

import { cleanupTestTempRoot, makeTestTempRoot } from '../../../scripts/lib/test-temp-root.mjs';
import {
    disabledEntailmentCache,
    makeCheckProjectService,
    makeFixtureDependencyRegistry,
    makeManifestService,
    makeNodeEntailmentCache,
    defaultEntailmentCacheDirectory,
    nodeEntailmentCache,
    makeNodeInstallProjectService,
    makeQueryProjectService,
    renderCheckProjectReport,
    runLocalQuery,
    type EntailmentCachePort,
    type PreparedProjectQuery,
    type QueryProjectOptions,
} from '../src/index.js';

const tempRoots: string[] = [];
const CURRENT_TOOLCHAIN = Effect.runSync(nodeCurrentToolchainService.inspect());

afterEach(() => {
    for (const root of tempRoots.splice(0)) {
        cleanupTestTempRoot(root);
    }
});

function tempRoot(): string {
    const root = makeTestTempRoot('erden-query-project-');
    tempRoots.push(root);
    return root;
}

function write(path: string, text: string): void {
    writeFileSync(path, text, { encoding: 'utf8', mode: 0o644 });
}

const PREFIXES = `@prefix ex: <https://example.test/root#> .
@prefix owl: <http://www.w3.org/2002/07/owl#> .
@prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .
`;
const ONTOLOGY = `${PREFIXES}<https://example.test/root> a owl:Ontology .
ex:Dog a owl:Class ; rdfs:subClassOf ex:Animal .
ex:Animal a owl:Class .
ex:rex a ex:Dog .
`;

function writeProject(
    files: Readonly<Record<string, string>>,
    options: Readonly<{
        sources?: ReadonlyArray<string>;
        questions?: ReadonlyArray<string>;
        dependencies?: Readonly<Record<string, string>>;
        outsideProfile?: 'report';
    }> = {},
): string {
    const root = tempRoot();
    for (const [name, text] of Object.entries(files)) {
        write(join(root, name), text);
    }
    const manifest: LoadedManifestV1['manifest'] = normalizeManifestV1({
        schemaVersion: 1,
        canonicalIri: 'https://example.test/root',
        alias: '@example/root',
        ownedIriPrefixes: ['https://example.test/root#'],
        sources: {
            ontology: [...(options.sources ?? ['ontology.ttl'])],
            competencyQuestions: [...(options.questions ?? [])],
        },
        dependencies: options.dependencies ?? {},
        ...(options.outsideProfile === undefined ? {} : { outsideProfile: options.outsideProfile }),
    });
    write(join(root, 'erden.config.json'), serializeManifestV1(manifest, 'json'));
    if (Object.keys(manifest.dependencies).length === 0) {
        write(join(root, 'erden.lock'), serializeLockfile(makeEmptyLockfile(manifest, CURRENT_TOOLCHAIN)));
    }
    return root;
}

function counting(reasoner: ReasonerServiceShape): { service: ReasonerServiceShape; calls: () => number } {
    let calls = 0;
    return {
        service: Object.freeze({
            ...reasoner,
            decideAndMaterialize: (...input: Parameters<ReasonerServiceShape['decideAndMaterialize']>) => {
                calls += 1;
                return reasoner.decideAndMaterialize(...input);
            },
        }),
        calls: () => calls,
    };
}

function queryService(cache: EntailmentCachePort = disabledEntailmentCache, reasoner = nodeReasonerService) {
    return makeQueryProjectService(
        makeManifestService(),
        makeOntologyService(makeNodeOntologyPorts()),
        reasoner,
        undefined,
        undefined,
        undefined,
        cache,
    );
}

async function prepare(root: string, options: QueryProjectOptions = {}, service = queryService()) {
    return await Effect.runPromise(service.prepare({ from: root, ...options }));
}

async function ask(prepared: PreparedProjectQuery, query: string): Promise<boolean> {
    const answer = await runLocalQuery({
        ...prepared.dataset,
        query,
        format: 'json',
        milliseconds: 30_000,
    });
    if (answer.outcome !== 'complete') {
        throw new Error(`query did not complete: ${JSON.stringify(answer)}`);
    }
    return (JSON.parse(answer.text) as { boolean: boolean }).boolean;
}

const REX_IS_ANIMAL = 'ASK { <https://example.test/root#rex> a <https://example.test/root#Animal> }';

describe('QueryProject', () => {
    it('answers entailed when reasoning succeeds and asserted when asked, each complete', async () => {
        const root = writeProject({ 'ontology.ttl': ONTOLOGY });
        const entailed = await prepare(root);
        expect(entailed).toMatchObject({ regime: 'entailed', reasons: [], entailedUnavailable: false });
        expect(entailed.entailment).toMatchObject({
            profile: { id: 'erden-required-constructs-v2' },
            reasoner: { name: 'erden-reasoner' },
            cached: false,
        });
        expect(entailed.dataset.quadCounts.inferred).toBeGreaterThan(0);
        expect(await ask(entailed, REX_IS_ANIMAL)).toBe(true);
        expect(
            await ask(
                entailed,
                'ASK { GRAPH <urn:erden:release-query:v1:graph:inferred> { <https://example.test/root#rex> a <https://example.test/root#Animal> } }',
            ),
        ).toBe(true);
        const asserted = await prepare(root, { regime: 'asserted' });
        expect(asserted).toMatchObject({ regime: 'asserted', reasons: [], entailment: null });
        expect(await ask(asserted, REX_IS_ANIMAL)).toBe(false);
    });

    it('reuses the inferences check or an earlier query kept for the same inputs, and only those', async () => {
        const root = writeProject({ 'ontology.ttl': ONTOLOGY });
        const cache = makeNodeEntailmentCache(join(tempRoot(), 'cache'));
        const reasoner = counting(nodeReasonerService);
        const report = await Effect.runPromise(
            makeCheckProjectService(
                makeManifestService(),
                makeOntologyService(makeNodeOntologyPorts()),
                nodeReasonerService,
                undefined,
                undefined,
                undefined,
                cache,
            ).check({ from: root }),
        );
        expect(report.outcome).toBe('passed');
        const fromCheck = await prepare(root, {}, queryService(cache, reasoner.service));
        expect(fromCheck.entailment).toMatchObject({ cached: true, inputDigest: report.reasoning.inputDigest });
        expect(reasoner.calls()).toBe(0);
        expect(await ask(fromCheck, REX_IS_ANIMAL)).toBe(true);
        write(join(root, 'ontology.ttl'), `${ONTOLOGY}ex:fido a ex:Dog .\n`);
        const changed = await prepare(root, {}, queryService(cache, reasoner.service));
        expect(changed.entailment).toMatchObject({ cached: false });
        expect(reasoner.calls()).toBe(1);
        expect(
            await ask(changed, 'ASK { <https://example.test/root#fido> a <https://example.test/root#Animal> }'),
        ).toBe(true);
    });

    it('keeps inferences where the environment names the cache when they are written, not when it was made', async () => {
        // The services that hold this process's cache are made at import, so it reads its directory at each use. Both
        // variables move, XDG_CACHE_HOME for Unix and LOCALAPPDATA for Windows, and the directory expected is the one
        // the cache's own rule names for this platform.
        const made = join(tempRoot(), 'made');
        const used = join(tempRoot(), 'used');
        const previous = { XDG_CACHE_HOME: process.env.XDG_CACHE_HOME, LOCALAPPDATA: process.env.LOCALAPPDATA };
        function point(directory: string): void {
            process.env.XDG_CACHE_HOME = directory;
            process.env.LOCALAPPDATA = directory;
        }
        try {
            point(made);
            const cache = nodeEntailmentCache();
            point(used);
            const directory = defaultEntailmentCacheDirectory(process.env, process.platform, homedir());
            expect(directory?.startsWith(used)).toBe(true);
            const root = writeProject({ 'ontology.ttl': ONTOLOGY });
            expect((await prepare(root, {}, queryService(cache))).entailment).toMatchObject({ cached: false });
            expect(readdirSync(directory as string)).toHaveLength(1);
            expect(existsSync(made)).toBe(false);
            expect((await prepare(root, {}, queryService(cache))).entailment).toMatchObject({ cached: true });
        } finally {
            if (previous.XDG_CACHE_HOME === undefined) {
                delete process.env.XDG_CACHE_HOME;
            } else {
                process.env.XDG_CACHE_HOME = previous.XDG_CACHE_HOME;
            }
            if (previous.LOCALAPPDATA === undefined) {
                delete process.env.LOCALAPPDATA;
            } else {
                process.env.LOCALAPPDATA = previous.LOCALAPPDATA;
            }
        }
    });

    it('names the cache directory from LOCALAPPDATA on Windows and XDG_CACHE_HOME on Linux and macOS', () => {
        // Each platform's paths are built with that platform's path module, from a fake root of its form.
        const unixRoot = posix.join(posix.sep, 'erden-test-root');
        const windowsRoot = win32.join('D:\\', 'erden-test-root');
        const environment = {
            XDG_CACHE_HOME: posix.join(unixRoot, 'xdg'),
            LOCALAPPDATA: win32.join(windowsRoot, 'local'),
        };
        expect(defaultEntailmentCacheDirectory(environment, 'win32', undefined)).toBe(
            win32.join(windowsRoot, 'local', 'Erden', 'cache', 'entailments', 'v1'),
        );
        for (const platform of ['linux', 'darwin'] as const) {
            expect(defaultEntailmentCacheDirectory(environment, platform, undefined)).toBe(
                posix.join(unixRoot, 'xdg', 'erden', 'entailments', 'v1'),
            );
            expect(defaultEntailmentCacheDirectory({}, platform, posix.join(unixRoot, 'home'))).toBe(
                posix.join(unixRoot, 'home', '.cache', 'erden', 'entailments', 'v1'),
            );
        }
    });

    it('reasons again over a kept entry whose provenance is not the current reasoner and profile', async () => {
        const root = writeProject({ 'ontology.ttl': ONTOLOGY });
        const directory = join(tempRoot(), 'cache');
        const cache = makeNodeEntailmentCache(directory);
        const reasoner = counting(nodeReasonerService);
        const first = await prepare(root, {}, queryService(cache, reasoner.service));
        expect(first.entailment).toMatchObject({ cached: false });
        const [name] = readdirSync(directory).filter((item) => item.endsWith('.json'));
        const file = join(directory, name as string);
        const kept = JSON.parse(readFileSync(file, 'utf8')) as Record<string, unknown>;
        const reasonerField = kept.reasoner as Record<string, unknown>;
        const profileField = kept.profile as Record<string, unknown>;
        const forged = [
            { ...kept, reasoner: { ...reasonerField, version: '0.0.1' } },
            { ...kept, reasoner: { ...reasonerField, calculusDigest: `sha256:${'0'.repeat(64)}` } },
            { ...kept, reasoner: { ...reasonerField, name: 'another-reasoner' } },
            { ...kept, profile: { ...profileField, id: 'another-profile' } },
            { ...kept, profile: { ...profileField, digest: `sha256:${'0'.repeat(64)}` } },
            { ...kept, inputDigest: 'forged' },
            { ...kept, certificateDigest: 'forged' },
        ];
        for (const [index, entry] of forged.entries()) {
            writeFileSync(file, JSON.stringify(entry));
            const again = await prepare(root, {}, queryService(cache, reasoner.service));
            expect(again.entailment).toMatchObject({ cached: false });
            expect(reasoner.calls()).toBe(index + 2);
        }
        writeFileSync(file, JSON.stringify(kept));
        const reused = await prepare(root, {}, queryService(cache, reasoner.service));
        expect(reused.entailment).toMatchObject({ cached: true });
        expect(reasoner.calls()).toBe(forged.length + 1);
    });

    it('answers from the sources that parse and names each one that does not', async () => {
        const root = writeProject(
            { 'ontology.ttl': ONTOLOGY, 'broken.ttl': `${PREFIXES}ex:cat a .\n` },
            { sources: ['broken.ttl', 'ontology.ttl', 'missing.ttl'] },
        );
        const prepared = await prepare(root);
        expect(prepared.regime).toBe('entailed');
        expect(prepared.reasons).toEqual([
            {
                code: 'sources-unparsed',
                sources: [
                    expect.objectContaining({ file: 'missing.ttl', line: null }),
                    expect.objectContaining({
                        file: 'broken.ttl',
                        line: 4,
                        code: 'TURTLE_SOURCE_PARSE_ERROR',
                        message: expect.not.stringContaining('broken.ttl') as string,
                    }),
                ],
            },
        ]);
        expect(await ask(prepared, REX_IS_ANIMAL)).toBe(true);
    });

    it('falls back to asserted, labeled, when the reasoner refuses, and keeps the refusal', async () => {
        const root = writeProject({ 'ontology.ttl': ONTOLOGY });
        const cache = makeNodeEntailmentCache(join(tempRoot(), 'cache'));
        const reasoner = counting(nodeReasonerService);
        const limits = {
            maxWallTimeMs: 30_000,
            maxInputAxioms: 1,
            maxInferences: 100_000,
            maxRequestBytes: 16_777_216,
        };
        const first = await prepare(root, { reasonerLimits: limits }, queryService(cache, reasoner.service));
        expect(first).toMatchObject({ regime: 'asserted', entailment: null, entailedUnavailable: false });
        expect(first.reasons).toEqual([{ code: 'entailment-unavailable', cause: expect.any(String) as string }]);
        const again = await prepare(
            root,
            { reasonerLimits: limits, regime: 'entailed' },
            queryService(cache, reasoner.service),
        );
        expect(reasoner.calls()).toBe(1);
        expect(again).toMatchObject({ regime: 'asserted', entailedUnavailable: true, reasons: first.reasons });
        const defaults = await prepare(root, {}, queryService(cache, reasoner.service));
        expect(defaults.regime).toBe('entailed');
        expect(reasoner.calls()).toBe(2);
    });

    it('never answers entailed over an inconsistent ontology', async () => {
        const root = writeProject({
            'ontology.ttl': `${ONTOLOGY}ex:Cat a owl:Class ; owl:disjointWith ex:Dog .\nex:rex a ex:Cat .\n`,
        });
        const prepared = await prepare(root);
        expect(prepared).toMatchObject({
            regime: 'asserted',
            reasons: [{ code: 'entailment-unavailable', cause: 'global-inconsistency' }],
        });
    });

    it('counts the statements a report-mode project leaves out of reasoning', async () => {
        const root = writeProject(
            {
                'ontology.ttl': `${ONTOLOGY}ex:Cat a owl:Class ; owl:equivalentClass [ a owl:Class ; owl:complementOf ex:Dog ] .\n`,
            },
            { outsideProfile: 'report' },
        );
        const prepared = await prepare(root);
        expect(prepared.regime).toBe('entailed');
        expect(prepared.reasons).toEqual([{ code: 'statements-outside-profile', count: expect.any(Number) as number }]);
    });

    it('answers over the project alone when its dependencies are not installed', async () => {
        const root = writeProject({ 'ontology.ttl': ONTOLOGY }, { dependencies: { '@example/dependency': '^1.0.0' } });
        const prepared = await prepare(root, { regime: 'asserted' });
        expect(prepared.reasons).toEqual([{ code: 'dependencies-missing', cause: 'CHECK_LOCK_MISSING' }]);
        expect(await ask(prepared, 'ASK { <https://example.test/root#rex> a <https://example.test/root#Dog> }')).toBe(
            true,
        );
    });

    it('answers over installed dependencies too', async () => {
        const workspace = tempRoot();
        const projectRoot = join(workspace, 'consumer');
        mkdirSync(projectRoot, { recursive: true });
        const dependencyManifest = normalizeManifestV1({
            schemaVersion: 1,
            canonicalIri: 'https://example.test/dependency',
            alias: '@example/dependency',
            ownedIriPrefixes: ['https://example.test/dependency#'],
            dependencies: {},
            sources: { ontology: ['ontology.ttl'] },
        });
        const encoded = encodePackage({
            canonicalIri: dependencyManifest.canonicalIri,
            version: '1.0.0',
            dependencies: [],
            validator: CURRENT_TOOLCHAIN.validator,
            reasoner: CURRENT_TOOLCHAIN.reasoner,
            files: [
                {
                    path: 'erden.config.json',
                    bytes: serializeManifestV1(dependencyManifest, 'json'),
                    executable: false,
                },
                {
                    path: 'erden.lock',
                    bytes: serializeLockfile(makeEmptyLockfile(dependencyManifest, CURRENT_TOOLCHAIN)),
                    executable: false,
                },
                {
                    path: 'ontology.ttl',
                    bytes: '@prefix dep: <https://example.test/dependency#> .\n@prefix owl: <http://www.w3.org/2002/07/owl#> .\ndep:Animal a owl:Class .\n',
                    executable: false,
                },
            ],
        });
        const registry = makeFixtureDependencyRegistry({
            registryOrigin: 'https://registry.example',
            aliases: [{ alias: '@example/dependency', canonicalIri: dependencyManifest.canonicalIri }],
            packages: [
                {
                    canonicalIri: dependencyManifest.canonicalIri,
                    version: '1.0.0',
                    archiveSha256: encoded.archiveSha256,
                    manifest: encoded.manifest,
                    archive: encoded.archiveBytes,
                },
            ],
        });
        const manifest = normalizeManifestV1({
            schemaVersion: 1,
            canonicalIri: 'https://example.test/root',
            alias: '@example/root',
            ownedIriPrefixes: ['https://example.test/root#'],
            registry: 'https://registry.example',
            dependencies: { '@example/dependency': '^1.0.0' },
            sources: { ontology: ['ontology.ttl'] },
        });
        write(join(projectRoot, 'erden.config.json'), serializeManifestV1(manifest, 'json'));
        write(
            join(projectRoot, 'ontology.ttl'),
            `${PREFIXES}ex:Dog a owl:Class ; rdfs:subClassOf <https://example.test/dependency#Animal> .\nex:rex a ex:Dog .\n`,
        );
        await Effect.runPromise(
            makeNodeInstallProjectService(registry).install({ from: projectRoot, storeRoot: join(workspace, 'store') }),
        );
        const prepared = await prepare(projectRoot);
        expect(prepared).toMatchObject({ regime: 'entailed', reasons: [] });
        expect(
            await ask(prepared, 'ASK { <https://example.test/root#rex> a <https://example.test/dependency#Animal> }'),
        ).toBe(true);
    });
});

const QUESTION = `# @ask     Is Rex an animal?
# @expect  rows == 1
# @from    ontology.ttl
SELECT ?x WHERE { ?x a <https://example.test/root#Animal> }
`;
const ASSERTED_QUESTION = `# @ask     Which dogs do the files name?
# @expect  results dogs.srj
# @from    ontology.ttl
# @regime  asserted
SELECT ?x WHERE { ?x a <https://example.test/root#Dog> }
`;
const DOGS = JSON.stringify({
    head: { vars: ['x'] },
    results: { bindings: [{ x: { type: 'uri', value: 'https://example.test/root#rex' } }] },
});

function checkService() {
    return makeCheckProjectService(
        makeManifestService(),
        makeOntologyService(makeNodeOntologyPorts()),
        nodeReasonerService,
    );
}

describe('competency questions with regimes, expected results, and advisory runs', () => {
    it('loads the questions a query asks for, and skips reasoning when every one pins asserted', async () => {
        const root = writeProject(
            { 'ontology.ttl': ONTOLOGY, 'q.rq': QUESTION, 'dogs.rq': ASSERTED_QUESTION, 'dogs.srj': DOGS },
            { questions: ['q.rq', 'dogs.rq'] },
        );
        const reasoner = counting(nodeReasonerService);
        const all = await prepare(root, { questions: 'all' }, queryService(disabledEntailmentCache, reasoner.service));
        expect(all.questions.map((item) => item.id)).toEqual([
            'root:competency-questions:0000',
            'root:competency-questions:0001',
        ]);
        expect(all.regime).toBe('entailed');
        expect(all.dataset.sourceGraphs).toEqual(['urn:erden:source:root:ontology:0000']);
        const asserted = await prepare(
            root,
            {
                questions: [
                    { name: 'dogs.rq', path: join(root, 'dogs.rq') },
                    { name: 'nope', path: join(root, 'nope') },
                ],
            },
            queryService(disabledEntailmentCache, reasoner.service),
        );
        expect(asserted.questions.map((item) => item.id)).toEqual(['root:competency-questions:0001']);
        expect(asserted.unknownQuestions).toEqual(['nope']);
        expect(asserted.regime).toBe('asserted');
        expect(reasoner.calls()).toBe(1);
    });

    it('judges questions in a passing check by their regime and expected results', async () => {
        const root = writeProject(
            { 'ontology.ttl': ONTOLOGY, 'q.rq': QUESTION, 'dogs.rq': ASSERTED_QUESTION, 'dogs.srj': DOGS },
            { questions: ['q.rq', 'dogs.rq'] },
        );
        const report = await Effect.runPromise(checkService().check({ from: root }));
        expect(report.outcome).toBe('passed');
        expect(report.stages.competencyQuestions.details?.questions.map((item) => [item.ok, item.regime])).toEqual([
            [true, undefined],
            [true, 'asserted'],
        ]);
        expect(report.advisoryCompetencyQuestions).toBeUndefined();
    });

    it('reports questions as advisory when reasoning fails, without changing the verdict', async () => {
        const root = writeProject(
            {
                'ontology.ttl': `${ONTOLOGY}ex:Cat a owl:Class ; owl:disjointWith ex:Dog .\nex:rex a ex:Cat .\n`,
                'q.rq': QUESTION,
                'dogs.rq': ASSERTED_QUESTION,
                'dogs.srj': DOGS,
            },
            { questions: ['q.rq', 'dogs.rq'] },
        );
        const report = await Effect.runPromise(checkService().check({ from: root }));
        expect(report.outcome).toBe('failed');
        expect(report.stages.competencyQuestions.status).toBe('not-run');
        expect(report.advisoryCompetencyQuestions).toMatchObject({
            regime: 'asserted',
            entailmentUnavailable: 'global-inconsistency',
            questions: [
                { file: 'q.rq', ok: false, rows: 0, regime: 'asserted', entailmentUnavailable: 'global-inconsistency' },
                { file: 'dogs.rq', ok: true, regime: 'asserted' },
            ],
        });
        expect(renderCheckProjectReport(report)).toContain(
            'Competency questions (advisory: reasoning did not complete',
        );
    });

    it('lists advisory question results under a check error when reasoning cannot run', async () => {
        const root = writeProject(
            { 'ontology.ttl': ONTOLOGY, 'dogs.rq': ASSERTED_QUESTION, 'dogs.srj': DOGS },
            { questions: ['dogs.rq'] },
        );
        const outcome = await Effect.runPromise(
            Effect.result(
                checkService().check({
                    from: root,
                    reasonerLimits: {
                        maxWallTimeMs: 30_000,
                        maxInputAxioms: 1,
                        maxInferences: 100_000,
                        maxRequestBytes: 16_777_216,
                    },
                }),
            ),
        );
        if (outcome._tag === 'Success') {
            expect(outcome.success.advisoryCompetencyQuestions?.questions).toMatchObject([
                { file: 'dogs.rq', ok: true },
            ]);
        } else {
            expect(outcome.failure.diagnostics).toContainEqual(
                expect.objectContaining({ code: 'advisory-competency-question', file: 'dogs.rq' }),
            );
        }
    });
});
