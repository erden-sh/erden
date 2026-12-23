import { request as httpRequest, type IncomingMessage } from 'node:http';
import { request as httpsRequest } from 'node:https';
import { Readable } from 'node:stream';

import { normalizeRegistryOrigin } from '@erden/contracts';

import { RegistryClientError, decodeCanonicalJson, encodeCanonicalJson } from './wire.js';

export interface RegistryHttpRuntime {
    readonly fetch: typeof fetch;
    readonly sleep?: (milliseconds: number, signal?: AbortSignal) => Promise<void>;
}

/** The statuses whose response has no body (RFC 9110), which `Response` refuses to give one. */
const NULL_BODY_STATUSES: ReadonlySet<number> = new Set([101, 103, 204, 205, 304]);

function abortError(signal: AbortSignal | undefined): Error {
    const reason: unknown = signal?.reason;
    return reason instanceof Error ? reason : new DOMException('The operation was aborted', 'AbortError');
}

/**
 * `fetch` over `node:http` and `node:https`, for the requests this client makes. Node's built-in `fetch` (undici) fails
 * an internal assertion, `assert(!this.paused)`, when a response body that ends by closing the connection (HTTP/1.0
 * without a length) arrives faster than it is read. That assertion throws from a socket callback, outside any promise,
 * and ends the process. `node:http` reads such a body with ordinary backpressure, and every failure here rejects the
 * returned promise or errors the body stream, so it reaches the caller as a transport error.
 *
 * It does what this client asks of `fetch` and no more: it follows no redirect (`redirect: 'manual'`), keeps no
 * cookies or cache, decodes no content (it sends no `accept-encoding`), and takes a body only as a `Blob`, a byte
 * array, a string or a `ReadableStream` of bytes.
 */
export async function nodeRegistryFetch(input: string | URL | Request, init: RequestInit = {}): Promise<Response> {
    if (input instanceof Request) {
        throw new TypeError('nodeRegistryFetch takes a URL, not a Request');
    }
    const url = new URL(input);
    if (url.protocol !== 'http:' && url.protocol !== 'https:') {
        throw new TypeError(`unsupported protocol ${url.protocol}`);
    }
    const signal = init.signal ?? undefined;
    if (signal?.aborted === true) {
        throw abortError(signal);
    }
    const headers: Record<string, string> = {};
    new Headers(init.headers).forEach((value, name) => {
        headers[name] = value;
    });
    const source = init.body;
    let bytes: Uint8Array | undefined;
    let stream: ReadableStream<Uint8Array> | undefined;
    if (source instanceof ReadableStream) {
        stream = source as ReadableStream<Uint8Array>;
    } else if (source instanceof Blob) {
        // Streamed with its known size, so the request still carries a content-length.
        stream = source.stream();
        if (headers['content-length'] === undefined) {
            headers['content-length'] = String(source.size);
        }
    } else if (source instanceof Uint8Array) {
        bytes = source;
    } else if (typeof source === 'string') {
        bytes = new TextEncoder().encode(source);
    } else if (source !== undefined && source !== null) {
        throw new TypeError('unsupported request body');
    }
    if (bytes !== undefined && headers['content-length'] === undefined) {
        headers['content-length'] = String(bytes.byteLength);
    }
    const method = (init.method ?? 'GET').toUpperCase();
    return await new Promise<Response>((resolvePromise, reject) => {
        let settled = false;
        const request = (url.protocol === 'https:' ? httpsRequest : httpRequest)(url, { method, headers });
        function onAbort(): void {
            const error = abortError(signal);
            request.destroy(error);
            fail(error);
        }
        function fail(error: unknown): void {
            if (settled) {
                return;
            }
            settled = true;
            signal?.removeEventListener('abort', onAbort);
            reject(error instanceof Error ? error : new TypeError('fetch failed', { cause: error }));
        }
        signal?.addEventListener('abort', onAbort, { once: true });
        request.on('error', fail);
        request.on('response', (message: IncomingMessage) => {
            if (settled) {
                message.destroy();
                return;
            }
            const status = message.statusCode ?? 0;
            let response: Response;
            try {
                const responseHeaders = new Headers();
                for (let index = 0; index + 1 < message.rawHeaders.length; index += 2) {
                    responseHeaders.append(
                        message.rawHeaders[index] as string,
                        message.rawHeaders[index + 1] as string,
                    );
                }
                const empty = method === 'HEAD' || NULL_BODY_STATUSES.has(status);
                response = new Response(empty ? null : (Readable.toWeb(message) as ReadableStream<Uint8Array>), {
                    status,
                    statusText: message.statusMessage ?? '',
                    headers: responseHeaders,
                });
                if (empty) {
                    message.resume();
                }
            } catch (error) {
                message.destroy();
                request.destroy();
                fail(new TypeError('fetch failed', { cause: error }));
                return;
            }
            settled = true;
            if (signal !== undefined) {
                signal.removeEventListener('abort', onAbort);
                signal.addEventListener(
                    'abort',
                    () => {
                        message.destroy(abortError(signal));
                    },
                    { once: true },
                );
            }
            resolvePromise(response);
        });
        if (stream === undefined) {
            request.end(
                bytes === undefined ? undefined : Buffer.from(bytes.buffer, bytes.byteOffset, bytes.byteLength),
            );
            return;
        }
        const body = Readable.fromWeb(stream as Parameters<typeof Readable.fromWeb>[0]);
        body.on('error', (error) => {
            request.destroy(error);
            fail(error);
        });
        body.pipe(request);
    });
}

/** The default runtime: {@link nodeRegistryFetch}, never the global `fetch`. */
const NODE_REGISTRY_RUNTIME: RegistryHttpRuntime = Object.freeze({ fetch: nodeRegistryFetch });

export interface RegistryJsonRequest {
    readonly registryOrigin: string;
    readonly path: string;
    readonly method: 'GET' | 'POST';
    readonly body?: unknown;
    readonly bearer?: string;
    readonly signal?: AbortSignal;
    readonly timeoutMilliseconds?: number;
    readonly maximumResponseBytes?: number;
}

export interface RegistryJsonResponse {
    readonly status: number;
    readonly body: unknown;
}

export interface RegistryJsonWireResponse extends RegistryJsonResponse {
    readonly bytes: Uint8Array;
    readonly headers: Headers;
}

export interface RegistryHttpRequest {
    readonly registryOrigin: string;
    readonly path: string;
    readonly method: 'GET' | 'POST';
    readonly headers: Readonly<Record<string, string>>;
    readonly body?: BodyInit;
    readonly streamingRequest?: boolean;
    readonly signal?: AbortSignal;
    readonly timeoutMilliseconds: number;
}

export interface OpenRegistryHttpResponse {
    readonly response: Response;
    readonly signal: AbortSignal;
    readonly finish: () => void;
}

/** A User-Agent: printable ASCII, one product token, and an optional parenthesized comment. */
const USER_AGENT = /^[!-~]{1,64}(?: \([ -~]{1,64}\))?$/u;
let configuredUserAgent: string | undefined;

/**
 * Sets the User-Agent every request this client makes carries, in place of the runtime's default (the CLI sets
 * `erden/<version> (<os>; <arch>)`). It names the software only, never the user or the machine.
 */
export function setRegistryUserAgent(value: string | undefined): void {
    if (value !== undefined && !USER_AGENT.test(value)) {
        throw new RegistryClientError('CLIENT_INPUT_INVALID');
    }
    configuredUserAgent = value;
}

function withUserAgent(headers: Readonly<Record<string, string>>): Readonly<Record<string, string>> {
    return configuredUserAgent === undefined ? headers : { ...headers, 'user-agent': configuredUserAgent };
}

const RETRY_ATTEMPTS = 3;

function retryable(error: unknown): boolean {
    return (
        error instanceof RegistryClientError &&
        (error.code === 'CLIENT_RETRYABLE' || error.code === 'CLIENT_TIMEOUT' || error.code === 'CLIENT_TRANSPORT')
    );
}

async function retryDelay(
    milliseconds: number,
    runtime: RegistryHttpRuntime | undefined,
    signal: AbortSignal | undefined,
): Promise<void> {
    function aborted(): boolean {
        return signal?.aborted === true;
    }
    if (aborted()) {
        throw new RegistryClientError('CLIENT_ABORTED');
    }
    if (runtime?.sleep !== undefined) {
        try {
            await runtime.sleep(milliseconds, signal);
        } catch (error) {
            if (aborted()) {
                throw new RegistryClientError('CLIENT_ABORTED');
            }
            if (error instanceof RegistryClientError) {
                throw error;
            }
            throw new RegistryClientError('CLIENT_TRANSPORT');
        }
        if (aborted()) {
            throw new RegistryClientError('CLIENT_ABORTED');
        }
        return;
    }
    await new Promise<void>((resolve, reject) => {
        const timer = setTimeout(finish, milliseconds);
        function abort(): void {
            clearTimeout(timer);
            signal?.removeEventListener('abort', abort);
            reject(new RegistryClientError('CLIENT_ABORTED'));
        }
        function finish(): void {
            signal?.removeEventListener('abort', abort);
            resolve();
        }
        signal?.addEventListener('abort', abort, { once: true });
    });
}

export async function retryRegistryTransport<Value>(
    operation: (attempt: number) => Promise<Value>,
    runtime: RegistryHttpRuntime | undefined,
    signal: AbortSignal | undefined,
): Promise<Value> {
    for (let attempt = 0; attempt < RETRY_ATTEMPTS; attempt += 1) {
        try {
            return await operation(attempt);
        } catch (error) {
            if (!retryable(error)) {
                throw error;
            }
            if (signal?.aborted === true) {
                throw new RegistryClientError('CLIENT_ABORTED');
            }
            if (attempt + 1 === RETRY_ATTEMPTS) {
                throw new RegistryClientError('CLIENT_RETRY_EXHAUSTED');
            }
            await retryDelay(100 * 2 ** attempt, runtime, signal);
        }
    }
    throw new RegistryClientError('CLIENT_RETRY_EXHAUSTED');
}

export async function readRegistryResponseBody(
    response: Response,
    maximum: number,
    signal: AbortSignal,
): Promise<Uint8Array> {
    function aborted(): boolean {
        return signal.aborted;
    }
    const body = response.body;
    if (aborted()) {
        if (body !== null && !body.locked) {
            try {
                await body.cancel();
            } catch {
                /* Preserve the closed cancellation error. */
            }
        }
        throw new RegistryClientError('CLIENT_ABORTED');
    }
    const reader = body?.getReader();
    if (reader === undefined) {
        throw new RegistryClientError('CLIENT_RESPONSE_INVALID');
    }
    const responseReader = reader;
    const chunks: Uint8Array[] = [];
    let size = 0;
    let cancellation: Promise<void> | undefined;
    function cancel(): void {
        cancellation ??= responseReader.cancel().catch(() => undefined);
    }
    if (aborted()) {
        cancel();
        await cancellation;
        reader.releaseLock();
        throw new RegistryClientError('CLIENT_ABORTED');
    }
    signal.addEventListener('abort', cancel, { once: true });
    if (aborted()) {
        cancel();
    }
    try {
        if (aborted()) {
            cancel();
            await cancellation;
            throw new RegistryClientError('CLIENT_ABORTED');
        }
        for (;;) {
            const next = await reader.read();
            if (next.done) {
                break;
            }
            size += next.value.byteLength;
            if (size > maximum) {
                throw new RegistryClientError('CLIENT_RESPONSE_INVALID');
            }
            chunks.push(next.value);
        }
        return Buffer.concat(chunks, size);
    } catch (error) {
        cancel();
        await cancellation;
        if (error instanceof RegistryClientError) {
            throw error;
        }
        if (aborted()) {
            throw signal.reason instanceof RegistryClientError
                ? signal.reason
                : new RegistryClientError('CLIENT_ABORTED');
        }
        // A connection that closes or fails mid-body is a transport failure, which the caller may retry.
        throw new RegistryClientError('CLIENT_TRANSPORT');
    } finally {
        signal.removeEventListener('abort', cancel);
        if (cancellation !== undefined) {
            await cancellation;
        }
        reader.releaseLock();
    }
}

export async function cancelRegistryResponseBody(response: Response): Promise<void> {
    if (response.body === null || response.body.locked) {
        return;
    }
    try {
        await response.body.cancel();
    } catch {
        /* Preserve the closed response error. */
    }
}

export async function openRegistryHttpResponse(
    raw: RegistryHttpRequest,
    runtime: RegistryHttpRuntime = NODE_REGISTRY_RUNTIME,
): Promise<OpenRegistryHttpResponse> {
    let origin: string;
    let url: URL;
    try {
        origin = normalizeRegistryOrigin(raw.registryOrigin);
        if (origin !== raw.registryOrigin || !raw.path.startsWith('/') || raw.path.startsWith('//')) {
            throw new Error();
        }
        url = new URL(raw.path, origin);
        if (url.origin !== origin || `${url.origin}${url.pathname}${url.search}` !== `${origin}${raw.path}`) {
            throw new Error();
        }
    } catch {
        throw new RegistryClientError('CLIENT_INPUT_INVALID');
    }
    if (
        !Number.isSafeInteger(raw.timeoutMilliseconds) ||
        raw.timeoutMilliseconds < 1 ||
        raw.timeoutMilliseconds > 300000
    ) {
        throw new RegistryClientError('CLIENT_INPUT_INVALID');
    }
    const controller = new AbortController();
    const timer = setTimeout(() => {
        controller.abort(new RegistryClientError('CLIENT_TIMEOUT'));
    }, raw.timeoutMilliseconds);
    timer.unref();
    const external = raw.signal;
    function abort(): void {
        controller.abort(new RegistryClientError('CLIENT_ABORTED'));
    }
    external?.addEventListener('abort', abort, { once: true });
    let finished = false;
    function finish(): void {
        if (finished) {
            return;
        }
        finished = true;
        clearTimeout(timer);
        external?.removeEventListener('abort', abort);
    }
    try {
        if (external?.aborted === true) {
            throw new RegistryClientError('CLIENT_ABORTED');
        }
        const init: RequestInit & {
            duplex?: 'half';
        } = {
            method: raw.method,
            redirect: 'manual',
            referrerPolicy: 'no-referrer',
            cache: 'no-store',
            credentials: 'omit',
            signal: controller.signal,
            headers: withUserAgent(raw.headers),
            ...(raw.body === undefined ? {} : { body: raw.body }),
            ...(raw.streamingRequest === true ? { duplex: 'half' as const } : {}),
        };
        const response = await runtime.fetch(url, init);
        let responseOrigin: string | undefined;
        try {
            responseOrigin = response.url === '' ? undefined : new URL(response.url).origin;
        } catch {
            throw new RegistryClientError('CLIENT_RESPONSE_INVALID');
        }
        if (
            response.redirected ||
            (response.status >= 300 && response.status < 400) ||
            (responseOrigin !== undefined && responseOrigin !== origin)
        ) {
            await cancelRegistryResponseBody(response);
            throw new RegistryClientError('CLIENT_RESPONSE_INVALID');
        }
        if (controller.signal.aborted) {
            await cancelRegistryResponseBody(response);
            throw controller.signal.reason instanceof RegistryClientError
                ? controller.signal.reason
                : new RegistryClientError('CLIENT_TIMEOUT');
        }
        return Object.freeze({ response, signal: controller.signal, finish });
    } catch (error) {
        finish();
        if (external?.aborted === true) {
            throw new RegistryClientError('CLIENT_ABORTED');
        }
        if (controller.signal.aborted) {
            throw controller.signal.reason instanceof RegistryClientError
                ? controller.signal.reason
                : new RegistryClientError('CLIENT_TIMEOUT');
        }
        if (error instanceof RegistryClientError) {
            throw error;
        }
        throw new RegistryClientError('CLIENT_TRANSPORT');
    }
}

export interface SignedPutRequest {
    readonly url: string;
    readonly headers: Readonly<Record<string, string>>;
    readonly body: ReadableStream<Uint8Array>;
    readonly signal?: AbortSignal;
    /** How long the transfer may make no progress. It has no total deadline: a package's size sets its duration. */
    readonly idleTimeoutMilliseconds: number;
}

export type SignedPutOutcome = 'already-present' | 'stored';

/**
 * The one request this client makes off the registry's origin: the archive bytes to the storage URL the registry just
 * signed. It takes no credential and cannot be given one, and it follows no redirect, so nothing but those bytes and
 * the signed headers can reach another host. A response is never read, and no failure repeats the URL.
 */
export async function putToSignedUrl(
    raw: SignedPutRequest,
    runtime: RegistryHttpRuntime = NODE_REGISTRY_RUNTIME,
): Promise<SignedPutOutcome> {
    let url: URL;
    try {
        url = new URL(raw.url);
    } catch {
        throw new RegistryClientError('CLIENT_RESPONSE_INVALID');
    }
    const controller = new AbortController();
    let timer: ReturnType<typeof setTimeout> | undefined;
    function touch(): void {
        clearTimeout(timer);
        timer = setTimeout(() => {
            controller.abort(new RegistryClientError('CLIENT_TIMEOUT'));
        }, raw.idleTimeoutMilliseconds);
        timer.unref();
    }
    const external = raw.signal;
    function abort(): void {
        controller.abort(new RegistryClientError('CLIENT_ABORTED'));
    }
    external?.addEventListener('abort', abort, { once: true });
    const reader = raw.body.getReader();
    const body = new ReadableStream<Uint8Array>({
        pull: async (stream) => {
            touch();
            const next = await reader.read();
            if (next.done) {
                stream.close();
            } else {
                stream.enqueue(next.value);
            }
        },
        cancel: async (reason) => {
            await reader.cancel(reason);
        },
    });
    try {
        if (external?.aborted === true) {
            throw new RegistryClientError('CLIENT_ABORTED');
        }
        touch();
        const init: RequestInit & { duplex: 'half' } = {
            method: 'PUT',
            redirect: 'manual',
            referrerPolicy: 'no-referrer',
            cache: 'no-store',
            credentials: 'omit',
            signal: controller.signal,
            headers: withUserAgent(raw.headers),
            body,
            duplex: 'half',
        };
        const response = await runtime.fetch(url, init);
        await cancelRegistryResponseBody(response);
        let responseOrigin: string | undefined;
        try {
            responseOrigin = response.url === '' ? undefined : new URL(response.url).origin;
        } catch {
            throw new RegistryClientError('CLIENT_RESPONSE_INVALID');
        }
        if (
            response.redirected ||
            (response.status >= 300 && response.status < 400) ||
            (responseOrigin !== undefined && responseOrigin !== url.origin)
        ) {
            throw new RegistryClientError('CLIENT_RESPONSE_INVALID');
        }
        if (response.status >= 200 && response.status < 300) {
            return 'stored';
        }
        // The URL allows one write, so this is an earlier try that succeeded after its response was lost.
        if (response.status === 412) {
            return 'already-present';
        }
        // An expired URL is 403, and the next try starts from a fresh one.
        if (response.status === 403 || response.status === 408 || response.status === 429 || response.status >= 500) {
            throw new RegistryClientError('CLIENT_RETRYABLE');
        }
        throw new RegistryClientError('CLIENT_RESPONSE_INVALID');
    } catch (error) {
        if (external?.aborted === true) {
            throw new RegistryClientError('CLIENT_ABORTED');
        }
        if (controller.signal.aborted) {
            throw controller.signal.reason instanceof RegistryClientError
                ? controller.signal.reason
                : new RegistryClientError('CLIENT_TIMEOUT');
        }
        if (error instanceof RegistryClientError) {
            throw error;
        }
        throw new RegistryClientError('CLIENT_TRANSPORT');
    } finally {
        clearTimeout(timer);
        external?.removeEventListener('abort', abort);
        reader.releaseLock();
    }
}

/** A status a gateway or an overloaded registry answers with for a moment: a timeout, a rate limit or a 5xx. */
export function gatewayStatus(status: number): boolean {
    return status === 408 || status === 429 || (status >= 500 && status <= 599);
}

export async function requestRegistryJsonWire(
    raw: RegistryJsonRequest,
    runtime: RegistryHttpRuntime = NODE_REGISTRY_RUNTIME,
): Promise<RegistryJsonWireResponse> {
    const timeout = raw.timeoutMilliseconds ?? 15000;
    const maximum = raw.maximumResponseBytes ?? 64 * 1024;
    if (!Number.isSafeInteger(maximum) || maximum < 1 || maximum > 16 * 1024 * 1024) {
        throw new RegistryClientError('CLIENT_INPUT_INVALID');
    }
    const body = raw.body === undefined ? undefined : encodeCanonicalJson(raw.body);
    const bodyBlob = body === undefined ? undefined : new Blob([body as Uint8Array<ArrayBuffer>]);
    const opened = await openRegistryHttpResponse(
        {
            registryOrigin: raw.registryOrigin,
            path: raw.path,
            method: raw.method,
            headers: {
                accept: 'application/json',
                ...(body === undefined
                    ? {}
                    : { 'content-type': 'application/json', 'content-length': String(body.byteLength) }),
                ...(raw.bearer === undefined ? {} : { authorization: `Bearer ${raw.bearer}` }),
            },
            ...(bodyBlob === undefined ? {} : { body: bodyBlob }),
            ...(raw.signal === undefined ? {} : { signal: raw.signal }),
            timeoutMilliseconds: timeout,
        },
        runtime,
    );
    try {
        if (opened.response.headers.get('content-type') !== 'application/json; charset=utf-8') {
            await cancelRegistryResponseBody(opened.response);
            // A gateway's own page (a 502 from a proxy, a 429 from a rate limit): the registry did not answer, so a
            // later try may succeed. Any other answer that is not the registry's JSON is not one to trust.
            throw new RegistryClientError(
                gatewayStatus(opened.response.status) ? 'CLIENT_RETRYABLE' : 'CLIENT_RESPONSE_INVALID',
            );
        }
        const bytes = await readRegistryResponseBody(opened.response, maximum, opened.signal);
        return Object.freeze({
            status: opened.response.status,
            body: decodeCanonicalJson(bytes),
            bytes,
            headers: opened.response.headers,
        });
    } finally {
        opened.finish();
    }
}

export async function requestRegistryJson(
    raw: RegistryJsonRequest,
    runtime: RegistryHttpRuntime = NODE_REGISTRY_RUNTIME,
): Promise<RegistryJsonResponse> {
    const response = await requestRegistryJsonWire(raw, runtime);
    return Object.freeze({ status: response.status, body: response.body });
}
