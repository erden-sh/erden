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
use crate::turtle::{Object, Triple, ntriples, write_triple};

#[derive(Clone)]
pub struct FileMark {
    pub name: String,
    pub sha: String,
    pub triples: String,
}

#[derive(Clone)]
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

/// Write the request document whose sha256 hex the caller already holds (its `inputDigest`).
pub fn save_request_digested(dir: &Path, iri: &str, body: &str, digest: &str) {
    let _ = write_state(&path(dir, iri, "request"), digest, body);
}

pub fn load_request(dir: &Path, iri: &str) -> Option<String> {
    read_hashed(&path(dir, iri, "request"))
}

/// One stored asserted triple: its source file, its axiom id, and the triple.
pub struct StoredTriple {
    pub file: String,
    pub id: String,
    pub triple: Triple,
}

/// The asserted graph as last written, in file order, plus each file's stored text so an
/// unchanged file is written back without rendering its triples again.
pub struct Asserted {
    pub items: Vec<StoredTriple>,
    pub groups: std::collections::HashMap<String, String>,
}

/// Write the asserted sidecar. A file in `unchanged` whose text is in `previous` is copied as
/// stored; every other file is rendered from `tagged`.
pub fn save_asserted(
    dir: &Path,
    iri: &str,
    files: &[&str],
    triples: &[Triple],
    ids: &[String],
    previous: Option<&Asserted>,
    unchanged: &std::collections::HashSet<String>,
) {
    let mut body = String::new();
    let mut index = 0;
    let mut labels = Vec::new();
    while index < triples.len() {
        let file = files[index];
        let mut end = index;
        while end < triples.len() && files[end] == file {
            end += 1;
        }
        body.push_str("FILE ");
        body.push_str(file);
        body.push('\n');
        let stored = previous
            .filter(|_| unchanged.contains(file))
            .and_then(|asserted| asserted.groups.get(file));
        if let Some(text) = stored {
            body.push_str(text);
        } else {
            for (position, triple) in triples.iter().enumerate().take(end).skip(index) {
                if let Some(id) = ids.get(position) {
                    body.push_str("ID ");
                    body.push_str(id);
                    body.push('\n');
                }
                labels.clear();
                write_triple(&mut body, triple, "b", &mut labels);
            }
        }
        index = end;
    }
    write_hashed(&path(dir, iri, "nt"), &body);
}

/// The asserted sidecar, typed. `None` when it is missing, fails its digest, or a line does not
/// parse: the caller then recomputes from scratch.
pub fn load_asserted(dir: &Path, iri: &str) -> Option<Asserted> {
    let text = read_hashed(&path(dir, iri, "nt"))?;
    crate::gate::ph("nt_read_hashed");
    let mut items = Vec::new();
    let mut groups = std::collections::HashMap::new();
    let mut file = String::new();
    let mut group_start = 0usize;
    let mut pending_id = String::new();
    let mut offset = 0usize;
    for line in text.split_inclusive('\n') {
        let line_start = offset;
        offset += line.len();
        let line = line.strip_suffix('\n').unwrap_or(line);
        if let Some(name) = line.strip_prefix("FILE ") {
            if !file.is_empty() {
                groups.insert(
                    std::mem::take(&mut file),
                    text[group_start..line_start].to_owned(),
                );
            }
            file = name.to_owned();
            group_start = offset;
            continue;
        }
        if let Some(id) = line.strip_prefix("ID ") {
            pending_id = id.to_owned();
            continue;
        }
        if line.is_empty() {
            continue;
        }
        if file.is_empty() {
            return None;
        }
        items.push(StoredTriple {
            file: file.clone(),
            id: std::mem::take(&mut pending_id),
            triple: parse_line(line)?,
        });
    }
    if !file.is_empty() {
        groups.insert(file, text[group_start..].to_owned());
    }
    crate::gate::ph("nt_parse");
    Some(Asserted { items, groups })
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
    let rest = text.strip_prefix('"')?;
    let mut lexical = String::new();
    let mut chars = rest.char_indices();
    while let Some((at, character)) = chars.next() {
        match character {
            '\\' => {
                let (_, next) = chars.next()?;
                lexical.push(match next {
                    '"' => '"',
                    '\\' => '\\',
                    'n' => '\n',
                    'r' => '\r',
                    't' => '\t',
                    _ => return None,
                });
            }
            '"' => return Some((lexical, &rest[at + 1..])),
            other => lexical.push(other),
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
    let _ = write_state(path, &sha256_hex(body.as_bytes()), body);
}

/// Write a state file: the sha256 hex digest line, then the body.
///
/// An existing regular file is overwritten in place. Replacing a file by rename makes ext4 flush
/// its data (`auto_da_alloc`), which measured 2.6 ms against 0.5 ms for a 2 MB file. In-place
/// writes stay fail-closed: every reader checks the body against the digest line, so a torn,
/// interleaved, or truncated file reads as missing and the check recomputes. The overwrite does
/// not follow a symlink and refuses a file with more than one link; those, a missing file, and
/// any failed overwrite fall back to a temporary file renamed into place.
pub(crate) fn write_state(path: &Path, digest: &str, body: &str) -> bool {
    if overwrite(path, digest, body).is_ok() {
        return true;
    }
    let Some(dir) = path.parent() else {
        return false;
    };
    if fs::create_dir_all(dir).is_err() {
        return false;
    }
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = std::path::PathBuf::from(tmp);
    let written = fs::File::create(&tmp).and_then(|mut file| write_body(&mut file, digest, body));
    if written.is_err() {
        let _ = fs::remove_file(&tmp);
        return false;
    }
    if fs::rename(&tmp, path).is_err() {
        let _ = fs::remove_file(&tmp);
        return false;
    }
    true
}

fn write_body(file: &mut fs::File, digest: &str, body: &str) -> std::io::Result<()> {
    use std::io::Write as _;
    file.write_all(digest.as_bytes())?;
    file.write_all(b"\n")?;
    file.write_all(body.as_bytes())
}

#[cfg(unix)]
fn overwrite(path: &Path, digest: &str, body: &str) -> std::io::Result<()> {
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
    let mut file = fs::OpenOptions::new()
        .write(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() || meta.nlink() != 1 {
        return Err(std::io::Error::other("not a single-link regular file"));
    }
    write_body(&mut file, digest, body)?;
    file.set_len((digest.len() + 1 + body.len()) as u64)
}

#[cfg(not(unix))]
fn overwrite(_path: &Path, _digest: &str, _body: &str) -> std::io::Result<()> {
    Err(std::io::Error::other("rename only"))
}

fn read_hashed(path: &Path) -> Option<String> {
    let text = fs::read_to_string(path).ok()?;
    let (digest, body) = text.split_once('\n')?;
    if sha256_hex(body.as_bytes()) != digest {
        return None;
    }
    Some(body.to_owned())
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::{load_asserted, read_hashed, save_asserted, write_hashed};
    use crate::turtle::{Object, Triple};

    /// Every stored triple reads back as the triple that was written, including non-ASCII
    /// literals, escapes, and language tags. The tier-3 delta compares these triples directly.
    #[test]
    fn asserted_sidecar_round_trips_non_ascii_literals() {
        let dir = std::env::temp_dir().join(format!(
            "erden-gate-slice-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        ));
        let literal = |lexical: &str, language: Option<&str>| Triple {
            subject: Object::Iri("https://example.invalid/s".to_owned()),
            predicate: "https://example.invalid/p".to_owned(),
            object: Object::Literal {
                lexical: lexical.to_owned(),
                datatype: if language.is_some() {
                    "http://www.w3.org/1999/02/22-rdf-syntax-ns#langString".to_owned()
                } else {
                    "http://www.w3.org/2001/XMLSchema#string".to_owned()
                },
                language: language.map(str::to_owned),
            },
        };
        let tagged = vec![
            ("a.ttl".to_owned(), literal("café ☕ 𝄞", None)),
            (
                "a.ttl".to_owned(),
                literal("quote \" slash \\ tab \t line \n", None),
            ),
            ("b.ttl".to_owned(), literal("Grüße", Some("de"))),
        ];
        let ids = vec![
            "axiom:1".to_owned(),
            "axiom:2".to_owned(),
            "axiom:3".to_owned(),
        ];
        let names: Vec<&str> = tagged.iter().map(|(file, _)| file.as_str()).collect();
        let triples: Vec<Triple> = tagged.iter().map(|(_, triple)| triple.clone()).collect();
        save_asserted(&dir, "iri", &names, &triples, &ids, None, &HashSet::new());
        let loaded = load_asserted(&dir, "iri").expect("sidecar reads back");
        let read: Vec<(String, String, Triple)> = loaded
            .items
            .into_iter()
            .map(|item| (item.file, item.id, item.triple))
            .collect();
        let written: Vec<(String, String, Triple)> = tagged
            .into_iter()
            .zip(ids)
            .map(|((file, triple), id)| (file, id, triple))
            .collect();
        assert_eq!(read, written);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// State files are overwritten in place only when that is safe: a symlink or a hard-linked
    /// file is replaced, not written through, and a shorter body leaves no stale tail. A file
    /// whose body does not match its digest line reads as missing.
    #[cfg(unix)]
    #[test]
    fn state_writes_do_not_follow_links_and_fail_closed() {
        let dir = std::env::temp_dir().join(format!(
            "erden-gate-state-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let state = dir.join("state.nt");
        write_hashed(&state, "a longer first body\n");
        write_hashed(&state, "short\n");
        assert_eq!(read_hashed(&state).as_deref(), Some("short\n"));

        let victim = dir.join("victim.txt");
        std::fs::write(&victim, "keep me").unwrap();
        let linked = dir.join("linked.nt");
        std::os::unix::fs::symlink(&victim, &linked).unwrap();
        write_hashed(&linked, "state\n");
        assert_eq!(std::fs::read_to_string(&victim).unwrap(), "keep me");
        assert!(
            !std::fs::symlink_metadata(&linked)
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert_eq!(read_hashed(&linked).as_deref(), Some("state\n"));

        let hard = dir.join("hard.nt");
        std::fs::hard_link(&victim, &hard).unwrap();
        write_hashed(&hard, "state\n");
        assert_eq!(std::fs::read_to_string(&victim).unwrap(), "keep me");
        assert_eq!(read_hashed(&hard).as_deref(), Some("state\n"));

        let torn = std::fs::read_to_string(&state).unwrap() + "tail";
        std::fs::write(&state, torn).unwrap();
        assert_eq!(read_hashed(&state), None);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
