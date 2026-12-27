//! The latency-bench slice of `erden check`: one Turtle ontology, one Turtle shapes file, one
//! competency question, no dependencies. Anything else fails closed (exit 3). Reports are canonical
//! JSON, the same bytes `erden check --json` writes for these fixtures.

#![allow(clippy::collapsible_if)]

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::canonical::{
    Utf16, canonical, canonical_sha256, cmp_utf16, sha256_hex, sha256_prefixed,
};
use crate::prov::{self, Prov};
use crate::turtle::{Object, RDF_TYPE, Triple, graph_hash, ntriples, parse};

/// The pinned engine binaries of the target this gate is built for, and their sizes (src/pins.rs).
pub use crate::pins::{ENGINE_DIRECTORY, REASONER_BYTES, REASONER_PIN, SHACL_BYTES, SHACL_PIN};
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
const SH_PATH: &str = "http://www.w3.org/ns/shacl#path";
const SH_CLASS: &str = "http://www.w3.org/ns/shacl#class";
const SH_PROPERTY: &str = "http://www.w3.org/ns/shacl#property";
const SH_NODE_SHAPE: &str = "http://www.w3.org/ns/shacl#NodeShape";
const SH_TARGET_CLASS: &str = "http://www.w3.org/ns/shacl#targetClass";
const RDFS_SUBCLASS_OF: &str = "http://www.w3.org/2000/01/rdf-schema#subClassOf";
const RDFS_DOMAIN: &str = "http://www.w3.org/2000/01/rdf-schema#domain";
const RDFS_RANGE: &str = "http://www.w3.org/2000/01/rdf-schema#range";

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
    pub kind: RefusalKind,
}

/// Why the gate refused. A caller that has another way to check the project (the Erden CLI) may run it for an
/// `Unsupported` refusal; an `Integrity` refusal is about the engines themselves and must surface.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RefusalKind {
    /// The command line was wrong (exit 2).
    Usage,
    /// The project is outside what this gate checks, or it could not finish it (exit 3).
    Unsupported,
    /// A qualified engine is missing, altered, or not the pinned identity (exit 3).
    Integrity,
}

impl RefusalKind {
    /// The stable tag the gate prints after a refusal's message on standard error.
    pub fn tag(self) -> &'static str {
        match self {
            RefusalKind::Usage => "NATIVE_GATE_USAGE",
            RefusalKind::Unsupported => "NATIVE_GATE_UNSUPPORTED",
            RefusalKind::Integrity => "NATIVE_GATE_INTEGRITY",
        }
    }
}

impl Refusal {
    fn closed(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            code: 3,
            kind: RefusalKind::Unsupported,
        }
    }
    fn integrity(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            code: 3,
            kind: RefusalKind::Integrity,
        }
    }
    fn usage(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            code: 2,
            kind: RefusalKind::Usage,
        }
    }
}

/// The qualified engine binaries whose pins the gate checks before it runs.
pub struct Engines {
    pub reasoner: PathBuf,
    pub shacl: PathBuf,
}

pub fn version() -> Output {
    Output {
        stdout: format!("{}\n", crate::recovery::CLI_VERSION).into_bytes(),
        stderr: Vec::new(),
        code: 0,
    }
}

pub fn pins_ok(engines: &Engines) -> Result<(), Refusal> {
    pins_ok_with_cache(engines, pin_cache_base().as_deref())
}

/// The pin cache's directory: `$XDG_CACHE_HOME`, else `$HOME/.cache`; None without either.
fn pin_cache_base() -> Option<PathBuf> {
    std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".cache")))
}

/// `pins_ok` with the pin cache under `cache` (`erden-native-gate/v1/pins` below it); a test names a scratch one.
fn pins_ok_with_cache(engines: &Engines, cache: Option<&Path>) -> Result<(), Refusal> {
    verify_pin(&engines.reasoner, REASONER_PIN, REASONER_BYTES, cache)?;
    verify_pin(&engines.shacl, SHACL_PIN, SHACL_BYTES, cache)?;
    let adapter = sha256_prefixed(ADAPTER_CONTRACT.as_bytes());
    let calculus = sha256_prefixed(CALCULUS_CONTRACT.as_bytes());
    if adapter != *"sha256:b923a50baa9b12d132a5d3088d7cc5ee54b6a3b8ade1a2126027720ace476001"
        || calculus != format!("sha256:{CALCULUS_SHA}")
    {
        return Err(Refusal::integrity(
            "the linked reasoner identity does not match the qualified pins",
        ));
    }
    Ok(())
}

fn verify_pin(path: &Path, pin: &str, bytes: u64, cache: Option<&Path>) -> Result<(), Refusal> {
    let meta = fs::metadata(path).map_err(|_| {
        Refusal::integrity(format!("qualified engine is missing at {}", path.display()))
    })?;
    if !meta.is_file() || meta.len() != bytes {
        return Err(Refusal::integrity(
            "a qualified engine binary does not match its pin",
        ));
    }
    let digest = cached_pin_digest(path, &meta, cache)
        .ok_or_else(|| Refusal::integrity("a qualified engine binary could not be read"))?;
    if digest != pin {
        return Err(Refusal::integrity(
            "a qualified engine binary does not match its pin",
        ));
    }
    Ok(())
}

/// Remembers a pin digest for this path's size and mtime. A flipped byte changes mtime, so the
/// next call hashes again and refuses. Unchanged warm calls do not read the binary.
fn cached_pin_digest(path: &Path, meta: &fs::Metadata, base: Option<&Path>) -> Option<String> {
    let modified = meta.modified().ok()?;
    let stamp = format!("{:?}-{}", modified, meta.len());
    let key = sha256_hex(format!("{}:{stamp}", path.display()).as_bytes());
    let cache = base?.join("erden-native-gate/v1/pins").join(key);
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

/// Each ontology file's sha and normalized-graph fingerprint. A file whose bytes match the
/// previous index keeps its stored fingerprint; only changed files are fingerprinted again.
fn file_marks(
    files: &[InputFile],
    names: &[&str],
    triples: &[Triple],
    previous: Option<&crate::slice::Index>,
) -> Vec<crate::slice::FileMark> {
    files
        .iter()
        .map(|file| {
            let digest = file.digest();
            if let Some(mark) = previous.and_then(|index| {
                index
                    .ontology
                    .iter()
                    .find(|mark| mark.name == file.name && mark.sha == digest)
            }) {
                return mark.clone();
            }
            let triples = names
                .iter()
                .zip(triples)
                .filter(|(name, _)| **name == file.name)
                .map(|(_, triple)| triple.clone())
                .collect::<Vec<_>>();
            crate::slice::FileMark {
                name: file.name.clone(),
                sha: digest,
                triples: crate::slice::fingerprint(&triples),
            }
        })
        .collect()
}

/// A comment or reorder: the normalized graph of every changed file still matches the index.
/// Patch the stored report's digests and do not parse the inference document.
fn try_slice_reuse(
    dir: &Path,
    prov_dir: &Path,
    project: &Project,
    index: Option<&crate::slice::Index>,
) -> Option<Output> {
    let index = index?;
    if index.reasoner_pin != REASONER_PIN || index.shacl_pin != SHACL_PIN {
        return None;
    }
    if index.question_sha != bundle_sha(&project.question_files)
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
        if mark.name != file.name || mark.sha != file.digest() {
            return None;
        }
    }
    let mut changed: Vec<(String, String)> = Vec::new();
    for (mark, file) in index.ontology.iter().zip(&project.ontology_files) {
        if mark.name != file.name {
            return None;
        }
        let sha = file.digest();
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
        let triples = parse_named(&file.name, text, &project.canonical_iri, &mut blanks).ok()?;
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
    let cached = crate::tier::stored_output(dir, prov_dir, REASONER_PIN, SHACL_PIN, None)?;
    let mut stdout = String::from_utf8(cached.stdout).ok()?;
    // The first use of an undeclared annotation property is a line and column, which an edit
    // that leaves the statements alone can still move.
    if stdout.contains("\"undeclaredAnnotationProperties\"")
        || stdout.contains("\"unreasoned\"")
        || stdout.contains("\"consistency\":\"inconsistent\"")
    {
        return None;
    }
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
        let sha = file.digest();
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
    let mut index = index.clone();
    for mark in &mut index.ontology {
        if let Some(file) = project
            .ontology_files
            .iter()
            .find(|file| file.name == mark.name)
        {
            mark.sha = file.digest();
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
/// stderr; without it nothing is printed. With `ERDEN_GATE_FAULTS` too, each phase reports its
/// minor page faults instead of microseconds. Measurement only.
pub fn ph(label: &'static str) {
    PHASES.with(|cell| {
        let mut cell = cell.borrow_mut();
        let now = std::time::Instant::now();
        let elapsed = cell.0.map_or(0, |at| now.duration_since(at).as_micros());
        cell.0 = Some(now);
        if std::env::var_os("ERDEN_GATE_FAULTS").is_some() {
            let stat = std::fs::read_to_string("/proc/self/stat").unwrap_or_default();
            let after = stat.rsplit_once(')').map_or("", |(_, rest)| rest);
            let minflt: u128 = after
                .split_whitespace()
                .nth(7)
                .and_then(|v| v.parse().ok())
                .unwrap_or(0);
            let previous = FAULT_MARK.with(|mark| mark.replace(minflt));
            cell.1.push((label, minflt - previous));
            return;
        }
        cell.1.push((label, elapsed));
    });
}

thread_local! {
    static FAULT_MARK: std::cell::Cell<u128> = const { std::cell::Cell::new(0) };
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
/// Check the project in `dir`. Afterwards the stored report is this check's or there is none:
/// a report that is not stored, or a refusal, removes the earlier one, so no later check can
/// replay a report that was not made from the files it sees.
pub fn check_in(dir: &Path, prov_dir: &Path) -> Result<Output, Refusal> {
    let checked = check_unguarded(dir, prov_dir);
    if checked.is_err() {
        crate::tier::forget_stamp(dir, prov_dir);
    }
    checked
}

fn check_unguarded(dir: &Path, prov_dir: &Path) -> Result<Output, Refusal> {
    ph("start");
    if let Some(cached) = crate::tier::tier1_meta(dir, prov_dir, REASONER_PIN, SHACL_PIN) {
        prov::write_trace(prov_dir, &cached.iri, "tier=1 signal=meta");
        return Ok(Output {
            stdout: cached.stdout,
            stderr: cached.stderr,
            code: cached.code,
        });
    }
    let project = load(dir)?;
    ph("load");
    let index = crate::slice::load_index(prov_dir, &project.canonical_iri);
    if let Some(output) = try_slice_reuse(dir, prov_dir, &project, index.as_ref()) {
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
    let report = build_report(&project, loaded.as_ref(), index.as_ref(), prov_dir)?;
    discard(loaded);
    ph("build_report_total");
    let failed = report["outcome"] == "failed";
    let has_citations = report["stages"]["citations"]["details"]["citations"]
        .as_array()
        .is_some_and(|items| !items.is_empty());
    // The report as report.ts writes it: JavaScript objects rebuilt from sorted keys.
    let stdout = format!("{}\n", crate::canonical::canonical_js(&report)).into_bytes();
    let stderr = if failed {
        crate::recovery::check_failed("check", &report).unwrap_or_default()
    } else {
        Vec::new()
    };
    let output = Output {
        stdout,
        stderr,
        code: if failed { 1 } else { 0 },
    };
    ph("canonical_out");
    // A citation's state depends on files and git, not only on the project's bytes.
    if has_citations {
        // Not stored, and no earlier report may stand in for this one.
        crate::tier::forget_stamp(dir, prov_dir);
    } else {
        remember(dir, prov_dir, &project, &output);
    }
    ph("remember");
    discard((report, project));
    ph_dump();
    Ok(output)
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
        && prov.value["questionSha"].as_str() == Some(bundle_sha(&project.question_files).as_str())
        && prov.value["manifestSha"].as_str() == Some(sha256_hex(&project.manifest).as_str())
        && prov.value["lockSha"].as_str() == Some(sha256_hex(&project.lock).as_str())
        && prov.value["canonicalIri"] == project.canonical_iri;
    if !same {
        return None;
    }
    // The stored report must be the one made from these bytes: the dependency state can be
    // newer than the stored report, which a report that is not stored leaves behind.
    let cached = crate::tier::stored_output(
        dir,
        prov_dir,
        REASONER_PIN,
        SHACL_PIN,
        Some(&content_digest(project)),
    )?;
    Some(Output {
        stdout: cached.stdout,
        stderr: cached.stderr,
        code: cached.code,
    })
}

/// A digest of every input byte a stored report depends on.
fn content_digest(project: &Project) -> String {
    sha256_hex(
        format!(
            "{}\n{}\n{}\n{}\n{}\n{}",
            project.canonical_iri,
            bundle_sha(&project.ontology_files),
            bundle_sha(&project.shapes_files),
            bundle_sha(&project.question_files),
            sha256_hex(&project.manifest),
            sha256_hex(&project.lock),
        )
        .as_bytes(),
    )
}

fn remember(dir: &Path, prov_dir: &Path, project: &Project, output: &Output) {
    let mut owned_names = vec!["erden.config.json".to_owned(), "erden.lock".to_owned()];
    for file in project
        .question_files
        .iter()
        .chain(project.ontology_files.iter())
        .chain(project.shapes_files.iter())
    {
        owned_names.push(file.name.clone());
    }
    // A local layer is every Turtle file its directory lists, so the directory is an input too:
    // adding, removing or renaming a file changes its metadata, and the stored report is not
    // replayed. (Every other input is named by the manifest; citations are never stored.)
    let mut layer_dirs: Vec<String> = project.ontology_files[..project.layer_files]
        .iter()
        .filter_map(|file| file.name.rsplit_once('/').map(|(dir, _)| dir.to_owned()))
        .collect();
    layer_dirs.dedup();
    owned_names.extend(layer_dirs);
    let names: Vec<&str> = owned_names.iter().map(String::as_str).collect();
    crate::tier::save_stamp(&crate::tier::StampWrite {
        dir,
        prov_dir,
        iri: &project.canonical_iri,
        content: &content_digest(project),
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
    /// sha256 hex of `bytes`, computed once when the file is read.
    sha: String,
}

impl InputFile {
    fn read(dir: &Path, name: String) -> Result<Self, Refusal> {
        let bytes = read_bytes(&dir.join(&name))?;
        let sha = sha256_hex(&bytes);
        Ok(Self { name, bytes, sha })
    }

    /// `sha256:<hex>` of the bytes.
    fn digest(&self) -> String {
        format!("sha256:{}", self.sha)
    }
}

struct Project {
    canonical_iri: String,
    alias: String,
    /// The manifest title, or null when it has none.
    title: Value,
    owned: Vec<String>,
    ontology_files: Vec<InputFile>,
    shapes_files: Vec<InputFile>,
    /// Competency question files in manifest order: none, one, or several.
    question_files: Vec<InputFile>,
    manifest: Vec<u8>,
    lock: Vec<u8>,
    /// The project's absolute directory, as the check resolves paths against it.
    root: String,
    /// The manifest's citation roots by name, resolved to absolute paths.
    citation_roots: BTreeMap<String, String>,
    /// How many ontology files come from local layers rather than the manifest's sources.
    layer_files: usize,
    /// `outsideProfile: report`: statements outside the profile are listed, not refused.
    outside_report: bool,
}

fn ontology_source_digest(project: &Project) -> String {
    if project.ontology_files.len() == 1 {
        return project.ontology_files[0].digest();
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
        return files[0].sha.clone();
    }
    let body = files
        .iter()
        .map(|file| format!("{} {}", file.name, file.sha.clone()))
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
        || value
            .get("outsideProfile")
            .is_some_and(|item| item != "report")
    {
        return Err(Refusal::closed(
            "this gate does not check dependencies, or an outsideProfile other than report",
        ));
    }
    let outside_report = value.get("outsideProfile").is_some();
    let root = std::env::current_dir()
        .map_err(|_| Refusal::closed("the working directory is not readable"))?
        .join(dir);
    let root = crate::citations::resolve("/", &root.to_string_lossy());
    let mut citation_roots = BTreeMap::new();
    match value.get("citationRoots") {
        None => {}
        Some(Value::Object(map)) => {
            for (name, path) in map {
                let Some(path) = path.as_str() else {
                    return Err(Refusal::closed("a citation root is not a string"));
                };
                if path.is_empty()
                    || path.contains('\\')
                    || path.contains('\u{0}')
                    || js_trim(path) != path
                    || name.is_empty()
                    || js_trim(name) != name
                {
                    return Err(Refusal::closed("this gate reads plain citation roots"));
                }
                citation_roots.insert(name.clone(), crate::citations::resolve(&root, path));
            }
        }
        Some(_) => return Err(Refusal::closed("citationRoots is not an object")),
    }
    let canonical_iri = text_field(&value, "canonicalIri")?;
    let alias = text_field(&value, "alias")?;
    let title = match value.get("title") {
        None => Value::Null,
        Some(Value::String(title)) => Value::String(title.clone()),
        Some(_) => return Err(Refusal::closed("the manifest title is not a string")),
    };
    let owned = string_array(value.get("ownedIriPrefixes").unwrap_or(&json!([])))?;
    let sources = value
        .get("sources")
        .ok_or_else(|| Refusal::closed("the manifest has no sources"))?;
    let ontology_names = many_ontology(sources)?;
    let shapes_names = many_files(sources, "shapes", ".ttl")?;
    let question_names = many_files(sources, "competencyQuestions", ".rq")?;
    let lock_text = utf8(&lock, "erden.lock")?;
    check_lock(lock_text, &canonical_iri, &alias)?;
    let mut ontology_files = local_layer_files(dir, lock_text)?;
    let layer_files = ontology_files.len();
    if layer_files > 0 && outside_report {
        return Err(Refusal::closed(
            "this gate does not check local layers in outsideProfile report mode",
        ));
    }
    ontology_files.extend(read_inputs(dir, &ontology_names)?);
    if ontology_files.is_empty() || ontology_files.len() > 256 {
        return Err(Refusal::closed(
            "this gate reads 1 to 256 ontology files, including local layers",
        ));
    }
    let shapes_files = read_inputs(dir, &shapes_names)?;
    let question_files = read_inputs(dir, &question_names)?;
    Ok(Project {
        canonical_iri,
        alias,
        title,
        owned,
        ontology_files,
        shapes_files,
        question_files,
        manifest,
        lock,
        root,
        citation_roots,
        layer_files,
        outside_report,
    })
}

fn read_inputs(dir: &Path, names: &[String]) -> Result<Vec<InputFile>, Refusal> {
    let mut files = Vec::with_capacity(names.len());
    for name in names {
        files.push(InputFile::read(dir, name.clone())?);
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

fn build_report(
    project: &Project,
    prov: Option<&Prov>,
    previous_index: Option<&crate::slice::Index>,
    prov_dir: &Path,
) -> Result<Value, Refusal> {
    let clock = std::time::Instant::now();
    // Questions are read first: one the gate cannot answer is refused before any parse or reasoning.
    let prepared = prepare_questions(project)?;
    let ontology_sha = bundle_sha(&project.ontology_files);
    let shapes_sha = bundle_sha(&project.shapes_files);
    let question_sha = bundle_sha(&project.question_files);
    let manifest_sha = sha256_hex(&project.manifest);
    let lock_sha = sha256_hex(&project.lock);
    let ontology_bytes_same =
        prov.and_then(|saved| saved.value["ontologySha"].as_str()) == Some(ontology_sha.as_str());
    let shapes_bytes_same =
        prov.and_then(|saved| saved.value["shapesSha"].as_str()) == Some(shapes_sha.as_str());
    // The check labels an ontology's blank nodes per source, apart from n3's process-wide counter
    // that numbers the shapes' blank nodes in the report: the ontology does not advance it.
    let mut ontology_blanks = 0u32;
    let loaded_ontology =
        load_ontology_files(project, prov, ontology_bytes_same, &mut ontology_blanks)?;
    let mut blanks = 0u32;
    ph("p_load_files");
    let ontology = loaded_ontology.triples;
    let ontology_files = loaded_ontology.files;
    let ontology_parsed = loaded_ontology.parsed_files;
    let loaded_unchanged = loaded_ontology.unchanged;
    let loaded_ids = loaded_ontology.stored_ids;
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
    // The constructs the engine cannot run refuse the SHACL step, as the check does; the rest of
    // the check still runs and reports.
    let unsupported = {
        let texts: Vec<(&str, &str)> = project
            .shapes_files
            .iter()
            .map(|file| Ok((file.name.as_str(), utf8(&file.bytes, &file.name)?)))
            .collect::<Result<_, Refusal>>()?;
        crate::shacl_support::report(&shapes, &texts).map_err(Refusal::closed)?
    };
    // Decided from the shapes alone, so a project refused here does not pay for reasoning first.
    if unsupported.is_none() {
        if let Some(what) = crate::shacl_support::beyond_core(&shapes) {
            return Err(Refusal::closed(format!(
                "this gate does not report shapes with {what} as the check does"
            )));
        }
    }
    if unsupported.is_none()
        && reported_shapes(&shapes)
            .iter()
            .any(|shape| target_class(&shapes, shape).is_none())
    {
        return Err(Refusal::closed("a reported shape has no class target"));
    }
    let kinds = property_kinds(ontology.iter())?;
    ph("p_kinds");
    let (undeclared, mut warnings) =
        undeclared_section(project, &ontology, &ontology_files, &kinds)?;
    let unreasoned = unreasoned_section(project, &ontology, &ontology_files)?;
    let asserted_counts = occurrences(ontology.iter());
    let changed =
        prov.map(|saved| Changed::of(saved, &ontology, &ontology_files, &loaded_unchanged));
    let edit = asserted_edit(prov, changed.as_ref(), &asserted_counts, &kinds);
    ph("p_edit");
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
    let kinds_same = edit.as_ref().is_some_and(|edit| edit.kinds_same);
    // The id of a statement about a restriction names the restriction too, which a statement
    // keeps across an edit of the restriction: with blank nodes, every id is recomputed.
    let has_blank = ontology
        .iter()
        .any(|triple| is_blank(&triple.subject) || is_blank(&triple.object));
    let stored_ids = changed
        .as_ref()
        .filter(|_| kinds_same && !has_blank)
        .map(|changed| changed.ids(&ontology, &loaded_ids));
    ph("a_stored_ids");
    let set = axiom_set(project, &ontology, &kinds, stored_ids.as_deref())?;
    ph("br_axiom_set");
    let reason_at = std::time::Instant::now();
    let ids = axiom_id_sets(prov, &set);
    let hierarchy = changed
        .as_ref()
        .filter(|_| kinds_same)
        .and_then(|changed| changed.same_hierarchy(&kinds))
        .and_then(|_| prov?.value["hierarchyFp"].as_str())
        .map_or_else(|| hierarchy_fingerprint(&set.axioms), str::to_owned);
    ph("rr_hierarchy_fp");
    let (mut answer, reasoner_mode, closure_us, classify_us) =
        resolve_reasoner(project, prov, &set, &ids, hierarchy)?;
    // The stored inferences are kept in id order, so maintenance and a full run store the same
    // list; the report sorts its own copy.
    if let Some(items) = answer["result"]["inferred"].as_array_mut() {
        items.sort_by(|left, right| {
            cmp_utf16(
                left["id"].as_str().unwrap_or_default(),
                right["id"].as_str().unwrap_or_default(),
            )
        });
    }
    ph("br_reasoner");
    if inconsistent(&answer) {
        return inconsistent_report(&Inconsistent {
            project,
            answer: &answer,
            set: &set,
            ontology: &ontology,
            files: &ontology_files,
            graph: &graph,
            prepared: &prepared,
            undeclared,
            unreasoned,
            warnings,
        });
    }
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
    let inferred_count = inferred_triples.len();
    let materialized = inferred_triples
        .iter()
        .filter(|triple| !asserted_iri_triple(&asserted_counts, triple))
        .count() as u64;
    discard((asserted_counts, changed));
    // The data graph is the asserted triples followed by the inferred ones. The asserted graph
    // stays a view of its front, so neither is copied.
    let asserted_len = ontology.len();
    let mut data = ontology;
    data.extend(inferred_triples);
    let ontology: &[Triple] = &data[..asserted_len];
    let focus = FocusIndex::new(&data);
    ph("br_data");
    let delta = shacl_delta(prov, &deleted, &added, &answer);
    let reuse = reusable_shapes(
        project,
        prov,
        &shapes,
        shapes_graph_same,
        &delta,
        &Graphs {
            ontology,
            data: &data,
            focus: &focus,
        },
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
    let shacl = if project.shapes_files.is_empty() {
        None
    } else if let Some(unsupported) = &unsupported {
        Some(Section {
            conforms: false,
            value: json!({
                "conforms": false,
                "counts": {"violation": 0, "warning": 0, "info": 0},
                "findings": [],
                "shapes": [],
                "selfTest": [],
                "sourceDigests": shape_source_digests(project),
                "unsupported": unsupported,
            }),
        })
    } else {
        Some(validate_shacl(project, &shapes, &data, &focus, &reuse)?)
    };
    let shacl_us = shacl_at.elapsed().as_micros();
    ph("br_shacl");
    let questions = competency(project, &prepared, &data, asserted_len);
    ph("br_competency");
    let (mut borrowed, mut domain) = core(&data, &project.owned);
    if project.outside_report {
        // A project in report mode asks no statement to declare its borrowed terms, and no
        // property to have a domain and a range: the check covers refuse-mode sources only.
        borrowed.value["used"] = json!([]);
        borrowed.value["missing"] = json!([]);
        borrowed.value["conforms"] = json!(true);
        borrowed.conforms = true;
        domain.value = json!({"conforms": true, "findings": [], "properties": []});
        domain.conforms = true;
    }
    ph("br_core");
    let source_path = "https://erden.sh/o/erden/evidence#sourcePath";
    if project.layer_files > 0
        && ontology
            .iter()
            .any(|triple| triple.predicate == source_path)
    {
        return Err(Refusal::closed(
            "this gate does not check citations in a project with local layers",
        ));
    }
    let citations = crate::citations::validate(ontology, &data, &project.citation_roots);
    warnings.extend(citations.warnings.iter().cloned());
    let unsatisfiable = unsatisfiable_values(&answer, "root:ontology:0000", project);
    for item in &unsatisfiable {
        warnings.push(json!({
            "stage": "reasoning",
            "code": "unsatisfiable-class",
            "message": format!("{} is unsatisfiable", item["classIri"].as_str().unwrap_or("")),
        }));
    }
    // The report's warnings are ordered by stage, code and message.
    warnings.sort_by(|left, right| {
        let key = |item: &Value| {
            format!(
                "{}\u{0}{}\u{0}{}",
                item["stage"].as_str().unwrap_or(""),
                item["code"].as_str().unwrap_or(""),
                item["message"].as_str().unwrap_or("")
            )
        };
        cmp_utf16(&key(left), &key(right))
    });
    let source_id = "root:ontology:0000";
    let inferred_values = inferred_values(&answer, source_id, project)?;
    ph("br_inferred_values");
    let input_axiom_count = set.axioms.len() as u64;
    let shacl_failed = shacl.as_ref().is_some_and(|section| !section.conforms);
    let questions_failed = questions.as_ref().is_some_and(|section| !section.conforms);
    let core_failed = !borrowed.conforms || !domain.conforms;
    let passed = !shacl_failed && !questions_failed && !core_failed && citations.conforms;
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
        return Err(Refusal::integrity(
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
            "title": project.title.clone(),
        },
        "sources": {
            "selectors": selectors(project),
            "files": files(project, &graph),
            "citationRoots": citation_roots(project),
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
            "inferred": Value::Null,
            "unsatisfiableClasses": unsatisfiable,
            "lemmas": lemma_values(&answer),
            "completeness": COMPLETENESS,
            "inferredStatementCount": inferred_count,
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
                "competencyQuestionFiles": project.question_files.len(),
            },
            "reasoning": {"status": "passed", "failureCodes": []},
            "core": {
                "status": if core_failed { "failed" } else { "passed" },
                "failureCodes": core_codes(&borrowed, &domain),
                "borrowedTerms": borrowed.value,
                "propertyDomainRange": domain.value,
            },
            "shacl": {
                "status": stage_status(shacl.is_some(), shacl_failed),
                "failureCodes": if !shacl_failed {
                    json!([])
                } else if unsupported.is_some() {
                    json!(["shacl-unsupported-construct"])
                } else {
                    json!(["shacl-conformance"])
                },
                "details": shacl.as_ref().map_or(Value::Null, |section| section.value.clone()),
            },
            "competencyQuestions": {
                "status": stage_status(questions.is_some(), questions_failed),
                "failureCodes": if questions_failed { json!(["competency-question-conformance"]) } else { json!([]) },
                "details": questions.map_or(Value::Null, |section| section.value),
            },
            "citations": {
                "status": if citations.conforms { "passed" } else { "failed" },
                "failureCodes": if citations.conforms { json!([]) } else { json!(["citation-conformance"]) },
                "details": citations.details,
            },
        },
        "warnings": warnings,
        "outcome": if passed { "passed" } else { "failed" },
    });
    let mut report = report;
    if let Some(section) = unreasoned {
        report["unreasoned"] = section;
    }
    if project.outside_report {
        report["manifest"]["outsideProfile"] = json!("report");
    }
    // The check lists lemmas only when there are some.
    if report["reasoning"]["lemmas"]
        .as_array()
        .is_some_and(Vec::is_empty)
    {
        if let Some(reasoning) = report["reasoning"].as_object_mut() {
            reasoning.remove("lemmas");
        }
    }
    if let Some(items) = undeclared {
        report["undeclaredAnnotationProperties"] = items;
    }
    // Moved in rather than serialized from a reference by `json!` (a copy of every item).
    report["reasoning"]["inferred"] = inferred_values;
    let _ = owner;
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
    let shape_state = shacl
        .as_ref()
        .map(|section| shape_records(section, &shapes, &focus))
        .unwrap_or_default();
    ph("br_records");
    let unchanged = if edit.as_ref().is_some_and(|edit| edit.kinds_same) {
        loaded_unchanged
    } else {
        HashSet::new()
    };
    crate::slice::save_asserted(
        prov_dir,
        &project.canonical_iri,
        &ontology_files,
        ontology,
        &set.ids_in_order,
        prov.map(|saved| &saved.asserted),
        &unchanged,
    );
    ph("s_nt_save");
    crate::slice::save_request_digested(
        prov_dir,
        &project.canonical_iri,
        &set.digest_document,
        set.input_digest.trim_start_matches("sha256:"),
    );
    ph("s_request_save");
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
            inferences: u64::try_from(inferred_count).unwrap_or(0),
            ontology: file_marks(
                &project.ontology_files,
                &ontology_files,
                ontology,
                previous_index,
            ),
            shapes: project
                .shapes_files
                .iter()
                .map(|file| crate::slice::FileMark {
                    name: file.name.clone(),
                    sha: file.digest(),
                    triples: String::new(),
                })
                .collect(),
        },
    );
    let mut file_shas = serde_json::Map::new();
    for file in &project.ontology_files {
        file_shas.insert(file.name.clone(), json!(file.sha.clone()));
    }
    // `json!` serializes each value from a reference, which deep-copies the inference document
    // and the shape records. Move them in after the small fields instead.
    let hierarchy_fp = answer["hierarchyFp"].clone();
    let closure_authoritative = answer["closureAuthoritative"].clone();
    let mut state = json!({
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
    });
    if let Some(object) = state.as_object_mut() {
        object.insert("hierarchyFp".into(), hierarchy_fp);
        object.insert("closureAuthoritative".into(), closure_authoritative);
        object.insert("answer".into(), answer);
        object.insert("shapes".into(), Value::Array(shape_state));
    }
    prov::save(prov_dir, &project.canonical_iri, &state);
    ph("br_prov_save");
    discard((
        state,
        edit,
        kinds,
        set,
        data,
        shapes,
        ontology_files,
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

fn stage_status(ran: bool, failed: bool) -> &'static str {
    if !ran {
        "skipped"
    } else if failed {
        "failed"
    } else {
        "passed"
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
                    "contentDigest": file.digest(),
                })
            })
            .collect(),
    )
}

fn selectors(project: &Project) -> Value {
    let mut items = Vec::new();
    for (index, file) in project.question_files.iter().enumerate() {
        items.push(json!({"id": format!("root:competency-questions-selector:{index:04}"), "stage": "competency-questions", "kind": "file", "selector": file.name}));
    }
    for (index, file) in project.ontology_files.iter().enumerate() {
        items.push(json!({"id": format!("root:ontology-selector:{index:04}"), "stage": "ontology", "kind": "file", "selector": file.name}));
    }
    for (index, file) in project.shapes_files.iter().enumerate() {
        items.push(json!({"id": format!("root:shapes-selector:{index:04}"), "stage": "shapes", "kind": "file", "selector": file.name}));
    }
    Value::Array(items)
}

/// The report's `sources.citationRoots`: each root by name, with its path relative to the project,
/// or a placeholder when it is the project itself or lies outside it.
fn citation_roots(project: &Project) -> Value {
    let mut names: Vec<&String> = project.citation_roots.keys().collect();
    names.sort_by(|left, right| cmp_utf16(left, right));
    Value::Array(
        names
            .into_iter()
            .enumerate()
            .map(|(index, name)| {
                json!({
                    "name": name,
                    "selector": crate::citations::portable_relative(
                        &project.root,
                        &project.citation_roots[name],
                        &format!("external/citation-root/{index:04}"),
                    ),
                })
            })
            .collect(),
    )
}

fn files(project: &Project, graph: &str) -> Value {
    let mut items = Vec::new();
    for (index, file) in project.question_files.iter().enumerate() {
        items.push(json!({
            "stage": "competency-questions",
            "id": format!("root:competency-questions:{index:04}"),
            "file": file.name,
            "contentDigest": file.digest(),
        }));
    }
    for (index, file) in project.ontology_files.iter().enumerate() {
        let (media, parser) = ontology_format(&file.name);
        items.push(json!({
            "stage": "ontology",
            "id": format!("root:ontology:{index:04}"),
            "file": file.name,
            "contentDigest": file.digest(),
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
            "contentDigest": file.digest(),
        }));
    }
    // The legacy report sorts its files by stage, then path, then id.
    let key = |item: &Value| {
        format!(
            "{}\u{0}{}\u{0}{}",
            item["stage"].as_str().unwrap_or_default(),
            item["file"].as_str().unwrap_or_default(),
            item["id"].as_str().unwrap_or_default(),
        )
    };
    items.sort_by(|left, right| cmp_utf16(&key(left), &key(right)));
    Value::Array(items)
}

struct AxiomSet {
    /// Typed axioms in id order.
    axioms: Vec<crate::axiom::Ax>,
    source_digest: String,
    sources_text: String,
    input_digest: String,
    request_id: String,
    /// `{"axioms":[…],"sources":[…]}` and a newline: the document `inputDigest` hashes.
    digest_document: String,
    /// Where the axiom array sits in `digest_document`.
    axioms_range: std::ops::Range<usize>,
    /// Axiom ids in the order of the asserted triples.
    ids_in_order: Vec<String>,
}

const ONTOLOGY_SOURCE_ID: &str = "root:ontology:0000";

/// The reasoner-protocol object of one axiom: the semantic axiom, its id, and its provenance.
fn axiom_value(ax: &crate::axiom::Ax, source_digest: &str) -> Value {
    let mut value = ax.axiom.to_value();
    if let Some(object) = value.as_object_mut() {
        object.insert("id".into(), json!(ax.id));
        object.insert(
            "provenance".into(),
            json!({
                "status": "available",
                "sourceId": ONTOLOGY_SOURCE_ID,
                "sourceDigest": source_digest,
                "locator": format!("erden-source:{ONTOLOGY_SOURCE_ID}#{}", ax.id),
            }),
        );
    }
    value
}

fn axiom_values(set: &AxiomSet) -> Value {
    Value::Array(
        set.axioms
            .iter()
            .map(|ax| axiom_value(ax, &set.source_digest))
            .collect(),
    )
}

fn axiom_set(
    project: &Project,
    triples: &[Triple],
    kinds: &HashMap<String, String>,
    stored_ids: Option<&[Option<&str>]>,
) -> Result<AxiomSet, Refusal> {
    let source_id = ONTOLOGY_SOURCE_ID;
    let source_digest = ontology_source_digest(project);
    let mut axioms = Vec::with_capacity(triples.len());
    let mut ids_in_order = Vec::with_capacity(triples.len());
    let restrictions = if triples
        .iter()
        .any(|triple| is_blank(&triple.subject) || is_blank(&triple.object))
    {
        crate::axiom::restrictions(triples, kinds).map_err(Refusal::closed)?
    } else {
        HashMap::new()
    };
    for (position, triple) in triples.iter().enumerate() {
        if project.outside_report && crate::axiom::reported(triple).is_some() {
            // Listed in the unreasoned section and kept out of the request.
            ids_in_order.push(String::new());
            continue;
        }
        let restricted = match (&triple.subject, &triple.object) {
            // A restriction's own statements are read with the axiom that uses it.
            (Object::Blank(_), _) => {
                ids_in_order.push(String::new());
                continue;
            }
            (_, Object::Blank(label)) => Some(
                crate::axiom::Axiom::restricted(triple, &restrictions[label])
                    .map_err(Refusal::closed)?,
            ),
            _ => None,
        };
        let Some(axiom) = (match restricted {
            Some(axiom) => Some(axiom),
            None => crate::axiom::Axiom::of(triple, kinds).map_err(Refusal::closed)?,
        }) else {
            // Accepted outside the request: no axiom, and an empty id where the slice stores one.
            ids_in_order.push(String::new());
            continue;
        };
        let id =
            if let Some(stored) = stored_ids.and_then(|ids| ids.get(position).copied().flatten()) {
                (*stored).to_owned()
            } else {
                // The id names the semantic axiom and its source, not the bytes of the file. A comment
                // or an unrelated edit leaves this id in place. `sourceDigest` stays on the provenance
                // object, so the request digest still changes when the file bytes change.
                let digest = canonical_sha256(&json!({
                    "semantic": axiom.to_value(),
                    "sourceId": source_id,
                }));
                format!("axiom:{}", digest.trim_start_matches("sha256:"))
            };
        ids_in_order.push(id.clone());
        axioms.push(crate::axiom::Ax { id, axiom });
    }
    ph("as_build");
    // Byte order is UTF-16 order on ASCII, so check that once instead of on every comparison.
    if axioms.iter().all(|ax| ax.id.is_ascii()) {
        axioms.sort_by(|left, right| left.id.cmp(&right.id));
    } else {
        axioms.sort_by(|left, right| cmp_utf16(&left.id, &right.id));
    }
    let sources = json!([{
        "id": source_id,
        "kind": "root",
        "ontologyIri": project.canonical_iri,
        "contentDigest": source_digest,
    }]);
    ph("as_sort");
    let sources_text = canonical(&sources);
    // Rendered straight from the typed axioms, byte for byte `canonical` of the axiom values.
    let mut digest_document = String::with_capacity(640 * axioms.len() + sources_text.len() + 32);
    digest_document.push_str("{\"axioms\":");
    let axioms_start = digest_document.len();
    digest_document.push('[');
    for (index, ax) in axioms.iter().enumerate() {
        if index > 0 {
            digest_document.push(',');
        }
        ax.axiom
            .write_json(&mut digest_document, &ax.id, source_id, &source_digest);
    }
    digest_document.push(']');
    let axioms_range = axioms_start..digest_document.len();
    digest_document.push_str(",\"sources\":");
    digest_document.push_str(&sources_text);
    digest_document.push_str("}\n");
    ph("as_text");
    let input_digest = sha256_prefixed(digest_document.as_bytes());
    let request_id = format!("request:{}", input_digest.trim_start_matches("sha256:"));
    ph("as_sha");
    Ok(AxiomSet {
        axioms,
        source_digest,
        sources_text,
        input_digest,
        request_id,
        digest_document,
        axioms_range,
        ids_in_order,
    })
}

fn request_wire(set: &AxiomSet, executable: &str) -> String {
    let axioms_text = &set.digest_document[set.axioms_range.clone()];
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

/// Whether the local closure may stand in for the reasoner after a change of axioms.
///
/// The closure maintains entailments; it does not decide consistency or the reasoner's refusal
/// diagnostics. It stands in only for a fragment where neither can arise, and every other change
/// goes to the reasoner. The whole set must mention no `owl:Nothing` and no bottom property, hold
/// no axiom twice, and stay within the input limit. Every added axiom must avoid reserved
/// (`owl:`, `rdf:`, `rdfs:`, `xsd:`) terms. An added literal must be an `xsd:string` or a
/// language-tagged string of XML characters whose property has only ranges that accept it, an
/// added range must be an object property's, and an added declaration must not declare a
/// datatype or an ontology. Without a bottom concept or role, negation, or a
/// datatype clash, such an ontology has a model, so the reasoner decides it consistent; and none
/// of these axioms draws a reasoner diagnostic (reserved term, bottom property, cyclic
/// expression, named graph, missing provenance). The stored state was decided by the reasoner,
/// and removing an axiom from this fragment adds neither inconsistency nor a diagnostic.
/// The reasoner refuses when a partial count of its inferences passes `maxInferences`. Its
/// partial counts add up at most twice its final inferred statements, which the closure
/// reproduces, so a closure within half the limit is one the reasoner would not refuse.
fn within_inference_budget(inferred: usize) -> bool {
    inferred as u64 <= MAX_INFERENCES / 2
}

fn closure_may_stand_in(set: &AxiomSet, added: &HashSet<String>) -> bool {
    use crate::axiom::Axiom;
    const NOTHING: &str = "http://www.w3.org/2002/07/owl#Nothing";
    const BOTTOM_OBJECT: &str = "http://www.w3.org/2002/07/owl#bottomObjectProperty";
    const BOTTOM_DATA: &str = "http://www.w3.org/2002/07/owl#bottomDataProperty";
    const LITERAL: &str = "http://www.w3.org/2000/01/rdf-schema#Literal";
    const LANG_STRING: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#langString";
    const STRING: &str = "http://www.w3.org/2001/XMLSchema#string";
    if set.axioms.len() as u64 > MAX_AXIOMS
        || set.axioms.windows(2).any(|pair| pair[0].id == pair[1].id)
    {
        return false;
    }
    let bottom = |iri: &str| iri == NOTHING || iri == BOTTOM_OBJECT || iri == BOTTOM_DATA;
    if set
        .axioms
        .iter()
        .any(|ax| ax.axiom.iris().into_iter().any(bottom))
    {
        return false;
    }
    let reserved = |iri: &str| [OWL, RDF, RDFS, XSD].iter().any(|ns| iri.starts_with(ns));
    let xml_text = |text: &str| {
        text.chars().all(|ch| {
            matches!(ch, '\t' | '\n' | '\r' | '\u{20}'..='\u{D7FF}' | '\u{E000}'..='\u{FFFD}')
                || ch >= '\u{10000}'
        })
    };
    set.axioms
        .iter()
        .filter(|ax| added.contains(&ax.id))
        .all(|ax| match &ax.axiom {
            Axiom::PropertyRange { kind, .. } if kind != "ObjectProperty" => false,
            Axiom::Declaration { entity, .. }
                if !matches!(
                    *entity,
                    "Class"
                        | "NamedIndividual"
                        | "ObjectProperty"
                        | "DataProperty"
                        | "AnnotationProperty"
                ) =>
            {
                false
            }
            Axiom::DataPropertyAssertion {
                property,
                subject,
                lexical,
                datatype,
                language,
            } => {
                let accepts = |range: &str| {
                    range == LITERAL
                        || (language.is_none() && range == STRING)
                        || (language.is_some() && range == LANG_STRING)
                };
                let typed = if language.is_some() {
                    datatype == LANG_STRING
                } else {
                    datatype == STRING
                };
                !reserved(property)
                    && !reserved(subject)
                    && typed
                    && xml_text(lexical)
                    && set.axioms.iter().all(|other| match &other.axiom {
                        Axiom::PropertyRange {
                            property: ranged,
                            range,
                            ..
                        } => ranged != property || accepts(range),
                        _ => true,
                    })
            }
            other => !other.iris().into_iter().any(reserved),
        })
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
    hierarchy: String,
) -> Result<(Value, &'static str, u128, u128), Refusal> {
    let same_project =
        prov.is_some_and(|saved| saved.value["canonicalIri"] == project.canonical_iri);
    let hierarchy_same = same_project
        && prov
            .is_some_and(|saved| saved.value["hierarchyFp"].as_str() == Some(hierarchy.as_str()));
    let authoritative =
        same_project && prov.is_some_and(|saved| saved.value["closureAuthoritative"] == true);
    // Checked first on every path: an id set does not count an axiom held twice.
    let stand_in = closure_may_stand_in(set, &ids.added);
    // Tier 2: the normalized axiom graph is unchanged. Do not saturate.
    if hierarchy_same && authoritative && stand_in && ids.same() {
        if let Some(statements) = prov.and_then(stored_statements) {
            return Ok((
                maintained_answer(set, &hierarchy, statements),
                "reuse",
                0,
                0,
            ));
        }
    }
    let closure_at = std::time::Instant::now();
    // The local saturation is the closure a full run keeps when the reasoner agrees with it, so
    // where the closure may stand in for the reasoner its result is the full run's result. It is
    // computed in full, not repaired from the stored closure: the proof a saturation keeps for a
    // statement depends on the order it reached it, which a local repair does not reproduce.
    let local = crate::closure::saturate(&set.axioms);
    ph("rr_saturate");
    let closure_us = closure_at.elapsed().as_micros();
    let local_fits = local
        .as_ref()
        .is_some_and(|statements| within_inference_budget(statements.len()));
    if authoritative && stand_in && local_fits {
        let mode = if ids.same() { "reuse" } else { "closure" };
        return Ok((
            maintained_answer(set, &hierarchy, local.unwrap_or_default()),
            mode,
            closure_us,
            0,
        ));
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
    if inconsistent(&answer) {
        let mut checked = answer.clone();
        checked["result"]["consistency"] = json!("consistent");
        let empty = |key: &str| {
            answer["result"][key]
                .as_array()
                .is_none_or(|items| items.is_empty())
        };
        if !answer_usable(&checked, set) {
            return Err(Refusal::integrity(
                "the in-process reasoner is not the qualified calculus",
            ));
        }
        // Diagnostics cite axioms by their ids, which are content ids already; an inference or a
        // lemma would need the check's renaming first.
        if !empty("inferred") || !empty("lemmas") {
            return Err(Refusal::closed(
                "this gate does not report an inconsistency proved through inferences",
            ));
        }
        return Ok(answer);
    }
    if answer["result"]["outcome"] != "decided" || answer["result"]["consistency"] != "consistent" {
        return Err(Refusal::closed(format!(
            "the reasoner did not decide a consistent ontology ({})",
            answer["result"]["outcome"].as_str().unwrap_or("missing")
        )));
    }
    if !answer_usable(&answer, set) {
        return Err(Refusal::integrity(
            "the in-process reasoner is not the qualified calculus",
        ));
    }
    let mut answer = answer;
    crate::closure::stable_ids(&mut answer).map_err(Refusal::closed)?;
    Ok(answer)
}

/// The reasoner decided that the ontology contradicts itself.
fn inconsistent(answer: &Value) -> bool {
    answer["result"]["outcome"] == "decided" && answer["result"]["consistency"] == "inconsistent"
}

fn maintained_answer(set: &AxiomSet, hierarchy: &str, statements: Vec<Value>) -> Value {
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
        "hierarchyFp": hierarchy,
    })
}

fn hierarchy_fingerprint(axioms: &[crate::axiom::Ax]) -> String {
    let mut ids: Vec<&str> = axioms
        .iter()
        .filter(|ax| matches!(ax.axiom.kind(), "Declaration" | "SubClassOf"))
        .map(|ax| ax.id.as_str())
        .collect();
    ids.sort_by(|left, right| cmp_utf16(left, right));
    sha256_hex(ids.join("\n").as_bytes())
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
    /// The property kinds did not move, so a stored axiom id still names the same axiom.
    kinds_same: bool,
}

/// How often each triple occurs in a graph.
fn occurrences<'a>(triples: impl Iterator<Item = &'a Triple>) -> HashMap<&'a Triple, u32> {
    let mut counts: HashMap<&Triple, u32> = HashMap::new();
    for triple in triples {
        *counts.entry(triple).or_default() += 1;
    }
    counts
}

/// The stored and current triples of the files whose bytes changed (stored triples of a
/// removed file count as changed). A file with the same bytes reuses its stored triples as is,
/// so the two graphs differ only here, and unchanged files hold the same triples on both sides.
struct Changed<'a> {
    old: Vec<&'a crate::slice::StoredTriple>,
    new: Vec<&'a Triple>,
}

impl<'a> Changed<'a> {
    fn of(
        prov: &'a Prov,
        ontology: &'a [Triple],
        files: &[&str],
        unchanged: &HashSet<String>,
    ) -> Self {
        Self {
            old: prov
                .asserted
                .items
                .iter()
                .filter(|item| !unchanged.contains(&item.file))
                .collect(),
            new: ontology
                .iter()
                .zip(files)
                .filter(|(_, file)| !unchanged.contains(**file))
                .map(|(triple, _)| triple)
                .collect(),
        }
    }

    /// The stored id of each current triple, aligned with `ontology`: by position for an
    /// unchanged file, else from the changed files' stored triples. A triple with no stored id
    /// gets `None` and its id is computed, which gives the same id: an axiom id is a function of
    /// the triple and the property kinds, and these are unchanged when this is used.
    fn ids(&self, ontology: &[Triple], positional: &[Option<&'a str>]) -> Vec<Option<&'a str>> {
        let changed: HashMap<&Triple, &str> = self
            .old
            .iter()
            .filter(|item| !item.id.is_empty())
            .map(|item| (&item.triple, item.id.as_str()))
            .collect();
        ontology
            .iter()
            .zip(positional)
            .map(|(triple, id)| id.or_else(|| changed.get(triple).copied()))
            .collect()
    }

    /// The changed files hold the same declaration and subclass axioms, with multiplicity,
    /// before and after, so the hierarchy fingerprint is unchanged. Call only when the property
    /// kinds are unchanged.
    fn same_hierarchy(&self, kinds: &HashMap<String, String>) -> Option<()> {
        let mut balance: HashMap<&Triple, i64> = HashMap::new();
        let hierarchy = |triple: &Triple| {
            crate::axiom::Axiom::of(triple, kinds).map(|axiom| {
                axiom.is_some_and(|axiom| matches!(axiom.kind(), "Declaration" | "SubClassOf"))
            })
        };
        for item in &self.old {
            if hierarchy(&item.triple).ok()? {
                *balance.entry(&item.triple).or_default() -= 1;
            }
        }
        for triple in &self.new {
            if hierarchy(triple).ok()? {
                *balance.entry(triple).or_default() += 1;
            }
        }
        balance.values().all(|count| *count == 0).then_some(())
    }
}

/// The asserted delta, with set semantics over the whole graph, computed from the changed files
/// alone. A stored triple of a changed file is deleted when the current graph lacks it. A
/// current triple of a changed file is added when no stored triple of a changed file matches it
/// and no unchanged file holds it; an unchanged file holds it exactly when it occurs more often
/// in the whole current graph than in the changed files.
fn asserted_edit(
    prov: Option<&Prov>,
    changed: Option<&Changed<'_>>,
    current: &HashMap<&Triple, u32>,
    kinds: &HashMap<String, String>,
) -> Option<Edit> {
    let items = &prov?.asserted.items;
    let changed = changed?;
    let old: HashSet<&Triple> = changed.old.iter().map(|item| &item.triple).collect();
    let in_changed = occurrences(changed.new.iter().copied());
    let deleted: Vec<Triple> = changed
        .old
        .iter()
        .map(|item| &item.triple)
        .filter(|triple| !current.contains_key(triple))
        .cloned()
        .collect();
    let added: Vec<Triple> = changed
        .new
        .iter()
        .copied()
        .filter(|triple| {
            !old.contains(triple)
                && current.get(triple).copied().unwrap_or(0)
                    <= in_changed.get(triple).copied().unwrap_or(0)
        })
        .cloned()
        .collect();
    // The kinds come only from property-kind type triples. A delta without one leaves them as
    // they were.
    let kind_triple = |triple: &Triple| {
        triple.predicate == RDF_TYPE
            && matches!(&triple.object, Object::Iri(object) if property_kind_iri(object).is_some())
    };
    let kinds_same = if deleted.iter().chain(&added).any(kind_triple) {
        &property_kinds(items.iter().map(|item| &item.triple)).ok()? == kinds
    } else {
        true
    };
    Some(Edit {
        deleted,
        added,
        kinds_same,
    })
}

/// The previous request document, with the source digest replaced and the changed axiom
/// objects removed and inserted in id order. `None` if the text is not the shape we wrote.
/// Inferences reached by walking premise ids from the deleted axioms, over the stored inferred
/// statements. The rest are kept. `rereduce` stays zero: an added axiom does not dirty every
/// other inference.
fn walked_cone(prov: Option<&Prov>, deleted: &HashSet<String>) -> (u32, u32, u32, u32) {
    let Some(items) = prov.and_then(|saved| saved.value["answer"]["result"]["inferred"].as_array())
    else {
        return (0, 0, 0, 0);
    };
    let mut dependents: HashMap<String, Vec<usize>> = HashMap::new();
    let mut unknown = 0u32;
    for (index, item) in items.iter().enumerate() {
        let Some(premises) = item["provenance"]["premiseIds"].as_array() else {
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
    let new: HashSet<&str> = set
        .ids_in_order
        .iter()
        .map(String::as_str)
        .filter(|id| !id.is_empty())
        .collect();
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
    prov.value["answer"]["result"]["inferred"]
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
    graphs: &Graphs<'_>,
) -> HashMap<String, SavedShape> {
    let Graphs {
        ontology,
        data,
        focus,
    } = *graphs;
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
    let cone = delta_cone(delta, ontology);
    let mut reusable = HashMap::new();
    for shape in reported_shapes(shapes) {
        let Some(saved) = saved_shapes.iter().find(|item| item["shape"] == shape) else {
            continue;
        };
        if !saved["paths"].is_array() || !saved["focus"].is_array() || !saved["findings"].is_array()
        {
            continue;
        }
        if !reuse_modeled(shapes, &shape) {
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
        for iri in focus.nodes(&class).iter() {
            focuses.insert(iri.clone());
        }
        let findings = saved["findings"].as_array().cloned().unwrap_or_default();
        let fired = saved["fired"].as_bool().unwrap_or(false);
        let reason = saved["reason"].clone();
        match affected_focuses(&paths, &focuses, delta, &class, cone.as_ref(), data) {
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
            ShapeDelta::Every(recheck) => {
                let explained = findings.iter().all(|finding| {
                    finding["focus"]
                        .as_str()
                        .is_some_and(|focus| recheck.contains(focus))
                });
                if explained {
                    reusable.insert(
                        shape,
                        SavedShape {
                            findings: Vec::new(),
                            fired,
                            reason,
                            recheck,
                        },
                    );
                }
            }
            ShapeDelta::All => {}
        }
    }
    reusable
}

/// Whether `affected_focuses` models everything `shape` reads, so a stored result for it may be
/// reused. It models one `sh:targetClass` (instances over the materialized types and the subclass
/// cone) and property shapes over one predicate path whose constraints read only the focus
/// node's values on that path, and the types of those values for `sh:class`. Every triple about
/// the shape and its property nodes must use that vocabulary, so a shape with another target,
/// a SPARQL constraint, a reference to another shape, a list, or a comparison of two paths is
/// validated in full. The shape is the only owner of each of its property nodes.
fn reuse_modeled(shapes: &[Triple], shape: &str) -> bool {
    const SH: &str = "http://www.w3.org/ns/shacl#";
    const RDFS: &str = "http://www.w3.org/2000/01/rdf-schema#";
    const NOTES: [&str; 6] = [
        "name",
        "description",
        "message",
        "severity",
        "order",
        "group",
    ];
    const VALUES: [&str; 15] = [
        "path",
        "minCount",
        "maxCount",
        "datatype",
        "class",
        "nodeKind",
        "pattern",
        "flags",
        "minLength",
        "maxLength",
        "minInclusive",
        "maxInclusive",
        "minExclusive",
        "maxExclusive",
        "hasValue",
    ];
    let named = |predicate: &str, local: &[&str]| {
        predicate
            .strip_prefix(SH)
            .is_some_and(|name| local.contains(&name))
            || predicate == format!("{RDFS}label")
            || predicate == format!("{RDFS}comment")
    };
    let mut nodes: HashSet<&str> = HashSet::new();
    let mut targets = 0;
    for triple in shapes {
        if term_iri(&triple.subject) != Some(shape) {
            continue;
        }
        let predicate = triple.predicate.as_str();
        match (predicate, &triple.object) {
            (RDF_TYPE, object) if term_iri(object) == Some(SH_NODE_SHAPE) => {}
            (SH_TARGET_CLASS, Object::Iri(_)) => targets += 1,
            (SH_PROPERTY, Object::Blank(node)) => {
                nodes.insert(node);
            }
            (_, Object::Blank(_)) => return false,
            _ if named(predicate, &NOTES) || predicate == format!("{SH}deactivated") => {}
            _ => return false,
        }
    }
    if targets != 1 {
        return false;
    }
    let mut paths: HashMap<&str, usize> = HashMap::new();
    for triple in shapes {
        if triple.predicate == SH_PROPERTY
            && let Object::Blank(node) = &triple.object
            && nodes.contains(node.as_str())
            && term_iri(&triple.subject) != Some(shape)
        {
            return false;
        }
        let Object::Blank(node) = &triple.subject else {
            continue;
        };
        if !nodes.contains(node.as_str()) {
            continue;
        }
        let predicate = triple.predicate.as_str();
        if matches!(triple.object, Object::Blank(_))
            || !(named(predicate, &VALUES)
                || named(predicate, &NOTES)
                || predicate == "http://www.w3.org/ns/shacl#uniqueLang")
        {
            return false;
        }
        if predicate == SH_PATH {
            *paths.entry(node).or_default() += 1;
        }
    }
    nodes.iter().all(|node| paths.get(node) == Some(&1))
}

enum ShapeDelta {
    None,
    Focuses(HashSet<String>),
    /// Every focus the shape had or has. A stored finding outside this set is unexplained.
    Every(HashSet<String>),
    All,
}

fn affected_focuses(
    paths: &[String],
    focuses: &HashSet<String>,
    delta: &[Value],
    target: &str,
    cone: Option<&HashSet<String>>,
    data: &[Triple],
) -> ShapeDelta {
    let subclass = RDFS_SUBCLASS_OF;
    let mut hit = HashSet::new();
    let mut retyped = Vec::new();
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
    if cone.is_some_and(|cone| cone.contains(target)) {
        // The target's membership may have changed, so no stored finding of this shape stands.
        // Every stored and live focus is validated again, over its own statements instead of
        // the whole data graph. `FocusIndex` and `focus_data` see IRI subjects only, so a
        // graph with any other subject is validated in full.
        if data
            .iter()
            .any(|triple| term_iri(&triple.subject).is_none())
        {
            return ShapeDelta::All;
        }
        hit.extend(focuses.iter().cloned());
        return ShapeDelta::Every(hit);
    }
    if hit.is_empty() {
        ShapeDelta::None
    } else {
        ShapeDelta::Focuses(hit)
    }
}

/// The subclass cone of the subclass axioms in `delta`, or `None` when it holds none. It does not
/// depend on the shape, so it is built once per check.
fn delta_cone(delta: &[Value], ontology: &[Triple]) -> Option<HashSet<String>> {
    let mut children = HashSet::new();
    let mut parents = HashSet::new();
    let mut structural = false;
    for triple in delta {
        if triple["p"].as_str() != Some(RDFS_SUBCLASS_OF) {
            continue;
        }
        structural = true;
        if let Some(subject) = triple["s"]["I"].as_str() {
            children.insert(subject.to_owned());
        }
        if let Some(object) = triple["o"]["I"].as_str() {
            parents.insert(object.to_owned());
        }
    }
    structural.then(|| subclass_cone(&children, &parents, ontology))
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
    let path = SH_PATH;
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
    let class = SH_CLASS;
    let path = SH_PATH;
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

struct LoadedOntology<'a> {
    triples: Vec<Triple>,
    /// The source file of each triple, aligned with `triples`.
    files: Vec<&'a str>,
    parsed_files: usize,
    /// Files whose bytes match the stored sha; their stored triples were reused as is.
    unchanged: HashSet<String>,
    /// The stored axiom id of each triple of an unchanged file, aligned with `triples`; `None`
    /// for a parsed triple. Valid only while the property kinds are unchanged.
    stored_ids: Vec<Option<&'a str>>,
}

fn load_ontology_files<'a>(
    project: &'a Project,
    prov: Option<&'a Prov>,
    bytes_same: bool,
    blanks: &mut u32,
) -> Result<LoadedOntology<'a>, Refusal> {
    let stored = prov.map(|saved| &saved.asserted);
    let mut by_file: HashMap<&str, Vec<&crate::slice::StoredTriple>> = HashMap::new();
    if let Some(asserted) = stored {
        for item in &asserted.items {
            by_file.entry(item.file.as_str()).or_default().push(item);
        }
    }
    let shas = prov.and_then(|saved| saved.value.get("fileShas").and_then(Value::as_object));
    let mut triples = Vec::new();
    let mut files = Vec::new();
    let mut stored_ids = Vec::new();
    let mut parsed_files = 0;
    let mut unchanged = HashSet::new();
    for file in &project.ontology_files {
        let same_bytes = bytes_same
            || shas
                .and_then(|map| map.get(&file.name))
                .and_then(Value::as_str)
                == Some(file.sha.as_str());
        // A file with blank nodes is parsed again: its stored labels come from an earlier parse.
        let stored = by_file.get(file.name.as_str()).filter(|stored| {
            !stored
                .iter()
                .any(|item| is_blank(&item.triple.subject) || is_blank(&item.triple.object))
        });
        if same_bytes && let Some(stored) = stored {
            for item in stored {
                triples.push(item.triple.clone());
                files.push(file.name.as_str());
                stored_ids.push(Some(item.id.as_str()).filter(|id| !id.is_empty()));
            }
            unchanged.insert(file.name.clone());
            continue;
        }
        parsed_files += 1;
        let text = utf8(&file.bytes, &file.name)?;
        let parsed = parse_named(&file.name, text, &project.canonical_iri, blanks)?;
        for triple in parsed {
            triples.push(triple);
            files.push(file.name.as_str());
            stored_ids.push(None);
        }
    }
    Ok(LoadedOntology {
        triples,
        files,
        parsed_files,
        unchanged,
        stored_ids,
    })
}

/// One ontology file's statements. Relative IRIs in Turtle resolve against the project's canonical
/// IRI, the base the check parses its sources with.
fn parse_named(
    name: &str,
    text: &str,
    base: &str,
    blanks: &mut u32,
) -> Result<Vec<Triple>, Refusal> {
    let parsed = if name.ends_with(".rdf") || name.ends_with(".owl") {
        crate::rdfxml::parse(text, blanks)
    } else if name.ends_with(".ttl") {
        crate::turtle::parse_with(
            text,
            crate::turtle::Options {
                base: Some(base),
                labels: crate::turtle::Labels::Counter(blanks),
            },
        )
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

fn shape_records(section: &Section, shapes: &[Triple], focus: &FocusIndex) -> Vec<Value> {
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
        let focus: Vec<Value> = focus
            .nodes(&class)
            .iter()
            .cloned()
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

struct Inconsistent<'a> {
    project: &'a Project,
    answer: &'a Value,
    set: &'a AxiomSet,
    ontology: &'a [Triple],
    files: &'a [&'a str],
    graph: &'a str,
    prepared: &'a [Question],
    undeclared: Option<Value>,
    unreasoned: Option<Value>,
    warnings: Vec<Value>,
}

/// The check's report for an ontology the reasoner proved inconsistent: the reasoner's
/// diagnostics, located at the statements of their axioms, the later stages not run, and the
/// competency questions run over the asserted statements as advice.
fn inconsistent_report(input: &Inconsistent<'_>) -> Result<Value, Refusal> {
    const CAUSE: &str = "global-inconsistency";
    let project = input.project;
    let answer = input.answer;
    let diagnostics = located_diagnostics(input)?;
    let mut warnings = input.warnings.clone();
    for item in answer["result"]["diagnostics"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default()
    {
        if item["severity"] == "warning" {
            warnings.push(json!({
                "stage": "reasoning",
                "code": item["code"],
                "message": item["message"],
            }));
        }
    }
    let mut by_key: BTreeMap<String, Value> = BTreeMap::new();
    for item in warnings {
        let key = format!(
            "{}\u{0}{}\u{0}{}",
            item["stage"].as_str().unwrap_or(""),
            item["code"].as_str().unwrap_or(""),
            item["message"].as_str().unwrap_or("")
        );
        by_key.insert(key, item);
    }
    let mut warnings: Vec<(String, Value)> = by_key.into_iter().collect();
    warnings.sort_by(|left, right| cmp_utf16(&left.0, &right.0));
    let warnings: Vec<Value> = warnings.into_iter().map(|(_, value)| value).collect();
    let tool = json!({
        "adapterDigest": answer["tool"]["adapterDigest"],
        "calculusDigest": answer["tool"]["calculusDigest"],
        "executableDigest": REASONER_PIN,
        "name": "erden-reasoner",
        "version": REASONER_VERSION,
    });
    let not_run = json!({"status": "not-run", "failureCodes": [], "details": null});
    let mut report = json!({
        "schema": "erden.check-report/v1",
        "manifest": {
            "schemaVersion": 1,
            "file": "erden.config.json",
            "canonicalIri": project.canonical_iri,
            "alias": project.alias,
            "title": project.title.clone(),
        },
        "sources": {
            "selectors": selectors(project),
            "files": files(project, input.graph),
            "citationRoots": citation_roots(project),
        },
        "reasoning": {
            "protocolVersion": 1,
            "outcome": "decided",
            "negativeOutcome": Value::Null,
            "consistency": "inconsistent",
            "requestId": input.set.request_id,
            "inputDigest": answer["inputDigest"],
            "profile": {"id": PROFILE_ID, "digest": PROFILE_DIGEST},
            "tool": tool,
            "diagnostics": diagnostics,
            "inferred": [],
            "unsatisfiableClasses": [],
            "inferredStatementCount": 0,
            "materializedStatementCount": 0,
            "limits": {
                "maxWallTimeMs": MAX_WALL_MS,
                "maxInputAxioms": MAX_AXIOMS,
                "maxInferences": MAX_INFERENCES,
                "maxRequestBytes": MAX_REQUEST_BYTES,
            },
            "inputAxiomCount": input.set.axioms.len(),
        },
        "stages": {
            "sources": {
                "status": "passed",
                "failureCodes": [],
                "ontologyFiles": project.ontology_files.len(),
                "shapeFiles": project.shapes_files.len(),
                "competencyQuestionFiles": project.question_files.len(),
            },
            "reasoning": {"status": "failed", "failureCodes": [CAUSE]},
            "core": {"status": "not-run", "failureCodes": [], "borrowedTerms": null, "propertyDomainRange": null},
            "shacl": not_run,
            "competencyQuestions": not_run,
            "citations": not_run,
        },
        "warnings": warnings,
        "outcome": "failed",
    });
    if let Some(section) = competency(
        project,
        input.prepared,
        input.ontology,
        input.ontology.len(),
    ) {
        let mut value = section.value;
        if let Some(questions) = value["questions"].as_array_mut() {
            for (question, prepared) in questions.iter_mut().zip(input.prepared) {
                if !prepared.asserted {
                    question["regime"] = json!("asserted");
                    question["entailmentUnavailable"] = json!(CAUSE);
                }
            }
        }
        value["regime"] = json!("asserted");
        value["entailmentUnavailable"] = json!(CAUSE);
        report["advisoryCompetencyQuestions"] = value;
    }
    if let Some(items) = &input.undeclared {
        report["undeclaredAnnotationProperties"] = items.clone();
    }
    if let Some(section) = &input.unreasoned {
        report["unreasoned"] = section.clone();
    }
    if project.outside_report {
        report["manifest"]["outsideProfile"] = json!("report");
    }
    Ok(report)
}

/// The reasoner's diagnostics as the report lists them, each with the positions of the statements
/// its axioms were read from: per statement, the first file in code-point order that asserts it.
fn located_diagnostics(input: &Inconsistent<'_>) -> Result<Vec<Value>, Refusal> {
    let items = input.answer["result"]["diagnostics"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    // axiom id -> statement key -> files asserting it
    let mut roots: HashMap<&str, BTreeMap<String, BTreeSet<Utf16<&str>>>> = HashMap::new();
    for ((triple, id), file) in input
        .ontology
        .iter()
        .zip(&input.set.ids_in_order)
        .zip(input.files)
    {
        if !id.is_empty() {
            roots
                .entry(id.as_str())
                .or_default()
                .entry(quad_key(triple))
                .or_default()
                .insert(Utf16(file));
        }
    }
    let mut located: HashMap<&str, HashMap<String, crate::turtle::Position>> = HashMap::new();
    let mut by_key: BTreeMap<String, Value> = BTreeMap::new();
    for item in items {
        let mut ids: Vec<String> = item["axiomIds"]
            .as_array()
            .map(|list| {
                list.iter()
                    .filter_map(|id| id.as_str().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default();
        ids.sort_by(|left, right| cmp_utf16(left, right));
        ids.dedup();
        let mut locations: Vec<(String, u32, u32)> = Vec::new();
        for id in &ids {
            let Some(statements) = roots.get(id.as_str()) else {
                continue;
            };
            for (key, files) in statements {
                // The first file in the check's order.
                let Some(Utf16(chosen)) = files.iter().next().copied() else {
                    continue;
                };
                if !located.contains_key(chosen) {
                    let file = input
                        .project
                        .ontology_files
                        .iter()
                        .find(|file| file.name == chosen)
                        .ok_or_else(|| Refusal::closed("a diagnostic's file is not loaded"))?;
                    if !file.name.ends_with(".ttl") {
                        return Err(Refusal::closed(
                            "this gate locates reasoner diagnostics in Turtle only",
                        ));
                    }
                    let text = utf8(&file.bytes, &file.name)?;
                    let statements = crate::turtle::locate(
                        text,
                        crate::turtle::Options {
                            base: Some(&input.project.canonical_iri),
                            labels: crate::turtle::Labels::Source(""),
                        },
                    )
                    .map_err(|error| Refusal::closed(error.message))?;
                    let mut positions = HashMap::new();
                    for (triple, position) in statements {
                        positions.entry(quad_key(&triple)).or_insert(position);
                    }
                    located.insert(chosen, positions);
                }
                if let Some(position) = located[chosen].get(key) {
                    locations.push((chosen.to_owned(), position.line, position.column));
                }
            }
        }
        locations.sort_by(|left, right| {
            cmp_utf16(&left.0, &right.0)
                .then(left.1.cmp(&right.1))
                .then(left.2.cmp(&right.2))
        });
        locations.dedup();
        let severity = item["severity"].as_str().unwrap_or("");
        let code = item["code"].as_str().unwrap_or("");
        let message = item["message"].as_str().unwrap_or("");
        let mut value = json!({
            "severity": severity,
            "code": code,
            "message": message,
            "axiomIds": ids,
        });
        if !locations.is_empty() {
            value["locations"] = Value::Array(
                locations
                    .into_iter()
                    .map(|(file, line, column)| json!({"file": file, "line": line, "column": column}))
                    .collect(),
            );
        }
        let key = format!(
            "{severity}\u{0}{code}\u{0}{message}\u{0}{}",
            serde_json::to_string(&value["axiomIds"]).unwrap_or_default()
        );
        by_key.insert(key, value);
    }
    let mut entries: Vec<(String, Value)> = by_key.into_iter().collect();
    entries.sort_by(|left, right| cmp_utf16(&left.0, &right.0));
    Ok(entries.into_iter().map(|(_, value)| value).collect())
}

/// The report's lemmas, ordered by id: the proof steps over class expressions a Horn answer cites.
fn lemma_values(answer: &Value) -> Value {
    let mut lemmas: Vec<Value> = answer["result"]["lemmas"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default()
        .iter()
        .map(|lemma| {
            let mut premises: Vec<String> = lemma["premiseIds"]
                .as_array()
                .map(|list| {
                    list.iter()
                        .filter_map(|id| id.as_str().map(str::to_owned))
                        .collect()
                })
                .unwrap_or_default();
            premises.sort_by(|left, right| cmp_utf16(left, right));
            premises.dedup();
            json!({
                "id": lemma["id"],
                "rule": lemma["rule"],
                "premiseIds": premises,
                "conclusion": lemma["conclusion"],
                "justificationDigest": lemma["justificationDigest"],
            })
        })
        .collect();
    lemmas.sort_by(|left, right| {
        cmp_utf16(
            left["id"].as_str().unwrap_or(""),
            right["id"].as_str().unwrap_or(""),
        )
    });
    Value::Array(lemmas)
}

/// The report's unsatisfiable classes: premises sorted and unique, one entry per distinct value,
/// ordered by the check's key.
fn unsatisfiable_values(answer: &Value, source_id: &str, project: &Project) -> Vec<Value> {
    let mut by_key: BTreeMap<String, Value> = BTreeMap::new();
    for item in answer["result"]["unsatisfiableClasses"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default()
    {
        let mut premises: Vec<String> = item["premiseIds"]
            .as_array()
            .map(|list| {
                list.iter()
                    .filter_map(|id| id.as_str().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default();
        premises.sort_by(|left, right| cmp_utf16(left, right));
        premises.dedup();
        let sources: Vec<&str> = if premises.is_empty() {
            vec![]
        } else {
            vec![source_id]
        };
        let owners = if premises.is_empty() {
            json!([])
        } else {
            json!([owner_value(project)])
        };
        let class = item["classIri"].as_str().unwrap_or("");
        let digest = item["justificationDigest"].as_str().unwrap_or("");
        let key = format!(
            "{class}\u{0}{digest}\u{0}{}\u{0}{}\u{0}{}",
            serde_json::to_string(&premises).unwrap_or_default(),
            serde_json::to_string(&sources).unwrap_or_default(),
            canonical_js(&owners),
        );
        by_key.insert(
            key,
            json!({
                "classIri": class,
                "premiseIds": premises,
                "contributingSourceIds": sources,
                "contributingOwners": owners,
                "justificationDigest": digest,
            }),
        );
    }
    let mut entries: Vec<(String, Value)> = by_key.into_iter().collect();
    entries.sort_by(|left, right| cmp_utf16(&left.0, &right.0));
    entries.into_iter().map(|(_, value)| value).collect()
}

/// `JSON.stringify` of an owner list as the check builds it: role, canonicalIri, ownedIriPrefixes.
fn canonical_js(owners: &Value) -> String {
    let items: Vec<String> = owners
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default()
        .iter()
        .map(|owner| {
            format!(
                "{{\"role\":{},\"canonicalIri\":{},\"ownedIriPrefixes\":{}}}",
                serde_json::to_string(&owner["role"]).unwrap_or_default(),
                serde_json::to_string(&owner["canonicalIri"]).unwrap_or_default(),
                serde_json::to_string(&owner["ownedIriPrefixes"]).unwrap_or_default(),
            )
        })
        .collect();
    format!("[{}]", items.join(","))
}

fn inferred_values(answer: &Value, source_id: &str, project: &Project) -> Result<Value, Refusal> {
    let items = answer["result"]["inferred"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    // Read each stored item in place and copy only the fields the report shows. `json!` would
    // serialize every field from a reference, a second copy of the whole document.
    let sources = Value::Array(vec![Value::String(source_id.to_owned())]);
    let owners = Value::Array(vec![owner_value(project)]);
    let text = |value: &Value| Value::String(value.as_str().unwrap_or("").to_owned());
    let mut values = Vec::with_capacity(items.len());
    for item in items {
        let provenance = &item["provenance"];
        let premises: Vec<Value> = provenance["premiseIds"]
            .as_array()
            .map(|list| {
                list.iter()
                    .filter(|entry| entry.is_string())
                    .cloned()
                    .collect()
            })
            .unwrap_or_default();
        let mut value = serde_json::Map::new();
        value.insert("id".into(), text(&item["id"]));
        value.insert("rule".into(), provenance["rule"].clone());
        value.insert("subject".into(), item["subject"].clone());
        value.insert("predicate".into(), item["predicate"].clone());
        value.insert("object".into(), text(&item["object"]));
        value.insert("premiseIds".into(), Value::Array(premises));
        value.insert("contributingSourceIds".into(), sources.clone());
        value.insert("contributingOwners".into(), owners.clone());
        value.insert(
            "justificationDigest".into(),
            provenance["justificationDigest"].clone(),
        );
        values.push(Value::Object(value));
    }
    values.sort_by(|left, right| {
        cmp_utf16(
            left["id"].as_str().unwrap_or(""),
            right["id"].as_str().unwrap_or(""),
        )
    });
    Ok(Value::Array(values))
}

/// The asserted graph holds `needle`, and its subject and object are IRIs. A literal or blank
/// term never matches, so an inferred literal statement always counts as materialized.
fn asserted_iri_triple(asserted: &HashMap<&Triple, u32>, needle: &Triple) -> bool {
    matches!(
        (&needle.subject, &needle.object),
        (Object::Iri(_), Object::Iri(_))
    ) && asserted.contains_key(needle)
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
        if predicate == RDFS_SUBCLASS_OF {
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
    let domain_iri = RDFS_DOMAIN;
    let range_iri = RDFS_RANGE;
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
    focus: &FocusIndex,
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
            let found = finding(result, &shape_labels, &owners, project)?;
            // A partial graph holds more nodes than the rechecked focuses: the typed values of
            // `sh:class` paths, and every shape's focuses at once. Only a rechecked focus of
            // its own shape has all its statements there, so only those findings count.
            if partial_only {
                let rechecked = found["shape"]
                    .as_str()
                    .and_then(|shape| reuse.get(shape))
                    .is_some_and(|saved| {
                        found["focus"]
                            .as_str()
                            .is_some_and(|focus| saved.recheck.contains(focus))
                    });
                if !rechecked {
                    continue;
                }
            }
            findings.push(found);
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
            "targetCount": focus.nodes(class).len(),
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
        if triple.predicate == SH_PROPERTY {
            if let (Object::Iri(shape), Object::Blank(blank)) = (&triple.subject, &triple.object) {
                owners.insert(blank.clone(), shape.clone());
            }
        }
    }
    owners
}

fn reported_shapes(shapes: &[Triple]) -> Vec<String> {
    let node = SH_NODE_SHAPE;
    let mut found = Vec::new();
    for triple in shapes {
        if triple.predicate == RDF_TYPE && term_iri(&triple.object) == Some(node) {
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
    let predicate = SH_TARGET_CLASS;
    shapes.iter().find_map(|triple| {
        if term_iri(&triple.subject) == Some(shape) && triple.predicate == predicate {
            term_iri(&triple.object).map(str::to_owned)
        } else {
            None
        }
    })
}

/// The asserted graph, the data graph (asserted plus inferred), and the focus index over it.
#[derive(Clone, Copy)]
struct Graphs<'a> {
    ontology: &'a [Triple],
    data: &'a [Triple],
    focus: &'a FocusIndex,
}

/// Focus nodes per target class, from one pass over the data graph, memoized per class.
///
/// The classes are the target and everything below it over `*subClassOf` edges between IRIs; the
/// focus nodes are the IRI subjects typed with one of them, sorted and de-duplicated. The data
/// graph already holds the ontology, so one pass over it sees every asserted and inferred edge.
struct FocusIndex {
    children: HashMap<String, Vec<String>>,
    typed: HashMap<String, Vec<String>>,
    memo: std::cell::RefCell<HashMap<String, std::rc::Rc<Vec<String>>>>,
}

impl FocusIndex {
    fn new(data: &[Triple]) -> Self {
        let mut children: HashMap<String, Vec<String>> = HashMap::new();
        let mut typed: HashMap<String, Vec<String>> = HashMap::new();
        for triple in data {
            let (Object::Iri(subject), Object::Iri(object)) = (&triple.subject, &triple.object)
            else {
                continue;
            };
            if triple.predicate.ends_with("subClassOf") {
                children
                    .entry(object.clone())
                    .or_default()
                    .push(subject.clone());
            }
            if triple.predicate == RDF_TYPE {
                typed
                    .entry(object.clone())
                    .or_default()
                    .push(subject.clone());
            }
        }
        Self {
            children,
            typed,
            memo: std::cell::RefCell::new(HashMap::new()),
        }
    }

    fn nodes(&self, class: &str) -> std::rc::Rc<Vec<String>> {
        if let Some(found) = self.memo.borrow().get(class) {
            return std::rc::Rc::clone(found);
        }
        let mut classes: HashSet<&str> = HashSet::new();
        let mut stack = vec![class];
        while let Some(current) = stack.pop() {
            if !classes.insert(current) {
                continue;
            }
            for child in self.children.get(current).into_iter().flatten() {
                stack.push(child);
            }
        }
        let mut seen = HashSet::new();
        let mut subjects: Vec<String> = classes
            .iter()
            .flat_map(|class| self.typed.get(*class).into_iter().flatten())
            .filter(|subject| seen.insert(subject.as_str()))
            .cloned()
            .collect();
        subjects.sort_by(|left, right| cmp_utf16(left, right));
        let nodes = std::rc::Rc::new(subjects);
        self.memo
            .borrow_mut()
            .insert(class.to_owned(), std::rc::Rc::clone(&nodes));
        nodes
    }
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
        "value": finding_value(&result["value"])?,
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

/// The check's quad key of a statement (`quadKey`): each term with its UTF-16 length, a literal
/// as the JSON of its value, language, datatype and direction, and the default graph.
pub(crate) fn quad_key(triple: &Triple) -> String {
    fn term(out: &mut String, term: &Object) {
        match term {
            Object::Iri(iri) => out.push_str(&format!("N{}:{iri}", utf16_len(iri))),
            Object::Blank(label) => out.push_str(&format!("B{}:{label}", utf16_len(label))),
            Object::Literal {
                lexical,
                datatype,
                language,
            } => {
                out.push('L');
                out.push_str(
                    &serde_json::to_string(&json!([
                        lexical,
                        language.as_deref().unwrap_or(""),
                        datatype,
                        ""
                    ]))
                    .unwrap_or_default(),
                );
            }
        }
    }
    let mut key = String::new();
    term(&mut key, &triple.subject);
    key.push('|');
    term(&mut key, &Object::Iri(triple.predicate.clone()));
    key.push('|');
    term(&mut key, &triple.object);
    key.push_str("|D");
    key
}

fn utf16_len(text: &str) -> usize {
    text.encode_utf16().count()
}

/// The check's `undeclaredAnnotationProperties` section and its warnings: each undeclared
/// predicate read as an annotation property, with its count of distinct statements, the files
/// that assert them, and where its first statement in quad-key order is written.
/// An IRI as the check's explanations write it: compacted in the OWL, RDFS, RDF and XSD
/// namespaces, else in angle brackets.
fn explained_iri(value: &str) -> String {
    for (namespace, prefix) in [(OWL, "owl:"), (RDFS, "rdfs:"), (RDF, "rdf:"), (XSD, "xsd:")] {
        if let Some(rest) = value.strip_prefix(namespace) {
            return format!("{prefix}{rest}");
        }
    }
    format!("<{value}>")
}

/// A term as the check's explanations write it, or None where the gate would not match it.
fn explained_term(term: &Object) -> Option<String> {
    match term {
        Object::Iri(iri) => Some(explained_iri(iri)),
        Object::Blank(_) => None,
        Object::Literal {
            lexical,
            datatype,
            language,
        } => {
            let units: Vec<u16> = lexical.encode_utf16().collect();
            let shown = if units.len() > 80 {
                let cut = &units[..79];
                if (0xD800..=0xDBFF).contains(&cut[78]) {
                    return None;
                }
                format!("{}…", String::from_utf16(cut).ok()?)
            } else {
                lexical.clone()
            };
            let quoted = serde_json::to_string(&shown).ok()?;
            Some(match language {
                Some(language) => format!("{quoted}@{language}"),
                None if datatype == "http://www.w3.org/2001/XMLSchema#string" => quoted,
                None => format!("{quoted}^^{}", explained_iri(datatype)),
            })
        }
    }
}

/// The report's `unreasoned` section in `outsideProfile: report` mode: the statements the check
/// listed instead of reasoning over, grouped by construct, with up to 20 located examples each,
/// and the imports, satisfied when they name the project or one of its version IRIs.
fn unreasoned_section(
    project: &Project,
    triples: &[Triple],
    files: &[&str],
) -> Result<Option<Value>, Refusal> {
    const OWL_ONTOLOGY: &str = "http://www.w3.org/2002/07/owl#Ontology";
    const OWL_VERSION_IRI: &str = "http://www.w3.org/2002/07/owl#versionIRI";
    if !project.outside_report {
        return Ok(None);
    }
    // statement key -> (triple, group, construct, files)
    // In the check's order: the first 20 of a group are its examples.
    let mut findings: BTreeMap<Utf16<String>, (&Triple, &str, &str, BTreeSet<Utf16<&str>>)> =
        BTreeMap::new();
    for (triple, file) in triples.iter().zip(files) {
        if let Some((group, construct)) = crate::axiom::reported(triple) {
            findings
                .entry(Utf16(quad_key(triple)))
                .or_insert_with(|| (triple, group, construct, BTreeSet::new()))
                .3
                .insert(Utf16(file));
        }
    }
    if findings.is_empty() {
        return Ok(None);
    }
    let ontologies: HashSet<&str> = triples
        .iter()
        .filter(|triple| {
            triple.predicate == RDF_TYPE
                && matches!(&triple.object, Object::Iri(iri) if iri == OWL_ONTOLOGY)
        })
        .filter_map(|triple| match &triple.subject {
            Object::Iri(iri) => Some(iri.as_str()),
            _ => None,
        })
        .collect();
    let mut closure: HashSet<&str> = HashSet::from([project.canonical_iri.as_str()]);
    for triple in triples {
        if triple.predicate == OWL_VERSION_IRI
            && matches!(&triple.subject, Object::Iri(iri) if *iri == project.canonical_iri)
        {
            if let Object::Iri(iri) = &triple.object {
                closure.insert(iri);
            }
        }
    }
    let mut located: HashMap<&str, HashMap<String, crate::turtle::Position>> = HashMap::new();
    let mut groups: BTreeMap<String, Vec<Value>> = BTreeMap::new();
    let mut imports: Vec<(String, Value)> = Vec::new();
    fn sorted_files<'f>(set: &BTreeSet<Utf16<&'f str>>) -> Vec<&'f str> {
        set.iter().map(|Utf16(file)| *file).collect()
    }
    for (Utf16(key), (triple, group, construct, asserting)) in &findings {
        let subject = term_iri(&triple.subject).unwrap_or_default();
        let object = explained_term(&triple.object).ok_or_else(|| {
            Refusal::closed("this gate does not explain this unreasoned statement")
        })?;
        let (owl, description) = if *construct == "owl:imports" {
            ("Import", format!("Import({object})"))
        } else if *construct == "owl:sameAs" || *construct == "owl:differentFrom" {
            let name = if *construct == "owl:sameAs" {
                "SameIndividual"
            } else {
                "DifferentIndividuals"
            };
            (name, format!("{name}({} {object})", explained_iri(subject)))
        } else if ontologies.contains(subject) {
            (
                "Annotation",
                format!(
                    "Ontology({} Annotation({} {object}))",
                    explained_iri(subject),
                    explained_iri(&triple.predicate)
                ),
            )
        } else {
            (
                "AnnotationAssertion",
                format!(
                    "AnnotationAssertion({} {} {object})",
                    explained_iri(&triple.predicate),
                    explained_iri(subject)
                ),
            )
        };
        if description.encode_utf16().count() > 600 {
            return Err(Refusal::closed(
                "this gate does not shorten long explanations",
            ));
        }
        let names = sorted_files(asserting);
        let mut example = json!({
            "subject": subject,
            "predicate": triple.predicate,
            "object": term_iri(&triple.object),
            "statementCount": 1,
            "files": names,
            "owlConstruct": owl,
            "description": description,
        });
        let examples = groups
            .entry(format!("{group}\u{0}{construct}"))
            .or_default();
        if examples.len() < 20 {
            let chosen = asserting.iter().next().map_or("", |Utf16(file)| *file);
            if !located.contains_key(chosen) {
                let file = project
                    .ontology_files
                    .iter()
                    .find(|file| file.name == chosen)
                    .ok_or_else(|| {
                        Refusal::closed("an unreasoned statement's file is not loaded")
                    })?;
                if !file.name.ends_with(".ttl") {
                    return Err(Refusal::closed(
                        "this gate locates unreasoned statements in Turtle only",
                    ));
                }
                let text = utf8(&file.bytes, &file.name)?;
                let statements = crate::turtle::locate(
                    text,
                    crate::turtle::Options {
                        base: Some(&project.canonical_iri),
                        labels: crate::turtle::Labels::Source(""),
                    },
                )
                .map_err(|error| Refusal::closed(error.message))?;
                let mut positions = HashMap::new();
                for (triple, position) in statements {
                    positions.entry(quad_key(&triple)).or_insert(position);
                }
                located.insert(chosen, positions);
            }
            if let Some(position) = located[chosen].get(key) {
                example["location"] =
                    json!({"file": chosen, "line": position.line, "column": position.column});
            }
        }
        examples.push(example);
        if *construct == "owl:imports" {
            let iri = term_iri(&triple.object).unwrap_or_default();
            imports.push((
                format!("{iri}\u{0}{subject}"),
                json!({
                    "ontology": subject,
                    "iri": iri,
                    "status": if closure.contains(iri) { "satisfied" } else { "unresolved" },
                    "files": names,
                }),
            ));
        }
    }
    let mut grouped: Vec<(String, Vec<Value>)> = groups.into_iter().collect();
    grouped.sort_by(|left, right| cmp_utf16(&left.0, &right.0));
    let mut total = 0;
    let constructs: Vec<Value> = grouped
        .into_iter()
        .map(|(key, mut examples)| {
            let (group, construct) = key.split_once('\u{0}').unwrap_or_default();
            let count = examples.len();
            total += count;
            let mut owl: BTreeMap<String, usize> = BTreeMap::new();
            for example in &examples {
                *owl.entry(example["owlConstruct"].as_str().unwrap_or("").to_owned())
                    .or_default() += 1;
            }
            let mut owl: Vec<(String, usize)> = owl.into_iter().collect();
            owl.sort_by(|left, right| cmp_utf16(&left.0, &right.0));
            examples.truncate(20);
            json!({
                "group": group,
                "construct": construct,
                "findingCount": count,
                "statementCount": count,
                "owlConstructs": owl
                    .into_iter()
                    .map(|(name, count)| json!({"name": name, "findingCount": count}))
                    .collect::<Vec<_>>(),
                "examples": examples,
            })
        })
        .collect();
    imports.sort_by(|left, right| cmp_utf16(&left.0, &right.0));
    Ok(Some(json!({
        "rules": {
            "id": "erden.profile-partition/v3",
            "digest": "sha256:390c9ced0e674b3ffa57f316418ea383569a68e367e75aa57391bcef38062783",
        },
        "note": "The consequences of these statements were not checked.",
        "findingCount": total,
        "statementCount": total,
        "constructs": constructs,
        "imports": imports.into_iter().map(|(_, value)| value).collect::<Vec<_>>(),
    })))
}

fn undeclared_section(
    project: &Project,
    triples: &[Triple],
    files: &[&str],
    kinds: &HashMap<String, String>,
) -> Result<(Option<Value>, Vec<Value>), Refusal> {
    // property -> statement key -> files asserting it
    let mut uses: BTreeMap<Utf16<&str>, BTreeMap<Utf16<String>, BTreeSet<Utf16<&str>>>> =
        BTreeMap::new();
    for (triple, file) in triples.iter().zip(files) {
        if crate::axiom::undeclared(triple, kinds) {
            uses.entry(Utf16(triple.predicate.as_str()))
                .or_default()
                .entry(Utf16(quad_key(triple)))
                .or_default()
                .insert(Utf16(file));
        }
    }
    if uses.is_empty() {
        return Ok((None, Vec::new()));
    }
    let mut located: HashMap<&str, HashMap<String, crate::turtle::Position>> = HashMap::new();
    let mut items = Vec::new();
    let mut warnings = Vec::new();
    for (Utf16(property), statements) in &uses {
        let mut all: Vec<Utf16<&str>> = statements.values().flatten().copied().collect();
        all.sort();
        all.dedup();
        let (Utf16(first_key), first_files) = statements.iter().next().expect("one statement");
        // The check's order; the files that assert the first statement, the preferred one first.
        let preferred = all.first().copied();
        let all: Vec<&str> = all.iter().map(|Utf16(file)| *file).collect();
        let chosen = preferred
            .filter(|file| first_files.contains(file))
            .or_else(|| first_files.iter().next().copied())
            .map(|Utf16(file)| file)
            .ok_or_else(|| Refusal::closed("an undeclared statement has no file"))?;
        if !located.contains_key(chosen) {
            let file = project
                .ontology_files
                .iter()
                .find(|file| file.name == chosen)
                .ok_or_else(|| Refusal::closed("an undeclared statement's file is not loaded"))?;
            if !file.name.ends_with(".ttl") {
                return Err(Refusal::closed(
                    "this gate locates undeclared annotation properties in Turtle only",
                ));
            }
            let text = utf8(&file.bytes, &file.name)?;
            let statements = crate::turtle::locate(
                text,
                crate::turtle::Options {
                    base: Some(&project.canonical_iri),
                    labels: crate::turtle::Labels::Source(""),
                },
            )
            .map_err(|error| Refusal::closed(error.message))?;
            let mut positions = HashMap::new();
            for (triple, position) in statements {
                positions.entry(quad_key(&triple)).or_insert(position);
            }
            located.insert(chosen, positions);
        }
        let position = located[chosen]
            .get(first_key)
            .copied()
            .ok_or_else(|| Refusal::closed("an undeclared statement has no position"))?;
        let count = statements.len();
        let at = format!("{chosen}:{}:{}", position.line, position.column);
        warnings.push(json!({
            "stage": "reasoning",
            "code": "undeclared-annotation-property",
            "message": format!(
                "{property} is used in {count} statement{} without a declaration, so it is read as an annotation property and not reasoned over (first use at {at}); declare it to make this explicit",
                if count == 1 { "" } else { "s" }
            ),
        }));
        items.push(json!({
            "property": property,
            "statementCount": count,
            "files": all,
            "firstUse": {"file": chosen, "line": position.line, "column": position.column},
        }));
    }
    Ok((Some(Value::Array(items)), warnings))
}

/// The order the check's report gives findings: severity, focus, path, shape and message, then
/// value, component and source shape. The source ids and owners are the same for every finding here.
fn finding_key(value: &Value) -> String {
    format!(
        "{}\u{0}{}\u{0}{}\u{0}{}\u{0}{}\u{0}\u{0}{}\u{0}{}\u{0}{}",
        value["severity"].as_str().unwrap_or(""),
        value["focus"].as_str().unwrap_or(""),
        value["path"].as_str().unwrap_or(""),
        value["shape"].as_str().unwrap_or(""),
        value["message"].as_str().unwrap_or(""),
        value["value"].as_str().unwrap_or(""),
        value["component"].as_str().unwrap_or(""),
        value["sourceShape"].as_str().unwrap_or(""),
    )
}

/// A finding's value node as the check writes it (`shaclTermText`): `<iri>`, or a literal in quotes
/// with `"`, `\\`, LF and CR escaped and its language or non-string datatype. A blank value node
/// is labeled by the engine's own parse, which this gate does not reproduce, so it refuses.
fn finding_value(term: &Value) -> Result<Value, Refusal> {
    if term.is_null() {
        return Ok(Value::Null);
    }
    let text = term["value"].as_str().unwrap_or("");
    match term["termType"].as_str() {
        Some("NamedNode") => Ok(Value::String(format!("<{text}>"))),
        Some("Literal") => {
            let mut escaped = String::with_capacity(text.len() + 2);
            escaped.push('"');
            for character in text.chars() {
                match character {
                    '\n' => escaped.push_str("\\n"),
                    '\r' => escaped.push_str("\\r"),
                    '"' | '\\' => {
                        escaped.push('\\');
                        escaped.push(character);
                    }
                    other => escaped.push(other),
                }
            }
            escaped.push('"');
            let language = term["language"].as_str().unwrap_or("");
            let datatype = term["datatype"].as_str().unwrap_or("");
            if !language.is_empty() {
                escaped.push('@');
                escaped.push_str(language);
            } else if !datatype.is_empty() && datatype != "http://www.w3.org/2001/XMLSchema#string"
            {
                escaped.push_str("^^<");
                escaped.push_str(datatype);
                escaped.push('>');
            }
            Ok(Value::String(escaped))
        }
        _ => Err(Refusal::closed(
            "this gate does not report a blank value node of a shape result",
        )),
    }
}

fn local_name(iri: &str) -> String {
    iri.rsplit(['#', '/']).next().unwrap_or(iri).to_owned()
}

/// One competency question read before reasoning: its metadata, as the legacy check parses it,
/// and the class its single `?x a <C>` pattern asks for. A question the gate cannot answer is
/// refused here, so a refused project does not pay for reasoning first.
struct Question {
    file: String,
    class: String,
    expect: Option<String>,
    rows: Option<(&'static str, u64)>,
    closes: Option<String>,
    expected_to_fail: bool,
    asserted: bool,
    diagnostics: Vec<Value>,
}

fn prepare_questions(project: &Project) -> Result<Vec<Question>, Refusal> {
    let mut questions = Vec::with_capacity(project.question_files.len());
    for file in &project.question_files {
        let text = utf8(&file.bytes, &file.name)?;
        let ask = metadata(text, "ask");
        let expect = metadata(text, "expect");
        let from = metadata(text, "from");
        let status = metadata(text, "status");
        let closes = metadata(text, "closes");
        let regime = metadata(text, "regime");
        let rows = match expect.as_deref() {
            Some(value) => parse_rows(value)?,
            None => None,
        };
        let mut diagnostics = Vec::new();
        if ask.is_none() {
            diagnostics.push(json!({"code": "missing-ask", "message": "Missing # @ask metadata."}));
        }
        match &expect {
            None => diagnostics
                .push(json!({"code": "missing-expect", "message": "Missing # @expect metadata."})),
            Some(value) if rows.is_none() => diagnostics.push(json!({
                "code": "invalid-expectation",
                "message": format!("Unparseable @expect: {value}"),
            })),
            Some(_) => {}
        }
        if from.is_none() {
            diagnostics
                .push(json!({"code": "missing-from", "message": "Missing # @from metadata."}));
        }
        let expected_to_fail = status
            .as_deref()
            .is_some_and(|value| value.to_lowercase().contains("expected to fail"));
        if expected_to_fail && closes.is_none() {
            diagnostics.push(json!({
                "code": "missing-closes",
                "message": "An expected-to-fail question must name # @closes.",
            }));
        }
        if let Some(value) = &regime
            && value != "asserted"
            && value != "entailed"
        {
            diagnostics.push(json!({
                "code": "invalid-regime",
                "message": format!("Unknown @regime: {value} (asserted or entailed)"),
            }));
        }
        if text.contains("{{") {
            return Err(Refusal::closed(
                "this gate does not render competency question placeholders",
            ));
        }
        let class = type_pattern(text)?;
        questions.push(Question {
            file: file.name.clone(),
            class,
            expect,
            rows,
            closes,
            expected_to_fail,
            asserted: regime.as_deref().map(str::trim) == Some("asserted"),
            diagnostics,
        });
    }
    Ok(questions)
}

/// The competency-question section, or None when the project has no questions (the stage is
/// skipped). `data` is the asserted triples followed by the inferred ones; `asserted_len` marks
/// where the asserted part ends.
fn competency(
    project: &Project,
    questions: &[Question],
    data: &[Triple],
    asserted_len: usize,
) -> Option<Section> {
    if questions.is_empty() {
        return None;
    }
    let mut values = Vec::with_capacity(questions.len());
    let mut conforms = true;
    for (index, question) in questions.iter().enumerate() {
        let graph = if question.asserted {
            &data[..asserted_len]
        } else {
            data
        };
        let rows = count_type(graph, &question.class);
        let (ok, reason) = match question.rows {
            Some((operator, count)) => {
                let ok = match operator {
                    "==" => rows == count,
                    ">=" => rows >= count,
                    "<=" => rows <= count,
                    ">" => rows > count,
                    _ => rows < count,
                };
                (ok, format!("{rows} rows, expected {operator} {count}"))
            }
            None => (
                false,
                format!(
                    "unparseable @expect: {}",
                    question.expect.as_deref().unwrap_or("<missing>")
                ),
            ),
        };
        let metadata_blocks = !question.diagnostics.is_empty();
        let documented =
            question.expected_to_fail && !ok && question.closes.is_some() && !metadata_blocks;
        let blocking = metadata_blocks || (!ok && !documented);
        conforms &= !blocking;
        let mut diagnostics = question.diagnostics.clone();
        diagnostics.sort_by(|left, right| {
            cmp_utf16(
                left["code"].as_str().unwrap_or_default(),
                right["code"].as_str().unwrap_or_default(),
            )
        });
        let mut value = json!({
            "id": format!("root:competency-questions:{index:04}"),
            "owner": owner_value(project),
            "file": question.file,
            "execution": "executed",
            "rows": rows,
            "ok": ok,
            "expectedToFail": question.expected_to_fail,
            "closes": question.closes,
            "blocking": blocking,
            "reason": reason,
            "metadataDiagnostics": diagnostics,
        });
        if question.asserted {
            value
                .as_object_mut()
                .expect("question object")
                .insert("regime".into(), json!("asserted"));
        }
        values.push(value);
    }
    Some(Section {
        conforms,
        value: json!({
            "conforms": conforms,
            "executed": questions.len(),
            "dormant": 0,
            "questions": values,
        }),
    })
}

/// `# @tag` metadata as the legacy check reads it: the first line that starts with the marker,
/// trimmed, plus continuation lines (`#` and ten or more whitespace characters).
fn metadata(text: &str, tag: &str) -> Option<String> {
    let marker = format!("# @{tag}");
    let lines: Vec<&str> = split_lines(text);
    let index = lines.iter().position(|line| line.starts_with(&marker))?;
    let mut value = js_trim(&lines[index][marker.len()..]).to_owned();
    for line in &lines[index + 1..] {
        let Some(rest) = line.strip_prefix('#') else {
            break;
        };
        let spaces = rest.chars().take_while(|c| js_space(*c)).count();
        if spaces < 10 {
            break;
        }
        value.push(' ');
        value.push_str(rest.trim_start_matches(js_space));
    }
    Some(value)
}

/// `text.split(/\r?\n/u)`.
fn split_lines(text: &str) -> Vec<&str> {
    text.split('\n')
        .map(|line| line.strip_suffix('\r').unwrap_or(line))
        .collect()
}

/// JavaScript's `\s` and `trim` whitespace.
fn js_space(c: char) -> bool {
    matches!(
        c,
        '\t' | '\n' | '\u{0B}' | '\u{0C}' | '\r' | ' ' | '\u{A0}' | '\u{1680}' | '\u{2000}'
            ..='\u{200A}'
                | '\u{2028}'
                | '\u{2029}'
                | '\u{202F}'
                | '\u{205F}'
                | '\u{3000}'
                | '\u{FEFF}'
    )
}

fn js_trim(text: &str) -> &str {
    text.trim_matches(js_space)
}

/// `rows <op> <n>` as `/^rows\s*(==|>=|<=|>|<)\s*(\d+)$/u` reads it, or None when it does not
/// match. A file expectation (`results` or `contains`) is refused: the gate does not compare
/// result files.
fn parse_rows(expect: &str) -> Result<Option<(&'static str, u64)>, Refusal> {
    let text = js_trim(expect);
    let file = text
        .strip_prefix("results")
        .or_else(|| text.strip_prefix("contains"));
    if file.is_some_and(|rest| rest.starts_with(js_space)) {
        return Err(Refusal::closed(
            "this gate does not compare expected-results files",
        ));
    }
    let Some(rest) = text.strip_prefix("rows") else {
        return Ok(None);
    };
    let rest = rest.trim_start_matches(js_space);
    for operator in ["==", ">=", "<=", ">", "<"] {
        if let Some(count) = rest.strip_prefix(operator) {
            let count = count.trim_start_matches(js_space);
            if count.is_empty() || !count.bytes().all(|byte| byte.is_ascii_digit()) {
                return Ok(None);
            }
            let value = count
                .parse::<u64>()
                .ok()
                .filter(|value| *value <= (1 << 53))
                .ok_or_else(|| Refusal::closed("a row expectation beyond 2^53"))?;
            return Ok(Some((operator, value)));
        }
    }
    Ok(None)
}

/// The class of a question `SELECT [DISTINCT|REDUCED] (?v|*) [WHERE] { ?v a C [.] }`, read with
/// the check's own SPARQL parser (spargebra, as oxigraph 0.5.9 builds it): a query the check
/// rejects is refused, and of the queries it accepts only this shape is answered here, judged on
/// the parsed algebra, so prefixes, IRIs, escapes and whitespace mean what they mean to the check.
fn type_pattern(text: &str) -> Result<String, Refusal> {
    use spargebra::algebra::GraphPattern;
    use spargebra::term::{NamedNodePattern, TermPattern};
    let refuse = || Refusal::closed("this gate answers one `?var a <iri>` competency question");
    // The parser descends recursively without a depth limit, and a question this gate answers
    // nests one group: deep brackets are refused before they can overflow the stack. Brackets in
    // IRIs, strings and comments count too, which only refuses more.
    let mut depth = 0usize;
    for byte in text.bytes() {
        match byte {
            b'(' | b'[' | b'{' => {
                depth += 1;
                if depth > 32 {
                    return Err(refuse());
                }
            }
            b')' | b']' | b'}' => depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    let query = spargebra::SparqlParser::new()
        .parse_query(text)
        .map_err(|_| Refusal::closed("the competency question is not SPARQL the check parses"))?;
    let spargebra::Query::Select {
        dataset: None,
        pattern,
        base_iri: None,
    } = query
    else {
        return Err(refuse());
    };
    let pattern = match pattern {
        GraphPattern::Distinct { inner } | GraphPattern::Reduced { inner } => *inner,
        pattern => pattern,
    };
    let GraphPattern::Project { inner, variables } = pattern else {
        return Err(refuse());
    };
    let GraphPattern::Bgp { patterns } = *inner else {
        return Err(refuse());
    };
    let [triple] = patterns.as_slice() else {
        return Err(refuse());
    };
    match (&triple.subject, &triple.predicate, &triple.object) {
        (
            TermPattern::Variable(subject),
            NamedNodePattern::NamedNode(predicate),
            TermPattern::NamedNode(class),
        ) if predicate.as_str() == RDF_TYPE && variables.as_slice() == [subject.clone()] => {
            Ok(class.as_str().to_owned())
        }
        _ => Err(refuse()),
    }
}

/// Rows of `?x a <class>` over `triples`: one per distinct statement, as a SPARQL store holds
/// each statement once.
fn count_type(triples: &[Triple], class: &str) -> u64 {
    let mut seen: HashSet<&Triple> = HashSet::new();
    triples
        .iter()
        .filter(|triple| triple.predicate == RDF_TYPE && term_iri(&triple.object) == Some(class))
        .filter(|triple| seen.insert(triple))
        .count() as u64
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
            files.push(InputFile::read(dir, relative)?);
        }
    }
    Ok(files)
}

fn many_files(sources: &Value, key: &str, extension: &str) -> Result<Vec<String>, Refusal> {
    let items = string_array(sources.get(key).unwrap_or(&json!([])))?;
    if items.len() > 256 {
        return Err(Refusal::closed(format!(
            "this gate reads at most 256 {key} files"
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

/// `reasoner/<target>/bin/erden-reasoner` and `shacl/<target>/bin/erden-shacl` of a checkout at `root`, for the target
/// this gate is built for.
fn checkout_engines(root: &Path) -> Engines {
    Engines {
        reasoner: root.join(format!("reasoner/{ENGINE_DIRECTORY}/bin/erden-reasoner")),
        shacl: root.join(format!("shacl/{ENGINE_DIRECTORY}/bin/erden-shacl")),
    }
}

pub fn repo_root() -> Result<PathBuf, Refusal> {
    let exe = std::env::current_exe().map_err(|error| Refusal::closed(error.to_string()))?;
    let mut current = exe.parent().map(Path::to_path_buf);
    while let Some(dir) = current {
        let engines = checkout_engines(&dir);
        if engines.reasoner.is_file() && engines.shacl.is_file() {
            return Ok(dir);
        }
        current = dir.parent().map(Path::to_path_buf);
    }
    // A test binary built into a CARGO_TARGET_DIR outside the checkout (scripts/gate.mjs) finds the engines in the
    // checkout it was built from.
    #[cfg(test)]
    if let Some(dir) = Path::new(env!("CARGO_MANIFEST_DIR")).parent() {
        let engines = checkout_engines(dir);
        if engines.reasoner.is_file() && engines.shacl.is_file() {
            return Ok(dir.to_path_buf());
        }
    }
    Err(Refusal::closed(
        "the gate could not find the qualified reasoner and erden-shacl beside this binary",
    ))
}

/// The engines of a source checkout: found by walking up from this binary (the bench layout).
pub fn engines_beside_exe() -> Result<Engines, Refusal> {
    Ok(checkout_engines(&repo_root()?))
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
            "usage: erden-gate --version | erden-gate check <project> --offline --json [--reasoner <path> --shacl <path>]",
        ));
    }
    let mut dir = None;
    let mut json = false;
    let mut offline = false;
    let mut reasoner = None;
    let mut shacl = None;
    let mut rest = args.iter().skip(1);
    while let Some(arg) = rest.next() {
        match arg.as_str() {
            "--json" => json = true,
            "--offline" => offline = true,
            "--reasoner" | "--shacl" => {
                let Some(value) = rest.next() else {
                    return Err(Refusal::usage(format!("{arg} needs an absolute path")));
                };
                let path = PathBuf::from(value);
                if !path.is_absolute() {
                    return Err(Refusal::usage(format!("{arg} needs an absolute path")));
                }
                let slot = if arg == "--reasoner" {
                    &mut reasoner
                } else {
                    &mut shacl
                };
                if slot.replace(path).is_some() {
                    return Err(Refusal::usage(format!("{arg} may be given once")));
                }
            }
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
    let engines = match (reasoner, shacl) {
        (Some(reasoner), Some(shacl)) => Some(Engines { reasoner, shacl }),
        (None, None) => None,
        _ => {
            return Err(Refusal::usage(
                "--reasoner and --shacl are given together, or neither",
            ));
        }
    };
    Ok(Args::Check(PathBuf::from(dir), engines))
}

pub enum Args {
    Version,
    Proto(PathBuf),
    /// The project, and the engines named on the command line (None: walk up from this binary).
    Check(PathBuf, Option<Engines>),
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
    let set = axiom_set(&project, &loaded.triples, &kinds, None)?;
    let value = axiom_values(&set);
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

    /// Shape reuse is screened: only shapes whose every triple `affected_focuses` models keep a
    /// stored result.
    #[test]
    fn only_shapes_the_cone_models_are_reused() {
        let root = repo_root().expect("repo root");
        let base = fs::read_to_string(root.join("bench/latency/fixtures/pass/shapes.ttl"))
            .expect("pass shapes");
        let shape = "https://example.invalid/erden/latency-gate/pass#FunctionShape";
        let modeled = |extra: &str| {
            let text = format!("{base}\n{extra}\n");
            let triples = crate::turtle::parse(&text, &mut 0)
                .unwrap_or_else(|error| panic!("{extra}: {error:?}"));
            super::reuse_modeled(&triples, shape)
        };
        assert!(modeled(""));
        assert!(super::reuse_modeled(
            &crate::turtle::parse(&base, &mut 0).expect("shapes parse"),
            "https://example.invalid/erden/latency-gate/pass#ModuleShape",
        ));
        assert!(modeled(
            "gate:FunctionShape sh:name \"functions\" ; sh:severity sh:Warning ."
        ));
        let outside = [
            "gate:FunctionShape sh:targetNode gate:login .",
            "gate:FunctionShape sh:targetSubjectsOf gate:calls .",
            "gate:FunctionShape sh:targetClass gate:Module .",
            "gate:FunctionShape a rdfs:Class .",
            "gate:FunctionShape sh:node gate:ModuleShape .",
            "gate:FunctionShape sh:sparql [ sh:select \"SELECT $this WHERE { }\" ] .",
            "gate:FunctionShape sh:property [ sh:path gate:calls ; sh:node gate:ModuleShape ] .",
            "gate:FunctionShape sh:property [ sh:path gate:calls ; sh:in [ <http://www.w3.org/1999/02/22-rdf-syntax-ns#first> gate:a ; <http://www.w3.org/1999/02/22-rdf-syntax-ns#rest> <http://www.w3.org/1999/02/22-rdf-syntax-ns#nil> ] ] .",
            "gate:FunctionShape sh:property [ sh:path [ sh:inversePath gate:calls ] ] .",
            "gate:FunctionShape sh:property [ sh:path gate:calls ; sh:equals gate:declares ] .",
            "gate:FunctionShape sh:property [ sh:minCount 1 ] .",
        ];
        for extra in outside {
            let extra = format!("@prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .\n{extra}");
            assert!(!modeled(&extra), "{extra}");
        }
    }

    use super::{Output, REASONER_PIN, Refusal, SHACL_PIN, check_in, repo_root};
    use crate::canonical::sha256_hex;

    /// The request document is written straight from the typed axioms. It must be the bytes
    /// `canonical` gives for the axiom values, for every axiom kind and for literals that need
    /// escaping, and for every axiom of the fixtures.
    #[test]
    fn direct_request_json_matches_canonical_values() {
        use crate::axiom::{Ax, Axiom};
        use crate::canonical::canonical;
        let hard = "q\"b\\s\n\r\t\u{8}\u{c}\u{1}\u{1f} {}[] café ☕ 𝄞 \u{e000}\u{ffff}";
        let axioms = vec![
            Axiom::Declaration {
                entity: "Class",
                iri: "https://x.invalid/A".into(),
            },
            Axiom::ClassAssertion {
                class: "https://x.invalid/A".into(),
                individual: hard.into(),
            },
            Axiom::SubClassOf {
                sub: "https://x.invalid/A".into(),
                sup: "https://x.invalid/B".into(),
            },
            Axiom::PropertyDomain {
                property: "https://x.invalid/p".into(),
                kind: "ObjectProperty".into(),
                domain: "https://x.invalid/A".into(),
            },
            Axiom::PropertyRange {
                property: "https://x.invalid/p".into(),
                kind: "DatatypeProperty".into(),
                range: "http://www.w3.org/2001/XMLSchema#string".into(),
            },
            Axiom::DataPropertyAssertion {
                property: "https://x.invalid/p".into(),
                subject: "https://x.invalid/s".into(),
                lexical: hard.into(),
                datatype: "http://www.w3.org/1999/02/22-rdf-syntax-ns#langString".into(),
                language: Some("en-US".into()),
            },
            Axiom::DataPropertyAssertion {
                property: "https://x.invalid/p".into(),
                subject: "https://x.invalid/s".into(),
                lexical: "}{\"id\":\"axiom:0\"}".into(),
                datatype: "http://www.w3.org/2001/XMLSchema#string".into(),
                language: None,
            },
            Axiom::ObjectPropertyAssertion {
                property: "https://x.invalid/p".into(),
                subject: "https://x.invalid/s".into(),
                object: "https://x.invalid/o".into(),
            },
        ];
        for axiom in axioms {
            let ax = Ax {
                id: "axiom:00ff".into(),
                axiom,
            };
            let mut direct = String::new();
            ax.axiom
                .write_json(&mut direct, &ax.id, super::ONTOLOGY_SOURCE_ID, "sha256:ab");
            assert_eq!(direct, canonical(&super::axiom_value(&ax, "sha256:ab")));
        }
        for fixture in ["pass", "fail"] {
            let dir = repo_root()
                .expect("root")
                .join("bench/latency/fixtures")
                .join(fixture);
            let project = super::load(&dir).expect("project");
            let mut blanks = 0;
            let loaded =
                super::load_ontology_files(&project, None, false, &mut blanks).expect("ontology");
            let kinds = super::property_kinds(loaded.triples.iter()).expect("kinds");
            let set = super::axiom_set(&project, &loaded.triples, &kinds, None).expect("axioms");
            assert!(!set.axioms.is_empty());
            assert_eq!(
                &set.digest_document[set.axioms_range.clone()],
                canonical(&super::axiom_values(&set)),
                "{fixture}"
            );
            let expected = format!(
                "{{\"axioms\":{},\"sources\":{}}}\n",
                canonical(&super::axiom_values(&set)),
                set.sources_text
            );
            assert_eq!(set.digest_document, expected, "{fixture}");
        }
    }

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
                stdout: golden_stdout(&root, "pass"),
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
                stdout: golden_stdout(&root, "fail"),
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

    /// The tier-3 delta, stored ids and hierarchy fingerprint come from the changed files only.
    /// Edits across two files must still match a cold run, output and state. A triple held by
    /// both files is a duplicate axiom, which a cold run refuses; the incremental run must refuse
    /// it the same way, and recover when the duplicate goes.
    #[test]
    fn edits_across_two_files_match_a_cold_run() {
        let root = repo_root().expect("qualified engines");
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let scratch = std::env::temp_dir().join(format!("erden-gate-two-{stamp}"));
        let pass = scratch.join("pass");
        let prov = scratch.join("prov");
        copy_fixture(&root.join("bench/latency/fixtures/pass"), &pass);
        let config = pass.join("erden.config.json");
        let text = fs::read_to_string(&config).unwrap();
        fs::write(
            &config,
            text.replace(
                "\"ontology\": [\"ontology.ttl\"]",
                "\"ontology\": [\"ontology.ttl\", \"extra.ttl\"]",
            ),
        )
        .unwrap();
        let extra = pass.join("extra.ttl");
        fs::write(
            &extra,
            "@prefix gate: <https://example.invalid/erden/latency-gate/pass#> .\n\
             @prefix owl: <http://www.w3.org/2002/07/owl#> .\n\
             @prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .\n\
             gate:Extra a owl:Class .\n\
             gate:Extra rdfs:subClassOf gate:Function .\n\
             gate:login gate:functionName \"extra\" .\n",
        )
        .unwrap();
        check_in(&pass, &prov).expect("cold pass");

        let ontology = pass.join("ontology.ttl");
        let steps: [(&Path, &str, &str); 6] = [
            // A literal in the second file.
            (&extra, "\"extra\" .", "\"second\" ."),
            // The second file repeats a declaration of the first: refused.
            (
                &extra,
                "gate:Extra a owl:Class .",
                "gate:Extra a owl:Class .\ngate:Module a owl:Class .",
            ),
            // The repeat goes again.
            (&extra, "gate:Module a owl:Class .\n", ""),
            // A subclass axiom moves: first added to the second file (refused, held twice)...
            (
                &extra,
                "gate:Extra a owl:Class .",
                "gate:Extra a owl:Class .\ngate:ExportedFunction rdfs:subClassOf gate:Function .",
            ),
            // ...then dropped from the first file.
            (&ontology, "    rdfs:subClassOf gate:Function .", "    ."),
            // The second file's subclass axiom changes its superclass.
            (
                &extra,
                "gate:Extra rdfs:subClassOf gate:Function .",
                "gate:Extra rdfs:subClassOf gate:Module .",
            ),
        ];
        for (step, (file, from, to)) in steps.into_iter().enumerate() {
            replace_once(file, from, to);
            let label = format!("two-{step}");
            let cold = scratch.join(format!("cold-{label}"));
            match (check_in(&pass, &prov), check_in(&pass, &cold)) {
                (Err(incremental), Err(full)) => {
                    assert_eq!(incremental.message, full.message, "refusal at step {step}");
                    assert_eq!(incremental.code, full.code, "refusal at step {step}");
                    continue;
                }
                (Ok(incremental), Ok(full)) => assert_output_eq(&incremental, &full),
                (incremental, full) => panic!(
                    "step {step}: incremental {:?} but cold {:?}",
                    incremental.err().map(|error| error.message),
                    full.err().map(|error| error.message)
                ),
            }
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
                "fileShas",
                "hierarchyFp",
                "closureAuthoritative",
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

    /// A class moves under another parent, so an individual leaves one shape's target and enters
    /// another's. Both shapes are validated again over their own focuses, not the whole data
    /// graph, and the report and the stored shape records are those of a cold run.
    #[test]
    fn a_moved_class_rechecks_lost_and_gained_focuses() {
        let root = repo_root().expect("qualified engines");
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let scratch = std::env::temp_dir().join(format!("erden-gate-moved-{stamp}"));
        let fail = scratch.join("fail");
        let prov = scratch.join("prov");
        copy_fixture(&root.join("bench/latency/fixtures/fail"), &fail);
        let ontology = fail.join("ontology.ttl");
        let mut text = fs::read_to_string(&ontology).unwrap();
        text.push_str(
            "gate:Helper a owl:Class ;\n    rdfs:subClassOf gate:Module .\ngate:util a gate:Helper .\n",
        );
        fs::write(&ontology, text).unwrap();
        check_in(&fail, &prov).expect("cold");
        let moves = [
            ("subClassOf gate:Module .", "subClassOf gate:Function ."),
            (
                "gate:Helper a owl:Class ;\n    rdfs:subClassOf gate:Function .",
                "gate:Helper a owl:Class ;\n    rdfs:subClassOf gate:Module .",
            ),
        ];
        for (step, (from, to)) in moves.into_iter().enumerate() {
            replace_once(&ontology, from, to);
            let moved = check_in(&fail, &prov).expect("moved class");
            let moved_trace = trace(&prov, FAIL_IRI);
            assert!(moved_trace.contains("tier=3"), "{moved_trace}");
            assert!(moved_trace.contains("shapes_fresh=2"), "{moved_trace}");
            assert!(!moved_trace.contains("focuses_recheck=0 "), "{moved_trace}");
            let cold = scratch.join(format!("cold-moved-{step}"));
            assert_output_eq(&moved, &check_in(&fail, &cold).expect("cold moved"));
            let state = |dir: &Path| -> serde_json::Value {
                let name = format!("{}.prov", sha256_hex(FAIL_IRI.as_bytes()));
                let text = fs::read_to_string(dir.join(name)).unwrap();
                serde_json::from_str(text.split_once('\n').unwrap().1).unwrap()
            };
            assert_eq!(
                state(&prov)["shapes"],
                state(&cold)["shapes"],
                "step {step}"
            );
        }
        let _ = fs::remove_dir_all(&scratch);
    }

    /// A shape whose target is outside the moved cone reads the moved class through `sh:class`
    /// on a value. The value leaves and re-enters that class, so the shape's finding for the
    /// focus that points at it appears and goes, as in a cold run.
    #[test]
    fn a_moved_value_class_rechecks_the_shape_that_reads_it() {
        let root = repo_root().expect("qualified engines");
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let scratch = std::env::temp_dir().join(format!("erden-gate-value-{stamp}"));
        let fail = scratch.join("fail");
        let prov = scratch.join("prov");
        copy_fixture(&root.join("bench/latency/fixtures/fail"), &fail);
        let ontology = fail.join("ontology.ttl");
        let mut text = fs::read_to_string(&ontology).unwrap();
        text.push_str(
            "gate:Other a owl:Class .\ngate:uses a owl:ObjectProperty .\n\
             gate:Helper a owl:Class ;\n    rdfs:subClassOf gate:Function .\n\
             gate:util a gate:Helper .\n\
             gate:auth gate:uses gate:util .\n",
        );
        fs::write(&ontology, text).unwrap();
        replace_once(
            &fail.join("shapes.ttl"),
            "gate:FunctionShape a sh:NodeShape",
            "gate:ModuleShape sh:property [\n        sh:path gate:uses ;\n        sh:class gate:Function ;\n        sh:message \"a module uses functions\"\n    ] .\n\ngate:FunctionShape a sh:NodeShape",
        );
        let first = check_in(&fail, &prov).expect("cold");
        let moves = [
            (
                "gate:Helper a owl:Class ;\n    rdfs:subClassOf gate:Function .",
                "gate:Helper a owl:Class ;\n    rdfs:subClassOf gate:Other .",
            ),
            (
                "gate:Helper a owl:Class ;\n    rdfs:subClassOf gate:Other .",
                "gate:Helper a owl:Class ;\n    rdfs:subClassOf gate:Function .",
            ),
        ];
        let mut outputs = Vec::new();
        for (step, (from, to)) in moves.into_iter().enumerate() {
            replace_once(&ontology, from, to);
            let moved = check_in(&fail, &prov).expect("moved class");
            let moved_trace = trace(&prov, FAIL_IRI);
            assert!(moved_trace.contains("tier=3"), "{moved_trace}");
            let cold = scratch.join(format!("cold-value-{step}"));
            assert_output_eq(&moved, &check_in(&fail, &cold).expect("cold moved"));
            let state = |dir: &Path| -> serde_json::Value {
                let name = format!("{}.prov", sha256_hex(FAIL_IRI.as_bytes()));
                let text = fs::read_to_string(dir.join(name)).unwrap();
                serde_json::from_str(text.split_once('\n').unwrap().1).unwrap()
            };
            assert_eq!(
                state(&prov)["shapes"],
                state(&cold)["shapes"],
                "step {step}"
            );
            outputs.push(moved);
        }
        // The move changed the report (the module's value stopped being a function), and the
        // move back restored it.
        assert_ne!(outputs[0].stdout, first.stdout);
        assert!(String::from_utf8_lossy(&outputs[0].stdout).contains("a module uses functions"));
        assert!(!String::from_utf8_lossy(&outputs[1].stdout).contains("a module uses functions"));
        let _ = fs::remove_dir_all(&scratch);
    }

    /// The closure maintains entailments but does not decide consistency or the reasoner's
    /// refusals. An edit that could make either differ must go to the reasoner, so the
    /// incremental result, refusal included, is the cold result.
    #[test]
    fn edits_the_reasoner_refuses_are_refused_incrementally() {
        let root = repo_root().expect("qualified engines");
        let cases: [(&str, &str, &str); 7] = [
            (
                "nothing-member",
                "gate:login a gate:ExportedFunction ;",
                "gate:login a gate:ExportedFunction, owl:Nothing ;",
            ),
            (
                "reserved-class",
                "gate:login a gate:ExportedFunction ;",
                "gate:login a gate:ExportedFunction, owl:Restriction ;",
            ),
            (
                "range-clash",
                "gate:functionName \"login\"",
                "gate:functionName \"abc\"^^xsd:integer",
            ),
            (
                "lang-on-string-range",
                "gate:functionName \"login\"",
                "gate:functionName \"login\"@en",
            ),
            (
                "nothing-subclass",
                "    rdfs:subClassOf gate:Function .",
                "    rdfs:subClassOf gate:Function, owl:Nothing .",
            ),
            (
                "bottom-property",
                "gate:login a gate:ExportedFunction ;",
                "gate:login a gate:ExportedFunction, owl:bottomObjectProperty ;",
            ),
            (
                "datatype-declaration",
                "gate:login a gate:ExportedFunction ;",
                "gate:Function a rdfs:Datatype .\ngate:login a gate:ExportedFunction ;",
            ),
        ];
        let show = |result: &Result<Output, Refusal>| match result {
            Ok(output) => format!(
                "code {} stdout {} stderr {}",
                output.code,
                sha256_hex(&output.stdout),
                sha256_hex(&output.stderr)
            ),
            Err(error) => format!("refused {} {}", error.code, error.message),
        };
        for (name, from, to) in cases {
            let stamp = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .expect("clock")
                .as_nanos();
            let scratch = std::env::temp_dir().join(format!("erden-gate-refuse-{name}-{stamp}"));
            let pass = scratch.join("pass");
            let prov = scratch.join("prov");
            copy_fixture(&root.join("bench/latency/fixtures/pass"), &pass);
            check_in(&pass, &prov).expect("cold pass");
            replace_once(&pass.join("ontology.ttl"), from, to);
            let incremental = check_in(&pass, &prov);
            let full = check_in(&pass, &scratch.join("cold"));
            assert_eq!(show(&incremental), show(&full), "{name}");
            let _ = fs::remove_dir_all(&scratch);
        }
    }

    /// Differential test: single-triple edits from a two-file pass project, each compared with a
    /// cold run, refusal included, and the stored state with the cold run's; then the edit is
    /// reverted and the report must be the base report again. `stride` keeps every `stride`-th
    /// addition; deletions of every base triple always run.
    fn differential(stride: usize) {
        use super::{OWL, RDF, RDFS, RDFS_DOMAIN, RDFS_RANGE, RDFS_SUBCLASS_OF, XSD};
        use crate::turtle::{Object as Term, RDF_TYPE, Triple as T};
        let root = repo_root().expect("qualified engines");
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let scratch = std::env::temp_dir().join(format!("erden-gate-diff-{stamp}"));
        let base = scratch.join("base");
        copy_fixture(&root.join("bench/latency/fixtures/pass"), &base);
        // One triple per line, so a deletion is a removed line.
        let mut blanks = 0;
        let parsed = crate::turtle::parse(
            &fs::read_to_string(base.join("ontology.ttl")).unwrap(),
            &mut blanks,
        )
        .expect("fixture");
        let line = |triple: &T| crate::turtle::ntriples(std::slice::from_ref(triple), "b").0;
        let first: Vec<String> = parsed.iter().map(line).collect();
        let g = |local: &str| format!("https://example.invalid/erden/latency-gate/pass#{local}");
        let iri = |text: String| Term::Iri(text);
        let extra_triples = [
            T {
                subject: iri(g("Extra")),
                predicate: RDF_TYPE.into(),
                object: iri(format!("{OWL}Class")),
            },
            T {
                subject: iri(g("Extra")),
                predicate: RDFS_SUBCLASS_OF.into(),
                object: iri(g("Function")),
            },
            T {
                subject: iri(g("helper")),
                predicate: RDF_TYPE.into(),
                object: iri(g("Extra")),
            },
            T {
                subject: iri(g("helper")),
                predicate: g("functionName"),
                object: Term::Literal {
                    lexical: "helper".into(),
                    datatype: format!("{XSD}string"),
                    language: None,
                },
            },
        ];
        let second: Vec<String> = extra_triples.iter().map(line).collect();
        let write = |dir: &Path, first: &[String], second: &[String]| {
            fs::write(dir.join("ontology.ttl"), first.concat()).unwrap();
            fs::write(dir.join("extra.ttl"), second.concat()).unwrap();
        };
        let config = base.join("erden.config.json");
        let text = fs::read_to_string(&config).unwrap();
        fs::write(
            &config,
            text.replace(
                "\"ontology\": [\"ontology.ttl\"]",
                "\"ontology\": [\"ontology.ttl\", \"extra.ttl\"]",
            ),
        )
        .unwrap();
        write(&base, &first, &second);
        let show = |result: &Result<Output, Refusal>| match result {
            Ok(output) => format!(
                "code {} stdout {} stderr {}",
                output.code,
                sha256_hex(&output.stdout),
                sha256_hex(&output.stderr)
            ),
            Err(error) => format!("refused {} {}", error.code, error.message),
        };
        let base_prov = scratch.join("base-prov");
        let base_out = check_in(&base, &base_prov);
        assert!(base_out.is_ok(), "base: {}", show(&base_out));
        let base_shown = show(&base_out);
        let dump_outputs = |case: usize,
                            kind: &str,
                            left: &Result<Output, Refusal>,
                            right: &Result<Output, Refusal>,
                            label: &str| {
            let Some(dump) = std::env::var_os("ERDEN_GATE_DIFF_DUMP") else {
                return;
            };
            let dump = std::path::PathBuf::from(dump);
            fs::create_dir_all(&dump).unwrap();
            if let (Ok(left), Ok(right)) = (left, right) {
                fs::write(dump.join(format!("{case}.{kind}.left.json")), &left.stdout).unwrap();
                fs::write(
                    dump.join(format!("{case}.{kind}.right.json")),
                    &right.stdout,
                )
                .unwrap();
                fs::write(dump.join(format!("{case}.{kind}.label")), label).unwrap();
            }
        };

        let subjects = [
            g("n1"),
            g("Function"),
            g("login"),
            g("calls"),
            g("functionName"),
            format!("{OWL}Thing"),
        ];
        let predicates = [
            RDF_TYPE.to_owned(),
            RDFS_SUBCLASS_OF.to_owned(),
            RDFS_DOMAIN.to_owned(),
            RDFS_RANGE.to_owned(),
            g("calls"),
            g("declares"),
            g("functionName"),
            g("moduleName"),
        ];
        let literal = |lexical: &str, datatype: String, language: Option<&str>| Term::Literal {
            lexical: lexical.into(),
            datatype,
            language: language.map(str::to_owned),
        };
        let objects = [
            iri(g("n2")),
            iri(g("Function")),
            iri(g("Module")),
            iri(g("checkToken")),
            iri(g("calls")),
            iri(format!("{OWL}Class")),
            iri(format!("{OWL}ObjectProperty")),
            iri(format!("{OWL}DatatypeProperty")),
            iri(format!("{OWL}NamedIndividual")),
            iri(format!("{OWL}Nothing")),
            iri(format!("{OWL}Thing")),
            iri(format!("{RDFS}Datatype")),
            iri(format!("{XSD}string")),
            literal("x", format!("{XSD}string"), None),
            literal("src/x", format!("{XSD}string"), None),
            literal("1", format!("{XSD}integer"), None),
            literal("x", format!("{RDF}langString"), Some("en")),
        ];
        // (label, first file, second file)
        let mut cases: Vec<(String, Vec<String>, Vec<String>)> = Vec::new();
        let mut index = 0usize;
        for subject in &subjects {
            for predicate in &predicates {
                for object in &objects {
                    index += 1;
                    if !index.is_multiple_of(stride) {
                        continue;
                    }
                    let added = line(&T {
                        subject: iri(subject.clone()),
                        predicate: predicate.clone(),
                        object: object.clone(),
                    });
                    let label = format!("add#{index} {}", added.trim_end());
                    if index.is_multiple_of(2) {
                        let mut more = second.clone();
                        more.push(added);
                        cases.push((label, first.clone(), more));
                    } else {
                        let mut more = first.clone();
                        more.push(added);
                        cases.push((label, more, second.clone()));
                    }
                }
            }
        }
        for at in 0..first.len() {
            let mut less = first.clone();
            let removed = less.remove(at);
            cases.push((format!("del {}", removed.trim_end()), less, second.clone()));
        }
        for at in 0..second.len() {
            let mut less = second.clone();
            let removed = less.remove(at);
            cases.push((format!("del {}", removed.trim_end()), first.clone(), less));
        }

        let name = |extension: &str| format!("{}.{extension}", sha256_hex(PASS_IRI.as_bytes()));
        let state = |dir: &Path| -> Option<serde_json::Value> {
            let text = fs::read_to_string(dir.join(name("prov"))).ok()?;
            serde_json::from_str(text.split_once('\n')?.1).ok()
        };
        let mut failures = Vec::new();
        for (case, (label, first_lines, second_lines)) in cases.iter().enumerate() {
            let project = scratch.join(format!("p{case}"));
            let prov = scratch.join(format!("prov{case}"));
            let cold = scratch.join(format!("cold{case}"));
            copy_fixture(&base, &project);
            fs::copy(
                base.join("erden.config.json"),
                project.join("erden.config.json"),
            )
            .unwrap();
            fs::create_dir_all(&prov).unwrap();
            for entry in fs::read_dir(&base_prov).unwrap() {
                let entry = entry.unwrap();
                fs::copy(entry.path(), prov.join(entry.file_name())).unwrap();
            }
            write(&project, first_lines, second_lines);
            let incremental = check_in(&project, &prov);
            let full = check_in(&project, &cold);
            if show(&incremental) != show(&full) {
                dump_outputs(case, "out", &incremental, &full, label);
                failures.push(format!(
                    "{label}: incremental [{}] cold [{}]",
                    show(&incremental),
                    show(&full)
                ));
            } else if full.is_ok() {
                for extension in ["nt", "request", "index"] {
                    if fs::read(prov.join(name(extension))).ok()
                        != fs::read(cold.join(name(extension))).ok()
                    {
                        failures.push(format!("{label}: .{extension} differs from cold"));
                    }
                }
                if let (Some(left), Some(right)) = (state(&prov), state(&cold)) {
                    for key in [
                        "ontologySha",
                        "fileShas",
                        "hierarchyFp",
                        "closureAuthoritative",
                        "shapes",
                    ] {
                        if left[key] != right[key] {
                            failures.push(format!("{label}: state {key} differs from cold"));
                        }
                    }
                    if left["answer"]["result"]["inferred"] != right["answer"]["result"]["inferred"]
                    {
                        failures.push(format!("{label}: stored inferences differ from cold"));
                        if let Some(dump) = std::env::var_os("ERDEN_GATE_DIFF_DUMP") {
                            let dump = std::path::PathBuf::from(dump);
                            fs::create_dir_all(&dump).unwrap();
                            fs::write(dump.join(format!("{case}.inc.json")), left.to_string())
                                .unwrap();
                            fs::write(dump.join(format!("{case}.cold.json")), right.to_string())
                                .unwrap();
                            fs::write(dump.join(format!("{case}.label")), label).unwrap();
                        }
                    }
                }
            }
            write(&project, &first, &second);
            let reverted = check_in(&project, &prov);
            if show(&reverted) != base_shown {
                dump_outputs(case, "revert", &reverted, &base_out, label);
                failures.push(format!(
                    "{label}: revert [{}] base [{base_shown}]",
                    show(&reverted)
                ));
            }
            let _ = fs::remove_dir_all(&project);
            let _ = fs::remove_dir_all(&prov);
            let _ = fs::remove_dir_all(&cold);
        }
        let _ = fs::remove_dir_all(&scratch);
        assert!(
            failures.is_empty(),
            "{} of {} cases differ:\n{}",
            failures.len(),
            cases.len(),
            failures.join("\n")
        );
    }

    /// Every addition in the enumeration, plus every deletion. Slow; run it on demand.
    #[test]
    #[ignore]
    fn differential_all_edits() {
        differential(1);
    }

    /// A stride through the enumeration that still reaches every predicate and object, plus
    /// every deletion.
    #[test]
    fn differential_sampled_edits() {
        differential(7);
    }

    /// Tier 1 decides a miss from the stamp header alone. A corrupt header is a miss that
    /// recomputes the same report; a header that still matches over a tampered body is refused
    /// by the digest check and recomputes too. Neither returns stored bytes.
    #[test]
    fn a_damaged_stamp_recomputes_the_same_report() {
        let root = repo_root().expect("qualified engines");
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let scratch = std::env::temp_dir().join(format!("erden-gate-stamp-{stamp}"));
        let pass = scratch.join("pass");
        let prov = scratch.join("prov");
        copy_fixture(&root.join("bench/latency/fixtures/pass"), &pass);
        let first = check_in(&pass, &prov).expect("cold pass");
        let again = check_in(&pass, &prov).expect("tier 1");
        assert_eq!(again.stdout, first.stdout);
        assert!(trace(&prov, PASS_IRI).contains("tier=1 signal=meta"));
        let stamp_file = prov.join(format!(
            "{}.stamp",
            sha256_hex(pass.to_string_lossy().as_bytes())
        ));
        let damage: [(&str, fn(&str) -> String); 3] = [
            ("corrupt header", |text| {
                let (digest, body) = text.split_once('\n').unwrap();
                let (_, rest) = body.split_once('\n').unwrap();
                format!("{digest}\n{{\"v\":2,broken\n{rest}")
            }),
            ("tampered report under a matching header", |text| {
                text.replacen("\"outcome\":\"passed\"", "\"outcome\":\"failed\"", 1)
            }),
            ("tampered code under a matching header", |text| {
                text.replacen("\"code\":0", "\"code\":1", 1)
            }),
        ];
        for (label, damage) in damage {
            check_in(&pass, &prov).expect("restamp");
            let text = fs::read_to_string(&stamp_file).unwrap();
            let damaged = damage(&text);
            assert_ne!(damaged, text, "{label}: damage applied");
            fs::write(&stamp_file, damaged).unwrap();
            let output = check_in(&pass, &prov).expect(label);
            assert_eq!(output.stdout, first.stdout, "{label}");
            assert_eq!(output.code, first.code, "{label}");
            let line = trace(&prov, PASS_IRI);
            assert!(!line.contains("signal=meta"), "{label}: {line}");
        }
        let _ = fs::remove_dir_all(&scratch);
    }

    fn cold_check(project: &Path, scratch: &Path, label: &str) -> Output {
        check_in(project, &scratch.join(format!("cold-{label}"))).expect(label)
    }

    /// Every warm check gives the report a cold check gives, through edits of the citations, of
    /// the cited file alone, and into and out of an inconsistency: a report that is not stored
    /// leaves no earlier report to replay.
    #[test]
    fn unstored_reports_leave_no_stale_replay() {
        let root = repo_root().expect("qualified engines");
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let scratch = std::env::temp_dir().join(format!("erden-gate-stale-{stamp}"));
        let project = scratch.join("project");
        let prov = scratch.join("prov");
        let fixture = root.join("native-gate/fixtures/projects/annotations");
        fs::create_dir_all(&project).unwrap();
        for name in [
            "erden.config.json",
            "erden.lock",
            "ontology.ttl",
            "shapes.ttl",
            "question.rq",
        ] {
            fs::copy(fixture.join(name), project.join(name)).unwrap();
        }
        let ontology = fs::read_to_string(project.join("ontology.ttl")).unwrap();
        let manifest = fs::read_to_string(project.join("erden.config.json")).unwrap();
        let mut cold_count = 0;
        let mut step = |label: &str, code: i32| {
            let warm = check_in(&project, &prov).expect(label);
            cold_count += 1;
            let cold =
                check_in(&project, &scratch.join(format!("cold-{cold_count}"))).expect(label);
            assert_output_eq(&warm, &cold);
            assert_eq!(warm.code, code, "{label}");
        };
        step("passing, no citations", 0);
        step("passing, unchanged", 0);
        let cited = format!(
            "{ontology}\n@prefix ev: <https://erden.sh/o/erden/evidence#> .\n\
             ev:sourcePath a owl:AnnotationProperty .\n\
             gate:readme ev:sourcePath \"docs/a.md\" .\n"
        );
        fs::write(project.join("ontology.ttl"), &cited).unwrap();
        fs::write(
            project.join("erden.config.json"),
            manifest.replacen("{", "{\"citationRoots\": {\"default\": \".\"},", 1),
        )
        .unwrap();
        step("a citation of a missing file", 1);
        step("the same, checked again", 1);
        fs::create_dir_all(project.join("docs")).unwrap();
        fs::write(project.join("docs/a.md"), "alpha\n").unwrap();
        step("the cited file created", 0);
        fs::write(project.join("docs/a.md"), "beta\n").unwrap();
        step("the cited file edited", 0);
        fs::remove_file(project.join("docs/a.md")).unwrap();
        step("the cited file removed", 1);
        fs::write(project.join("ontology.ttl"), &ontology).unwrap();
        fs::write(project.join("erden.config.json"), &manifest).unwrap();
        step("the citation removed", 0);
        step("the citation removed, checked again", 0);
        fs::write(
            project.join("ontology.ttl"),
            format!("{ontology}\ngate:Module owl:disjointWith gate:Function .\ngate:auth a gate:Function .\n"),
        )
        .unwrap();
        step("inconsistent", 1);
        fs::write(project.join("ontology.ttl"), &ontology).unwrap();
        step("consistent again", 0);
        fs::remove_dir_all(&scratch).unwrap();
    }

    /// A local layer is what its directory lists: adding, removing or renaming a file in it
    /// changes the report, and a warm check must give the cold check's report each time.
    #[test]
    fn layer_listing_changes_are_never_replayed() {
        let root = repo_root().expect("qualified engines");
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let scratch = std::env::temp_dir().join(format!("erden-gate-layers-{stamp}"));
        let project = scratch.join("project");
        let prov = scratch.join("prov");
        copy_fixture(&root.join("bench/latency/fixtures/pass"), &project);
        let lock = fs::read_to_string(project.join("erden.lock")).unwrap();
        fs::write(
            project.join("erden.lock"),
            format!("{lock}localLayers:\n  - dir: layer\n"),
        )
        .unwrap();
        let layer = project.join("layer");
        fs::create_dir_all(&layer).unwrap();
        let head = "@prefix gate: <https://example.invalid/erden/latency-gate/pass#> .\n";
        fs::write(
            layer.join("a.ttl"),
            format!("{head}gate:Layered a gate:Function ; gate:functionName \"layered\" .\n"),
        )
        .unwrap();
        let mut cold_count = 0;
        let mut step = |label: &str, code: i32| {
            let warm = check_in(&project, &prov).expect(label);
            cold_count += 1;
            let cold =
                check_in(&project, &scratch.join(format!("cold-{cold_count}"))).expect(label);
            assert_output_eq(&warm, &cold);
            assert_eq!(warm.code, code, "{label}");
        };
        step("one layer file", 0);
        step("one layer file, checked again", 0);
        fs::write(
            layer.join("b.ttl"),
            format!("{head}gate:bare a gate:Module .\n"),
        )
        .unwrap();
        step("a layer file with a module missing its properties", 1);
        step("the same, checked again", 1);
        fs::remove_file(layer.join("b.ttl")).unwrap();
        step("the failing file removed", 0);
        fs::write(
            layer.join("b.ttl"),
            format!("{head}gate:bare a gate:Module .\n"),
        )
        .unwrap();
        step("the failing file back", 1);
        fs::rename(layer.join("b.ttl"), layer.join("b.txt")).unwrap();
        step("the failing file renamed out of the listing", 0);
        fs::rename(layer.join("b.txt"), layer.join("c.ttl")).unwrap();
        step("renamed back into the listing", 1);
        fs::remove_dir_all(&scratch).unwrap();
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

    /// A golden report (bench/latency/golden, recorded on linux x64 glibc) as this target gives it: the same report,
    /// naming this target's pinned engines.
    fn golden_stdout(root: &Path, name: &str) -> Vec<u8> {
        const RECORDED_REASONER: &str =
            "sha256:56f645ac0ae61e286bcd5f204c28ed75728b90e54ce25ad9bcc75318605677cb";
        const RECORDED_SHACL: &str =
            "sha256:844b8a8035c4ee280e41dd430a3a20c27f9cced6963a59831bef1ecbbe4db33b";
        let path = root.join(format!("bench/latency/golden/{name}.stdout.json"));
        let text = fs::read_to_string(path).unwrap();
        assert!(text.contains(RECORDED_REASONER) && text.contains(RECORDED_SHACL));
        text.replace(RECORDED_REASONER, REASONER_PIN)
            .replace(RECORDED_SHACL, SHACL_PIN)
            .into_bytes()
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

#[cfg(test)]
mod engine_args {
    use super::{Args, Engines, RefusalKind, engines_beside_exe, parse_args, pins_ok_with_cache};
    use std::fs;
    use std::path::PathBuf;

    fn args(items: &[&str]) -> Vec<String> {
        items.iter().map(|item| (*item).to_owned()).collect()
    }

    #[test]
    fn check_takes_engine_paths_together_or_not_at_all() {
        match parse_args(&args(&["check", "p", "--offline", "--json"])) {
            Ok(Args::Check(dir, None)) => assert_eq!(dir, PathBuf::from("p")),
            _ => panic!("plain check"),
        }
        match parse_args(&args(&[
            "check",
            "p",
            "--json",
            "--reasoner",
            "/r/erden-reasoner",
            "--shacl",
            "/s/erden-shacl",
        ])) {
            Ok(Args::Check(_, Some(engines))) => {
                assert_eq!(engines.reasoner, PathBuf::from("/r/erden-reasoner"));
                assert_eq!(engines.shacl, PathBuf::from("/s/erden-shacl"));
            }
            _ => panic!("engine paths"),
        }
        for bad in [
            &["check", "p", "--json", "--reasoner", "/r"][..],
            &[
                "check",
                "p",
                "--json",
                "--reasoner",
                "relative",
                "--shacl",
                "/s",
            ],
            &["check", "p", "--json", "--shacl"],
            &["check", "p", "--json", "--shacl", "/a", "--shacl", "/b"],
        ] {
            let error = parse_args(&args(bad)).err().expect("refused");
            assert_eq!((error.code, error.kind), (2, RefusalKind::Usage), "{bad:?}");
        }
    }

    #[test]
    fn named_engines_are_held_to_the_compiled_pins() {
        let found = engines_beside_exe().expect("qualified engines");
        // The pin cache in the scratch directory, never the ambient ~/.cache/erden-native-gate.
        let scratch = std::env::temp_dir().join(format!("erden-gate-pins-{}", std::process::id()));
        fs::create_dir_all(&scratch).expect("scratch");
        let cache = scratch.join("cache");
        let pins_ok = |engines: &Engines| pins_ok_with_cache(engines, Some(&cache));
        pins_ok(&found).expect("the checkout's engines match the pins");
        // Warm: the second check reads the digests the first one cached there.
        pins_ok(&found).expect("the cached digests match the pins");
        assert_eq!(
            fs::read_dir(cache.join("erden-native-gate/v1/pins"))
                .expect("pin cache in the scratch directory")
                .count(),
            2
        );
        let missing = Engines {
            reasoner: scratch.join("absent"),
            shacl: found.shacl.clone(),
        };
        let error = pins_ok(&missing).err().expect("missing refused");
        assert_eq!((error.code, error.kind), (3, RefusalKind::Integrity));
        let flipped = scratch.join("erden-reasoner");
        let mut bytes = fs::read(&found.reasoner).expect("reasoner bytes");
        let last = bytes.len() - 1;
        bytes[last] ^= 1;
        fs::write(&flipped, &bytes).expect("flipped copy");
        let error = pins_ok(&Engines {
            reasoner: flipped,
            shacl: found.shacl.clone(),
        })
        .err()
        .expect("flipped refused");
        assert_eq!((error.code, error.kind), (3, RefusalKind::Integrity));
        // The engines in each other's place are refused too: each path is held to its own pin.
        let error = pins_ok(&Engines {
            reasoner: found.shacl.clone(),
            shacl: found.reasoner.clone(),
        })
        .err()
        .expect("swapped refused");
        assert_eq!(error.kind, RefusalKind::Integrity);
        let _ = fs::remove_dir_all(&scratch);
    }
}

/// Arbitrary and mutated inputs for every reader of project text: a panic aborts the release
/// build (`panic = "abort"`), so the CLI could not fall back to the full check. Each reader must
/// answer or refuse. `ERDEN_GATE_FUZZ_ITERATIONS` runs longer (default 3000 per reader).
#[cfg(test)]
mod fuzz {
    use std::fs;
    use std::panic::{AssertUnwindSafe, catch_unwind};
    use std::path::Path;

    use super::{InputFile, Project, check_lock, prepare_questions, repo_root, type_pattern};

    /// xorshift64*: deterministic, so a failure reproduces from its seed.
    struct Rng(u64);

    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 >> 12;
            self.0 ^= self.0 << 25;
            self.0 ^= self.0 >> 27;
            self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
        }

        fn below(&mut self, bound: usize) -> usize {
            if bound == 0 {
                0
            } else {
                (self.next() % bound as u64) as usize
            }
        }
    }

    const PIECES: &[&str] = &[
        "<",
        ">",
        "\"",
        "\"\"\"",
        "'",
        "'''",
        "\\",
        "\\u",
        "\\U0001F600",
        "#",
        "@",
        "^^",
        "_:",
        ":",
        ".",
        ";",
        ",",
        "[",
        "]",
        "(",
        ")",
        "{",
        "}",
        "?x",
        "a",
        "é",
        "€",
        "𐍈",
        "\n",
        "\r",
        "\t",
        " ",
        "\u{feff}",
        "\0",
        "@prefix",
        "PREFIX",
        "@base",
        "<http://",
        "true",
        "1.5e",
        "# @expect rows == ",
        "# @ask ",
        "SELECT",
        "WHERE",
        "<rdf:",
        "<?xml",
        "</",
        "/>",
        "=\"",
        "&amp;",
        "&#x",
        "localLayers:",
        "  - dir: ",
    ];

    fn mutate(rng: &mut Rng, seed: &str) -> String {
        let mut text: Vec<char> = seed.chars().collect();
        for _ in 0..=rng.below(6) {
            match rng.below(5) {
                0 => {
                    let at = rng.below(text.len() + 1);
                    text.truncate(at);
                }
                1 => {
                    let at = rng.below(text.len() + 1);
                    let piece: Vec<char> = PIECES[rng.below(PIECES.len())].chars().collect();
                    text.splice(at..at, piece);
                }
                2 if !text.is_empty() => {
                    let from = rng.below(text.len());
                    let to = (from + rng.below(16)).min(text.len());
                    text.drain(from..to);
                }
                3 => {
                    let at = rng.below(text.len() + 1);
                    let c = char::from_u32(rng.below(0x11_0000) as u32).unwrap_or('\u{fffd}');
                    text.insert(at, c);
                }
                _ if !text.is_empty() => {
                    let from = rng.below(text.len());
                    let to = (from + rng.below(64)).min(text.len());
                    let copy: Vec<char> = text[from..to].to_vec();
                    let at = rng.below(text.len() + 1);
                    text.splice(at..at, copy);
                }
                _ => {}
            }
        }
        text.into_iter().collect()
    }

    fn seeds(root: &Path, extensions: &[&str]) -> Vec<String> {
        let mut found = Vec::new();
        let mut pending = vec![
            root.join("native-gate/fixtures"),
            root.join("bench/latency/fixtures"),
            root.join("examples"),
        ];
        while let Some(dir) = pending.pop() {
            let Ok(entries) = fs::read_dir(&dir) else {
                continue;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_dir() {
                    pending.push(path);
                } else if extensions
                    .iter()
                    .any(|extension| path.extension().is_some_and(|found| found == *extension))
                    && let Ok(text) = fs::read_to_string(&path)
                {
                    found.push(text);
                }
            }
        }
        found.sort();
        found.push(String::new());
        found
    }

    fn iterations() -> usize {
        std::env::var("ERDEN_GATE_FUZZ_ITERATIONS")
            .ok()
            .and_then(|value| value.parse().ok())
            .unwrap_or(3000)
    }

    /// Run `reader` on mutated seeds; panic with the reproducing input when it panics.
    fn run(name: &str, seeds: &[String], reader: impl Fn(&str)) {
        let mut rng = Rng(0x9E37_79B9_7F4A_7C15 ^ name.len() as u64);
        let quiet = std::panic::take_hook();
        std::panic::set_hook(Box::new(|_| {}));
        let mut failure = None;
        for round in 0..iterations() {
            let input = if round % 10 == 9 {
                (0..rng.below(64))
                    .map(|_| PIECES[rng.below(PIECES.len())])
                    .collect::<String>()
            } else {
                let pick = rng.below(seeds.len());
                mutate(&mut rng, &seeds[pick])
            };
            if catch_unwind(AssertUnwindSafe(|| reader(&input))).is_err() {
                failure = Some(input);
                break;
            }
        }
        std::panic::set_hook(quiet);
        if let Some(input) = failure {
            panic!("{name} panicked on {input:?}");
        }
    }

    fn project_with_question(text: &str) -> Project {
        Project {
            canonical_iri: "https://example.invalid/fuzz".to_owned(),
            alias: "@example/fuzz".to_owned(),
            title: serde_json::Value::Null,
            owned: vec!["https://example.invalid/fuzz#".to_owned()],
            ontology_files: Vec::new(),
            shapes_files: Vec::new(),
            question_files: vec![InputFile {
                name: "question.rq".to_owned(),
                bytes: text.as_bytes().to_vec(),
                sha: String::new(),
            }],
            manifest: Vec::new(),
            lock: Vec::new(),
            root: "/var/empty/fuzz".to_owned(),
            citation_roots: std::collections::BTreeMap::new(),
            layer_files: 0,
            outside_report: false,
        }
    }

    #[test]
    fn question_readers_never_panic() {
        let root = repo_root().expect("repo root");
        let seeds = seeds(&root, &["rq"]);
        run("type_pattern", &seeds, |text| {
            let _ = type_pattern(text);
        });
        run("prepare_questions", &seeds, |text| {
            let _ = prepare_questions(&project_with_question(text));
        });
        // The lone `<` and the cut-off IRI ending in a multibyte character that once panicked.
        assert!(type_pattern("SELECT ?x WHERE { ?x a <").is_err());
        assert!(type_pattern("SELECT ?x WHERE { ?x a <http://example.invalid/é").is_err());
        // Syntax errors to the check: a prefix name that starts with a digit, a form feed.
        assert!(
            type_pattern("PREFIX 1: <https://example.invalid/> SELECT ?x WHERE { ?x a 1:Absent }")
                .is_err()
        );
        assert!(type_pattern("SELECT\u{c}?x WHERE { ?x a <urn:C> . }").is_err());
        assert_eq!(
            type_pattern("PREFIX ex: <https://example.invalid/> SELECT DISTINCT * { ?x a ex:C }")
                .ok()
                .as_deref(),
            Some("https://example.invalid/C")
        );
    }

    /// The gate's parser and the check's (oxigraph, run by node as the check runs it) accept and
    /// reject the same questions: edge cases of prefix names, local names, variables, IRIs and
    /// whitespace, and mutated fixture questions. So the gate never passes a query the check
    /// rejects as a query error, and every question the gate reads as a type pattern, the check
    /// parses.
    #[test]
    fn questions_the_gate_reads_the_check_parses() {
        let root = repo_root().expect("repo root");
        let prefixes = [
            "", "a", "A1", "ex", "1", "1a", "_a", "a_b", "a-b", "a-", "-a", "a.b", "é", "%41",
        ];
        let locals = [
            "", "a", "1", "1a", "_a", "a.b", "a.", ".a", "-a", "a-", "a_b", "%41", "a%2", "é",
            "a:b", "a\\-b", "a~b", "a#b", "Absent",
        ];
        let iris = [
            "https://example.invalid/",
            "https://example.invalid/#",
            "https://example.invalid/a#b#c",
            "urn:x",
            "1urn:x",
            "a+b.c-d:x",
            "/rel:x",
            "rel",
            "http://h:80/",
            "http://h:x/",
            "http://u@h/",
            "http://[::1]/",
            "http://h/%zz",
            "http://h/%4",
            "http://h/%41",
            "http://h/a b",
            "http://h/é",
            "http://h/a|b",
            "http://h/a^b",
            "http://h/a`b",
            "http://h/a\\b",
            "http://h/a{b",
            "mailto:a@b",
            "http:",
            "http://",
            "http:///x",
            "x:",
            "http://h:/",
            "tag:a,b:c",
            "http://h/~a!$&'()*+,;=:@",
            "http://h/a?b?c",
            "http://h/a#b?c",
        ];
        let variables = [
            "?x",
            "$x",
            "?1",
            "?_",
            "?a_b",
            "?é",
            "?a-b",
            "?",
            "?x.",
            "?\u{10000}",
            "?\u{fffd}",
        ];
        let mut candidates: Vec<String> = Vec::new();
        for prefix in prefixes {
            for local in locals {
                for iri in iris {
                    candidates.push(format!(
                        "PREFIX {prefix}: <{iri}>\nSELECT ?x WHERE {{ ?x a {prefix}:{local} }}\n"
                    ));
                }
            }
        }
        for iri in iris {
            for variable in variables {
                candidates.push(format!(
                    "SELECT {variable} WHERE {{ {variable} a <{iri}> . }}"
                ));
                candidates.push(format!(
                    "PREFIX rdf: <http://www.w3.org/1999/02/22-rdf-syntax-ns#>\n\
                     select distinct * {{ {variable} rdf:type <{iri}> }}"
                ));
            }
        }
        for space in [
            " ", "\t", "\n", "\r", "\r\n", "\u{b}", "\u{c}", "\u{a0}", "\u{85}", "\u{2028}",
            "\u{3000}", "\u{feff}", "#c\n", "#c\r",
        ] {
            candidates.push(format!(
                "SELECT{space}?x{space}WHERE{space}{{{space}?x{space}a{space}<urn:C>{space}.{space}}}"
            ));
            candidates.push(format!(
                "PREFIX{space}ex:{space}<urn:x:>{space}SELECT * {{ ?x a ex:C }}"
            ));
        }
        for text in [
            "\u{10000}",
            "\u{fffd}",
            "\u{ffff}",
            "\u{e000}",
            "\u{d7ff}",
            "\u{effff}",
        ] {
            candidates.push(format!(
                "SELECT ?x WHERE {{ ?x a <https://example.invalid/{text}> }}"
            ));
            candidates.push(format!(
                "PREFIX ex: <https://example.invalid/> SELECT ?x WHERE {{ ?x a ex:{text} }}"
            ));
            candidates.push(format!(
                "PREFIX {text}: <urn:x:> SELECT ?x WHERE {{ ?x a {text}:C }}"
            ));
        }
        let seeds = seeds(&root, &["rq"]);
        let mut rng = Rng(0x51A7_C0DE);
        for _ in 0..iterations() * 5 {
            let pick = rng.below(seeds.len());
            candidates.push(mutate(&mut rng, &seeds[pick]));
        }
        let read = candidates
            .iter()
            .filter(|text| type_pattern(text).is_ok())
            .count();
        assert!(read > 100, "too few questions read: {read}");
        let accepted = &candidates;
        let script = r#"
            const { Store } = await import('oxigraph');
            const queries = JSON.parse(require('node:fs').readFileSync(0, 'utf8'));
            const store = new Store();
            const verdicts = queries.map((query) => {
                try {
                    store.query(query, { results_format: 'application/sparql-results+json' });
                    return null;
                } catch (error) {
                    return String(error);
                }
            });
            process.stdout.write(JSON.stringify(verdicts));
        "#;
        let mut child = std::process::Command::new("node")
            .args(["--input-type=commonjs", "-e"])
            .arg(format!("(async () => {{ {script} }})().catch((e) => {{ console.error(e); process.exit(2); }});"))
            .current_dir(root.join("packages/ontology"))
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .spawn()
            .expect("node runs the check's query parser");
        {
            use std::io::Write as _;
            let mut stdin = child.stdin.take().expect("stdin");
            stdin
                .write_all(serde_json::to_string(&accepted).unwrap().as_bytes())
                .unwrap();
        }
        let output = child.wait_with_output().expect("node");
        assert!(output.status.success(), "node failed");
        let verdicts: Vec<Option<String>> = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(verdicts.len(), accepted.len());
        let differ: Vec<String> = accepted
            .iter()
            .zip(&verdicts)
            .filter_map(|(query, verdict)| {
                let gate = spargebra::SparqlParser::new().parse_query(query).is_ok();
                if gate == verdict.is_none() {
                    return None;
                }
                assert!(
                    verdict.is_none() || type_pattern(query).is_err(),
                    "the gate reads a query the check rejects: {query:?}"
                );
                Some(format!("{query:?}: gate {gate}, check {verdict:?}"))
            })
            .collect();
        assert!(
            differ.is_empty(),
            "the parsers disagree:\n{}",
            differ.join("\n")
        );
    }

    #[test]
    fn turtle_readers_never_panic() {
        let root = repo_root().expect("repo root");
        let seeds = seeds(&root, &["ttl"]);
        run("turtle::parse_with", &seeds, |text| {
            let mut blanks = 0;
            let _ = crate::turtle::parse_with(
                text,
                crate::turtle::Options {
                    base: Some("https://example.invalid/fuzz"),
                    labels: crate::turtle::Labels::Counter(&mut blanks),
                },
            );
        });
        run("turtle::locate", &seeds, |text| {
            let _ = crate::turtle::locate(
                text,
                crate::turtle::Options {
                    base: Some("https://example.invalid/fuzz"),
                    labels: crate::turtle::Labels::Source(""),
                },
            );
        });
        run("graph_hash", &seeds, |text| {
            if let Ok(triples) = crate::turtle::parse(text, &mut 0) {
                let _ = crate::turtle::graph_hash(&triples);
                let _ = crate::shacl_support::find(&triples);
            }
        });
    }

    #[test]
    fn rdfxml_and_lock_readers_never_panic() {
        let root = repo_root().expect("repo root");
        let mut xml = seeds(&root, &["rdf", "owl"]);
        xml.push(
            r##"<?xml version="1.0"?>
<rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"
         xmlns:rdfs="http://www.w3.org/2000/01/rdf-schema#"
         xmlns:owl="http://www.w3.org/2002/07/owl#" xml:base="https://example.invalid/fuzz">
  <owl:Class rdf:about="#A"><rdfs:subClassOf rdf:resource="#B"/>
    <rdfs:label xml:lang="en">A &amp; b</rdfs:label></owl:Class>
  <rdf:Description rdf:nodeID="n1"><rdfs:comment rdf:datatype="http://www.w3.org/2001/XMLSchema#string">x</rdfs:comment></rdf:Description>
  <owl:Class rdf:ID="C"><owl:equivalentClass rdf:parseType="Resource"><rdf:type rdf:resource="http://www.w3.org/2002/07/owl#Restriction"/></owl:equivalentClass></owl:Class>
</rdf:RDF>
"##
            .to_owned(),
        );
        run("rdfxml::parse", &xml, |text| {
            let _ = crate::rdfxml::parse(text, &mut 0);
        });
        let locks = seeds(&root, &["lock"]);
        run("check_lock", &locks, |text| {
            let _ = check_lock(text, "https://example.invalid/fuzz", "@example/fuzz");
        });
    }
}

/// Nesting a million levels deep, for every reader and the whole check: each must refuse, not
/// overflow its stack (a release build aborts on that, whatever the panic strategy). The fuzz
/// tests do not build such inputs, so they are built here. Test threads have 2 MiB of stack, a
/// quarter of the binary's main thread.
#[cfg(test)]
mod deep {
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};

    use super::{check_in, repo_root, type_pattern};

    const DEPTH: usize = 1_000_000;

    fn turtle_cases(depth: usize) -> Vec<(&'static str, String)> {
        vec![
            (
                "property lists as objects",
                format!(
                    "<urn:s> <urn:p> {}<urn:o>{} .\n",
                    "[ <urn:p> ".repeat(depth),
                    " ]".repeat(depth)
                ),
            ),
            (
                "collections",
                format!(
                    "<urn:s> <urn:p> {}{} .\n",
                    "( ".repeat(depth),
                    ")".repeat(depth)
                ),
            ),
            (
                "property lists as subjects",
                format!(
                    "{}<urn:o>{} <urn:p> <urn:o> .\n",
                    "[ <urn:p> ".repeat(depth),
                    " ]".repeat(depth)
                ),
            ),
            (
                "property lists in collections",
                format!(
                    "<urn:s> <urn:p> {}<urn:o>{} .\n",
                    "( [ <urn:p> ".repeat(depth),
                    " ] )".repeat(depth)
                ),
            ),
        ]
    }

    #[test]
    fn the_turtle_reader_refuses_deep_nesting() {
        for (name, text) in turtle_cases(DEPTH) {
            assert!(crate::turtle::parse(&text, &mut 0).is_err(), "{name}");
            let options = crate::turtle::Options {
                base: None,
                labels: crate::turtle::Labels::Located("p_"),
            };
            assert!(crate::turtle::locate(&text, options).is_err(), "{name}");
        }
        // Up to the limit, the reader reads, within a test thread's stack.
        // (A property list in a collection is two levels.)
        let depth = crate::turtle::MAX_NESTING as usize / 2;
        for (name, text) in turtle_cases(depth) {
            let triples = crate::turtle::parse(&text, &mut 0)
                .unwrap_or_else(|error| panic!("{name} at depth {depth}: {}", error.message));
            let _ = crate::turtle::graph_hash(&triples);
            let _ = crate::shacl_support::find(&triples);
        }
    }

    #[test]
    fn the_question_reader_refuses_deep_nesting() {
        for open in ["{", "(", "["] {
            let close = match open {
                "{" => "}",
                "(" => ")",
                _ => "]",
            };
            let text = format!(
                "SELECT ?x WHERE {} ?x a <urn:C> {}",
                open.repeat(DEPTH),
                close.repeat(DEPTH)
            );
            assert!(type_pattern(&text).is_err(), "{open}");
        }
        let filter = format!(
            "SELECT ?x WHERE {{ ?x a <urn:C> FILTER({}1{}) }}",
            "(".repeat(DEPTH),
            ")".repeat(DEPTH)
        );
        assert!(type_pattern(&filter).is_err());
    }

    /// The whole check on a project whose ontology, shapes or question nests a million deep.
    #[test]
    fn the_check_refuses_deeply_nested_projects() {
        let root = repo_root().expect("qualified engines");
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let scratch = std::env::temp_dir().join(format!("erden-gate-deep-{stamp}"));
        let deep_turtle = format!(
            "\n<urn:s> <urn:p> {}<urn:o>{} .\n",
            "[ <urn:p> ".repeat(DEPTH),
            " ]".repeat(DEPTH)
        );
        for (index, file) in ["ontology.ttl", "shapes.ttl", "question.rq"]
            .iter()
            .enumerate()
        {
            let project = scratch.join(format!("p{index}"));
            fs::create_dir_all(&project).unwrap();
            for name in [
                "erden.config.json",
                "erden.lock",
                "ontology.ttl",
                "shapes.ttl",
                "question.rq",
            ] {
                fs::copy(
                    root.join("bench/latency/fixtures/pass").join(name),
                    project.join(name),
                )
                .unwrap();
            }
            let path = project.join(file);
            let mut text = fs::read_to_string(&path).unwrap();
            if *file == "question.rq" {
                text = text.replacen("WHERE {", &format!("WHERE {}", "{".repeat(DEPTH)), 1);
                text.push_str(&"}".repeat(DEPTH));
            } else {
                text.push_str(&deep_turtle);
            }
            fs::write(&path, text).unwrap();
            assert!(
                check_in(&project, &scratch.join(format!("prov{index}"))).is_err(),
                "{file}"
            );
        }
        fs::remove_dir_all(&scratch).unwrap();
    }
}
