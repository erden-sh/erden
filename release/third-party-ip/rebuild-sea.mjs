// Rebuilds a single executable from its inputs, by the build's own steps (release/lib/sea.mjs prepareExecutable and
// injectBlob): the Node.js executable copied, prepared (stripped on Linux) and the blob injected with postject. The
// third-party IP evaluation compares the result with the shipped executable byte for byte, so every byte of it is
// accounted for by the Node.js executable and the blob. The copy of the Node.js executable is hashed before it is
// prepared, and must have <node-sha256> (the pin's): what is rebuilt from is what was verified. Writes the
// executable to <out> and prints `{ "node": <sha256 of the copy>, "executable": <sha256> }`; exits 3, printing only
// `node`, when the copy is not the pinned executable.
//
// Usage: node release/third-party-ip/rebuild-sea.mjs <node> <node-sha256> <blob> <os> <out>
import { createHash } from 'node:crypto';
import { chmodSync, copyFileSync, readFileSync } from 'node:fs';

import { injectBlob, prepareExecutable } from '../lib/sea.mjs';

function sha256(bytes) {
    return createHash('sha256').update(bytes).digest('hex');
}

const [node, expected, blob, os, out] = process.argv.slice(2);
if (out === undefined) {
    throw new Error('Usage: rebuild-sea.mjs <node> <node-sha256> <blob> <os> <out>');
}
copyFileSync(node, out);
const used = sha256(readFileSync(out));
if (used !== expected) {
    process.stdout.write(`${JSON.stringify({ node: used })}\n`);
    process.exit(3);
}
chmodSync(out, 0o755);
prepareExecutable(out, os);
await injectBlob(out, readFileSync(blob), os);
process.stdout.write(`${JSON.stringify({ node: used, executable: sha256(readFileSync(out)) })}\n`);
