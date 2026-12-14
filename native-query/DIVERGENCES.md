# Where native-query differs from the Node.js CLI's query engine

The parity bar of the Rust rewrite is byte-identical behavior (standard output, standard error, exit code, files
written) as `bench/cli/diff.mjs` checks it. This file lists where the native query engine cannot or does not meet that
bar, with the reason and how the difference is bounded. It is not the differential's allowlist
(bench/cli/divergences.md, whose headings are case names): no diff case depends on these differences.

## query-engine (native-query/)

The local SPARQL engine is the Rust `oxigraph` 0.5.9 crate, the same source the Node.js CLI's npm `oxigraph@0.5.9`
WebAssembly build is compiled from, with the same features (RDF 1.2, the GeoSPARQL functions), the same blank-node
entropy (Erden's seeded xorshift stream behind getrandom), the same `NOW()` clock precision, and the worker's timeout
and trap semantics. native-query/tests/corpus runs its corpus against goldens captured from the Node.js CLI
(native-query/scripts/capture.mjs). What still differs:

1. **Deliberate: the order of unordered answers.** An answer with no ORDER BY (or with ties under it) may come in
   another order than the Node.js CLI's. spareval answers the groups of GROUP BY, the nodes of a transitive closure
   (`p+`, `p*`) and the graphs of a zero-length path in the iteration order of FxHashMap and FxHashSet tables, and that
   order depends on the target: rustc-hash's FxHasher is a different function on 32-bit targets, and std's hashbrown
   scans 8-byte control groups on wasm32 but 16-byte ones with SSE2. The Node.js CLI's npm oxigraph 0.5.9 is built for
   wasm32; native-query links sparopt 0.3.6 and spareval 0.2.6 as published (spareval with only the correctness fix of
   item 3) and answers in the native tables' order.
   SPARQL leaves that order open, and the owner decided (2026-12-13) that it may change: native-query no longer
   replays the WebAssembly build's tables. The rows are the same: the harness compares every unordered answer (the
   sweep of about 900 generated queries with no ORDER BY over five corpus projects, tests/goldens/sweep, and the CLI
   cases marked `"order": "unordered"`) by its canonical form, the same header and the same multiset of rows
   (`canonical` in src/harness.rs, scripts/canonical.mjs). The 404 goldens whose order changed (401 sweep answers and
   the three `pass-group-unordered` outputs) were re-derived from the native build, each checked to hold the same
   rows as Node's in another order, and a large sweep answer is kept as the SHA-256 of its canonical form.
   bench/cli/diff.mjs compares its unordered query cases (`unordered: <format>`) the same way. Removed never: the Node.js
   baseline is frozen.
2. **Where deep nesting traps.** WebAssembly's 1 MiB stack traps (`LOCAL_QUERY_ENGINE_UNAVAILABLE: memory access out
of bounds`) at a nesting depth that depends on the query's shape: 626 nested groups, 625 nested OPTIONALs, 1,549
   nested parentheses, 1,916 terms of `1+1+…` (measured with runLocalQueries). The native worker runs the engine on a
   64 MiB stack in a child process (in a release build it first traps at 20,455 nested groups and 29,323 nested parentheses), reports a stack overflow as the same trap with the same message, and goes on with
   the rest of the batch exactly as the Node.js worker does (including the `the query engine stopped without an
answer` result for the query after the trap). Its limits are deeper, so a query nested between the two limits is
   answered natively and refused by the Node.js CLI. Both trap on clearly deep queries (the corpus uses depth 200,000)
   and both answer moderate ones (depth 100).
3. **Deliberate fix: `+` with a duration and a dateTime (an upstream bug; owner decision 2026-12-13).** Per XPath
   Functions 3.1 (op:add-dayTimeDuration-to-dateTime, which SPARQL takes through SEP-0002),
   `"2023-03-10T12:30:00Z"^^xsd:dateTime + "P1DT2H"^^xsd:dayTimeDuration` is `"2023-03-11T14:30:00Z"^^xsd:dateTime`
   (the time zone is kept), and every such sum is bound. Oxigraph 0.5.9 leaves some of them unbound, and which ones
   depends on the platform. sparopt's optimizer orders the two operands of every `+` by a hash of the expressions
   (`order_pair` in sparopt 0.3.6 algebra.rs), treating `+` as commutative, and spareval has no case for
   `dayTimeDuration + dateTime`, so a swapped sum is an error and the variable is unbound. The hash covers `usize`
   length prefixes and enum discriminants, 4 bytes on wasm32 and 8 natively, so the npm WebAssembly build and a native
   build swap different sums. The Node.js CLI keeps the bug: for example it leaves
   `"2024-02-29T12:30:00+05:30"^^xsd:dateTime + "P1DT2H"` and `xsd:dateTime("2024-02-29T12:30:00Z") + "PT1S"` unbound.
   native-query no longer matches it. It carries one correctness fix in spareval (native-query/patches, README.md
   there): a duration first and a dateTime, date or time second is evaluated as the written-order sum, so every such
   sum is bound with the value XPath defines, whatever sparopt does with the operands. The corpus case
   `datetime-arithmetic` holds a golden derived from the specification (`"golden": "spec"` in tests/corpus/corpus.json;
   the expected values are in tests/corpus/queries/datetime-arithmetic.rq), which scripts/capture.mjs does not
   overwrite. bench/cli/divergences.md lists the CLI case. The fix is to be proposed upstream; the copy goes once a
   released spareval has it.
4. **Limits.** WebAssembly's 4 GiB memory ceiling does not apply natively: a dataset or query that exhausts it in the
   Node.js CLI (a trap, `unavailable`) may be answered natively.
5. **`NOW()`.** Both compute it from the clock's whole milliseconds through a double (`…T12:00:12.18199999525421056Z`),
   so the form matches; the value is the time of the run, as before.
