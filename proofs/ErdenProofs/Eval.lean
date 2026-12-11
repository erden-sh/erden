/-!
# T1: read stability

An evaluator is a tree: it either returns a result, or looks up a pattern and continues on the
answer. Nothing is assumed about what it computes. The graph is an oracle from patterns to
answers, so the evaluator's only access to the graph is the lookups it makes.
-/

namespace Erden

universe u v w

/-- A deterministic evaluator whose only access to the graph is pattern lookups. -/
inductive Eval (Pat : Type u) (Ans : Type v) (Res : Type w) where
  /-- Return a result. -/
  | ret : Res → Eval Pat Ans Res
  /-- Look up a pattern and continue on the answer. -/
  | ask : Pat → (Ans → Eval Pat Ans Res) → Eval Pat Ans Res

namespace Eval

variable {Pat : Type u} {Ans : Type v} {Res : Type w}

/-- The result of running an evaluator against a lookup oracle. -/
def run (look : Pat → Ans) : Eval Pat Ans Res → Res
  | ret r => r
  | ask p k => run look (k (look p))

/-- The patterns a run looks up, in order: its read set. -/
def reads (look : Pat → Ans) : Eval Pat Ans Res → List Pat
  | ret _ => []
  | ask p k => p :: reads look (k (look p))

/-- **T1, read stability.** If every lookup the run makes on `g` gets the same answer on `g'`,
both runs return the same result, and they make the same lookups. -/
theorem read_stability (e : Eval Pat Ans Res) (g g' : Pat → Ans)
    (h : ∀ p ∈ reads g e, g p = g' p) :
    run g e = run g' e ∧ reads g e = reads g' e := by
  induction e with
  | ret r => exact ⟨rfl, rfl⟩
  | ask p k ih =>
    have hp : g p = g' p := h p (by simp [reads])
    have hk := ih (g p) (fun q hq => h q (by simp [reads, hq]))
    simp only [run, reads]
    rw [← hp]
    exact ⟨hk.1, by rw [hk.2]⟩

/-- The result half of `read_stability`. -/
theorem run_eq_of_reads_agree (e : Eval Pat Ans Res) (g g' : Pat → Ans)
    (h : ∀ p ∈ reads g e, g p = g' p) : run g e = run g' e :=
  (read_stability e g g' h).1

/-- The read-set half of `read_stability`. -/
theorem reads_eq_of_reads_agree (e : Eval Pat Ans Res) (g g' : Pat → Ans)
    (h : ∀ p ∈ reads g e, g p = g' p) : reads g e = reads g' e :=
  (read_stability e g g' h).2

end Eval

end Erden
