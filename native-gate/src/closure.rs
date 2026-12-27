//! V1 closure saturation for the gate, the same rules `erden-reasoner` uses to type individuals
//! (`subclass-type`, `subclass-transitive`, property domain and object-property range).
//!
//! Inference ids are the sha256 of the rule, the sorted premise ids and the conclusion, so they
//! do not follow saturation order. The winning support is still the least candidate in the
//! reasoner's UTF-16 candidate order, which keeps one deterministic proof for each triple.
//!
//! Returns `None` when an axiom kind is outside this set. The caller then classifies with
//! `erden_reasoner::run` and does not treat the closure as maintainable.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use serde_json::{Value, json};

use crate::canonical::{canonical, canonical_sha256, cmp_utf16, push_string, sha256_hex};

const RDF_TYPE: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#type";
const RDFS_SUBCLASS: &str = "http://www.w3.org/2000/01/rdf-schema#subClassOf";

type Term = u32;

/// Every term the saturation can name, interned once. `order` ranks a term by the text the
/// candidate order compares (`object_key`), `canonical` by the text the fact order compares for
/// an object (its canonical JSON). Equal texts share a rank.
struct Terms {
    iris: HashMap<String, Term>,
    literals: HashMap<String, Term>,
    values: Vec<Value>,
    order: Vec<u32>,
    canonical: Vec<u32>,
    /// Each term's canonical JSON, kept for hashing inference ids.
    canonical_text: Vec<String>,
}

impl Terms {
    fn new() -> Self {
        Terms {
            iris: HashMap::new(),
            literals: HashMap::new(),
            values: Vec::new(),
            order: Vec::new(),
            canonical: Vec::new(),
            canonical_text: Vec::new(),
        }
    }

    fn iri(&mut self, iri: &str) -> Term {
        if let Some(&term) = self.iris.get(iri) {
            return term;
        }
        let term = self.values.len() as Term;
        self.iris.insert(iri.to_owned(), term);
        self.values.push(Value::String(iri.to_owned()));
        term
    }

    fn value(&mut self, value: Value) -> Term {
        if let Some(iri) = value.as_str() {
            return self.iri(iri);
        }
        let key = canonical(&value);
        if let Some(&term) = self.literals.get(&key) {
            return term;
        }
        let term = self.values.len() as Term;
        self.literals.insert(key, term);
        self.values.push(value);
        term
    }

    fn is_iri(&self, term: Term) -> bool {
        self.values[term as usize].is_string()
    }

    fn is_literal(&self, term: Term) -> bool {
        self.values[term as usize].is_object()
    }

    fn text(&self, term: Term) -> &str {
        self.values[term as usize].as_str().unwrap_or("")
    }

    /// Ranks every term. `None` when a compared text holds U+0000: the orders join their parts
    /// with U+0000, so only without it does comparing part by part equal comparing the joined
    /// text.
    fn rank(&mut self) -> Option<()> {
        let mut order_texts = Vec::with_capacity(self.values.len());
        let mut canonical_texts = Vec::with_capacity(self.values.len());
        for value in &self.values {
            let order_text = object_key(value);
            let canonical_text = canonical(value);
            if order_text.contains('\0') || canonical_text.contains('\0') {
                return None;
            }
            order_texts.push(order_text);
            canonical_texts.push(canonical_text);
        }
        self.order = ranks(&order_texts);
        self.canonical = ranks(&canonical_texts);
        self.canonical_text = canonical_texts;
        Some(())
    }
}

/// The UTF-16 rank of each text; equal texts share a rank.
fn ranks(texts: &[String]) -> Vec<u32> {
    let mut positions: Vec<usize> = (0..texts.len()).collect();
    positions.sort_unstable_by(|&left, &right| cmp_utf16(&texts[left], &texts[right]));
    let mut out = vec![0; texts.len()];
    let mut rank = 0;
    for (index, &position) in positions.iter().enumerate() {
        if index > 0 && texts[positions[index - 1]] != texts[position] {
            rank += 1;
        }
        out[position] = rank;
    }
    out
}

struct Fact {
    subject: Term,
    predicate: Term,
    object: Term,
    premise_id: Rc<str>,
}

struct Cand {
    key: (Term, Term, Term),
    /// The `order` ranks of subject, predicate and object.
    rank: (u32, u32, u32),
    rule: &'static str,
    premises: Vec<Rc<str>>,
    /// The joined order text the ranks stand for, kept so tests can check the ranks against it.
    #[cfg(test)]
    order_text: String,
}

impl Cand {
    /// The reasoner's candidate order: subject, predicate, object, rule, then the sorted
    /// premise ids, each compared in UTF-16 order.
    fn order(&self, other: &Cand) -> std::cmp::Ordering {
        self.rank
            .cmp(&other.rank)
            .then_with(|| cmp_utf16(self.rule, other.rule))
            .then_with(|| {
                for (left, right) in self.premises.iter().zip(&other.premises) {
                    let step = cmp_utf16(left, right);
                    if step.is_ne() {
                        return step;
                    }
                }
                self.premises.len().cmp(&other.premises.len())
            })
    }
}

/// A queued candidate with its arrival number. A `BinaryHeap` of these pops the least candidate
/// order first and, among equal orders, the first to arrive: the candidate a scan of the queue
/// for its first least element picks.
struct Queued(Cand, u64);

impl PartialEq for Queued {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other).is_eq()
    }
}

impl Eq for Queued {}

impl PartialOrd for Queued {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Queued {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        other.0.order(&self.0).then_with(|| other.1.cmp(&self.1))
    }
}

/// The candidates waiting in a saturation. `pop` returns the first least candidate.
trait Pending: Default {
    fn push(&mut self, candidate: Cand);
    fn pop(&mut self) -> Option<Cand>;
}

#[derive(Default)]
struct Heap {
    heap: std::collections::BinaryHeap<Queued>,
    arrivals: u64,
}

impl Pending for Heap {
    fn push(&mut self, candidate: Cand) {
        self.heap.push(Queued(candidate, self.arrivals));
        self.arrivals += 1;
    }

    fn pop(&mut self) -> Option<Cand> {
        self.heap.pop().map(|Queued(candidate, _)| candidate)
    }
}

/// What the closure reads from one axiom. The gate's typed axiom and the reasoner's JSON axiom
/// object both implement it, so the same rules run over either.
pub trait ClosureAxiom {
    fn axiom_id(&self) -> &str;
    /// `(subject, predicate, object)` of an atomic assertion. The object is an IRI string or the
    /// literal object.
    fn atomic(&self) -> Option<(String, String, Value)>;
    /// `(property, propertyKind, domain IRI)` of a property domain over a named class.
    fn domain_parts(&self) -> Option<(&str, &str, Value)>;
    /// `(property, propertyKind, range)` of a property range.
    fn range_parts(&self) -> Option<(&str, &str, Value)>;
    /// The axiom kind is one these rules maintain.
    fn maintained(&self) -> bool;
}

impl ClosureAxiom for Value {
    fn axiom_id(&self) -> &str {
        self["id"].as_str().unwrap_or("")
    }

    fn atomic(&self) -> Option<(String, String, Value)> {
        atomic(self)
    }

    fn domain_parts(&self) -> Option<(&str, &str, Value)> {
        if self["kind"] != "PropertyDomain" || self["domain"]["kind"] != "NamedClass" {
            return None;
        }
        Some((
            self["property"].as_str()?,
            self["propertyKind"].as_str().unwrap_or(""),
            self["domain"]["iri"].clone(),
        ))
    }

    fn range_parts(&self) -> Option<(&str, &str, Value)> {
        if self["kind"] != "PropertyRange" {
            return None;
        }
        Some((
            self["property"].as_str()?,
            self["propertyKind"].as_str().unwrap_or(""),
            self["range"].clone(),
        ))
    }

    fn maintained(&self) -> bool {
        maintained(self)
    }
}

/// Inferred statements, each with a stable id and a justification digest of that id.
pub fn saturate<A: ClosureAxiom>(axioms: &[A]) -> Option<Vec<Value>> {
    for axiom in axioms {
        if !axiom.maintained() {
            return None;
        }
    }
    derive_all(axioms)
}

fn maintained(axiom: &Value) -> bool {
    match axiom["kind"].as_str() {
        Some(
            "Declaration"
            | "SubClassOf"
            | "ClassAssertion"
            | "ObjectPropertyAssertion"
            | "DataPropertyAssertion"
            | "AnnotationAssertion",
        ) => true,
        Some("PropertyDomain") => axiom["domain"]["kind"] == "NamedClass",
        Some("PropertyRange") => {
            axiom["propertyKind"] == "ObjectProperty" || axiom["propertyKind"] == "DataProperty"
        }
        _ => false,
    }
}

struct DomainRule {
    id: Rc<str>,
    rule: &'static str,
    domain: Term,
}

struct RangeRule {
    id: Rc<str>,
    range: Term,
}

struct Index {
    rdf_type: Term,
    subclass_of: Term,
    subclass_subject: HashMap<Term, Vec<usize>>,
    subclass_object: HashMap<Term, Vec<usize>>,
    type_class: HashMap<Term, Vec<usize>>,
    domains: HashMap<Term, Vec<DomainRule>>,
    ranges: HashMap<Term, Vec<RangeRule>>,
}

fn derive_all<A: ClosureAxiom>(axioms: &[A]) -> Option<Vec<Value>> {
    derive_all_with::<A, Heap>(axioms)
}

fn derive_all_with<A: ClosureAxiom, Q: Pending>(axioms: &[A]) -> Option<Vec<Value>> {
    let mut terms = Terms::new();
    let rdf_type = terms.iri(RDF_TYPE);
    let subclass_of = terms.iri(RDFS_SUBCLASS);
    let mut facts: Vec<Fact> = Vec::new();
    let mut known: HashSet<(Term, Term, Term)> = HashSet::new();
    for axiom in axioms {
        let id = axiom.axiom_id();
        if id.contains('\0') {
            return None;
        }
        let Some((subject, predicate, object)) = axiom.atomic() else {
            continue;
        };
        let (subject, predicate, object) = (
            terms.iri(&subject),
            terms.iri(&predicate),
            terms.value(object),
        );
        if !known.insert((subject, predicate, object)) {
            continue;
        }
        facts.push(Fact {
            subject,
            predicate,
            object,
            premise_id: Rc::from(id),
        });
    }
    let domains = domain_index(axioms, &mut terms);
    let ranges = range_index(axioms, &mut terms);
    terms.rank()?;
    // The facts in the reasoner's fact order: subject, predicate, object (UTF-16). A fact is
    // held once, so no two compare equal.
    facts.sort_unstable_by_key(|fact| {
        (
            terms.order[fact.subject as usize],
            terms.order[fact.predicate as usize],
            terms.canonical[fact.object as usize],
        )
    });
    let mut index = Index {
        rdf_type,
        subclass_of,
        subclass_subject: HashMap::new(),
        subclass_object: HashMap::new(),
        type_class: HashMap::new(),
        domains,
        ranges,
    };
    let mut fresh: Vec<Cand> = Vec::new();
    let mut queue = Q::default();
    for position in 0..facts.len() {
        remember(&mut index, &facts, position);
        derive(&terms, &facts, &index, position, &known, &mut fresh);
        for candidate in fresh.drain(..) {
            queue.push(candidate);
        }
    }
    let mut inferred = Vec::new();
    while let Some(candidate) = queue.pop() {
        if known.contains(&candidate.key) {
            continue;
        }
        let (subject, predicate, object) = candidate.key;
        let premises: Vec<&str> = candidate.premises.iter().map(|id| &**id).collect();
        let object_value = &terms.values[object as usize];
        let rule = candidate.rule;
        let tail = id_tail(
            &terms.canonical_text[object as usize],
            &terms.canonical_text[predicate as usize],
            &premises,
            rule,
            &terms.canonical_text[subject as usize],
        );
        let id = format!("inferred:{}", sha256_hex(tail.as_bytes()));
        let digest = justification_text(&id, &tail);
        let statement = json!({
            "graph": {"kind": "DefaultGraph"},
            "id": id,
            "object": object_value,
            "predicate": terms.text(predicate),
            "provenance": {
                "justificationDigest": digest,
                "kind": "inferred",
                "premiseIds": premises,
                "rule": candidate.rule,
            },
            "subject": terms.text(subject),
        });
        known.insert(candidate.key);
        facts.push(Fact {
            subject,
            predicate,
            object,
            premise_id: Rc::from(id),
        });
        let position = facts.len() - 1;
        remember(&mut index, &facts, position);
        derive(&terms, &facts, &index, position, &known, &mut fresh);
        for candidate in fresh.drain(..) {
            queue.push(candidate);
        }
        inferred.push(statement);
    }
    Some(inferred)
}

fn remember(index: &mut Index, facts: &[Fact], position: usize) {
    let fact = &facts[position];
    if fact.predicate == index.subclass_of {
        index
            .subclass_subject
            .entry(fact.subject)
            .or_default()
            .push(position);
        index
            .subclass_object
            .entry(fact.object)
            .or_default()
            .push(position);
    }
    if fact.predicate == index.rdf_type {
        index
            .type_class
            .entry(fact.object)
            .or_default()
            .push(position);
    }
}

fn domain_index<A: ClosureAxiom>(
    axioms: &[A],
    terms: &mut Terms,
) -> HashMap<Term, Vec<DomainRule>> {
    let mut domains: HashMap<Term, Vec<DomainRule>> = HashMap::new();
    for axiom in axioms {
        let Some((property, kind, domain)) = axiom.domain_parts() else {
            continue;
        };
        let rule = match kind {
            "ObjectProperty" => "object-property-domain",
            "DataProperty" => "data-property-domain",
            _ => continue,
        };
        let property = terms.iri(property);
        let domain = terms.value(domain);
        domains.entry(property).or_default().push(DomainRule {
            id: Rc::from(axiom.axiom_id()),
            rule,
            domain,
        });
    }
    domains
}

fn range_index<A: ClosureAxiom>(axioms: &[A], terms: &mut Terms) -> HashMap<Term, Vec<RangeRule>> {
    let mut ranges: HashMap<Term, Vec<RangeRule>> = HashMap::new();
    for axiom in axioms {
        let Some((property, kind, range)) = axiom.range_parts() else {
            continue;
        };
        if kind != "ObjectProperty" {
            continue;
        }
        let property = terms.iri(property);
        let range = terms.value(range);
        ranges.entry(property).or_default().push(RangeRule {
            id: Rc::from(axiom.axiom_id()),
            range,
        });
    }
    ranges
}

fn derive(
    terms: &Terms,
    facts: &[Fact],
    index: &Index,
    at: usize,
    known: &HashSet<(Term, Term, Term)>,
    queue: &mut Vec<Cand>,
) {
    let fact = &facts[at];
    let (subject, predicate) = (fact.subject, fact.predicate);
    let mut offer = |subject: Term, predicate: Term, object: Term, rule, premises| {
        offer(
            terms,
            queue,
            known,
            (subject, predicate, object),
            rule,
            premises,
        );
    };
    if predicate == index.rdf_type && terms.is_iri(fact.object) {
        for &position in index
            .subclass_subject
            .get(&fact.object)
            .into_iter()
            .flatten()
        {
            let right = &facts[position];
            offer(
                subject,
                index.rdf_type,
                right.object,
                "subclass-type",
                [fact.premise_id.clone(), right.premise_id.clone()],
            );
        }
    }
    if predicate == index.subclass_of {
        for &position in index.type_class.get(&subject).into_iter().flatten() {
            let left = &facts[position];
            offer(
                left.subject,
                index.rdf_type,
                fact.object,
                "subclass-type",
                [left.premise_id.clone(), fact.premise_id.clone()],
            );
        }
        if terms.is_iri(fact.object) {
            for &position in index
                .subclass_subject
                .get(&fact.object)
                .into_iter()
                .flatten()
            {
                let right = &facts[position];
                offer(
                    subject,
                    index.subclass_of,
                    right.object,
                    "subclass-transitive",
                    [fact.premise_id.clone(), right.premise_id.clone()],
                );
            }
        }
        for &position in index.subclass_object.get(&subject).into_iter().flatten() {
            let left = &facts[position];
            offer(
                left.subject,
                index.subclass_of,
                fact.object,
                "subclass-transitive",
                [left.premise_id.clone(), fact.premise_id.clone()],
            );
        }
    }
    for rule in index.domains.get(&predicate).into_iter().flatten() {
        let applies = if rule.rule == "object-property-domain" {
            terms.is_iri(fact.object)
        } else {
            terms.is_literal(fact.object)
        };
        if !applies {
            continue;
        }
        offer(
            subject,
            index.rdf_type,
            rule.domain,
            rule.rule,
            [rule.id.clone(), fact.premise_id.clone()],
        );
    }
    if !terms.is_iri(fact.object) {
        return;
    }
    for rule in index.ranges.get(&predicate).into_iter().flatten() {
        offer(
            fact.object,
            index.rdf_type,
            rule.range,
            "object-property-range",
            [rule.id.clone(), fact.premise_id.clone()],
        );
    }
}

fn offer(
    terms: &Terms,
    queue: &mut Vec<Cand>,
    known: &HashSet<(Term, Term, Term)>,
    key: (Term, Term, Term),
    rule: &'static str,
    premises: [Rc<str>; 2],
) {
    if known.contains(&key) {
        return;
    }
    let mut premises = Vec::from(premises);
    premises.sort_by(|left, right| cmp_utf16(left, right));
    premises.dedup();
    let (subject, predicate, object) = key;
    let candidate = Cand {
        key,
        rank: (
            terms.order[subject as usize],
            terms.order[predicate as usize],
            terms.order[object as usize],
        ),
        rule,
        #[cfg(test)]
        order_text: candidate_order(
            terms.text(subject),
            terms.text(predicate),
            &terms.values[object as usize],
            rule,
            &premises,
        ),
        premises,
    };
    if queue.iter().any(|item| item.order(&candidate).is_eq()) {
        return;
    }
    queue.push(candidate);
}

fn atomic(axiom: &Value) -> Option<(String, String, Value)> {
    match axiom["kind"].as_str()? {
        "SubClassOf" => Some((
            axiom["subClass"]["iri"].as_str()?.to_owned(),
            RDFS_SUBCLASS.to_owned(),
            axiom["superClass"]["iri"].clone(),
        )),
        "ClassAssertion" => Some((
            axiom["individual"].as_str()?.to_owned(),
            RDF_TYPE.to_owned(),
            axiom["classExpression"]["iri"].clone(),
        )),
        "ObjectPropertyAssertion" => Some((
            axiom["subject"].as_str()?.to_owned(),
            axiom["property"].as_str()?.to_owned(),
            axiom["object"].clone(),
        )),
        "DataPropertyAssertion" | "AnnotationAssertion" => Some((
            axiom["subject"].as_str()?.to_owned(),
            axiom["property"].as_str()?.to_owned(),
            axiom["value"].clone(),
        )),
        _ => None,
    }
}

#[cfg(test)]
fn candidate_order(
    subject: &str,
    predicate: &str,
    object: &Value,
    rule: &str,
    premises: &[Rc<str>],
) -> String {
    let mut order = format!("{subject}\0{predicate}\0{}\0{rule}", object_key(object));
    for premise in premises {
        order.push('\0');
        order.push_str(premise);
    }
    order
}

fn object_key(object: &Value) -> String {
    if let Some(iri) = object.as_str() {
        return format!("I:{iri}");
    }
    format!(
        "L:{}:{}:{}",
        object["lexicalForm"].as_str().unwrap_or(""),
        object["datatype"].as_str().unwrap_or(""),
        object["language"].as_str().unwrap_or("")
    )
}

/// Content ids for a reasoner answer, as the check gives them (`withStableInferenceIds`): each
/// inference is named after its statement, rule and renamed premises, depth first, and its
/// justification digest is recomputed; a lemma is named after its conclusion, rule and renamed
/// premises; an unsatisfiable class with a renamed premise gets the engine's digest over the
/// renamed premises. The engine numbers its inferences in the order it found them. An answer
/// with diagnostics, which the gate does not report, is refused.
pub fn stable_ids(answer: &mut Value) -> Result<(), String> {
    let result = &mut answer["result"];
    if result["diagnostics"]
        .as_array()
        .is_some_and(|items| !items.is_empty())
    {
        return Err("this gate does not report reasoner diagnostics".to_owned());
    }
    let items = result["inferred"].as_array().cloned().unwrap_or_default();
    let lemmas = result["lemmas"].as_array().cloned().unwrap_or_default();
    let by_id: HashMap<&str, &Value> = items
        .iter()
        .chain(&lemmas)
        .filter_map(|item| Some((item["id"].as_str()?, item)))
        .collect();
    let is_lemma = |item: &Value| item.get("conclusion").is_some();
    let premises_of = |item: &Value| -> Vec<String> {
        if is_lemma(item) {
            &item["premiseIds"]
        } else {
            &item["provenance"]["premiseIds"]
        }
        .as_array()
        .map(|list| {
            list.iter()
                .filter_map(|id| id.as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default()
    };
    let mut renamed: HashMap<String, String> = HashMap::new();
    let mut tails: HashMap<String, String> = HashMap::new();
    let rename_all = |ids: &[String], renamed: &HashMap<String, String>| -> Vec<String> {
        let mut out: Vec<String> = ids
            .iter()
            .map(|id| renamed.get(id).cloned().unwrap_or_else(|| id.clone()))
            .collect();
        out.sort_by(|left, right| cmp_utf16(left, right));
        out.dedup();
        out
    };
    let mut open: HashSet<String> = HashSet::new();
    for root in items
        .iter()
        .chain(&lemmas)
        .filter_map(|item| item["id"].as_str())
    {
        let mut stack: Vec<(String, bool)> = vec![(root.to_owned(), false)];
        while let Some((id, expanded)) = stack.pop() {
            if renamed.contains_key(&id) {
                continue;
            }
            let Some(item) = by_id.get(id.as_str()) else {
                continue;
            };
            if expanded && is_lemma(item) {
                let premises = rename_all(&premises_of(item), &renamed);
                let digest = canonical_sha256(&json!({
                    "conclusion": item["conclusion"],
                    "premiseIds": premises,
                    "rule": item["rule"],
                }));
                renamed.insert(
                    id.clone(),
                    format!("lemma:{}", digest.trim_start_matches("sha256:")),
                );
                open.remove(&id);
                continue;
            }
            if expanded {
                let premises = rename_all(&premises_of(item), &renamed);
                let premise_refs: Vec<&str> = premises.iter().map(String::as_str).collect();
                let tail = id_tail(
                    &canonical(&item["object"]),
                    &canonical(&item["predicate"]),
                    &premise_refs,
                    item["provenance"]["rule"].as_str().unwrap_or(""),
                    &canonical(&item["subject"]),
                );
                renamed.insert(
                    id.clone(),
                    format!("inferred:{}", sha256_hex(tail.as_bytes())),
                );
                tails.insert(id.clone(), tail);
                open.remove(&id);
                continue;
            }
            if !open.insert(id.clone()) {
                return Err(format!("the proof of {id} cites itself"));
            }
            stack.push((id.clone(), true));
            for premise in premises_of(item) {
                if by_id.contains_key(premise.as_str()) && !renamed.contains_key(&premise) {
                    stack.push((premise, false));
                }
            }
        }
    }
    let mut seen = HashSet::new();
    let mut inferred = Vec::with_capacity(items.len());
    for item in &items {
        let old = item["id"].as_str().unwrap_or("");
        let (Some(id), Some(tail)) = (renamed.get(old), tails.get(old)) else {
            return Err("a reasoner inference has no id".to_owned());
        };
        if !seen.insert(id.clone()) {
            return Err("two proof steps of one answer have the same content id".to_owned());
        }
        let mut next = item.clone();
        next["id"] = Value::String(id.clone());
        next["provenance"]["premiseIds"] = json!(rename_all(&premises_of(item), &renamed));
        next["provenance"]["justificationDigest"] = Value::String(justification_text(id, tail));
        inferred.push(next);
    }
    result["inferred"] = Value::Array(inferred);
    let mut renamed_lemmas = Vec::with_capacity(lemmas.len());
    for lemma in &lemmas {
        let old = lemma["id"].as_str().unwrap_or("");
        let Some(id) = renamed.get(old) else {
            return Err("a reasoner lemma has no id".to_owned());
        };
        if !seen.insert(id.clone()) {
            return Err("two proof steps of one answer have the same content id".to_owned());
        }
        let premises = rename_all(&premises_of(lemma), &renamed);
        let mut next = lemma.clone();
        next["id"] = Value::String(id.clone());
        next["justificationDigest"] = Value::String(canonical_sha256(&json!({
            "conclusion": lemma["conclusion"],
            "id": id,
            "premiseIds": premises,
            "rule": lemma["rule"],
        })));
        next["premiseIds"] = json!(premises);
        renamed_lemmas.push(next);
    }
    if result.get("lemmas").is_some() {
        result["lemmas"] = Value::Array(renamed_lemmas);
    }
    if let Some(classes) = result["unsatisfiableClasses"].as_array_mut() {
        for item in classes {
            let premises: Vec<String> = item["premiseIds"]
                .as_array()
                .map(|list| {
                    list.iter()
                        .filter_map(|id| id.as_str().map(str::to_owned))
                        .collect()
                })
                .unwrap_or_default();
            if !premises.iter().any(|id| renamed.contains_key(id)) {
                continue;
            }
            let premises = rename_all(&premises, &renamed);
            item["justificationDigest"] = Value::String(canonical_sha256(&json!({
                "classIri": item["classIri"],
                "premiseIds": premises,
            })));
            item["premiseIds"] = json!(premises);
        }
    }
    Ok(())
}

/// The canonical JSON of an inference id's document, from `"object"` on, with its trailing LF:
/// `{"object":…,"predicate":…,"premiseIds":[…],"rule":…,"subject":…}`. The keys are already in
/// canonical (UTF-16) order, and the term texts are their canonical JSON.
fn id_tail(object: &str, predicate: &str, premises: &[&str], rule: &str, subject: &str) -> String {
    let mut out = String::with_capacity(160 + object.len() + predicate.len() + subject.len());
    out.push_str("{\"object\":");
    out.push_str(object);
    out.push_str(",\"predicate\":");
    out.push_str(predicate);
    out.push_str(",\"premiseIds\":[");
    for (index, premise) in premises.iter().enumerate() {
        if index > 0 {
            out.push(',');
        }
        push_string(&mut out, premise);
    }
    out.push_str("],\"rule\":");
    push_string(&mut out, rule);
    out.push_str(",\"subject\":");
    out.push_str(subject);
    out.push_str("}\n");
    out
}

/// The justification digest: the id document with `graph` and `id` added, which sort before
/// `object`, so it is a prefix and the id document's body.
fn justification_text(id: &str, tail: &str) -> String {
    use sha2::{Digest, Sha256};
    let mut prefix = String::with_capacity(48 + id.len());
    prefix.push_str("{\"graph\":{\"kind\":\"DefaultGraph\"},\"id\":");
    push_string(&mut prefix, id);
    prefix.push(',');
    let mut hasher = Sha256::new();
    hasher.update(prefix.as_bytes());
    hasher.update(&tail.as_bytes()[1..]);
    format!("sha256:{:x}", hasher.finalize())
}

#[cfg(test)]
fn stable_id(
    rule: &str,
    premises: &[&str],
    subject: &str,
    predicate: &str,
    object: &Value,
) -> String {
    let digest = canonical_sha256(&json!({
        "object": object,
        "predicate": predicate,
        "premiseIds": premises,
        "rule": rule,
        "subject": subject,
    }));
    format!("inferred:{}", digest.trim_start_matches("sha256:"))
}

#[cfg(test)]
fn justification_digest(
    id: &str,
    rule: &str,
    premises: &[&str],
    subject: &str,
    predicate: &str,
    object: &Value,
) -> String {
    canonical_sha256(&json!({
        "graph": {"kind": "DefaultGraph"},
        "id": id,
        "object": object,
        "predicate": predicate,
        "premiseIds": premises,
        "rule": rule,
        "subject": subject,
    }))
}

#[cfg(test)]
mod tests {
    use super::{
        Cand, Pending, derive_all_with, id_tail, justification_digest, justification_text,
        saturate, stable_id,
    };
    use crate::canonical::{canonical, sha256_hex};
    use serde_json::{Value, json};

    fn subclass(id: &str, child: &str, parent: &str) -> Value {
        json!({
            "id": id,
            "kind": "SubClassOf",
            "subClass": {"iri": child, "kind": "NamedClass"},
            "superClass": {"iri": parent, "kind": "NamedClass"},
        })
    }

    fn typed(id: &str, individual: &str, class: &str) -> Value {
        json!({
            "id": id,
            "kind": "ClassAssertion",
            "individual": individual,
            "classExpression": {"iri": class, "kind": "NamedClass"},
        })
    }

    fn label(id: &str, individual: &str, lexical: &str) -> Value {
        json!({
            "id": id,
            "kind": "DataPropertyAssertion",
            "subject": individual,
            "property": "https://example.invalid/p",
            "value": {
                "kind": "Literal",
                "lexicalForm": lexical,
                "datatype": "http://www.w3.org/2001/XMLSchema#string",
                "language": null,
            },
        })
    }

    fn domain(id: &str) -> Value {
        json!({
            "id": id,
            "kind": "PropertyDomain",
            "propertyKind": "DataProperty",
            "property": "https://example.invalid/p",
            "domain": {"kind": "NamedClass", "iri": "https://example.invalid/Fun"},
        })
    }

    /// The saturation as it was written first: the queue is scanned for its least candidate on
    /// every step, and the first of equal candidates is taken.
    #[derive(Default)]
    struct Scanned(Vec<Cand>);

    impl Pending for Scanned {
        fn push(&mut self, candidate: Cand) {
            self.0.push(candidate);
        }

        fn pop(&mut self) -> Option<Cand> {
            let position = self
                .0
                .iter()
                .enumerate()
                .min_by(|(_, left), (_, right)| {
                    crate::canonical::cmp_utf16(&left.order_text, &right.order_text)
                })
                .map(|(index, _)| index)?;
            Some(self.0.remove(position))
        }
    }

    /// The heap pops the candidates the scan picks, so both keep the same proofs in the same
    /// order. Checked on generated ontologies with subclass chains and diamonds, class
    /// assertions, data assertions and domains, where many statements have several proofs.
    #[test]
    fn written_id_documents_match_the_json_ones() {
        let objects = [
            json!("https://example.org/C"),
            json!("urn:x:\"quoted\"\\back\u{1}é𝄞"),
            json!({"kind": "Literal", "lexical": "a\nb", "datatype": "http://www.w3.org/2001/XMLSchema#string"}),
            json!({"kind": "Literal", "lexical": "x", "language": "en", "datatype": "http://www.w3.org/1999/02/22-rdf-syntax-ns#langString"}),
        ];
        let premise_sets: [&[&str]; 3] =
            [&[], &["axiom:a"], &["inferred:00ff", "axiom:\"b\"\t", "é"]];
        for object in &objects {
            for premises in premise_sets {
                for rule in ["subclass-type", "range\u{7f}"] {
                    let (subject, predicate) =
                        ("https://example.org/s\u{2028}", "https://example.org/p");
                    let tail = id_tail(
                        &canonical(object),
                        &canonical(&json!(predicate)),
                        premises,
                        rule,
                        &canonical(&json!(subject)),
                    );
                    let id = format!("inferred:{}", sha256_hex(tail.as_bytes()));
                    assert_eq!(id, stable_id(rule, premises, subject, predicate, object));
                    assert_eq!(
                        justification_text(&id, &tail),
                        justification_digest(&id, rule, premises, subject, predicate, object)
                    );
                }
            }
        }
    }

    #[test]
    fn heap_saturation_matches_the_scanning_one() {
        let iri = |name: String| format!("https://example.invalid/{name}");
        let mut seed = 0x2545_f491_u64;
        let mut next = |bound: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % bound as u64) as usize
        };
        for round in 0..12 {
            let classes = 6 + round * 3;
            let mut axioms = Vec::new();
            for child in 1..classes {
                for _ in 0..1 + next(2) {
                    let parent = next(child);
                    axioms.push(subclass(
                        &format!("s{round}-{child}-{parent}"),
                        &iri(format!("C{child}")),
                        &iri(format!("C{parent}")),
                    ));
                }
            }
            for individual in 0..classes * 2 {
                let class = next(classes);
                axioms.push(typed(
                    &format!("t{round}-{individual}"),
                    &iri(format!("n{individual}")),
                    &iri(format!("C{class}")),
                ));
                if next(3) == 0 {
                    axioms.push(label(
                        &format!("a{round}-{individual}"),
                        &iri(format!("n{individual}")),
                        "name",
                    ));
                }
            }
            axioms.push(domain(&format!("d{round}")));
            let mut seen = std::collections::HashSet::new();
            axioms.retain(|axiom| seen.insert(axiom["id"].as_str().unwrap_or("").to_owned()));
            let heap = saturate(&axioms).expect("saturate");
            let scanned = derive_all_with::<Value, Scanned>(&axioms).expect("scanned");
            assert!(!heap.is_empty(), "round {round}");
            assert_eq!(heap, scanned, "round {round}");
        }
    }
}
