import ErdenProofs

/-! Prints the axioms each headline theorem depends on. Run with `lake env lean scripts/axioms.lean`.
A proof that used `sorry` would list `sorryAx` here. -/

#print axioms Erden.Eval.read_stability
#print axioms Erden.incremental_reuse
#print axioms Erden.incremental_reuse_chain
#print axioms Erden.incrementalReport_eq_report
#print axioms Erden.subgraph_eval
#print axioms Erden.subgraph_eval_of_covers
#print axioms Erden.subgraph_eval_of_trace
#print axioms Erden.closure_unique
#print axioms Erden.closure_mono
#print axioms Erden.closure_idem
#print axioms Erden.closure_insert
#print axioms Erden.inferred_eq_of_agree
#print axioms Erden.inferred_edit_eq
#print axioms Erden.closure_edit_iff
#print axioms Erden.V1.body_matches
#print axioms Erden.V1.inferred_edit_eq
#print axioms Erden.V1.closure_edit_iff
#print axioms Erden.reuse_over_closure
#print axioms Erden.incrementalReport_closure_eq_report
