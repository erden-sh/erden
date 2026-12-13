// The canonical form of an unordered query answer, as native-query's harness computes it (`canonical` in
// src/harness.rs): its header, then its rows sorted by their UTF-8 bytes, one per line. SPARQL JSON results (`json`):
// the head, then each binding, as JSON with sorted keys (a boolean answer is kept as it is). CSV and TSV: the header
// record, then the other records (CSV records end at CRLF outside quoted fields). N-Triples (`ntriples`): the lines.
// scripts/capture.mjs keeps a large sweep answer as the SHA-256 of this form, which the harness compares.

function byteOrder(left, right) {
    return Buffer.compare(Buffer.from(left, 'utf8'), Buffer.from(right, 'utf8'));
}

/** JSON with every object's keys sorted by their UTF-8 bytes. */
function sortedJson(value) {
    if (Array.isArray(value)) {
        return `[${value.map(sortedJson).join(',')}]`;
    }
    if (value !== null && typeof value === 'object') {
        return `{${Object.keys(value)
            .sort(byteOrder)
            .map((key) => `${JSON.stringify(key)}:${sortedJson(value[key])}`)
            .join(',')}}`;
    }
    return JSON.stringify(value);
}

function csvRecords(text) {
    const records = [];
    let quoted = false;
    let start = 0;
    for (let index = 0; index < text.length; index += 1) {
        const character = text[index];
        if (character === '"') {
            quoted = !quoted;
        } else if (character === '\r' && !quoted && text[index + 1] === '\n') {
            records.push(text.slice(start, index));
            index += 1;
            start = index + 1;
        }
    }
    if (start < text.length) {
        records.push(text.slice(start));
    }
    return records;
}

/** Lines split at `\n`, without the empty string after a final `\n` (Rust's `split_terminator`). */
function lines(text) {
    const parts = text.split('\n');
    if (parts.at(-1) === '') {
        parts.pop();
    }
    return parts;
}

export function canonical(text, format) {
    let header;
    let rows;
    if (format === 'json') {
        let value;
        try {
            value = JSON.parse(text);
        } catch {
            return text;
        }
        if (value === null || typeof value !== 'object' || !('results' in value)) {
            return text;
        }
        header = sortedJson(value.head);
        rows = (Array.isArray(value.results?.bindings) ? value.results.bindings : []).map(sortedJson);
    } else if (format === 'csv' || format === 'tsv') {
        const records = format === 'csv' ? csvRecords(text) : lines(text);
        header = records[0] ?? '';
        rows = records.slice(1);
    } else if (format === 'ntriples') {
        header = '';
        rows = lines(text);
    } else {
        throw new Error(`no canonical form for ${format}`);
    }
    return [header, ...rows.sort(byteOrder)].join('\n');
}
