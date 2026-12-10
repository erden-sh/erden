//! V1 closure saturation for the gate, the same rules `erden-reasoner` uses to type individuals
//! (`subclass-type`, `subclass-transitive`, property domain and object-property range).
//!
//! Inference ids are the sha256 of the rule, the sorted premise ids and the conclusion, so they
//! do not follow saturation order. The winning support is still the least candidate in the
//! reasoner's UTF-16 candidate order, which keeps one deterministic proof for each triple.
//!
//! Returns `None` when an axiom kind is outside this set. The caller then classifies with
//! `erden_reasoner::run` and does not treat the closure as maintainable.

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

/// Inferred statements, each with a stable id and a justification digest of that id.
pub fn saturate(axioms: &[Value]) -> Option<Vec<Value>> {
    for axiom in axioms {
        if !maintained(axiom) {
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

fn derive_all(axioms: &[Value]) -> Vec<Value> {
    let mut facts: Vec<Fact> = Vec::new();
    let mut known: Vec<String> = Vec::new();
    for axiom in axioms {
        let Some((subject, predicate, object)) = atomic(axiom) else {
            continue;
        };
        let key = fact_key(&subject, &predicate, &object);
        if known.iter().any(|item| item == &key) {
            continue;
        }
        known.push(key);
        let id = axiom["id"].as_str().unwrap_or("").to_owned();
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
    let mut queue: Vec<Cand> = Vec::new();
    for index in 0..facts.len() {
        derive(&facts, axioms, index, &known, &mut queue);
    }
    let mut inferred = Vec::new();
    while let Some(position) = least(&queue) {
        let candidate = queue.remove(position);
        if known.iter().any(|item| item == &candidate.key) {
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
        known.push(candidate.key);
        facts.push(Fact {
            subject: statement["subject"].as_str().unwrap_or("").to_owned(),
            predicate: statement["predicate"].as_str().unwrap_or("").to_owned(),
            object: statement["object"].clone(),
            premise_id: id,
        });
        let index = facts.len() - 1;
        derive(&facts, axioms, index, &known, &mut queue);
        inferred.push(statement);
    }
    inferred
}

fn derive(facts: &[Fact], axioms: &[Value], index: usize, known: &[String], queue: &mut Vec<Cand>) {
    let fact = &facts[index];
    let subject = fact.subject.as_str();
    let predicate = fact.predicate.as_str();
    if predicate == RDF_TYPE
        && let Some(class) = fact.object.as_str()
    {
        for right in facts
            .iter()
            .filter(|item| item.predicate == RDFS_SUBCLASS && item.subject == class)
        {
            offer(
                queue,
                known,
                subject,
                RDF_TYPE,
                right.object.clone(),
                "subclass-type",
                vec![fact.premise_id.clone(), right.premise_id.clone()],
            );
        }
    }
    if predicate == RDFS_SUBCLASS {
        for left in facts
            .iter()
            .filter(|item| item.predicate == RDF_TYPE && item.object.as_str() == Some(subject))
        {
            offer(
                queue,
                known,
                &left.subject,
                RDF_TYPE,
                fact.object.clone(),
                "subclass-type",
                vec![left.premise_id.clone(), fact.premise_id.clone()],
            );
        }
        if let Some(middle) = fact.object.as_str() {
            for right in facts
                .iter()
                .filter(|item| item.predicate == RDFS_SUBCLASS && item.subject == middle)
            {
                offer(
                    queue,
                    known,
                    subject,
                    RDFS_SUBCLASS,
                    right.object.clone(),
                    "subclass-transitive",
                    vec![fact.premise_id.clone(), right.premise_id.clone()],
                );
            }
        }
        for left in facts
            .iter()
            .filter(|item| item.predicate == RDFS_SUBCLASS && item.object.as_str() == Some(subject))
        {
            offer(
                queue,
                known,
                &left.subject,
                RDFS_SUBCLASS,
                fact.object.clone(),
                "subclass-transitive",
                vec![left.premise_id.clone(), fact.premise_id.clone()],
            );
        }
    }
    for axiom in axioms {
        if axiom["kind"] != "PropertyDomain" || axiom["domain"]["kind"] != "NamedClass" {
            continue;
        }
        let rule = match axiom["propertyKind"].as_str() {
            Some("ObjectProperty") => "object-property-domain",
            Some("DataProperty") => "data-property-domain",
            _ => continue,
        };
        if axiom["property"].as_str() != Some(predicate) {
            continue;
        }
        let applies = if rule == "object-property-domain" {
            fact.object.is_string()
        } else {
            fact.object.is_object()
        };
        if !applies {
            continue;
        }
        let domain = axiom["domain"]["iri"].clone();
        let axiom_id = axiom["id"].as_str().unwrap_or("").to_owned();
        offer(
            queue,
            known,
            subject,
            RDF_TYPE,
            domain,
            rule,
            vec![axiom_id, fact.premise_id.clone()],
        );
    }
    let Some(object) = fact.object.as_str() else {
        return;
    };
    for axiom in axioms {
        if axiom["kind"] != "PropertyRange" || axiom["propertyKind"] != "ObjectProperty" {
            continue;
        }
        if axiom["property"].as_str() != Some(predicate) {
            continue;
        }
        let axiom_id = axiom["id"].as_str().unwrap_or("").to_owned();
        offer(
            queue,
            known,
            object,
            RDF_TYPE,
            axiom["range"].clone(),
            "object-property-range",
            vec![axiom_id, fact.premise_id.clone()],
        );
    }
}

fn offer(
    queue: &mut Vec<Cand>,
    known: &[String],
    subject: &str,
    predicate: &str,
    object: Value,
    rule: &'static str,
    mut premises: Vec<String>,
) {
    let key = fact_key(subject, predicate, &object);
    if known.iter().any(|item| item == &key) {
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
