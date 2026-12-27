//! Typed semantic axioms for the V1 slice the gate reads.
//!
//! An axiom is a pure function of one asserted triple and the kind of the property it uses. The
//! JSON form the reasoner protocol carries (`to_value`) is rendered only where it is needed: the
//! id of an axiom that was not stored, the request text of an added axiom, or a full request when
//! the gate classifies. Unchanged axioms stay typed.

use std::collections::HashMap;

use serde_json::{Value, json};

use crate::canonical::push_string;
use crate::closure::ClosureAxiom;
use crate::turtle::{Object, RDF_TYPE, Triple};

const RDFS_SUBCLASS: &str = "http://www.w3.org/2000/01/rdf-schema#subClassOf";
const OWL_EQUIVALENT_CLASS: &str = "http://www.w3.org/2002/07/owl#equivalentClass";
const OWL_DISJOINT_WITH: &str = "http://www.w3.org/2002/07/owl#disjointWith";
const RDFS_DOMAIN: &str = "http://www.w3.org/2000/01/rdf-schema#domain";
const RDFS_RANGE: &str = "http://www.w3.org/2000/01/rdf-schema#range";
const RDFS_LABEL: &str = "http://www.w3.org/2000/01/rdf-schema#label";
const RDFS_COMMENT: &str = "http://www.w3.org/2000/01/rdf-schema#comment";
const XSD_STRING: &str = "http://www.w3.org/2001/XMLSchema#string";

pub enum Axiom {
    Declaration {
        entity: &'static str,
        iri: String,
    },
    ClassAssertion {
        class: String,
        individual: String,
    },
    SubClassOf {
        sub: String,
        sup: String,
    },
    PropertyDomain {
        property: String,
        kind: String,
        domain: String,
    },
    PropertyRange {
        property: String,
        kind: String,
        range: String,
    },
    DataPropertyAssertion {
        property: String,
        subject: String,
        lexical: String,
        datatype: String,
        language: Option<String>,
    },
    ObjectPropertyAssertion {
        property: String,
        subject: String,
        object: String,
    },
    /// `EquivalentClasses` or `DisjointClasses` of two named classes, in the check's order.
    ClassRelation {
        kind: &'static str,
        classes: [String; 2],
    },
    /// A named class under, equivalent to, or disjoint with an object restriction written as a
    /// blank node: `SubClassOf`, `EquivalentClasses` or `DisjointClasses`.
    Restricted {
        kind: &'static str,
        class: String,
        restriction: Restriction,
    },
    /// An annotation: an IRI value (`lexical` is the IRI, `datatype` empty) or a string literal.
    AnnotationAssertion {
        property: String,
        subject: String,
        lexical: String,
        datatype: String,
        language: Option<String>,
    },
}

/// `ObjectSomeValuesFrom` or `ObjectAllValuesFrom` over a named object property and class.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Restriction {
    pub kind: &'static str,
    pub property: String,
    pub filler: String,
}

impl Restriction {
    fn write_json(&self, out: &mut String) {
        out.push_str("{\"filler\":{\"iri\":");
        push_string(out, &self.filler);
        out.push_str(",\"kind\":\"NamedClass\"},\"kind\":");
        push_string(out, self.kind);
        out.push_str(",\"property\":");
        push_string(out, &self.property);
        out.push('}');
    }

    fn to_value(&self) -> Value {
        json!({
            "kind": self.kind,
            "property": self.property,
            "filler": {"kind": "NamedClass", "iri": self.filler},
        })
    }
}

const OWL: &str = "http://www.w3.org/2002/07/owl#";

/// The restrictions of `triples`, by blank label, as the check reads them: a blank node used once,
/// as the object of `rdfs:subClassOf`, `owl:equivalentClass` or `owl:disjointWith` on a named
/// class, that says `owl:onProperty` a declared object property and `owl:someValuesFrom` or
/// `owl:allValuesFrom` a named class, optionally typed `owl:Restriction`, and nothing else. Any
/// other blank node is refused.
pub fn restrictions(
    triples: &[Triple],
    kinds: &HashMap<String, String>,
) -> Result<HashMap<String, Restriction>, String> {
    let refuse = || {
        "this gate reads blank nodes only as someValuesFrom or allValuesFrom restrictions"
            .to_owned()
    };
    let mut uses: HashMap<&str, usize> = HashMap::new();
    let mut statements: HashMap<&str, Vec<&Triple>> = HashMap::new();
    for triple in triples {
        if let Object::Blank(label) = &triple.object {
            let root = matches!(triple.subject, Object::Iri(_))
                && [RDFS_SUBCLASS, OWL_EQUIVALENT_CLASS, OWL_DISJOINT_WITH]
                    .contains(&triple.predicate.as_str());
            if !root {
                return Err(refuse());
            }
            *uses.entry(label).or_default() += 1;
        }
        if let Object::Blank(label) = &triple.subject {
            statements.entry(label).or_default().push(triple);
        }
    }
    let mut found = HashMap::new();
    for (label, items) in &statements {
        if uses.get(label) != Some(&1) {
            return Err(refuse());
        }
        let mut property = None;
        let mut filler = None;
        for triple in items {
            let value = match &triple.object {
                Object::Iri(iri) => iri.as_str(),
                _ => return Err(refuse()),
            };
            match triple.predicate.strip_prefix(OWL) {
                _ if triple.predicate == RDF_TYPE && value == format!("{OWL}Restriction") => {}
                Some("onProperty") if property.is_none() => property = Some(value),
                Some(kind @ ("someValuesFrom" | "allValuesFrom")) if filler.is_none() => {
                    filler = Some((kind, value));
                }
                _ => return Err(refuse()),
            }
        }
        let (Some(property), Some((kind, filler))) = (property, filler) else {
            return Err(refuse());
        };
        if kinds.get(property).map(String::as_str) != Some("ObjectProperty")
            || (reserved(filler) && filler != OWL_THING)
        {
            return Err(refuse());
        }
        found.insert(
            (*label).to_owned(),
            Restriction {
                kind: if kind == "someValuesFrom" {
                    "ObjectSomeValuesFrom"
                } else {
                    "ObjectAllValuesFrom"
                },
                property: property.to_owned(),
                filler: filler.to_owned(),
            },
        );
    }
    if uses.keys().any(|label| !found.contains_key(*label)) {
        return Err(refuse());
    }
    Ok(found)
}

impl Axiom {
    /// The axiom of a triple whose object is the restriction `restriction`.
    pub fn restricted(triple: &Triple, restriction: &Restriction) -> Result<Self, String> {
        Ok(Self::Restricted {
            kind: match triple.predicate.as_str() {
                RDFS_SUBCLASS => "SubClassOf",
                OWL_EQUIVALENT_CLASS => "EquivalentClasses",
                _ => "DisjointClasses",
            },
            class: iri(&triple.subject, "a restricted class")?,
            restriction: restriction.clone(),
        })
    }

    /// Every IRI the axiom names, in any position, except a literal's datatype.
    pub fn iris(&self) -> Vec<&str> {
        match self {
            Self::Declaration { iri, .. } => vec![iri],
            Self::ClassAssertion { class, individual } => vec![class, individual],
            Self::SubClassOf { sub, sup } => vec![sub, sup],
            Self::ClassRelation { classes, .. } => vec![&classes[0], &classes[1]],
            Self::Restricted {
                class, restriction, ..
            } => vec![class, &restriction.property, &restriction.filler],
            Self::PropertyDomain {
                property, domain, ..
            } => vec![property, domain],
            Self::PropertyRange {
                property, range, ..
            } => vec![property, range],
            Self::DataPropertyAssertion {
                property, subject, ..
            } => vec![property, subject],
            Self::ObjectPropertyAssertion {
                property,
                subject,
                object,
            } => vec![property, subject, object],
            Self::AnnotationAssertion {
                property,
                subject,
                lexical,
                datatype,
                ..
            } => {
                if datatype.is_empty() {
                    vec![property, subject, lexical]
                } else {
                    vec![property, subject]
                }
            }
        }
    }

    /// Append the canonical JSON of this axiom with its `id` and `provenance`: the same bytes as
    /// `canonical` of the value `to_value` gives plus those two keys, without building a value.
    /// Keys are written in UTF-16 order.
    pub fn write_json(&self, out: &mut String, id: &str, source_id: &str, source_digest: &str) {
        const GRAPH: &str = "\"graph\":{\"kind\":\"DefaultGraph\"},";
        let head = |out: &mut String| {
            out.push_str("\"id\":");
            push_string(out, id);
            out.push(',');
        };
        let provenance = |out: &mut String| {
            out.push_str("\"provenance\":{\"locator\":");
            let mut locator = String::with_capacity(16 + source_id.len() + id.len());
            locator.push_str("erden-source:");
            locator.push_str(source_id);
            locator.push('#');
            locator.push_str(id);
            push_string(out, &locator);
            out.push_str(",\"sourceDigest\":");
            push_string(out, source_digest);
            out.push_str(",\"sourceId\":");
            push_string(out, source_id);
            out.push_str(",\"status\":\"available\"}");
        };
        let field = |out: &mut String, key: &str, value: &str| {
            out.push('"');
            out.push_str(key);
            out.push_str("\":");
            push_string(out, value);
            out.push(',');
        };
        let class = |out: &mut String, key: &str, iri: &str| {
            out.push('"');
            out.push_str(key);
            out.push_str("\":{\"iri\":");
            push_string(out, iri);
            out.push_str(",\"kind\":\"NamedClass\"},");
        };
        out.push('{');
        match self {
            Self::Declaration { entity, iri } => {
                field(out, "entityKind", entity);
                out.push_str(GRAPH);
                head(out);
                field(out, "iri", iri);
                out.push_str("\"kind\":\"Declaration\",");
                provenance(out);
            }
            Self::ClassAssertion {
                class: owner,
                individual,
            } => {
                class(out, "classExpression", owner);
                out.push_str(GRAPH);
                head(out);
                field(out, "individual", individual);
                out.push_str("\"kind\":\"ClassAssertion\",");
                provenance(out);
            }
            Self::ClassRelation { kind, classes } => {
                out.push_str("\"classes\":[");
                for (index, iri) in classes.iter().enumerate() {
                    if index > 0 {
                        out.push(',');
                    }
                    out.push_str("{\"iri\":");
                    push_string(out, iri);
                    out.push_str(",\"kind\":\"NamedClass\"}");
                }
                out.push_str("],");
                out.push_str(GRAPH);
                head(out);
                field(out, "kind", kind);
                provenance(out);
            }
            Self::Restricted {
                kind,
                class: named,
                restriction,
            } => {
                let named_json = |out: &mut String| {
                    out.push_str("{\"iri\":");
                    push_string(out, named);
                    out.push_str(",\"kind\":\"NamedClass\"}");
                };
                if *kind == "SubClassOf" {
                    out.push_str(GRAPH);
                    head(out);
                    out.push_str("\"kind\":\"SubClassOf\",");
                    provenance(out);
                    out.push_str(",\"subClass\":");
                    named_json(out);
                    out.push_str(",\"superClass\":");
                    restriction.write_json(out);
                } else {
                    // A named class's key sorts before a restriction's: `{"kind":"N…` < `{"kind":"O…`.
                    out.push_str("\"classes\":[");
                    named_json(out);
                    out.push(',');
                    restriction.write_json(out);
                    out.push_str("],");
                    out.push_str(GRAPH);
                    head(out);
                    field(out, "kind", kind);
                    provenance(out);
                }
            }
            Self::SubClassOf { sub, sup } => {
                out.push_str(GRAPH);
                head(out);
                out.push_str("\"kind\":\"SubClassOf\",");
                provenance(out);
                out.push(',');
                class(out, "subClass", sub);
                class(out, "superClass", sup);
                out.pop();
            }
            Self::PropertyDomain {
                property,
                kind,
                domain,
            } => {
                class(out, "domain", domain);
                out.push_str(GRAPH);
                head(out);
                out.push_str("\"kind\":\"PropertyDomain\",");
                field(out, "property", property);
                field(out, "propertyKind", kind);
                provenance(out);
            }
            Self::PropertyRange {
                property,
                kind,
                range,
            } => {
                out.push_str(GRAPH);
                head(out);
                out.push_str("\"kind\":\"PropertyRange\",");
                field(out, "property", property);
                field(out, "propertyKind", kind);
                provenance(out);
                out.push(',');
                field(out, "range", range);
                out.pop();
            }
            Self::DataPropertyAssertion {
                property,
                subject,
                lexical,
                datatype,
                language,
            } => {
                out.push_str(GRAPH);
                head(out);
                out.push_str("\"kind\":\"DataPropertyAssertion\",");
                field(out, "property", property);
                provenance(out);
                out.push(',');
                field(out, "subject", subject);
                out.push_str("\"value\":{");
                field(out, "datatype", datatype);
                out.push_str("\"kind\":\"Literal\",\"language\":");
                match language {
                    Some(language) => push_string(out, language),
                    None => out.push_str("null"),
                }
                out.push_str(",\"lexicalForm\":");
                push_string(out, lexical);
                out.push('}');
            }
            Self::ObjectPropertyAssertion {
                property,
                subject,
                object,
            } => {
                out.push_str(GRAPH);
                head(out);
                out.push_str("\"kind\":\"ObjectPropertyAssertion\",");
                field(out, "object", object);
                field(out, "property", property);
                provenance(out);
                out.push(',');
                field(out, "subject", subject);
                out.pop();
            }
            Self::AnnotationAssertion {
                property,
                subject,
                lexical,
                datatype,
                language,
            } => {
                out.push_str(GRAPH);
                head(out);
                out.push_str("\"kind\":\"AnnotationAssertion\",");
                field(out, "property", property);
                provenance(out);
                out.push(',');
                field(out, "subject", subject);
                out.push_str("\"value\":");
                if datatype.is_empty() {
                    push_string(out, lexical);
                } else {
                    out.push('{');
                    field(out, "datatype", datatype);
                    out.push_str("\"kind\":\"Literal\",\"language\":");
                    match language {
                        Some(language) => push_string(out, language),
                        None => out.push_str("null"),
                    }
                    out.push_str(",\"lexicalForm\":");
                    push_string(out, lexical);
                    out.push('}');
                }
            }
        }
        out.push('}');
    }
}

/// An axiom and its stable id.
pub struct Ax {
    pub id: String,
    pub axiom: Axiom,
}

impl Axiom {
    /// The semantic axiom of `triple`, or None for a statement the check accepts outside the
    /// reasoner request: an undeclared predicate outside the RDF, RDFS, OWL and XSD namespaces
    /// (read as an annotation property, with a warning), or `rdfs:seeAlso`/`owl:versionIRI`, each
    /// with an IRI or literal value. The message is the gate's refusal text.
    pub fn of(triple: &Triple, kinds: &HashMap<String, String>) -> Result<Option<Self>, String> {
        if accepted(triple, kinds) {
            return Ok(None);
        }
        Self::reasoned(triple, kinds).map(Some)
    }

    fn reasoned(triple: &Triple, kinds: &HashMap<String, String>) -> Result<Self, String> {
        let predicate = triple.predicate.as_str();
        if predicate == RDF_TYPE {
            let object = iri(&triple.object, "a type")?;
            if let Some(entity) = entity_kind(&object) {
                return Ok(Self::Declaration {
                    entity,
                    iri: iri(&triple.subject, "a declaration")?,
                });
            }
            if reserved(&object) && object != OWL_THING {
                return Err(format!(
                    "this gate does not read the reserved type {object}"
                ));
            }
            return Ok(Self::ClassAssertion {
                class: object,
                individual: iri(&triple.subject, "a class assertion")?,
            });
        }
        if predicate == RDFS_SUBCLASS {
            return Ok(Self::SubClassOf {
                sub: iri(&triple.subject, "a subclass")?,
                sup: iri(&triple.object, "a superclass")?,
            });
        }
        if predicate == OWL_EQUIVALENT_CLASS || predicate == OWL_DISJOINT_WITH {
            let mut classes = [
                iri(&triple.subject, "an equivalent or disjoint class")?,
                iri(&triple.object, "an equivalent or disjoint class")?,
            ];
            // The check orders the classes by their expression key, the JSON of a named class.
            // JavaScript order (UTF-16 code units), as everywhere the check sorts strings.
            classes.sort_by(|left, right| {
                crate::canonical::cmp_utf16(
                    &serde_json::to_string(left).unwrap_or_default(),
                    &serde_json::to_string(right).unwrap_or_default(),
                )
            });
            return Ok(Self::ClassRelation {
                kind: if predicate == OWL_EQUIVALENT_CLASS {
                    "EquivalentClasses"
                } else {
                    "DisjointClasses"
                },
                classes,
            });
        }
        if predicate == RDFS_DOMAIN {
            let property = iri(&triple.subject, "a domain")?;
            let kind = kinds
                .get(&property)
                .ok_or_else(|| format!("rdfs:domain on an untyped property {property}"))?
                .clone();
            if kind == "AnnotationProperty" {
                return Err(format!("this gate does not read a domain of {property}"));
            }
            return Ok(Self::PropertyDomain {
                domain: iri(&triple.object, "a domain class")?,
                property,
                kind,
            });
        }
        if predicate == RDFS_RANGE {
            let property = iri(&triple.subject, "a range")?;
            let kind = kinds
                .get(&property)
                .ok_or_else(|| format!("rdfs:range on an untyped property {property}"))?
                .clone();
            if kind == "AnnotationProperty" {
                return Err(format!("this gate does not read a range of {property}"));
            }
            return Ok(Self::PropertyRange {
                range: iri(&triple.object, "a range")?,
                property,
                kind,
            });
        }
        let builtin = predicate == RDFS_LABEL || predicate == RDFS_COMMENT;
        let property_kind = if builtin {
            if kinds
                .get(predicate)
                .is_some_and(|kind| kind != "AnnotationProperty")
            {
                return Err(format!("{predicate} is declared as a logical property"));
            }
            "AnnotationProperty"
        } else {
            kinds
                .get(predicate)
                .ok_or_else(|| format!("this gate does not read predicate {predicate}"))?
        };
        if property_kind == "AnnotationProperty" {
            let subject = iri(&triple.subject, "an annotation subject")?;
            return Ok(match &triple.object {
                Object::Iri(value) => Self::AnnotationAssertion {
                    property: predicate.to_owned(),
                    subject,
                    lexical: value.clone(),
                    datatype: String::new(),
                    language: None,
                },
                Object::Literal {
                    lexical,
                    datatype,
                    language,
                } if datatype == XSD_STRING || language.is_some() => Self::AnnotationAssertion {
                    property: predicate.to_owned(),
                    subject,
                    lexical: lexical.clone(),
                    datatype: datatype.clone(),
                    language: language.clone(),
                },
                _ => {
                    return Err(
                        "this gate reads annotation values that are IRIs or strings".to_owned()
                    );
                }
            });
        }
        if property_kind == "DataProperty" {
            let Object::Literal {
                lexical,
                datatype,
                language,
            } = &triple.object
            else {
                return Err("a data property value must be a literal".to_owned());
            };
            return Ok(Self::DataPropertyAssertion {
                property: predicate.to_owned(),
                subject: iri(&triple.subject, "a data assertion")?,
                lexical: lexical.clone(),
                datatype: datatype.clone(),
                language: language.clone(),
            });
        }
        if property_kind == "ObjectProperty" {
            return Ok(Self::ObjectPropertyAssertion {
                property: predicate.to_owned(),
                subject: iri(&triple.subject, "an object assertion")?,
                object: iri(&triple.object, "an object assertion")?,
            });
        }
        Err(format!(
            "this gate does not assert {property_kind} properties"
        ))
    }

    pub fn kind(&self) -> &'static str {
        match self {
            Self::Declaration { .. } => "Declaration",
            Self::ClassAssertion { .. } => "ClassAssertion",
            Self::SubClassOf { .. } => "SubClassOf",
            Self::ClassRelation { kind, .. } | Self::Restricted { kind, .. } => kind,
            Self::PropertyDomain { .. } => "PropertyDomain",
            Self::PropertyRange { .. } => "PropertyRange",
            Self::DataPropertyAssertion { .. } => "DataPropertyAssertion",
            Self::ObjectPropertyAssertion { .. } => "ObjectPropertyAssertion",
            Self::AnnotationAssertion { .. } => "AnnotationAssertion",
        }
    }

    /// The semantic axiom object of the reasoner protocol, without id or provenance.
    pub fn to_value(&self) -> Value {
        let graph = json!({"kind": "DefaultGraph"});
        match self {
            Self::Declaration { entity, iri } => json!({
                "kind": "Declaration",
                "graph": graph,
                "entityKind": entity,
                "iri": iri,
            }),
            Self::ClassAssertion { class, individual } => json!({
                "kind": "ClassAssertion",
                "graph": graph,
                "classExpression": {"kind": "NamedClass", "iri": class},
                "individual": individual,
            }),
            Self::SubClassOf { sub, sup } => json!({
                "kind": "SubClassOf",
                "graph": graph,
                "subClass": {"kind": "NamedClass", "iri": sub},
                "superClass": {"kind": "NamedClass", "iri": sup},
            }),
            Self::ClassRelation { kind, classes } => json!({
                "kind": kind,
                "graph": graph,
                "classes": [
                    {"kind": "NamedClass", "iri": classes[0]},
                    {"kind": "NamedClass", "iri": classes[1]},
                ],
            }),
            Self::Restricted {
                kind,
                class,
                restriction,
            } => {
                let named = json!({"kind": "NamedClass", "iri": class});
                if *kind == "SubClassOf" {
                    json!({
                        "kind": kind,
                        "graph": graph,
                        "subClass": named,
                        "superClass": restriction.to_value(),
                    })
                } else {
                    json!({
                        "kind": kind,
                        "graph": graph,
                        "classes": [named, restriction.to_value()],
                    })
                }
            }
            Self::PropertyDomain {
                property,
                kind,
                domain,
            } => json!({
                "kind": "PropertyDomain",
                "graph": graph,
                "property": property,
                "propertyKind": kind,
                "domain": {"kind": "NamedClass", "iri": domain},
            }),
            Self::PropertyRange {
                property,
                kind,
                range,
            } => json!({
                "kind": "PropertyRange",
                "graph": graph,
                "property": property,
                "propertyKind": kind,
                "range": range,
            }),
            Self::DataPropertyAssertion {
                property, subject, ..
            } => json!({
                "kind": "DataPropertyAssertion",
                "graph": graph,
                "property": property,
                "subject": subject,
                "value": self.literal_value(),
            }),
            Self::ObjectPropertyAssertion {
                property,
                subject,
                object,
            } => json!({
                "kind": "ObjectPropertyAssertion",
                "graph": graph,
                "property": property,
                "subject": subject,
                "object": object,
            }),
            Self::AnnotationAssertion {
                property, subject, ..
            } => json!({
                "kind": "AnnotationAssertion",
                "graph": graph,
                "property": property,
                "subject": subject,
                "value": self.literal_value(),
            }),
        }
    }

    /// The value of a data or annotation assertion: a literal object, or an annotation's IRI.
    fn literal_value(&self) -> Value {
        let (Self::DataPropertyAssertion {
            lexical,
            datatype,
            language,
            ..
        }
        | Self::AnnotationAssertion {
            lexical,
            datatype,
            language,
            ..
        }) = self
        else {
            return Value::Null;
        };
        if datatype.is_empty() {
            return Value::String(lexical.clone());
        }
        json!({
            "kind": "Literal",
            "lexicalForm": lexical,
            "datatype": datatype,
            "language": language.clone().map(Value::String).unwrap_or(Value::Null),
        })
    }
}

impl ClosureAxiom for Ax {
    fn axiom_id(&self) -> &str {
        &self.id
    }

    fn atomic(&self) -> Option<(String, String, Value)> {
        match &self.axiom {
            Axiom::SubClassOf { sub, sup } => Some((
                sub.clone(),
                RDFS_SUBCLASS.to_owned(),
                Value::String(sup.clone()),
            )),
            Axiom::ClassAssertion { class, individual } => Some((
                individual.clone(),
                RDF_TYPE.to_owned(),
                Value::String(class.clone()),
            )),
            Axiom::ObjectPropertyAssertion {
                property,
                subject,
                object,
            } => Some((
                subject.clone(),
                property.clone(),
                Value::String(object.clone()),
            )),
            Axiom::DataPropertyAssertion {
                property, subject, ..
            }
            | Axiom::AnnotationAssertion {
                property, subject, ..
            } => Some((
                subject.clone(),
                property.clone(),
                self.axiom.literal_value(),
            )),
            _ => None,
        }
    }

    fn domain_parts(&self) -> Option<(&str, &str, Value)> {
        match &self.axiom {
            Axiom::PropertyDomain {
                property,
                kind,
                domain,
            } => Some((property, kind, Value::String(domain.clone()))),
            _ => None,
        }
    }

    fn range_parts(&self) -> Option<(&str, &str, Value)> {
        match &self.axiom {
            Axiom::PropertyRange {
                property,
                kind,
                range,
            } => Some((property, kind, Value::String(range.clone()))),
            _ => None,
        }
    }

    fn maintained(&self) -> bool {
        match &self.axiom {
            Axiom::PropertyRange { kind, .. } => kind == "ObjectProperty" || kind == "DataProperty",
            // The local rules do not reason over equivalence or disjointness: the reasoner does.
            Axiom::ClassRelation { .. } | Axiom::Restricted { .. } => false,
            _ => true,
        }
    }
}

fn iri(term: &Object, role: &str) -> Result<String, String> {
    match term {
        Object::Iri(value) => Ok(value.clone()),
        _ => Err(format!("{role} must be an IRI in this gate")),
    }
}

const OWL_THING: &str = "http://www.w3.org/2002/07/owl#Thing";
const RDFS_SEE_ALSO: &str = "http://www.w3.org/2000/01/rdf-schema#seeAlso";
const OWL_VERSION_IRI: &str = "http://www.w3.org/2002/07/owl#versionIRI";

/// The namespaces the check reserves (its profile partition's `isReserved`).
pub fn reserved(iri: &str) -> bool {
    [
        "http://www.w3.org/2002/07/owl#",
        "http://www.w3.org/2000/01/rdf-schema#",
        "http://www.w3.org/1999/02/22-rdf-syntax-ns#",
        "http://www.w3.org/2001/XMLSchema#",
    ]
    .iter()
    .any(|namespace| iri.starts_with(namespace))
}

/// The partition group and construct of a statement the check lists, in `outsideProfile: report`
/// mode, instead of reasoning over it: ontology-header and deprecation annotations with an IRI or
/// literal value, and `owl:imports`, `owl:sameAs` and `owl:differentFrom` of an IRI. Other
/// statements outside the profile are refused.
pub fn reported(triple: &Triple) -> Option<(&'static str, &'static str)> {
    if !matches!(triple.subject, Object::Iri(_)) {
        return None;
    }
    let construct = match triple.predicate.as_str() {
        "http://www.w3.org/2002/07/owl#versionInfo" => "owl:versionInfo",
        "http://www.w3.org/2002/07/owl#priorVersion" => "owl:priorVersion",
        "http://www.w3.org/2002/07/owl#backwardCompatibleWith" => "owl:backwardCompatibleWith",
        "http://www.w3.org/2002/07/owl#incompatibleWith" => "owl:incompatibleWith",
        "http://www.w3.org/2002/07/owl#deprecated" => "owl:deprecated",
        "http://www.w3.org/2000/01/rdf-schema#isDefinedBy" => "rdfs:isDefinedBy",
        "http://www.w3.org/2002/07/owl#imports" => {
            return matches!(triple.object, Object::Iri(_))
                .then_some(("unreasoned", "owl:imports"));
        }
        "http://www.w3.org/2002/07/owl#sameAs" => {
            return matches!(triple.object, Object::Iri(_)).then_some(("unreasoned", "owl:sameAs"));
        }
        "http://www.w3.org/2002/07/owl#differentFrom" => {
            return matches!(triple.object, Object::Iri(_))
                .then_some(("unreasoned", "owl:differentFrom"));
        }
        _ => return None,
    };
    (!matches!(triple.object, Object::Blank(_))).then_some(("annotation", construct))
}

/// Whether the check accepts `triple` outside the reasoner request (see `Axiom::of`).
pub fn accepted(triple: &Triple, kinds: &HashMap<String, String>) -> bool {
    let predicate = triple.predicate.as_str();
    if !matches!(triple.subject, Object::Iri(_)) || matches!(triple.object, Object::Blank(_)) {
        return false;
    }
    if predicate == RDFS_SEE_ALSO || predicate == OWL_VERSION_IRI {
        return true;
    }
    !kinds.contains_key(predicate) && !reserved(predicate)
}

/// Whether `triple` is an undeclared predicate read as an annotation property, which the check
/// reports with a warning.
pub fn undeclared(triple: &Triple, kinds: &HashMap<String, String>) -> bool {
    accepted(triple, kinds)
        && triple.predicate != RDFS_SEE_ALSO
        && triple.predicate != OWL_VERSION_IRI
}

fn entity_kind(iri: &str) -> Option<&'static str> {
    match iri {
        "http://www.w3.org/2002/07/owl#Ontology" => Some("Ontology"),
        "http://www.w3.org/2002/07/owl#Class" | "http://www.w3.org/2000/01/rdf-schema#Class" => {
            Some("Class")
        }
        "http://www.w3.org/2002/07/owl#ObjectProperty" => Some("ObjectProperty"),
        "http://www.w3.org/2002/07/owl#DatatypeProperty" => Some("DataProperty"),
        "http://www.w3.org/2002/07/owl#AnnotationProperty" => Some("AnnotationProperty"),
        "http://www.w3.org/2002/07/owl#NamedIndividual" => Some("NamedIndividual"),
        "http://www.w3.org/2000/01/rdf-schema#Datatype" => Some("Datatype"),
        _ => None,
    }
}
