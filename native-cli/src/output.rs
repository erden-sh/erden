//! Writing what the Node.js CLI writes: its terminal escaping and its JSON.
//!
//! JSON: `JSON.stringify` keeps an object's insertion order. serde_json's `Value` sorts keys (its `preserve_order`
//! feature must stay off: Cargo would turn it on for the linked native gate too, and change its reports), so build an
//! output document as a `#[derive(Serialize)]` struct, whose fields serialize in declaration order, and write it with
//! `json` or `json_pretty`. No output here has keys that come from data; one that does is written in JavaScript
//! property order (array-index keys first, ascending; see native-query's js_json.rs and native-gate's canonical.rs). Numbers: serde writes an `f64` as `1.0` where JavaScript writes `1`; use integer types for
//! integral values, and hand a non-integral number off until a port needs JavaScript's number formatting.
#![allow(dead_code)] // The ports use them.

use serde::Serialize;

/// `terminalText` of apps/cli/src/recovery.ts (and the CLI's other renderers): a backslash doubled, and each control,
/// bidirectional-format and line-separator character written as `\uXXXX`, so that a value cannot move the cursor,
/// reorder a line or start a new one.
pub fn terminal_text(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for character in value.chars() {
        let code = u32::from(character);
        let escaped = matches!(code,
            0x00..=0x1f | 0x7f..=0x9f | 0x061c | 0x200e | 0x200f | 0x2028 | 0x2029 | 0x202a..=0x202e | 0x2066..=0x206f);
        if character == '\\' {
            out.push_str("\\\\");
        } else if escaped {
            out.push_str(&format!("\\u{code:04x}"));
        } else {
            out.push(character);
        }
    }
    out
}

/// `JSON.stringify(value)` of a string.
pub fn json_string(value: &str) -> String {
    serde_json::to_string(value).unwrap_or_default()
}

/// `JSON.stringify(value)`: compact, in field order.
pub fn json<T: Serialize + ?Sized>(value: &T) -> Vec<u8> {
    serde_json::to_vec(value).unwrap_or_default()
}

/// `JSON.stringify(value, null, 4)`: four-space indentation, `[]` and `{}` when empty. Without a trailing newline:
/// most commands print it with one (`${...}\n`).
pub fn json_pretty<T: Serialize + ?Sized>(value: &T) -> Vec<u8> {
    let mut out = Vec::new();
    let formatter = serde_json::ser::PrettyFormatter::with_indent(b"    ");
    let mut serializer = serde_json::Serializer::with_formatter(&mut out, formatter);
    if value.serialize(&mut serializer).is_err() {
        return Vec::new();
    }
    out
}

#[cfg(test)]
mod tests {
    use serde::Serialize;

    use super::{json, json_pretty, terminal_text};

    #[test]
    fn escapes_like_terminal_text() {
        assert_eq!(terminal_text("a\\b"), "a\\\\b");
        assert_eq!(
            terminal_text("x\u{7}\u{9f}\u{202e}\u{2028}é"),
            "x\\u0007\\u009f\\u202e\\u2028é"
        );
        assert_eq!(terminal_text("plain text"), "plain text");
    }

    #[derive(Serialize)]
    struct Document<'a> {
        schema: &'a str,
        count: u64,
        items: Vec<&'a str>,
        empty: Vec<u8>,
        #[serde(skip_serializing_if = "Option::is_none")]
        absent: Option<&'a str>,
    }

    #[test]
    fn writes_json_like_json_stringify() {
        let document = Document {
            schema: "z/v1",
            count: 2,
            items: vec!["a\u{7}"],
            empty: Vec::new(),
            absent: None,
        };
        assert_eq!(
            String::from_utf8(json(&document)).unwrap(),
            r#"{"schema":"z/v1","count":2,"items":["a\u0007"],"empty":[]}"#
        );
        assert_eq!(
            String::from_utf8(json_pretty(&document)).unwrap(),
            "{\n    \"schema\": \"z/v1\",\n    \"count\": 2,\n    \"items\": [\n        \"a\\u0007\"\n    ],\n    \"empty\": []\n}"
        );
    }
}
