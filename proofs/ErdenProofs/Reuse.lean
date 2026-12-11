import ErdenProofs.Eval

/-!
# T2 and T3: incremental reuse and subgraph evaluation

A graph is a set of facts (triples or quads; the fact type is a parameter). A pattern language is
any type `Pat` with a relation `m p t`, "fact `t` matches pattern `p`". The answer to a lookup is
the *set* of facts of the graph that match the pattern.
-/

namespace Erden

universe u v w x

/-- A graph: a set of facts. No finiteness is needed for these theorems. -/
abbrev Graph (α : Type u) := α → Prop

variable {α : Type u} {Pat : Type v} {Res : Type w}

/-- The answer to a pattern lookup: the facts of `G` that match `p`. -/
def answer (m : Pat → α → Prop) (G : Graph α) (p : Pat) : Graph α :=
  fun t => G t ∧ m p t

/-- The edited graph `(G \ D) ∪ A`. -/
def edit (G D A : Graph α) : Graph α :=
  fun t => (G t ∧ ¬ D t) ∨ A t

/-- Two graphs that agree on every fact matching `p` give `p` the same answer. -/
theorem answer_eq_of_agree (m : Pat → α → Prop) (G G' : Graph α) (p : Pat)
    (h : ∀ t, m p t → (G t ↔ G' t)) : answer m G p = answer m G' p := by
  funext t
  apply propext
  constructor
  · intro ⟨hg, hm⟩
    exact ⟨(h t hm).1 hg, hm⟩
  · intro ⟨hg, hm⟩
    exact ⟨(h t hm).2 hg, hm⟩

/-- An edit none of whose changed facts match `p` leaves the answer to `p` unchanged. -/
theorem answer_edit_eq (m : Pat → α → Prop) (G D A : Graph α) (p : Pat)
    (h : ∀ t, D t ∨ A t → ¬ m p t) : answer m G p = answer m (edit G D A) p := by
  apply answer_eq_of_agree
  intro t hm
  have hd : ¬ D t := fun hd => h t (Or.inl hd) hm
  have ha : ¬ A t := fun ha => h t (Or.inr ha) hm
  constructor
  · intro hg
    exact Or.inl ⟨hg, hd⟩
  · intro he
    cases he with
    | inl hgd => exact hgd.1
    | inr h' => exact absurd h' ha

/-- The stored run on `G` is unaffected by the edit `(D, A)`: no changed fact matches a pattern
the run read. -/
def Unaffected (m : Pat → α → Prop) (G D A : Graph α) (e : Eval Pat (Graph α) Res) : Prop :=
  ∀ p ∈ Eval.reads (answer m G) e, ∀ t, D t ∨ A t → ¬ m p t

/-- **T2, incremental reuse.** Let `G' = (G \ D) ∪ A`. If no changed fact matches any pattern
the stored run read, the stored result holds on `G'`, and the run on `G'` reads the same patterns,
so the stored read set stays valid for the next edit. -/
theorem incremental_reuse (m : Pat → α → Prop) (G D A : Graph α)
    (e : Eval Pat (Graph α) Res) (h : Unaffected m G D A e) :
    Eval.run (answer m (edit G D A)) e = Eval.run (answer m G) e ∧
      Eval.reads (answer m (edit G D A)) e = Eval.reads (answer m G) e := by
  have hs := Eval.read_stability e (answer m G) (answer m (edit G D A))
    (fun p hp => answer_edit_eq m G D A p (h p hp))
  exact ⟨hs.1.symm, hs.2.symm⟩

/-- Apply a sequence of edits `(D, A)` in order. -/
def applyEdits (G : Graph α) : List (Graph α × Graph α) → Graph α
  | [] => G
  | (D, A) :: rest => applyEdits (edit G D A) rest

/-- **T2 over many edits.** If no changed fact of any edit in a sequence matches a pattern in the
read set stored once on the original graph, the stored result and read set hold after all of
them. The read set never has to be recomputed in between. -/
theorem incremental_reuse_chain (m : Pat → α → Prop) (e : Eval Pat (Graph α) Res)
    (edits : List (Graph α × Graph α)) (G : Graph α)
    (h : ∀ p ∈ Eval.reads (answer m G) e, ∀ da ∈ edits, ∀ t, da.1 t ∨ da.2 t → ¬ m p t) :
    Eval.run (answer m (applyEdits G edits)) e = Eval.run (answer m G) e ∧
      Eval.reads (answer m (applyEdits G edits)) e = Eval.reads (answer m G) e := by
  induction edits generalizing G with
  | nil => exact ⟨rfl, rfl⟩
  | cons da rest ih =>
    obtain ⟨D, A⟩ := da
    have h1 := incremental_reuse m G D A e
      (fun p hp t ht => h p hp (D, A) (by simp) t ht)
    have h2 := ih (edit G D A) (fun p hp da hda t ht =>
      h p (h1.2 ▸ hp) da (by simp [hda]) t ht)
    simp only [applyEdits]
    exact ⟨h2.1.trans h1.1, h2.2.trans h1.2⟩

/-- **T3, subgraph evaluation.** If every pattern the run reads on `H` has the same matches in
`H` as in `G`, the result on `H` equals the result on `G`. (Stated for any two graphs; `H ⊆ G` is
the case of interest and is used by the two corollaries below.) -/
theorem subgraph_eval (m : Pat → α → Prop) (H G : Graph α) (e : Eval Pat (Graph α) Res)
    (h : ∀ p ∈ Eval.reads (answer m H) e, answer m H p = answer m G p) :
    Eval.run (answer m H) e = Eval.run (answer m G) e ∧
      Eval.reads (answer m H) e = Eval.reads (answer m G) e :=
  Eval.read_stability e (answer m H) (answer m G) h

/-- **T3, checked on the subgraph.** `H ⊆ G`, and `H` holds every fact of `G` that matches a
pattern the run on `H` reads. Then the result on `H` equals the result on `G`. -/
theorem subgraph_eval_of_covers (m : Pat → α → Prop) (H G : Graph α)
    (e : Eval Pat (Graph α) Res) (hsub : ∀ t, H t → G t)
    (h : ∀ p ∈ Eval.reads (answer m H) e, ∀ t, G t → m p t → H t) :
    Eval.run (answer m H) e = Eval.run (answer m G) e :=
  (subgraph_eval m H G e (fun p hp =>
    answer_eq_of_agree m H G p (fun t hm => ⟨hsub t, fun hg => h p hp t hg hm⟩))).1

/-- **T3, checked on the full graph.** `H ⊆ G`, and `H` holds every fact of `G` that matches a
pattern the run on `G` reads (a focus subgraph cut from a stored trace). Then the result on `H`
equals the result on `G`. -/
theorem subgraph_eval_of_trace (m : Pat → α → Prop) (H G : Graph α)
    (e : Eval Pat (Graph α) Res) (hsub : ∀ t, H t → G t)
    (h : ∀ p ∈ Eval.reads (answer m G) e, ∀ t, G t → m p t → H t) :
    Eval.run (answer m H) e = Eval.run (answer m G) e :=
  (Eval.read_stability e (answer m G) (answer m H) (fun p hp =>
    answer_eq_of_agree m G H p (fun t hm => ⟨fun hg => h p hp t hg hm, hsub t⟩))).1.symm

section Report

variable {Key : Type x}

/-- A full report: one result per key, for example per (shape, focus) pair. -/
def report (m : Pat → α → Prop) (ev : Key → Eval Pat (Graph α) Res) (G : Graph α) : Key → Res :=
  fun k => Eval.run (answer m G) (ev k)

/-- An incremental report: recompute the keys marked affected, keep the stored result of every
other key. -/
def incrementalReport (m : Pat → α → Prop) (ev : Key → Eval Pat (Graph α) Res)
    (stored : Key → Res) (affected : Key → Bool) (G' : Graph α) : Key → Res :=
  fun k => if affected k then Eval.run (answer m G') (ev k) else stored k

/-- **Subset checking is sound.** If every key not marked affected has a stored run that reads
nothing the edit changed, the incremental report equals a full recompute on the edited graph.
Marking too many keys affected costs time and never changes the report. -/
theorem incrementalReport_eq_report (m : Pat → α → Prop) (ev : Key → Eval Pat (Graph α) Res)
    (G D A : Graph α) (affected : Key → Bool)
    (h : ∀ k, affected k = false → Unaffected m G D A (ev k)) :
    incrementalReport m ev (report m ev G) affected (edit G D A) = report m ev (edit G D A) := by
  funext k
  unfold incrementalReport report
  cases hk : affected k with
  | true => simp
  | false => simpa using (incremental_reuse m G D A (ev k) (h k hk)).1.symm

end Report

end Erden
