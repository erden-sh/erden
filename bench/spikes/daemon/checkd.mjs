// Spike daemon for `erden check`. Not for merge.
//
// One process loads the CLI, verifies nothing beyond what `runCli` already
// refuses, and answers check requests on a Unix socket. A repeated request
// whose project bytes and engine identity are unchanged returns the previous
// stdout, stderr, and exit code. Exit 3 is never cached. A tampered engine
// still goes through the CLI resolver, which refuses it.

import { spawn } from 'node:child_process';
import { createHash } from 'node:crypto';
import { EventEmitter } from 'node:events';
import {
    chmodSync,
    existsSync,
    lstatSync,
    mkdirSync,
    readdirSync,
    readFile,
    readFileSync,
    statSync,
    unlinkSync,
    writeFileSync,
} from 'node:fs';
import { createRequire } from 'node:module';
import net from 'node:net';
import { homedir } from 'node:os';
import { dirname, join, relative, resolve } from 'node:path';
import { PassThrough } from 'node:stream';
import { pathToFileURL } from 'node:url';

import { observeEdit } from './incremental.mjs';

const PROTOCOL = 1;
const MAGIC = 'ERD1';
const MANIFESTS = [
    'erden.config.json',
    'erden.config.jsonc',
    'erden.config.yml',
    'erden.config.yaml',
    'erden.config.toml',
];
const CACHE_LIMIT = 8;
const IDLE_MS = Number(process.env.ERDEN_CHECKD_IDLE_MS ?? 600_000);

const repo = process.env.ERDEN_CHECKD_REPO ?? fileURLToPath(new URL('../../../', import.meta.url));
const socketPath = process.env.ERDEN_CHECKD_SOCKET ?? defaultSocketPath();
const pidPath = socketPath.replace(/\.sock$/u, '.pid');

const bundlePath = join(repo, 'bench/spikes/daemon/stage/bin/checkd.cjs');
const bundled = existsSync(bundlePath);
// The bundle load is synchronous. Start the engine binaries on the side so their
// text is in the page cache before the first check hashes and execs them.
warmEngines(hostEngines(repo));
const nodeRequire = createRequire(import.meta.url);
installShaclServe(nodeRequire);
const bundledCli = bundled ? nodeRequire(bundlePath) : null;
const sourceCli = bundled ? null : await import(pathToFileURL(join(repo, 'apps/cli/dist/index.js')).href);
const resetBlankNodes = bundled ? resetBundledBlankNodes : installBlankNodeEpoch(repo);

const cache = new Map();
let chain = Promise.resolve();
let idleTimer;
const enginePaths = hostEngines(repo);

process.umask(0o077);
process.on('SIGHUP', () => {});
process.on('SIGTERM', () => shutdown(0));
process.on('SIGINT', () => shutdown(0));

const server = net.createServer((socket) => {
    socket.setNoDelay(true);
    chain = chain
        .then(() => handle(socket))
        .catch(() => {
            socket.destroy();
        });
});

try {
    unlinkSync(socketPath);
} catch {
    /* no stale socket */
}
mkdirSync(dirname(socketPath), { recursive: true, mode: 0o700 });
server.listen(socketPath, () => {
    chmodSync(socketPath, 0o600);
    writeFileSync(pidPath, `${String(process.pid)}\n`, { mode: 0o600 });
    bumpIdle();
});
server.on('error', (error) => {
    process.stderr.write(`erden-checkd: ${error.message}\n`);
    process.exit(1);
});

function installShaclServe(nodeRequire) {
    if (process.env.ERDEN_CHECKD_SHACL_SERVE === '0') {
        return;
    }
    const childProcess = nodeRequire('node:child_process');
    const realSpawn = childProcess.spawn;
    const sessions = new Map();

    function failSession(session, detail) {
        if (session.dead) {
            return;
        }
        session.dead = true;
        session.child.kill('SIGKILL');
        for (const pending of session.queue.splice(0)) {
            pending.fail(detail);
        }
    }

    function sessionFor(executable, env) {
        const key = executable;
        const existing = sessions.get(key);
        if (existing !== undefined && !existing.dead) {
            return existing;
        }
        const child = realSpawn(executable, ['--serve'], {
            stdio: ['pipe', 'pipe', 'pipe'],
            windowsHide: true,
            env: env ?? process.env,
        });
        const session = { child, dead: false, queue: [], buffer: '' };
        child.stdout.setEncoding('utf8');
        child.stdout.on('data', (chunk) => {
            session.buffer += chunk;
            let newline = session.buffer.indexOf('\n');
            while (newline >= 0) {
                const line = session.buffer.slice(0, newline + 1);
                session.buffer = session.buffer.slice(newline + 1);
                const pending = session.queue.shift();
                if (pending === undefined) {
                    failSession(session, 'unsolicited answer');
                    return;
                }
                pending.finish(line);
                newline = session.buffer.indexOf('\n');
            }
        });
        child.stderr.setEncoding('utf8');
        child.stderr.on('data', (chunk) => {
            failSession(session, chunk.trim());
        });
        child.on('error', (error) => {
            failSession(session, error.message);
        });
        child.on('close', () => {
            failSession(session, 'session closed');
        });
        sessions.set(key, session);
        return session;
    }

    function fakeChild(executable, options) {
        const fake = new EventEmitter();
        const stdin = new PassThrough();
        const stdout = new PassThrough();
        const stderr = new PassThrough();
        fake.stdin = stdin;
        fake.stdout = stdout;
        fake.stderr = stderr;
        fake.stdio = [stdin, stdout, stderr];
        fake.pid = -1;
        fake.killed = false;
        const chunks = [];
        stdin.on('data', (chunk) => {
            chunks.push(chunk);
        });
        stdin.on('end', () => {
            if (fake.killed) {
                return;
            }
            const session = sessionFor(executable, options?.env);
            const pending = {
                finish(line) {
                    if (fake.killed) {
                        return;
                    }
                    stdout.end(Buffer.from(line, 'utf8'));
                    process.nextTick(() => {
                        fake.emit('close', 0, null);
                    });
                },
                fail(detail) {
                    if (fake.killed) {
                        return;
                    }
                    stderr.end(String(detail));
                    process.nextTick(() => {
                        fake.emit('close', 1, null);
                    });
                },
            };
            session.queue.push(pending);
            session.child.stdin.write(Buffer.concat(chunks));
        });
        fake.kill = () => {
            if (fake.killed) {
                return;
            }
            fake.killed = true;
            const session = sessions.get(executable);
            if (session !== undefined) {
                failSession(session, 'killed');
            }
            process.nextTick(() => {
                fake.emit('close', null, 'SIGKILL');
            });
        };
        return fake;
    }

    childProcess.spawn = function spawn(command, args, options) {
        const argv = args ?? [];
        const base = String(command).split('/').pop();
        if (base === 'erden-shacl' && argv.length === 0) {
            return fakeChild(command, options);
        }
        return realSpawn(command, args, options);
    };
}

function warmEngines(paths) {
    const wasm = join(repo, 'bench/spikes/daemon/stage/lib/node_modules/oxigraph/node_bg.wasm');
    for (const path of [...paths, wasm]) {
        readFile(path, () => {});
        if (!path.endsWith('.wasm')) {
            const child = spawn(path, [], { stdio: 'ignore' });
            child.on('error', () => {});
            child.unref();
        }
    }
}

function defaultSocketPath() {
    const runtime = process.env.XDG_RUNTIME_DIR;
    if (runtime !== undefined && runtime.length > 0) {
        return join(runtime, 'erden', 'checkd.sock');
    }
    return join(homedir(), '.erden', 'run', 'checkd.sock');
}

function hostEngines(root) {
    const platform = `${process.platform}-${process.arch}`;
    const lib = process.platform === 'linux' && existsSync('/lib/ld-musl-x86_64.so.1') ? 'musl' : 'gnu';
    const folder =
        platform === 'linux-x64'
            ? `linux-x64-${lib}`
            : platform === 'linux-arm64'
              ? `linux-arm64-${lib}`
              : platform === 'darwin-arm64'
                ? 'darwin-arm64'
                : platform === 'win32-x64'
                  ? 'win32-x64-msvc'
                  : null;
    if (folder === null) {
        return [];
    }
    const extension = process.platform === 'win32' ? '.exe' : '';
    return [
        join(root, 'reasoner', folder, 'bin', `erden-reasoner${extension}`),
        join(root, 'shacl', folder, 'bin', `erden-shacl${extension}`),
    ];
}

function bumpIdle() {
    if (!(IDLE_MS > 0)) {
        return;
    }
    clearTimeout(idleTimer);
    idleTimer = setTimeout(() => shutdown(0), IDLE_MS);
    idleTimer.unref();
}

function shutdown(code) {
    try {
        unlinkSync(socketPath);
    } catch {
        /* already gone */
    }
    try {
        unlinkSync(pidPath);
    } catch {
        /* already gone */
    }
    process.exit(code);
}

async function handle(socket) {
    bumpIdle();
    let request;
    try {
        request = await readRequest(socket);
    } catch (error) {
        await writeResponse(socket, 3, Buffer.alloc(0), Buffer.from(`erden-checkd: ${error.message}\n`));
        socket.end();
        return;
    }
    if (request.version !== PROTOCOL) {
        await writeResponse(
            socket,
            3,
            Buffer.alloc(0),
            Buffer.from(`erden-checkd: protocol ${String(request.version)} is not ${String(PROTOCOL)}\n`),
        );
        socket.end();
        shutdown(0);
        return;
    }
    try {
        const result = await answer(request);
        await writeResponse(socket, result.exit, result.stdout, result.stderr);
    } catch (error) {
        try {
            await writeResponse(socket, 3, Buffer.alloc(0), Buffer.from(`erden-checkd: ${error.message}\n`));
        } catch {
            /* the client is already gone */
        }
    }
    socket.end();
}

async function answer(request) {
    const key = fingerprint(request);
    if (key !== null && cache.has(key)) {
        const hit = cache.get(key);
        cache.delete(key);
        cache.set(key, hit);
        return hit;
    }
    noteEditCone(request);
    const result = await runCheck(request);
    if (key !== null && result.exit !== 3) {
        cache.set(key, result);
        while (cache.size > CACHE_LIMIT) {
            const oldest = cache.keys().next().value;
            cache.delete(oldest);
        }
    }
    return result;
}

function noteEditCone(request) {
    if (request.args[0] !== 'check') {
        return;
    }
    try {
        const root = projectRoot(request.cwd, request.args.slice(1));
        if (root !== null) {
            observeEdit(root);
        }
    } catch {
        // Missing provenance or an unreadable file: the check below is the full recompute.
    }
}

function resetBundledBlankNodes() {
    const reset = globalThis.__erdenResetBlankNodes;
    if (typeof reset === 'function') {
        reset();
    }
}

function installBlankNodeEpoch(root) {
    // n3 numbers anonymous blank nodes from a process-global counter. A fresh
    // `erden check` starts at whatever the import left it at; a second check in
    // this process would otherwise keep counting and change sourceShape labels.
    const require = createRequire(join(root, 'packages/ontology/package.json'));
    const factory = require('n3').DataFactory;
    const real = factory.blankNode.bind(factory);
    const probe = String(real().value);
    const start = Number(probe.slice('n3-'.length));
    let cursor = start;
    factory.blankNode = (name) => (name ? real(name) : real(`n3-${String(cursor++)}`));
    return () => {
        cursor = start;
    };
}

function captureWrite(chunks) {
    return function write(chunk, encoding, callback) {
        let done = callback;
        let enc = encoding;
        if (typeof encoding === 'function') {
            done = encoding;
            enc = undefined;
        }
        chunks.push(Buffer.isBuffer(chunk) ? chunk : Buffer.from(chunk, enc ?? 'utf8'));
        if (typeof done === 'function') {
            done();
        }
        return true;
    };
}

async function runBundled(cli, request, stdout, stderr) {
    if (typeof cli.runCli === 'function') {
        const runtime = {
            ...cli.nodeCliRuntime,
            cwd() {
                return request.cwd;
            },
            stdout: {
                write(text) {
                    stdout.push(Buffer.from(text, 'utf8'));
                },
            },
            stderr: {
                write(text) {
                    stderr.push(Buffer.from(text, 'utf8'));
                },
            },
            environment() {
                return process.env;
            },
        };
        return await cli.runCli(request.args, runtime);
    }
    const previousOut = process.stdout.write;
    const previousErr = process.stderr.write;
    const previousCode = process.exitCode;
    process.stdout.write = captureWrite(stdout);
    process.stderr.write = captureWrite(stderr);
    try {
        await cli.runSingleExecutable(request.args, false);
        return process.exitCode ?? 0;
    } finally {
        process.stdout.write = previousOut;
        process.stderr.write = previousErr;
        process.exitCode = previousCode;
    }
}

async function runCheck(request) {
    resetBlankNodes();
    const saved = new Map();
    for (const [key, value] of request.env) {
        saved.set(key, process.env[key]);
        process.env[key] = value;
    }
    const previous = process.cwd();
    const stdout = [];
    const stderr = [];
    let exit = 3;
    try {
        try {
            process.chdir(request.cwd);
        } catch {
            /* the CLI reports a bad working directory itself */
        }
        if (bundledCli !== null) {
            exit = await runBundled(bundledCli, request, stdout, stderr);
        } else {
            const runtime = {
                ...sourceCli.nodeCliRuntime,
                cwd: () => request.cwd,
                stdout: {
                    write(text) {
                        stdout.push(Buffer.from(text, 'utf8'));
                    },
                },
                stderr: {
                    write(text) {
                        stderr.push(Buffer.from(text, 'utf8'));
                    },
                },
                environment: () => process.env,
            };
            exit = await sourceCli.runCli(request.args, runtime);
        }
    } catch {
        exit = 3;
        stderr.push(Buffer.from('Erden could not complete [CLI_OPERATIONAL_FAILURE]\n'));
    } finally {
        try {
            process.chdir(previous);
        } catch {
            /* the previous directory disappeared */
        }
        for (const [key, value] of saved) {
            if (value === undefined) {
                delete process.env[key];
            } else {
                process.env[key] = value;
            }
        }
    }
    if (!Number.isInteger(exit) || exit < 0 || exit > 255) {
        exit = 3;
    }
    return {
        exit,
        stdout: Buffer.concat(stdout),
        stderr: Buffer.concat(stderr),
    };
}

function fingerprint(request) {
    if (process.env.ERDEN_CHECKD_NO_CACHE === '1') {
        return null;
    }
    if (request.args[0] !== 'check') {
        return null;
    }
    let root;
    try {
        root = projectRoot(request.cwd, request.args.slice(1));
    } catch {
        return null;
    }
    if (root === null || hasExternalPackages(root) || hasSymlink(root)) {
        return null;
    }
    const hash = createHash('sha256');
    hash.update(String(PROTOCOL));
    hash.update('\0');
    hash.update(request.args.join('\0'));
    hash.update('\0');
    for (const [key, value] of request.env) {
        hash.update(key);
        hash.update('=');
        hash.update(value);
        hash.update('\0');
    }
    hash.update(root);
    hash.update('\0');
    for (const file of listFiles(root)) {
        hash.update(relative(root, file));
        hash.update('\0');
        hash.update(readFileSync(file));
        hash.update('\0');
    }
    const engines = engineStamp();
    if (engines === null) {
        return null;
    }
    hash.update(engines);
    return hash.digest('hex');
}

function projectRoot(cwd, args) {
    let config;
    const positional = [];
    for (let index = 0; index < args.length; index += 1) {
        const argument = args[index];
        if (argument === '--config') {
            config = args[index + 1];
            index += 1;
        } else if (argument === '--offline' || argument === '--json') {
            continue;
        } else if (argument.startsWith('-')) {
            return null;
        } else {
            positional.push(argument);
        }
    }
    if (config !== undefined) {
        return dirname(resolve(cwd, config));
    }
    if (positional.length > 1) {
        return null;
    }
    const from = resolve(cwd, positional[0] ?? '.');
    let directory = from;
    try {
        if (existsSync(from) && statSync(from).isFile()) {
            directory = dirname(from);
        }
    } catch {
        return null;
    }
    for (;;) {
        const found = MANIFESTS.filter((name) => {
            const path = join(directory, name);
            try {
                return statSync(path).isFile();
            } catch {
                return false;
            }
        });
        if (found.length === 1) {
            return directory;
        }
        if (found.length > 1) {
            return null;
        }
        const parent = dirname(directory);
        if (parent === directory) {
            return null;
        }
        directory = parent;
    }
}

function hasExternalPackages(root) {
    const lock = join(root, 'erden.lock');
    if (!existsSync(lock)) {
        return false;
    }
    const text = readFileSync(lock, 'utf8');
    return !/^packages:\s*\[\]\s*$/mu.test(text);
}

function hasSymlink(root) {
    const pending = [root];
    while (pending.length > 0) {
        const directory = pending.pop();
        for (const entry of readdirSync(directory, { withFileTypes: true })) {
            if (entry.isSymbolicLink()) {
                return true;
            }
            if (entry.isDirectory()) {
                pending.push(join(directory, entry.name));
            }
        }
    }
    return false;
}

function listFiles(root) {
    const files = [];
    const pending = [root];
    while (pending.length > 0) {
        const directory = pending.pop();
        for (const entry of readdirSync(directory, { withFileTypes: true })) {
            const path = join(directory, entry.name);
            if (entry.isDirectory()) {
                pending.push(path);
            } else if (entry.isFile()) {
                files.push(path);
            }
        }
    }
    files.sort();
    return files;
}

const engineDigests = new Map();

function engineStamp() {
    const parts = [];
    for (const path of enginePaths) {
        let stat;
        try {
            stat = lstatSync(path);
        } catch {
            return null;
        }
        if (!stat.isFile() || stat.isSymbolicLink()) {
            return null;
        }
        const identity = `${String(stat.dev)}:${String(stat.ino)}:${String(stat.size)}:${String(stat.mtimeNs)}`;
        let digest = engineDigests.get(path);
        if (digest === undefined || digest.identity !== identity) {
            digest = { identity, sha256: createHash('sha256').update(readFileSync(path)).digest('hex') };
            engineDigests.set(path, digest);
        }
        parts.push(`${identity}:${digest.sha256}`);
    }
    return parts.join('|');
}

function readRequest(socket) {
    const reader = createReader(socket);
    return (async () => {
        const magic = (await reader.take(4)).toString('utf8');
        if (magic !== MAGIC) {
            throw new Error('bad client magic');
        }
        const version = (await reader.take(4)).readUInt32LE(0);
        const cwd = (await reader.blob(64 * 1024)).toString('utf8');
        const argc = (await reader.take(4)).readUInt32LE(0);
        if (argc > 64) {
            throw new Error('too many arguments');
        }
        const args = [];
        for (let index = 0; index < argc; index += 1) {
            args.push((await reader.blob(1024 * 1024)).toString('utf8'));
        }
        const envc = (await reader.take(4)).readUInt32LE(0);
        if (envc > 64) {
            throw new Error('too many environment entries');
        }
        const env = [];
        for (let index = 0; index < envc; index += 1) {
            const key = (await reader.blob(1024)).toString('utf8');
            const value = (await reader.blob(64 * 1024)).toString('utf8');
            if (!/^ERDEN_[A-Z0-9_]+$/u.test(key) || key.startsWith('ERDEN_CHECKD') || key.startsWith('ERDEN_BENCH_')) {
                continue;
            }
            env.push([key, value]);
        }
        return { version, cwd, args, env };
    })();
}

function createReader(socket) {
    let buffer = Buffer.alloc(0);
    let waiting = null;
    let failed = null;
    const timer = setTimeout(() => fail(new Error('request timed out')), 120_000);
    function fail(error) {
        if (failed === null) {
            failed = error;
            clearTimeout(timer);
            socket.destroy();
            if (waiting !== null) {
                waiting.reject(error);
                waiting = null;
            }
        }
    }
    socket.on('data', (chunk) => {
        buffer = Buffer.concat([buffer, chunk]);
        if (waiting !== null && buffer.length >= waiting.need) {
            const { need, resolve } = waiting;
            waiting = null;
            const out = buffer.subarray(0, need);
            buffer = buffer.subarray(need);
            resolve(out);
        }
    });
    socket.on('error', (error) => fail(error));
    socket.on('end', () => fail(new Error('client closed the request')));
    async function take(need) {
        if (failed !== null) {
            throw failed;
        }
        if (buffer.length >= need) {
            const out = buffer.subarray(0, need);
            buffer = buffer.subarray(need);
            return out;
        }
        const out = await new Promise((resolve, reject) => {
            waiting = { need, resolve, reject };
        });
        return out;
    }
    return {
        take,
        blob: async (max) => {
            const length = (await take(4)).readUInt32LE(0);
            if (length > max) {
                throw new Error('frame field is too large');
            }
            return take(length);
        },
    };
}

function writeResponse(socket, exit, stdout, stderr) {
    const header = Buffer.alloc(20);
    header.write(MAGIC, 0, 'utf8');
    header.writeUInt32LE(PROTOCOL, 4);
    header.writeInt32LE(exit, 8);
    header.writeUInt32LE(stdout.length, 12);
    header.writeUInt32LE(stderr.length, 16);
    return new Promise((resolve, reject) => {
        socket.write(Buffer.concat([header, stdout, stderr]), (error) =>
            error === undefined || error === null ? resolve() : reject(error),
        );
    });
}
