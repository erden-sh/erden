# Deliberate divergences of the Rust CLI from the Node.js CLI

The parity bar of the Rust rewrite is byte-identical behavior (standard output, standard error, exit code, files
written) as `bench/cli/diff.mjs` checks it. This file lists where the Rust code cannot or does not meet that bar, with
the reason and how the difference is bounded. Each section names its area.

## query-engine (native-query/)

The local SPARQL engine is the Rust `oxigraph` 0.5.9 crate, the same source the Node.js CLI's npm `oxigraph@0.5.9`
WebAssembly build is compiled from, with the same features (RDF 1.2, the GeoSPARQL functions), the same blank-node
entropy (Erden's seeded xorshift stream behind getrandom), the same `NOW()` clock precision, and the worker's timeout
and trap semantics. native-query/tests/corpus runs its corpus against goldens captured from the Node.js CLI
(native-query/scripts/capture.mjs). What still differs:

1. **Solution order of unordered queries.** Oxigraph's GROUP BY and some joins collect solutions in hash tables
   (FxHasher, hashbrown), whose iteration order depends on the target's pointer width. The WebAssembly build (wasm32)
   and the native build (64-bit) give the same multiset of solutions in different orders when the query has no
   ORDER BY, and order rows that tie under its ORDER BY differently. Pinning the transitive crates to the versions in
   the WebAssembly build does not change this. A query whose ORDER BY is total, ASK, CONSTRUCT, and plain
   BGP/OPTIONAL/UNION/DISTINCT/LIMIT queries were byte-identical in every corpus case. The harness compares the
   cases marked `unordered` as multisets and reports them as such (in the corpus: `GROUP BY` without `ORDER BY`).
   The competency-question judge already compares answers as sets unless the query orders them. Lasting byte
   equality would need both CLIs on one engine build.
2. **Where deep nesting traps.** WebAssembly's 1 MiB stack traps (`LOCAL_QUERY_ENGINE_UNAVAILABLE: memory access out
of bounds`) at a nesting depth that depends on the query's shape: 626 nested groups, 625 nested OPTIONALs, 1,549
   nested parentheses, 1,916 terms of `1+1+…` (measured with runLocalQueries). The native worker runs the engine on a
   64 MiB stack in a child process (in a release build it first traps at 20,455 nested groups and 29,323 nested parentheses), reports a stack overflow as the same trap with the same message, and goes on with
   the rest of the batch exactly as the Node.js worker does (including the `the query engine stopped without an
answer` result for the query after the trap). Its limits are deeper, so a query nested between the two limits is
   answered natively and refused by the Node.js CLI. Both trap on clearly deep queries (the corpus uses depth 200,000)
   and both answer moderate ones (depth 100).
3. **dateTime + dayTimeDuration with a time zone.** The two builds of the same Oxigraph disagree on adding a
   `xsd:dayTimeDuration` to an `xsd:dateTime` that has a time zone, when the dateTime is a query constant:
   `"2023-03-10T12:30:00Z"^^xsd:dateTime + "PT1S"^^xsd:dayTimeDuration` is `2023-03-10T12:30:01Z` in WebAssembly and
   unbound natively, while `"2024-02-29T12:30:00+05:30"^^xsd:dateTime + "P1DT2H"^^xsd:dayTimeDuration` is unbound in
   WebAssembly and `2024-03-01T14:30:00+05:30` natively. Both answer the same for a dateTime without a time zone, and
   both leave `xsd:dateTime("…Z") + xsd:dayTimeDuration("PT1S")` unbound. oxsdatatypes computes these sums correctly on
   its own, so the difference is in the evaluator; its cause was not found. The corpus keeps the case
   (`datetime-arithmetic`) and the harness reports it as a known divergence.
4. **Limits.** WebAssembly's 4 GiB memory ceiling does not apply natively: a dataset or query that exhausts it in the
   Node.js CLI (a trap, `unavailable`) may be answered natively.
5. **`NOW()`.** Both compute it from the clock's whole milliseconds through a double (`…T12:00:12.18199999525421056Z`),
   so the form matches; the value is the time of the run, as before.
