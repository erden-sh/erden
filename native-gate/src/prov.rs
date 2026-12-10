//! Provenance for one project, stored beside the result and integrity-checked.
//!
//! A content hash only detects that a file changed. What may be reused is the part of the
//! entailment graph whose premises did not. The document records which asserted triples came
//! from which file, which inferred triples were justified by which premise triples (one support,
//! which is all `erden-reasoner` emits), and which SHACL shapes read which paths and focus nodes.
//!
//! The stored bytes are `sha256-hex` of the canonical JSON, a newline, then that JSON. A mismatch,
//! a pin mismatch, or a missing field drops the document and the gate recomputes from scratch.

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::canonical::{canonical, sha256_hex};

pub struct Prov {
    pub value: Value,
}

pub fn load(dir: &Path, iri: &str, reasoner_pin: &str, shacl_pin: &str) -> Option<Prov> {
    let mut value = if crate::binstate::enabled() {
        crate::binstate::load_prov(dir, iri)?
    } else {
        load_json(dir, iri)?
    };
    if !value["asserted"].is_array() {
        value["asserted"] = Value::Array(crate::slice::load_asserted(dir, iri)?);
    }
    if value["v"] != 1
        || value["reasonerPin"] != reasoner_pin
        || value["shaclPin"] != shacl_pin
        || value["canonicalIri"] != iri
        || !value["ontologySha"].is_string()
        || !value["shapesSha"].is_string()
        || !value["questionSha"].is_string()
        || !value["manifestSha"].is_string()
        || !value["lockSha"].is_string()
        || !value["owned"].is_array()
        || !value["asserted"].is_array()
        || !value["answer"].is_object()
        || !value["inferences"].is_array()
        || !value["shapes"].is_array()
    {
        return None;
    }
    let asserted = value["asserted"].as_array()?;
    if asserted.iter().any(|item| {
        !item["file"].is_string() || !item["triple"].is_object() || !item["triple"]["p"].is_string()
    }) {
        return None;
    }
    let inferences = value["inferences"].as_array()?;
    if inferences.iter().any(|item| {
        !item["predicate"].is_string()
            || (!item["premiseTriples"].is_array() && !item["premiseTriples"].is_null())
    }) {
        return None;
    }
    let shapes = value["shapes"].as_array()?;
    if shapes.iter().any(|item| {
        !item["shape"].is_string()
            || !item["findings"].is_array()
            || !item["fired"].is_boolean()
            || (!item["paths"].is_array() && !item["paths"].is_null())
            || !item["focus"].is_array()
    }) {
        return None;
    }
    Some(Prov { value })
}

fn load_json(dir: &Path, iri: &str) -> Option<Value> {
    let text = fs::read_to_string(path(dir, iri)).ok()?;
    let (digest, body) = text.split_once('\n')?;
    if sha256_hex(body.as_bytes()) != digest {
        return None;
    }
    serde_json::from_str(body).ok()
}

pub fn save(dir: &Path, iri: &str, value: &Value) {
    if crate::binstate::enabled() {
        crate::binstate::save_prov(dir, iri, value);
        return;
    }
    let body = canonical(value);
    let digest = sha256_hex(body.as_bytes());
    let file = path(dir, iri);
    if fs::create_dir_all(dir).is_err() {
        return;
    }
    let tmp = file.with_extension("prov.tmp");
    if fs::write(&tmp, format!("{digest}\n{body}")).is_err() {
        return;
    }
    if fs::rename(&tmp, &file).is_err() {
        let _ = fs::remove_file(&tmp);
    }
}

pub fn write_trace(dir: &Path, iri: &str, line: &str) {
    if fs::create_dir_all(dir).is_err() {
        return;
    }
    let _ = fs::write(path(dir, iri).with_extension("trace"), format!("{line}\n"));
}

fn path(dir: &Path, iri: &str) -> PathBuf {
    dir.join(format!("{}.prov", sha256_hex(iri.as_bytes())))
}
