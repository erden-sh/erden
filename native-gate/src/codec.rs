//! Seed codecs for the resident daemon.
//!
//! Canonical JSON is the text encoding (the same shape as the on-disk provenance files) and
//! the default seed. The on-disk gate measured a length-prefixed encoding of the same state
//! and found it larger and slower than JSON on the scale fixture's tier 2, so that encoding
//! stays off the hot path and off by default. The binary codec here is the same idea, kept
//! so a seed experiment can time it. It is not protobuf, flatbuffers, or rkyv. Numbers come
//! from `erden-gate bench-codec` and `bench-seed`, not from vendor docs.
//!
//! A seed is rejected unless its hash matches. A rejected seed is an empty cache, which
//! recomputes.

use serde_json::{Number, Value};
use sha2::{Digest, Sha256};

use crate::canonical::{canonical, sha256_hex};

const BINARY_MAGIC: &[u8; 4] = b"ERDS";
const BINARY_VERSION: u32 = 1;
const MAX_BYTES: usize = 256 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SeedFormat {
    Json,
    Binary,
}

pub fn encode_seed(value: &Value, format: SeedFormat) -> Vec<u8> {
    match format {
        SeedFormat::Json => {
            let body = canonical(value);
            let digest = sha256_hex(body.as_bytes());
            let mut out = Vec::with_capacity(digest.len() + 1 + body.len());
            out.extend_from_slice(digest.as_bytes());
            out.push(b'\n');
            out.extend_from_slice(body.as_bytes());
            out
        }
        SeedFormat::Binary => {
            let mut body = Vec::new();
            body.extend_from_slice(BINARY_MAGIC);
            body.extend_from_slice(&BINARY_VERSION.to_le_bytes());
            put_value(&mut body, value);
            let digest = Sha256::digest(&body);
            body.extend_from_slice(&digest);
            body
        }
    }
}

/// `None` when the hash, version, or payload does not check out.
pub fn decode_seed(bytes: &[u8]) -> Option<Value> {
    if bytes.starts_with(BINARY_MAGIC) {
        if bytes.len() < 4 + 4 + 32 {
            return None;
        }
        let (body, digest) = bytes.split_at(bytes.len() - 32);
        let actual = Sha256::digest(body);
        if actual.as_slice() != digest {
            return None;
        }
        let version = u32::from_le_bytes(body[4..8].try_into().ok()?);
        if version != BINARY_VERSION {
            return None;
        }
        let mut input = &body[8..];
        let value = take_value(&mut input).ok()?;
        if !input.is_empty() {
            return None;
        }
        return Some(value);
    }
    let text = std::str::from_utf8(bytes).ok()?;
    let (digest, body) = text.split_once('\n')?;
    if digest.len() != 64 || sha256_hex(body.as_bytes()) != digest {
        return None;
    }
    let value: Value = serde_json::from_str(body).ok()?;
    if value["v"] != 1 {
        return None;
    }
    Some(value)
}

pub fn value_bytes(value: &Value) -> usize {
    match value {
        Value::Null => 8,
        Value::Bool(_) => 8,
        Value::Number(number) => number.to_string().len() + 16,
        Value::String(text) => text.len() + 16,
        Value::Array(items) => 16 + items.iter().map(value_bytes).sum::<usize>(),
        Value::Object(map) => {
            16 + map
                .iter()
                .map(|(key, item)| key.len() + value_bytes(item) + 16)
                .sum::<usize>()
        }
    }
}

fn put_value(out: &mut Vec<u8>, value: &Value) {
    match value {
        Value::Null => out.push(0),
        Value::Bool(false) => out.push(1),
        Value::Bool(true) => out.push(2),
        Value::Number(number) => {
            out.push(3);
            put_str(out, &number.to_string());
        }
        Value::String(text) => {
            out.push(4);
            put_str(out, text);
        }
        Value::Array(items) => {
            out.push(5);
            put_u32(out, items.len() as u32);
            for item in items {
                put_value(out, item);
            }
        }
        Value::Object(map) => {
            out.push(6);
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            put_u32(out, keys.len() as u32);
            for key in keys {
                put_str(out, key);
                put_value(out, &map[key]);
            }
        }
    }
}

fn put_u32(out: &mut Vec<u8>, value: u32) {
    out.extend_from_slice(&value.to_le_bytes());
}

fn put_str(out: &mut Vec<u8>, text: &str) {
    put_u32(out, text.len() as u32);
    out.extend_from_slice(text.as_bytes());
}

fn take_value(input: &mut &[u8]) -> Result<Value, ()> {
    let tag = take_u8(input)?;
    match tag {
        0 => Ok(Value::Null),
        1 => Ok(Value::Bool(false)),
        2 => Ok(Value::Bool(true)),
        3 => {
            let text = take_str(input)?;
            let number: Number = serde_json::from_str(&text).map_err(|_| ())?;
            Ok(Value::Number(number))
        }
        4 => Ok(Value::String(take_str(input)?)),
        5 => {
            let len = take_u32(input)? as usize;
            let mut items = Vec::with_capacity(len.min(1024));
            for _ in 0..len {
                items.push(take_value(input)?);
            }
            Ok(Value::Array(items))
        }
        6 => {
            let len = take_u32(input)? as usize;
            let mut map = serde_json::Map::new();
            for _ in 0..len {
                let key = take_str(input)?;
                let item = take_value(input)?;
                map.insert(key, item);
            }
            Ok(Value::Object(map))
        }
        _ => Err(()),
    }
}

fn take_u8(input: &mut &[u8]) -> Result<u8, ()> {
    let (first, rest) = input.split_first().ok_or(())?;
    *input = rest;
    Ok(*first)
}

fn take_u32(input: &mut &[u8]) -> Result<u32, ()> {
    if input.len() < 4 {
        return Err(());
    }
    let (head, rest) = input.split_at(4);
    *input = rest;
    Ok(u32::from_le_bytes(head.try_into().map_err(|_| ())?))
}

fn take_str(input: &mut &[u8]) -> Result<String, ()> {
    let len = take_u32(input)? as usize;
    if len > MAX_BYTES || input.len() < len {
        return Err(());
    }
    let (head, rest) = input.split_at(len);
    *input = rest;
    String::from_utf8(head.to_vec()).map_err(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn binary_and_json_seeds_roundtrip_and_reject_a_flipped_byte() {
        let value = json!({
            "v": 1,
            "name": "a\"b\\c\n",
            "n": 42,
            "f": 1.5,
            "ok": true,
            "no": null,
            "items": [{"p": "type", "o": false}, {"p": "name", "o": "login"}],
        });
        for format in [SeedFormat::Json, SeedFormat::Binary] {
            let bytes = encode_seed(&value, format);
            assert_eq!(decode_seed(&bytes).as_ref(), Some(&value));
            let mut flipped = bytes.clone();
            let index = flipped.len() - 1;
            flipped[index] ^= 0xff;
            assert!(decode_seed(&flipped).is_none(), "{format:?}");
        }
    }
}
