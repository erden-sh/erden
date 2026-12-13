// The canonical form of an unordered query answer, as native-query's harness computes it (`canonical` in
// src/harness.rs): its header, then its rows sorted by their UTF-8 bytes, each part written as its byte length, `:` and
// its bytes. A row keeps its terminator. SPARQL JSON results (`json`): the document without its bindings and the text
// after it, then each binding, as JSON with sorted keys. CSV and TSV: the header record, then the other records (CSV
// records end at CRLF outside quoted fields). N-Triples (`ntriples`): the lines. Text that does not parse is its own
// form (`bytes:` and the text).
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
    let header;
    let rows;
    if (format === 'json') {
        const document = text.replace(/\s+$/u, '');
        let value;
        try {
            value = JSON.parse(document);
        } catch {
            return `bytes:${text}`;
        }
        if (value === null || typeof value !== 'object' || !Array.isArray(value.results?.bindings)) {
            return `bytes:${text}`;
        }
        const { bindings, ...results } = value.results;
        header = `${sortedJson({ ...value, results })}${text.slice(document.length)}`;
        rows = bindings.map(sortedJson);
    } else if (format === 'csv' || format === 'tsv' || format === 'ntriples') {
        const records = format === 'csv' ? csvRecords(text) : lines(text);
        if (format === 'ntriples') {
            header = '';
            rows = records;
        } else {
            header = records[0] ?? '';
            rows = records.slice(1);
        }
    } else {
        throw new Error(`no canonical form for ${format}`);
    }
    return `canonical:${[header, ...rows.sort(byteOrder)].map((part) => `${String(Buffer.byteLength(part, 'utf8'))}:${part}`).join('')}`;
}
