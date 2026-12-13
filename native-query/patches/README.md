# Patched crates: correctness fixes, not compatibility

`spareval/` is the published spareval 0.2.6 (the Oxigraph project's SPARQL evaluator, MIT OR Apache-2.0, by Tpt and the
Oxigraph contributors) with **one correctness fix**, marked "Erden" in `spareval/src/expression.rs`. It does not copy
the behavior of the Node.js CLI's WebAssembly build: it makes the native engine answer as the specification says, where
both builds were wrong. native-query/Cargo.toml and native-cli/Cargo.toml apply it with `[patch.crates-io]`.
PROVENANCE.json records where the copy came from; LICENSE-APACHE and LICENSE-MIT are the Oxigraph repository's texts,
which the crate's README.md links to.

## The fix: `duration + dateTime` is the same sum as `dateTime + duration`

- **Bug:** sparopt 0.3.6 treats `+` as commutative and may swap its two operands (`order_pair` in algebra.rs orders
  them by a hash of the expressions). spareval 0.2.6 evaluates `dateTime + dayTimeDuration` (XPath Functions 3.1
  op:add-dayTimeDuration-to-dateTime, which SPARQL takes through SEP-0002) but has no case for the swapped
  `dayTimeDuration + dateTime`, so a swapped sum is an error and its variable is unbound. Which sums are swapped depends
  on the hash, so on the platform: the npm WebAssembly build and a native build leave different sums unbound.
- **Fix:** in `Expression::Add`, a duration (`xsd:duration`, `xsd:yearMonthDuration`, `xsd:dayTimeDuration`) first and
  an `xsd:dateTime`, `xsd:date` or `xsd:time` second are evaluated in the written order XPath defines. Sums XPath does
  not define (for example a yearMonthDuration and a time) stay unbound. Subtraction is unchanged: it does not commute,
  and sparopt does not swap it.
- **Evidence:** the corpus case `datetime-arithmetic` (tests/corpus/queries/datetime-arithmetic.rq), whose golden is
  derived from the specification, not captured from the Node.js CLI.
- **Decision:** the owner's, 2026-12-13 (native-query/DIVERGENCES.md 3; bench/cli/divergences.md lists the CLI case).
- **Upstream status:** not filed yet. The issue and pull request text are prepared; once the fix is released in a
  spareval that oxigraph's pinned version uses, this copy and both `[patch.crates-io]` entries go.
