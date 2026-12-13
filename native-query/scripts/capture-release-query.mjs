#!/usr/bin/env node
// Captures the goldens of native-query's release query parser (src/release_query) from the TypeScript parser.
//
//   node native-query/scripts/capture-release-query.mjs
//
// Needs packages/contracts built (`pnpm --filter @erden/contracts... build`). Reads
// native-query/tests/corpus/release-query.json and writes native-query/tests/goldens/release-query.json: for every
// expanded case, in order, either `{ reason }` (the closed reason of the rejection) or `{ form, canonical,
// engineQuery, querySha256, projection, variables }`.
//
// A corpus case is a query text, or a generator that tests/release_query.rs expands the same way:
//
// - `{ "file": "<path from the repository root>" }`: the file's UTF-8 text;
// - `{ "concat": [part, ...] }`: the parts joined, where a part is a string, `{ "unit": n }` (one UTF-16 code unit,
//   which may be a lone surrogate), `{ "index": 0 }` (the index of the innermost repeat, in decimal), or
//   `{ "repeat": [part, ...], "times": n, "separator": "..." }`;
// - `{ "repeat": ... }`: as the part;
// - `{ "bytes": [item, ...] }`: a transport body, decoded by `decodeReleaseQueryBytes` before parsing, where an item is
//   a byte or a part (its UTF-8 bytes);
// - `{ "mutants": { "seed", "count", "manifest", "fragments" } }`: `count` cases, the seeded mutations of
//   packages/contracts/test/release-query/corpus.test.ts (mulberry32) over the manifest's accepted fixtures.

import { spawnSync } from 'node:child_process';
import { readFileSync, writeFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';

const HERE = dirname(fileURLToPath(import.meta.url));
const CRATE = join(HERE, '..');
const REPO = join(CRATE, '..');
const CORPUS = join(CRATE, 'tests/corpus/release-query.json');
const GOLDEN = join(CRATE, 'tests/goldens/release-query.json');

const { decodeReleaseQueryBytes, isReleaseQueryError, parseReleaseQuery } = await import(
    pathToFileURL(join(REPO, 'packages/contracts/dist/release-query/index.js')).href
);

function mulberry32(seed) {
    let state = seed >>> 0;
    return function random() {
        state = (state + 0x6d2b79f5) >>> 0;
        let value = state;
        value = Math.imul(value ^ (value >>> 15), value | 1);
        value ^= value + Math.imul(value ^ (value >>> 7), value | 61);
        return ((value ^ (value >>> 14)) >>> 0) / 4_294_967_296;
    };
}

function mutate(base, random, fragments) {
    let text = base;
    const edits = 1 + Math.floor(random() * 3);
    for (let edit = 0; edit < edits; edit += 1) {
        const at = Math.floor(random() * (text.length + 1));
        const choice = random();
        if (choice < 0.35) {
            const length = 1 + Math.floor(random() * 6);
            text = text.slice(0, at) + text.slice(at + length);
        } else if (choice < 0.8) {
            const fragment = fragments[Math.floor(random() * fragments.length)] ?? '';
            text = text.slice(0, at) + fragment + text.slice(at);
        } else {
            const length = 1 + Math.floor(random() * 12);
            text = text.slice(0, at) + text.slice(at, at + length).repeat(2) + text.slice(at + length);
        }
    }
    return text;
}

function part(spec, index) {
    if (typeof spec === 'string') {
        return spec;
    }
    if (spec.unit !== undefined) {
        return String.fromCharCode(spec.unit);
    }
    if (spec.index !== undefined) {
        return String(index + spec.index);
    }
    if (spec.concat !== undefined) {
        return spec.concat.map((item) => part(item, index)).join('');
    }
    if (spec.repeat !== undefined) {
        const items = [];
        for (let round = 0; round < spec.times; round += 1) {
            items.push(spec.repeat.map((item) => part(item, round)).join(''));
        }
        return items.join(spec.separator ?? '');
    }
    throw new Error(`unknown corpus part ${JSON.stringify(spec)}`);
}

function expand(spec) {
    if (typeof spec === 'object' && spec.bytes !== undefined) {
        const bytes = [];
        for (const item of spec.bytes) {
            if (typeof item === 'number') {
                bytes.push(item);
            } else {
                bytes.push(...Buffer.from(part(item, 0), 'utf8'));
            }
        }
        return [Uint8Array.from(bytes)];
    }
    if (typeof spec === 'object' && spec.file !== undefined) {
        return [readFileSync(join(REPO, spec.file), 'utf8')];
    }
    if (typeof spec === 'object' && spec.mutants !== undefined) {
        const { seed, count, manifest, fragments } = spec.mutants;
        const accepted = JSON.parse(readFileSync(join(REPO, manifest), 'utf8')).accepted;
        const bases = accepted.map((name) => readFileSync(join(REPO, dirname(manifest), 'accepted', name), 'utf8'));
        const random = mulberry32(seed);
        const texts = [];
        for (let index = 0; index < count; index += 1) {
            texts.push(mutate(bases[index % bases.length] ?? '', random, fragments));
        }
        return texts;
    }
    return [part(spec, 0)];
}

let unclosed = 0;

function outcome(input) {
    let parsed;
    try {
        parsed = parseReleaseQuery(typeof input === 'string' ? input : decodeReleaseQueryBytes(input));
    } catch (cause) {
        // registryRefusal: a closed reason, and `syntax` for anything that is not a ReleaseQueryError.
        if (!isReleaseQueryError(cause)) {
            unclosed += 1;
            return { reason: 'syntax' };
        }
        return { reason: cause.reason ?? 'syntax' };
    }
    return {
        form: parsed.form,
        canonical: parsed.canonical,
        engineQuery: parsed.engineQuery,
        querySha256: parsed.querySha256,
        projection: parsed.projection,
        variables: parsed.variables,
    };
}

const corpus = JSON.parse(readFileSync(CORPUS, 'utf8'));
const cases = corpus.cases.flatMap(expand).map(outcome);
const tally = new Map();
for (const entry of cases) {
    const key = entry.reason ?? 'accepted';
    tally.set(key, (tally.get(key) ?? 0) + 1);
}
writeFileSync(GOLDEN, `${JSON.stringify({ schema: 'erden.release-query-parser-goldens/v1', cases }, null, 4)}\n`);
// The goldens are committed, so they take the repository's formatting (oxfmt reindents JSON; the values are unchanged).
const formatted = spawnSync(join(REPO, 'node_modules/.bin/oxfmt'), [GOLDEN], { stdio: 'inherit' });
if (formatted.status !== 0) {
    throw new Error(`oxfmt on the goldens exited with ${String(formatted.status)}`);
}
console.log(`${String(cases.length)} cases, ${String(unclosed)} refused by an exception other than ReleaseQueryError`);
for (const [key, count] of [...tally].sort()) {
    console.log(`${key}\t${String(count)}`);
}
