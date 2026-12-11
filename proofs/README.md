# Erden proofs

Lean 4 proofs that reusing stored check results after an edit gives the same report as a full recompute.

- **Toolchain.** Lean 4.36.0 (`lean-toolchain`), the elan `stable` release on 2026-12-11.
- **Dependencies.** None. The proofs use only the Lean core library, with no Mathlib.
- **Build.** `lake build` in this directory. There is no `sorry` and no added axiom; each theorem depends at most on `propext` and `Quot.sound`, which `scripts/axioms.lean` prints.
- **Check.** `bash proofs/scripts/check.sh` builds the proofs and fails when a theorem rests on `sorry` or on any other axiom. The `proofs` workflow (`.github/workflows/proofs.yml`) runs it on every pull request.

## The model

- **Graph.** A set of facts, `Graph α := α → Prop`. The fact type `α` is a parameter, so a fact can be a triple or a quad. No finiteness is assumed, so the theorems hold for finite graphs in particular.
- **Evaluator.** A tree, `Eval Pat Ans Res`: `ret r` returns a result, and `ask p k` looks up pattern `p` and continues with `k` on the answer. Nothing is assumed about what the evaluator computes.
- **Run and read set.** `Eval.run look e` is the result against a lookup oracle `look : Pat → Ans`. `Eval.reads look e` is the list of patterns that run looks up.
- **Patterns.** Any type `Pat` with a relation `m p t`, "fact `t` matches pattern `p`". The answer to a lookup, `answer m G p`, is the set of facts of `G` that match `p`.
- **Edit.** `edit G D A` is `(G \ D) ∪ A`.
- **Rules.** `Rules α := List α → α → Prop` relates the premises and the conclusion of each ground rule instance. `Closure R G` is the set of facts with a finite derivation from `G`. `Inferred R G` is the set of conclusions of rules whose premises are in the closure.

## Theorems

### T1, read stability (`ErdenProofs/Eval.lean`)

| Lean name                   | Statement                                                                                                                    |
| --------------------------- | ---------------------------------------------------------------------------------------------------------------------------- |
| `Erden.Eval.read_stability` | If every lookup a run makes on `g` gets the same answer on `g'`, both runs return the same result and make the same lookups. |

### T2, incremental reuse (`ErdenProofs/Reuse.lean`)

| Lean name                           | Statement                                                                                                                                                                                                                                                                   |
| ----------------------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `Erden.incremental_reuse`           | Let `G' = (G \ D) ∪ A`. If no changed fact matches any pattern the stored run read, the stored result holds on `G'`, and the run on `G'` has the same read set, so the stored read set stays valid for the next edit.                                                       |
| `Erden.incremental_reuse_chain`     | The same over any sequence of edits, checked against the read set stored once on the original graph.                                                                                                                                                                        |
| `Erden.incrementalReport_eq_report` | Subset checking is sound. Given one evaluator per key (for example per (shape, focus) pair), if every key not marked affected has a stored run that reads nothing the edit changed, then recomputing only the affected keys gives the same report as recomputing every key. |

### T3, subgraph evaluation (`ErdenProofs/Reuse.lean`)

| Lean name                       | Statement                                                                                                                                                                                          |
| ------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `Erden.subgraph_eval`           | If every pattern a run reads on `H` has the same matches in `H` as in `G`, the result on `H` equals the result on `G`.                                                                             |
| `Erden.subgraph_eval_of_covers` | If `H ⊆ G`, and `H` holds every fact of `G` that matches a pattern the run on `H` reads, the result on `H` equals the result on `G`.                                                               |
| `Erden.subgraph_eval_of_trace`  | If `H ⊆ G`, and `H` holds every fact of `G` that matches a pattern the run on `G` reads, the result on `H` equals the result on `G`. This is the case of a focus subgraph cut from a stored trace. |

### T5, closure maintenance (`ErdenProofs/Closure.lean`)

| Lean name                                                                | Statement                                                                                                                                                                                                                                                                      |
| ------------------------------------------------------------------------ | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| `Erden.closure_extensive`, `Erden.closure_closed`, `Erden.closure_least` | The closure contains the graph, is closed under the rules, and is below every closed set that contains the graph.                                                                                                                                                              |
| `Erden.closure_unique`                                                   | The least fixpoint is unique: any set that contains `G`, is closed under the rules, and is below every other such set equals `Closure R G`.                                                                                                                                    |
| `Erden.closure_mono`                                                     | The closure is monotone: a larger graph has a larger closure.                                                                                                                                                                                                                  |
| `Erden.closure_idem`                                                     | Closing twice is closing once.                                                                                                                                                                                                                                                 |
| `Erden.closure_insert`                                                   | Insert-only maintenance: the closure of `G ∪ A` equals the closure of `Closure R G ∪ A`, so saturation can continue from the stored closure.                                                                                                                                   |
| `Erden.closure_iff`                                                      | The closure is the graph together with its inferred facts.                                                                                                                                                                                                                     |
| `Erden.inferred_eq_of_agree`                                             | If two graphs agree on every fact that matches a rule body pattern, they have the same inferred facts.                                                                                                                                                                         |
| `Erden.inferred_edit_eq`                                                 | Let `G' = (G \ D) ∪ A`. If no changed fact matches a rule body pattern, the inferred facts are unchanged: the inferred delta is empty.                                                                                                                                         |
| `Erden.closure_edit_iff`                                                 | Under the same condition, the closure of `G'` is `G'` together with the stored inferred facts of `G`.                                                                                                                                                                          |
| `Erden.V1.body_matches`                                                  | For the gate's V1 rules (`V1.Rule`: subclass-type, subclass-transitive, object-property domain, data-property domain, object-property range), every rule premise has predicate `rdf:type` or `rdfs:subClassOf`, or a property with a domain or range axiom (`V1.MatchesBody`). |
| `Erden.V1.inferred_edit_eq`, `Erden.V1.closure_edit_iff`                 | The two maintenance theorems above for the V1 rules, with the condition checked by predicate alone.                                                                                                                                                                            |

"The closure is unchanged" is stated as "the inferred facts are unchanged". The closure itself always contains the asserted graph, so it changes by exactly the asserted edit.

### T2 and T5 together (`ErdenProofs/Gate.lean`)

SHACL validates the closure of the asserted graph.

| Lean name                                   | Statement                                                                                                                                                                                          |
| ------------------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `Erden.reuse_over_closure`                  | If no changed fact matches a rule body pattern, and no changed fact matches a pattern the stored run read over `Closure R G`, the stored result holds over `Closure R G'`, with the same read set. |
| `Erden.incrementalReport_closure_eq_report` | Under those conditions for every key not marked affected, recomputing only the affected keys over `Closure R G'` gives the same report as recomputing every key.                                   |

## What the theorems do not cover

- **Premises about the real evaluator.** The theorems apply to an evaluator that is deterministic and reads the graph only through recorded lookups whose answers are sets. A real engine breaks this with clock or random builtins, deadlines, reads outside the graph, and code that depends on the order of the rows in an answer. A trace must record such a run as "read everything". The purrdf-shapes fork branch <https://github.com/cbnsndwch/purrdf/tree/read-trace-3.0.1> records them that way (`crates/shapes/src/read_trace.rs`, tested in `crates/shapes/tests/read_trace.rs`).
- **Other kinds of lookup.** A lookup that is not a triple pattern, such as "is this term in the dictionary", fits the model as a pattern that matches every fact that mentions the term.
- **That the recorded trace is complete.** The proofs take the read set of the model evaluator. That an implementation's recorded trace contains every read it makes is a property of the implementation, and is tested there, not proven here.
- **Domain and range axioms.** They are parameters of the V1 rule set. An edit to one changes the rules, and no theorem here covers it; recompute the closure in full.
- **Deletes and inserts that match a rule body.** `closure_insert` covers inserts. No theorem here covers a delete that matches a rule body (delete-and-rederive is not modeled).
- **The Rust code.** `V1.Rule` is a hand-written model of `derive` in `native-gate/src/closure.rs`. No tool checks the model against the code.
- **T4, the static footprint from shapes alone.** Not attempted.
