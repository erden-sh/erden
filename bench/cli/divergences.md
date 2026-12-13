# Deliberate divergences of the native front

The parity bar of `bench/cli/diff.mjs` is byte-identical to the Node.js CLI: standard output, standard error, the exit
code, the project files and the state entries. A case's standard output may differ only when it is listed here, under a
`## ` heading that is its exact case name, with why the difference is deliberate, who agreed to it, and what would
remove it. An entry approves two exact standard outputs: the Node.js CLI's, frozen, in a `node-stdout` block, and the
native front's in a `native-stdout` block, each fence naming the line ending (`lf` or `crlf`) that ends every line of the
block. Nothing else may differ: the exit code, signal, standard error, files, state entries, engine records, hand-off
and routing must still be identical (bench/cli/verdict.mjs).

`diff.mjs` reads the entries: a listed case whose every Node.js run prints exactly its `node-stdout`, whose every
front run prints exactly its `native-stdout`, and that differs in nothing else, is reported as `DIVERGES` and does not
fail the run. Any other output, a listed case that is identical, an entry without both blocks, or a heading that names
no single-run case fails it. Keep the list short and sorted by case name.

<!-- Example (not a heading, so not read):
## <exact case name>

What differs, and why. Agreed in <PR or issue>. Removed when <condition>.

```node-stdout lf
<the Node.js CLI's standard output>
```

```native-stdout lf
<the front's standard output>
```
-->

## query datetime duration sums csv

The native engine binds every `dateTime + dayTimeDuration` sum, in either operand order, with the value XPath Functions
3.1 defines (op:add-dayTimeDuration-to-dateTime); the Node.js CLI's WebAssembly Oxigraph leaves some of them unbound,
because its optimizer swaps the operands of `+` and its evaluator has no case for the swapped sum. A correctness fix in
native-query/patches/spareval, not a compatibility choice (native-query/DIVERGENCES.md 3). Agreed by the owner,
2026-12-13. Removed never: the Node.js baseline is frozen with the bug.

The values are the ones op:add-dayTimeDuration-to-dateTime gives (native-query/tests/corpus/queries/datetime-arithmetic.rq
derives them): 12:30:00Z + PT1S, 2024-02-29T12:30:00+05:30 + P1DT2H (a leap day, kept in its offset),
12:30:00 + PT1S without a timezone, the same sum after casts, and PT1S + 12:30:00Z. Node.js leaves `offset` and `cast`
unbound.

```node-stdout crlf
zoned,offset,local,cast,commuted
2023-03-10T12:30:01Z,,2023-03-10T12:30:01,,2023-03-10T12:30:01Z
```

```native-stdout crlf
zoned,offset,local,cast,commuted
2023-03-10T12:30:01Z,2024-03-01T14:30:00+05:30,2023-03-10T12:30:01,2024-02-29T12:30:01Z,2023-03-10T12:30:01Z
```

Where the native query engine differs from the Node.js CLI's outside every case, and why: native-query/DIVERGENCES.md.
