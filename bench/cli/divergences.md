# Deliberate divergences of the native front

The parity bar of `bench/cli/diff.mjs` is byte-identical to the Node.js CLI: standard output, standard error, the exit
code, the project files and the state entries. A case's standard output may differ only when it is listed here, under a
`## ` heading that is its exact case name, with why the difference is deliberate, who agreed to it, and what would
remove it. A listing exempts standard output only: every other difference (exit code, signal, standard error, files,
state entries, engine records, a hand-off, the routing) still fails the case (bench/cli/verdict.mjs).

`diff.mjs` reads the headings: a listed case whose standard output differs, and nothing else, is reported as `DIVERGES`
and does not fail the run; a listed case that is identical, or a heading that names no case, fails it. Keep the list
short and sorted by case name.

<!-- Example (not a heading, so not read):
## <exact case name>

What differs, and why. Agreed in <PR or issue>. Removed when <condition>.
-->

## query datetime duration sums csv

The native engine binds every `dateTime + dayTimeDuration` sum, in either operand order, with the value XPath Functions
3.1 defines (op:add-dayTimeDuration-to-dateTime); the Node.js CLI's WebAssembly Oxigraph leaves some of them unbound,
because its optimizer swaps the operands of `+` and its evaluator has no case for the swapped sum. A correctness fix in
native-query/patches/spareval, not a compatibility choice (native-query/DIVERGENCES.md 3). Agreed by the owner,
2026-12-13. Removed never: the Node.js baseline is frozen with the bug.

Where the native query engine differs from the Node.js CLI's outside every case, and why: native-query/DIVERGENCES.md.
