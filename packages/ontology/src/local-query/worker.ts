import { createRequire } from 'node:module';
import { isMainThread, parentPort, workerData } from 'node:worker_threads';

/** Marks the worker data of a local query worker, so this module starts the worker only in its own thread. */
export const LOCAL_QUERY_WORKER_SCHEMA = 'erden.local-query-worker/v1';

interface WorkerInput {
    readonly schema: typeof LOCAL_QUERY_WORKER_SCHEMA;
    readonly directory: string;
    readonly seed: string;
    readonly nquads: string;
    readonly queries: ReadonlyArray<{
        readonly query: string;
        readonly defaultGraph: ReadonlyArray<string>;
        readonly namedGraphs: ReadonlyArray<string>;
        readonly format: 'json' | 'csv' | 'tsv' | 'ntriples';
    }>;
}

function post(message: Readonly<Record<string, unknown>>): void {
    parentPort?.postMessage(message);
}

/**
 * The local query worker. The engine starts this module as the worker's own file (not its `toString()` evaluated in
 * the thread: a bundler may put helpers of its own into a function's text, such as the `__name` calls of esbuild's
 * keepNames, which the single executable's bundle has, and those do not exist in a worker), so it may import what it
 * needs. Node.js runs the TypeScript source itself when the engine runs from source.
 */
function localQueryWorker(data: WorkerInput): void {
    // Deterministic engine entropy, as the registry's release query worker has: Oxigraph draws blank-node identifiers
    // from crypto.getRandomValues, so a fixed seed gives the same labels for the same dataset and query.
    const state = new Uint32Array(4);
    for (let index = 0; index < 4; index += 1) {
        state[index] = Number.parseInt(data.seed.slice(index * 8, index * 8 + 8), 16) >>> 0 || 0x9e3779b9;
    }
    function nextRandom(): number {
        let t = state[3] ?? 0;
        const s = state[0] ?? 0;
        state[3] = state[2] ?? 0;
        state[2] = state[1] ?? 0;
        state[1] = s;
        t ^= t << 11;
        t ^= t >>> 8;
        state[0] = (t ^ s ^ (s >>> 19)) >>> 0;
        return state[0];
    }
    Object.defineProperty(globalThis, 'crypto', {
        configurable: false,
        value: Object.freeze({
            getRandomValues(array: Uint8Array): Uint8Array {
                for (let index = 0; index < array.length; index += 1) {
                    array[index] = nextRandom() & 0xff;
                }
                return array;
            },
        }),
    });

    interface Store {
        readonly load: (input: string, options: Readonly<Record<string, unknown>>) => void;
        readonly query: (query: string, options: Readonly<Record<string, unknown>>) => unknown;
    }
    interface Oxigraph {
        readonly Store: new () => Store;
        readonly namedNode: (value: string) => unknown;
    }
    let oxigraph: Oxigraph;
    let store: Store;
    const loadStarted = performance.now();
    try {
        oxigraph = createRequire(`${data.directory}/node.js`)(`${data.directory}/node.js`) as Oxigraph;
        store = new oxigraph.Store();
        store.load(data.nquads, { format: 'application/n-quads', no_transaction: true });
    } catch (cause) {
        post({
            outcome: 'unavailable',
            stage: 'load',
            message: cause instanceof Error ? cause.message : String(cause),
        });
        return;
    }
    const loadMilliseconds = performance.now() - loadStarted;
    for (const [index, item] of data.queries.entries()) {
        const format =
            item.format === 'json'
                ? 'application/sparql-results+json'
                : item.format === 'csv'
                  ? 'text/csv'
                  : item.format === 'tsv'
                    ? 'text/tab-separated-values'
                    : 'application/n-triples';
        const queryStarted = performance.now();
        let text: unknown;
        try {
            text = store.query(item.query, {
                results_format: format,
                default_graph: item.defaultGraph.map((name) => oxigraph.namedNode(name)),
                named_graphs: item.namedGraphs.map((name) => oxigraph.namedNode(name)),
            });
        } catch (cause) {
            if (cause instanceof WebAssembly.RuntimeError) {
                // The instance cannot be trusted after a trap; the parent runs the rest in a fresh worker.
                post({ outcome: 'unavailable', message: cause.message });
                process.exit(1);
            }
            post({ outcome: 'query-error', message: cause instanceof Error ? cause.message : String(cause) });
            continue;
        }
        if (typeof text !== 'string') {
            post({ outcome: 'unavailable', message: 'the query engine returned no serialized result' });
            continue;
        }
        post({
            outcome: 'complete',
            text,
            loadMilliseconds: index === 0 ? loadMilliseconds : 0,
            queryMilliseconds: performance.now() - queryStarted,
        });
    }
}

if (!isMainThread && (workerData as { readonly schema?: unknown } | null)?.schema === LOCAL_QUERY_WORKER_SCHEMA) {
    try {
        localQueryWorker(workerData as WorkerInput);
    } catch (cause) {
        // The worker failed before it could answer: the engine reports this message for every query of the batch.
        post({
            outcome: 'unavailable',
            stage: 'start',
            message: cause instanceof Error ? `${cause.name}: ${cause.message}` : String(cause),
        });
    }
}
