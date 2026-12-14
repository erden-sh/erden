// The unordered comparison of bench/cli/diff.mjs (`unordered: '<format>'` on a case): the standard output of a query
// whose answer has no order is parsed in its declared format, and two outputs are the same answer when everything but
// the order of the answer's records is byte-identical: the header, every record with its own terminator, and whatever
// precedes or follows the records. No side effects on import.
//
// - csv: RFC 4180 records ending in CRLF; a quoted field may hold commas, quotes ("") and line breaks.
// - tsv: records ending in LF (SPARQL TSV escapes line breaks inside terms).
// - sparql-json: SPARQL JSON results; the text of each binding is a record, and the rest of the document (keys,
//   whitespace and escapes included) is compared byte for byte.
// - table: the CLI's table, a header line, one line per row, then `<n> row(s)` and the lines after it.
//
// An output that does not parse in its format has no unordered form: it is compared byte for byte (fail closed).

/** The formats an `unordered` case may declare. */
export const UNORDERED_FORMATS = Object.freeze(['csv', 'tsv', 'sparql-json', 'table']);

/** Byte order of two strings' UTF-8 encodings. */
function byteOrder(left, right) {
    return Buffer.compare(Buffer.from(left, 'utf8'), Buffer.from(right, 'utf8'));
}

/** RFC 4180 records, each with its CRLF terminator (the last may have none); undefined when not well-formed CSV. */
function csvRecords(text) {
    const records = [];
    let start = 0;
    let index = 0;
    while (index < text.length) {
        // One record: fields separated by commas, up to CRLF or the end.
        for (;;) {
            if (text[index] === '"') {
                index += 1;
                for (;;) {
                    if (index >= text.length) {
                        return undefined; // an unclosed quote
                    }
                    if (text[index] === '"') {
                        if (text[index + 1] === '"') {
                            index += 2;
                            continue;
                        }
                        index += 1;
                        break;
                    }
                    index += 1;
                }
            } else {
                while (index < text.length && !',"\r\n'.includes(text[index])) {
                    index += 1;
                }
                if (text[index] === '"') {
                    return undefined; // a quote inside an unquoted field
                }
            }
            if (text[index] === ',') {
                index += 1;
                continue;
            }
            break;
        }
        if (index >= text.length) {
            records.push(text.slice(start));
            break;
        }
        if (text[index] === '\r' && text[index + 1] === '\n') {
            index += 2;
            records.push(text.slice(start, index));
            start = index;
            continue;
        }
        return undefined; // a bare CR or LF, or text after a closing quote
    }
    return records;
}

/** Lines each with its LF (the last may have none). */
function lines(text) {
    return text.match(/[^\n]*\n|[^\n]+$/gu) ?? [];
}

const JSON_SPACE = ' \t\n\r';

/**
 * The parts of SPARQL JSON results, as raw text: everything up to the `[` of `results.bindings`, the text of each
 * binding (trimmed of JSON whitespace), and the separators and text after the bindings. Only the order of the bindings
 * is free; keys, whitespace and escapes compare byte for byte. Undefined unless the text is one JSON document with
 * exactly one `results.bindings` array, and no object repeats a key.
 */
function jsonParts(text) {
    try {
        JSON.parse(text);
    } catch {
        return undefined;
    }
    // A scan of the valid document: a stack of containers, each object with its last key.
    const stack = [];
    let found;
    let index = 0;
    while (index < text.length) {
        const character = text[index];
        if (character === '"') {
            let end = index + 1;
            while (text[end] !== '"') {
                end += text[end] === '\\' ? 2 : 1;
            }
            const top = stack.at(-1);
            if (top?.type === 'object' && top.expectKey) {
                top.key = JSON.parse(text.slice(index, end + 1));
                if (top.keys.has(top.key)) {
                    return undefined; // a repeated key, which JSON.parse would drop
                }
                top.keys.add(top.key);
                top.expectKey = false;
            }
            index = end + 1;
            continue;
        }
        if (character === '{' || character === '[') {
            const parent = stack.at(-1);
            const path = parent === undefined ? [] : [...parent.path, parent.type === 'object' ? parent.key : null];
            if (
                character === '[' &&
                path.length === 2 &&
                path[0] === 'results' &&
                path[1] === 'bindings' &&
                stack[0]?.type === 'object'
            ) {
                if (found !== undefined) {
                    return undefined;
                }
                found = { open: index, depth: stack.length + 1, commas: [], close: undefined };
            }
            stack.push({
                type: character === '{' ? 'object' : 'array',
                path,
                expectKey: character === '{',
                keys: new Set(),
                key: undefined,
            });
        } else if (character === '}' || character === ']') {
            if (found?.depth === stack.length && character === ']' && found.close === undefined) {
                found.close = index;
            }
            stack.pop();
        } else if (character === ',') {
            const top = stack.at(-1);
            if (top.type === 'object') {
                top.expectKey = true;
            }
            if (found?.depth === stack.length && found.close === undefined) {
                found.commas.push(index);
            }
        }
        index += 1;
    }
    if (found === undefined || found.close === undefined) {
        return undefined;
    }
    const inner = text.slice(found.open + 1, found.close);
    if ([...inner].every((character) => JSON_SPACE.includes(character))) {
        return { before: [text.slice(0, found.open + 1)], records: [], after: [inner, text.slice(found.close)] };
    }
    const bounds = [found.open, ...found.commas, found.close];
    const records = [];
    const separators = [];
    for (let at = 0; at + 1 < bounds.length; at += 1) {
        const raw = text.slice(bounds[at] + 1, bounds[at + 1]);
        let start = 0;
        let end = raw.length;
        while (start < end && JSON_SPACE.includes(raw[start])) {
            start += 1;
        }
        while (end > start && JSON_SPACE.includes(raw[end - 1])) {
            end -= 1;
        }
        records.push(raw.slice(start, end));
        separators.push(raw.slice(0, start), raw.slice(end));
    }
    return { before: [text.slice(0, found.open + 1)], records, after: [...separators, text.slice(found.close)] };
}

/** The parts of an output: `before` and `after` compared exactly, `records` as a multiset; undefined if unparsable. */
function parts(text, format) {
    switch (format) {
        case 'csv': {
            const records = csvRecords(text);
            if (records === undefined || records.length === 0) {
                return undefined;
            }
            return { before: [records[0]], records: records.slice(1), after: [] };
        }
        case 'tsv': {
            if (text.includes('\r')) {
                return undefined;
            }
            const records = lines(text);
            if (records.length === 0) {
                return undefined;
            }
            return { before: [records[0]], records: records.slice(1), after: [] };
        }
        case 'sparql-json':
            return jsonParts(text);
        case 'table': {
            const all = lines(text);
            const count = all.findIndex((line) => /^\d+ rows?\n$/u.test(line));
            if (count < 1 || Number.parseInt(all[count], 10) !== count - 1) {
                return undefined;
            }
            return { before: [all[0]], records: all.slice(1, count), after: all.slice(count) };
        }
        default:
            throw new Error(`no unordered form for ${String(format)}`);
    }
}

/**
 * The unordered form of an output in `format`: equal for two outputs exactly when they differ at most in the order of
 * their records. An output that does not parse is its own bytes, so it equals only the same bytes.
 */
export function unorderedForm(buffer, format) {
    const text = buffer.toString('utf8');
    const parsed = Buffer.from(text, 'utf8').equals(buffer) ? parts(text, format) : undefined;
    if (parsed === undefined) {
        return JSON.stringify({ bytes: buffer.toString('base64') });
    }
    return JSON.stringify({ ...parsed, records: [...parsed.records].sort(byteOrder) });
}

/** Whether two outputs in `format` are the same unordered answer (byte-identical ones always are). */
export function sameUnordered(left, right, format) {
    return left.equals(right) || unorderedForm(left, format) === unorderedForm(right, format);
}
