//! Canonical JSON matching `JSON.stringify` of objects whose keys are sorted by UTF-16 code units.
//! The check report and the reasoner input digest both use that encoding.

use serde_json::{Map, Number, Value};

pub fn canonical(value: &Value) -> String {
    let mut out = String::new();
    write_canonical(&mut out, value);
    out
}

/// SHA-256 of the canonical JSON document plus its trailing LF, as `sha256:<hex>`.
pub fn canonical_sha256(value: &Value) -> String {
    let mut text = canonical(value);
    text.push('\n');
    sha256_prefixed(text.as_bytes())
}

pub fn sha256_prefixed(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    format!("sha256:{:x}", Sha256::digest(bytes))
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    format!("{:x}", Sha256::digest(bytes))
}

fn write_canonical(out: &mut String, value: &Value) {
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(true) => out.push_str("true"),
        Value::Bool(false) => out.push_str("false"),
        Value::Number(number) => out.push_str(&number_text(number)),
        Value::String(text) => push_string(out, text),
        Value::Array(items) => {
            out.push('[');
            for (index, item) in items.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                write_canonical(out, item);
            }
            out.push(']');
        }
        Value::Object(map) => write_object(out, map),
    }
}

fn write_object(out: &mut String, map: &Map<String, Value>) {
    let mut keys: Vec<&String> = map.keys().collect();
    keys.sort_by(|left, right| cmp_utf16(left, right));
    out.push('{');
    for (index, key) in keys.iter().enumerate() {
        if index > 0 {
            out.push(',');
        }
        push_string(out, key);
        out.push(':');
        write_canonical(out, &map[*key]);
    }
    out.push('}');
}

fn number_text(number: &Number) -> String {
    if let Some(value) = number.as_u64() {
        return value.to_string();
    }
    if let Some(value) = number.as_i64() {
        return value.to_string();
    }
    // The report and the reasoner request use only integers.
    serde_json::to_string(number).unwrap_or_else(|_| "null".to_owned())
}

pub fn push_string(out: &mut String, text: &str) {
    out.reserve(text.len() + 2);
    out.push('"');
    // Most strings (IRIs, ids, digests) need no escape: check that with a branch-free scan the
    // compiler can vectorize, then copy the whole string.
    if !text
        .as_bytes()
        .iter()
        .fold(false, |any, &byte| any | (byte < 0x20) | (byte == b'"') | (byte == b'\\'))
    {
        out.push_str(text);
        out.push('"');
        return;
    }
    // Copy runs of bytes that need no escape in one go. Every escaped character is ASCII, so a
    // run boundary is always a char boundary.
    let bytes = text.as_bytes();
    let mut run = 0;
    for (index, &byte) in bytes.iter().enumerate() {
        let escape = match byte {
            b'"' => "\\\"",
            b'\\' => "\\\\",
            0x08 => "\\b",
            0x0c => "\\f",
            b'\n' => "\\n",
            b'\r' => "\\r",
            b'\t' => "\\t",
            0x00..=0x1f => "",
            _ => continue,
        };
        out.push_str(&text[run..index]);
        if escape.is_empty() {
            out.push_str(&format!("\\u{byte:04x}"));
        } else {
            out.push_str(escape);
        }
        run = index + 1;
    }
    out.push_str(&text[run..]);
    out.push('"');
}

/// A string ordered as JavaScript orders strings (`<`, a default `sort`): by UTF-16 code units.
/// A map or set whose order reaches a report is keyed by this, never by Rust's code-point order,
/// which differs where a character above U+FFFF meets one in U+E000..U+FFFF.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Utf16<T>(pub T);

impl<T: AsRef<str> + Eq> Ord for Utf16<T> {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        cmp_utf16(self.0.as_ref(), other.0.as_ref())
    }
}

impl<T: AsRef<str> + Eq> PartialOrd for Utf16<T> {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

/// JavaScript `<` on strings: unsigned UTF-16 code units.
pub fn cmp_utf16(left: &str, right: &str) -> std::cmp::Ordering {
    // UTF-8 byte order and UTF-16 code-unit order agree on ASCII.
    if left.is_ascii() && right.is_ascii() {
        return left.cmp(right);
    }
    left.encode_utf16().cmp(right.encode_utf16())
}

#[cfg(test)]
mod tests {
    use super::{canonical, push_string};

    /// The run-copying escape gives the bytes of the per-character form for every character.
    #[test]
    fn push_string_matches_per_character_escapes() {
        fn reference(text: &str) -> String {
            let mut out = String::from("\"");
            for character in text.chars() {
                match character {
                    '"' => out.push_str("\\\""),
                    '\\' => out.push_str("\\\\"),
                    '\u{0008}' => out.push_str("\\b"),
                    '\u{000c}' => out.push_str("\\f"),
                    '\n' => out.push_str("\\n"),
                    '\r' => out.push_str("\\r"),
                    '\t' => out.push_str("\\t"),
                    ch if (ch as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", ch as u32)),
                    ch => out.push(ch),
                }
            }
            out.push('"');
            out
        }
        let mut all: String = (0u32..0x250).filter_map(char::from_u32).collect();
        all.push_str("café ☕ 𝄞 \u{e000}\u{ffff}\u{7f}\"\\");
        for text in [
            "",
            "plain",
            "\"",
            "\\\\",
            "a\u{0}b\u{1f}c",
            "end\n",
            all.as_str(),
        ] {
            let mut out = String::new();
            push_string(&mut out, text);
            assert_eq!(out, reference(text), "{text:?}");
        }
    }

    #[test]
    fn pass_report_round_trips() {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../bench/latency/golden/pass.stdout.json"
        );
        let bytes = std::fs::read(path).expect("golden pass report");
        let text = std::str::from_utf8(&bytes).expect("utf8");
        let value: serde_json::Value = serde_json::from_str(text.trim_end()).expect("json");
        let encoded = format!("{}\n", canonical(&value));
        assert_eq!(encoded.as_bytes(), bytes.as_slice());
    }
}
