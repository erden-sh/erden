// Preload for the one-time phase breakdown of `erden check` (bench/cli/phases.mjs). Loaded with
// NODE_OPTIONS=--require=<this file> (CommonJS, because a Node.js single executable ignores --import but honors
// --require), it changes nothing the CLI computes: it wraps a few Node.js built-ins to stamp a timeline, and writes the
// timeline as JSON to the file ERDEN_PHASE_OUT names when the process exits.
//
// Stamps, in ms since the process's time origin (performance.timeOrigin, set as Node.js starts):
// - preload: this module runs (Node.js bootstrap is done; the CLI's modules are not loaded yet);
// - body: the first performance.now() or node:sea isSea() call after the preload: bin.ts's first statement, or the
//   single executable entry's (sea.ts) check, so the CLI's module graph has loaded and evaluated;
// - spawn / spawnSync of every child, with the executable's basename, until its 'close' (async) or return (sync);
// - readFileSync of engine binaries, and sha256 time (Hash.update + digest), with byte counts;
// - stdout: the first and last process.stdout.write;
// - exit: the 'exit' event.
'use strict';

const childProcess = require('node:child_process');
const crypto = require('node:crypto');
const fs = require('node:fs');
const { syncBuiltinESMExports } = require('node:module');
const { basename } = require('node:path');

const now = performance.now.bind(performance);
const out = process.env.ERDEN_PHASE_OUT;
const record = {
    preload: now(),
    // The same instant on CLOCK_MONOTONIC (ns), which V8's --cpu-prof timestamps also use.
    preloadHrtimeNs: process.hrtime.bigint().toString(),
    body: null,
    spawns: [],
    binaryReads: [],
    hash: { ms: 0, bytes: 0, calls: 0 },
    stdout: { first: null, last: null, bytes: 0 },
    exit: null,
};

function stampBody() {
    record.body ??= now();
}
performance.now = function patchedNow() {
    stampBody();
    return now();
};

// The single executable's entry (sea.ts) calls isSea() once its bundle has loaded; bin.ts calls performance.now().
const sea = require('node:sea');

const { isSea } = sea;
sea.isSea = function patchedIsSea() {
    stampBody();
    return isSea();
};

function label(command, args) {
    const name = basename(String(command));
    return name === basename(process.execPath) && Array.isArray(args) && args.length > 0
        ? `${name} ${basename(String(args[0]))}`
        : name;
}

const { spawn, spawnSync } = childProcess;
childProcess.spawn = function patchedSpawn(command, args, options) {
    const entry = { command: label(command, args), sync: false, start: now(), end: null };
    record.spawns.push(entry);
    const child = spawn.call(this, command, args, options);
    child.once('close', () => {
        entry.end = now();
    });
    return child;
};
childProcess.spawnSync = function patchedSpawnSync(command, args, options) {
    const entry = { command: label(command, args), sync: true, start: now(), end: null };
    record.spawns.push(entry);
    try {
        return spawnSync.call(this, command, args, options);
    } finally {
        entry.end = now();
    }
};

const ENGINES = new Set(['erden-reasoner', 'erden-shacl', 'erden-gate']);
const { readFileSync } = fs;
fs.readFileSync = function patchedReadFileSync(path, options) {
    const start = now();
    const value = readFileSync.call(this, path, options);
    if ((typeof path === 'string' || path instanceof URL) && ENGINES.has(basename(String(path)))) {
        record.binaryReads.push({ file: basename(String(path)), start, end: now(), bytes: value.length });
    }
    return value;
};

const hashPrototype = Object.getPrototypeOf(crypto.createHash('sha256'));
const { update, digest } = hashPrototype;
hashPrototype.update = function patchedUpdate(data, encoding) {
    const start = now();
    const result = update.call(this, data, encoding);
    record.hash.ms += now() - start;
    record.hash.bytes += typeof data === 'string' ? Buffer.byteLength(data) : data.byteLength;
    return result;
};
hashPrototype.digest = function patchedDigest(encoding) {
    const start = now();
    const result = digest.call(this, encoding);
    record.hash.ms += now() - start;
    record.hash.calls += 1;
    return result;
};
syncBuiltinESMExports();

const write = process.stdout.write.bind(process.stdout);
process.stdout.write = function patchedWrite(chunk, ...rest) {
    const at = now();
    record.stdout.first ??= at;
    record.stdout.last = at;
    record.stdout.bytes += typeof chunk === 'string' ? Buffer.byteLength(chunk) : chunk.byteLength;
    return write(chunk, ...rest);
};

process.once('exit', () => {
    record.exit = now();
    if (out !== undefined && out !== '') {
        fs.writeFileSync(out, `${JSON.stringify(record)}\n`);
    }
});
