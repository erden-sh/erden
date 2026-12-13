// Rebuilds a single executable from its inputs, by the build's own steps (release/lib/sea.mjs prepareExecutable and
// injectBlob): the Node.js executable copied, prepared (stripped on Linux) and the blob injected with postject. The
// third-party IP evaluation compares the result with the shipped executable byte for byte, so every byte of it is
// accounted for by the Node.js executable and the blob. Writes the executable to <out> and prints its SHA-256.
//
// Usage: node release/third-party-ip/rebuild-sea.mjs <node> <blob> <os> <out>
import { createHash } from 'node:crypto';
import { chmodSync, copyFileSync, readFileSync } from 'node:fs';

import { injectBlob, prepareExecutable } from '../lib/sea.mjs';

const [node, blob, os, out] = process.argv.slice(2);
if (out === undefined) {
    throw new Error('Usage: rebuild-sea.mjs <node> <blob> <os> <out>');
}
copyFileSync(node, out);
chmodSync(out, 0o755);
prepareExecutable(out, os);
await injectBlob(out, readFileSync(blob), os);
process.stdout.write(`${createHash('sha256').update(readFileSync(out)).digest('hex')}\n`);
