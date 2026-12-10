//! Per-file provenance slices and the small index a one-file edit reads.
//!
//! The full provenance document stays the source of inferences and shapes. Asserted triples live
//! in an N-Triples sidecar, one group per source file, so loading them is a line scan. The index
//! is the file hashes and normalized-graph fingerprints. A comment reads the index, the changed
//! file, and the previous request text. It does not parse the inference document.

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::canonical::sha256_hex;
use crate::turtle::{Object, Triple, ntriples};

pub struct FileMark {
    pub name: String,
    pub sha: String,
    pub triples: String,
}

pub struct Index {
    pub iri: String,
    pub reasoner_pin: String,
    pub shacl_pin: String,
    pub source_digest: String,
    pub input_digest: String,
    pub request_id: String,
    pub question_sha: String,
    pub manifest_sha: String,
    pub lock_sha: String,
    pub reported_shapes: u64,
    pub inferences: u64,
    pub ontology: Vec<FileMark>,
    pub shapes: Vec<FileMark>,
}

pub fn fingerprint(triples: &[Triple]) -> String {
    let (text, _) = ntriples(triples, "b");
    let mut lines: Vec<&str> = text.lines().filter(|line| !line.is_empty()).collect();
    lines.sort_unstable();
    sha256_hex(lines.join("\n").as_bytes())
}

pub fn save_index(dir: &Path, index: &Index) {
    let value = json!({
        "v": 1,
        "iri": index.iri,
        "reasonerPin": index.reasoner_pin,
        "shaclPin": index.shacl_pin,
        "sourceDigest": index.source_digest,
        "inputDigest": index.input_digest,
        "requestId": index.request_id,
        "questionSha": index.question_sha,
        "manifestSha": index.manifest_sha,
        "lockSha": index.lock_sha,
        "reportedShapes": index.reported_shapes,
        "inferences": index.inferences,
        "ontology": marks(&index.ontology),
        "shapes": marks(&index.shapes),
    });
    write_hashed(
        &path(dir, &index.iri, "index"),
        &crate::canonical::canonical(&value),
    );
}

pub fn load_index(dir: &Path, iri: &str) -> Option<Index> {
    let value: Value = serde_json::from_str(&read_hashed(&path(dir, iri, "index"))?).ok()?;
    if value["v"] != 1 || value["iri"] != iri {
        return None;
    }
    Some(Index {
        iri: iri.to_owned(),
        reasoner_pin: value["reasonerPin"].as_str()?.to_owned(),
        shacl_pin: value["shaclPin"].as_str()?.to_owned(),
        source_digest: value["sourceDigest"].as_str()?.to_owned(),
        input_digest: value["inputDigest"].as_str()?.to_owned(),
        request_id: value["requestId"].as_str()?.to_owned(),
        question_sha: value["questionSha"].as_str()?.to_owned(),
        manifest_sha: value["manifestSha"].as_str()?.to_owned(),
        lock_sha: value["lockSha"].as_str()?.to_owned(),
        reported_shapes: value["reportedShapes"].as_u64()?,
        inferences: value["inferences"].as_u64()?,
        ontology: read_marks(value["ontology"].as_array()?)?,
        shapes: read_marks(value["shapes"].as_array()?)?,
    })
}

pub fn save_request(dir: &Path, iri: &str, body: &str) {
    write_hashed(&path(dir, iri, "request"), body);
}

pub fn load_request(dir: &Path, iri: &str) -> Option<String> {
    read_hashed(&path(dir, iri, "request"))
}

pub fn save_asserted(dir: &Path, iri: &str, tagged: &[(String, Triple)], ids: &[String]) {
    let mut body = String::new();
    let mut current = "";
    for (index, (file, triple)) in tagged.iter().enumerate() {
        if file != current {
            body.push_str("FILE ");
            body.push_str(file);
            body.push('\n');
            current = file;
        }
        if let Some(id) = ids.get(index) {
            body.push_str("ID ");
            body.push_str(id);
            body.push('\n');
        }
        let (text, _) = ntriples(std::slice::from_ref(triple), "b");
        body.push_str(&text);
    }
    write_hashed(&path(dir, iri, "nt"), &body);
}

pub fn load_asserted(dir: &Path, iri: &str) -> Option<Vec<Value>> {
    let text = read_hashed(&path(dir, iri, "nt"))?;
    let mut file = String::new();
    let mut pending_id = String::new();
    let mut items = Vec::new();
    for line in text.lines() {
        if let Some(name) = line.strip_prefix("FILE ") {
            file = name.to_owned();
            continue;
        }
        if let Some(id) = line.strip_prefix("ID ") {
            pending_id = id.to_owned();
            continue;
        }
        if line.is_empty() {
            continue;
        }
        let triple = parse_line(line)?;
        let id = std::mem::take(&mut pending_id);
        items.push(json!({
            "file": file,
            "id": id,
            "triple": {
                "s": term_spo(&triple.subject),
                "p": triple.predicate,
                "o": term_spo(&triple.object),
            },
        }));
    }
    Some(items)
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

fn marks(files: &[FileMark]) -> Vec<Value> {
    files
        .iter()
        .map(|file| {
            json!({
                "name": file.name,
                "sha": file.sha,
                "triples": file.triples,
            })
        })
        .collect()
}

fn read_marks(items: &[Value]) -> Option<Vec<FileMark>> {
    let mut files = Vec::new();
    for item in items {
        files.push(FileMark {
            name: item["name"].as_str()?.to_owned(),
            sha: item["sha"].as_str()?.to_owned(),
            triples: item["triples"].as_str()?.to_owned(),
        });
    }
    Some(files)
}

fn parse_line(line: &str) -> Option<Triple> {
    let line = line.trim().strip_suffix('.')?.trim_end();
    let (subject, rest) = take_term(line)?;
    let (predicate, rest) = take_term(rest.trim_start())?;
    let (object, rest) = take_term(rest.trim_start())?;
    if !rest.trim().is_empty() {
        return None;
    }
    Some(Triple {
        subject: parse_term(subject)?,
        predicate: iri_body(predicate)?.to_owned(),
        object: parse_term(object)?,
    })
}

fn parse_term(text: &str) -> Option<Object> {
    if text.starts_with('<') {
        return Some(Object::Iri(iri_body(text)?.to_owned()));
    }
    let (lexical, rest) = quoted(text)?;
    if rest.is_empty() {
        return Some(Object::Literal {
            lexical,
            datatype: "http://www.w3.org/2001/XMLSchema#string".to_owned(),
            language: None,
        });
    }
    if let Some(language) = rest.strip_prefix('@') {
        return Some(Object::Literal {
            lexical,
            datatype: "http://www.w3.org/1999/02/22-rdf-syntax-ns#langString".to_owned(),
            language: Some(language.to_owned()),
        });
    }
    let datatype = rest.strip_prefix("^^")?;
    Some(Object::Literal {
        lexical,
        datatype: iri_body(datatype)?.to_owned(),
        language: None,
    })
}

fn quoted(text: &str) -> Option<(String, &str)> {
    if !text.starts_with('"') {
        return None;
    }
    let bytes = text.as_bytes();
    let mut index = 1;
    let mut lexical = String::new();
    while index < bytes.len() {
        match bytes[index] {
            b'\\' => {
                let next = *bytes.get(index + 1)?;
                lexical.push(match next {
                    b'"' => '"',
                    b'\\' => '\\',
                    b'n' => '\n',
                    b'r' => '\r',
                    b't' => '\t',
                    _ => return None,
                });
                index += 2;
            }
            b'"' => return Some((lexical, &text[index + 1..])),
            byte => {
                lexical.push(byte as char);
                index += 1;
            }
        }
    }
    None
}

fn iri_body(text: &str) -> Option<&str> {
    text.strip_prefix('<')?.strip_suffix('>')
}

fn take_term(input: &str) -> Option<(&str, &str)> {
    let bytes = input.as_bytes();
    if bytes.first() == Some(&b'<') {
        let end = input.find('>')?;
        return Some((&input[..=end], &input[end + 1..]));
    }
    if bytes.first() == Some(&b'"') {
        let mut index = 1;
        while index < bytes.len() {
            if bytes[index] == b'\\' {
                index += 2;
                continue;
            }
            if bytes[index] == b'"' {
                let mut end = index + 1;
                if bytes.get(end) == Some(&b'@') {
                    end = input[end..]
                        .find(char::is_whitespace)
                        .map_or(input.len(), |at| end + at);
                } else if input[end..].starts_with("^^") {
                    let iri_at = end + 2;
                    let close = input[iri_at..].find('>')?;
                    end = iri_at + close + 1;
                }
                return Some((&input[..end], &input[end..]));
            }
            index += 1;
        }
    }
    None
}

fn path(dir: &Path, iri: &str, ext: &str) -> PathBuf {
    dir.join(format!("{}.{ext}", sha256_hex(iri.as_bytes())))
}

fn write_hashed(path: &Path, body: &str) {
    let Some(dir) = path.parent() else {
        return;
    };
    if fs::create_dir_all(dir).is_err() {
        return;
    }
    let digest = sha256_hex(body.as_bytes());
    let tmp = path.with_extension("tmp");
    if fs::write(&tmp, format!("{digest}\n{body}")).is_err() {
        return;
    }
    if fs::rename(&tmp, path).is_err() {
        let _ = fs::remove_file(&tmp);
    }
}

fn read_hashed(path: &Path) -> Option<String> {
    let text = fs::read_to_string(path).ok()?;
    let (digest, body) = text.split_once('\n')?;
    if sha256_hex(body.as_bytes()) != digest {
        return None;
    }
    Some(body.to_owned())
}
