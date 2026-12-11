import ErdenProofs.Reuse

/-!
# T5: closure maintenance

Datalog over a set of facts. A rule set is given by its ground instances: `R ps c` says "from the
premises `ps`, conclude `c`". The closure of a graph is the least set that contains the graph and
is closed under the rules.

The graph is a set of facts with no finiteness assumption, so every theorem holds in particular
for finite graphs.
-/

namespace Erden

universe u

variable {α : Type u}

/-- A rule set, as the relation between the premises and the conclusion of each ground
instance. -/
abbrev Rules (α : Type u) := List α → α → Prop

/-- The closure of `G` under `R`: every fact with a finite derivation from `G`. -/
inductive Closure (R : Rules α) (G : Graph α) : α → Prop where
  /-- A fact of the graph. -/
  | base {t : α} : G t → Closure R G t
  /-- One rule application whose premises are all derived. -/
  | step {ps : List α} {c : α} : R ps c → (∀ p ∈ ps, Closure R G p) → Closure R G c

/-- `S` is closed under `R`: a rule whose premises are in `S` has its conclusion in `S`. -/
def Closed (R : Rules α) (S : Graph α) : Prop :=
  ∀ ps c, R ps c → (∀ p ∈ ps, S p) → S c

/-- The closure contains the graph. -/
theorem closure_extensive (R : Rules α) (G : Graph α) : ∀ t, G t → Closure R G t :=
  fun _ h => Closure.base h

/-- The closure is closed under the rules. -/
theorem closure_closed (R : Rules α) (G : Graph α) : Closed R (Closure R G) :=
  fun _ _ hr hps => Closure.step hr hps

/-- The closure is below every closed set that contains the graph. -/
theorem closure_least (R : Rules α) (G S : Graph α) (hG : ∀ t, G t → S t) (hS : Closed R S) :
    ∀ t, Closure R G t → S t := by
  intro t ht
  induction ht with
  | base h => exact hG _ h
  | step hr _ ih => exact hS _ _ hr ih

/-- **T5a, the least fixpoint is unique.** Any set that contains `G`, is closed under the rules
and is below every other such set is the closure of `G`. -/
theorem closure_unique (R : Rules α) (G S : Graph α) (hG : ∀ t, G t → S t) (hS : Closed R S)
    (hleast : ∀ S' : Graph α, (∀ t, G t → S' t) → Closed R S' → ∀ t, S t → S' t) :
    S = Closure R G := by
  funext t
  apply propext
  exact ⟨hleast (Closure R G) (closure_extensive R G) (closure_closed R G) t,
    closure_least R G S hG hS t⟩

/-- **T5b, the closure is monotone.** A larger graph has a larger closure. -/
theorem closure_mono (R : Rules α) (G G' : Graph α) (h : ∀ t, G t → G' t) :
    ∀ t, Closure R G t → Closure R G' t :=
  closure_least R G (Closure R G') (fun t ht => Closure.base (h t ht)) (closure_closed R G')

/-- Closing twice is closing once. -/
theorem closure_idem (R : Rules α) (G : Graph α) : Closure R (Closure R G) = Closure R G := by
  funext t
  apply propext
  exact ⟨closure_least R (Closure R G) (Closure R G) (fun _ h => h) (closure_closed R G) t,
    closure_extensive R (Closure R G) t⟩

/-- **T5c, insert-only maintenance.** The closure of `G ∪ A` can be computed by continuing the
saturation from the stored closure of `G` with `A` added, instead of starting again from `G`. -/
theorem closure_insert (R : Rules α) (G A : Graph α) :
    Closure R (fun t => G t ∨ A t) = Closure R (fun t => Closure R G t ∨ A t) := by
  funext t
  apply propext
  constructor
  · apply closure_mono
    intro t ht
    cases ht with
    | inl h => exact Or.inl (Closure.base h)
    | inr h => exact Or.inr h
  · apply closure_least
    · intro t ht
      cases ht with
      | inl h => exact closure_mono R G _ (fun _ h => Or.inl h) t h
      | inr h => exact Closure.base (Or.inr h)
    · exact closure_closed R _

/-- The inferred facts of `G`: the conclusions of rules whose premises are in the closure. This
is the part of the closure the gate stores next to the asserted graph. -/
def Inferred (R : Rules α) (G : Graph α) : Graph α :=
  fun c => ∃ ps, R ps c ∧ ∀ p ∈ ps, Closure R G p

/-- The closure is the graph together with its inferred facts. -/
theorem closure_iff (R : Rules α) (G : Graph α) (t : α) :
    Closure R G t ↔ G t ∨ Inferred R G t := by
  constructor
  · intro h
    cases h with
    | base h => exact Or.inl h
    | step hr hps => exact Or.inr ⟨_, hr, hps⟩
  · intro h
    cases h with
    | inl h => exact Closure.base h
    | inr h =>
      obtain ⟨ps, hr, hps⟩ := h
      exact Closure.step hr hps

/-- `t` occurs as a premise of some ground rule instance. -/
def Body (R : Rules α) : Graph α :=
  fun t => ∃ ps c, R ps c ∧ t ∈ ps

/-- A rule premise that is derivable from `G` is derivable from any graph that agrees with `G`
on the facts matching `B`, where `B` covers every rule premise. -/
theorem closure_transfer (R : Rules α) (B : Graph α) (hB : ∀ t, Body R t → B t)
    (G G' : Graph α) (h : ∀ t, B t → (G t ↔ G' t)) :
    ∀ t, Closure R G t → Body R t → Closure R G' t := by
  intro t ht
  induction ht with
  | base hg => exact fun hb => Closure.base ((h _ (hB _ hb)).1 hg)
  | step hr _ ih => exact fun _ => Closure.step hr (fun p hp => ih p hp ⟨_, _, hr, hp⟩)

/-- **T5d, a delta outside the rule bodies infers nothing new and retracts nothing.** `B` is any
over-approximation of "matches a rule body pattern". If `G` and `G'` agree on every fact matching
`B`, they have the same inferred facts. -/
theorem inferred_eq_of_agree (R : Rules α) (B : Graph α) (hB : ∀ t, Body R t → B t)
    (G G' : Graph α) (h : ∀ t, B t → (G t ↔ G' t)) : Inferred R G' = Inferred R G := by
  funext c
  apply propext
  constructor
  · intro ⟨ps, hr, hps⟩
    exact ⟨ps, hr, fun p hp =>
      closure_transfer R B hB G' G (fun t hb => (h t hb).symm) p (hps p hp) ⟨_, _, hr, hp⟩⟩
  · intro ⟨ps, hr, hps⟩
    exact ⟨ps, hr, fun p hp => closure_transfer R B hB G G' h p (hps p hp) ⟨_, _, hr, hp⟩⟩

/-- **T5, closure maintenance for a delta outside the rule bodies.** Let `G' = (G \ D) ∪ A`. If
no changed fact matches a rule body pattern, the inferred facts are unchanged: the inferred delta
is empty. -/
theorem inferred_edit_eq (R : Rules α) (B : Graph α) (hB : ∀ t, Body R t → B t)
    (G D A : Graph α) (h : ∀ t, D t ∨ A t → ¬ B t) :
    Inferred R (edit G D A) = Inferred R G := by
  apply inferred_eq_of_agree R B hB
  intro t hb
  have hd : ¬ D t := fun hd => h t (Or.inl hd) hb
  have ha : ¬ A t := fun ha => h t (Or.inr ha) hb
  constructor
  · intro hg
    exact Or.inl ⟨hg, hd⟩
  · intro he
    cases he with
    | inl hgd => exact hgd.1
    | inr h' => exact absurd h' ha

/-- **T5, as incremental maintenance.** Under the same condition, the closure of the edited graph
is the edited graph together with the stored inferred facts of `G`. No rule has to be run. -/
theorem closure_edit_iff (R : Rules α) (B : Graph α) (hB : ∀ t, Body R t → B t)
    (G D A : Graph α) (h : ∀ t, D t ∨ A t → ¬ B t) (t : α) :
    Closure R (edit G D A) t ↔ edit G D A t ∨ Inferred R G t := by
  rw [closure_iff, inferred_edit_eq R B hB G D A h]

/-! ## The V1 rules of the gate's closure -/

/-- A triple over terms `T`. -/
structure Triple (T : Type u) where
  /-- Subject. -/
  s : T
  /-- Predicate. -/
  p : T
  /-- Object. -/
  o : T

/-- The fixed parts of the V1 rule set: the two vocabulary terms, which terms are IRIs and which
are literals, and the domain and range axioms. The axioms are parameters of the rule set, so
editing a domain or range axiom changes the rules and is outside these theorems. -/
structure V1 (T : Type u) where
  /-- `rdf:type`. -/
  type : T
  /-- `rdfs:subClassOf`. -/
  sub : T
  /-- The term is an IRI. -/
  isIri : T → Prop
  /-- The term is a literal. -/
  isLiteral : T → Prop
  /-- `objDomain p D`: object property `p` has the named class `D` as a domain. -/
  objDomain : T → T → Prop
  /-- `dataDomain p D`: data property `p` has the named class `D` as a domain. -/
  dataDomain : T → T → Prop
  /-- `objRange p C`: object property `p` has range `C`. -/
  objRange : T → T → Prop

variable {T : Type u}

/-- The ground instances of the V1 rules (`derive` in `native-gate/src/closure.rs`). -/
inductive V1.Rule (V : V1 T) : Rules (Triple T) where
  /-- `subclass-type`: `x type C`, `C subClassOf D` give `x type D`, for an IRI `C`. -/
  | subclassType (x C D : T) : V.isIri C →
      V1.Rule V [⟨x, V.type, C⟩, ⟨C, V.sub, D⟩] ⟨x, V.type, D⟩
  /-- `subclass-transitive`: `A subClassOf B`, `B subClassOf C` give `A subClassOf C`, for an
  IRI `B`. -/
  | subclassTransitive (A B C : T) : V.isIri B →
      V1.Rule V [⟨A, V.sub, B⟩, ⟨B, V.sub, C⟩] ⟨A, V.sub, C⟩
  /-- `object-property-domain`: `x p y` with an IRI `y` gives `x type D`. -/
  | objectPropertyDomain (x p y D : T) : V.objDomain p D → V.isIri y →
      V1.Rule V [⟨x, p, y⟩] ⟨x, V.type, D⟩
  /-- `data-property-domain`: `x p y` with a literal `y` gives `x type D`. -/
  | dataPropertyDomain (x p y D : T) : V.dataDomain p D → V.isLiteral y →
      V1.Rule V [⟨x, p, y⟩] ⟨x, V.type, D⟩
  /-- `object-property-range`: `x p y` with an IRI `y` gives `y type C`. -/
  | objectPropertyRange (x p y C : T) : V.objRange p C → V.isIri y →
      V1.Rule V [⟨x, p, y⟩] ⟨y, V.type, C⟩

/-- A triple matches a V1 rule body pattern, decided by its predicate alone: `rdf:type`,
`rdfs:subClassOf`, or a property that has a domain or range axiom. -/
def V1.MatchesBody (V : V1 T) (t : Triple T) : Prop :=
  t.p = V.type ∨ t.p = V.sub ∨ (∃ D, V.objDomain t.p D) ∨ (∃ D, V.dataDomain t.p D) ∨
    (∃ C, V.objRange t.p C)

/-- Every premise of a V1 rule instance matches a body pattern. -/
theorem V1.body_matches (V : V1 T) : ∀ t, Body V.Rule t → V.MatchesBody t := by
  intro t ⟨ps, c, hr, hmem⟩
  cases hr with
  | subclassType x C D _ =>
    simp only [List.mem_cons, List.not_mem_nil, or_false] at hmem
    cases hmem with
    | inl h => subst h; exact Or.inl rfl
    | inr h => subst h; exact Or.inr (Or.inl rfl)
  | subclassTransitive A B C _ =>
    simp only [List.mem_cons, List.not_mem_nil, or_false] at hmem
    cases hmem with
    | inl h => subst h; exact Or.inr (Or.inl rfl)
    | inr h => subst h; exact Or.inr (Or.inl rfl)
  | objectPropertyDomain x p y D hd _ =>
    simp only [List.mem_cons, List.not_mem_nil, or_false] at hmem
    subst hmem
    exact Or.inr (Or.inr (Or.inl ⟨D, hd⟩))
  | dataPropertyDomain x p y D hd _ =>
    simp only [List.mem_cons, List.not_mem_nil, or_false] at hmem
    subst hmem
    exact Or.inr (Or.inr (Or.inr (Or.inl ⟨D, hd⟩)))
  | objectPropertyRange x p y C hr' _ =>
    simp only [List.mem_cons, List.not_mem_nil, or_false] at hmem
    subst hmem
    exact Or.inr (Or.inr (Or.inr (Or.inr ⟨C, hr'⟩)))

/-- **T5 for the V1 rules.** If no changed triple has predicate `rdf:type` or `rdfs:subClassOf`
or a property with a domain or range axiom, the inferred triples are unchanged. -/
theorem V1.inferred_edit_eq (V : V1 T) (G D A : Graph (Triple T))
    (h : ∀ t, D t ∨ A t → ¬ V.MatchesBody t) :
    Inferred V.Rule (edit G D A) = Inferred V.Rule G :=
  Erden.inferred_edit_eq V.Rule V.MatchesBody V.body_matches G D A h

/-- **T5 for the V1 rules, as incremental maintenance.** Under the same condition the closure of
the edited graph is the edited graph together with the stored inferred triples. -/
theorem V1.closure_edit_iff (V : V1 T) (G D A : Graph (Triple T))
    (h : ∀ t, D t ∨ A t → ¬ V.MatchesBody t) (t : Triple T) :
    Closure V.Rule (edit G D A) t ↔ edit G D A t ∨ Inferred V.Rule G t :=
  Erden.closure_edit_iff V.Rule V.MatchesBody V.body_matches G D A h t

end Erden
