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
    out.push('"');
    for character in text.chars() {
        match character {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\u{0008}' => out.push_str("\\b"),
            '\u{000c}' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            ch if (ch as u32) < 0x20 => {
                out.push_str(&format!("\\u{ch:04x}", ch = ch as u32));
            }
            ch => out.push(ch),
        }
    }
    out.push('"');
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
    use super::canonical;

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
