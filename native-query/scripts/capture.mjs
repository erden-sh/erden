#!/usr/bin/env node
// Captures the goldens of native-query's differential harness from the Node.js CLI.
//
//   node native-query/scripts/capture.mjs
//
// Needs the built runtime (`pnpm run build:runtime`) and the engines (`node scripts/engine-cache.mjs ensure
// reasoner|shacl`), because `erden query` authenticates its toolchain before it answers. Reads
// native-query/tests/corpus/corpus.json and writes native-query/tests/goldens:
//
// - projects/<name>.nq (or .nq.sha256 when large) and .json: `QueryProjectService.prepare({ regime: 'asserted' })` of each corpus project (the
//   N-Quads the engine loads, its graphs and counts), from packages/project's build;
// - cli/<case>.<output>.json: the exit code and standard output of `node apps/cli/dist/bin.js query <project> --file
//   <query> --regime asserted --<output>`; for --sparql-json, --csv and --tsv the script also checks that standard
//   output is the engine's answer (runLocalQuery over the prepared dataset), so the goldens hold the engine's bytes;
// - engine/<case>.json: `runLocalQueries` batches (timeouts, traps, errors, entropy across queries);
// - sources/<case>.json: one RDF/XML or JSON-LD source through packages/ontology's `parseOntologySource`, as its
//   statements or the error the assembly reports;
// - now.json: one `NOW()` answer of the WebAssembly engine, for the clock test.
//
// The CLI runs with a scratch HOME and XDG directories, telemetry and update notices off, and no network use: the
// corpus projects declare no dependencies and the queries never leave the machine.

import { spawnSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import {
    chmodSync,
    cpSync,
    mkdirSync,
    mkdtempSync,
    readFileSync,
    readdirSync,
    realpathSync,
    rmSync,
    statSync,
    writeFileSync,
} from 'node:fs';
import { createRequire } from 'node:module';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';

const HERE = dirname(fileURLToPath(import.meta.url));
const CRATE = join(HERE, '..');
const REPO = join(CRATE, '..');
const CORPUS = join(CRATE, 'tests/corpus');
const LARGE_DATASET_BYTES = 256 * 1024;
const GOLDENS = join(CRATE, 'tests/goldens');
const BIN = join(REPO, 'apps/cli/dist/bin.js');

// Everything the Node.js modules read from the environment points into the scratch directory, before they load: the
// query service resolves its entailment cache directory when it is created.
const scratch = realpathSync(mkdtempSync(join(tmpdir(), 'erden-query-capture-')));
const environment = {
    PATH: process.env.PATH ?? '/usr/bin:/bin',
    HOME: join(scratch, 'home'),
    XDG_CACHE_HOME: join(scratch, 'cache'),
    XDG_CONFIG_HOME: join(scratch, 'config'),
    XDG_DATA_HOME: join(scratch, 'data'),
    ERDEN_TELEMETRY_DISABLED: '1',
    ERDEN_NO_UPDATE_NOTIFIER: '1',
    DO_NOT_TRACK: '1',
};
for (const [name, value] of Object.entries(environment)) {
    process.env[name] = value;
}
const ENTAILMENT_CACHE = join(scratch, 'cache', 'erden', 'entailments', 'v1');
/** Entailment cases are captured at this path: the cache key names each source by its absolute path. */
const ENTAILMENT_ROOT = '/tmp/erden-query-entailment';

const effectDirectory = realpathSync(join(REPO, 'packages/project/node_modules/effect'));
const { Effect } = await import(pathToFileURL(join(effectDirectory, 'dist/index.js')).href);
const { nodeCurrentToolchainService } = await import(
    pathToFileURL(join(REPO, 'packages/contracts/dist/index.js')).href
);
const { nodeQueryProjectService } = await import(pathToFileURL(join(REPO, 'packages/project/dist/index.js')).href);
const { runLocalQuery, runLocalQueries } = await import(
    pathToFileURL(join(REPO, 'packages/ontology/dist/local-query/index.js')).href
);

const { parseOntologySource } = await import(
    pathToFileURL(join(REPO, 'packages/ontology/dist/source-formats/parse.js')).href
);
const { Writer } = createRequire(join(REPO, 'packages/ontology/package.json'))('n3');

const corpus = JSON.parse(readFileSync(join(CORPUS, 'corpus.json'), 'utf8'));

/** The same text the harness builds (src/harness.rs, `query_text`). */
function queryText(spec) {
    if (typeof spec.query === 'string') {
        return readFileSync(join(CORPUS, spec.query), 'utf8');
    }
    if (typeof spec.text === 'string') {
        return spec.text;
    }
    const { kind, depth } = spec.generate;
    if (kind === 'groups') {
        return `SELECT * WHERE ${'{'.repeat(depth)}?s ?p ?o${'}'.repeat(depth)}`;
    }
    if (kind === 'parens') {
        return `SELECT * WHERE { FILTER(${'('.repeat(depth)}1${')'.repeat(depth)}) }`;
    }
    throw new Error(`unknown generated query ${kind}`);
}

/** A corpus project in the scratch directory (or under `parent`), with the modes the CLI requires. */
function scratchProject(name, parent = join(scratch, 'projects')) {
    const target = join(parent, name);
    rmSync(target, { recursive: true, force: true });
    cpSync(join(CORPUS, 'projects', name), target, { recursive: true });
    (function fix(path) {
        if (statSync(path).isDirectory()) {
            chmodSync(path, 0o755);
            for (const entry of readdirSync(path)) {
                fix(join(path, entry));
            }
        } else {
            chmodSync(path, 0o644);
        }
    })(target);
    return target;
}

function write(path, text) {
    mkdirSync(dirname(path), { recursive: true });
    writeFileSync(path, text, { mode: 0o644 });
}

/** The fields of a prepared query that native-query's `PreparedQuery::summary` gives. */
function preparedSummary(prepared) {
    return {
        canonicalIri: prepared.canonicalIri,
        manifestFile: prepared.manifestFile,
        regime: prepared.regime,
        entailment: prepared.entailment,
        entailedUnavailable: prepared.entailedUnavailable,
        reasons: prepared.reasons,
        dataset: {
            defaultGraph: prepared.dataset.defaultGraph,
            namedGraphs: prepared.dataset.namedGraphs,
            sourceGraphs: prepared.dataset.sourceGraphs,
            quadCounts: prepared.dataset.quadCounts,
        },
    };
}

function json(value) {
    return `${JSON.stringify(value, null, 2)}\n`;
}

function terminalSafeJson(text) {
    return text.replace(
        /[\u007f-\u009f\u061c\u200e\u200f\u2028\u2029\u202a-\u202e\u2066-\u2069]/gu,
        (character) => `\\u${character.charCodeAt(0).toString(16).padStart(4, '0')}`,
    );
}

function resultJson(result) {
    switch (result.outcome) {
        case 'complete':
            return { outcome: 'complete', text: result.text };
        case 'time-limit':
            return { outcome: 'time-limit' };
        default:
            return { outcome: result.outcome, message: result.message };
    }
}

// Every golden this script writes; release-query.json is capture-release-query.mjs's.
for (const name of ['cli', 'engine', 'entailment', 'projects', 'questions', 'sources', 'now.json']) {
    rmSync(join(GOLDENS, name), { recursive: true, force: true });
}
const prepared = new Map();
const problems = [];
try {
    for (const name of corpus.projects) {
        const root = scratchProject(name);
        const project = await Effect.runPromise(nodeQueryProjectService.prepare({ from: root, regime: 'asserted' }));
        if (project.regime !== 'asserted' || project.reasons.length > 0) {
            problems.push(`${name}: ${project.regime}, ${JSON.stringify(project.reasons)}`);
        }
        prepared.set(name, { root, project });
        // A large dataset is kept as its SHA-256 (the value that seeds the engine's blank-node labels), not its bytes.
        const nquads = project.dataset.nquads;
        rmSync(join(GOLDENS, 'projects', `${name}.nq`), { force: true });
        rmSync(join(GOLDENS, 'projects', `${name}.nq.sha256`), { force: true });
        if (Buffer.byteLength(nquads) > LARGE_DATASET_BYTES) {
            write(
                join(GOLDENS, 'projects', `${name}.nq.sha256`),
                `${createHash('sha256').update(nquads).digest('hex')}\n`,
            );
        } else {
            write(join(GOLDENS, 'projects', `${name}.nq`), nquads);
        }
        write(
            join(GOLDENS, 'projects', `${name}.json`),
            json({
                canonicalIri: project.canonicalIri,
                manifestFile: project.manifestFile,
                defaultGraph: project.dataset.defaultGraph,
                namedGraphs: project.dataset.namedGraphs,
                sourceGraphs: project.dataset.sourceGraphs,
                declared: project.dataset.quadCounts.declared,
            }),
        );
        process.stdout.write(`dataset ${name}: ${String(project.dataset.quadCounts.declared)} statements\n`);
    }

    // One RDF/XML or JSON-LD source through `parseOntologySource` (the guards, Oxigraph, the relabelling): its
    // statements as n3's N-Triples writer prints them, in the parser's order, or the error the assembly would report.
    const extensions = { 'application/rdf+xml': '.rdf', 'application/ld+json': '.jsonld' };
    for (const item of corpus.sources) {
        const descriptor = {
            id: 'root:ontology:0000',
            owner: 'root',
            locator: `/erden-query-corpus/source${extensions[item.mediaType]}`,
            baseIri: 'https://example.invalid/erden/query-corpus/sources',
            mediaType: item.mediaType,
        };
        const bytes =
            typeof item.base64 === 'string' ? Buffer.from(item.base64, 'base64') : Buffer.from(item.text, 'utf8');
        let golden;
        try {
            const { quads } = parseOntologySource(descriptor, bytes);
            const writer = new Writer({ format: 'N-Triples' });
            golden = {
                outcome: 'statements',
                lines: quads.map((quad) => writer.quadToString(quad.subject, quad.predicate, quad.object).trimEnd()),
            };
        } catch (cause) {
            golden = { outcome: 'error', code: cause?.code ?? null, reason: cause?.reason ?? null };
        }
        write(join(GOLDENS, 'sources', `${item.name}.json`), json(golden));
        process.stdout.write(
            `source ${item.name}: ${golden.outcome === 'error' ? `${golden.code} ${golden.reason}` : `${String(golden.lines.length)} statements`}\n`,
        );
    }

    for (const item of corpus.cli) {
        const { root, project } = prepared.get(item.project);
        const text = queryText(item);
        const file = join(scratch, 'queries', `${item.name}.rq`);
        write(file, text);
        for (const output of item.outputs) {
            const run = spawnSync(
                process.execPath,
                [BIN, 'query', root, '--file', file, '--regime', 'asserted', `--${output}`],
                { env: environment, encoding: 'utf8', maxBuffer: 1 << 28 },
            );
            write(join(GOLDENS, 'cli', `${item.name}.${output}.json`), json({ exit: run.status, stdout: run.stdout }));
            if (run.status !== 0) {
                problems.push(`cli ${item.name} --${output}: exit ${String(run.status)}: ${run.stderr}`);
                continue;
            }
            if (output !== 'json') {
                const format = output === 'sparql-json' ? 'json' : output;
                const answer = await runLocalQuery({
                    nquads: project.dataset.nquads,
                    defaultGraph: project.dataset.defaultGraph,
                    namedGraphs: project.dataset.namedGraphs,
                    query: text,
                    format,
                    milliseconds: 60_000,
                });
                const expected =
                    answer.outcome !== 'complete'
                        ? null
                        : output === 'sparql-json'
                          ? `${terminalSafeJson(answer.text)}${answer.text.endsWith('\n') ? '' : '\n'}`
                          : answer.text;
                if (expected !== run.stdout) {
                    problems.push(`cli ${item.name} --${output}: standard output is not the engine's answer`);
                }
            } else if (JSON.parse(run.stdout).dataset.quadCounts.declared !== project.dataset.quadCounts.declared) {
                problems.push(`cli ${item.name} --json: the quad count is not the prepared one`);
            }
            process.stdout.write(`cli ${item.name} --${output}\n`);
        }
    }

    for (const item of corpus.engine) {
        let dataset;
        if (typeof item.project === 'string') {
            const { project } = prepared.get(item.project);
            dataset = {
                nquads: project.dataset.nquads,
                defaultGraph: project.dataset.defaultGraph,
                namedGraphs: project.dataset.namedGraphs,
            };
        } else {
            dataset = {
                nquads: readFileSync(join(CORPUS, item.dataset), 'utf8'),
                defaultGraph: item.defaultGraph,
                namedGraphs: item.namedGraphs,
            };
        }
        const results = await runLocalQueries({
            nquads: dataset.nquads,
            queries: item.queries.map((spec) => ({
                query: queryText(spec),
                defaultGraph: dataset.defaultGraph,
                namedGraphs: dataset.namedGraphs,
                format: spec.format,
            })),
            milliseconds: item.milliseconds,
        });
        write(join(GOLDENS, 'engine', `${item.name}.json`), json({ results: results.map(resultJson) }));
        process.stdout.write(`engine ${item.name}: ${results.map((result) => result.outcome).join(', ')}\n`);
    }

    // The entailed regime: a cold run reasons and writes the cache; the warm run after it is what native-query
    // answers (src/dataset/entailment.rs).
    mkdirSync(ENTAILMENT_ROOT, { recursive: true });
    const toolchain = await Effect.runPromise(nodeCurrentToolchainService.inspect());
    write(join(GOLDENS, 'entailment', 'toolchain.json'), json({ reasoner: toolchain.reasoner }));
    for (const item of corpus.entailment) {
        const root = scratchProject(item.project, ENTAILMENT_ROOT);
        rmSync(ENTAILMENT_CACHE, { recursive: true, force: true });
        const options = { from: root, ...(item.regime === 'default' ? {} : { regime: item.regime }) };
        const cold = await Effect.runPromise(nodeQueryProjectService.prepare(options));
        const warm = await Effect.runPromise(nodeQueryProjectService.prepare(options));
        let cacheFiles = {};
        try {
            cacheFiles = Object.fromEntries(
                readdirSync(ENTAILMENT_CACHE)
                    .sort()
                    .map((name) => [name, readFileSync(join(ENTAILMENT_CACHE, name), 'utf8')]),
            );
        } catch {
            cacheFiles = {};
        }
        write(
            join(GOLDENS, 'entailment', `${item.name}.json`),
            json({
                root,
                cacheFiles,
                cold: preparedSummary(cold),
                warm: preparedSummary(warm),
                warmNquadsSha256: createHash('sha256').update(warm.dataset.nquads).digest('hex'),
            }),
        );
        process.stdout.write(
            `entailment ${item.name}: cold ${cold.regime} ${JSON.stringify(cold.reasons)}, warm ${warm.regime} cached=${String(warm.entailment?.cached)}, ${String(Object.keys(cacheFiles).length)} cache files\n`,
        );
    }
    // `erden query --questions`: a cold CLI run, then a warm one with the cache it left (src/questions.rs).
    for (const item of corpus.questions) {
        const root = scratchProject(item.project, ENTAILMENT_ROOT);
        rmSync(ENTAILMENT_CACHE, { recursive: true, force: true });
        const args = [BIN, 'query', root, ...item.args, '--questions', ...(item.selection ?? [])];
        function run() {
            const result = spawnSync(process.execPath, args, {
                cwd: root,
                env: environment,
                encoding: 'utf8',
                maxBuffer: 1 << 28,
            });
            return { exit: result.status, stdout: result.stdout, stderr: result.stderr };
        }
        const cold = run();
        const warm = run();
        let cacheFiles = {};
        try {
            cacheFiles = Object.fromEntries(
                readdirSync(ENTAILMENT_CACHE)
                    .sort()
                    .map((name) => [name, readFileSync(join(ENTAILMENT_CACHE, name), 'utf8')]),
            );
        } catch {
            cacheFiles = {};
        }
        write(join(GOLDENS, 'questions', `${item.name}.json`), json({ root, cacheFiles, cold, warm }));
        process.stdout.write(
            `questions ${item.name}: cold exit ${String(cold.exit)}, warm exit ${String(warm.exit)}\n`,
        );
    }
    rmSync(ENTAILMENT_ROOT, { recursive: true, force: true });

    const now = await runLocalQuery({
        nquads: '',
        defaultGraph: [],
        namedGraphs: [],
        query: readFileSync(join(CORPUS, 'queries/now.rq'), 'utf8'),
        format: 'json',
        milliseconds: 60_000,
    });
    write(join(GOLDENS, 'now.json'), json(resultJson(now)));
} finally {
    rmSync(scratch, { recursive: true, force: true });
}
// The goldens are committed, so they take the repository's formatting (oxfmt reindents JSON; the values are unchanged).
const formatted = spawnSync(join(REPO, 'node_modules/.bin/oxfmt'), [GOLDENS], { stdio: 'inherit' });
if (formatted.status !== 0) {
    problems.push(`oxfmt on the goldens exited with ${String(formatted.status)}`);
}
if (problems.length > 0) {
    process.stderr.write(`capture problems:\n${problems.map((problem) => `- ${problem}`).join('\n')}\n`);
    process.exit(1);
}
