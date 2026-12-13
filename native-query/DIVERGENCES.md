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
3. **Not a divergence any more: `+` with a dateTime and a dayTimeDuration (an upstream bug both CLIs share).**
   Per XPath Functions 3.1 (op:add-dayTimeDuration-to-dateTime, which SPARQL takes through SEP-0002),
   `"2023-03-10T12:30:00Z"^^xsd:dateTime + "P1DT2H"^^xsd:dayTimeDuration` is `"2023-03-11T14:30:00Z"^^xsd:dateTime`
   (the time zone is kept), and every such sum is bound. Oxigraph 0.5.9 leaves some of them unbound, and which ones
   depends on the platform. sparopt's optimizer orders the two operands of every `+` by a SipHash of the expressions
   (`order_pair` in sparopt 0.3.6 algebra.rs), treating `+` as commutative, and spareval has no case for
   `dayTimeDuration + dateTime`, so a swapped sum is an error and the variable is unbound. The hash covers `usize`
   length prefixes and enum discriminants, which are 4 bytes on wasm32 and 8 natively, so the npm WebAssembly build
   and a native build swap different sums. Before the fix, `"2023-03-10T12:30:00Z"^^xsd:dateTime + "PT1S"` was
   bound in Node and unbound natively, and the `+05:30` + `P1DT2H` sum was the reverse. Neither build is spec-correct.
   native-query keeps the parity bar: it vendors sparopt (native-query/vendor/sparopt) with the hash writing `usize`
   and `isize` as wasm32 does. Over 20 sums (5 dateTimes with Z, +05:30 or no time zone, times PT1S, P1DT2H, PT2H and
   P1D), native and Node now agree, including the 9 that both leave unbound (for example `…Z + P1DT2H`). The corpus
   case `datetime-arithmetic` checks it. A spec-correct answer would need an upstream fix (keep the written operand
   order of `+`, or add the commuted cases to spareval) in both builds.
4. **Limits.** WebAssembly's 4 GiB memory ceiling does not apply natively: a dataset or query that exhausts it in the
   Node.js CLI (a trap, `unavailable`) may be answered natively.
5. **`NOW()`.** Both compute it from the clock's whole milliseconds through a double (`…T12:00:12.18199999525421056Z`),
   so the form matches; the value is the time of the run, as before.
