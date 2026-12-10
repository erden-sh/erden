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
}

/// Stored report when every watched file still has the same metadata. No file bytes are read.
pub fn tier1_meta(
    dir: &Path,
    prov_dir: &Path,
    reasoner_pin: &str,
    shacl_pin: &str,
) -> Option<CachedOutput> {
    let stamp = load_stamp(dir, prov_dir)?;
    if stamp["reasonerPin"] != reasoner_pin || stamp["shaclPin"] != shacl_pin {
        return None;
    }
    let files = stamp["files"].as_array()?;
    if files.is_empty() || !meta_matches(prov_dir, &stamp) {
        return None;
    }
    for file in files {
        let name = file["name"].as_str()?;
        let meta = fs::metadata(dir.join(name)).ok()?;
        if meta.len() != file["len"].as_u64()?
            || meta.mtime() != file["mtime"].as_i64()?
            || meta.mtime_nsec() != file["mtimeNsec"].as_i64()?
            || meta.ctime() != file["ctime"].as_i64()?
            || meta.ctime_nsec() != file["ctimeNsec"].as_i64()?
            || meta.ino() != file["ino"].as_u64()?
            || meta.dev() != file["dev"].as_u64()?
        {
            return None;
        }
    }
    output_of(&stamp)
}

/// The stored report, ignoring metadata. Used when bytes match but mtime moved.
pub fn stored_output(
    dir: &Path,
    prov_dir: &Path,
    reasoner_pin: &str,
    shacl_pin: &str,
) -> Option<CachedOutput> {
    let stamp = load_stamp(dir, prov_dir)?;
    if stamp["reasonerPin"] != reasoner_pin || stamp["shaclPin"] != shacl_pin {
        return None;
    }
    output_of(&stamp)
}

pub struct StampWrite<'a> {
    pub dir: &'a Path,
    pub prov_dir: &'a Path,
    pub iri: &'a str,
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
        return;
    };
    if crate::binstate::enabled() {
        let meta = json!({
            "v": 1,
            "iri": iri,
            "reasonerPin": reasoner_pin,
            "shaclPin": shacl_pin,
            "prov": meta_json(&prov_meta),
            "files": files,
        });
        crate::binstate::save_stamp(dir, prov_dir, &meta, stdout, stderr, *code);
        return;
    }
    let body = json!({
        "v": 1,
        "iri": iri,
        "reasonerPin": reasoner_pin,
        "shaclPin": shacl_pin,
        "prov": meta_json(&prov_meta),
        "files": files,
        "stdout": String::from_utf8_lossy(stdout),
        "stderr": String::from_utf8_lossy(stderr),
        "code": code,
    });
    let text = canonical(&body);
    let digest = sha256_hex(text.as_bytes());
    if fs::create_dir_all(prov_dir).is_err() {
        return;
    }
    let path = stamp_path(dir, prov_dir);
    let tmp = path.with_extension("stamp.tmp");
    if fs::write(&tmp, format!("{digest}\n{text}")).is_err() {
        return;
    }
    if fs::rename(&tmp, &path).is_err() {
        let _ = fs::remove_file(&tmp);
    }
}

fn load_stamp(dir: &Path, prov_dir: &Path) -> Option<Value> {
    if crate::binstate::enabled() {
        return crate::binstate::load_stamp(dir, prov_dir);
    }
    let text = fs::read_to_string(stamp_path(dir, prov_dir)).ok()?;
    let (digest, body) = text.split_once('\n')?;
    if sha256_hex(body.as_bytes()) != digest {
        return None;
    }
    let value: Value = serde_json::from_str(body).ok()?;
    if value["v"] != 1 {
        return None;
    }
    Some(value)
}

fn output_of(stamp: &Value) -> Option<CachedOutput> {
    let stdout = stamp["stdout"].as_str()?.as_bytes().to_vec();
    let stderr = stamp["stderr"].as_str()?.as_bytes().to_vec();
    let code = i32::try_from(stamp["code"].as_i64()?).ok()?;
    Some(CachedOutput {
        stdout,
        stderr,
        code,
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
