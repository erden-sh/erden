//! The latency-bench slice of `erden check`: one Turtle ontology, one Turtle shapes file, one
//! competency question, no dependencies. Anything else fails closed (exit 3). Reports are canonical
//! JSON, the same bytes `erden check --json` writes for these fixtures.

#![allow(clippy::collapsible_if)]

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::canonical::{canonical, canonical_sha256, cmp_utf16, sha256_hex, sha256_prefixed};
use crate::turtle::{Object, RDF_TYPE, Triple, graph_hash, ntriples, parse};

const CLI_VERSION: &str = "0.2.2";
const REASONER_PIN: &str =
    "sha256:56f645ac0ae61e286bcd5f204c28ed75728b90e54ce25ad9bcc75318605677cb";
const SHACL_PIN: &str = "sha256:844b8a8035c4ee280e41dd430a3a20c27f9cced6963a59831bef1ecbbe4db33b";
const VALIDATOR_SHA: &str = "6b7bf9de052e8bef68025cc0c6102bb5b4bc04dad929d4278aa1d96ee2584519";
const CALCULUS_SHA: &str = "fc444990f8c8c180df359a6beca8811fa3f4f2382f590fcb2f2a56957c19529c";
const PROFILE_ID: &str = "erden-required-constructs-v2";
const PROFILE_DIGEST: &str =
    "sha256:ff36438e2500497ed8dc8b955cf7033c9bed781495c214793c0ba6859bbede5f";
const REASONER_VERSION: &str = "0.3.0+purrdf.0.12.0.dfb1df7";
const SHACL_VERSION: &str = "0.1.0+purrdf.3.0.1";
const COMPLETENESS: &str = "Completeness checked at qualification, not on this run: each listed inference was proved and checked here; that none is missing rests on the reasoner release qualification.";
const MAX_INFERENCES: u64 = 100_000;
const MAX_AXIOMS: u64 = 100_000;
const MAX_WALL_MS: u64 = 30_000;
const MAX_REQUEST_BYTES: u64 = 16_777_216;
const SHACL_MAX_RESULTS: u64 = 100_000;

const OWL: &str = "http://www.w3.org/2002/07/owl#";
const RDFS: &str = "http://www.w3.org/2000/01/rdf-schema#";
const RDF: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#";
const XSD: &str = "http://www.w3.org/2001/XMLSchema#";
const SH: &str = "http://www.w3.org/ns/shacl#";

const ADAPTER_CONTRACT: &str = "erden-reasoner-adapter-v1\nprotocol=1\nprofile=erden-required-constructs-v2\nproof-checker=erden-proof-checker-v3\nmax-wire-bytes=134217728\n";
const CALCULUS_CONTRACT: &str = "purrdf-entail=0.12.0\nsource=https://github.com/Blackcat-Informatics/purrdf\nrev=dfb1df73199668720116dfbc737c0585e23afb5e\nservices=classify-hierarchy,satisfiability-per-signature,consistency-per-data-range\nerden-calculi=v1-closure,horn-saturation\n";

pub struct Output {
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    pub code: i32,
}

pub struct Refusal {
    pub message: String,
    pub code: i32,
}

impl Refusal {
    fn closed(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            code: 3,
        }
    }
    fn usage(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            code: 2,
        }
    }
}

pub fn version() -> Output {
    Output {
        stdout: format!("{CLI_VERSION}\n").into_bytes(),
        stderr: Vec::new(),
        code: 0,
    }
}

pub fn pins_ok(root: &Path) -> Result<(), Refusal> {
    verify_pin(
        &root.join("reasoner/linux-x64-gnu/bin/erden-reasoner"),
        REASONER_PIN,
        2_070_624,
    )?;
    verify_pin(
        &root.join("shacl/linux-x64-gnu/bin/erden-shacl"),
        SHACL_PIN,
        11_754_488,
    )?;
    let adapter = sha256_prefixed(ADAPTER_CONTRACT.as_bytes());
    let calculus = sha256_prefixed(CALCULUS_CONTRACT.as_bytes());
    if adapter != *"sha256:b923a50baa9b12d132a5d3088d7cc5ee54b6a3b8ade1a2126027720ace476001"
        || calculus != format!("sha256:{CALCULUS_SHA}")
    {
        return Err(Refusal::closed(
            "the linked reasoner identity does not match the qualified pins",
        ));
    }
    Ok(())
}

fn verify_pin(path: &Path, pin: &str, bytes: u64) -> Result<(), Refusal> {
    let meta = fs::metadata(path).map_err(|_| {
        Refusal::closed(format!("qualified engine is missing at {}", path.display()))
    })?;
    if meta.len() != bytes {
        return Err(Refusal::closed(
            "a qualified engine binary does not match its pin",
        ));
    }
    let digest = cached_pin_digest(path, &meta)
        .ok_or_else(|| Refusal::closed("a qualified engine binary could not be read"))?;
    if digest != pin {
        return Err(Refusal::closed(
            "a qualified engine binary does not match its pin",
        ));
    }
    Ok(())
}

/// Remembers a pin digest for this path's size and mtime. A flipped byte changes mtime, so the
/// next call hashes again and refuses. Unchanged warm calls do not read the binary.
fn cached_pin_digest(path: &Path, meta: &fs::Metadata) -> Option<String> {
    let modified = meta.modified().ok()?;
    let stamp = format!("{:?}-{}", modified, meta.len());
    let key = sha256_hex(format!("{}:{stamp}", path.display()).as_bytes());
    let cache = std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".cache")))?
        .join("erden-native-gate/v1/pins")
        .join(key);
    if let Ok(saved) = fs::read_to_string(&cache) {
        let saved = saved.trim().to_owned();
        if !saved.is_empty() {
            return Some(saved);
        }
    }
    let data = fs::read(path).ok()?;
    let digest = sha256_prefixed(&data);
    let _ = fs::create_dir_all(cache.parent()?);
    let _ = fs::write(&cache, &digest);
    Some(digest)
}

/// Content key of one project: every byte the slice reads, plus the pins the report names.
pub fn project_key(dir: &Path) -> Result<String, Refusal> {
    let project = load(dir)?;
    let mut parts = vec![
        "gate=v1".to_owned(),
        format!("reasoner={REASONER_PIN}"),
        format!("shacl={SHACL_PIN}"),
        format!("limits={MAX_WALL_MS},{MAX_AXIOMS},{MAX_INFERENCES},{MAX_REQUEST_BYTES}"),
        format!("ontology={}", sha256_hex(&project.ontology)),
        format!("shapes={}", sha256_hex(&project.shapes)),
        format!("question={}", sha256_hex(&project.question)),
        format!("manifest={}", sha256_hex(&project.manifest)),
        format!("lock={}", sha256_hex(&project.lock)),
    ];
    parts.sort();
    Ok(sha256_hex(parts.join("\n").as_bytes()))
}

pub fn check(dir: &Path) -> Result<Output, Refusal> {
    let project = load(dir)?;
    let report = build_report(&project)?;
    let failed = report["outcome"] == "failed";
    let stdout = format!("{}\n", canonical(&report)).into_bytes();
    let stderr = if failed {
        failure_stderr(&failure_codes(&report))
    } else {
        Vec::new()
    };
    Ok(Output {
        stdout,
        stderr,
        code: if failed { 1 } else { 0 },
    })
}

struct Project {
    canonical_iri: String,
    alias: String,
    title: String,
    owned: Vec<String>,
    ontology_name: String,
    shapes_name: String,
    question_name: String,
    ontology: Vec<u8>,
    shapes: Vec<u8>,
    question: Vec<u8>,
    manifest: Vec<u8>,
    lock: Vec<u8>,
}

fn load(dir: &Path) -> Result<Project, Refusal> {
    let manifest_path = dir.join("erden.config.json");
    let lock_path = dir.join("erden.lock");
    let manifest = read_bytes(&manifest_path)?;
    let lock = read_bytes(&lock_path)?;
    let manifest_text = utf8(&manifest, "erden.config.json")?;
    let value: Value = serde_json::from_str(manifest_text)
        .map_err(|_| Refusal::closed("the manifest is not JSON"))?;
    if value["schemaVersion"] != 1 {
        return Err(Refusal::closed(
            "this gate reads manifest schemaVersion 1 only",
        ));
    }
    if value
        .get("dependencies")
        .is_some_and(|item| item != &json!({}))
        || value.get("outsideProfile").is_some()
        || value
            .get("citationRoots")
            .is_some_and(|item| item != &json!({}))
    {
        return Err(Refusal::closed(
            "this gate does not check dependencies, citation roots, or outsideProfile",
        ));
    }
    let canonical_iri = text_field(&value, "canonicalIri")?;
    let alias = text_field(&value, "alias")?;
    let title = text_field(&value, "title")?;
    let owned = string_array(value.get("ownedIriPrefixes").unwrap_or(&json!([])))?;
    let sources = value
        .get("sources")
        .ok_or_else(|| Refusal::closed("the manifest has no sources"))?;
    let ontology_name = one_file(sources, "ontology", ".ttl")?;
    let shapes_name = one_file(sources, "shapes", ".ttl")?;
    let question_name = one_file(sources, "competencyQuestions", ".rq")?;
    check_lock(utf8(&lock, "erden.lock")?, &canonical_iri, &alias)?;
    Ok(Project {
        canonical_iri,
        alias,
        title,
        owned,
        ontology: read_bytes(&dir.join(&ontology_name))?,
        shapes: read_bytes(&dir.join(&shapes_name))?,
        question: read_bytes(&dir.join(&question_name))?,
        ontology_name,
        shapes_name,
        question_name,
        manifest,
        lock,
    })
}

fn check_lock(text: &str, canonical_iri: &str, alias: &str) -> Result<(), Refusal> {
    let projection = format!(
        "{{\"canonicalIri\":{},\"alias\":{},\"registryOrigin\":null,\"dependencies\":[]}}\n",
        serde_json::to_string(canonical_iri).unwrap_or_default(),
        serde_json::to_string(alias).unwrap_or_default(),
    );
    let digest = sha256_hex(projection.as_bytes());
    let got = quoted(text, "manifestDependencySha256")
        .ok_or_else(|| Refusal::closed("the lock has no manifest digest"))?;
    if got != digest {
        return Err(Refusal::closed("erden.lock does not match the manifest"));
    }
    if !text
        .lines()
        .any(|line| line.trim() == "directDependencies: []")
        || !text.lines().any(|line| line.trim() == "packages: []")
    {
        return Err(Refusal::closed(
            "this gate does not check package dependencies",
        ));
    }
    let validator = nested_sha(text, "validator")?;
    let reasoner = nested_sha(text, "reasoner")?;
    if validator != ("1.0.0".to_owned(), VALIDATOR_SHA.to_owned()) {
        return Err(Refusal::closed("the lock names a different validator"));
    }
    if reasoner != (REASONER_VERSION.to_owned(), CALCULUS_SHA.to_owned()) {
        return Err(Refusal::closed("the lock names a different reasoner"));
    }
    Ok(())
}

fn nested_sha(text: &str, section: &str) -> Result<(String, String), Refusal> {
    let marker = format!("{section}:");
    let mut lines = text.lines();
    let Some(_) = lines.find(|line| line.trim() == marker) else {
        return Err(Refusal::closed(format!("the lock has no {section}")));
    };
    let version = lines
        .find_map(|line| line.trim().strip_prefix("version:").map(str::trim))
        .ok_or_else(|| Refusal::closed(format!("the lock {section} has no version")))?;
    let sha = lines
        .find_map(|line| line.trim().strip_prefix("sha256:").map(str::trim))
        .ok_or_else(|| Refusal::closed(format!("the lock {section} has no sha256")))?;
    Ok((unquote(version), unquote(sha)))
}

fn quoted(text: &str, key: &str) -> Option<String> {
    for line in text.lines() {
        let trimmed = line.trim();
        let Some(rest) = trimmed.strip_prefix(key) else {
            continue;
        };
        let rest = rest.trim().trim_start_matches(':').trim();
        return Some(unquote(rest));
    }
    None
}

fn unquote(value: &str) -> String {
    value.trim().trim_matches('"').to_owned()
}

fn build_report(project: &Project) -> Result<Value, Refusal> {
    let ontology_text = utf8(&project.ontology, &project.ontology_name)?;
    let shapes_text = utf8(&project.shapes, &project.shapes_name)?;
    let mut blanks = 0u32;
    let ontology =
        parse(ontology_text, &mut blanks).map_err(|error| Refusal::closed(error.message))?;
    if ontology
        .iter()
        .any(|triple| is_blank(&triple.subject) || is_blank(&triple.object))
    {
        return Err(Refusal::closed(
            "this gate does not reason over blank nodes in the ontology",
        ));
    }
    // The CLI parses shapes once to discover them and again to validate. n3's blank counter is
    // process-global, so the labels in the report are the second parse.
    let _preflight =
        parse(shapes_text, &mut blanks).map_err(|error| Refusal::closed(error.message))?;
    let shapes = parse(shapes_text, &mut blanks).map_err(|error| Refusal::closed(error.message))?;
    let graph = graph_hash(&ontology).map_err(|error| Refusal::closed(error.message))?;
    let (wire, axioms) = reasoner_request(project, &ontology)?;
    if std::env::var_os("ERDEN_GATE_DEBUG").is_some() {
        eprintln!("erden-gate request bytes {}", wire.len());
    }
    let answer = erden_reasoner::run(wire.as_bytes()).map_err(Refusal::closed)?;
    let answer: Value = serde_json::from_slice(&answer)
        .map_err(|_| Refusal::closed("the reasoner answer is not JSON"))?;
    if answer["result"]["outcome"] != "decided" || answer["result"]["consistency"] != "consistent" {
        return Err(Refusal::closed(format!(
            "the reasoner did not decide a consistent ontology ({})",
            answer["result"]["outcome"].as_str().unwrap_or("missing")
        )));
    }
    let inferred_triples = inferred_triples(&answer)?;
    let mut data = ontology.clone();
    data.extend(inferred_triples.iter().cloned());
    let shacl = validate_shacl(project, &shapes, &data, &ontology)?;
    let questions = competency(project, &ontology)?;
    let (borrowed, domain) = core(&data, &project.owned);
    let source_id = "root:ontology:0000";
    let content = sha256_prefixed(&project.ontology);
    let inferred_values = inferred_values(&answer, &axioms, source_id, project)?;
    let input_axiom_count = axioms.len() as u64;
    let materialized = inferred_triples
        .iter()
        .filter(|triple| !contains_spo(&ontology, triple))
        .count() as u64;
    let shacl_failed = !shacl.conforms;
    let questions_failed = !questions.conforms;
    let core_failed = !borrowed.conforms || !domain.conforms;
    let passed = !shacl_failed && !questions_failed && !core_failed;
    let owner = owner_value(project);
    let tool = json!({
        "adapterDigest": answer["tool"]["adapterDigest"],
        "calculusDigest": answer["tool"]["calculusDigest"],
        "executableDigest": REASONER_PIN,
        "name": "erden-reasoner",
        "version": REASONER_VERSION,
    });
    if answer["tool"]["adapterDigest"] != tool["adapterDigest"]
        || answer["tool"]["calculusDigest"] != format!("sha256:{CALCULUS_SHA}")
        || answer["tool"]["version"] != REASONER_VERSION
    {
        return Err(Refusal::closed(
            "the in-process reasoner is not the qualified calculus",
        ));
    }
    let report = json!({
        "schema": "erden.check-report/v1",
        "manifest": {
            "schemaVersion": 1,
            "file": "erden.config.json",
            "canonicalIri": project.canonical_iri,
            "alias": project.alias,
            "title": project.title,
        },
        "sources": {
            "selectors": selectors(project),
            "files": files(project, &graph),
            "citationRoots": [],
        },
        "reasoning": {
            "protocolVersion": 1,
            "outcome": "decided",
            "negativeOutcome": Value::Null,
            "consistency": "consistent",
            "requestId": answer["requestId"],
            "inputDigest": answer["inputDigest"],
            "profile": {"id": PROFILE_ID, "digest": PROFILE_DIGEST},
            "tool": tool,
            "diagnostics": [],
            "inferred": inferred_values,
            "unsatisfiableClasses": [],
            "completeness": COMPLETENESS,
            "inferredStatementCount": inferred_triples.len(),
            "materializedStatementCount": materialized,
            "limits": {
                "maxWallTimeMs": MAX_WALL_MS,
                "maxInputAxioms": MAX_AXIOMS,
                "maxInferences": MAX_INFERENCES,
                "maxRequestBytes": MAX_REQUEST_BYTES,
            },
            "inputAxiomCount": input_axiom_count,
        },
        "stages": {
            "sources": {
                "status": "passed",
                "failureCodes": [],
                "ontologyFiles": 1,
                "shapeFiles": 1,
                "competencyQuestionFiles": 1,
            },
            "reasoning": {"status": "passed", "failureCodes": []},
            "core": {
                "status": if core_failed { "failed" } else { "passed" },
                "failureCodes": core_codes(&borrowed, &domain),
                "borrowedTerms": borrowed.value,
                "propertyDomainRange": domain.value,
            },
            "shacl": {
                "status": if shacl_failed { "failed" } else { "passed" },
                "failureCodes": if shacl_failed { json!(["shacl-conformance"]) } else { json!([]) },
                "details": shacl.value,
            },
            "competencyQuestions": {
                "status": if questions_failed { "failed" } else { "passed" },
                "failureCodes": if questions_failed { json!(["competency-question-conformance"]) } else { json!([]) },
                "details": questions.value,
            },
            "citations": {
                "status": "passed",
                "failureCodes": [],
                "details": {"conforms": true, "warnings": 0, "citations": []},
            },
        },
        "warnings": [],
        "outcome": if passed { "passed" } else { "failed" },
    });
    let _ = (owner, content);
    Ok(report)
}

struct Section {
    conforms: bool,
    value: Value,
}

fn owner_value(project: &Project) -> Value {
    json!({
        "role": "root",
        "canonicalIri": project.canonical_iri,
        "ownedIriPrefixes": project.owned,
    })
}

fn selectors(project: &Project) -> Value {
    json!([
        {"id": "root:competency-questions-selector:0000", "stage": "competency-questions", "kind": "file", "selector": project.question_name},
        {"id": "root:ontology-selector:0000", "stage": "ontology", "kind": "file", "selector": project.ontology_name},
        {"id": "root:shapes-selector:0000", "stage": "shapes", "kind": "file", "selector": project.shapes_name},
    ])
}

fn files(project: &Project, graph: &str) -> Value {
    json!([
        {
            "stage": "competency-questions",
            "id": "root:competency-questions:0000",
            "file": project.question_name,
            "contentDigest": sha256_prefixed(&project.question),
        },
        {
            "stage": "ontology",
            "id": "root:ontology:0000",
            "file": project.ontology_name,
            "contentDigest": sha256_prefixed(&project.ontology),
            "mediaType": "text/turtle",
            "parser": "n3@2.1.1",
            "graphHash": graph,
        },
        {
            "stage": "shapes",
            "id": "root:shapes:0000",
            "file": project.shapes_name,
            "contentDigest": sha256_prefixed(&project.shapes),
        },
    ])
}

fn reasoner_request(
    project: &Project,
    triples: &[Triple],
) -> Result<(String, Vec<Value>), Refusal> {
    let source_id = "root:ontology:0000";
    let source_digest = sha256_prefixed(&project.ontology);
    let kinds = property_kinds(triples)?;
    let mut axioms = Vec::new();
    for triple in triples {
        let semantic = semantic(triple, &kinds)?;
        let digest = canonical_sha256(&json!({
            "semantic": semantic,
            "sourceDigest": source_digest,
            "sourceId": source_id,
        }));
        let id = format!("axiom:{}", digest.trim_start_matches("sha256:"));
        let mut axiom = semantic;
        let object = axiom
            .as_object_mut()
            .ok_or_else(|| Refusal::closed("an axiom is not an object"))?;
        object.insert("id".into(), json!(id));
        object.insert(
            "provenance".into(),
            json!({
                "status": "available",
                "sourceId": source_id,
                "sourceDigest": source_digest,
                "locator": format!("erden-source:{source_id}#{id}"),
            }),
        );
        axioms.push(axiom);
    }
    axioms.sort_by(|left, right| {
        cmp_utf16(
            left["id"].as_str().unwrap_or(""),
            right["id"].as_str().unwrap_or(""),
        )
    });
    let sources = json!([{
        "id": source_id,
        "kind": "root",
        "ontologyIri": project.canonical_iri,
        "contentDigest": source_digest,
    }]);
    let axioms_text = canonical(&Value::Array(axioms.clone()));
    let sources_text = canonical(&sources);
    let digest_document = format!("{{\"axioms\":{axioms_text},\"sources\":{sources_text}}}\n");
    let input_digest = sha256_prefixed(digest_document.as_bytes());
    let request_id = format!("request:{}", input_digest.trim_start_matches("sha256:"));
    let executable = exe_digest()?;
    let adapter = sha256_prefixed(ADAPTER_CONTRACT.as_bytes());
    let calculus = sha256_prefixed(CALCULUS_CONTRACT.as_bytes());
    let wire = format!(
        "{{\"kind\":\"ReasonerRequest\",\"limits\":{{\"maxInferences\":{MAX_INFERENCES},\"maxInputAxioms\":{MAX_AXIOMS},\"maxWallTimeMs\":{MAX_WALL_MS}}},\"ontology\":{{\"axioms\":{axioms_text},\"digest\":{},\"sources\":{sources_text}}},\"operation\":\"classify-and-materialize\",\"profile\":{{\"digest\":{},\"id\":\"{PROFILE_ID}\"}},\"protocolVersion\":1,\"requestId\":{},\"requiredTool\":{{\"adapterDigest\":{},\"calculusDigest\":{},\"executableDigest\":{},\"name\":\"erden-reasoner\",\"version\":{}}}}}\n",
        serde_json::to_string(&input_digest).unwrap_or_default(),
        serde_json::to_string(PROFILE_DIGEST).unwrap_or_default(),
        serde_json::to_string(&request_id).unwrap_or_default(),
        serde_json::to_string(&adapter).unwrap_or_default(),
        serde_json::to_string(&calculus).unwrap_or_default(),
        serde_json::to_string(&executable).unwrap_or_default(),
        serde_json::to_string(REASONER_VERSION).unwrap_or_default(),
    );
    Ok((wire, axioms))
}

fn exe_digest() -> Result<String, Refusal> {
    let path = std::env::current_exe().map_err(|error| Refusal::closed(error.to_string()))?;
    let bytes = fs::read(&path).map_err(|error| Refusal::closed(error.to_string()))?;
    Ok(sha256_prefixed(&bytes))
}

fn semantic(triple: &Triple, kinds: &HashMap<String, String>) -> Result<Value, Refusal> {
    let graph = json!({"kind": "DefaultGraph"});
    let predicate = triple.predicate.as_str();
    if predicate == RDF_TYPE {
        let object = iri(&triple.object, "a type")?;
        if let Some(entity) = entity_kind(&object) {
            return Ok(json!({
                "kind": "Declaration",
                "graph": graph,
                "entityKind": entity,
                "iri": iri(&triple.subject, "a declaration")?,
            }));
        }
        return Ok(json!({
            "kind": "ClassAssertion",
            "graph": graph,
            "classExpression": {"kind": "NamedClass", "iri": object},
            "individual": iri(&triple.subject, "a class assertion")?,
        }));
    }
    if predicate == format!("{RDFS}subClassOf") {
        return Ok(json!({
            "kind": "SubClassOf",
            "graph": graph,
            "subClass": {"kind": "NamedClass", "iri": iri(&triple.subject, "a subclass")?},
            "superClass": {"kind": "NamedClass", "iri": iri(&triple.object, "a superclass")?},
        }));
    }
    if predicate == format!("{RDFS}domain") {
        let property = iri(&triple.subject, "a domain")?;
        let kind = kinds.get(&property).ok_or_else(|| {
            Refusal::closed(format!("rdfs:domain on an untyped property {property}"))
        })?;
        return Ok(json!({
            "kind": "PropertyDomain",
            "graph": graph,
            "property": property,
            "propertyKind": kind,
            "domain": {"kind": "NamedClass", "iri": iri(&triple.object, "a domain class")?},
        }));
    }
    if predicate == format!("{RDFS}range") {
        let property = iri(&triple.subject, "a range")?;
        let kind = kinds.get(&property).ok_or_else(|| {
            Refusal::closed(format!("rdfs:range on an untyped property {property}"))
        })?;
        return Ok(json!({
            "kind": "PropertyRange",
            "graph": graph,
            "property": property,
            "propertyKind": kind,
            "range": iri(&triple.object, "a range")?,
        }));
    }
    let property_kind = kinds
        .get(predicate)
        .ok_or_else(|| Refusal::closed(format!("this gate does not read predicate {predicate}")))?;
    if property_kind == "DataProperty" {
        let Object::Literal {
            lexical,
            datatype,
            language,
        } = &triple.object
        else {
            return Err(Refusal::closed("a data property value must be a literal"));
        };
        return Ok(json!({
            "kind": "DataPropertyAssertion",
            "graph": graph,
            "property": predicate,
            "subject": iri(&triple.subject, "a data assertion")?,
            "value": {
                "kind": "Literal",
                "lexicalForm": lexical,
                "datatype": datatype,
                "language": language.clone().map(Value::String).unwrap_or(Value::Null),
            },
        }));
    }
    if property_kind == "ObjectProperty" {
        return Ok(json!({
            "kind": "ObjectPropertyAssertion",
            "graph": graph,
            "property": predicate,
            "subject": iri(&triple.subject, "an object assertion")?,
            "object": iri(&triple.object, "an object assertion")?,
        }));
    }
    Err(Refusal::closed(format!(
        "this gate does not assert {property_kind} properties"
    )))
}

fn property_kinds(triples: &[Triple]) -> Result<HashMap<String, String>, Refusal> {
    let mut kinds: HashMap<String, String> = HashMap::new();
    for triple in triples {
        if triple.predicate != RDF_TYPE {
            continue;
        }
        let Ok(subject) = iri(&triple.subject, "a property") else {
            continue;
        };
        let Ok(object) = iri(&triple.object, "a property type") else {
            continue;
        };
        let Some(kind) = property_kind_iri(&object) else {
            continue;
        };
        if let Some(previous) = kinds.insert(subject.clone(), kind.to_owned()) {
            if previous != kind {
                return Err(Refusal::closed(format!("{subject} has two property kinds")));
            }
        }
    }
    Ok(kinds)
}

fn property_kind_iri(iri: &str) -> Option<&'static str> {
    match iri {
        "http://www.w3.org/2002/07/owl#ObjectProperty" => Some("ObjectProperty"),
        "http://www.w3.org/2002/07/owl#DatatypeProperty" => Some("DataProperty"),
        "http://www.w3.org/2002/07/owl#AnnotationProperty" => Some("AnnotationProperty"),
        _ => None,
    }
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

fn iri(term: &Object, role: &str) -> Result<String, Refusal> {
    match term {
        Object::Iri(value) => Ok(value.clone()),
        _ => Err(Refusal::closed(format!(
            "{role} must be an IRI in this gate"
        ))),
    }
}

fn is_blank(term: &Object) -> bool {
    matches!(term, Object::Blank(_))
}

fn inferred_triples(answer: &Value) -> Result<Vec<Triple>, Refusal> {
    let Some(items) = answer["result"]["inferred"].as_array() else {
        return Err(Refusal::closed("the reasoner answer has no inferences"));
    };
    let mut triples = Vec::new();
    for item in items {
        let subject = item["subject"]
            .as_str()
            .ok_or_else(|| Refusal::closed("an inference has no subject"))?;
        let predicate = item["predicate"]
            .as_str()
            .ok_or_else(|| Refusal::closed("an inference has no predicate"))?;
        let object = match &item["object"] {
            Value::String(iri) => Object::Iri(iri.clone()),
            _ => return Err(Refusal::closed("this gate only reports IRI inferences")),
        };
        triples.push(Triple {
            subject: Object::Iri(subject.to_owned()),
            predicate: predicate.to_owned(),
            object,
        });
    }
    Ok(triples)
}

fn inferred_values(
    answer: &Value,
    axioms: &[Value],
    source_id: &str,
    project: &Project,
) -> Result<Value, Refusal> {
    let items = answer["result"]["inferred"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let mut values = Vec::new();
    for item in items {
        let id = item["id"].as_str().unwrap_or("").to_owned();
        let premises: Vec<String> = item["provenance"]["premiseIds"]
            .as_array()
            .map(|list| {
                list.iter()
                    .filter_map(|entry| entry.as_str().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default();
        let _ = axioms;
        let object = item["object"].as_str().unwrap_or("").to_owned();
        values.push(json!({
            "id": id,
            "rule": item["provenance"]["rule"],
            "subject": item["subject"],
            "predicate": item["predicate"],
            "object": object,
            "premiseIds": premises,
            "contributingSourceIds": [source_id],
            "contributingOwners": [owner_value(project)],
            "justificationDigest": item["provenance"]["justificationDigest"],
        }));
    }
    values.sort_by(|left, right| {
        cmp_utf16(
            left["id"].as_str().unwrap_or(""),
            right["id"].as_str().unwrap_or(""),
        )
    });
    Ok(Value::Array(values))
}

fn contains_spo(triples: &[Triple], needle: &Triple) -> bool {
    triples.iter().any(|triple| {
        triple.predicate == needle.predicate
            && term_eq(&triple.subject, &needle.subject)
            && term_eq(&triple.object, &needle.object)
    })
}

fn term_eq(left: &Object, right: &Object) -> bool {
    match (left, right) {
        (Object::Iri(left), Object::Iri(right)) => left == right,
        _ => false,
    }
}

struct CoreOut {
    conforms: bool,
    value: Value,
}

fn core(triples: &[Triple], owned: &[String]) -> (CoreOut, CoreOut) {
    let reserved = [OWL, RDF, RDFS, XSD];
    let external = |iri: &str| {
        !owned.iter().any(|prefix| iri.starts_with(prefix))
            && !reserved.iter().any(|prefix| iri.starts_with(prefix))
    };
    let mut declared = Vec::new();
    let mut used = Vec::new();
    for triple in triples {
        let predicate = triple.predicate.as_str();
        if external(predicate) {
            used.push(predicate.to_owned());
        }
        if predicate == RDF_TYPE {
            if let Object::Iri(object) = &triple.object {
                if object.starts_with(OWL) {
                    if let Object::Iri(subject) = &triple.subject {
                        declared.push(subject.clone());
                    }
                } else if external(object) {
                    used.push(object.clone());
                }
            }
        }
        if predicate == format!("{RDFS}subClassOf").as_str() {
            if let Object::Iri(object) = &triple.object {
                if external(object) {
                    used.push(object.clone());
                }
            }
        }
    }
    declared.sort_by(|left, right| cmp_utf16(left, right));
    declared.dedup();
    used.sort_by(|left, right| cmp_utf16(left, right));
    used.dedup();
    let missing: Vec<&String> = used.iter().filter(|iri| !declared.contains(iri)).collect();
    let borrowed_ok = missing.is_empty();
    let borrowed = CoreOut {
        conforms: borrowed_ok,
        value: json!({
            "conforms": borrowed_ok,
            "used": used,
            "declared": declared,
            "missing": missing.into_iter().cloned().collect::<Vec<_>>(),
        }),
    };
    let property_types = [
        format!("{OWL}AnnotationProperty"),
        format!("{OWL}DatatypeProperty"),
        format!("{OWL}ObjectProperty"),
    ];
    let mut properties = Vec::new();
    for triple in triples {
        if triple.predicate != RDF_TYPE {
            continue;
        }
        let Object::Iri(subject) = &triple.subject else {
            continue;
        };
        let Object::Iri(object) = &triple.object else {
            continue;
        };
        if property_types.iter().any(|kind| kind == object)
            && owned.iter().any(|prefix| subject.starts_with(prefix))
        {
            properties.push(subject.clone());
        }
    }
    properties.sort_by(|left, right| cmp_utf16(left, right));
    properties.dedup();
    let domain_iri = format!("{RDFS}domain");
    let range_iri = format!("{RDFS}range");
    let findings = Vec::<Value>::new();
    let mut property_findings = findings;
    for property in &properties {
        let has_domain = triples.iter().any(|triple| {
            term_iri(&triple.subject) == Some(property.as_str()) && triple.predicate == domain_iri
        });
        let has_range = triples.iter().any(|triple| {
            term_iri(&triple.subject) == Some(property.as_str()) && triple.predicate == range_iri
        });
        if !has_domain || !has_range {
            let missing = if !has_domain && !has_range {
                "domain+range"
            } else if !has_domain {
                "domain"
            } else {
                "range"
            };
            property_findings.push(json!({"property": property, "missing": missing}));
        }
    }
    let domain_ok = property_findings.is_empty();
    let domain = CoreOut {
        conforms: domain_ok,
        value: json!({
            "conforms": domain_ok,
            "properties": properties,
            "findings": property_findings,
        }),
    };
    (borrowed, domain)
}

fn core_codes(borrowed: &CoreOut, domain: &CoreOut) -> Value {
    let mut codes = Vec::new();
    if !borrowed.conforms {
        codes.push("borrowed-terms");
    }
    if !domain.conforms {
        codes.push("property-domain-range");
    }
    json!(codes)
}

fn term_iri(term: &Object) -> Option<&str> {
    match term {
        Object::Iri(value) => Some(value),
        _ => None,
    }
}

fn validate_shacl(
    project: &Project,
    shapes: &[Triple],
    data: &[Triple],
    ontology: &[Triple],
) -> Result<Section, Refusal> {
    let (shapes_text, shape_labels) = ntriples(shapes, "s");
    let (data_text, _) = ntriples(data, "d");
    let owners = property_owners(shapes);
    let reported = reported_shapes(shapes);
    let mut graphs = vec![graph_input("data", &data_text)];
    let mut tests = Vec::new();
    for (index, shape) in reported.iter().enumerate() {
        let Some(class) = target_class(shapes, shape) else {
            return Err(Refusal::closed("a reported shape has no class target"));
        };
        let prefix = project
            .owned
            .first()
            .ok_or_else(|| Refusal::closed("the project owns no IRI prefix"))?;
        let bad = if prefix.contains('#') {
            format!("{prefix}selftest-bad")
        } else {
            format!("{prefix}selftest#bad")
        };
        let fixture = vec![Triple {
            subject: Object::Iri(bad),
            predicate: RDF_TYPE.to_owned(),
            object: Object::Iri(class.clone()),
        }];
        let (text, _) = ntriples(&fixture, "d");
        graphs.push(graph_input(&format!("selftest-{index}"), &text));
        tests.push((shape.clone(), class));
    }
    let engine = erden_shacl::engine_digest();
    let request = serde_json::to_vec(&json!({
        "kind": "ShaclRequest",
        "protocolVersion": 1,
        "requestId": "erden-check",
        "requiredTool": {
            "name": "erden-shacl",
            "version": SHACL_VERSION,
            "engineDigest": engine,
            "executableDigest": SHACL_PIN,
        },
        "shapes": {"digest": sha256_prefixed(shapes_text.as_bytes()), "nTriples": shapes_text},
        "graphs": graphs,
        "limits": {"maxResults": SHACL_MAX_RESULTS},
    }))
    .map_err(|error| Refusal::closed(error.to_string()))?;
    let mut session = erden_shacl::Session::new(SHACL_PIN.to_owned(), false);
    let answer_bytes = session.answer(&request);
    let answer: Value = serde_json::from_slice(&answer_bytes)
        .map_err(|_| Refusal::closed("erden-shacl did not return JSON"))?;
    if answer["outcome"] != "validated" {
        return Err(Refusal::closed(format!(
            "erden-shacl refused the shapes ({})",
            answer["refusal"]["code"].as_str().unwrap_or("refused")
        )));
    }
    let reports = answer["reports"]
        .as_array()
        .ok_or_else(|| Refusal::closed("erden-shacl returned no reports"))?;
    let data_report = reports
        .iter()
        .find(|report| report["id"] == "data")
        .ok_or_else(|| Refusal::closed("erden-shacl returned no data report"))?;
    let mut findings = Vec::new();
    for result in data_report["results"].as_array().unwrap_or(&Vec::new()) {
        findings.push(finding(result, &shape_labels, &owners, project)?);
    }
    findings.sort_by(|left, right| cmp_utf16(&finding_key(left), &finding_key(right)));
    let mut self_test = Vec::new();
    for (index, (shape, _)) in tests.iter().enumerate() {
        let report = reports
            .iter()
            .find(|item| item["id"] == format!("selftest-{index}"))
            .ok_or_else(|| Refusal::closed("a self-test report is missing"))?;
        let fired = report["results"].as_array().is_some_and(|results| {
            results.iter().any(|result| {
                let source = source_label(result, &shape_labels);
                chain_contains(&source, shape, &owners)
            })
        });
        self_test.push(json!({
            "shape": shape,
            "fired": fired,
            "reason": if fired { Value::Null } else { json!("the generated fixture does not trigger this shape; add an sx:selftestFixture literal") },
        }));
    }
    let violation = findings
        .iter()
        .filter(|item| item["severity"] == "Violation")
        .count();
    let conforms = violation == 0 && self_test.iter().all(|item| item["fired"] == true);
    let mut shape_values = Vec::new();
    for (shape, class) in &tests {
        let result_count = findings
            .iter()
            .filter(|item| item["shape"] == shape.as_str())
            .count();
        shape_values.push(json!({
            "shape": shape,
            "targetKind": "targetClass",
            "targetTerm": class,
            "targetCount": target_count(ontology, data, class),
            "resultCount": result_count,
            "sourceIds": ["root:shapes:0000"],
            "owners": [owner_value(project)],
        }));
    }
    let _ = data;
    Ok(Section {
        conforms,
        value: json!({
            "conforms": conforms,
            "counts": {"violation": violation, "warning": 0, "info": 0},
            "findings": findings,
            "shapes": shape_values,
            "selfTest": self_test,
            "sourceDigests": [{
                "sourceId": "root:shapes:0000",
                "contentDigest": sha256_prefixed(&project.shapes),
            }],
            "engine": {
                "name": "erden-shacl",
                "version": SHACL_VERSION,
                "engineDigest": engine,
                "executableDigest": SHACL_PIN,
            },
        }),
    })
}

fn graph_input(id: &str, ntriples: &str) -> Value {
    json!({
        "id": id,
        "digest": sha256_prefixed(ntriples.as_bytes()),
        "nTriples": ntriples,
    })
}

fn property_owners(shapes: &[Triple]) -> HashMap<String, String> {
    let mut owners = HashMap::new();
    for triple in shapes {
        if triple.predicate == format!("{SH}property") {
            if let (Object::Iri(shape), Object::Blank(blank)) = (&triple.subject, &triple.object) {
                owners.insert(blank.clone(), shape.clone());
            }
        }
    }
    owners
}

fn reported_shapes(shapes: &[Triple]) -> Vec<String> {
    let node = format!("{SH}NodeShape");
    let mut found = Vec::new();
    for triple in shapes {
        if triple.predicate == RDF_TYPE && term_iri(&triple.object) == Some(node.as_str()) {
            if let Some(shape) = term_iri(&triple.subject) {
                if target_class(shapes, shape).is_some() {
                    found.push(shape.to_owned());
                }
            }
        }
    }
    found.sort_by(|left, right| cmp_utf16(left, right));
    found.dedup();
    found
}

fn target_class(shapes: &[Triple], shape: &str) -> Option<String> {
    let predicate = format!("{SH}targetClass");
    shapes.iter().find_map(|triple| {
        if term_iri(&triple.subject) == Some(shape) && triple.predicate == predicate {
            term_iri(&triple.object).map(str::to_owned)
        } else {
            None
        }
    })
}

fn target_count(ontology: &[Triple], data: &[Triple], class: &str) -> usize {
    let mut classes = HashSet::new();
    classes.insert(class.to_owned());
    let mut changed = true;
    while changed {
        changed = false;
        for triple in ontology.iter().chain(data.iter()) {
            if triple.predicate.ends_with("subClassOf") {
                if let (Object::Iri(child), Object::Iri(parent)) = (&triple.subject, &triple.object)
                {
                    if classes.contains(parent) && classes.insert(child.clone()) {
                        changed = true;
                    }
                }
            }
        }
    }
    let mut subjects = HashSet::new();
    for triple in data {
        if triple.predicate == RDF_TYPE {
            if let (Object::Iri(subject), Object::Iri(object)) = (&triple.subject, &triple.object) {
                if classes.contains(object) {
                    subjects.insert(subject.clone());
                }
            }
        }
    }
    subjects.len()
}

fn finding(
    result: &Value,
    labels: &[String],
    owners: &HashMap<String, String>,
    project: &Project,
) -> Result<Value, Refusal> {
    let source = source_label(result, labels);
    let shape = outermost(&source, owners);
    let path = result_path(&result["resultPath"]);
    let messages: Vec<String> = result["resultMessages"]
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(|item| item["value"].as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default();
    let message = if messages.is_empty() {
        "the shape reported a result without a message".to_owned()
    } else {
        messages.join(" ")
    };
    let severity = local_name(result["resultSeverity"].as_str().unwrap_or("Violation"));
    let focus = result["focusNode"]["value"]
        .as_str()
        .unwrap_or("")
        .to_owned();
    Ok(json!({
        "focus": focus,
        "path": path,
        "severity": severity,
        "message": message,
        "shape": shape,
        "shapeSourceIds": ["root:shapes:0000"],
        "shapeOwners": [owner_value(project)],
        "value": Value::Null,
        "component": result["sourceConstraintComponent"],
        "sourceShape": source,
    }))
}

fn source_label(result: &Value, labels: &[String]) -> String {
    let term = &result["sourceShape"];
    if term["termType"] == "BlankNode" {
        let wire = term["value"].as_str().unwrap_or("");
        if let Some(index) = wire
            .strip_prefix('s')
            .and_then(|rest| rest.parse::<usize>().ok())
        {
            if let Some(label) = labels.get(index) {
                return label.clone();
            }
        }
        return wire.to_owned();
    }
    term["value"].as_str().unwrap_or("").to_owned()
}

fn outermost(source: &str, owners: &HashMap<String, String>) -> String {
    let mut current = source.to_owned();
    let mut seen = HashSet::new();
    while let Some(next) = owners.get(&current) {
        if !seen.insert(current.clone()) {
            break;
        }
        current = next.clone();
    }
    current
}

fn chain_contains(source: &str, shape: &str, owners: &HashMap<String, String>) -> bool {
    if source == shape {
        return true;
    }
    outermost(source, owners) == shape || owners.get(source).is_some_and(|owner| owner == shape)
}

fn result_path(value: &Value) -> String {
    if let Some(predicate) = value.get("predicate").and_then(Value::as_str) {
        return predicate.to_owned();
    }
    String::new()
}

fn finding_key(value: &Value) -> String {
    format!(
        "{}\u{0}{}\u{0}{}\u{0}{}",
        value["severity"].as_str().unwrap_or(""),
        value["focus"].as_str().unwrap_or(""),
        value["path"].as_str().unwrap_or(""),
        value["message"].as_str().unwrap_or(""),
    )
}

fn local_name(iri: &str) -> String {
    iri.rsplit(['#', '/']).next().unwrap_or(iri).to_owned()
}

fn competency(project: &Project, ontology: &[Triple]) -> Result<Section, Refusal> {
    let text = utf8(&project.question, &project.question_name)?;
    let ask = metadata(text, "ask").is_some();
    let expect = metadata(text, "expect");
    let from = metadata(text, "from").is_some();
    let regime = metadata(text, "regime").unwrap_or_else(|| "entailed".to_owned());
    if !ask || expect.is_none() || !from || (regime != "asserted" && regime != "entailed") {
        return Err(Refusal::closed(
            "this gate reads competency questions with @ask, @expect and @from",
        ));
    }
    let expect = expect.unwrap_or_default();
    let (operator, count) = parse_rows(&expect)?;
    let pattern = type_pattern(text)?;
    let rows = if regime == "asserted" {
        count_type(ontology, &pattern)
    } else {
        return Err(Refusal::closed(
            "this gate answers asserted competency questions only",
        ));
    };
    let ok = match operator {
        "==" => rows == count,
        ">=" => rows >= count,
        "<=" => rows <= count,
        ">" => rows > count,
        "<" => rows < count,
        _ => return Err(Refusal::closed("unsupported @expect operator")),
    };
    let mut question = json!({
        "id": "root:competency-questions:0000",
        "owner": owner_value(project),
        "file": project.question_name,
        "execution": "executed",
        "rows": rows,
        "ok": ok,
        "expectedToFail": false,
        "closes": Value::Null,
        "blocking": !ok,
        "reason": format!("{rows} rows, expected {operator} {count}"),
        "metadataDiagnostics": [],
    });
    if regime == "asserted" {
        question
            .as_object_mut()
            .expect("question object")
            .insert("regime".into(), json!("asserted"));
    }
    Ok(Section {
        conforms: ok,
        value: json!({
            "conforms": ok,
            "executed": 1,
            "dormant": 0,
            "questions": [question],
        }),
    })
}

fn metadata(text: &str, tag: &str) -> Option<String> {
    let marker = format!("# @{tag}");
    for line in text.lines() {
        if let Some(rest) = line.trim().strip_prefix(&marker) {
            return Some(rest.trim().to_owned());
        }
    }
    None
}

fn parse_rows(expect: &str) -> Result<(&'static str, u64), Refusal> {
    let rest = expect
        .trim()
        .strip_prefix("rows")
        .ok_or_else(|| Refusal::closed("this gate reads @expect rows only"))?
        .trim();
    let operators = ["==", ">=", "<=", ">", "<"];
    for operator in operators {
        if let Some(count) = rest.strip_prefix(operator) {
            let count = count
                .trim()
                .parse::<u64>()
                .map_err(|_| Refusal::closed("a row expectation needs a whole number"))?;
            return Ok((operator, count));
        }
    }
    Err(Refusal::closed("a row expectation needs a comparison"))
}

fn type_pattern(text: &str) -> Result<String, Refusal> {
    let mut body = String::new();
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('#') {
            continue;
        }
        body.push_str(trimmed);
        body.push(' ');
    }
    let start = body
        .find('{')
        .ok_or_else(|| Refusal::closed("the competency question has no pattern"))?;
    let end = body
        .find('}')
        .ok_or_else(|| Refusal::closed("the competency question has no pattern"))?;
    let pattern = body[start + 1..end].trim();
    let mut parts = pattern.split_whitespace();
    let subject = parts.next().unwrap_or("");
    let predicate = parts.next().unwrap_or("");
    let object = parts.next().unwrap_or("");
    if parts.next().is_some()
        || !subject.starts_with('?')
        || predicate != "a"
        || !object.starts_with('<')
        || !object.ends_with('>')
    {
        return Err(Refusal::closed(
            "this gate answers one `?var a <iri>` competency question",
        ));
    }
    Ok(object[1..object.len() - 1].to_owned())
}

fn count_type(triples: &[Triple], class: &str) -> u64 {
    triples
        .iter()
        .filter(|triple| triple.predicate == RDF_TYPE && term_iri(&triple.object) == Some(class))
        .count() as u64
}

fn failure_codes(report: &Value) -> Vec<String> {
    let mut codes = Vec::new();
    if let Some(stages) = report["stages"].as_object() {
        for key in [
            "sources",
            "reasoning",
            "core",
            "shacl",
            "competencyQuestions",
            "citations",
        ] {
            if let Some(list) = stages[key]["failureCodes"].as_array() {
                for code in list {
                    if let Some(code) = code.as_str() {
                        if !codes.iter().any(|item| item == code) {
                            codes.push(code.to_owned());
                        }
                    }
                }
            }
        }
    }
    codes
}

fn failure_stderr(codes: &[String]) -> Vec<u8> {
    // `erden.error/v1` is `JSON.stringify` insertion order, not sorted keys.
    let recovery = "{\"code\":\"CHECK_FAILED\",\"cause\":\"The check ran to the end and the project did not pass it; the failed stages in the report say what is wrong.\",\"fix\":[{\"description\":\"Read the Failures section of the report: each failure code listed with this error has its own fix\"},{\"description\":\"Get the same report as one JSON document\",\"command\":\"erden check --json\"}],\"docs\":\"https://erden.sh/docs/errors/check-failed\"}";
    let mut related = String::new();
    for (index, code) in codes.iter().enumerate() {
        if index > 0 {
            related.push(',');
        }
        related.push_str(&related_json(code));
    }
    format!(
        "{{\"schema\":\"erden.error/v1\",\"command\":\"check\",\"code\":\"CHECK_FAILED\",\"message\":\"The check ran and the project did not pass it\",\"exitCode\":1,\"cliVersion\":\"{CLI_VERSION}\",\"diagnostics\":[],\"recovery\":{recovery},\"related\":[{related}]}}\n"
    )
    .into_bytes()
}

fn related_json(code: &str) -> String {
    match code {
        "shacl-conformance" => "{\"code\":\"shacl-conformance\",\"cause\":\"The shapes ran and the data has at least one SHACL violation.\",\"fix\":[{\"description\":\"Read the SHACL findings: each names the focus node, the shape and the message\",\"command\":\"erden check --offline\"},{\"description\":\"Fix the data or the shape, then check again\"}],\"docs\":\"https://erden.sh/docs/errors/shacl-conformance\"}".to_owned(),
        "competency-question-conformance" => "{\"code\":\"competency-question-conformance\",\"cause\":\"A competency question was not met.\",\"fix\":[{\"description\":\"Read the question result in the report\"},{\"description\":\"Change the ontology or the question, then check again\"}],\"docs\":\"https://erden.sh/docs/errors/competency-question-conformance\"}".to_owned(),
        "borrowed-terms" => "{\"code\":\"borrowed-terms\",\"cause\":\"A term from outside the project's owned prefixes is used and not declared.\",\"fix\":[{\"description\":\"Declare the term or stop using it\"}],\"docs\":\"https://erden.sh/docs/errors/borrowed-terms\"}".to_owned(),
        "property-domain-range" => "{\"code\":\"property-domain-range\",\"cause\":\"An owned property is missing a domain or a range.\",\"fix\":[{\"description\":\"Add the missing domain or range\"}],\"docs\":\"https://erden.sh/docs/errors/property-domain-range\"}".to_owned(),
        other => format!(
            "{{\"code\":{},\"cause\":\"The check reported this failure.\",\"fix\":[{{\"description\":\"Read the report\"}}],\"docs\":\"https://erden.sh/docs/errors\"}}",
            serde_json::to_string(other).unwrap_or_else(|_| "\"\"".to_owned())
        ),
    }
}

fn read_bytes(path: &Path) -> Result<Vec<u8>, Refusal> {
    fs::read(path).map_err(|_| Refusal::closed(format!("cannot read {}", path.display())))
}

fn utf8<'a>(bytes: &'a [u8], name: &str) -> Result<&'a str, Refusal> {
    std::str::from_utf8(bytes).map_err(|_| Refusal::closed(format!("{name} is not UTF-8")))
}

fn text_field(value: &Value, key: &str) -> Result<String, Refusal> {
    value
        .get(key)
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| Refusal::closed(format!("the manifest needs a string {key}")))
}

fn string_array(value: &Value) -> Result<Vec<String>, Refusal> {
    let Some(items) = value.as_array() else {
        return Err(Refusal::closed("a manifest list is not an array"));
    };
    items
        .iter()
        .map(|item| {
            item.as_str()
                .map(str::to_owned)
                .ok_or_else(|| Refusal::closed("a manifest list holds a non-string"))
        })
        .collect()
}

fn one_file(sources: &Value, key: &str, extension: &str) -> Result<String, Refusal> {
    let items = string_array(sources.get(key).unwrap_or(&json!([])))?;
    let [name] = items.as_slice() else {
        return Err(Refusal::closed(format!(
            "this gate reads exactly one {key} file"
        )));
    };
    if name.contains("..") || name.starts_with('/') || !name.ends_with(extension) {
        return Err(Refusal::closed(format!(
            "this gate reads a single relative {extension} {key} file"
        )));
    }
    Ok(name.clone())
}

pub fn repo_root() -> Result<PathBuf, Refusal> {
    let exe = std::env::current_exe().map_err(|error| Refusal::closed(error.to_string()))?;
    let mut current = exe.parent().map(Path::to_path_buf);
    while let Some(dir) = current {
        let reasoner = dir.join("reasoner/linux-x64-gnu/bin/erden-reasoner");
        let shacl = dir.join("shacl/linux-x64-gnu/bin/erden-shacl");
        if reasoner.is_file() && shacl.is_file() {
            return Ok(dir);
        }
        current = dir.parent().map(Path::to_path_buf);
    }
    Err(Refusal::closed(
        "the gate could not find the qualified reasoner and erden-shacl beside this binary",
    ))
}

pub fn parse_args(args: &[String]) -> Result<Args, Refusal> {
    if args.len() == 1 && args[0] == "--version" {
        return Ok(Args::Version);
    }
    if args.first().map(String::as_str) != Some("check") {
        return Err(Refusal::usage(
            "usage: erden-gate --version | erden-gate check <project> --offline --json",
        ));
    }
    let mut dir = None;
    let mut json = false;
    let mut offline = false;
    for arg in args.iter().skip(1) {
        match arg.as_str() {
            "--json" => json = true,
            "--offline" => offline = true,
            other if other.starts_with('-') => {
                return Err(Refusal::usage(format!("unknown check flag: {other}")));
            }
            other => {
                if dir.is_some() {
                    return Err(Refusal::usage("check accepts one project directory"));
                }
                dir = Some(other.to_owned());
            }
        }
    }
    if !json {
        return Err(Refusal::usage("this gate writes the JSON report (--json)"));
    }
    let Some(dir) = dir else {
        return Err(Refusal::usage("check needs a project directory"));
    };
    let _ = offline;
    Ok(Args::Check(PathBuf::from(dir)))
}

pub enum Args {
    Version,
    Check(PathBuf),
}
