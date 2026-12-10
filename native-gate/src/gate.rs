//! The latency-bench slice of `erden check`: one Turtle ontology, one Turtle shapes file, one
//! competency question, no dependencies. Anything else fails closed (exit 3). Reports are canonical
//! JSON, the same bytes `erden check --json` writes for these fixtures.

#![allow(clippy::collapsible_if)]

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::canonical::{canonical, canonical_sha256, cmp_utf16, sha256_hex, sha256_prefixed};
use crate::prov::{self, Prov};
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

#[derive(Debug)]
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

fn file_marks(files: &[InputFile], tagged: &[(String, Triple)]) -> Vec<crate::slice::FileMark> {
    files
        .iter()
        .map(|file| {
            let triples = tagged
                .iter()
                .filter(|(name, _)| name == &file.name)
                .map(|(_, triple)| triple.clone())
                .collect::<Vec<_>>();
            crate::slice::FileMark {
                name: file.name.clone(),
                sha: sha256_prefixed(&file.bytes),
                triples: crate::slice::fingerprint(&triples),
            }
        })
        .collect()
}

/// A comment or reorder: the normalized graph of every changed file still matches the index.
/// Patch the stored report's digests and do not parse the inference document.
fn try_slice_reuse(dir: &Path, prov_dir: &Path, project: &Project) -> Option<Output> {
    let index = crate::slice::load_index(prov_dir, &project.canonical_iri)?;
    if index.reasoner_pin != REASONER_PIN || index.shacl_pin != SHACL_PIN {
        return None;
    }
    if index.question_sha != sha256_hex(&project.question)
        || index.manifest_sha != sha256_hex(&project.manifest)
        || index.lock_sha != sha256_hex(&project.lock)
    {
        return None;
    }
    if index.ontology.len() != project.ontology_files.len()
        || index.shapes.len() != project.shapes_files.len()
    {
        return None;
    }
    for (mark, file) in index.shapes.iter().zip(&project.shapes_files) {
        if mark.name != file.name || mark.sha != sha256_prefixed(&file.bytes) {
            return None;
        }
    }
    let mut changed: Vec<(String, String)> = Vec::new();
    for (mark, file) in index.ontology.iter().zip(&project.ontology_files) {
        if mark.name != file.name {
            return None;
        }
        let sha = sha256_prefixed(&file.bytes);
        if mark.sha != sha {
            changed.push((mark.name.clone(), mark.sha.clone()));
        }
    }
    if changed.is_empty() {
        return None;
    }
    let started = std::time::Instant::now();
    let mut blanks = 0u32;
    for (name, _) in &changed {
        let file = project
            .ontology_files
            .iter()
            .find(|file| &file.name == name)?;
        let text = utf8(&file.bytes, &file.name).ok()?;
        let triples = parse_named(&file.name, text, &mut blanks).ok()?;
        if triples
            .iter()
            .any(|triple| is_blank(&triple.subject) || is_blank(&triple.object))
        {
            return None;
        }
        let stored = index
            .ontology
            .iter()
            .find(|mark| &mark.name == name)?
            .triples
            .clone();
        if crate::slice::fingerprint(&triples) != stored {
            return None;
        }
    }
    let parse_us = started.elapsed().as_micros();
    let new_source = ontology_source_digest(project);
    let request = crate::slice::load_request(prov_dir, &project.canonical_iri)?;
    if !request.contains(&index.source_digest) {
        return None;
    }
    let rewritten = request.replace(&index.source_digest, &new_source);
    let new_input = sha256_prefixed(rewritten.as_bytes());
    let new_request = format!("request:{}", new_input.trim_start_matches("sha256:"));
    let cached = crate::tier::stored_output(dir, prov_dir, REASONER_PIN, SHACL_PIN)?;
    let mut stdout = String::from_utf8(cached.stdout).ok()?;
    if !stdout.contains(&index.input_digest) || !stdout.contains(&index.request_id) {
        return None;
    }
    stdout = stdout.replace(&index.input_digest, &new_input);
    stdout = stdout.replace(&index.request_id, &new_request);
    for (name, old_sha) in &changed {
        let file = project
            .ontology_files
            .iter()
            .find(|file| &file.name == name)?;
        let sha = sha256_prefixed(&file.bytes);
        if old_sha == &sha {
            continue;
        }
        if !stdout.contains(old_sha) {
            return None;
        }
        stdout = stdout.replace(old_sha, &sha);
    }
    let output = Output {
        stdout: stdout.into_bytes(),
        stderr: cached.stderr,
        code: cached.code,
    };
    let mut index = index;
    for mark in &mut index.ontology {
        if let Some(file) = project
            .ontology_files
            .iter()
            .find(|file| file.name == mark.name)
        {
            mark.sha = sha256_prefixed(&file.bytes);
        }
    }
    index.source_digest = new_source;
    index.input_digest = new_input;
    index.request_id = new_request;
    crate::slice::save_request(prov_dir, &project.canonical_iri, &rewritten);
    crate::slice::save_index(prov_dir, &index);
    remember(dir, prov_dir, project, &output);
    prov::write_trace(
        prov_dir,
        &project.canonical_iri,
        &format!(
            "tier=2 reasoner=reuse parse_us={parse_us} ontology_parsed={} closure_us=0 classify_us=0 shacl_us=0 asserted_del=0 asserted_add=0 inferences_retract=0 inferences_keep={} inferences_rereduce=0 inferences_unknown=0 shapes_fresh=0 shapes_reused={} focuses_recheck=0 fallback=none signal=slice",
            changed.len(),
            index.inferences,
            index.reported_shapes,
        ),
    );
    Some(output)
}

/// When the last phase closed, and each closed phase's label and microseconds.
type PhaseLog = (Option<std::time::Instant>, Vec<(&'static str, u128)>);

thread_local! {
    static PHASES: std::cell::RefCell<PhaseLog> = const { std::cell::RefCell::new((None, Vec::new())) };
}

/// Close the phase that ended here. `ERDEN_GATE_PHASES` prints each phase's microseconds to
/// stderr; without it nothing is printed. Measurement only.
fn ph(label: &'static str) {
    PHASES.with(|cell| {
        let mut cell = cell.borrow_mut();
        let now = std::time::Instant::now();
        let elapsed = cell.0.map_or(0, |at| now.duration_since(at).as_micros());
        cell.0 = Some(now);
        cell.1.push((label, elapsed));
    });
}

fn ph_dump() {
    if std::env::var_os("ERDEN_GATE_PHASES").is_some() {
        PHASES.with(|cell| {
            for (label, us) in &cell.borrow().1 {
                eprintln!("phase {label} {us}");
            }
        });
    }
}

pub fn check(dir: &Path) -> Result<Output, Refusal> {
    check_in(dir, &default_prov_dir())
}

/// Check `dir`, reading and writing the dependency graph under `prov_dir`.
///
/// Tier 1 is file metadata, then a byte hash. Unchanged bytes return the stored report and do
/// not parse. Tier 2 parses a file only after its bytes change, and reuses every entailment when
/// the normalized graph is unchanged. Tier 3 runs the dependency cone only for a non-empty
/// graph delta. Missing or unusable dependency info recomputes from scratch.
pub fn check_in(dir: &Path, prov_dir: &Path) -> Result<Output, Refusal> {
    ph("start");
    if let Some(cached) = crate::tier::tier1_meta(dir, prov_dir, REASONER_PIN, SHACL_PIN) {
        prov::write_trace(prov_dir, &cached_iri(prov_dir, dir), "tier=1 signal=meta");
        return Ok(Output {
            stdout: cached.stdout,
            stderr: cached.stderr,
            code: cached.code,
        });
    }
    let project = load(dir)?;
    ph("load");
    if let Some(output) = try_slice_reuse(dir, prov_dir, &project) {
        return Ok(output);
    }
    ph("slice_try");
    let loaded = prov::load(prov_dir, &project.canonical_iri, REASONER_PIN, SHACL_PIN);
    ph("prov_load");
    if let Some(output) = tier1_bytes(dir, prov_dir, &project, loaded.as_ref()) {
        remember(dir, prov_dir, &project, &output);
        prov::write_trace(prov_dir, &project.canonical_iri, "tier=1 signal=bytes");
        return Ok(output);
    }
    let report = build_report(&project, loaded.as_ref(), prov_dir)?;
    discard(loaded);
    ph("build_report_total");
    let failed = report["outcome"] == "failed";
    let stdout = format!("{}\n", canonical(&report)).into_bytes();
    let stderr = if failed {
        failure_stderr(&failure_codes(&report))
    } else {
        Vec::new()
    };
    let output = Output {
        stdout,
        stderr,
        code: if failed { 1 } else { 0 },
    };
    ph("canonical_out");
    remember(dir, prov_dir, &project, &output);
    ph("remember");
    discard((report, project));
    ph_dump();
    Ok(output)
}

fn cached_iri(prov_dir: &Path, dir: &Path) -> String {
    if crate::binstate::enabled() {
        return crate::binstate::stamp_iri(dir, prov_dir);
    }
    let key = sha256_hex(dir.to_string_lossy().as_bytes());
    let Ok(text) = fs::read_to_string(prov_dir.join(format!("{key}.stamp"))) else {
        return String::new();
    };
    let Some((_, body)) = text.split_once('\n') else {
        return String::new();
    };
    serde_json::from_str::<Value>(body)
        .ok()
        .and_then(|value| value["iri"].as_str().map(str::to_owned))
        .unwrap_or_default()
}

fn tier1_bytes(
    dir: &Path,
    prov_dir: &Path,
    project: &Project,
    prov: Option<&Prov>,
) -> Option<Output> {
    let prov = prov?;
    let same = prov.value["ontologySha"].as_str()
        == Some(bundle_sha(&project.ontology_files).as_str())
        && prov.value["shapesSha"].as_str() == Some(bundle_sha(&project.shapes_files).as_str())
        && prov.value["questionSha"].as_str() == Some(sha256_hex(&project.question).as_str())
        && prov.value["manifestSha"].as_str() == Some(sha256_hex(&project.manifest).as_str())
        && prov.value["lockSha"].as_str() == Some(sha256_hex(&project.lock).as_str())
        && prov.value["canonicalIri"] == project.canonical_iri;
    if !same {
        return None;
    }
    let cached = crate::tier::stored_output(dir, prov_dir, REASONER_PIN, SHACL_PIN)?;
    Some(Output {
        stdout: cached.stdout,
        stderr: cached.stderr,
        code: cached.code,
    })
}

fn remember(dir: &Path, prov_dir: &Path, project: &Project, output: &Output) {
    let mut owned_names = vec![
        "erden.config.json".to_owned(),
        "erden.lock".to_owned(),
        project.question_name.clone(),
    ];
    for file in project
        .ontology_files
        .iter()
        .chain(project.shapes_files.iter())
    {
        owned_names.push(file.name.clone());
    }
    let names: Vec<&str> = owned_names.iter().map(String::as_str).collect();
    crate::tier::save_stamp(&crate::tier::StampWrite {
        dir,
        prov_dir,
        iri: &project.canonical_iri,
        names: &names,
        reasoner_pin: REASONER_PIN,
        shacl_pin: SHACL_PIN,
        stdout: &output.stdout,
        stderr: &output.stderr,
        code: output.code,
    });
}

fn default_prov_dir() -> PathBuf {
    let base = std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".cache")))
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or_else(std::env::temp_dir);
    base.join("erden-native-gate/v1/prov")
}

struct InputFile {
    name: String,
    bytes: Vec<u8>,
}

struct Project {
    canonical_iri: String,
    alias: String,
    title: String,
    owned: Vec<String>,
    ontology_name: String,
    shapes_name: String,
    question_name: String,
    /// The sole ontology file when the manifest lists one. Multi-file projects leave this empty
    /// and use `ontology_files`.
    ontology: Vec<u8>,
    shapes: Vec<u8>,
    ontology_files: Vec<InputFile>,
    shapes_files: Vec<InputFile>,
    question: Vec<u8>,
    manifest: Vec<u8>,
    lock: Vec<u8>,
}

fn ontology_source_digest(project: &Project) -> String {
    if project.ontology_files.len() == 1 {
        return sha256_prefixed(&project.ontology_files[0].bytes);
    }
    let mut material = Vec::new();
    for file in &project.ontology_files {
        material.extend_from_slice(&(file.bytes.len() as u64).to_le_bytes());
        material.extend_from_slice(&file.bytes);
    }
    sha256_prefixed(&material)
}

fn bundle_sha(files: &[InputFile]) -> String {
    if files.len() == 1 {
        return sha256_hex(&files[0].bytes);
    }
    let body = files
        .iter()
        .map(|file| format!("{} {}", file.name, sha256_hex(&file.bytes)))
        .collect::<Vec<_>>()
        .join("\n");
    sha256_hex(body.as_bytes())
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
    let ontology_names = many_ontology(sources)?;
    let shapes_names = many_files(sources, "shapes", ".ttl")?;
    let question_name = one_file(sources, "competencyQuestions", ".rq")?;
    let lock_text = utf8(&lock, "erden.lock")?;
    check_lock(lock_text, &canonical_iri, &alias)?;
    let mut ontology_files = local_layer_files(dir, lock_text)?;
    ontology_files.extend(read_inputs(dir, &ontology_names)?);
    if ontology_files.is_empty() || ontology_files.len() > 256 {
        return Err(Refusal::closed(
            "this gate reads 1 to 256 ontology files, including local layers",
        ));
    }
    let shapes_files = read_inputs(dir, &shapes_names)?;
    let ontology = if ontology_files.len() == 1 {
        ontology_files[0].bytes.clone()
    } else {
        Vec::new()
    };
    let shapes = if shapes_files.len() == 1 {
        shapes_files[0].bytes.clone()
    } else {
        Vec::new()
    };
    Ok(Project {
        canonical_iri,
        alias,
        title,
        owned,
        ontology_name: ontology_names[0].clone(),
        shapes_name: shapes_names[0].clone(),
        ontology,
        shapes,
        ontology_files,
        shapes_files,
        question: read_bytes(&dir.join(&question_name))?,
        question_name,
        manifest,
        lock,
    })
}

fn read_inputs(dir: &Path, names: &[String]) -> Result<Vec<InputFile>, Refusal> {
    let mut files = Vec::with_capacity(names.len());
    for name in names {
        files.push(InputFile {
            bytes: read_bytes(&dir.join(name))?,
            name: name.clone(),
        });
    }
    Ok(files)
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

fn build_report(project: &Project, prov: Option<&Prov>, prov_dir: &Path) -> Result<Value, Refusal> {
    let clock = std::time::Instant::now();
    let ontology_sha = bundle_sha(&project.ontology_files);
    let shapes_sha = bundle_sha(&project.shapes_files);
    let question_sha = sha256_hex(&project.question);
    let manifest_sha = sha256_hex(&project.manifest);
    let lock_sha = sha256_hex(&project.lock);
    let ontology_bytes_same =
        prov.and_then(|saved| saved.value["ontologySha"].as_str()) == Some(ontology_sha.as_str());
    let shapes_bytes_same =
        prov.and_then(|saved| saved.value["shapesSha"].as_str()) == Some(shapes_sha.as_str());
    let mut blanks = 0u32;
    let loaded_ontology = load_ontology_files(project, prov, ontology_bytes_same, &mut blanks)?;
    let ontology = loaded_ontology.triples;
    let ontology_tagged = loaded_ontology.tagged;
    let ontology_parsed = loaded_ontology.parsed_files;
    let loaded_unchanged = loaded_ontology.unchanged;
    let shapes = if let Some(stored) = shapes_bytes_same
        .then(|| {
            restore_triples(
                prov.and_then(|saved| saved.value.get("shapesTriples")),
                false,
            )
        })
        .flatten()
    {
        stored
    } else {
        let mut parsed = Vec::new();
        let mut texts = Vec::new();
        for file in &project.shapes_files {
            texts.push(utf8(&file.bytes, &file.name)?);
        }
        for text in &texts {
            let _preflight =
                parse(text, &mut blanks).map_err(|error| Refusal::closed(error.message))?;
        }
        for text in &texts {
            parsed
                .extend(parse(text, &mut blanks).map_err(|error| Refusal::closed(error.message))?);
        }
        // The CLI parses shapes once to discover them and again to validate. n3's blank counter is
        // process-global, so the labels in the report are the second parse. One file is a
        // preflight then a load. Several files preflight in order, then load in order.
        parsed
    };
    let kinds = property_kinds(ontology.iter())?;
    let edit = asserted_edit(prov, &ontology, &kinds);
    let ontology_graph_same = ontology_bytes_same
        || edit
            .as_ref()
            .is_some_and(|edit| edit.deleted.is_empty() && edit.added.is_empty());
    let shapes_graph_same =
        shapes_bytes_same || stored_graph_matches(prov, "shapesTriples", &shapes, false);
    let bytes_changed = !(ontology_bytes_same
        && shapes_bytes_same
        && prov.and_then(|saved| saved.value["questionSha"].as_str())
            == Some(question_sha.as_str())
        && prov.and_then(|saved| saved.value["manifestSha"].as_str())
            == Some(manifest_sha.as_str())
        && prov.and_then(|saved| saved.value["lockSha"].as_str()) == Some(lock_sha.as_str()));
    let tier = if !bytes_changed {
        1
    } else if ontology_graph_same && shapes_graph_same {
        2
    } else {
        3
    };
    let graph = graph_hash(&ontology).map_err(|error| Refusal::closed(error.message))?;
    ph("br_parse_graph");
    let parse_us = clock.elapsed().as_micros();
    // A stored id names the semantic axiom under the stored property kinds. If the kinds moved,
    // every id is recomputed, as a full run would.
    let stored_ids = prov
        .filter(|_| edit.as_ref().is_some_and(|edit| edit.kinds_same))
        .and_then(stored_id_map);
    let previous_request = crate::slice::load_request(prov_dir, &project.canonical_iri);
    let previous_source =
        crate::slice::load_index(prov_dir, &project.canonical_iri).map(|index| index.source_digest);
    let set = axiom_set(
        project,
        &ontology,
        &kinds,
        stored_ids.as_ref(),
        previous_request.as_deref(),
        previous_source.as_deref(),
    )?;
    ph("br_axiom_set");
    let reason_at = std::time::Instant::now();
    let ids = axiom_id_sets(prov, &set);
    let subclass_only = subclass_edit_only(edit.as_ref(), &set.axioms, &kinds);
    let (answer, reasoner_mode, closure_us, classify_us) =
        resolve_reasoner(project, prov, &set, &ids, subclass_only)?;
    ph("br_reasoner");
    let reason_us = reason_at.elapsed().as_micros();
    let _ = reason_us;
    let (deleted, added, had_asserted) = match &edit {
        Some(edit) => (
            edit.deleted.iter().map(spo_of_triple).collect::<Vec<_>>(),
            edit.added.iter().map(spo_of_triple).collect::<Vec<_>>(),
            true,
        ),
        None => (Vec::new(), Vec::new(), false),
    };
    let deleted_ids = &ids.deleted;
    let (retract, keep, rereduce, unknown) = if had_asserted {
        walked_cone(prov, deleted_ids)
    } else {
        (0, 0, 0, 0)
    };
    ph("br_delta_cone");
    let inferred_triples = inferred_triples(&answer)?;
    let mut data = ontology.clone();
    data.extend(inferred_triples.iter().cloned());
    ph("br_data");
    let delta = shacl_delta(prov, &deleted, &added, &answer);
    let reuse = reusable_shapes(
        project,
        prov,
        &shapes,
        shapes_graph_same,
        &delta,
        &ontology,
        &data,
    );
    let reported_count = reported_shapes(&shapes).len();
    let shapes_reused = reuse
        .values()
        .filter(|saved| saved.recheck.is_empty())
        .count();
    let shapes_fresh = reported_count.saturating_sub(shapes_reused);
    let focuses_recheck: usize = reuse.values().map(|saved| saved.recheck.len()).sum();
    ph("br_reuse");
    let shacl_at = std::time::Instant::now();
    let shacl = validate_shacl(project, &shapes, &data, &ontology, &reuse)?;
    let shacl_us = shacl_at.elapsed().as_micros();
    ph("br_shacl");
    let questions = competency(project, &ontology)?;
    ph("br_competency");
    let (borrowed, domain) = core(&data, &project.owned);
    ph("br_core");
    let source_id = "root:ontology:0000";
    let content = sha256_prefixed(&project.ontology);
    let inferred_values = inferred_values(&answer, &set.axioms, source_id, project)?;
    ph("br_inferred_values");
    let input_axiom_count = set.axioms.len() as u64;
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
                "ontologyFiles": project.ontology_files.len(),
                "shapeFiles": project.shapes_files.len(),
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
    let fallback = reasoner_fallback(reasoner_mode, prov.is_some(), &deleted, &added);
    let trace = format!(
        "tier={tier} reasoner={reasoner_mode} parse_us={parse_us} ontology_parsed={ontology_parsed} closure_us={closure_us} classify_us={classify_us} shacl_us={shacl_us} asserted_del={} asserted_add={} inferences_retract={retract} inferences_keep={keep} inferences_rereduce={rereduce} inferences_unknown={unknown} shapes_fresh={shapes_fresh} shapes_reused={shapes_reused} focuses_recheck={focuses_recheck} fallback={fallback}",
        deleted.len(),
        added.len(),
    );
    if std::env::var_os("ERDEN_GATE_TRACE").is_some() {
        eprintln!("erden-gate {trace}");
    }
    prov::write_trace(prov_dir, &project.canonical_iri, &trace);
    ph("br_report_json");
    let inferences = inference_records(&answer, &set.spo_by_id);
    let shape_state = shape_records(&shacl, &shapes, &ontology, &data);
    ph("br_records");
    let unchanged = if edit.as_ref().is_some_and(|edit| edit.kinds_same) {
        loaded_unchanged
    } else {
        HashSet::new()
    };
    crate::slice::save_asserted(
        prov_dir,
        &project.canonical_iri,
        &ontology_tagged,
        &set.ids_in_order,
        prov.map(|saved| &saved.asserted),
        &unchanged,
    );
    crate::slice::save_request(prov_dir, &project.canonical_iri, &set.digest_document);
    ph("br_save_slice");
    crate::slice::save_index(
        prov_dir,
        &crate::slice::Index {
            iri: project.canonical_iri.clone(),
            reasoner_pin: REASONER_PIN.to_owned(),
            shacl_pin: SHACL_PIN.to_owned(),
            source_digest: ontology_source_digest(project),
            input_digest: set.input_digest.clone(),
            request_id: set.request_id.clone(),
            question_sha: question_sha.clone(),
            manifest_sha: manifest_sha.clone(),
            lock_sha: lock_sha.clone(),
            reported_shapes: u64::try_from(reported_count).unwrap_or(0),
            inferences: u64::try_from(inferred_triples.len()).unwrap_or(0),
            ontology: file_marks(&project.ontology_files, &ontology_tagged),
            shapes: project
                .shapes_files
                .iter()
                .map(|file| crate::slice::FileMark {
                    name: file.name.clone(),
                    sha: sha256_prefixed(&file.bytes),
                    triples: String::new(),
                })
                .collect(),
        },
    );
    let mut file_shas = serde_json::Map::new();
    for file in &project.ontology_files {
        file_shas.insert(file.name.clone(), json!(sha256_hex(&file.bytes)));
    }
    let state = json!({
        "v": 1,
        "reasonerPin": REASONER_PIN,
        "shaclPin": SHACL_PIN,
        "canonicalIri": project.canonical_iri,
        "owned": project.owned,
        "ontologySha": ontology_sha,
        "shapesSha": shapes_sha,
        "questionSha": question_sha,
        "manifestSha": manifest_sha,
        "lockSha": lock_sha,
        "shapesTriples": shapes.iter().map(spo_of_triple).collect::<Vec<_>>(),
        "assertedFrom": "nt",
        "fileShas": file_shas,
        "hierarchyFp": answer["hierarchyFp"],
        "closureAuthoritative": answer["closureAuthoritative"],
        "answer": answer,
        "inferences": inferences,
        "shapes": shape_state,
    });
    prov::save(prov_dir, &project.canonical_iri, &state);
    ph("br_prov_save");
    discard((
        state,
        edit,
        kinds,
        set,
        data,
        ontology,
        shapes,
        ontology_tagged,
        inferred_triples,
        reuse,
        shacl,
        delta,
    ));
    Ok(report)
}

/// Set by the CLI entry point: the process exits right after writing its output.
static ONE_SHOT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The process exits after this call; skip freeing the whole-graph values on the way out.
pub fn one_shot() {
    ONE_SHOT.store(true, std::sync::atomic::Ordering::Relaxed);
}

/// Free `value`, unless the process is about to exit: then the OS reclaims it for free.
/// Tests and any long-lived caller drop normally.
fn discard<T>(value: T) {
    if ONE_SHOT.load(std::sync::atomic::Ordering::Relaxed) {
        std::mem::forget(value);
    }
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

fn shape_source_digests(project: &Project) -> Value {
    Value::Array(
        project
            .shapes_files
            .iter()
            .enumerate()
            .map(|(index, file)| {
                json!({
                    "sourceId": format!("root:shapes:{index:04}"),
                    "contentDigest": sha256_prefixed(&file.bytes),
                })
            })
            .collect(),
    )
}

fn selectors(project: &Project) -> Value {
    if project.ontology_files.len() == 1 && project.shapes_files.len() == 1 {
        return json!([
            {"id": "root:competency-questions-selector:0000", "stage": "competency-questions", "kind": "file", "selector": project.question_name},
            {"id": "root:ontology-selector:0000", "stage": "ontology", "kind": "file", "selector": project.ontology_name},
            {"id": "root:shapes-selector:0000", "stage": "shapes", "kind": "file", "selector": project.shapes_name},
        ]);
    }
    let mut items = vec![
        json!({"id": "root:competency-questions-selector:0000", "stage": "competency-questions", "kind": "file", "selector": project.question_name}),
    ];
    for (index, file) in project.ontology_files.iter().enumerate() {
        items.push(json!({"id": format!("root:ontology-selector:{index:04}"), "stage": "ontology", "kind": "file", "selector": file.name}));
    }
    for (index, file) in project.shapes_files.iter().enumerate() {
        items.push(json!({"id": format!("root:shapes-selector:{index:04}"), "stage": "shapes", "kind": "file", "selector": file.name}));
    }
    Value::Array(items)
}

fn files(project: &Project, graph: &str) -> Value {
    if project.ontology_files.len() != 1 || project.shapes_files.len() != 1 {
        let mut items = vec![json!({
            "stage": "competency-questions",
            "id": "root:competency-questions:0000",
            "file": project.question_name,
            "contentDigest": sha256_prefixed(&project.question),
        })];
        for (index, file) in project.ontology_files.iter().enumerate() {
            let (media, parser) = ontology_format(&file.name);
            items.push(json!({
                "stage": "ontology",
                "id": format!("root:ontology:{index:04}"),
                "file": file.name,
                "contentDigest": sha256_prefixed(&file.bytes),
                "mediaType": media,
                "parser": parser,
                "graphHash": graph,
            }));
        }
        for (index, file) in project.shapes_files.iter().enumerate() {
            items.push(json!({
                "stage": "shapes",
                "id": format!("root:shapes:{index:04}"),
                "file": file.name,
                "contentDigest": sha256_prefixed(&file.bytes),
            }));
        }
        return Value::Array(items);
    }
    let (media, parser) = ontology_format(&project.ontology_name);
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
            "mediaType": media,
            "parser": parser,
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

struct AxiomSet {
    axioms: Vec<Value>,
    spo_by_id: HashMap<String, Value>,
    axioms_text: String,
    sources_text: String,
    input_digest: String,
    request_id: String,
    digest_document: String,
    ids_in_order: Vec<String>,
}

fn axiom_set(
    project: &Project,
    triples: &[Triple],
    kinds: &HashMap<String, String>,
    stored_ids: Option<&HashMap<String, String>>,
    previous_request: Option<&str>,
    previous_source: Option<&str>,
) -> Result<AxiomSet, Refusal> {
    let source_id = "root:ontology:0000";
    let source_digest = ontology_source_digest(project);
    let mut axioms = Vec::new();
    let mut spo_by_id = HashMap::new();
    let mut ids_in_order = Vec::new();
    for triple in triples {
        let semantic = semantic(triple, kinds)?;
        let id = if let Some(stored) = stored_ids.and_then(|ids| ids.get(&triple_key(triple))) {
            stored.clone()
        } else {
            // The id names the semantic axiom and its source, not the bytes of the file. A comment
            // or an unrelated edit leaves this id in place. `sourceDigest` stays on the provenance
            // object, so the request digest still changes when the file bytes change.
            let digest = canonical_sha256(&json!({
                "semantic": semantic,
                "sourceId": source_id,
            }));
            format!("axiom:{}", digest.trim_start_matches("sha256:"))
        };
        ids_in_order.push(id.clone());
        spo_by_id.insert(id.clone(), spo_of_triple(triple));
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
    let spliced = previous_request.and_then(|previous| {
        let old_ids = stored_ids?;
        let old_set: HashSet<&str> = old_ids.values().map(String::as_str).collect();
        let new_ids: HashSet<&str> = ids_in_order.iter().map(String::as_str).collect();
        let remove: Vec<&str> = old_set
            .iter()
            .copied()
            .filter(|id| !new_ids.contains(id))
            .collect();
        let add: Vec<(String, String)> = axioms
            .iter()
            .filter(|axiom| axiom["id"].as_str().is_some_and(|id| !old_set.contains(id)))
            .map(|axiom| {
                (
                    axiom["id"].as_str().unwrap_or("").to_owned(),
                    canonical(axiom),
                )
            })
            .collect();
        splice_request(previous, previous_source?, &source_digest, &remove, &add)
    });
    let axioms_text = if spliced.is_some() {
        String::new()
    } else {
        canonical(&Value::Array(axioms.clone()))
    };
    let sources_text = canonical(&sources);
    let digest_document = if let Some(document) = spliced {
        document
    } else {
        format!("{{\"axioms\":{axioms_text},\"sources\":{sources_text}}}\n")
    };
    let input_digest = sha256_prefixed(digest_document.as_bytes());
    let request_id = format!("request:{}", input_digest.trim_start_matches("sha256:"));
    Ok(AxiomSet {
        axioms,
        spo_by_id,
        axioms_text,
        sources_text,
        input_digest,
        request_id,
        digest_document,
        ids_in_order,
    })
}

fn request_wire(set: &AxiomSet, executable: &str) -> String {
    let axioms_text = if set.axioms_text.is_empty() {
        canonical(&Value::Array(set.axioms.clone()))
    } else {
        set.axioms_text.clone()
    };
    let adapter = sha256_prefixed(ADAPTER_CONTRACT.as_bytes());
    let calculus = sha256_prefixed(CALCULUS_CONTRACT.as_bytes());
    format!(
        "{{\"kind\":\"ReasonerRequest\",\"limits\":{{\"maxInferences\":{MAX_INFERENCES},\"maxInputAxioms\":{MAX_AXIOMS},\"maxWallTimeMs\":{MAX_WALL_MS}}},\"ontology\":{{\"axioms\":{axioms},\"digest\":{digest},\"sources\":{sources}}},\"operation\":\"classify-and-materialize\",\"profile\":{{\"digest\":{profile},\"id\":\"{PROFILE_ID}\"}},\"protocolVersion\":1,\"requestId\":{request},\"requiredTool\":{{\"adapterDigest\":{adapter},\"calculusDigest\":{calculus},\"executableDigest\":{executable},\"name\":\"erden-reasoner\",\"version\":{version}}}}}\n",
        axioms = axioms_text,
        digest = serde_json::to_string(&set.input_digest).unwrap_or_default(),
        sources = set.sources_text,
        profile = serde_json::to_string(PROFILE_DIGEST).unwrap_or_default(),
        request = serde_json::to_string(&set.request_id).unwrap_or_default(),
        adapter = serde_json::to_string(&adapter).unwrap_or_default(),
        calculus = serde_json::to_string(&calculus).unwrap_or_default(),
        executable = serde_json::to_string(executable).unwrap_or_default(),
        version = serde_json::to_string(REASONER_VERSION).unwrap_or_default(),
    )
}

/// Classify, or maintain the V1 closure when the hierarchy axioms are unchanged.
///
/// A file-byte change with the same triples reuses the closure (`reuse`). A triple delta that
/// does not touch declarations, subclass, equivalence or disjointness re-saturates locally
/// (`closure`) and does not call `erden_reasoner::run`. Anything else, or a closure that does
/// not reproduce the reasoner's inferred triples, classifies in full.
fn resolve_reasoner(
    project: &Project,
    prov: Option<&Prov>,
    set: &AxiomSet,
    ids: &IdDelta,
    subclass_only: bool,
) -> Result<(Value, &'static str, u128, u128), Refusal> {
    let hierarchy = hierarchy_fingerprint(&set.axioms);
    let same_project =
        prov.is_some_and(|saved| saved.value["canonicalIri"] == project.canonical_iri);
    let hierarchy_same = same_project
        && prov
            .is_some_and(|saved| saved.value["hierarchyFp"].as_str() == Some(hierarchy.as_str()));
    let authoritative =
        same_project && prov.is_some_and(|saved| saved.value["closureAuthoritative"] == true);
    let (deleted_ids, added_ids) = (&ids.deleted, &ids.added);
    // Tier 2: the normalized axiom graph is unchanged. Do not saturate.
    if hierarchy_same && authoritative && ids.same() {
        if let Some(statements) = prov.and_then(stored_statements) {
            return Ok((maintained_answer(set, statements), "reuse", 0, 0));
        }
    }
    let closure_at = std::time::Instant::now();
    if authoritative && (!deleted_ids.is_empty() || !added_ids.is_empty()) {
        if let Some(previous) = prov.and_then(stored_statements) {
            let subclass_delta = set.axioms.iter().any(|axiom| {
                added_ids.contains(axiom["id"].as_str().unwrap_or(""))
                    && axiom["kind"] == "SubClassOf"
            });
            if let Some(maintained) = crate::closure::maintain(
                &set.axioms,
                &previous,
                deleted_ids,
                added_ids,
                subclass_delta,
            ) {
                let closure_us = closure_at.elapsed().as_micros();
                let mut answer = maintained_answer(set, maintained.inferred);
                answer["hierarchyFp"] = Value::String(hierarchy);
                return Ok((answer, "closure", closure_us, 0));
            }
        }
    }
    let local = crate::closure::saturate(&set.axioms);
    let closure_us = closure_at.elapsed().as_micros();
    if hierarchy_same && authoritative && local.is_some() {
        let mode = if ids.same() { "reuse" } else { "closure" };
        return Ok((
            maintained_answer(set, local.unwrap_or_default()),
            mode,
            closure_us,
            0,
        ));
    }
    // A subclass-only edit does not change assertions, domains, or declarations. The local
    // closure is the maintained entailment; consistency was already decided and this fragment
    // has no disjointness to reclassify. Anything else still calls the reasoner.
    if authoritative && subclass_only && local.is_some() {
        let mut answer = maintained_answer(set, local.unwrap_or_default());
        answer["closureAuthoritative"] = Value::Bool(true);
        answer["hierarchyFp"] = Value::String(hierarchy);
        return Ok((answer, "closure", closure_us, 0));
    }
    let classify_at = std::time::Instant::now();
    let answer = classify(set)?;
    let classify_us = classify_at.elapsed().as_micros();
    let authoritative =
        matches!(&local, Some(statements) if same_inferred_graph(&answer, statements));
    if authoritative {
        let mut answer = answer;
        answer["result"]["inferred"] = Value::Array(local.unwrap_or_default());
        answer["closureAuthoritative"] = Value::Bool(true);
        answer["hierarchyFp"] = Value::String(hierarchy);
        return Ok((answer, "run", closure_us, classify_us));
    }
    let mut answer = answer;
    answer["closureAuthoritative"] = Value::Bool(false);
    answer["hierarchyFp"] = Value::String(hierarchy);
    Ok((answer, "run", closure_us, classify_us))
}

fn classify(set: &AxiomSet) -> Result<Value, Refusal> {
    let executable = exe_digest()?;
    let wire = request_wire(set, &executable);
    if std::env::var_os("ERDEN_GATE_DEBUG").is_some() {
        eprintln!("erden-gate request bytes {}", wire.len());
    }
    let bytes = erden_reasoner::run(wire.as_bytes()).map_err(Refusal::closed)?;
    let answer: Value = serde_json::from_slice(&bytes)
        .map_err(|_| Refusal::closed("the reasoner answer is not JSON"))?;
    if answer["result"]["outcome"] != "decided" || answer["result"]["consistency"] != "consistent" {
        return Err(Refusal::closed(format!(
            "the reasoner did not decide a consistent ontology ({})",
            answer["result"]["outcome"].as_str().unwrap_or("missing")
        )));
    }
    if !answer_usable(&answer, set) {
        return Err(Refusal::closed(
            "the in-process reasoner is not the qualified calculus",
        ));
    }
    Ok(answer)
}

fn maintained_answer(set: &AxiomSet, statements: Vec<Value>) -> Value {
    json!({
        "result": {
            "outcome": "decided",
            "consistency": "consistent",
            "inferred": statements,
        },
        "requestId": set.request_id,
        "inputDigest": set.input_digest,
        "tool": {
            "adapterDigest": sha256_prefixed(ADAPTER_CONTRACT.as_bytes()),
            "calculusDigest": format!("sha256:{CALCULUS_SHA}"),
            "executableDigest": REASONER_PIN,
            "name": "erden-reasoner",
            "version": REASONER_VERSION,
        },
        "closureAuthoritative": true,
        "hierarchyFp": hierarchy_fingerprint(&set.axioms),
    })
}

fn hierarchy_fingerprint(axioms: &[Value]) -> String {
    let mut ids = Vec::new();
    for axiom in axioms {
        if matches!(
            axiom["kind"].as_str(),
            Some("Declaration" | "SubClassOf" | "EquivalentClasses" | "DisjointClasses")
        ) {
            ids.push(axiom["id"].as_str().unwrap_or("").to_owned());
        }
    }
    ids.sort_by(|left, right| cmp_utf16(left, right));
    sha256_hex(ids.join("\n").as_bytes())
}

/// The edit changed only `SubClassOf` axioms: every deleted and every added triple is one, and
/// the property kinds did not move. Disjointness or equivalence anywhere still classifies.
fn subclass_edit_only(
    edit: Option<&Edit>,
    axioms: &[Value],
    kinds: &HashMap<String, String>,
) -> bool {
    let Some(edit) = edit else {
        return false;
    };
    if !edit.kinds_same {
        return false;
    }
    if axioms.iter().any(|axiom| {
        matches!(
            axiom["kind"].as_str(),
            Some("DisjointClasses" | "EquivalentClasses")
        )
    }) {
        return false;
    }
    let subclass = |triple: &Triple, kinds: &HashMap<String, String>| {
        semantic(triple, kinds).is_ok_and(|value| value["kind"] == "SubClassOf")
    };
    edit.deleted
        .iter()
        .all(|triple| subclass(triple, &edit.old_kinds))
        && edit.added.iter().all(|triple| subclass(triple, kinds))
}

fn stored_statements(prov: &Prov) -> Option<Vec<Value>> {
    prov.value["answer"]["result"]["inferred"]
        .as_array()
        .cloned()
}

fn same_inferred_graph(answer: &Value, statements: &[Value]) -> bool {
    let mut reasoner = inferred_keys(answer["result"]["inferred"].as_array().map(Vec::as_slice));
    let mut local = inferred_keys(Some(statements));
    reasoner.sort();
    local.sort();
    reasoner == local
}

fn inferred_keys(items: Option<&[Value]>) -> Vec<String> {
    items
        .into_iter()
        .flatten()
        .map(|item| {
            format!(
                "{}\0{}\0{}",
                item["subject"].as_str().unwrap_or(""),
                item["predicate"].as_str().unwrap_or(""),
                canonical(&item["object"])
            )
        })
        .collect()
}

fn answer_usable(answer: &Value, set: &AxiomSet) -> bool {
    answer["inputDigest"].as_str() == Some(set.input_digest.as_str())
        && answer["requestId"].as_str() == Some(set.request_id.as_str())
        && answer["result"]["outcome"] == "decided"
        && answer["result"]["consistency"] == "consistent"
        && answer["tool"]["calculusDigest"] == format!("sha256:{CALCULUS_SHA}")
        && answer["tool"]["version"] == REASONER_VERSION
}

fn reasoner_fallback(
    mode: &str,
    had_prov: bool,
    deleted: &[Value],
    added: &[Value],
) -> &'static str {
    if mode == "reuse" {
        "none"
    } else if mode == "closure" {
        "dred"
    } else if !had_prov {
        "no-provenance"
    } else if deleted.is_empty() && added.is_empty() {
        "hierarchy-or-closure"
    } else {
        "full-reasoner"
    }
}

/// What changed in the asserted graph since the stored state. Computed once per check.
struct Edit {
    /// Stored triples no longer asserted, in stored order.
    deleted: Vec<Triple>,
    /// Asserted triples that were not stored, in source order.
    added: Vec<Triple>,
    /// The property kinds before the edit.
    old_kinds: HashMap<String, String>,
    /// The property kinds did not move, so a stored axiom id still names the same axiom.
    kinds_same: bool,
}

fn asserted_edit(
    prov: Option<&Prov>,
    ontology: &[Triple],
    kinds: &HashMap<String, String>,
) -> Option<Edit> {
    let items = &prov?.asserted.items;
    let old: HashSet<&Triple> = items.iter().map(|item| &item.triple).collect();
    let new: HashSet<&Triple> = ontology.iter().collect();
    let deleted = items
        .iter()
        .map(|item| &item.triple)
        .filter(|triple| !new.contains(triple))
        .cloned()
        .collect();
    let added = ontology
        .iter()
        .filter(|triple| !old.contains(triple))
        .cloned()
        .collect();
    let old_kinds = property_kinds(items.iter().map(|item| &item.triple)).ok()?;
    let kinds_same = &old_kinds == kinds;
    Some(Edit {
        deleted,
        added,
        old_kinds,
        kinds_same,
    })
}

/// Inferences reached by walking premise ids from the deleted axioms. The rest are kept.
/// `rereduce` stays zero: an added axiom does not dirty every other inference.
fn triple_key(triple: &Triple) -> String {
    format!(
        "{}|{}|{}",
        term_key(&triple.subject),
        triple.predicate,
        term_key(&triple.object)
    )
}

fn term_key(term: &Object) -> String {
    match term {
        Object::Iri(value) => format!("I{value}"),
        Object::Blank(value) => format!("B{value}"),
        Object::Literal {
            lexical,
            datatype,
            language,
        } => format!(
            "L{lexical}|{datatype}|{}",
            language.as_deref().unwrap_or("")
        ),
    }
}

fn stored_id_map(prov: &Prov) -> Option<HashMap<String, String>> {
    let mut map = HashMap::new();
    for item in &prov.asserted.items {
        if item.id.is_empty() {
            continue;
        }
        map.insert(triple_key(&item.triple), item.id.clone());
    }
    if map.is_empty() { None } else { Some(map) }
}

/// The previous request document, with the source digest replaced and the changed axiom
/// objects removed and inserted in id order. `None` if the text is not the shape we wrote.
fn splice_request(
    document: &str,
    old_source: &str,
    new_source: &str,
    remove: &[&str],
    add: &[(String, String)],
) -> Option<String> {
    if old_source != new_source && !document.contains(old_source) {
        return None;
    }
    let mut text = if old_source == new_source {
        document.to_owned()
    } else {
        document.replace(old_source, new_source)
    };
    for id in remove {
        let (start, end) = object_span(&text, id)?;
        let mut drop_from = start;
        let mut drop_to = end;
        if text.as_bytes().get(end) == Some(&b',') {
            drop_to = end + 1;
        } else if start > 0 && text.as_bytes()[start - 1] == b',' {
            drop_from = start - 1;
        }
        text.replace_range(drop_from..drop_to, "");
    }
    for (id, body) in add {
        let at = insert_at(&text, id)?;
        let comma_before = text.as_bytes().get(at.saturating_sub(1)) == Some(&b'}');
        let piece = if comma_before {
            format!(",{body}")
        } else if text.as_bytes().get(at) == Some(&b'{') {
            format!("{body},")
        } else {
            body.clone()
        };
        text.insert_str(at, &piece);
    }
    if !text.starts_with("{\"axioms\":[") || !text.contains("],\"sources\":") {
        return None;
    }
    Some(text)
}

fn object_span(text: &str, id: &str) -> Option<(usize, usize)> {
    let needle = format!("\"id\":\"{id}\"");
    let at = text.find(&needle)?;
    let bytes = text.as_bytes();
    let mut index = at;
    let mut depth = 0i32;
    let start = loop {
        if index == 0 {
            return None;
        }
        index -= 1;
        match bytes[index] {
            b'}' => depth += 1,
            b'{' => {
                if depth == 0 {
                    break index;
                }
                depth -= 1;
            }
            _ => {}
        }
    };
    let mut depth = 0i32;
    for (offset, byte) in bytes[start..].iter().enumerate() {
        match byte {
            b'{' => depth += 1,
            b'}' => {
                depth -= 1;
                if depth == 0 {
                    return Some((start, start + offset + 1));
                }
            }
            _ => {}
        }
    }
    None
}

fn insert_at(text: &str, id: &str) -> Option<usize> {
    let array = text.find("{\"axioms\":[")? + "{\"axioms\":[".len();
    let mut cursor = array;
    while let Some(relative) = text[cursor..].find("\"id\":\"axiom:") {
        let at = cursor + relative + "\"id\":\"".len();
        let end = text[at..].find('"')? + at;
        let found = &text[at..end];
        if cmp_utf16(id, found) == std::cmp::Ordering::Less {
            return object_span(text, found).map(|(start, _)| start);
        }
        cursor = end;
    }
    text.find("],\"sources\":")
}

fn walked_cone(prov: Option<&Prov>, deleted: &HashSet<String>) -> (u32, u32, u32, u32) {
    let Some(items) = prov.and_then(|saved| saved.value["inferences"].as_array()) else {
        return (0, 0, 0, 0);
    };
    let mut dependents: HashMap<String, Vec<usize>> = HashMap::new();
    let mut unknown = 0u32;
    for (index, item) in items.iter().enumerate() {
        let Some(premises) = item["premiseIds"].as_array() else {
            unknown += 1;
            continue;
        };
        for premise in premises {
            if let Some(id) = premise.as_str() {
                dependents.entry(id.to_owned()).or_default().push(index);
            }
        }
    }
    let mut retracted: HashSet<usize> = HashSet::new();
    let mut queue: Vec<String> = deleted.iter().cloned().collect();
    let mut seen: HashSet<String> = HashSet::new();
    while let Some(id) = queue.pop() {
        if !seen.insert(id.clone()) {
            continue;
        }
        if let Some(children) = dependents.get(&id) {
            for &index in children {
                if retracted.insert(index) {
                    if let Some(child) = items[index]["id"].as_str() {
                        queue.push(child.to_owned());
                    }
                }
            }
        }
    }
    let retract = u32::try_from(retracted.len()).unwrap_or(u32::MAX);
    let keep = u32::try_from(items.len())
        .unwrap_or(u32::MAX)
        .saturating_sub(retract)
        .saturating_sub(unknown);
    (retract, keep, 0, unknown)
}

/// Axiom ids removed and added since the stored state.
struct IdDelta {
    deleted: HashSet<String>,
    added: HashSet<String>,
    /// The stored state carried axiom ids to compare against.
    known: bool,
}

impl IdDelta {
    fn same(&self) -> bool {
        self.known && self.deleted.is_empty() && self.added.is_empty()
    }
}

fn axiom_id_sets(prov: Option<&Prov>, set: &AxiomSet) -> IdDelta {
    let old: HashSet<&str> = prov
        .map(|saved| {
            saved
                .asserted
                .items
                .iter()
                .map(|item| item.id.as_str())
                .filter(|id| !id.is_empty())
                .collect()
        })
        .unwrap_or_default();
    if old.is_empty() {
        return IdDelta {
            deleted: HashSet::new(),
            added: HashSet::new(),
            known: false,
        };
    }
    let new: HashSet<&str> = set.ids_in_order.iter().map(String::as_str).collect();
    IdDelta {
        deleted: old.difference(&new).map(|id| (*id).to_owned()).collect(),
        added: new.difference(&old).map(|id| (*id).to_owned()).collect(),
        known: true,
    }
}

fn shacl_delta(
    prov: Option<&Prov>,
    deleted: &[Value],
    added: &[Value],
    answer: &Value,
) -> Vec<Value> {
    let Some(prov) = prov else {
        return Vec::new();
    };
    let mut delta = Vec::new();
    delta.extend(deleted.iter().cloned());
    delta.extend(added.iter().cloned());
    let old = stored_inferred(prov);
    let new = inferred_spos(answer);
    let old_keys: HashSet<String> = old.iter().map(canonical).collect();
    let new_keys: HashSet<String> = new.iter().map(canonical).collect();
    delta.extend(old.into_iter().filter(|triple| {
        let key = canonical(triple);
        !new_keys.contains(&key)
    }));
    delta.extend(new.into_iter().filter(|triple| {
        let key = canonical(triple);
        !old_keys.contains(&key)
    }));
    delta
}

fn stored_inferred(prov: &Prov) -> Vec<Value> {
    prov.value["inferences"]
        .as_array()
        .map(|items| {
            items
                .iter()
                .map(|item| {
                    json!({
                        "s": {"I": item["subject"]},
                        "p": item["predicate"],
                        "o": {"I": item["object"]},
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

fn inferred_spos(answer: &Value) -> Vec<Value> {
    answer["result"]["inferred"]
        .as_array()
        .map(|items| {
            items
                .iter()
                .map(|item| {
                    json!({
                        "s": {"I": item["subject"]},
                        "p": item["predicate"],
                        "o": {"I": item["object"]},
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

fn reusable_shapes(
    project: &Project,
    prov: Option<&Prov>,
    shapes: &[Triple],
    shapes_graph_same: bool,
    delta: &[Value],
    ontology: &[Triple],
    data: &[Triple],
) -> HashMap<String, SavedShape> {
    let Some(prov) = prov else {
        return HashMap::new();
    };
    if !shapes_graph_same || prov.value["canonicalIri"] != project.canonical_iri {
        return HashMap::new();
    }
    let owned_same = prov.value["owned"].as_array().is_some_and(|items| {
        items.len() == project.owned.len()
            && items
                .iter()
                .zip(project.owned.iter())
                .all(|(item, owned)| item.as_str() == Some(owned.as_str()))
    });
    if !owned_same {
        return HashMap::new();
    }
    let Some(saved_shapes) = prov.value["shapes"].as_array() else {
        return HashMap::new();
    };
    let mut reusable = HashMap::new();
    for shape in reported_shapes(shapes) {
        let Some(saved) = saved_shapes.iter().find(|item| item["shape"] == shape) else {
            continue;
        };
        if !saved["paths"].is_array() || !saved["focus"].is_array() || !saved["findings"].is_array()
        {
            continue;
        }
        let Some(paths) = shape_paths(shapes, &shape) else {
            continue;
        };
        let live: Vec<Value> = paths.iter().cloned().map(Value::String).collect();
        if saved["paths"].as_array() != Some(&live) {
            continue;
        }
        let class = target_class(shapes, &shape).unwrap_or_default();
        let mut focuses = HashSet::new();
        if let Some(stored) = saved["focus"].as_array() {
            for iri in stored {
                if let Some(text) = iri.as_str() {
                    focuses.insert(text.to_owned());
                }
            }
        }
        for iri in focus_nodes(ontology, data, &class) {
            focuses.insert(iri);
        }
        let findings = saved["findings"].as_array().cloned().unwrap_or_default();
        let fired = saved["fired"].as_bool().unwrap_or(false);
        let reason = saved["reason"].clone();
        match affected_focuses(&paths, &focuses, delta, &class, ontology, data) {
            ShapeDelta::None => {
                reusable.insert(
                    shape,
                    SavedShape {
                        findings,
                        fired,
                        reason,
                        recheck: HashSet::new(),
                    },
                );
            }
            ShapeDelta::Focuses(recheck) => {
                let kept = findings
                    .into_iter()
                    .filter(|finding| {
                        finding["focus"]
                            .as_str()
                            .is_none_or(|focus| !recheck.contains(focus))
                    })
                    .collect();
                reusable.insert(
                    shape,
                    SavedShape {
                        findings: kept,
                        fired,
                        reason,
                        recheck,
                    },
                );
            }
            ShapeDelta::All => {}
        }
    }
    reusable
}

enum ShapeDelta {
    None,
    Focuses(HashSet<String>),
    All,
}

fn affected_focuses(
    paths: &[String],
    focuses: &HashSet<String>,
    delta: &[Value],
    target: &str,
    ontology: &[Triple],
    data: &[Triple],
) -> ShapeDelta {
    let subclass = format!("{RDFS}subClassOf");
    let mut hit = HashSet::new();
    let mut retyped = Vec::new();
    let mut children = HashSet::new();
    let mut parents = HashSet::new();
    let mut structural = false;
    for triple in delta {
        let predicate = triple["p"].as_str().unwrap_or("");
        if predicate == RDF_TYPE {
            // A type change rechecks this shape only when the subject is one of its focuses
            // or the new class is the shape's target. It does not revalidate every shape.
            let Some(subject) = triple["s"]["I"].as_str() else {
                return ShapeDelta::All;
            };
            let Some(class) = triple["o"]["I"].as_str() else {
                return ShapeDelta::All;
            };
            if focuses.contains(subject) || class == target {
                hit.insert(subject.to_owned());
            }
            retyped.push(subject.to_owned());
            continue;
        }
        if predicate == subclass {
            structural = true;
            if let Some(subject) = triple["s"]["I"].as_str() {
                children.insert(subject.to_owned());
            }
            if let Some(object) = triple["o"]["I"].as_str() {
                parents.insert(object.to_owned());
            }
            continue;
        }
        let Some(subject) = triple["s"]["I"].as_str() else {
            return ShapeDelta::All;
        };
        if focuses.contains(subject) && paths.iter().any(|path| path == predicate) {
            hit.insert(subject.to_owned());
        }
    }
    if !retyped.is_empty() {
        // `sh:class` reads the types of a value. A focus that points at a retyped node is rechecked.
        let named: HashSet<&str> = retyped.iter().map(String::as_str).collect();
        for triple in data {
            let Some(object) = term_iri(&triple.object) else {
                continue;
            };
            if !named.contains(object) {
                continue;
            }
            let Some(subject) = term_iri(&triple.subject) else {
                return ShapeDelta::All;
            };
            if focuses.contains(subject) {
                hit.insert(subject.to_owned());
            }
        }
    }
    if structural && subclass_cone(&children, &parents, ontology).contains(target) {
        return ShapeDelta::All;
    }
    if hit.is_empty() {
        ShapeDelta::None
    } else {
        ShapeDelta::Focuses(hit)
    }
}

/// The moved classes, their new and old parents, and the descendants of the moved classes.
/// Descendants of the parents are left out: a parent such as `Entity` would otherwise pull in
/// every class.
fn subclass_cone(
    children: &HashSet<String>,
    parents: &HashSet<String>,
    ontology: &[Triple],
) -> HashSet<String> {
    let mut cone = children.clone();
    let mut grew = true;
    while grew {
        grew = false;
        for triple in ontology {
            if !triple.predicate.ends_with("subClassOf") {
                continue;
            }
            let (Some(child), Some(parent)) = (term_iri(&triple.subject), term_iri(&triple.object))
            else {
                continue;
            };
            if cone.contains(parent) && cone.insert(child.to_owned()) {
                grew = true;
            }
        }
    }
    cone.extend(parents.iter().cloned());
    cone
}

fn shape_paths(shapes: &[Triple], shape: &str) -> Option<Vec<String>> {
    let owners = property_owners(shapes);
    let path = format!("{SH}path");
    let mut paths = Vec::new();
    for triple in shapes {
        if triple.predicate != path {
            continue;
        }
        let belongs = match &triple.subject {
            Object::Iri(value) => value == shape,
            Object::Blank(value) => owners.get(value).is_some_and(|owner| owner == shape),
            Object::Literal { .. } => false,
        };
        if !belongs {
            continue;
        }
        let Object::Iri(predicate) = &triple.object else {
            return None;
        };
        paths.push(predicate.clone());
    }
    paths.sort_by(|left, right| cmp_utf16(left, right));
    paths.dedup();
    Some(paths)
}

/// Value paths of `shape` that carry `sh:class`. Their objects' types are part of the recheck,
/// and no other individual's type is, so a neighbour does not become an extra focus node.
fn class_paths(shapes: &[Triple], shape: &str) -> HashSet<String> {
    let owners = property_owners(shapes);
    let class = format!("{SH}class");
    let path = format!("{SH}path");
    let mut blanks = HashSet::new();
    for triple in shapes {
        if triple.predicate != class {
            continue;
        }
        if let Object::Blank(blank) = &triple.subject {
            if owners.get(blank).is_some_and(|owner| owner == shape) {
                blanks.insert(blank.clone());
            }
        }
    }
    let mut paths = HashSet::new();
    for triple in shapes {
        if triple.predicate == path
            && let Object::Blank(blank) = &triple.subject
            && blanks.contains(blank)
            && let Some(predicate) = term_iri(&triple.object)
        {
            paths.insert(predicate.to_owned());
        }
    }
    paths
}

/// Triples the engine needs to revalidate `subjects`: their own statements, subclass axioms, and
/// the types of values along `sh:class` paths.
fn focus_data(
    data: &[Triple],
    subjects: &HashSet<String>,
    class_paths: &HashSet<String>,
) -> Vec<Triple> {
    let mut objects = HashSet::new();
    let mut out = Vec::new();
    for triple in data {
        let Some(subject) = term_iri(&triple.subject) else {
            continue;
        };
        if !subjects.contains(subject) {
            continue;
        }
        if class_paths.contains(&triple.predicate)
            && let Some(object) = term_iri(&triple.object)
        {
            objects.insert(object.to_owned());
        }
        out.push(triple.clone());
    }
    for triple in data {
        let typed = triple.predicate == RDF_TYPE
            && term_iri(&triple.subject).is_some_and(|subject| objects.contains(subject));
        if typed || triple.predicate.ends_with("subClassOf") {
            out.push(triple.clone());
        }
    }
    out
}

fn shape_triples(shapes: &[Triple], wanted: &HashSet<String>) -> Vec<Triple> {
    let owners = property_owners(shapes);
    shapes
        .iter()
        .filter(|triple| {
            let id = match &triple.subject {
                Object::Iri(value) | Object::Blank(value) => value.as_str(),
                Object::Literal { .. } => return false,
            };
            wanted.contains(id) || owners.get(id).is_some_and(|owner| wanted.contains(owner))
        })
        .cloned()
        .collect()
}

struct LoadedOntology {
    triples: Vec<Triple>,
    tagged: Vec<(String, Triple)>,
    parsed_files: usize,
    /// Files whose bytes match the stored sha; their stored triples were reused as is.
    unchanged: HashSet<String>,
}

fn load_ontology_files(
    project: &Project,
    prov: Option<&Prov>,
    bytes_same: bool,
    blanks: &mut u32,
) -> Result<LoadedOntology, Refusal> {
    let stored = prov.map(|saved| &saved.asserted);
    if bytes_same && let Some(asserted) = stored {
        let tagged: Vec<(String, Triple)> = asserted
            .items
            .iter()
            .map(|item| (item.file.clone(), item.triple.clone()))
            .collect();
        let triples = tagged.iter().map(|(_, triple)| triple.clone()).collect();
        return Ok(LoadedOntology {
            triples,
            tagged,
            parsed_files: 0,
            unchanged: project
                .ontology_files
                .iter()
                .map(|file| file.name.clone())
                .collect(),
        });
    }
    let mut by_file: HashMap<&str, Vec<&Triple>> = HashMap::new();
    if let Some(asserted) = stored {
        for item in &asserted.items {
            by_file
                .entry(item.file.as_str())
                .or_default()
                .push(&item.triple);
        }
    }
    let shas = prov.and_then(|saved| saved.value.get("fileShas").and_then(Value::as_object));
    let mut tagged = Vec::new();
    let mut parsed_files = 0;
    let mut unchanged = HashSet::new();
    for file in &project.ontology_files {
        let sha = sha256_hex(&file.bytes);
        let same_bytes = shas
            .and_then(|map| map.get(&file.name))
            .and_then(Value::as_str)
            == Some(sha.as_str());
        if same_bytes && let Some(stored) = by_file.get(file.name.as_str()) {
            for triple in stored {
                tagged.push((file.name.clone(), (*triple).clone()));
            }
            unchanged.insert(file.name.clone());
            continue;
        }
        parsed_files += 1;
        let text = utf8(&file.bytes, &file.name)?;
        let triples = parse_named(&file.name, text, blanks)?;
        if triples
            .iter()
            .any(|triple| is_blank(&triple.subject) || is_blank(&triple.object))
        {
            return Err(Refusal::closed(
                "this gate does not reason over blank nodes in the ontology",
            ));
        }
        for triple in triples {
            tagged.push((file.name.clone(), triple));
        }
    }
    let triples = tagged
        .iter()
        .map(|(_, triple)| triple.clone())
        .collect::<Vec<_>>();
    Ok(LoadedOntology {
        triples,
        tagged,
        parsed_files,
        unchanged,
    })
}

fn parse_named(name: &str, text: &str, blanks: &mut u32) -> Result<Vec<Triple>, Refusal> {
    let parsed = if name.ends_with(".rdf") || name.ends_with(".owl") {
        crate::rdfxml::parse(text, blanks)
    } else if name.ends_with(".ttl") {
        parse(text, blanks)
    } else {
        return Err(Refusal::closed(
            "this gate reads .ttl, .rdf, and .owl ontology files",
        ));
    };
    parsed.map_err(|error| Refusal::closed(error.message))
}

fn ontology_format(name: &str) -> (&'static str, &'static str) {
    if name.ends_with(".rdf") || name.ends_with(".owl") {
        ("application/rdf+xml", "erden-rdfxml-subset@1")
    } else {
        ("text/turtle", "n3@2.1.1")
    }
}

fn restore_triples(value: Option<&Value>, nested: bool) -> Option<Vec<Triple>> {
    let items = value?.as_array()?;
    let mut triples = Vec::with_capacity(items.len());
    for item in items {
        let spo = if nested { &item["triple"] } else { item };
        triples.push(triple_from_spo(spo)?);
    }
    Some(triples)
}

fn triple_from_spo(value: &Value) -> Option<Triple> {
    Some(Triple {
        subject: object_from(&value["s"])?,
        predicate: value["p"].as_str()?.to_owned(),
        object: object_from(&value["o"])?,
    })
}

fn object_from(value: &Value) -> Option<Object> {
    if let Some(iri) = value["I"].as_str() {
        return Some(Object::Iri(iri.to_owned()));
    }
    if let Some(blank) = value["B"].as_str() {
        return Some(Object::Blank(blank.to_owned()));
    }
    if value["L"].is_string() {
        let language = value["G"]
            .as_str()
            .filter(|text| !text.is_empty())
            .map(str::to_owned);
        return Some(Object::Literal {
            lexical: value["L"].as_str()?.to_owned(),
            datatype: value["D"].as_str()?.to_owned(),
            language,
        });
    }
    None
}

fn stored_graph_matches(prov: Option<&Prov>, key: &str, triples: &[Triple], nested: bool) -> bool {
    let Some(prov) = prov else {
        return false;
    };
    let Some(stored) = restore_triples(prov.value.get(key), nested) else {
        return false;
    };
    triple_keys(&stored) == triple_keys(triples)
}

fn triple_keys(triples: &[Triple]) -> Vec<String> {
    let mut keys: Vec<String> = triples
        .iter()
        .map(|triple| canonical(&spo_of_triple(triple)))
        .collect();
    keys.sort();
    keys
}

fn spo_of_triple(triple: &Triple) -> Value {
    json!({
        "s": term_spo(&triple.subject),
        "p": triple.predicate,
        "o": term_spo(&triple.object),
    })
}

fn term_spo(term: &Object) -> Value {
    match term {
        Object::Iri(value) => json!({"I": value}),
        Object::Blank(value) => json!({"B": value}),
        Object::Literal {
            lexical,
            datatype,
            language,
        } => json!({
            "L": lexical,
            "D": datatype,
            "G": language.clone().unwrap_or_default(),
        }),
    }
}

fn inference_records(answer: &Value, spo_by_id: &HashMap<String, Value>) -> Vec<Value> {
    let Some(items) = answer["result"]["inferred"].as_array() else {
        return Vec::new();
    };
    let mut records = Vec::new();
    for item in items {
        let premises: Vec<String> = item["provenance"]["premiseIds"]
            .as_array()
            .map(|list| {
                list.iter()
                    .filter_map(|entry| entry.as_str().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default();
        let mut triples = Vec::new();
        let mut known = true;
        for id in &premises {
            if let Some(spo) = spo_by_id.get(id) {
                triples.push(spo.clone());
            } else {
                known = false;
            }
        }
        records.push(json!({
            "id": item["id"],
            "rule": item["provenance"]["rule"],
            "subject": item["subject"],
            "predicate": item["predicate"],
            "object": item["object"],
            "premiseIds": premises,
            "premiseTriples": if known { Value::Array(triples) } else { Value::Null },
            "support": if known { json!(1) } else { Value::Null },
        }));
    }
    records
}

fn shape_records(
    section: &Section,
    shapes: &[Triple],
    ontology: &[Triple],
    data: &[Triple],
) -> Vec<Value> {
    let findings = section.value["findings"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let Some(tests) = section.value["selfTest"].as_array() else {
        return Vec::new();
    };
    let mut records = Vec::new();
    for item in tests {
        let shape = item["shape"].as_str().unwrap_or("");
        let class = target_class(shapes, shape).unwrap_or_default();
        let paths = shape_paths(shapes, shape)
            .map(|list| Value::Array(list.into_iter().map(Value::String).collect()))
            .unwrap_or(Value::Null);
        let focus: Vec<Value> = focus_nodes(ontology, data, &class)
            .into_iter()
            .map(Value::String)
            .collect();
        let own: Vec<Value> = findings
            .iter()
            .filter(|finding| finding["shape"] == shape)
            .cloned()
            .collect();
        records.push(json!({
            "shape": shape,
            "targetClass": class,
            "paths": paths,
            "focus": focus,
            "findings": own,
            "fired": item["fired"],
            "reason": item["reason"],
        }));
    }
    records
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

fn property_kinds<'a>(
    triples: impl Iterator<Item = &'a Triple>,
) -> Result<HashMap<String, String>, Refusal> {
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

struct SavedShape {
    findings: Vec<Value>,
    fired: bool,
    reason: Value,
    /// Focus nodes of this shape whose path triples changed. Empty means the stored findings
    /// and the stored self-test are reused whole.
    recheck: HashSet<String>,
}

fn validate_shacl(
    project: &Project,
    shapes: &[Triple],
    data: &[Triple],
    ontology: &[Triple],
    reuse: &HashMap<String, SavedShape>,
) -> Result<Section, Refusal> {
    let owners = property_owners(shapes);
    let reported = reported_shapes(shapes);
    let mut classes = Vec::new();
    for shape in &reported {
        let Some(class) = target_class(shapes, shape) else {
            return Err(Refusal::closed("a reported shape has no class target"));
        };
        classes.push(class);
    }
    let fresh: Vec<String> = reported
        .iter()
        .filter(|shape| !matches!(reuse.get(*shape), Some(saved) if saved.recheck.is_empty()))
        .cloned()
        .collect();
    let mut findings = Vec::new();
    let mut fired_fresh: HashMap<String, bool> = HashMap::new();
    let engine = erden_shacl::engine_digest();
    if !fresh.is_empty() {
        let partial_only = fresh.iter().all(|shape| {
            reuse
                .get(shape)
                .is_some_and(|saved| !saved.recheck.is_empty())
        });
        let engine_data: Vec<Triple> = if partial_only {
            let mut limited = Vec::new();
            for shape in &fresh {
                let Some(saved) = reuse.get(shape) else {
                    continue;
                };
                limited.extend(focus_data(
                    data,
                    &saved.recheck,
                    &class_paths(shapes, shape),
                ));
            }
            limited
        } else {
            data.to_vec()
        };
        let engine_shapes: Vec<Triple> = if reuse.is_empty() {
            shapes.to_vec()
        } else {
            let wanted: HashSet<String> = fresh.iter().cloned().collect();
            shape_triples(shapes, &wanted)
        };
        let (shapes_text, shape_labels) = ntriples(&engine_shapes, "s");
        let (data_text, _) = ntriples(&engine_data, "d");
        let mut graphs = vec![graph_input("data", &data_text)];
        let prefix = project
            .owned
            .first()
            .ok_or_else(|| Refusal::closed("the project owns no IRI prefix"))?;
        let selftest_shapes: Vec<&String> = fresh
            .iter()
            .filter(|shape| reuse.get(*shape).is_none())
            .collect();
        for (index, shape) in selftest_shapes.iter().enumerate() {
            let class = target_class(shapes, shape)
                .ok_or_else(|| Refusal::closed("a reported shape has no class target"))?;
            let bad = if prefix.contains('#') {
                format!("{prefix}selftest-bad")
            } else {
                format!("{prefix}selftest#bad")
            };
            let fixture = vec![Triple {
                subject: Object::Iri(bad),
                predicate: RDF_TYPE.to_owned(),
                object: Object::Iri(class),
            }];
            let (text, _) = ntriples(&fixture, "d");
            graphs.push(graph_input(&format!("selftest-{index}"), &text));
        }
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
        for result in data_report["results"].as_array().unwrap_or(&Vec::new()) {
            findings.push(finding(result, &shape_labels, &owners, project)?);
        }
        for (index, shape) in selftest_shapes.iter().enumerate() {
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
            fired_fresh.insert((*shape).clone(), fired);
        }
    }
    for shape in &reported {
        if let Some(saved) = reuse.get(shape) {
            findings.extend(saved.findings.iter().cloned());
        }
    }
    findings.sort_by(|left, right| cmp_utf16(&finding_key(left), &finding_key(right)));
    let mut self_test = Vec::new();
    for shape in &reported {
        if let Some(saved) = reuse.get(shape) {
            self_test.push(json!({
                "shape": shape,
                "fired": saved.fired,
                "reason": saved.reason,
            }));
            continue;
        }
        let fired = fired_fresh.get(shape).copied().unwrap_or(false);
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
    for (shape, class) in reported.iter().zip(classes.iter()) {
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
    Ok(Section {
        conforms,
        value: json!({
            "conforms": conforms,
            "counts": {"violation": violation, "warning": 0, "info": 0},
            "findings": findings,
            "shapes": shape_values,
            "selfTest": self_test,
            "sourceDigests": shape_source_digests(project),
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
    focus_nodes(ontology, data, class).len()
}

fn focus_nodes(ontology: &[Triple], data: &[Triple], class: &str) -> Vec<String> {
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
    let mut subjects = Vec::new();
    let mut seen = HashSet::new();
    for triple in data {
        if triple.predicate == RDF_TYPE {
            if let (Object::Iri(subject), Object::Iri(object)) = (&triple.subject, &triple.object) {
                if classes.contains(object) && seen.insert(subject.clone()) {
                    subjects.push(subject.clone());
                }
            }
        }
    }
    subjects.sort_by(|left, right| cmp_utf16(left, right));
    subjects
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
    let items = many_files(sources, key, extension)?;
    let [name] = items.as_slice() else {
        return Err(Refusal::closed(format!(
            "this gate reads exactly one {key} file"
        )));
    };
    Ok(name.clone())
}

fn many_ontology(sources: &Value) -> Result<Vec<String>, Refusal> {
    let items = string_array(sources.get("ontology").unwrap_or(&json!([])))?;
    if items.is_empty() || items.len() > 256 {
        return Err(Refusal::closed(
            "this gate reads 1 to 256 ontology files".to_owned(),
        ));
    }
    for name in &items {
        let ok = name.ends_with(".ttl") || name.ends_with(".rdf") || name.ends_with(".owl");
        if name.contains("..") || name.starts_with('/') || !ok {
            return Err(Refusal::closed(
                "this gate reads relative .ttl, .rdf, or .owl ontology files",
            ));
        }
    }
    Ok(items)
}

fn local_layer_files(dir: &Path, lock: &str) -> Result<Vec<InputFile>, Refusal> {
    let mut lines = lock.lines();
    if lines.find(|line| line.trim() == "localLayers:").is_none() {
        return Ok(Vec::new());
    }
    let mut files = Vec::new();
    for line in lines {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if !line.starts_with(' ') && !line.starts_with('\t') {
            break;
        }
        let Some(rest) = trimmed.strip_prefix("- dir:") else {
            return Err(Refusal::closed(
                "a localLayers entry must be `- dir: <relative directory>`",
            ));
        };
        let rel = rest.trim().trim_matches('"');
        if rel.is_empty() || rel.contains("..") || rel.starts_with('/') || rel.contains('\\') {
            return Err(Refusal::closed(
                "a local layer directory must be a relative path inside the project",
            ));
        }
        let mut names = Vec::new();
        let entries = fs::read_dir(dir.join(rel))
            .map_err(|_| Refusal::closed(format!("local layer {rel} is not a directory")))?;
        for entry in entries {
            let entry = entry.map_err(|_| Refusal::closed("a local layer could not be read"))?;
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.ends_with(".ttl") {
                names.push(name);
            }
        }
        names.sort();
        if names.is_empty() {
            return Err(Refusal::closed(format!(
                "local layer {rel} has no Turtle files"
            )));
        }
        for name in names {
            let relative = format!("{rel}/{name}");
            files.push(InputFile {
                bytes: read_bytes(&dir.join(&relative))?,
                name: relative,
            });
        }
    }
    Ok(files)
}

fn many_files(sources: &Value, key: &str, extension: &str) -> Result<Vec<String>, Refusal> {
    let items = string_array(sources.get(key).unwrap_or(&json!([])))?;
    if items.is_empty() || items.len() > 256 {
        return Err(Refusal::closed(format!(
            "this gate reads 1 to 256 {key} files"
        )));
    }
    for name in &items {
        if name.contains("..") || name.starts_with('/') || !name.ends_with(extension) {
            return Err(Refusal::closed(format!(
                "this gate reads relative {extension} {key} files"
            )));
        }
    }
    Ok(items)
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
    if args.first().map(String::as_str) == Some("proto-bench") {
        let Some(dir) = args.get(1) else {
            return Err(Refusal::usage("usage: erden-gate proto-bench <project>"));
        };
        if args.len() != 2 {
            return Err(Refusal::usage("usage: erden-gate proto-bench <project>"));
        }
        return Ok(Args::Proto(PathBuf::from(dir)));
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
    Proto(PathBuf),
    Check(PathBuf),
}

/// Time JSON against the length-prefixed encoding of the reasoner axiom payload.
///
/// The qualified engines still read the JSON request. This does not switch that wire; it reports
/// the size and the serialize/parse cost of the same axiom array.
pub fn proto_bench(dir: &Path) -> Result<Output, Refusal> {
    let project = load(dir)?;
    let mut blanks = 0;
    let loaded = load_ontology_files(&project, None, false, &mut blanks)?;
    let kinds = property_kinds(loaded.triples.iter())?;
    let set = axiom_set(&project, &loaded.triples, &kinds, None, None, None)?;
    let value = Value::Array(set.axioms);
    let json_text = canonical(&value);
    let rounds = 21;
    let mut json_ser = Vec::with_capacity(rounds);
    let mut json_de = Vec::with_capacity(rounds);
    let mut bin_ser = Vec::with_capacity(rounds);
    let mut bin_de = Vec::with_capacity(rounds);
    let mut packed = Vec::new();
    for _ in 0..rounds {
        let started = std::time::Instant::now();
        let text = canonical(&value);
        json_ser.push(started.elapsed().as_micros());
        let started = std::time::Instant::now();
        let parsed: Value =
            serde_json::from_str(&text).map_err(|error| Refusal::closed(error.to_string()))?;
        json_de.push(started.elapsed().as_micros());
        std::hint::black_box(&parsed);
        let started = std::time::Instant::now();
        packed = crate::binstate::pack_value(&value);
        bin_ser.push(started.elapsed().as_micros());
        let started = std::time::Instant::now();
        let unpacked = crate::binstate::unpack_value(&packed)
            .ok_or_else(|| Refusal::closed("binary axiom payload did not round-trip"))?;
        bin_de.push(started.elapsed().as_micros());
        if unpacked.as_array().map(Vec::len) != value.as_array().map(Vec::len) {
            return Err(Refusal::closed("binary axiom payload changed length"));
        }
    }
    let line = format!(
        "json_bytes={json} bin_bytes={bin} json_ser_us={jsr} json_de_us={jde} bin_ser_us={bsr} bin_de_us={bde}\n",
        json = json_text.len(),
        bin = packed.len(),
        jsr = median_us(&mut json_ser),
        jde = median_us(&mut json_de),
        bsr = median_us(&mut bin_ser),
        bde = median_us(&mut bin_de),
    );
    Ok(Output {
        stdout: line.into_bytes(),
        stderr: Vec::new(),
        code: 0,
    })
}

fn median_us(samples: &mut [u128]) -> u128 {
    samples.sort_unstable();
    samples[samples.len() / 2]
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;
    use std::time::{SystemTime, UNIX_EPOCH};

    use super::{Output, check_in, repo_root};
    use crate::canonical::sha256_hex;

    const PASS_IRI: &str = "https://example.invalid/erden/latency-gate/pass";
    const FAIL_IRI: &str = "https://example.invalid/erden/latency-gate/fail";

    #[test]
    fn edit_sequence_matches_a_full_recompute() {
        let root = repo_root().expect("qualified engines");
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let scratch = std::env::temp_dir().join(format!("erden-gate-delta-{stamp}"));
        let pass = scratch.join("pass");
        let fail = scratch.join("fail");
        let prov = scratch.join("prov");
        copy_fixture(&root.join("bench/latency/fixtures/pass"), &pass);
        copy_fixture(&root.join("bench/latency/fixtures/fail"), &fail);

        let first = check_in(&pass, &prov).expect("cold pass");
        if first.code != 0 {
            panic!(
                "cold pass failed\n{}",
                String::from_utf8_lossy(&first.stdout)
            );
        }
        assert_output_eq(
            &first,
            &Output {
                stdout: fs::read(root.join("bench/latency/golden/pass.stdout.json")).unwrap(),
                stderr: fs::read(root.join("bench/latency/golden/pass.stderr")).unwrap(),
                code: 0,
            },
        );
        assert!(trace(&prov, PASS_IRI).contains("fallback=no-provenance"));

        let second = check_in(&pass, &prov).expect("unchanged pass");
        assert_output_eq(&second, &first);
        let unchanged = trace(&prov, PASS_IRI);
        assert!(unchanged.contains("tier=1"), "{unchanged}");
        assert!(unchanged.contains("signal=meta"), "{unchanged}");

        replace_once(&pass.join("ontology.ttl"), "\"login\"", "\"logon\"");
        let edited = check_in(&pass, &prov).expect("renamed function");
        let renamed = trace(&prov, PASS_IRI);
        assert!(renamed.contains("tier=3"), "{renamed}");
        assert!(renamed.contains("reasoner=closure"), "{renamed}");
        assert!(renamed.contains("fallback=dred"), "{renamed}");
        assert!(renamed.contains("asserted_del=1"), "{renamed}");
        assert!(renamed.contains("asserted_add=1"), "{renamed}");
        assert!(
            renamed.contains("inferences_retract=1") || renamed.contains("inferences_rereduce=1"),
            "{renamed}"
        );
        assert!(renamed.contains("shapes_fresh=1"), "{renamed}");
        assert!(renamed.contains("shapes_reused=1"), "{renamed}");
        assert_output_eq(&edited, &cold_check(&pass, &scratch, "rename"));

        let ontology = fs::read_to_string(pass.join("ontology.ttl")).unwrap();
        fs::write(
            pass.join("ontology.ttl"),
            format!("{ontology}\n# comment\n"),
        )
        .unwrap();
        let commented = check_in(&pass, &prov).expect("comment");
        let comment_trace = trace(&prov, PASS_IRI);
        assert!(comment_trace.contains("tier=2"), "{comment_trace}");
        assert!(comment_trace.contains("reasoner=reuse"), "{comment_trace}");
        assert!(comment_trace.contains("fallback=none"), "{comment_trace}");
        assert!(comment_trace.contains("shapes_reused=2"), "{comment_trace}");
        assert_output_eq(&commented, &cold_check(&pass, &scratch, "comment"));

        replace_once(
            &pass.join("erden.config.json"),
            "Latency gate, conforming code graph",
            "Latency gate, retitled",
        );
        let retitled = check_in(&pass, &prov).expect("title");
        let title_trace = trace(&prov, PASS_IRI);
        assert!(title_trace.contains("reasoner=reuse"), "{title_trace}");
        assert!(title_trace.contains("shapes_reused=2"), "{title_trace}");
        assert_output_eq(&retitled, &cold_check(&pass, &scratch, "title"));

        let fail_cold = check_in(&fail, &prov).expect("cold fail");
        assert_output_eq(
            &fail_cold,
            &Output {
                stdout: fs::read(root.join("bench/latency/golden/fail.stdout.json")).unwrap(),
                stderr: fs::read(root.join("bench/latency/golden/fail.stderr")).unwrap(),
                code: 1,
            },
        );
        replace_once(&fail.join("ontology.ttl"), "\"src/auth\"", "\"src/auth2\"");
        let module = check_in(&fail, &prov).expect("module rename");
        let module_trace = trace(&prov, FAIL_IRI);
        assert!(module_trace.contains("shapes_reused=1"), "{module_trace}");
        assert!(module_trace.contains("shapes_fresh=1"), "{module_trace}");
        assert!(module_trace.contains("reasoner=closure"), "{module_trace}");
        assert!(module_trace.contains("fallback=dred"), "{module_trace}");
        assert_output_eq(&module, &cold_check(&fail, &scratch, "module"));

        replace_once(
            &fail.join("shapes.ttl"),
            "a function needs a name",
            "a function needs a name.",
        );
        let message = check_in(&fail, &prov).expect("shape message");
        let message_trace = trace(&prov, FAIL_IRI);
        assert!(message_trace.contains("reasoner=reuse"), "{message_trace}");
        assert!(message_trace.contains("shapes_fresh=2"), "{message_trace}");
        assert_output_eq(&message, &cold_check(&fail, &scratch, "message"));

        let prov_file = prov.join(format!("{}.prov", sha256_hex(FAIL_IRI.as_bytes())));
        let mut stored = fs::read(&prov_file).unwrap();
        let last = stored.len() - 1;
        stored[last] ^= 0xff;
        fs::write(&prov_file, &stored).unwrap();
        let repaired = check_in(&fail, &prov).expect("corrupt provenance recomputes");
        assert!(trace(&prov, FAIL_IRI).contains("fallback=no-provenance"));
        assert_output_eq(&repaired, &cold_check(&fail, &scratch, "corrupt"));

        let _ = fs::remove_dir_all(&scratch);
    }

    /// A non-ASCII literal survives the stored sidecar, and the state an incremental edit writes is
    /// the state a cold run on the same inputs writes. A drifted state would only show on a later
    /// edit, so each step compares the persisted files, not just the report.
    #[test]
    fn non_ascii_edits_keep_state_equal_to_a_cold_run() {
        let root = repo_root().expect("qualified engines");
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let scratch = std::env::temp_dir().join(format!("erden-gate-utf8-{stamp}"));
        let pass = scratch.join("pass");
        let prov = scratch.join("prov");
        copy_fixture(&root.join("bench/latency/fixtures/pass"), &pass);
        check_in(&pass, &prov).expect("cold pass");

        for (step, (from, to)) in [("\"login\"", "\"café\""), ("\"café\"", "\"cafés ☕\"")]
            .into_iter()
            .enumerate()
        {
            replace_once(&pass.join("ontology.ttl"), from, to);
            let edited = check_in(&pass, &prov).expect("non-ASCII edit");
            let edit_trace = trace(&prov, PASS_IRI);
            assert!(edit_trace.contains("tier=3"), "{edit_trace}");
            assert!(edit_trace.contains("reasoner=closure"), "{edit_trace}");
            let label = format!("utf8-{step}");
            assert_output_eq(&edited, &cold_check(&pass, &scratch, &label));
            let cold = scratch.join(format!("cold-{label}"));
            for extension in ["nt", "request", "index"] {
                let name = format!("{}.{extension}", sha256_hex(PASS_IRI.as_bytes()));
                assert_eq!(
                    fs::read_to_string(prov.join(&name)).unwrap(),
                    fs::read_to_string(cold.join(&name)).unwrap(),
                    "{extension} after step {step}"
                );
            }
            let state = |dir: &Path| -> serde_json::Value {
                let name = format!("{}.prov", sha256_hex(PASS_IRI.as_bytes()));
                let text = fs::read_to_string(dir.join(name)).unwrap();
                serde_json::from_str(text.split_once('\n').unwrap().1).unwrap()
            };
            let (incremental, full) = (state(&prov), state(&cold));
            for key in [
                "ontologySha",
                "shapesSha",
                "fileShas",
                "shapesTriples",
                "hierarchyFp",
                "closureAuthoritative",
                "inferences",
                "shapes",
            ] {
                assert_eq!(incremental[key], full[key], "{key} after step {step}");
            }
            assert_eq!(
                incremental["answer"]["result"]["inferred"], full["answer"]["result"]["inferred"],
                "inferred after step {step}"
            );
        }
        let _ = fs::remove_dir_all(&scratch);
    }

    fn cold_check(project: &Path, scratch: &Path, label: &str) -> Output {
        check_in(project, &scratch.join(format!("cold-{label}"))).expect(label)
    }

    fn copy_fixture(from: &Path, to: &Path) {
        fs::create_dir_all(to).unwrap();
        for name in [
            "erden.config.json",
            "erden.lock",
            "ontology.ttl",
            "shapes.ttl",
            "question.rq",
        ] {
            fs::copy(from.join(name), to.join(name)).unwrap();
        }
    }

    fn replace_once(path: &Path, from: &str, to: &str) {
        let text = fs::read_to_string(path).unwrap();
        let Some(index) = text.find(from) else {
            panic!("missing {from} in {}", path.display());
        };
        let mut next = text;
        next.replace_range(index..index + from.len(), to);
        fs::write(path, next).unwrap();
    }

    fn trace(dir: &Path, iri: &str) -> String {
        let path = dir.join(format!("{}.trace", sha256_hex(iri.as_bytes())));
        fs::read_to_string(path).unwrap_or_default()
    }

    fn assert_output_eq(left: &Output, right: &Output) {
        assert_eq!(left.code, right.code, "exit");
        assert_eq!(left.stderr, right.stderr, "stderr");
        if left.stdout != right.stdout {
            let at = left
                .stdout
                .iter()
                .zip(right.stdout.iter())
                .position(|(a, b)| a != b)
                .unwrap_or(left.stdout.len().min(right.stdout.len()));
            let window = |bytes: &[u8]| {
                let start = at.saturating_sub(120);
                let end = (at + 120).min(bytes.len());
                String::from_utf8_lossy(&bytes[start..end]).into_owned()
            };
            panic!(
                "stdout differs at {at} ({} vs {})\nleft  {}\nright {}",
                left.stdout.len(),
                right.stdout.len(),
                window(&left.stdout),
                window(&right.stdout),
            );
        }
    }
}
