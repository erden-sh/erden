//! Change detection, cheapest signal first.
//!
//! Tier 1 is file metadata (size, mtime, ctime, inode, device). When that misses, the file
//! bytes are hashed. Unchanged bytes return the stored report and do not parse or canonicalize.
//! Tier 2 parses only a file whose bytes changed, and stops when the normalized graph is the
//! same. Tier 3 is the dependency cone, and it runs only for a non-empty graph delta.

use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::canonical::{canonical, sha256_hex};

pub struct CachedOutput {
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    pub code: i32,
    /// The canonical IRI the verified stamp names, for the trace file of a tier-1 hit.
    pub iri: String,
}

/// Stored report when every watched file still has the same metadata. No file bytes are read.
pub fn tier1_meta(
    dir: &Path,
    prov_dir: &Path,
    reasoner_pin: &str,
    shacl_pin: &str,
) -> Option<CachedOutput> {
    // Most calls miss, because a file changed. Decide the miss from the header line alone, so
    // a miss does not read and hash the stored report. An unverified header can only cause a
    // miss (a full check) or lead to the verified load below, which decides again on verified
    // bytes before any output is used.
    if crate::binstate::enabled() {
        let stamp = load_stamp(dir, prov_dir)?;
        return metadata_current(dir, prov_dir, &stamp, reasoner_pin, shacl_pin)
            .then(|| output_of(&stamp))
            .flatten();
    }
    let (checked, header) = stamp_header(dir, prov_dir)?;
    if !metadata_current(dir, prov_dir, &header, reasoner_pin, shacl_pin) {
        return None;
    }
    // The verified file must carry the very header that was checked, byte for byte.
    let (verified, stamp) = load_stamp_json(dir, prov_dir)?;
    if verified != checked {
        return None;
    }
    output_of(&stamp)
}

/// Every watched file and the provenance file still have the metadata the stamp recorded, under
/// the same engine pins.
fn metadata_current(
    dir: &Path,
    prov_dir: &Path,
    stamp: &Value,
    reasoner_pin: &str,
    shacl_pin: &str,
) -> bool {
    if stamp["reasonerPin"] != reasoner_pin || stamp["shaclPin"] != shacl_pin {
        return false;
    }
    let Some(files) = stamp["files"].as_array() else {
        return false;
    };
    if files.is_empty() || !meta_matches(prov_dir, stamp) {
        return false;
    }
    files.iter().all(|file| {
        let Some(meta) = file["name"]
            .as_str()
            .and_then(|name| fs::metadata(dir.join(name)).ok())
        else {
            return false;
        };
        Some(meta.len()) == file["len"].as_u64()
            && Some(meta.mtime()) == file["mtime"].as_i64()
            && Some(meta.mtime_nsec()) == file["mtimeNsec"].as_i64()
            && Some(meta.ctime()) == file["ctime"].as_i64()
            && Some(meta.ctime_nsec()) == file["ctimeNsec"].as_i64()
            && Some(meta.ino()) == file["ino"].as_u64()
            && Some(meta.dev()) == file["dev"].as_u64()
    })
}

/// The stamp's header line and its value, NOT verified against the digest: only for deciding
/// a miss. Any read or parse error is a miss.
fn stamp_header(dir: &Path, prov_dir: &Path) -> Option<(String, Value)> {
    use std::io::BufRead as _;
    let file = fs::File::open(stamp_path(dir, prov_dir)).ok()?;
    let mut reader = std::io::BufReader::with_capacity(16 * 1024, file);
    let mut line = String::new();
    reader.read_line(&mut line).ok()?;
    line.clear();
    reader.read_line(&mut line).ok()?;
    let header = line.strip_suffix('\n')?;
    let value: Value = serde_json::from_str(header).ok()?;
    (value["v"] == STAMP_VERSION).then(|| (header.to_owned(), value))
}

/// The stored report, ignoring metadata. Used when bytes match but mtime moved.
/// The stored report, when it was made by these engines and, given `content`, from inputs with
/// that digest: a stamp written for other bytes is never replayed for these.
pub fn stored_output(
    dir: &Path,
    prov_dir: &Path,
    reasoner_pin: &str,
    shacl_pin: &str,
    content: Option<&str>,
) -> Option<CachedOutput> {
    let stamp = load_stamp(dir, prov_dir)?;
    if stamp["reasonerPin"] != reasoner_pin || stamp["shaclPin"] != shacl_pin {
        return None;
    }
    if content.is_some_and(|content| stamp["content"].as_str() != Some(content)) {
        return None;
    }
    output_of(&stamp)
}

/// Remove the stored report of `dir`: called when a report is not stored, so no earlier report
/// can be replayed for inputs it was not made from.
pub fn forget_stamp(dir: &Path, prov_dir: &Path) {
    let _ = fs::remove_file(stamp_path(dir, prov_dir));
}

pub struct StampWrite<'a> {
    pub dir: &'a Path,
    pub prov_dir: &'a Path,
    pub iri: &'a str,
    /// A digest of the input bytes the report was made from.
    pub content: &'a str,
    pub names: &'a [&'a str],
    pub reasoner_pin: &'a str,
    pub shacl_pin: &'a str,
    pub stdout: &'a [u8],
    pub stderr: &'a [u8],
    pub code: i32,
}

pub fn save_stamp(write: &StampWrite<'_>) {
    let StampWrite {
        dir,
        prov_dir,
        iri,
        content,
        names,
        reasoner_pin,
        shacl_pin,
        stdout,
        stderr,
        code,
    } = write;
    let mut files = Vec::new();
    for name in *names {
        let Ok(meta) = fs::metadata(dir.join(name)) else {
            // A report that cannot be stamped leaves no earlier one behind.
            forget_stamp(dir, prov_dir);
            return;
        };
        files.push(json!({
            "name": name,
            "len": meta.len(),
            "mtime": meta.mtime(),
            "mtimeNsec": meta.mtime_nsec(),
            "ctime": meta.ctime(),
            "ctimeNsec": meta.ctime_nsec(),
            "ino": meta.ino(),
            "dev": meta.dev(),
        }));
    }
    let prov_meta = fs::metadata(prov_file(prov_dir, iri)).ok();
    let Some(prov_meta) = prov_meta else {
        forget_stamp(dir, prov_dir);
        return;
    };
    if crate::binstate::enabled() {
        let meta = json!({
            "v": 1,
            "iri": iri,
            "content": content,
            "reasonerPin": reasoner_pin,
            "shaclPin": shacl_pin,
            "prov": meta_json(&prov_meta),
            "files": files,
        });
        if !crate::binstate::save_stamp(dir, prov_dir, &meta, stdout, stderr, *code) {
            forget_stamp(dir, prov_dir);
        }
        return;
    }
    // The report is stored as its own bytes after a one-line header, not as a JSON string: a
    // report is mostly quotes, so escaping it on save and unescaping it on load cost more than
    // the rest of the stamp. The digest covers the header and both outputs.
    let (Ok(stdout), Ok(stderr)) = (std::str::from_utf8(stdout), std::str::from_utf8(stderr))
    else {
        forget_stamp(dir, prov_dir);
        return;
    };
    let header = json!({
        "v": STAMP_VERSION,
        "iri": iri,
        "content": content,
        "reasonerPin": reasoner_pin,
        "shaclPin": shacl_pin,
        "prov": meta_json(&prov_meta),
        "files": files,
        "code": code,
        "stdoutLen": stdout.len(),
        "stderrLen": stderr.len(),
    });
    let mut text = canonical(&header);
    text.reserve(1 + stdout.len() + stderr.len());
    text.push('\n');
    text.push_str(stdout);
    text.push_str(stderr);
    let digest = sha256_hex(text.as_bytes());
    if !crate::slice::write_state(&stamp_path(dir, prov_dir), &digest, &text) {
        forget_stamp(dir, prov_dir);
    }
}

fn load_stamp(dir: &Path, prov_dir: &Path) -> Option<Value> {
    if crate::binstate::enabled() {
        return crate::binstate::load_stamp(dir, prov_dir);
    }
    load_stamp_json(dir, prov_dir).map(|(_, value)| value)
}

/// The JSON stamp, read once and verified against its digest: its header line and its value
/// with the outputs.
fn load_stamp_json(dir: &Path, prov_dir: &Path) -> Option<(String, Value)> {
    let text = fs::read_to_string(stamp_path(dir, prov_dir)).ok()?;
    let (digest, body) = text.split_once('\n')?;
    if sha256_hex(body.as_bytes()) != digest {
        return None;
    }
    let (header, outputs) = body.split_once('\n')?;
    let mut value: Value = serde_json::from_str(header).ok()?;
    if value["v"] != STAMP_VERSION {
        return None;
    }
    let header = header.to_owned();
    let stdout_len = usize::try_from(value["stdoutLen"].as_u64()?).ok()?;
    let stderr_len = usize::try_from(value["stderrLen"].as_u64()?).ok()?;
    if stdout_len.checked_add(stderr_len)? != outputs.len() {
        return None;
    }
    let stdout = outputs.get(..stdout_len)?.to_owned();
    let stderr = outputs.get(stdout_len..)?.to_owned();
    let object = value.as_object_mut()?;
    object.insert("stdout".to_owned(), Value::String(stdout));
    object.insert("stderr".to_owned(), Value::String(stderr));
    Some((header, value))
}

/// Version 2 stores the report bytes after the header line instead of as JSON strings.
const STAMP_VERSION: u64 = 2;

fn output_of(stamp: &Value) -> Option<CachedOutput> {
    let stdout = stamp["stdout"].as_str()?.as_bytes().to_vec();
    let stderr = stamp["stderr"].as_str()?.as_bytes().to_vec();
    let code = i32::try_from(stamp["code"].as_i64()?).ok()?;
    let iri = stamp["iri"].as_str().unwrap_or_default().to_owned();
    Some(CachedOutput {
        stdout,
        stderr,
        code,
        iri,
    })
}

fn meta_matches(prov_dir: &Path, stamp: &Value) -> bool {
    let Some(iri) = stamp["iri"].as_str() else {
        return false;
    };
    let Ok(meta) = fs::metadata(prov_file(prov_dir, iri)) else {
        return false;
    };
    let prov = &stamp["prov"];
    meta.len() == prov["len"].as_u64().unwrap_or(0)
        && meta.mtime() == prov["mtime"].as_i64().unwrap_or(0)
        && meta.mtime_nsec() == prov["mtimeNsec"].as_i64().unwrap_or(0)
        && meta.ctime() == prov["ctime"].as_i64().unwrap_or(0)
        && meta.ctime_nsec() == prov["ctimeNsec"].as_i64().unwrap_or(0)
        && meta.ino() == prov["ino"].as_u64().unwrap_or(0)
        && meta.dev() == prov["dev"].as_u64().unwrap_or(0)
}

fn meta_json(meta: &fs::Metadata) -> Value {
    json!({
        "len": meta.len(),
        "mtime": meta.mtime(),
        "mtimeNsec": meta.mtime_nsec(),
        "ctime": meta.ctime(),
        "ctimeNsec": meta.ctime_nsec(),
        "ino": meta.ino(),
        "dev": meta.dev(),
    })
}

fn prov_file(prov_dir: &Path, iri: &str) -> PathBuf {
    if crate::binstate::enabled() {
        return crate::binstate::prov_path(prov_dir, iri);
    }
    prov_dir.join(format!("{}.prov", sha256_hex(iri.as_bytes())))
}

fn stamp_path(dir: &Path, prov_dir: &Path) -> PathBuf {
    if crate::binstate::enabled() {
        return crate::binstate::stamp_path(dir, prov_dir);
    }
    let key = sha256_hex(dir.to_string_lossy().as_bytes());
    prov_dir.join(format!("{key}.stamp"))
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::{Path, PathBuf};

    use serde_json::{Value, json};

    use super::{StampWrite, save_stamp, stamp_path, stored_output, tier1_meta};
    use crate::canonical::{canonical, sha256_hex};

    const IRI: &str = "https://example.invalid/stamp";

    /// A project directory with one watched file and a provenance file to stamp against.
    fn scratch(name: &str) -> (PathBuf, PathBuf) {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let root = std::env::temp_dir().join(format!("erden-gate-stamp-{name}-{nanos}"));
        let dir = root.join("project");
        let prov_dir = root.join("prov");
        fs::create_dir_all(&dir).expect("project dir");
        fs::create_dir_all(&prov_dir).expect("prov dir");
        fs::write(dir.join("a.ttl"), "# a\n").expect("watched file");
        fs::write(
            prov_dir.join(format!("{}.prov", sha256_hex(IRI.as_bytes()))),
            "prov\n",
        )
        .expect("prov file");
        (dir, prov_dir)
    }

    fn save(dir: &Path, prov_dir: &Path, stdout: &[u8], stderr: &[u8]) {
        save_stamp(&StampWrite {
            dir,
            prov_dir,
            iri: IRI,
            content: "c",
            names: &["a.ttl"],
            reasoner_pin: "r",
            shacl_pin: "s",
            stdout,
            stderr,
            code: 1,
        });
    }

    /// Rewrite the stamp header with `edit` applied and a digest that matches the new body, so
    /// only the loader's own checks stand between the file and the output.
    fn rewrite_header(path: &Path, edit: impl FnOnce(&mut Value)) {
        let text = fs::read_to_string(path).expect("stamp");
        let (_, body) = text.split_once('\n').expect("digest line");
        let (header, outputs) = body.split_once('\n').expect("header line");
        let mut value: Value = serde_json::from_str(header).expect("header json");
        edit(&mut value);
        let body = format!("{}\n{outputs}", canonical(&value));
        fs::write(path, format!("{}\n{body}", sha256_hex(body.as_bytes()))).expect("rewrite");
    }

    #[test]
    fn a_stamp_round_trips_the_report_bytes() {
        let (dir, prov_dir) = scratch("round");
        let stdout = "{\"a\":\"caf\u{e9} \\\"q\\\"\"}\n";
        let stderr = "failed: \u{2603}\n";
        save(&dir, &prov_dir, stdout.as_bytes(), stderr.as_bytes());
        let cached = tier1_meta(&dir, &prov_dir, "r", "s").expect("tier 1 hit");
        assert_eq!(cached.stdout, stdout.as_bytes());
        assert_eq!(cached.stderr, stderr.as_bytes());
        assert_eq!(cached.code, 1);
        assert_eq!(cached.iri, IRI);
        // A different pin is a miss, not a hit.
        assert!(tier1_meta(&dir, &prov_dir, "other", "s").is_none());
    }

    /// A stamp written by an older gate (report as JSON strings, version 1) is not read: the
    /// gate takes the cold path instead of failing.
    #[test]
    fn an_old_format_stamp_is_ignored() {
        let (dir, prov_dir) = scratch("old");
        save(&dir, &prov_dir, b"{}\n", b"");
        let path = stamp_path(&dir, &prov_dir);
        let text = fs::read_to_string(&path).expect("stamp");
        let (_, body) = text.split_once('\n').expect("digest line");
        let (header, _) = body.split_once('\n').expect("header line");
        let mut old: Value = serde_json::from_str(header).expect("header json");
        let object = old.as_object_mut().expect("object");
        object.insert("v".into(), json!(1));
        object.remove("stdoutLen");
        object.remove("stderrLen");
        object.insert("stdout".into(), json!("{}\n"));
        object.insert("stderr".into(), json!(""));
        let body = canonical(&old);
        fs::write(&path, format!("{}\n{body}", sha256_hex(body.as_bytes()))).expect("old stamp");
        assert!(tier1_meta(&dir, &prov_dir, "r", "s").is_none());
        assert!(stored_output(&dir, &prov_dir, "r", "s", None).is_none());
    }

    #[test]
    fn a_stamp_with_shifted_lengths_is_refused() {
        let (dir, prov_dir) = scratch("shift");
        // The last byte of stdout ends a two-byte character, and stderr starts with one.
        let stdout = "{\"a\":\"\u{e9}\"}\u{e9}";
        let stderr = "\u{e9}x";
        let path = stamp_path(&dir, &prov_dir);
        let shifts: [(i64, i64); 5] = [(1, 0), (-1, 0), (0, 1), (0, -1), (1, -1)];
        for (out_shift, err_shift) in shifts {
            save(&dir, &prov_dir, stdout.as_bytes(), stderr.as_bytes());
            assert!(tier1_meta(&dir, &prov_dir, "r", "s").is_some());
            rewrite_header(&path, |value| {
                let shift = |value: &mut Value, key: &str, by: i64| {
                    let len = value[key].as_i64().expect("length") + by;
                    value[key] = json!(len);
                };
                shift(value, "stdoutLen", out_shift);
                shift(value, "stderrLen", err_shift);
            });
            assert!(
                tier1_meta(&dir, &prov_dir, "r", "s").is_none(),
                "{out_shift} {err_shift}"
            );
            assert!(stored_output(&dir, &prov_dir, "r", "s", None).is_none());
        }
        // Trailing bytes after the outputs are refused too, even under a matching digest.
        save(&dir, &prov_dir, stdout.as_bytes(), stderr.as_bytes());
        let text = fs::read_to_string(&path).expect("stamp");
        let (_, body) = text.split_once('\n').expect("digest line");
        let body = format!("{body}x");
        fs::write(&path, format!("{}\n{body}", sha256_hex(body.as_bytes()))).expect("trailing");
        assert!(tier1_meta(&dir, &prov_dir, "r", "s").is_none());
        // A body that does not match its digest is refused before anything is read from it.
        save(&dir, &prov_dir, stdout.as_bytes(), stderr.as_bytes());
        let text = fs::read_to_string(&path).expect("stamp");
        fs::write(&path, text.replacen("\"code\":1", "\"code\":0", 1)).expect("tamper");
        assert!(tier1_meta(&dir, &prov_dir, "r", "s").is_none());
    }

    #[test]
    fn a_non_utf8_output_stores_no_stamp() {
        let (dir, prov_dir) = scratch("utf8");
        save(&dir, &prov_dir, b"{\"a\":\"\xff\"}\n", b"");
        assert!(!stamp_path(&dir, &prov_dir).exists());
        save(&dir, &prov_dir, b"{}\n", b"\xc3");
        assert!(!stamp_path(&dir, &prov_dir).exists());
    }
}
