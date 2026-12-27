//! The SHACL constructs the bundled engine cannot run, found before it runs, as the check finds
//! them (`findUnsupportedShaclConstructs`): `sh:js`, a constraint component the shapes declare
//! with a SHACL-JS validator, `owl:imports` and `sh:entailment`. A shapes graph with one is
//! refused as a whole: the report names each statement and where it is written, and no shape runs.

use std::collections::BTreeSet;

use serde_json::{Value, json};

use crate::canonical::cmp_utf16;
use crate::turtle::{Object, Triple};

const SHACL: &str = "http://www.w3.org/ns/shacl#";
const OWL_IMPORTS: &str = "http://www.w3.org/2002/07/owl#imports";
const RDF_TYPE: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#type";
const RDFS_SUBCLASS: &str = "http://www.w3.org/2000/01/rdf-schema#subClassOf";
const ENGINE: &str = "the bundled SHACL engine (erden-shacl 0.1.0+purrdf.3.0.1)";
const VALIDATORS: [&str; 3] = ["validator", "nodeValidator", "propertyValidator"];

/// One statement the engine cannot run.
pub struct Unsupported<'a> {
    pub kind: &'static str,
    pub shape: Option<String>,
    pub construct: String,
    pub message: String,
    pub statement: &'a Triple,
}

fn sh(name: &str) -> String {
    format!("{SHACL}{name}")
}

fn local_name(value: &str) -> String {
    match value.strip_prefix(SHACL) {
        Some(name) => format!("sh:{name}"),
        None => format!("<{value}>"),
    }
}

fn value(term: &Object) -> &str {
    match term {
        Object::Iri(iri) => iri,
        Object::Blank(label) => label,
        Object::Literal { lexical, .. } => lexical,
    }
}

struct Graph<'a> {
    triples: Vec<&'a Triple>,
}

impl<'a> Graph<'a> {
    fn new(triples: &'a [Triple]) -> Self {
        let mut seen = BTreeSet::new();
        let triples = triples
            .iter()
            .filter(|triple| seen.insert(crate::gate::quad_key(triple)))
            .collect();
        Self { triples }
    }

    fn matching(
        &self,
        subject: Option<&Object>,
        predicate: Option<&str>,
        object: Option<&Object>,
    ) -> std::vec::IntoIter<&'a Triple> {
        self.triples
            .iter()
            .copied()
            .filter(|triple| {
                subject.is_none_or(|term| &triple.subject == term)
                    && predicate.is_none_or(|name| triple.predicate == name)
                    && object.is_none_or(|term| &triple.object == term)
            })
            .collect::<Vec<_>>()
            .into_iter()
    }

    fn any(&self, subject: &Object, predicate: &str) -> bool {
        self.matching(Some(subject), Some(predicate), None)
            .next()
            .is_some()
    }

    /// The named shape a statement's subject belongs to, following `sh:property` up from an
    /// anonymous property shape.
    fn owner(&self, subject: &Object) -> Option<String> {
        let property = sh("property");
        let mut current = subject.clone();
        let mut seen: Vec<Object> = Vec::new();
        while matches!(current, Object::Blank(_)) && !seen.contains(&current) {
            seen.push(current.clone());
            current = self
                .matching(None, Some(&property), Some(&current))
                .next()?
                .subject
                .clone();
        }
        match current {
            Object::Iri(iri) => Some(iri),
            _ => None,
        }
    }

    fn component_classes(&self) -> Vec<Object> {
        let mut found = vec![Object::Iri(sh("ConstraintComponent"))];
        let mut pending = found.clone();
        while let Some(parent) = pending.pop() {
            for triple in self.matching(None, Some(RDFS_SUBCLASS), Some(&parent)) {
                if !found.contains(&triple.subject) {
                    found.push(triple.subject.clone());
                    pending.push(triple.subject.clone());
                }
            }
        }
        found
    }

    fn has_javascript_validator(&self, component: &Object) -> bool {
        let js = Object::Iri(sh("JSValidator"));
        VALIDATORS.iter().any(|name| {
            self.matching(Some(component), Some(&sh(name)), None)
                .any(|triple| {
                    self.matching(Some(&triple.object), Some(RDF_TYPE), Some(&js))
                        .next()
                        .is_some()
                        || self.any(&triple.object, &sh("jsFunctionName"))
                })
        })
    }

    fn validator_description(&self, component: &Object) -> String {
        let mut parts = Vec::new();
        for name in VALIDATORS {
            for triple in self.matching(Some(component), Some(&sh(name)), None) {
                let types: Vec<String> = self
                    .matching(Some(&triple.object), Some(RDF_TYPE), None)
                    .map(|item| local_name(value(&item.object)))
                    .collect();
                let described = if !types.is_empty() {
                    types.join(", ")
                } else if self.any(&triple.object, &sh("ask")) {
                    "a SPARQL ASK query".to_owned()
                } else if self.any(&triple.object, &sh("select")) {
                    "a SPARQL SELECT query".to_owned()
                } else {
                    "a validator".to_owned()
                };
                parts.push(format!("{described} via sh:{name}"));
            }
        }
        if parts.is_empty() {
            return "no validator".to_owned();
        }
        parts.sort_by(|left, right| cmp_utf16(left, right));
        parts.join("; ")
    }
}

/// The SHACL-SPARQL and SHACL-AF constructs the engine runs but this gate does not report as
/// the check does: SPARQL constraints, declared constraint components, custom targets and node
/// expressions. A shapes graph with one is left to the check.
pub fn beyond_core(shapes: &[Triple]) -> Option<&'static str> {
    const PREDICATES: [(&str, &str); 9] = [
        ("sparql", "a SHACL-SPARQL constraint"),
        ("expression", "a node expression"),
        ("target", "a custom target"),
        ("select", "a SPARQL query"),
        ("ask", "a SPARQL query"),
        ("parameter", "a declared constraint component"),
        ("validator", "a declared constraint component"),
        ("nodeValidator", "a declared constraint component"),
        ("propertyValidator", "a declared constraint component"),
    ];
    shapes.iter().find_map(|triple| {
        let name = triple.predicate.strip_prefix(SHACL)?;
        PREDICATES
            .iter()
            .find(|(predicate, _)| *predicate == name)
            .map(|(_, what)| *what)
    })
}

/// Every statement of `shapes` the bundled engine cannot run. Empty for SHACL Core.
pub fn find(shapes: &[Triple]) -> Vec<Unsupported<'_>> {
    let graph = Graph::new(shapes);
    let mut found = Vec::new();
    let js = sh("js");
    for statement in graph.matching(None, Some(&js), None) {
        found.push(Unsupported {
            kind: "js-constraint",
            shape: graph.owner(&statement.subject),
            construct: sh("JSConstraintComponent"),
            message: format!("uses a SHACL-JS constraint (sh:js), which {ENGINE} cannot run"),
            statement,
        });
    }
    let mut components: Vec<Object> = Vec::new();
    for class in graph.component_classes() {
        for triple in graph.matching(None, Some(RDF_TYPE), Some(&class)) {
            let in_shacl = matches!(&triple.subject, Object::Iri(iri) if iri.starts_with(SHACL));
            if !in_shacl && !components.contains(&triple.subject) {
                components.push(triple.subject.clone());
            }
        }
    }
    for component in &components {
        if !graph.has_javascript_validator(component) {
            continue;
        }
        let validators = graph.validator_description(component);
        let parameters: Vec<String> = graph
            .matching(Some(component), Some(&sh("parameter")), None)
            .flat_map(|item| graph.matching(Some(&item.object), Some(&sh("path")), None))
            .filter_map(|path| match &path.object {
                Object::Iri(iri) => Some(iri.clone()),
                _ => None,
            })
            .collect();
        let (construct, named) = match component {
            Object::Iri(iri) => (
                iri.clone(),
                format!("the constraint component {}", local_name(iri)),
            ),
            _ => (
                sh("ConstraintComponent"),
                "an anonymous constraint component".to_owned(),
            ),
        };
        for parameter in parameters {
            for statement in graph.matching(None, Some(&parameter), None) {
                found.push(Unsupported {
                    kind: "constraint-component",
                    shape: graph.owner(&statement.subject),
                    construct: construct.clone(),
                    message: format!(
                        "uses {}, a parameter of {named} that the shapes declare with {validators}; {ENGINE} has no JavaScript engine, so it cannot run a SHACL-JS validator",
                        local_name(&parameter)
                    ),
                    statement,
                });
            }
        }
    }
    for statement in graph.matching(None, Some(OWL_IMPORTS), None) {
        found.push(Unsupported {
            kind: "owl-imports",
            shape: None,
            construct: OWL_IMPORTS.to_owned(),
            message: format!(
                "imports {} (owl:imports), which {ENGINE} cannot load; Erden never fetches imports, and the shapes of the project's dependencies are already checked",
                value(&statement.object)
            ),
            statement,
        });
    }
    for statement in graph.matching(None, Some(&sh("entailment")), None) {
        found.push(Unsupported {
            kind: "entailment",
            shape: None,
            construct: sh("entailment"),
            message: format!(
                "asks for the entailment regime {} (sh:entailment), which {ENGINE} does not support; SHACL requires refusing a shapes graph that asks for a regime the processor does not support",
                value(&statement.object)
            ),
            statement,
        });
    }
    found
}

/// The report's `unsupported` list for shapes files (name, text) in manifest order, or `None`
/// when the engine can run them. Positions come from a second parse, as the check's do.
pub fn report(shapes: &[Triple], files: &[(&str, &str)]) -> Result<Option<Vec<Value>>, String> {
    if find(shapes).is_empty() {
        return Ok(None);
    }
    let mut located: Vec<(usize, Triple, crate::turtle::Position)> = Vec::new();
    for (index, (name, text)) in files.iter().enumerate() {
        if !name.ends_with(".ttl") {
            return Err("this gate locates unsupported SHACL only in Turtle shapes".to_owned());
        }
        let prefix = format!("erden_shape_{index:08}_");
        let triples = crate::turtle::locate(
            text,
            crate::turtle::Options {
                base: None,
                // The check's locator labels: `<prefix>located_<n>` for an anonymous blank node.
                labels: crate::turtle::Labels::Located(&prefix),
            },
        )
        .map_err(|error| error.message)?;
        for (triple, position) in triples {
            located.push((index, triple, position));
        }
    }
    let all: Vec<Triple> = located
        .iter()
        .map(|(_, triple, _)| triple.clone())
        .collect();
    let mut items = Vec::new();
    for item in find(&all) {
        let key = crate::gate::quad_key(item.statement);
        let (index, position) = located
            .iter()
            .find(|(_, triple, _)| crate::gate::quad_key(triple) == key)
            .map(|(index, _, position)| (*index, Some(*position)))
            .unwrap_or((0, None));
        let file = files[index].0;
        let mut value = json!({
            "kind": item.kind,
            "shape": item.shape,
            "construct": item.construct,
            "message": item.message,
            "sourceId": format!("root:shapes:{index:04}"),
            "file": file,
        });
        if let Some(position) = position {
            value["location"] =
                json!({"file": file, "line": position.line, "column": position.column});
        }
        items.push(value);
    }
    items.sort_by(|left, right| {
        let text = |item: &Value, key: &str| item[key].as_str().unwrap_or("").to_owned();
        let number = |item: &Value, key: &str| item["location"][key].as_u64().unwrap_or(0);
        cmp_utf16(&text(left, "file"), &text(right, "file"))
            .then(number(left, "line").cmp(&number(right, "line")))
            .then(number(left, "column").cmp(&number(right, "column")))
            .then_with(|| cmp_utf16(&text(left, "kind"), &text(right, "kind")))
            .then_with(|| cmp_utf16(&text(left, "shape"), &text(right, "shape")))
            .then_with(|| cmp_utf16(&text(left, "construct"), &text(right, "construct")))
            .then_with(|| cmp_utf16(&text(left, "message"), &text(right, "message")))
            .then_with(|| cmp_utf16(&text(left, "sourceId"), &text(right, "sourceId")))
    });
    Ok(Some(items))
}
