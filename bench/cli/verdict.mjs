// A case's verdict in bench/cli/diff.mjs, and the deliberate divergences it allows. No side effects on import.
//
// A case's failures are strings, except a difference of standard output, which is a `StdoutDifference`. A case listed
// in bench/cli/divergences.md names both standard outputs it approves, as exact bytes: the Node.js CLI's frozen one and
// the native front's. The case diverges only when every Node.js run prints exactly the one, every front run exactly the
// other, and nothing else differs. Any other standard output on either side (empty included) and every other failure
// (the exit code or signal, standard error, files, state entries, engine records, a hand-off, the routing) fail it.

/** A difference of a run's standard output: the one failure a listed divergence may explain. */
export class StdoutDifference {
    constructor(text) {
        this.text = text;
    }

    toString() {
        return this.text;
    }
}

const ENDINGS = new Map([
    ['lf', '\n'],
    ['crlf', '\r\n'],
]);
const SIDES = new Map([
    ['node-stdout', 'node'],
    ['native-stdout', 'native'],
]);

/**
 * The divergences a divergences.md lists: for each `## <case name>` heading outside comments, its two approved
 * standard outputs. Each is a fenced block whose info string is `node-stdout` or `native-stdout` and a line ending
 * (`lf` or `crlf`); the output is the block's lines, each ended by that line ending. Throws unless every entry has
 * exactly one of each and they differ.
 */
export function parseDivergences(markdown) {
    const entries = new Map();
    let entry;
    let block;
    for (const line of markdown.replace(/<!--[\s\S]*?-->/gu, '').split('\n')) {
        if (block !== undefined) {
            if (line === '```') {
                if (entry[block.side] !== undefined) {
                    throw new Error(`divergences.md: ${JSON.stringify(entry.name)} has two ${block.side} blocks`);
                }
                entry[block.side] = Buffer.from(block.lines.map((text) => text + block.ending).join(''), 'utf8');
                block = undefined;
            } else {
                block.lines.push(line);
            }
            continue;
        }
        if (line.startsWith('## ')) {
            entry = { name: line.slice(3).trim(), node: undefined, native: undefined };
            if (entries.has(entry.name)) {
                throw new Error(`divergences.md lists ${JSON.stringify(entry.name)} twice`);
            }
            entries.set(entry.name, entry);
            continue;
        }
        const fence = /^```([a-z-]+-stdout)(?: (.*))?$/u.exec(line);
        if (fence !== null) {
            if (entry === undefined || !SIDES.has(fence[1]) || !ENDINGS.has(fence[2])) {
                throw new Error(
                    `divergences.md: ${JSON.stringify(line)} outside an entry, or not <side>-stdout lf|crlf`,
                );
            }
            block = { side: SIDES.get(fence[1]), ending: ENDINGS.get(fence[2]), lines: [] };
        }
    }
    if (block !== undefined) {
        throw new Error(`divergences.md: an unclosed ${block.side} block`);
    }
    for (const { name, node, native } of entries.values()) {
        if (node === undefined || native === undefined || node.equals(native)) {
            throw new Error(
                `divergences.md: ${JSON.stringify(name)} must give a node-stdout and a native-stdout block, and they must differ`,
            );
        }
    }
    return new Map([...entries].map(([name, { node, native }]) => [name, { node, native }]));
}

/**
 * The verdict of `name` with `caseFailures`: `same`, `DIFF`, or `DIVERGES` for a listed divergence (`entry`, from
 * `parseDivergences`) whose only failures are standard output differences and whose runs printed exactly the approved
 * outputs (`stdouts.node` and `stdouts.native`, a Buffer per run). The failures that count are appended to `failures`.
 */
export function settle(name, caseFailures, entry, failures, stdouts = { node: [], native: [] }) {
    if (entry === undefined) {
        failures.push(...caseFailures.map(String));
        return caseFailures.length === 0 ? 'same' : 'DIFF';
    }
    const fatal = caseFailures.filter((failure) => !(failure instanceof StdoutDifference)).map(String);
    for (const side of ['node', 'native']) {
        if (stdouts[side].length === 0) {
            fatal.push(`${name}: no ${side} run to check against its approved standard output`);
        }
        for (const [index, stdout] of stdouts[side].entries()) {
            if (!stdout.equals(entry[side])) {
                fatal.push(
                    `${name} #${String(index + 1)}: ${side} stdout is not the approved one\n  approved: ${JSON.stringify(entry[side].toString('utf8'))}\n  printed : ${JSON.stringify(stdout.toString('utf8').slice(0, 400))}`,
                );
            }
        }
    }
    if (fatal.length > 0) {
        failures.push(
            ...fatal.map(
                (failure) =>
                    `${failure}\n  (listed in bench/cli/divergences.md, which approves only its two standard outputs)`,
            ),
        );
        return 'DIFF';
    }
    return 'DIVERGES';
}
