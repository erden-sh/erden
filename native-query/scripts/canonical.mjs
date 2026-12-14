// The canonical form of an unordered query answer, as native-query's harness computes it (`canonical` in
// src/harness.rs): its fixed parts, then its records sorted by their UTF-8 bytes, each part written as its byte length,
// `:` and its bytes. Only the order of the records is free: a record keeps its terminator and its own bytes. SPARQL JSON
// results (`json`): the raw text of each binding, and the rest of the document as it is. CSV and TSV: the header
// record, then the other records (CSV records end at CRLF outside quoted fields). N-Triples (`ntriples`): the lines.
// Text that does not parse, or JSON that repeats a key, is its own form (`bytes:` and the text).
// scripts/capture.mjs keeps a large sweep answer as the SHA-256 of this form, which the harness compares.

function byteOrder(left, right) {
    return Buffer.compare(Buffer.from(left, 'utf8'), Buffer.from(right, 'utf8'));
}

const JSON_SPACE = ' \t\n\r';

/** `text` without JSON whitespace at either end, as Rust's `trim_matches`. */
function trimmed(text) {
    let start = 0;
    let end = text.length;
    while (start < end && JSON_SPACE.includes(text[start])) {
        start += 1;
    }
    while (end > start && JSON_SPACE.includes(text[end - 1])) {
        end -= 1;
    }
    return { start, end };
}

/**
 * The parts of SPARQL JSON results as raw text, as `json_parts` in src/harness.rs: the fixed parts (everything up to
 * the `[` of `results.bindings`, the whitespace around each binding, and everything from the `]` on) and each binding's
 * text. Undefined unless `text` is one JSON document whose top-level object has exactly one `results.bindings` array,
 * and no object repeats a key.
 */
function jsonParts(text) {
    try {
        JSON.parse(text);
    } catch {
        return undefined;
    }
    const stack = [];
    let open;
    let depth = 0;
    const commas = [];
    let close;
    for (let index = 0; index < text.length; index += 1) {
        const character = text[index];
        if (character === '"') {
            let end = index + 1;
            while (text[end] !== '"') {
                end += text[end] === '\\' ? 2 : 1;
            }
            const top = stack.at(-1);
            if (top?.object && top.expectKey) {
                const key = JSON.parse(text.slice(index, end + 1));
                if (top.keys.has(key)) {
                    return undefined;
                }
                top.keys.add(key);
                top.key = key;
                top.expectKey = false;
            }
            index = end;
        } else if (character === '{' || character === '[') {
            const parent = stack.at(-1);
            const key = parent?.key;
            const results = character === '{' && stack.length === 1 && parent.object && key === 'results';
            if (character === '[' && parent?.results === true && key === 'bindings') {
                if (open !== undefined) {
                    return undefined;
                }
                open = index;
                depth = stack.length + 1;
            }
            stack.push({
                object: character === '{',
                keys: new Set(),
                key: undefined,
                expectKey: character === '{',
                results,
            });
        } else if (character === '}' || character === ']') {
            if (open !== undefined && close === undefined && stack.length === depth) {
                close = index;
            }
            stack.pop();
        } else if (character === ',') {
            const top = stack.at(-1);
            if (top.object) {
                top.expectKey = true;
            }
            if (open !== undefined && close === undefined && stack.length === depth) {
                commas.push(index);
            }
        }
    }
    if (open === undefined || close === undefined) {
        return undefined;
    }
    const inner = text.slice(open + 1, close);
    const whole = trimmed(inner);
    if (whole.start === whole.end) {
        return { fixed: [text.slice(0, open + 1), inner, text.slice(close)], records: [] };
    }
    const fixed = [text.slice(0, open + 1)];
    const records = [];
    const bounds = [open, ...commas, close];
    for (let at = 0; at + 1 < bounds.length; at += 1) {
        const raw = text.slice(bounds[at] + 1, bounds[at + 1]);
        const { start, end } = trimmed(raw);
        fixed.push(raw.slice(0, start), raw.slice(end));
        records.push(raw.slice(start, end));
    }
    fixed.push(text.slice(close));
    return { fixed, records };
}

/** CSV records, each with its CRLF (the last may have none): split at CRLF outside quoted fields. */
function csvRecords(text) {
    const records = [];
    let quoted = false;
    let start = 0;
    for (let index = 0; index < text.length; index += 1) {
        const character = text[index];
        if (character === '"') {
            quoted = !quoted;
        } else if (character === '\r' && !quoted && text[index + 1] === '\n') {
            index += 1;
            records.push(text.slice(start, index + 1));
            start = index + 1;
        }
    }
    if (start < text.length) {
        records.push(text.slice(start));
    }
    return records;
}

/** Lines each with its `\n` (the last may have none), as Rust's `split_inclusive`. */
function lines(text) {
    return text.match(/[^\n]*\n|[^\n]+$/gu) ?? [];
}

export function canonical(text, format) {
    let fixed;
    let rows;
    if (format === 'json') {
        const parts = jsonParts(text);
        if (parts === undefined) {
            return `bytes:${text}`;
        }
        ({ fixed, records: rows } = parts);
    } else if (format === 'csv' || format === 'tsv') {
        const records = format === 'csv' ? csvRecords(text) : lines(text);
        fixed = [records[0] ?? ''];
        rows = records.slice(1);
    } else if (format === 'ntriples') {
        fixed = [''];
        rows = lines(text);
    } else {
        throw new Error(`no canonical form for ${format}`);
    }
    return `canonical:${[...fixed, ...rows.sort(byteOrder)].map((part) => `${String(Buffer.byteLength(part, 'utf8'))}:${part}`).join('')}`;
}
