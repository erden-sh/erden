import ErdenProofs.Closure

/-!
# Reuse over the closure

SHACL validates the closure of the asserted graph, not the asserted graph. This file joins T2 and
T5: a stored result computed over the closure of `G` holds over the closure of the edited graph
when the edit touches neither a rule body nor a pattern the stored run read.
-/

namespace Erden

universe u v w x

variable {α : Type u} {Pat : Type v} {Res : Type w}

/-- **Reuse over the closure.** The evaluator reads the closure of the asserted graph. Let
`G' = (G \ D) ∪ A`. If no changed fact matches a rule body pattern, and no changed fact matches a
pattern the stored run read, the stored result holds over the closure of `G'`, with the same read
set. -/
theorem reuse_over_closure (R : Rules α) (B : Graph α) (hB : ∀ t, Body R t → B t)
    (m : Pat → α → Prop) (G D A : Graph α) (e : Eval Pat (Graph α) Res)
    (hbody : ∀ t, D t ∨ A t → ¬ B t)
    (hread : ∀ p ∈ Eval.reads (answer m (Closure R G)) e, ∀ t, D t ∨ A t → ¬ m p t) :
    Eval.run (answer m (Closure R (edit G D A))) e = Eval.run (answer m (Closure R G)) e ∧
      Eval.reads (answer m (Closure R (edit G D A))) e =
        Eval.reads (answer m (Closure R G)) e := by
  have hs := Eval.read_stability e (answer m (Closure R G)) (answer m (Closure R (edit G D A)))
    (fun p hp => by
      apply answer_eq_of_agree
      intro t hm
      have hd : ¬ D t := fun hd => hread p hp t (Or.inl hd) hm
      have ha : ¬ A t := fun ha => hread p hp t (Or.inr ha) hm
      rw [closure_edit_iff R B hB G D A hbody t, closure_iff R G t]
      constructor
      · intro h
        cases h with
        | inl hg => exact Or.inl (Or.inl ⟨hg, hd⟩)
        | inr hi => exact Or.inr hi
      · intro h
        cases h with
        | inl he =>
          cases he with
          | inl hgd => exact Or.inl hgd.1
          | inr h' => exact absurd h' ha
        | inr hi => exact Or.inr hi)
  exact ⟨hs.1.symm, hs.2.symm⟩

variable {Key : Type x}

/-- **Subset checking over the closure is sound.** If the edit touches no rule body, and every
key not marked affected has a stored run (over the closure of `G`) that reads nothing the edit
changed, then recomputing only the affected keys over the closure of the edited graph gives the
same report as recomputing every key. -/
theorem incrementalReport_closure_eq_report (R : Rules α) (B : Graph α)
    (hB : ∀ t, Body R t → B t) (m : Pat → α → Prop) (ev : Key → Eval Pat (Graph α) Res)
    (G D A : Graph α) (affected : Key → Bool) (hbody : ∀ t, D t ∨ A t → ¬ B t)
    (h : ∀ k, affected k = false →
      ∀ p ∈ Eval.reads (answer m (Closure R G)) (ev k), ∀ t, D t ∨ A t → ¬ m p t) :
    incrementalReport m ev (report m ev (Closure R G)) affected (Closure R (edit G D A)) =
      report m ev (Closure R (edit G D A)) := by
  funext k
  unfold incrementalReport report
  cases hk : affected k with
  | true => simp
  | false => simpa using (reuse_over_closure R B hB m G D A (ev k) hbody (h k hk)).1.symm

end Erden
