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

use serde_json::{Value, json};

use crate::canonical::{canonical, canonical_sha256, cmp_utf16};

const RDF_TYPE: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#type";
const RDFS_SUBCLASS: &str = "http://www.w3.org/2000/01/rdf-schema#subClassOf";

struct Fact {
    subject: String,
    predicate: String,
    object: Value,
    premise_id: String,
}

struct Cand {
    key: String,
    order: String,
    subject: String,
    predicate: String,
    object: Value,
    rule: &'static str,
    premises: Vec<String>,
}

/// A queued candidate, ordered so a `BinaryHeap` pops the least `order` (UTF-16) first: the
/// candidate `least` would pick from the same queue. Equal orders are equal candidates.
struct Queued(Cand);

impl PartialEq for Queued {
    fn eq(&self, other: &Self) -> bool {
        self.0.order == other.0.order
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
        cmp_utf16(&other.0.order, &self.0.order)
    }
}

/// The candidates waiting in a saturation. `pop` returns a least `order` (UTF-16) among them.
trait Pending: Default {
    fn push(&mut self, candidate: Cand);
    fn pop(&mut self) -> Option<Cand>;
}

impl Pending for std::collections::BinaryHeap<Queued> {
    fn push(&mut self, candidate: Cand) {
        std::collections::BinaryHeap::push(self, Queued(candidate));
    }

    fn pop(&mut self) -> Option<Cand> {
        std::collections::BinaryHeap::pop(self).map(|Queued(candidate)| candidate)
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
    Some(derive_all(axioms))
}

fn maintained(axiom: &Value) -> bool {
    match axiom["kind"].as_str() {
        Some(
            "Declaration"
            | "SubClassOf"
            | "ClassAssertion"
            | "ObjectPropertyAssertion"
            | "DataPropertyAssertion",
        ) => true,
        Some("PropertyDomain") => axiom["domain"]["kind"] == "NamedClass",
        Some("PropertyRange") => {
            axiom["propertyKind"] == "ObjectProperty" || axiom["propertyKind"] == "DataProperty"
        }
        _ => false,
    }
}

struct DomainRule {
    id: String,
    rule: &'static str,
    domain: Value,
}

struct RangeRule {
    id: String,
    range: Value,
}

struct Index {
    subclass_subject: HashMap<String, Vec<usize>>,
    subclass_object: HashMap<String, Vec<usize>>,
    type_class: HashMap<String, Vec<usize>>,
    domains: HashMap<String, Vec<DomainRule>>,
    ranges: HashMap<String, Vec<RangeRule>>,
}

fn derive_all<A: ClosureAxiom>(axioms: &[A]) -> Vec<Value> {
    derive_all_with::<A, std::collections::BinaryHeap<Queued>>(axioms)
}

fn derive_all_with<A: ClosureAxiom, Q: Pending>(axioms: &[A]) -> Vec<Value> {
    let mut facts: Vec<Fact> = Vec::new();
    let mut known: HashSet<String> = HashSet::new();
    for axiom in axioms {
        let Some((subject, predicate, object)) = axiom.atomic() else {
            continue;
        };
        let key = fact_key(&subject, &predicate, &object);
        if !known.insert(key) {
            continue;
        }
        let id = axiom.axiom_id().to_owned();
        facts.push(Fact {
            subject,
            predicate,
            object,
            premise_id: id,
        });
    }
    // Each key is computed once and the facts are sorted by it (UTF-16 order).
    let mut keyed: Vec<(String, Fact)> = facts
        .into_iter()
        .map(|fact| (fact_key(&fact.subject, &fact.predicate, &fact.object), fact))
        .collect();
    keyed.sort_by(|left, right| cmp_utf16(&left.0, &right.0));
    // Sorting rewrites positions, so the known set is rebuilt from the sorted facts.
    known.clear();
    let mut facts = Vec::with_capacity(keyed.len());
    for (key, fact) in keyed {
        known.insert(key);
        facts.push(fact);
    }
    let mut index = Index {
        subclass_subject: HashMap::new(),
        subclass_object: HashMap::new(),
        type_class: HashMap::new(),
        domains: domain_index(axioms),
        ranges: range_index(axioms),
    };
    let mut fresh: Vec<Cand> = Vec::new();
    let mut queue = Q::default();
    for position in 0..facts.len() {
        remember(&mut index, &facts, position);
        derive(&facts, &index, position, &known, &mut fresh, false);
        for candidate in fresh.drain(..) {
            queue.push(candidate);
        }
    }
    let mut inferred = Vec::new();
    while let Some(candidate) = queue.pop() {
        if known.contains(&candidate.key) {
            continue;
        }
        let id = stable_id(
            candidate.rule,
            &candidate.premises,
            &candidate.subject,
            &candidate.predicate,
            &candidate.object,
        );
        let digest = justification_digest(
            &id,
            candidate.rule,
            &candidate.premises,
            &candidate.subject,
            &candidate.predicate,
            &candidate.object,
        );
        let statement = json!({
            "graph": {"kind": "DefaultGraph"},
            "id": id,
            "object": candidate.object,
            "predicate": candidate.predicate,
            "provenance": {
                "justificationDigest": digest,
                "kind": "inferred",
                "premiseIds": candidate.premises,
                "rule": candidate.rule,
            },
            "subject": candidate.subject,
        });
        known.insert(candidate.key);
        facts.push(Fact {
            subject: statement["subject"].as_str().unwrap_or("").to_owned(),
            predicate: statement["predicate"].as_str().unwrap_or("").to_owned(),
            object: statement["object"].clone(),
            premise_id: id,
        });
        let position = facts.len() - 1;
        remember(&mut index, &facts, position);
        derive(&facts, &index, position, &known, &mut fresh, false);
        for candidate in fresh.drain(..) {
            queue.push(candidate);
        }
        inferred.push(statement);
    }
    inferred
}

fn remember(index: &mut Index, facts: &[Fact], position: usize) {
    let fact = &facts[position];
    if fact.predicate == RDFS_SUBCLASS {
        index
            .subclass_subject
            .entry(fact.subject.clone())
            .or_default()
            .push(position);
        if let Some(object) = fact.object.as_str() {
            index
                .subclass_object
                .entry(object.to_owned())
                .or_default()
                .push(position);
        }
    }
    if fact.predicate == RDF_TYPE
        && let Some(class) = fact.object.as_str()
    {
        index
            .type_class
            .entry(class.to_owned())
            .or_default()
            .push(position);
    }
}

fn domain_index<A: ClosureAxiom>(axioms: &[A]) -> HashMap<String, Vec<DomainRule>> {
    let mut domains: HashMap<String, Vec<DomainRule>> = HashMap::new();
    for axiom in axioms {
        let Some((property, kind, domain)) = axiom.domain_parts() else {
            continue;
        };
        let rule = match kind {
            "ObjectProperty" => "object-property-domain",
            "DataProperty" => "data-property-domain",
            _ => continue,
        };
        domains
            .entry(property.to_owned())
            .or_default()
            .push(DomainRule {
                id: axiom.axiom_id().to_owned(),
                rule,
                domain,
            });
    }
    domains
}

fn range_index<A: ClosureAxiom>(axioms: &[A]) -> HashMap<String, Vec<RangeRule>> {
    let mut ranges: HashMap<String, Vec<RangeRule>> = HashMap::new();
    for axiom in axioms {
        let Some((property, kind, range)) = axiom.range_parts() else {
            continue;
        };
        if kind != "ObjectProperty" {
            continue;
        }
        ranges
            .entry(property.to_owned())
            .or_default()
            .push(RangeRule {
                id: axiom.axiom_id().to_owned(),
                range,
            });
    }
    ranges
}

fn derive(
    facts: &[Fact],
    index: &Index,
    at: usize,
    known: &HashSet<String>,
    queue: &mut Vec<Cand>,
    open: bool,
) {
    let fact = &facts[at];
    let subject = fact.subject.as_str();
    let predicate = fact.predicate.as_str();
    if predicate == RDF_TYPE
        && let Some(class) = fact.object.as_str()
    {
        for &position in index.subclass_subject.get(class).into_iter().flatten() {
            let right = &facts[position];
            offer(
                queue,
                known,
                subject,
                RDF_TYPE,
                right.object.clone(),
                "subclass-type",
                vec![fact.premise_id.clone(), right.premise_id.clone()],
                open,
            );
        }
    }
    if predicate == RDFS_SUBCLASS {
        for &position in index.type_class.get(subject).into_iter().flatten() {
            let left = &facts[position];
            offer(
                queue,
                known,
                &left.subject,
                RDF_TYPE,
                fact.object.clone(),
                "subclass-type",
                vec![left.premise_id.clone(), fact.premise_id.clone()],
                open,
            );
        }
        if let Some(middle) = fact.object.as_str() {
            for &position in index.subclass_subject.get(middle).into_iter().flatten() {
                let right = &facts[position];
                offer(
                    queue,
                    known,
                    subject,
                    RDFS_SUBCLASS,
                    right.object.clone(),
                    "subclass-transitive",
                    vec![fact.premise_id.clone(), right.premise_id.clone()],
                    open,
                );
            }
        }
        for &position in index.subclass_object.get(subject).into_iter().flatten() {
            let left = &facts[position];
            offer(
                queue,
                known,
                &left.subject,
                RDFS_SUBCLASS,
                fact.object.clone(),
                "subclass-transitive",
                vec![left.premise_id.clone(), fact.premise_id.clone()],
                open,
            );
        }
    }
    for rule in index.domains.get(predicate).into_iter().flatten() {
        let applies = if rule.rule == "object-property-domain" {
            fact.object.is_string()
        } else {
            fact.object.is_object()
        };
        if !applies {
            continue;
        }
        offer(
            queue,
            known,
            subject,
            RDF_TYPE,
            rule.domain.clone(),
            rule.rule,
            vec![rule.id.clone(), fact.premise_id.clone()],
            open,
        );
    }
    let Some(object) = fact.object.as_str() else {
        return;
    };
    for rule in index.ranges.get(predicate).into_iter().flatten() {
        offer(
            queue,
            known,
            object,
            RDF_TYPE,
            rule.range.clone(),
            "object-property-range",
            vec![rule.id.clone(), fact.premise_id.clone()],
            open,
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn offer(
    queue: &mut Vec<Cand>,
    known: &HashSet<String>,
    subject: &str,
    predicate: &str,
    object: Value,
    rule: &'static str,
    mut premises: Vec<String>,
    open: bool,
) {
    let key = fact_key(subject, predicate, &object);
    // `open` still queues a second proof so maintenance can replace a worse one.
    if !open && known.contains(&key) {
        return;
    }
    premises.sort_by(|left, right| cmp_utf16(left, right));
    premises.dedup();
    let order = candidate_order(subject, predicate, &object, rule, &premises);
    if queue.iter().any(|item| item.order == order) {
        return;
    }
    queue.push(Cand {
        key,
        order,
        subject: subject.to_owned(),
        predicate: predicate.to_owned(),
        object,
        rule,
        premises,
    });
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
        "DataPropertyAssertion" => Some((
            axiom["subject"].as_str()?.to_owned(),
            axiom["property"].as_str()?.to_owned(),
            axiom["value"].clone(),
        )),
        _ => None,
    }
}

fn fact_key(subject: &str, predicate: &str, object: &Value) -> String {
    format!("{subject}\0{predicate}\0{}", canonical(object))
}

fn candidate_order(
    subject: &str,
    predicate: &str,
    object: &Value,
    rule: &str,
    premises: &[String],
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

fn stable_id(
    rule: &str,
    premises: &[String],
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

fn justification_digest(
    id: &str,
    rule: &str,
    premises: &[String],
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
    use super::{Cand, Pending, derive_all_with, saturate};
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
                    crate::canonical::cmp_utf16(&left.order, &right.order)
                })
                .map(|(index, _)| index)?;
            Some(self.0.remove(position))
        }
    }

    /// The heap pops the candidates the scan picks, so both keep the same proofs in the same
    /// order. Checked on generated ontologies with subclass chains and diamonds, class
    /// assertions, data assertions and domains, where many statements have several proofs.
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
            let scanned = derive_all_with::<Value, Scanned>(&axioms);
            assert!(!heap.is_empty(), "round {round}");
            assert_eq!(heap, scanned, "round {round}");
        }
    }
}
