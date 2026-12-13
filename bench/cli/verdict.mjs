// A case's verdict in bench/cli/diff.mjs. No side effects on import.
//
// A case's failures are strings, except a difference of standard output, which is a `StdoutDifference`. A case listed
// in bench/cli/divergences.md may differ only in its standard output: that is all a listed divergence exempts. Every
// other failure (the exit code or signal, standard error, files, state entries, engine records, a hand-off, the
// routing) still fails it, and a listed case whose standard output no longer differs fails too, so the list stays
// true.

/** A difference of a run's standard output: the one failure a listed divergence exempts. */
export class StdoutDifference {
    constructor(text) {
        this.text = text;
    }

    toString() {
        return this.text;
    }
}

/**
 * The verdict of `name` with `caseFailures`: `same`, `DIFF`, or `DIVERGES` for a listed divergence whose only failures
 * are standard output differences. The failures that count are appended to `failures`, as strings.
 */
export function settle(name, caseFailures, listed, failures) {
    const fatal = caseFailures.filter((failure) => !(failure instanceof StdoutDifference)).map(String);
    if (!listed) {
        failures.push(...caseFailures.map(String));
        return caseFailures.length === 0 ? 'same' : 'DIFF';
    }
    if (fatal.length > 0) {
        failures.push(
            ...fatal.map(
                (failure) => `${failure}\n  (listed in bench/cli/divergences.md, which exempts only standard output)`,
            ),
        );
        return 'DIFF';
    }
    if (caseFailures.length === 0) {
        failures.push(`${name}: listed in bench/cli/divergences.md but identical; remove it from the list`);
        return 'DIFF';
    }
    return 'DIVERGES';
}
