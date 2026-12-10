//! Length-prefixed on-disk state, measured against the canonical JSON reference.
//!
//! `ERDEN_GATE_STATE=bin` selects it. Unset, the gate keeps the JSON provenance file and the
//! JSON stamp. The binary file is little-endian and contiguous after a fixed header, so the
//! stored report is one byte range. The gate still hashes that payload before trusting it:
//! a blind mmap of an unchecked file would not fail closed.
//!
//! Candidate crates were checked against `release/license-policy.json` (MIT, Apache-2.0, BSD,
//! ISC). None were added:
//! - prost 0.14.6 is Apache-2.0.
//! - rkyv 0.8.18 is MIT. Its crates.io page describes it as zero-copy; that wording is the
//!   vendor's, not a result from this tree.
//! - bincode 3.0.0 is MIT, and the published crate does not serialize (the project is
//!   unmaintained and the release is a stub).
//!
//! A wrong magic, version, kind, truncated length, or hash is `None`. The gate then recomputes.

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{Map, Number, Value};

use crate::canonical::sha256_hex;

const MAGIC: &[u8] = b"ERDN";
const VERSION: u8 = 1;
const KIND_PROV: u8 = 1;
const KIND_STAMP: u8 = 2;

pub fn enabled() -> bool {
    std::env::var("ERDEN_GATE_STATE").ok().as_deref() == Some("bin")
}

pub fn pack_value(value: &Value) -> Vec<u8> {
    let mut out = Vec::new();
    write_value(&mut out, value);
    out
}

pub fn unpack_value(bytes: &[u8]) -> Option<Value> {
    let mut cursor = Cursor { bytes, index: 0 };
    let value = cursor.read_value()?;
    if cursor.index != cursor.bytes.len() {
        return None;
    }
    Some(value)
}

pub fn prov_path(dir: &Path, iri: &str) -> PathBuf {
    dir.join(format!("{}.bprov", sha256_hex(iri.as_bytes())))
}

pub fn stamp_path(dir: &Path, prov_dir: &Path) -> PathBuf {
    let key = sha256_hex(dir.to_string_lossy().as_bytes());
    prov_dir.join(format!("{key}.bstamp"))
}

pub fn save_prov(dir: &Path, iri: &str, value: &Value) {
    let payload = pack_value(value);
    write_document(&prov_path(dir, iri), KIND_PROV, &payload);
}

pub fn load_prov(dir: &Path, iri: &str) -> Option<Value> {
    let payload = read_document(&prov_path(dir, iri), KIND_PROV)?;
    unpack_value(&payload)
}

pub fn save_stamp(
    dir: &Path,
    prov_dir: &Path,
    meta: &Value,
    stdout: &[u8],
    stderr: &[u8],
    code: i32,
) {
    let packed_meta = pack_value(meta);
    let mut payload = Vec::new();
    payload.extend_from_slice(&code.to_le_bytes());
    payload.extend_from_slice(&(stdout.len() as u32).to_le_bytes());
    payload.extend_from_slice(&(stderr.len() as u32).to_le_bytes());
    payload.extend_from_slice(&(packed_meta.len() as u32).to_le_bytes());
    payload.extend_from_slice(stdout);
    payload.extend_from_slice(stderr);
    payload.extend_from_slice(&packed_meta);
    write_document(&stamp_path(dir, prov_dir), KIND_STAMP, &payload);
}

pub fn load_stamp(dir: &Path, prov_dir: &Path) -> Option<Value> {
    let payload = read_document(&stamp_path(dir, prov_dir), KIND_STAMP)?;
    let mut cursor = Cursor {
        bytes: &payload,
        index: 0,
    };
    let code = cursor.read_i32()?;
    let stdout_len = cursor.read_u32()? as usize;
    let stderr_len = cursor.read_u32()? as usize;
    let meta_len = cursor.read_u32()? as usize;
    let stdout = cursor.read_exact(stdout_len)?;
    let stderr = cursor.read_exact(stderr_len)?;
    let meta_bytes = cursor.read_exact(meta_len)?;
    if cursor.index != payload.len() {
        return None;
    }
    let mut meta = unpack_value(meta_bytes)?;
    let object = meta.as_object_mut()?;
    object.insert(
        "stdout".to_owned(),
        Value::String(String::from_utf8(stdout.to_vec()).ok()?),
    );
    object.insert(
        "stderr".to_owned(),
        Value::String(String::from_utf8(stderr.to_vec()).ok()?),
    );
    object.insert("code".to_owned(), Value::Number(Number::from(code)));
    Some(meta)
}

pub fn stamp_iri(dir: &Path, prov_dir: &Path) -> String {
    load_stamp(dir, prov_dir)
        .and_then(|value| value["iri"].as_str().map(str::to_owned))
        .unwrap_or_default()
}

fn write_document(path: &Path, kind: u8, payload: &[u8]) {
    let Some(dir) = path.parent() else {
        return;
    };
    if fs::create_dir_all(dir).is_err() {
        return;
    }
    let mut bytes = Vec::with_capacity(40 + payload.len());
    bytes.extend_from_slice(MAGIC);
    bytes.push(VERSION);
    bytes.push(kind);
    bytes.extend_from_slice(&0u16.to_le_bytes());
    bytes.extend_from_slice(sha256_hex(payload).as_bytes());
    // sha256_hex is 64 ASCII hex characters. The header is magic(4) + version + kind + reserved(2)
    // + hex digest(64) = 72, then the payload.
    bytes.extend_from_slice(payload);
    let tmp = path.with_extension("tmp");
    if fs::write(&tmp, &bytes).is_err() {
        return;
    }
    if fs::rename(&tmp, path).is_err() {
        let _ = fs::remove_file(&tmp);
    }
}

fn read_document(path: &Path, kind: u8) -> Option<Vec<u8>> {
    let bytes = fs::read(path).ok()?;
    if bytes.len() < 72 || &bytes[0..4] != MAGIC || bytes[4] != VERSION || bytes[5] != kind {
        return None;
    }
    let digest = std::str::from_utf8(&bytes[8..72]).ok()?;
    let payload = &bytes[72..];
    if sha256_hex(payload) != digest {
        return None;
    }
    Some(payload.to_vec())
}

fn write_value(out: &mut Vec<u8>, value: &Value) {
    match value {
        Value::Null => out.push(0),
        Value::Bool(bit) => {
            out.push(1);
            out.push(u8::from(*bit));
        }
        Value::Number(number) => {
            if let Some(signed) = number.as_i64() {
                out.push(2);
                out.extend_from_slice(&signed.to_le_bytes());
            } else if let Some(unsigned) = number.as_u64() {
                out.push(3);
                out.extend_from_slice(&unsigned.to_le_bytes());
            } else {
                out.push(4);
                out.extend_from_slice(&number.as_f64().unwrap_or(0.0).to_le_bytes());
            }
        }
        Value::String(text) => write_str(out, 5, text),
        Value::Array(items) => {
            out.push(6);
            out.extend_from_slice(&(items.len() as u32).to_le_bytes());
            for item in items {
                write_value(out, item);
            }
        }
        Value::Object(map) => {
            out.push(7);
            out.extend_from_slice(&(map.len() as u32).to_le_bytes());
            for (key, item) in map {
                write_bytes(out, key.as_bytes());
                write_value(out, item);
            }
        }
    }
}

fn write_str(out: &mut Vec<u8>, tag: u8, text: &str) {
    out.push(tag);
    write_bytes(out, text.as_bytes());
}

fn write_bytes(out: &mut Vec<u8>, bytes: &[u8]) {
    out.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
    out.extend_from_slice(bytes);
}

struct Cursor<'a> {
    bytes: &'a [u8],
    index: usize,
}

impl<'a> Cursor<'a> {
    fn read_value(&mut self) -> Option<Value> {
        let tag = self.read_u8()?;
        match tag {
            0 => Some(Value::Null),
            1 => Some(Value::Bool(self.read_u8()? == 1)),
            2 => Some(Value::Number(Number::from(self.read_i64()?))),
            3 => Some(Value::Number(Number::from(self.read_u64()?))),
            4 => Some(Value::Number(Number::from_f64(self.read_f64()?)?)),
            5 => Some(Value::String(self.read_string()?)),
            6 => {
                let len = self.read_u32()? as usize;
                let mut items = Vec::with_capacity(len);
                for _ in 0..len {
                    items.push(self.read_value()?);
                }
                Some(Value::Array(items))
            }
            7 => {
                let len = self.read_u32()? as usize;
                let mut map = Map::new();
                for _ in 0..len {
                    let key = self.read_string()?;
                    let value = self.read_value()?;
                    map.insert(key, value);
                }
                Some(Value::Object(map))
            }
            _ => None,
        }
    }

    fn read_string(&mut self) -> Option<String> {
        let len = self.read_u32()? as usize;
        let bytes = self.read_exact(len)?;
        String::from_utf8(bytes.to_vec()).ok()
    }

    fn read_exact(&mut self, len: usize) -> Option<&'a [u8]> {
        let end = self.index.checked_add(len)?;
        if end > self.bytes.len() {
            return None;
        }
        let slice = &self.bytes[self.index..end];
        self.index = end;
        Some(slice)
    }

    fn read_u8(&mut self) -> Option<u8> {
        Some(self.read_exact(1)?[0])
    }

    fn read_u32(&mut self) -> Option<u32> {
        Some(u32::from_le_bytes(self.read_exact(4)?.try_into().ok()?))
    }

    fn read_i32(&mut self) -> Option<i32> {
        Some(i32::from_le_bytes(self.read_exact(4)?.try_into().ok()?))
    }

    fn read_i64(&mut self) -> Option<i64> {
        Some(i64::from_le_bytes(self.read_exact(8)?.try_into().ok()?))
    }

    fn read_u64(&mut self) -> Option<u64> {
        Some(u64::from_le_bytes(self.read_exact(8)?.try_into().ok()?))
    }

    fn read_f64(&mut self) -> Option<f64> {
        Some(f64::from_le_bytes(self.read_exact(8)?.try_into().ok()?))
    }
}

#[cfg(test)]
mod tests {
    use super::{enabled, load_prov, pack_value, read_document, save_prov, unpack_value};
    use serde_json::json;

    #[test]
    fn roundtrip_and_foreign_bytes_fail_closed() {
        let value = json!({"v": 1, "names": ["a", "b"], "n": 7, "ok": true, "z": null});
        let packed = pack_value(&value);
        assert_eq!(unpack_value(&packed), Some(value.clone()));
        assert!(unpack_value(&packed[..packed.len() - 1]).is_none());
        assert!(unpack_value(b"NOPE").is_none());

        let dir = std::env::temp_dir().join(format!(
            "erden-binstate-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        ));
        let _ = std::fs::create_dir_all(&dir);
        save_prov(&dir, "https://example.invalid/bin", &value);
        assert_eq!(
            load_prov(&dir, "https://example.invalid/bin"),
            Some(value.clone())
        );
        let path = super::prov_path(&dir, "https://example.invalid/bin");
        let mut bytes = std::fs::read(&path).unwrap();
        bytes[80] ^= 0xff;
        std::fs::write(&path, &bytes).unwrap();
        assert!(read_document(&path, super::KIND_PROV).is_none());
        std::fs::write(&path, b"XXXX not a gate file").unwrap();
        assert!(load_prov(&dir, "https://example.invalid/bin").is_none());
        let _ = std::fs::remove_dir_all(&dir);
        assert!(!enabled() || std::env::var("ERDEN_GATE_STATE").ok().as_deref() == Some("bin"));
    }
}
