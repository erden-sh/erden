//! `erden-shacl`: Erden's pinned SHACL validator, a thin protocol adapter around PurRDF's `purrdf-shapes`.
//!
//! One request is one JSON object on one line: a shapes graph and one or more data graphs, each as N-Triples text with
//! its SHA-256. One answer is one JSON object on one line: per data graph, the engine's verdict and every result with
//! focus node, path, value, constraint component, source shape, severity and messages, or a structured refusal. The
//! wire format is `erden.shacl/v1` (`packages/ontology/src/shacl-engine/protocol.ts` is the TypeScript side, and
//! `shacl/distribution` the resolver that runs this binary).
//!
//! The adapter adds no SHACL semantics of its own: shapes are parsed by `purrdf_shapes::shapes::from_dataset_with_base`
//! with no import table and every data graph is answered with the report `purrdf_shapes::engine::validate_dataset`
//! would give under the engine's default options. A long-lived session may reach that report by revalidating only the
//! focus nodes an edit touched and merging them with the previous report. The merged report is deterministic for the
//! same inputs. It matches a full run as a graph: equal after RDFC-1.0 canonicalization, so blank-node labels and
//! result order are not part of the contract. Any cone it cannot see completely is validated in full. It binds every
//! answer to the bytes it read (their SHA-256), to its own identity and to the executable that answered.

use std::collections::{HashMap, HashSet, VecDeque};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, OnceLock};

use purrdf_shapes::ShapesImports;
use purrdf_shapes::report::{ValidationReport, ValidationResult};
use purrdf_shapes::shapes::{Constraint, Path, PropertyShape, Shape, Shapes, Target};
use purrdf_shapes::term::Term;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub const TOOL_NAME: &str = "erden-shacl";
pub const TOOL_VERSION: &str = "0.1.0+purrdf.3.0.1";
pub const PROTOCOL_VERSION: u32 = 1;
/// The largest request or answer line, in bytes, newline included.
pub const MAX_WIRE_BYTES: usize = 128 * 1024 * 1024;
pub const MAX_REQUEST_ID_BYTES: usize = 1_024;
pub const MAX_GRAPHS: usize = 4_096;
pub const MAX_GRAPH_ID_BYTES: usize = 256;
/// Compiled shapes graphs a long-lived session keeps, least recently used first out.
pub const SESSION_SHAPES_CACHE: usize = 8;
/// Prior data-graph reports a long-lived session keeps, so an edit can reuse the focus nodes it did not touch.
pub const SESSION_GRAPH_CACHE: usize = 32;
/// A data graph larger than this is validated in full and not retained. The cone diff would keep another copy.
pub const MAX_HELD_GRAPH_BYTES: usize = 8 * 1024 * 1024;

/// The SHA-256 of `shacl/Cargo.lock`, the exact dependency closure this engine identity names. A test recomputes it.
pub const CARGO_LOCK_SHA256: &str =
    "sha256:4f85d22854b0747423c286fd019533a6caf08a9dc3d4770ddbb637d307713244";

/// What this engine is, as one canonical document; its SHA-256 is the `engineDigest` every answer carries. It changes
/// exactly when the protocol, the adapter's contract or the engine's dependency closure changes, and is the same on
/// every platform (the executable digest is the per-platform identity).
pub fn engine_identity_document() -> String {
    format!(
        concat!(
            "{{\"format\":\"erden.shacl-engine-identity/v1\",",
            "\"tool\":{{\"name\":\"{name}\",\"version\":\"{version}\"}},",
            "\"protocol\":\"erden.shacl/v{protocol}\",",
            "\"engine\":{{\"crate\":\"purrdf-shapes\",\"version\":\"3.0.1\",\"source\":\"crates.io\",",
            "\"repository\":\"https://github.com/Blackcat-Informatics/purrdf\",",
            "\"commit\":\"dcd24b1cc56cd7ac24cbe0d38dcf5a89022eaccf\",\"licenseElected\":\"MIT OR Apache-2.0\"}},",
            "\"cargoLockSha256\":\"{lock}\",",
            "\"semantics\":{{\"input\":\"n-triples-utf8\",",
            "\"shapes\":\"from_dataset_with_base(no-base,no-prefixes,no-box-roles,request-graph-iri,empty-imports)\",",
            "\"validation\":\"validate_dataset(default-options)\",",
            "\"conformanceDisallows\":\"sh:Violation,sh:Warning,sh:Info\",",
            "\"results\":\"engine-order\"}}}}\n"
        ),
        name = TOOL_NAME,
        version = TOOL_VERSION,
        protocol = PROTOCOL_VERSION,
        lock = CARGO_LOCK_SHA256,
    )
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(7 + 64);
    out.push_str("sha256:");
    for byte in digest.iter() {
        out.push(HEX[(byte >> 4) as usize] as char);
        out.push(HEX[(byte & 0x0f) as usize] as char);
    }
    out
}

pub fn engine_digest() -> &'static str {
    static DIGEST: OnceLock<String> = OnceLock::new();
    DIGEST.get_or_init(|| sha256_hex(engine_identity_document().as_bytes()))
}

// ── Wire types ───────────────────────────────────────────────────────────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Tool {
    pub name: String,
    pub version: String,
    pub engine_digest: String,
    pub executable_digest: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Request {
    kind: String,
    protocol_version: u32,
    request_id: String,
    required_tool: Tool,
    shapes: ShapesInput,
    graphs: Vec<GraphInput>,
    limits: Limits,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct ShapesInput {
    digest: String,
    /// Absent only in a long-lived session that already holds this digest (with this graph IRI).
    #[serde(default)]
    n_triples: Option<String>,
    /// The IRI SHACL-SPARQL sees the shapes graph under (`$shapesGraph`); absent or null for none.
    #[serde(default)]
    graph_iri: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct GraphInput {
    id: String,
    digest: String,
    n_triples: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Limits {
    max_results: u64,
}

/// Only the request identity, read when the whole request does not decode, so a refusal can still name it.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RequestIdOnly {
    request_id: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct Answer<'a> {
    kind: &'static str,
    protocol_version: u32,
    request_id: Option<&'a str>,
    tool: &'a Tool,
    #[serde(flatten)]
    body: Body,
}

#[derive(Debug, Serialize)]
#[serde(tag = "outcome", rename_all = "camelCase")]
enum Body {
    #[serde(rename_all = "camelCase")]
    Validated {
        shapes_digest: String,
        reports: Vec<GraphReport>,
    },
    #[serde(rename_all = "camelCase")]
    Refused { refusal: Refusal },
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct Refusal {
    code: &'static str,
    message: String,
    graph: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct GraphReport {
    id: String,
    digest: String,
    conforms: bool,
    results: Vec<WireResult>,
    diagnostics: Vec<WireDiagnostic>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct WireResult {
    focus_node: WireTerm,
    result_path: Option<WirePath>,
    value: Option<WireTerm>,
    source_constraint_component: String,
    source_shape: WireTerm,
    result_severity: String,
    result_messages: Vec<WireTerm>,
    details: Vec<WireResult>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct WireDiagnostic {
    rule: &'static str,
    shape: WireTerm,
    message: String,
}

#[derive(Debug, Serialize)]
#[serde(tag = "termType")]
enum WireTerm {
    NamedNode {
        value: String,
    },
    BlankNode {
        value: String,
    },
    Literal {
        value: String,
        datatype: String,
        language: String,
    },
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
enum WirePath {
    Predicate(String),
    Inverse(Box<WirePath>),
    Sequence(Vec<WirePath>),
    Alternative(Vec<WirePath>),
    ZeroOrMore(Box<WirePath>),
    OneOrMore(Box<WirePath>),
    ZeroOrOne(Box<WirePath>),
    /// A blank or IRI path node the engine reported without its structure.
    Node(WireTerm),
}

// ── Refusals ─────────────────────────────────────────────────────────────────────────────────────────────────────

/// Why a request was not answered with reports. The codes are part of `erden.shacl/v1`.
#[derive(Debug)]
pub struct Refused {
    code: &'static str,
    message: String,
    graph: Option<String>,
}

impl Refused {
    fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            graph: None,
        }
    }

    fn graph(code: &'static str, graph: &str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            graph: Some(graph.to_owned()),
        }
    }

    pub fn code(&self) -> &'static str {
        self.code
    }
}

fn shapes_refusal(error: &purrdf_shapes::ShapesError) -> Refused {
    use purrdf_shapes::ShapesError as E;
    let code = match error {
        E::Imports(_) => "shapes-imports",
        E::ShaclJs(_) => "unsupported-shacl-js",
        E::IllFormed(_) => "shapes-ill-formed",
        E::Prebinding(_) => "shapes-prebinding",
        E::UnsupportedTarget(_) => "unsupported-target",
        E::SparqlTargetDisagreement(_) => "sparql-target-disagreement",
        E::Invalid(_) => "shapes-invalid",
    };
    Refused::new(code, error.to_string())
}

fn validation_refusal(graph: &str, error: &purrdf_shapes::ShapesError) -> Refused {
    use purrdf_shapes::ShapesError as E;
    let code = match error {
        E::Imports(_) => "data-imports",
        E::ShaclJs(_) => "unsupported-shacl-js",
        E::IllFormed(_) => "shapes-ill-formed",
        E::Prebinding(_) => "shapes-prebinding",
        E::UnsupportedTarget(_) => "unsupported-target",
        E::SparqlTargetDisagreement(_) => "sparql-target-disagreement",
        E::Invalid(_) => "validation-failed",
    };
    Refused::graph(code, graph, error.to_string())
}

// ── Session ──────────────────────────────────────────────────────────────────────────────────────────────────────

/// One data graph's previous N-Triples and the report `validate_dataset` produced for them.
struct HeldGraph {
    n_triples: String,
    report: ValidationReport,
}

/// One process's state: its identity and, in a long-lived session, the shapes graphs it compiled and the data-graph
/// reports it can merge an edit into.
pub struct Session {
    tool: Tool,
    long_lived: bool,
    shapes: HashMap<String, Arc<Shapes>>,
    order: VecDeque<String>,
    reports: HashMap<String, HeldGraph>,
    report_order: VecDeque<String>,
    /// How the last request evaluated each data graph: `full`, `reused`, or `incremental`. Tests read it.
    #[cfg(test)]
    graph_modes: Vec<&'static str>,
}

impl Session {
    /// `executable_digest` is the SHA-256 of this process's executable, measured once by the caller.
    pub fn new(executable_digest: String, long_lived: bool) -> Self {
        Self {
            tool: Tool {
                name: TOOL_NAME.to_owned(),
                version: TOOL_VERSION.to_owned(),
                engine_digest: engine_digest().to_owned(),
                executable_digest,
            },
            long_lived,
            shapes: HashMap::new(),
            order: VecDeque::new(),
            reports: HashMap::new(),
            report_order: VecDeque::new(),
            #[cfg(test)]
            graph_modes: Vec::new(),
        }
    }

    pub fn tool(&self) -> &Tool {
        &self.tool
    }

    /// Answers one request line (without its newline) with one answer line (with its newline). Never panics: a panic
    /// inside the engine becomes the refusal `engine-panic`.
    pub fn answer(&mut self, line: &[u8]) -> Vec<u8> {
        let request_id = serde_json::from_slice::<RequestIdOnly>(line)
            .ok()
            .and_then(|value| value.request_id)
            .filter(|id| id.len() <= MAX_REQUEST_ID_BYTES);
        let outcome = catch_unwind(AssertUnwindSafe(|| self.validate(line)));
        let body = match outcome {
            Ok(Ok(body)) => body,
            Ok(Err(refused)) => Body::Refused {
                refusal: Refusal {
                    code: refused.code,
                    message: refused.message,
                    graph: refused.graph,
                },
            },
            Err(payload) => {
                // Shapes compiled in this session may be in an unknown state after a panic: forget them.
                self.shapes.clear();
                self.order.clear();
                self.reports.clear();
                self.report_order.clear();
                let detail = payload
                    .downcast_ref::<String>()
                    .cloned()
                    .or_else(|| {
                        payload
                            .downcast_ref::<&str>()
                            .map(|text| (*text).to_owned())
                    })
                    .unwrap_or_else(|| "the engine panicked".to_owned());
                Body::Refused {
                    refusal: Refusal {
                        code: "engine-panic",
                        message: detail,
                        graph: None,
                    },
                }
            }
        };
        let answer = Answer {
            kind: "ShaclAnswer",
            protocol_version: PROTOCOL_VERSION,
            request_id: request_id.as_deref(),
            tool: &self.tool,
            body,
        };
        let mut out = serde_json::to_vec(&answer).expect("answers always serialize");
        out.push(b'\n');
        if out.len() > MAX_WIRE_BYTES {
            let refused = Answer {
                kind: "ShaclAnswer",
                protocol_version: PROTOCOL_VERSION,
                request_id: request_id.as_deref(),
                tool: &self.tool,
                body: Body::Refused {
                    refusal: Refusal {
                        code: "answer-limit",
                        message: format!("the answer would exceed {MAX_WIRE_BYTES} bytes"),
                        graph: None,
                    },
                },
            };
            out = serde_json::to_vec(&refused).expect("answers always serialize");
            out.push(b'\n');
        }
        out
    }

    fn validate(&mut self, line: &[u8]) -> Result<Body, Refused> {
        let request: Request = serde_json::from_slice(line).map_err(|error| {
            Refused::new(
                "request-invalid",
                format!("the request is not erden.shacl/v1: {error}"),
            )
        })?;
        check_envelope(&request, &self.tool)?;
        #[cfg(test)]
        self.graph_modes.clear();
        let shapes = self.shapes_for(&request.shapes)?;
        let shapes_key = format!(
            "{}\u{0}{}",
            request.shapes.digest,
            request.shapes.graph_iri.as_deref().unwrap_or("")
        );
        let mut reports = Vec::with_capacity(request.graphs.len());
        for graph in &request.graphs {
            let digest = sha256_hex(graph.n_triples.as_bytes());
            if digest != graph.digest {
                return Err(Refused::graph(
                    "input-digest",
                    &graph.id,
                    format!(
                        "graph {} hashes to {digest}, not the claimed {}",
                        graph.id, graph.digest
                    ),
                ));
            }
            let report = self.report_for(&shapes_key, &shapes, graph)?;
            if report.results.len() as u64 > request.limits.max_results {
                return Err(Refused::graph(
                    "result-limit",
                    &graph.id,
                    format!(
                        "graph {} has {} results, more than the request's limit of {}",
                        graph.id,
                        report.results.len(),
                        request.limits.max_results
                    ),
                ));
            }
            reports.push(graph_report(graph, digest, &report)?);
        }
        Ok(Body::Validated {
            shapes_digest: request.shapes.digest.clone(),
            reports,
        })
    }

    fn shapes_for(&mut self, input: &ShapesInput) -> Result<Arc<Shapes>, Refused> {
        // A session keeps one compilation per shapes digest and graph IRI.
        let key = format!("{}\u{0}{}", input.digest, input.graph_iri.as_deref().unwrap_or(""));
        if let Some(text) = &input.n_triples {
            let digest = sha256_hex(text.as_bytes());
            if digest != input.digest {
                return Err(Refused::new(
                    "input-digest",
                    format!(
                        "the shapes graph hashes to {digest}, not the claimed {}",
                        input.digest
                    ),
                ));
            }
            if let Some(found) = self.cached(&key) {
                return Ok(found);
            }
            let dataset = purrdf_rdf::parse_dataset(text.as_bytes(), "application/n-triples", None)
                .map_err(|error| Refused::new("shapes-parse", error.to_string()))?;
            let shapes = purrdf_shapes::shapes::from_dataset_with_base(
                &dataset,
                None,
                &[],
                None,
                input.graph_iri.clone(),
                &ShapesImports::new(),
            )
            .map_err(|error| shapes_refusal(&error))?;
            let shapes = Arc::new(shapes);
            if self.long_lived {
                self.remember(key, Arc::clone(&shapes));
            }
            return Ok(shapes);
        }
        self.cached(&key).ok_or_else(|| {
            Refused::new(
                "shapes-not-loaded",
                format!(
                    "this session holds no shapes graph {}; send its text",
                    input.digest
                ),
            )
        })
    }

    fn cached(&mut self, digest: &str) -> Option<Arc<Shapes>> {
        let found = self.shapes.get(digest).cloned()?;
        self.order.retain(|key| key != digest);
        self.order.push_back(digest.to_owned());
        Some(found)
    }

    fn remember(&mut self, digest: String, shapes: Arc<Shapes>) {
        if self.shapes.len() >= SESSION_SHAPES_CACHE
            && let Some(oldest) = self.order.pop_front()
        {
            self.shapes.remove(&oldest);
            self.forget_graphs(&oldest);
        }
        self.order.push_back(digest.clone());
        self.shapes.insert(digest, shapes);
    }

    /// The report for one data graph. A long-lived session that already holds this shapes graph reuses an unchanged
    /// graph and, when the edit's cone is local, revalidates only the focus nodes the edit touched. Both paths return
    /// the report a full [`validate_dataset`](purrdf_shapes::engine::validate_dataset) would. Any doubt validates the
    /// whole graph.
    fn report_for(
        &mut self,
        shapes_key: &str,
        shapes: &Shapes,
        graph: &GraphInput,
    ) -> Result<ValidationReport, Refused> {
        let key = format!("{shapes_key}\u{0}{}", graph.id);
        if self.long_lived
            && graph.n_triples.len() <= MAX_HELD_GRAPH_BYTES
            && let Some(held) = self.reports.get(&key)
        {
            match cone_report(shapes, held, &graph.n_triples) {
                Cone::Reuse(report) => {
                    self.note("reused");
                    self.store_graph(key, graph.n_triples.clone(), report.clone());
                    return Ok(report);
                }
                Cone::Incremental(report) => {
                    self.note("incremental");
                    self.store_graph(key, graph.n_triples.clone(), report.clone());
                    return Ok(report);
                }
                Cone::Full => {}
            }
        }
        self.note("full");
        let dataset = purrdf_rdf::parse_dataset(
            graph.n_triples.as_bytes(),
            "application/n-triples",
            None,
        )
        .map_err(|error| Refused::graph("data-parse", &graph.id, error.to_string()))?;
        let report = purrdf_shapes::engine::validate_dataset(&dataset, shapes)
            .map_err(|error| validation_refusal(&graph.id, &error))?;
        if self.long_lived {
            self.store_graph(key, graph.n_triples.clone(), report.clone());
        }
        Ok(report)
    }

    fn note(&mut self, mode: &'static str) {
        #[cfg(test)]
        self.graph_modes.push(mode);
        #[cfg(not(test))]
        let _ = mode;
    }

    fn store_graph(&mut self, key: String, n_triples: String, report: ValidationReport) {
        if !self.long_lived || n_triples.len() > MAX_HELD_GRAPH_BYTES {
            self.drop_graph(&key);
            return;
        }
        let new_key = !self.reports.contains_key(&key);
        if new_key
            && self.reports.len() >= SESSION_GRAPH_CACHE
            && let Some(oldest) = self.report_order.pop_front()
        {
            self.reports.remove(&oldest);
        }
        self.report_order.retain(|item| item != &key);
        self.report_order.push_back(key.clone());
        self.reports.insert(key, HeldGraph { n_triples, report });
    }

    fn drop_graph(&mut self, key: &str) {
        self.reports.remove(key);
        self.report_order.retain(|item| item != key);
    }

    fn forget_graphs(&mut self, shapes_key: &str) {
        let prefix = format!("{shapes_key}\u{0}");
        self.reports.retain(|key, _| !key.starts_with(&prefix));
        self.report_order.retain(|key| !key.starts_with(&prefix));
    }
}

// ── Edit cone ────────────────────────────────────────────────────────────────────────────────────────────────────

const RDF_TYPE: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#type";

/// What a session does with a data graph it has seen before.
enum Cone {
    /// The triple set is unchanged. The previous report is already the full one.
    Reuse(ValidationReport),
    /// The edit's focus nodes were revalidated and merged. Ordered as a full run.
    Incremental(ValidationReport),
    /// The cone is doubtful, or this shapes graph can read past a focus node. Validate everything.
    Full,
}

/// Reuse or merge. `Full` means the caller validates the whole graph; this function does not guess.
fn cone_report(shapes: &Shapes, held: &HeldGraph, n_triples: &str) -> Cone {
    let (added, removed) = line_delta(&held.n_triples, n_triples);
    if added.is_empty() && removed.is_empty() {
        return Cone::Reuse(held.report.clone());
    }
    // A shapes graph that can read triples other than the focus node's own is not a cone we can cut.
    if !shapes_are_local(shapes) {
        return Cone::Full;
    }
    let Some(affected) = affected_focuses(&held.n_triples, n_triples, &added, &removed) else {
        return Cone::Full;
    };
    let Ok(dataset) = purrdf_rdf::parse_dataset(n_triples.as_bytes(), "application/n-triples", None) else {
        return Cone::Full;
    };
    let Ok(projected) = purrdf_shapes::engine::project_dataset(&dataset) else {
        return Cone::Full;
    };
    let Ok(mut partial) = purrdf_shapes::engine::validate_projected_dataset_with_focus_filter(
        projected,
        shapes,
        |_shape, term| focus_iri(term).is_some_and(|iri| affected.contains(iri)),
    ) else {
        return Cone::Full;
    };
    let mut results = Vec::new();
    for result in &held.report.results {
        match focus_iri(&result.focus_node) {
            Some(iri) if affected.contains(iri) => {}
            _ => results.push(result.clone()),
        }
    }
    results.extend(std::mem::take(&mut partial.results));
    Cone::Incremental(seal_report(partial, results))
}

/// A deterministic order for one session's own bytes: the engine's result key (focus, component, source shape, path,
/// value, messages, severity, annotations). A full run's numbering is not the contract. The contract is the canonical
/// result graph, which does not depend on this order or on blank-node labels.
fn seal_report(template: ValidationReport, mut results: Vec<ValidationResult>) -> ValidationReport {
    results.sort_by_cached_key(result_sort_key);
    let well_formed = template.shapes_graph_well_formed.unwrap_or(true);
    ValidationReport::from_results(results, template.conformance_disallows.clone())
        .with_diagnostics(template.diagnostics)
        .with_shapes_graph_well_formed(well_formed)
}

fn result_sort_key(
    result: &ValidationResult,
) -> (
    String,
    String,
    String,
    String,
    String,
    String,
    purrdf_shapes::report::Severity,
    String,
) {
    (
        result.focus_node.to_string(),
        result.source_constraint_component.to_string(),
        result.source_shape.to_string(),
        result
            .result_path
            .as_ref()
            .map(ToString::to_string)
            .unwrap_or_default(),
        result.value.as_ref().map(ToString::to_string).unwrap_or_default(),
        result
            .messages
            .iter()
            .map(|message| Term::Literal(message.clone()).to_string())
            .collect::<Vec<_>>()
            .join("\u{1f}"),
        result.severity.clone(),
        result
            .annotations
            .iter()
            .map(|(property, value)| format!("{property}\u{1e}{value}"))
            .collect::<Vec<_>>()
            .join("\u{1f}"),
    )
}

fn focus_iri(term: &Term) -> Option<&str> {
    match term {
        Term::NamedNode(node) => Some(node.as_str()),
        Term::BlankNode(_) | Term::Literal(_) | Term::Triple(_) => None,
    }
}

fn line_delta(old: &str, new: &str) -> (Vec<String>, Vec<String>) {
    if old == new {
        return (Vec::new(), Vec::new());
    }
    let old_lines: HashSet<&str> = old.lines().filter(|line| !line.is_empty()).collect();
    let new_lines: HashSet<&str> = new.lines().filter(|line| !line.is_empty()).collect();
    let added = new_lines
        .difference(&old_lines)
        .map(|line| (*line).to_owned())
        .collect();
    let removed = old_lines
        .difference(&new_lines)
        .map(|line| (*line).to_owned())
        .collect();
    (added, removed)
}

/// IRI focus nodes the edit can change, or `None` when the delta is not a safe cone. An `rdf:type` edit also pulls in
/// every focus that names the retyped node as an object, because `sh:class` reads that node's types.
fn affected_focuses(
    old: &str,
    new: &str,
    added: &[String],
    removed: &[String],
) -> Option<HashSet<String>> {
    let mut affected = HashSet::new();
    let mut retyped = HashSet::new();
    for line in added.iter().chain(removed.iter()) {
        let (subject, predicate, object) = triple_terms(line)?;
        // A blank subject or object is a focus this cone cannot name. Refuse it.
        if subject.starts_with("_:") || object.starts_with("_:") {
            return None;
        }
        let subject = iri_term(subject)?;
        let predicate = iri_term(predicate)?;
        if doubtful_predicate(predicate) {
            return None;
        }
        affected.insert(subject.to_owned());
        if predicate == RDF_TYPE {
            retyped.insert(subject.to_owned());
        }
    }
    if !retyped.is_empty() {
        for line in old.lines().chain(new.lines()) {
            let line = line.trim();
            if line.is_empty() {
                continue;
            }
            let (subject, _, object) = triple_terms(line)?;
            let Some(object) = iri_term(object) else {
                continue;
            };
            if !retyped.contains(object) {
                continue;
            }
            // A blank that points at the retyped node would be a focus the IRI set misses.
            let Some(subject) = iri_term(subject) else {
                return None;
            };
            affected.insert(subject.to_owned());
        }
    }
    if affected.is_empty() { None } else { Some(affected) }
}

/// Schema, OWL, SHACL, and RDF list predicates can move focus nodes the delta's subjects do not name.
fn doubtful_predicate(iri: &str) -> bool {
    iri.starts_with("http://www.w3.org/2000/01/rdf-schema#")
        || iri.starts_with("http://www.w3.org/2002/07/owl#")
        || iri.starts_with("http://www.w3.org/ns/shacl#")
        || iri == "http://www.w3.org/1999/02/22-rdf-syntax-ns#first"
        || iri == "http://www.w3.org/1999/02/22-rdf-syntax-ns#rest"
}

fn iri_term(term: &str) -> Option<&str> {
    term.strip_prefix('<')?.strip_suffix('>')
}

/// One N-Triples statement, or `None` if the line is not three terms we can name. Blank nodes and escapes are refused
/// so a cone that depends on them falls closed.
fn triple_terms(line: &str) -> Option<(&str, &str, &str)> {
    let line = line.trim().strip_suffix('.')?.trim_end();
    let (subject, rest) = take_term(line)?;
    let (predicate, rest) = take_term(rest.trim_start())?;
    let (object, rest) = take_term(rest.trim_start())?;
    if !rest.trim().is_empty() {
        return None;
    }
    Some((subject, predicate, object))
}

fn take_term(input: &str) -> Option<(&str, &str)> {
    let bytes = input.as_bytes();
    if bytes.first() == Some(&b'<') {
        let end = input.find('>')?;
        if input[1..end].contains('\\') {
            return None;
        }
        return Some((&input[..=end], &input[end + 1..]));
    }
    if let Some(rest) = input.strip_prefix("_:") {
        if rest.is_empty() {
            return None;
        }
        let end = input.find(char::is_whitespace).unwrap_or(input.len());
        return Some((&input[..end], &input[end..]));
    }
    if bytes.first() != Some(&b'"') {
        return None;
    }
    let mut index = 1;
    while index < bytes.len() {
        match bytes[index] {
            b'\\' => {
                index += 1;
                if index >= bytes.len() {
                    return None;
                }
                let extra = match bytes[index] {
                    b'u' => 4,
                    b'U' => 8,
                    _ => 0,
                };
                index += 1;
                if index + extra > bytes.len() {
                    return None;
                }
                index += extra;
            }
            b'"' => {
                index += 1;
                if bytes.get(index) == Some(&b'@') {
                    index += 1;
                    while index < bytes.len() && bytes[index] != b' ' && bytes[index] != b'^' {
                        index += 1;
                    }
                    return Some((&input[..index], &input[index..]));
                }
                if bytes.get(index) == Some(&b'^') {
                    if bytes.get(index + 1) != Some(&b'^') {
                        return None;
                    }
                    index += 2;
                    let (datatype, _) = take_term(&input[index..])?;
                    let consumed = index + datatype.len();
                    return Some((&input[..consumed], &input[consumed..]));
                }
                return Some((&input[..index], &input[index..]));
            }
            _ => index += 1,
        }
    }
    None
}

/// Shapes whose validation of one focus node reads only that node's own triples (plus `rdf:type` of a value, which the
/// cone pulls in). Anything else — a complex path, SPARQL, rules, a nested shape — is not a cone we cut.
fn shapes_are_local(shapes: &Shapes) -> bool {
    if shapes.rules.entailment
        || !shapes.rules.global_rules.is_empty()
        || !shapes.rules.rule_sets.is_empty()
        || !shapes.target_types.is_empty()
    {
        return false;
    }
    shapes.node_shapes.iter().all(shape_is_local)
}

fn shape_is_local(shape: &Shape) -> bool {
    shape.rules.is_empty()
        && shape.targets.iter().all(target_is_local)
        && shape.constraints.iter().all(constraint_is_local)
        && shape.property_shapes.iter().all(property_is_local)
}

fn target_is_local(target: &Target) -> bool {
    matches!(
        target,
        Target::Class(_) | Target::ImplicitClass(_) | Target::Node(_) | Target::SubjectsOf(_)
    )
}

fn property_is_local(property: &PropertyShape) -> bool {
    matches!(property.path, Path::Predicate(_))
        && property.values.is_none()
        && property.default_value.is_none()
        && !property.reification_required
        && property.reifier_shapes.is_empty()
        && property.property_shapes.is_empty()
        && property.constraints.iter().all(constraint_is_local)
}

fn constraint_is_local(constraint: &Constraint) -> bool {
    matches!(
        constraint,
        Constraint::Class(_)
            | Constraint::Datatype(_)
            | Constraint::NodeKind(_)
            | Constraint::MinCount(_)
            | Constraint::MaxCount(_)
            | Constraint::In(_)
            | Constraint::HasValue(_)
            | Constraint::Pattern { .. }
            | Constraint::MinLength(_)
            | Constraint::MaxLength(_)
            | Constraint::UniqueLang(_)
            | Constraint::LanguageIn(_)
            | Constraint::Closed { .. }
            | Constraint::MinInclusive(_)
            | Constraint::MaxInclusive(_)
            | Constraint::MinExclusive(_)
            | Constraint::MaxExclusive(_)
    )
}

fn is_digest(value: &str) -> bool {
    value.len() == 71
        && value.starts_with("sha256:")
        && value[7..]
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

fn check_envelope(request: &Request, tool: &Tool) -> Result<(), Refused> {
    if request.kind != "ShaclRequest" || request.protocol_version != PROTOCOL_VERSION {
        return Err(Refused::new(
            "request-invalid",
            format!("expected a ShaclRequest of protocol version {PROTOCOL_VERSION}"),
        ));
    }
    if request.request_id.is_empty()
        || request.request_id.len() > MAX_REQUEST_ID_BYTES
        || !request
            .request_id
            .bytes()
            .all(|byte| (0x21..=0x7e).contains(&byte))
    {
        return Err(Refused::new(
            "request-invalid",
            "the request id must be 1 to 1,024 visible ASCII bytes",
        ));
    }
    if &request.required_tool != tool {
        return Err(Refused::new(
            "tool-mismatch",
            format!(
                "the request requires {} {} (engine {}, executable {}), but this is {} {} (engine {}, executable {})",
                request.required_tool.name,
                request.required_tool.version,
                request.required_tool.engine_digest,
                request.required_tool.executable_digest,
                tool.name,
                tool.version,
                tool.engine_digest,
                tool.executable_digest
            ),
        ));
    }
    if let Some(iri) = &request.shapes.graph_iri
        && (iri.is_empty() || !iri.contains(':') || iri.chars().any(|c| c.is_whitespace() || c.is_control()))
    {
        return Err(Refused::new("request-invalid", "shapes.graphIri must be an absolute IRI"));
    }
    if !is_digest(&request.shapes.digest) {
        return Err(Refused::new(
            "request-invalid",
            "the shapes digest must be sha256: and 64 lowercase hex digits",
        ));
    }
    if request.graphs.is_empty() || request.graphs.len() > MAX_GRAPHS {
        return Err(Refused::new(
            "request-invalid",
            format!("a request names 1 to {MAX_GRAPHS} data graphs"),
        ));
    }
    let mut ids = std::collections::HashSet::with_capacity(request.graphs.len());
    for graph in &request.graphs {
        if graph.id.is_empty()
            || graph.id.len() > MAX_GRAPH_ID_BYTES
            || !graph.id.bytes().all(|byte| (0x21..=0x7e).contains(&byte))
            || !ids.insert(graph.id.as_str())
        {
            return Err(Refused::new(
                "request-invalid",
                "graph ids must be unique and 1 to 256 visible ASCII bytes",
            ));
        }
        if !is_digest(&graph.digest) {
            return Err(Refused::graph(
                "request-invalid",
                &graph.id,
                "a graph digest must be sha256: and 64 hex digits",
            ));
        }
    }
    if request.limits.max_results == 0 {
        return Err(Refused::new(
            "request-invalid",
            "limits.maxResults must be positive",
        ));
    }
    Ok(())
}

// ── Mapping the engine's report ──────────────────────────────────────────────────────────────────────────────────

fn graph_report(
    graph: &GraphInput,
    digest: String,
    report: &ValidationReport,
) -> Result<GraphReport, Refused> {
    let results = report
        .results
        .iter()
        .map(|result| {
            wire_result(result)
                .map_err(|message| Refused::graph("unsupported-term", &graph.id, message))
        })
        .collect::<Result<Vec<_>, _>>()?;
    let diagnostics = report
        .diagnostics
        .iter()
        .map(|diagnostic| {
            Ok(WireDiagnostic {
                rule: diagnostic.rule,
                shape: wire_term(&diagnostic.shape)?,
                message: diagnostic.message(),
            })
        })
        .collect::<Result<Vec<_>, String>>()
        .map_err(|message| Refused::graph("unsupported-term", &graph.id, message))?;
    Ok(GraphReport {
        id: graph.id.clone(),
        digest,
        conforms: report.conforms,
        results,
        diagnostics,
    })
}

fn wire_result(result: &ValidationResult) -> Result<WireResult, String> {
    let result_path = match (&result.path_structure, &result.result_path) {
        (Some(structure), _) => Some(wire_path(structure)),
        (None, Some(Term::NamedNode(iri))) => Some(WirePath::Predicate(iri.as_str().to_owned())),
        (None, Some(other)) => Some(WirePath::Node(wire_term(other)?)),
        (None, None) => None,
    };
    Ok(WireResult {
        focus_node: wire_term(&result.focus_node)?,
        result_path,
        value: result.value.as_ref().map(wire_term).transpose()?,
        source_constraint_component: result.source_constraint_component.as_str().to_owned(),
        source_shape: wire_term(&result.source_shape)?,
        result_severity: result.severity.iri().to_owned(),
        result_messages: result
            .messages
            .iter()
            .map(|message| wire_term(&Term::Literal(message.clone())))
            .collect::<Result<_, _>>()?,
        details: result
            .details
            .iter()
            .map(wire_result)
            .collect::<Result<_, _>>()?,
    })
}

fn wire_term(term: &Term) -> Result<WireTerm, String> {
    Ok(match term {
        Term::NamedNode(iri) => WireTerm::NamedNode {
            value: iri.as_str().to_owned(),
        },
        Term::BlankNode(label) => WireTerm::BlankNode {
            value: label.clone(),
        },
        Term::Literal(literal) => {
            if literal.direction().is_some() {
                return Err(
                    "a result names a directional literal, which erden.shacl/v1 does not carry"
                        .to_owned(),
                );
            }
            WireTerm::Literal {
                value: literal.value().to_owned(),
                datatype: literal.datatype_str().to_owned(),
                language: literal.language().unwrap_or_default().to_owned(),
            }
        }
        Term::Triple(_) => {
            return Err(
                "a result names a triple term, which erden.shacl/v1 does not carry".to_owned(),
            );
        }
    })
}

fn wire_path(path: &Path) -> WirePath {
    match path {
        Path::Predicate(iri) => WirePath::Predicate(iri.as_str().to_owned()),
        Path::Inverse(inner) => WirePath::Inverse(Box::new(wire_path(inner))),
        Path::Sequence(items) => WirePath::Sequence(items.iter().map(wire_path).collect()),
        Path::Alternative(items) => WirePath::Alternative(items.iter().map(wire_path).collect()),
        Path::ZeroOrMore(inner) => WirePath::ZeroOrMore(Box::new(wire_path(inner))),
        Path::OneOrMore(inner) => WirePath::OneOrMore(Box::new(wire_path(inner))),
        Path::ZeroOrOne(inner) => WirePath::ZeroOrOne(Box::new(wire_path(inner))),
    }
}

/// The SHA-256 of this process's own executable, as `sha256:<hex>`.
pub fn own_executable_digest() -> Result<String, String> {
    let path =
        std::env::current_exe().map_err(|error| format!("resolve own executable: {error}"))?;
    let bytes = std::fs::read(&path).map_err(|error| format!("read own executable: {error}"))?;
    Ok(sha256_hex(&bytes))
}

#[cfg(test)]
mod cone_tests {
    use super::*;

    const DIGEST: &str = "sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const RDF: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#type";
    const SH: &str = "http://www.w3.org/ns/shacl#";
    const XSD_INT: &str = "http://www.w3.org/2001/XMLSchema#integer";

    fn local_shapes() -> String {
        format!(
            "<http://ex/ModuleShape> <{RDF}> <{SH}NodeShape> .\n\
             <http://ex/ModuleShape> <{SH}targetClass> <http://ex/Module> .\n\
             <http://ex/ModuleShape> <{SH}property> _:n .\n\
             _:n <{SH}path> <http://ex/moduleName> .\n\
             _:n <{SH}datatype> <http://www.w3.org/2001/XMLSchema#string> .\n\
             _:n <{SH}pattern> \"^src/[A-Za-z0-9./_-]+$\" .\n\
             _:n <{SH}minCount> \"1\"^^<{XSD_INT}> .\n\
             <http://ex/ModuleShape> <{SH}property> _:d .\n\
             _:d <{SH}path> <http://ex/declares> .\n\
             _:d <{SH}class> <http://ex/Function> .\n\
             _:d <{SH}minCount> \"1\"^^<{XSD_INT}> .\n\
             <http://ex/FunctionShape> <{RDF}> <{SH}NodeShape> .\n\
             <http://ex/FunctionShape> <{SH}targetClass> <http://ex/Function> .\n\
             <http://ex/FunctionShape> <{SH}property> _:f .\n\
             _:f <{SH}path> <http://ex/functionName> .\n\
             _:f <{SH}datatype> <http://www.w3.org/2001/XMLSchema#string> .\n\
             _:f <{SH}pattern> \"^[A-Za-z_][A-Za-z0-9_]*$\" .\n\
             _:f <{SH}minCount> \"1\"^^<{XSD_INT}> .\n"
        )
    }

    /// A path the cone must not cut: an inverse path reads triples whose subject is not the focus.
    fn inverse_shapes() -> String {
        format!(
            "<http://ex/PersonShape> <{RDF}> <{SH}NodeShape> .\n\
             <http://ex/PersonShape> <{SH}targetClass> <http://ex/Person> .\n\
             <http://ex/PersonShape> <{SH}property> _:s1 .\n\
             _:s1 <{SH}path> _:s2 .\n\
             _:s2 <{SH}inversePath> <http://ex/parent> .\n\
             _:s1 <{SH}minCount> \"1\"^^<{XSD_INT}> .\n"
        )
    }

    fn graph(module_name: &str, function_type: &str, function_name: &str) -> String {
        format!(
            "<http://ex/a> <{RDF}> <http://ex/Module> .\n\
             <http://ex/a> <http://ex/moduleName> \"{module_name}\" .\n\
             <http://ex/a> <http://ex/declares> <http://ex/b> .\n\
             <http://ex/b> <{RDF}> <{function_type}> .\n\
             <http://ex/b> <http://ex/functionName> \"{function_name}\" .\n\
             <http://ex/c> <{RDF}> <http://ex/Module> .\n\
             <http://ex/c> <http://ex/moduleName> \"src/c.rs\" .\n\
             <http://ex/c> <http://ex/declares> <http://ex/d> .\n\
             <http://ex/d> <{RDF}> <http://ex/Function> .\n\
             <http://ex/d> <http://ex/functionName> \"bad-name\" .\n"
        )
    }

    fn held_violation() -> String {
        format!("<http://ex/z> <{RDF}> <http://ex/Module> .\n")
    }

    fn request(id: &str, shapes: &str, graphs: &[(&str, &str)]) -> Vec<u8> {
        let value = serde_json::json!({
            "kind": "ShaclRequest",
            "protocolVersion": 1,
            "requestId": id,
            "requiredTool": {
                "name": TOOL_NAME,
                "version": TOOL_VERSION,
                "engineDigest": engine_digest(),
                "executableDigest": DIGEST,
            },
            "shapes": { "digest": sha256_hex(shapes.as_bytes()), "nTriples": shapes },
            "graphs": graphs.iter().map(|(graph, text)| serde_json::json!({
                "id": graph,
                "digest": sha256_hex(text.as_bytes()),
                "nTriples": text,
            })).collect::<Vec<_>>(),
            "limits": { "maxResults": 1000 },
        });
        format!("{value}\n").into_bytes()
    }

    fn exchange(
        session: &mut Session,
        id: &str,
        shapes: &str,
        graphs: &[(&str, &str)],
    ) -> (serde_json::Value, Vec<u8>) {
        let line = request(id, shapes, graphs);
        let bytes = session.answer(&line[..line.len() - 1]);
        let answer: serde_json::Value = serde_json::from_slice(&bytes).expect("answer");
        assert_eq!(answer["outcome"], "validated", "{answer}");
        (answer["reports"].clone(), bytes)
    }

    fn oracle(shapes: &str, graphs: &[(&str, &str)]) -> serde_json::Value {
        let mut fresh = Session::new(DIGEST.to_owned(), false);
        exchange(&mut fresh, "oracle", shapes, graphs).0
    }

    /// The result graph of the wire reports, as RDFC-1.0 N-Quads. PurRDF's canonicalizer is already the engine's
    /// dependency (MIT OR Apache-2.0); blank-node labels and result order are not part of the bytes it returns.
    fn canonical_result_graph(reports: &serde_json::Value) -> String {
        let mut quads = Vec::new();
        let mut mint = 0u32;
        let fresh = |mint: &mut u32| {
            let label = format!("m{mint}");
            *mint += 1;
            purrdf_rdf::RdfTerm::blank_node(label)
        };
        let triple = |quads: &mut Vec<purrdf_rdf::RdfQuad>, subject, predicate: &str, object| {
            quads.push(purrdf_rdf::RdfQuad::new(subject, predicate, object));
        };
        for report in reports.as_array().expect("reports") {
            let root = fresh(&mut mint);
            triple(
                &mut quads,
                root.clone(),
                "http://www.w3.org/1999/02/22-rdf-syntax-ns#type",
                purrdf_rdf::RdfTerm::iri("http://www.w3.org/ns/shacl#ValidationReport"),
            );
            let conforms = report["conforms"].as_bool().expect("conforms");
            triple(
                &mut quads,
                root.clone(),
                "http://www.w3.org/ns/shacl#conforms",
                purrdf_rdf::RdfTerm::literal(purrdf_rdf::RdfLiteral::typed(
                    if conforms { "true" } else { "false" },
                    "http://www.w3.org/2001/XMLSchema#boolean",
                )),
            );
            triple(
                &mut quads,
                root.clone(),
                "http://ex/test#graph",
                purrdf_rdf::RdfTerm::literal(purrdf_rdf::RdfLiteral::simple(
                    report["id"].as_str().expect("id"),
                )),
            );
            emit_results(
                &mut quads,
                &mut mint,
                &root,
                "http://www.w3.org/ns/shacl#result",
                report["results"].as_array().expect("results"),
            );
            for diagnostic in report["diagnostics"].as_array().expect("diagnostics") {
                let node = fresh(&mut mint);
                triple(
                    &mut quads,
                    root.clone(),
                    "http://ex/test#diagnostic",
                    node.clone(),
                );
                triple(
                    &mut quads,
                    node.clone(),
                    "http://ex/test#rule",
                    purrdf_rdf::RdfTerm::literal(purrdf_rdf::RdfLiteral::simple(
                        diagnostic["rule"].as_str().expect("rule"),
                    )),
                );
                triple(
                    &mut quads,
                    node.clone(),
                    "http://ex/test#message",
                    purrdf_rdf::RdfTerm::literal(purrdf_rdf::RdfLiteral::simple(
                        diagnostic["message"].as_str().expect("message"),
                    )),
                );
                triple(
                    &mut quads,
                    node,
                    "http://www.w3.org/ns/shacl#sourceShape",
                    wire_term(&diagnostic["shape"]),
                );
            }
        }
        let dataset = purrdf_rdf::dataset_from_quads(&quads).expect("freeze the result graph");
        purrdf_rdf::canonical_flat_nquads(&dataset).expect("RDFC-1.0")
    }

    fn emit_results(
        quads: &mut Vec<purrdf_rdf::RdfQuad>,
        mint: &mut u32,
        parent: &purrdf_rdf::RdfTerm,
        edge: &str,
        results: &[serde_json::Value],
    ) {
        for result in results {
            let node = {
                let label = format!("m{mint}");
                *mint += 1;
                purrdf_rdf::RdfTerm::blank_node(label)
            };
            quads.push(purrdf_rdf::RdfQuad::new(parent.clone(), edge, node.clone()));
            quads.push(purrdf_rdf::RdfQuad::new(
                node.clone(),
                "http://www.w3.org/1999/02/22-rdf-syntax-ns#type",
                purrdf_rdf::RdfTerm::iri("http://www.w3.org/ns/shacl#ValidationResult"),
            ));
            quads.push(purrdf_rdf::RdfQuad::new(
                node.clone(),
                "http://www.w3.org/ns/shacl#focusNode",
                wire_term(&result["focusNode"]),
            ));
            if !result["resultPath"].is_null() {
                let path = wire_path(quads, mint, &result["resultPath"]);
                quads.push(purrdf_rdf::RdfQuad::new(
                    node.clone(),
                    "http://www.w3.org/ns/shacl#resultPath",
                    path,
                ));
            }
            if !result["value"].is_null() {
                quads.push(purrdf_rdf::RdfQuad::new(
                    node.clone(),
                    "http://www.w3.org/ns/shacl#value",
                    wire_term(&result["value"]),
                ));
            }
            quads.push(purrdf_rdf::RdfQuad::new(
                node.clone(),
                "http://www.w3.org/ns/shacl#sourceConstraintComponent",
                purrdf_rdf::RdfTerm::iri(result["sourceConstraintComponent"].as_str().expect("component")),
            ));
            quads.push(purrdf_rdf::RdfQuad::new(
                node.clone(),
                "http://www.w3.org/ns/shacl#sourceShape",
                wire_term(&result["sourceShape"]),
            ));
            quads.push(purrdf_rdf::RdfQuad::new(
                node.clone(),
                "http://www.w3.org/ns/shacl#resultSeverity",
                purrdf_rdf::RdfTerm::iri(result["resultSeverity"].as_str().expect("severity")),
            ));
            for message in result["resultMessages"].as_array().expect("messages") {
                quads.push(purrdf_rdf::RdfQuad::new(
                    node.clone(),
                    "http://www.w3.org/ns/shacl#resultMessage",
                    wire_term(message),
                ));
            }
            emit_results(
                quads,
                mint,
                &node,
                "http://www.w3.org/ns/shacl#detail",
                result["details"].as_array().expect("details"),
            );
        }
    }

    fn wire_term(value: &serde_json::Value) -> purrdf_rdf::RdfTerm {
        match value["termType"].as_str().expect("termType") {
            "NamedNode" => purrdf_rdf::RdfTerm::iri(value["value"].as_str().expect("iri")),
            "BlankNode" => purrdf_rdf::RdfTerm::blank_node(value["value"].as_str().expect("blank")),
            "Literal" => {
                let lexical = value["value"].as_str().expect("lexical");
                let language = value["language"].as_str().unwrap_or("");
                if language.is_empty() {
                    purrdf_rdf::RdfTerm::literal(purrdf_rdf::RdfLiteral::typed(
                        lexical,
                        value["datatype"].as_str().unwrap_or("http://www.w3.org/2001/XMLSchema#string"),
                    ))
                } else {
                    purrdf_rdf::RdfTerm::literal(purrdf_rdf::RdfLiteral::language_tagged(lexical, language))
                }
            }
            other => panic!("unsupported term {other}"),
        }
    }

    fn wire_path(
        quads: &mut Vec<purrdf_rdf::RdfQuad>,
        mint: &mut u32,
        value: &serde_json::Value,
    ) -> purrdf_rdf::RdfTerm {
        let object = value.as_object().expect("path");
        if let Some(iri) = object.get("predicate").and_then(serde_json::Value::as_str) {
            return purrdf_rdf::RdfTerm::iri(iri);
        }
        if let Some(inner) = object.get("node") {
            return wire_term(inner);
        }
        if let Some(items) = object.get("sequence") {
            return rdf_list(quads, mint, items.as_array().expect("sequence"));
        }
        let (predicate, target) = if let Some(inner) = object.get("inverse") {
            (
                "http://www.w3.org/ns/shacl#inversePath",
                wire_path(quads, mint, inner),
            )
        } else if let Some(inner) = object.get("zeroOrMore") {
            (
                "http://www.w3.org/ns/shacl#zeroOrMorePath",
                wire_path(quads, mint, inner),
            )
        } else if let Some(inner) = object.get("oneOrMore") {
            (
                "http://www.w3.org/ns/shacl#oneOrMorePath",
                wire_path(quads, mint, inner),
            )
        } else if let Some(inner) = object.get("zeroOrOne") {
            (
                "http://www.w3.org/ns/shacl#zeroOrOnePath",
                wire_path(quads, mint, inner),
            )
        } else if let Some(items) = object.get("alternative") {
            (
                "http://www.w3.org/ns/shacl#alternativePath",
                rdf_list(quads, mint, items.as_array().expect("alternative")),
            )
        } else {
            panic!("unsupported path {value}");
        };
        let node = {
            let label = format!("m{mint}");
            *mint += 1;
            purrdf_rdf::RdfTerm::blank_node(label)
        };
        quads.push(purrdf_rdf::RdfQuad::new(node.clone(), predicate, target));
        node
    }

    fn rdf_list(
        quads: &mut Vec<purrdf_rdf::RdfQuad>,
        mint: &mut u32,
        items: &[serde_json::Value],
    ) -> purrdf_rdf::RdfTerm {
        if items.is_empty() {
            return purrdf_rdf::RdfTerm::iri("http://www.w3.org/1999/02/22-rdf-syntax-ns#nil");
        }
        let node = {
            let label = format!("m{mint}");
            *mint += 1;
            purrdf_rdf::RdfTerm::blank_node(label)
        };
        let first = wire_path(quads, mint, &items[0]);
        let rest = rdf_list(quads, mint, &items[1..]);
        quads.push(purrdf_rdf::RdfQuad::new(
            node.clone(),
            "http://www.w3.org/1999/02/22-rdf-syntax-ns#first",
            first,
        ));
        quads.push(purrdf_rdf::RdfQuad::new(
            node.clone(),
            "http://www.w3.org/1999/02/22-rdf-syntax-ns#rest",
            rest,
        ));
        node
    }

    fn assert_same_graph(got: &serde_json::Value, expected: &serde_json::Value, label: &str) {
        let left = canonical_result_graph(got);
        let right = canonical_result_graph(expected);
        assert_eq!(left, right, "{label} is not the same canonical result graph");
    }

    #[test]
    fn an_edit_revalidates_affected_focus_nodes_and_matches_a_full_run() {
        let shapes = local_shapes();
        let other = held_violation();
        let mut session = Session::new(DIGEST.to_owned(), true);
        let steps = [
            ("full", graph("src/a.rs", "http://ex/Function", "run")),
            ("reused", graph("src/a.rs", "http://ex/Function", "run")),
            ("name", graph("NOPE", "http://ex/Function", "run")),
            ("retype", graph("src/a.rs", "http://ex/Other", "run")),
            ("rename-function", graph("src/a.rs", "http://ex/Function", "not a name")),
        ];
        let expected_modes: [&[&str]; 5] = [
            &["full", "full"],
            &["reused", "reused"],
            &["incremental", "reused"],
            &["incremental", "reused"],
            &["incremental", "reused"],
        ];
        let mut first_bytes = Vec::new();
        for (index, (id, data)) in steps.iter().enumerate() {
            let graphs = [("data", data.as_str()), ("selftest-0", other.as_str())];
            let (got, bytes) = exchange(&mut session, id, &shapes, &graphs);
            first_bytes.push(bytes);
            assert_same_graph(&got, &oracle(&shapes, &graphs), id);
            assert_eq!(session.graph_modes, expected_modes[index], "step {index} ({id})");
        }
        // The same inputs, a second session: the wire bytes themselves do not move.
        let mut again = Session::new(DIGEST.to_owned(), true);
        for (index, (id, data)) in steps.iter().enumerate() {
            let graphs = [("data", data.as_str()), ("selftest-0", other.as_str())];
            let (_, bytes) = exchange(&mut again, id, &shapes, &graphs);
            assert_eq!(bytes, first_bytes[index], "step {index} ({id}) was not deterministic");
        }

        // A schema triple, a blank node, and a non-local path each fail closed to a full validation.
        let mut schema = graph("src/a.rs", "http://ex/Function", "run");
        schema.push_str(
            "<http://ex/Module> <http://www.w3.org/2000/01/rdf-schema#subClassOf> <http://ex/Thing> .\n",
        );
        let graphs = [("data", schema.as_str()), ("selftest-0", other.as_str())];
        let (got, _) = exchange(&mut session, "schema", &shapes, &graphs);
        assert_same_graph(&got, &oracle(&shapes, &graphs), "schema edit");
        assert_eq!(session.graph_modes, ["full", "reused"]);

        let blank = format!(
            "_:d0 <{RDF}> <http://ex/Module> .\n_:d0 <http://ex/moduleName> \"src/a.rs\" .\n"
        );
        let graphs = [("data", blank.as_str()), ("selftest-0", other.as_str())];
        let (got, _) = exchange(&mut session, "blank", &shapes, &graphs);
        assert_same_graph(&got, &oracle(&shapes, &graphs), "blank edit");
        assert_eq!(session.graph_modes, ["full", "reused"]);

        let inverse = inverse_shapes();
        let first = format!("<http://ex/a> <{RDF}> <http://ex/Person> .\n");
        let second = format!(
            "<http://ex/a> <{RDF}> <http://ex/Person> .\n<http://ex/b> <http://ex/parent> <http://ex/a> .\n"
        );
        let mut foreign = Session::new(DIGEST.to_owned(), true);
        let graphs = [("data", first.as_str())];
        let (got, _) = exchange(&mut foreign, "inv1", &inverse, &graphs);
        assert_same_graph(&got, &oracle(&inverse, &graphs), "inverse, first graph");
        assert_eq!(foreign.graph_modes, ["full"]);
        let graphs = [("data", second.as_str())];
        let (got, _) = exchange(&mut foreign, "inv2", &inverse, &graphs);
        assert_same_graph(&got, &oracle(&inverse, &graphs), "inverse path");
        assert_eq!(foreign.graph_modes, ["full"]);
    }
}
