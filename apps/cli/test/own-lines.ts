const RECOVERY = /(?:^|\n)Docs: https:\/\/erden\.sh\/docs\/errors|^\{"schema":"erden\.error\/v1"/u;

/**
 * What a command wrote before the recovery details. A failed command writes its own lines first, exactly as it
 * always has, and then one more piece of text that ends in the advisory's address; with `--json` it writes one
 * `erden.error/v1` line instead. `recovery.test.ts` covers both, so the tests of each command assert only the
 * command's own lines.
 */
/** The `erden.error/v1` document a failed `--json` command wrote. */
export function errorDocument(written: ReadonlyArray<string>): Readonly<Record<string, unknown>> {
    const documents = written.filter((text) => text.startsWith('{"schema":"erden.error/v1"'));
    if (documents.length !== 1) {
        throw new Error(`expected one erden.error/v1 line on standard error, found ${String(documents.length)}`);
    }
    return JSON.parse(documents[0] as string) as Record<string, unknown>;
}

export function ownLines(written: ReadonlyArray<string>): ReadonlyArray<string> {
    return written.filter((text) => !RECOVERY.test(text));
}
