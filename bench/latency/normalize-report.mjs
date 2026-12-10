// Compares check reports as normalized graphs. Blank-node labels and array order are
// evaluation artifacts. Object keys are sorted. No third-party canonicalizer: the algorithm
// is local, so it does not take a dependency outside release/license-policy.json.

function canonical(value) {
    if (value === null) {
        return 'null';
    }
    const kind = typeof value;
    if (kind === 'string' || kind === 'number' || kind === 'boolean') {
        return JSON.stringify(value);
    }
    if (Array.isArray(value)) {
        return `[${value.map((item) => canonical(item)).join(',')}]`;
    }
    const keys = Object.keys(value).sort();
    return `{${keys.map((key) => `${JSON.stringify(key)}:${canonical(value[key])}`).join(',')}}`;
}

function walk(value, visit) {
    visit(value);
    if (Array.isArray(value)) {
        for (const item of value) {
            walk(item, visit);
        }
        return;
    }
    if (value !== null && typeof value === 'object') {
        for (const item of Object.values(value)) {
            walk(item, visit);
        }
    }
}

function mapStrings(value, replace) {
    if (typeof value === 'string') {
        return replace(value);
    }
    if (Array.isArray(value)) {
        return value.map((item) => mapStrings(item, replace));
    }
    if (value !== null && typeof value === 'object') {
        const out = {};
        for (const [key, item] of Object.entries(value)) {
            out[key] = mapStrings(item, replace);
        }
        return out;
    }
    return value;
}

function sortArrays(value) {
    if (Array.isArray(value)) {
        const items = value.map((item) => sortArrays(item));
        items.sort((left, right) => {
            const a = canonical(left);
            const b = canonical(right);
            if (a < b) {
                return -1;
            }
            if (a > b) {
                return 1;
            }
            return 0;
        });
        return items;
    }
    if (value !== null && typeof value === 'object') {
        const out = {};
        for (const [key, item] of Object.entries(value)) {
            out[key] = sortArrays(item);
        }
        return out;
    }
    return value;
}

function relabelBlanks(value) {
    const ids = [];
    walk(value, (node) => {
        if (typeof node === 'string' && /^n3-\d+$/u.test(node) && !ids.includes(node)) {
            ids.push(node);
        }
    });
    if (ids.length === 0) {
        return value;
    }
    function signature(id) {
        return canonical(
            mapStrings(value, (text) => {
                if (!/^n3-\d+$/u.test(text)) {
                    return text;
                }
                return text === id ? '\u0000' : '\u0001';
            }),
        );
    }
    const labels = new Map(
        [...ids]
            .sort((left, right) => {
                const a = signature(left);
                const b = signature(right);
                if (a < b) {
                    return -1;
                }
                if (a > b) {
                    return 1;
                }
                return left < right ? -1 : 1;
            })
            .map((id, index) => [id, `_:b${String(index)}`]),
    );
    return mapStrings(value, (text) => labels.get(text) ?? text);
}

/** Canonical text of a check report. Equal text means the same normalized graph. */
export function normalizeReport(bytes) {
    const text = Buffer.isBuffer(bytes) ? bytes.toString('utf8') : String(bytes);
    return canonical(sortArrays(relabelBlanks(JSON.parse(text))));
}
