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
    facts.sort_by(|left, right| {
        cmp_utf16(
            &fact_key(&left.subject, &left.predicate, &left.object),
            &fact_key(&right.subject, &right.predicate, &right.object),
        )
    });
    // Sorting rewrites positions, so the known set is rebuilt from the sorted facts.
    known.clear();
    for fact in &facts {
        known.insert(fact_key(&fact.subject, &fact.predicate, &fact.object));
    }
    let mut index = Index {
        subclass_subject: HashMap::new(),
        subclass_object: HashMap::new(),
        type_class: HashMap::new(),
        domains: domain_index(axioms),
        ranges: range_index(axioms),
    };
    let mut queue: Vec<Cand> = Vec::new();
    for position in 0..facts.len() {
        remember(&mut index, &facts, position);
        derive(&facts, &index, position, &known, &mut queue, false);
    }
    let mut inferred = Vec::new();
    while let Some(position) = least(&queue) {
        let candidate = queue.remove(position);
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
        derive(&facts, &index, position, &known, &mut queue, false);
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

fn least(queue: &[Cand]) -> Option<usize> {
    queue
        .iter()
        .enumerate()
        .min_by(|(_, left), (_, right)| cmp_utf16(&left.order, &right.order))
        .map(|(index, _)| index)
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

#[allow(dead_code)]
/// Walk premise ids and re-derive only the inferences the deleted axioms support.
///
/// `deleted` and `added` are axiom ids. An inference is retracted when one of its premises was
/// deleted, or when that premise is itself an inference already retracted. Surviving inferences
/// stay. Rules fire again only from the added axioms and from facts the retracted cone named.
/// The result matches `saturate` on the same axioms, or this returns `None` and the caller
/// saturates from scratch.
pub struct Maintenance {
    pub inferred: Vec<Value>,
    pub retract: u32,
    pub keep: u32,
    pub rereduce: u32,
}

pub fn maintain<A: ClosureAxiom>(
    axioms: &[A],
    previous: &[Value],
    deleted: &HashSet<String>,
    added: &HashSet<String>,
    subclass_delta: bool,
) -> Option<Maintenance> {
    if axioms.iter().any(|axiom| !axiom.maintained()) {
        return None;
    }
    if deleted.is_empty() && added.is_empty() {
        return Some(Maintenance {
            inferred: previous.to_vec(),
            retract: 0,
            keep: u32::try_from(previous.len()).unwrap_or(u32::MAX),
            rereduce: 0,
        });
    }
    crate::gate::ph("m_start");
    let mut dependents: HashMap<String, Vec<usize>> = HashMap::new();
    for (index, statement) in previous.iter().enumerate() {
        let premises = statement["provenance"]["premiseIds"].as_array()?;
        for premise in premises {
            dependents
                .entry(premise.as_str()?.to_owned())
                .or_default()
                .push(index);
        }
    }
    let mut retracted: HashSet<usize> = HashSet::new();
    let mut queue_ids: Vec<String> = deleted.iter().cloned().collect();
    let mut seen_ids: HashSet<String> = HashSet::new();
    while let Some(id) = queue_ids.pop() {
        if !seen_ids.insert(id.clone()) {
            continue;
        }
        if let Some(children) = dependents.get(&id) {
            for &index in children {
                if retracted.insert(index)
                    && let Some(child) = previous[index]["id"].as_str()
                {
                    queue_ids.push(child.to_owned());
                }
            }
        }
    }
    crate::gate::ph("m_retract_walk");
    let mut hot: HashSet<String> = HashSet::new();
    let mut previous_ids: HashSet<String> = HashSet::new();
    let mut inferred = Vec::new();
    let mut orders: HashMap<String, String> = HashMap::new();
    for (index, statement) in previous.iter().enumerate() {
        if retracted.contains(&index) {
            if let Some(subject) = statement["subject"].as_str() {
                hot.insert(subject.to_owned());
            }
            if let Some(object) = statement["object"].as_str() {
                hot.insert(object.to_owned());
            }
            continue;
        }
        let key = fact_key(
            statement["subject"].as_str()?,
            statement["predicate"].as_str()?,
            &statement["object"],
        );
        let premises = string_list(&statement["provenance"]["premiseIds"])?;
        let order = candidate_order(
            statement["subject"].as_str()?,
            statement["predicate"].as_str()?,
            &statement["object"],
            statement["provenance"]["rule"].as_str()?,
            &premises,
        );
        orders.insert(key, order);
        if let Some(id) = statement["id"].as_str() {
            previous_ids.insert(id.to_owned());
        }
        inferred.push(statement.clone());
    }
    crate::gate::ph("m_previous_scan");
    let keep = u32::try_from(inferred.len()).unwrap_or(u32::MAX);
    let retract = u32::try_from(retracted.len()).unwrap_or(u32::MAX);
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
        facts.push(Fact {
            subject,
            predicate,
            object,
            premise_id: axiom.axiom_id().to_owned(),
        });
    }
    crate::gate::ph("m_axiom_facts");
    for statement in &inferred {
        let subject = statement["subject"].as_str()?.to_owned();
        let predicate = statement["predicate"].as_str()?.to_owned();
        let object = statement["object"].clone();
        let key = fact_key(&subject, &predicate, &object);
        if !known.insert(key) {
            continue;
        }
        facts.push(Fact {
            subject,
            predicate,
            object,
            premise_id: statement["id"].as_str()?.to_owned(),
        });
    }
    crate::gate::ph("m_inferred_facts");
    let mut index = Index {
        subclass_subject: HashMap::new(),
        subclass_object: HashMap::new(),
        type_class: HashMap::new(),
        domains: domain_index(axioms),
        ranges: range_index(axioms),
    };
    for position in 0..facts.len() {
        remember(&mut index, &facts, position);
    }
    crate::gate::ph("m_index");
    let mut candidates = Vec::new();
    for position in 0..facts.len() {
        let fact = &facts[position];
        let object_hot = fact
            .object
            .as_str()
            .is_some_and(|object| hot.contains(object));
        if added.contains(&fact.premise_id) || hot.contains(&fact.subject) || object_hot {
            derive(&facts, &index, position, &known, &mut candidates, false);
        }
    }
    crate::gate::ph("m_derive");
    let mut rereduce = 0u32;
    while let Some(position) = least(&candidates) {
        let candidate = candidates.remove(position);
        if known.contains(&candidate.key) {
            if let Some(existing) = orders.get(&candidate.key)
                && existing != &candidate.order
            {
                let winner_id = inferred.iter().find_map(|statement| {
                    let key = fact_key(
                        statement["subject"].as_str().unwrap_or(""),
                        statement["predicate"].as_str().unwrap_or(""),
                        &statement["object"],
                    );
                    (key == candidate.key)
                        .then(|| statement["id"].as_str().unwrap_or("").to_owned())
                });
                let surviving = winner_id
                    .as_deref()
                    .is_some_and(|id| previous_ids.contains(id));
                let better = cmp_utf16(&candidate.order, existing) == std::cmp::Ordering::Less;
                if surviving && better {
                    return None;
                }
                if !surviving && !better && subclass_delta {
                    // A subclass edit can queue the proof `saturate` keeps after ours.
                    // A data edit does not; the first proof matches a full saturation.
                    return None;
                }
                if !surviving && better {
                    let Some(idx) = inferred.iter().position(|statement| {
                        fact_key(
                            statement["subject"].as_str().unwrap_or(""),
                            statement["predicate"].as_str().unwrap_or(""),
                            &statement["object"],
                        ) == candidate.key
                    }) else {
                        continue;
                    };
                    let old_id = inferred[idx]["id"].as_str()?.to_owned();
                    let cited = inferred.iter().any(|statement| {
                        statement["provenance"]["premiseIds"]
                            .as_array()
                            .is_some_and(|premises| {
                                premises
                                    .iter()
                                    .any(|premise| premise.as_str() == Some(old_id.as_str()))
                            })
                    });
                    if cited {
                        return None;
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
                    inferred[idx] = json!({
                        "graph": {"kind": "DefaultGraph"},
                        "id": id,
                        "object": candidate.object.clone(),
                        "predicate": candidate.predicate,
                        "provenance": {
                            "justificationDigest": digest,
                            "kind": "inferred",
                            "premiseIds": candidate.premises.clone(),
                            "rule": candidate.rule,
                        },
                        "subject": candidate.subject.clone(),
                    });
                    orders.insert(candidate.key.clone(), candidate.order.clone());
                    if let Some(fact) = facts.iter_mut().find(|fact| fact.premise_id == old_id) {
                        fact.premise_id = id;
                    }
                }
            }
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
        orders.insert(candidate.key.clone(), candidate.order);
        known.insert(candidate.key);
        facts.push(Fact {
            subject: statement["subject"].as_str().unwrap_or("").to_owned(),
            predicate: statement["predicate"].as_str().unwrap_or("").to_owned(),
            object: statement["object"].clone(),
            premise_id: id,
        });
        let at = facts.len() - 1;
        remember(&mut index, &facts, at);
        derive(&facts, &index, at, &known, &mut candidates, true);
        inferred.push(statement);
        rereduce += 1;
    }
    Some(Maintenance {
        inferred,
        retract,
        keep,
        rereduce,
    })
}

fn string_list(value: &Value) -> Option<Vec<String>> {
    value
        .as_array()?
        .iter()
        .map(|item| item.as_str().map(str::to_owned))
        .collect()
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
    use super::{maintain, saturate};
    use serde_json::{Value, json};
    use std::collections::HashSet;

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

    fn ids(statements: &[Value]) -> Vec<String> {
        let mut out: Vec<String> = statements
            .iter()
            .map(|item| {
                format!(
                    "{} {} {}",
                    item["id"].as_str().unwrap_or(""),
                    item["subject"].as_str().unwrap_or(""),
                    item["predicate"].as_str().unwrap_or("")
                )
            })
            .collect();
        out.sort();
        out
    }

    #[test]
    fn an_edit_matches_saturation() {
        let base = vec![
            subclass(
                "s1",
                "https://example.invalid/Fun",
                "https://example.invalid/Ent",
            ),
            typed(
                "t1",
                "https://example.invalid/n",
                "https://example.invalid/Fun",
            ),
            domain("d1"),
            label("a1", "https://example.invalid/n", "login"),
        ];
        let previous = saturate(&base).expect("saturate");
        let edited = vec![
            subclass(
                "s1",
                "https://example.invalid/Fun",
                "https://example.invalid/Ent",
            ),
            typed(
                "t1",
                "https://example.invalid/n",
                "https://example.invalid/Fun",
            ),
            domain("d1"),
            label("a2", "https://example.invalid/n", "logon"),
        ];
        let fresh = saturate(&edited).expect("fresh");
        let deleted: HashSet<String> = ["a1".to_owned()].into_iter().collect();
        let added: HashSet<String> = ["a2".to_owned()].into_iter().collect();
        let maintained = maintain(&edited, &previous, &deleted, &added, false).expect("maintain");
        assert_eq!(ids(&maintained.inferred), ids(&fresh));
        let _ = (maintained.retract, maintained.keep, maintained.rereduce);

        let moved = vec![
            subclass(
                "s2",
                "https://example.invalid/Fun",
                "https://example.invalid/Other",
            ),
            typed(
                "t1",
                "https://example.invalid/n",
                "https://example.invalid/Fun",
            ),
            domain("d1"),
            label("a2", "https://example.invalid/n", "logon"),
        ];
        let moved_fresh = saturate(&moved).expect("moved");
        let deleted: HashSet<String> = ["s1".to_owned()].into_iter().collect();
        let added: HashSet<String> = ["s2".to_owned()].into_iter().collect();
        let maintained = maintain(&moved, &fresh, &deleted, &added, true).expect("hierarchy");
        assert_eq!(ids(&maintained.inferred), ids(&moved_fresh));
    }
}
