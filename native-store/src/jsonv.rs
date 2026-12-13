//! JavaScript JSON values: `JSON.parse` (by way of the package-format parser, which keeps V8's semantics) and
//! `JSON.stringify(value)` / `JSON.stringify(value, null, 2)`, including JavaScript's property order (integer-like keys
//! first, ascending, then the others in insertion order). Strings are UTF-16 so that an escaped lone surrogate
//! survives a round trip, as it does in JavaScript.

use erden_package_format::js::number_to_string;
use erden_package_format::json::{self, Document, Node, NodeId, push_json_utf16};

#[derive(Debug, Clone, PartialEq)]
pub enum JsonValue {
    Null,
    Bool(bool),
    Number(f64),
    String(Vec<u16>),
    Array(Vec<JsonValue>),
    /// Entries in insertion order (a repeated key replaced in place, as `JSON.parse` does).
    Object(Vec<(Vec<u16>, JsonValue)>),
}

/// A JSON object built in Rust, from string keys.
pub fn object(entries: Vec<(&str, JsonValue)>) -> JsonValue {
    JsonValue::Object(
        entries
            .into_iter()
            .map(|(key, value)| (key.encode_utf16().collect(), value))
            .collect(),
    )
}

pub fn string(value: &str) -> JsonValue {
    JsonValue::String(value.encode_utf16().collect())
}

pub fn number(value: f64) -> JsonValue {
    JsonValue::Number(value)
}

pub fn strings<S: AsRef<str>>(values: &[S]) -> JsonValue {
    JsonValue::Array(values.iter().map(|value| string(value.as_ref())).collect())
}

/// The canonical array index a key names, if any (`"0"`, `"17"`, below 2^32 - 1).
fn array_index(key: &[u16]) -> Option<u32> {
    if key.is_empty()
        || key.len() > 10
        || !key
            .iter()
            .all(|unit| (b'0' as u16..=b'9' as u16).contains(unit))
    {
        return None;
    }
    if key.len() > 1 && key[0] == b'0' as u16 {
        return None;
    }
    let value: u64 = key
        .iter()
        .fold(0, |total, unit| total * 10 + u64::from(unit - b'0' as u16));
    (value < u64::from(u32::MAX)).then_some(value as u32)
}

/// Own enumerable keys in JavaScript's order.
fn ordered(entries: &[(Vec<u16>, JsonValue)]) -> Vec<&(Vec<u16>, JsonValue)> {
    let mut indices: Vec<(u32, &(Vec<u16>, JsonValue))> = Vec::new();
    let mut names = Vec::new();
    for entry in entries {
        match array_index(&entry.0) {
            Some(index) => indices.push((index, entry)),
            None => names.push(entry),
        }
    }
    indices.sort_by_key(|(index, _)| *index);
    indices
        .into_iter()
        .map(|(_, entry)| entry)
        .chain(names)
        .collect()
}

impl JsonValue {
    /// `JSON.parse` of text.
    pub fn parse(text: &str) -> Option<JsonValue> {
        let document = json::parse(text).ok()?;
        convert(&document, document.root, 0)
    }

    /// The value as a well-formed Rust string.
    pub fn as_str(&self) -> Option<String> {
        match self {
            JsonValue::String(units) => String::from_utf16(units).ok(),
            _ => None,
        }
    }

    pub fn as_f64(&self) -> Option<f64> {
        match self {
            JsonValue::Number(value) => Some(*value),
            _ => None,
        }
    }

    pub fn as_array(&self) -> Option<&[JsonValue]> {
        match self {
            JsonValue::Array(items) => Some(items),
            _ => None,
        }
    }

    /// `object[key]` for an own property.
    pub fn get(&self, key: &str) -> Option<&JsonValue> {
        let JsonValue::Object(entries) = self else {
            return None;
        };
        let key: Vec<u16> = key.encode_utf16().collect();
        entries
            .iter()
            .find(|(name, _)| *name == key)
            .map(|(_, value)| value)
    }

    /// Whether this is an object with exactly these own keys.
    pub fn has_exact_keys(&self, keys: &[&str]) -> bool {
        let JsonValue::Object(entries) = self else {
            return false;
        };
        entries.len() == keys.len() && keys.iter().all(|key| self.get(key).is_some())
    }

    /// `JSON.stringify(value)`.
    pub fn stringify(&self) -> String {
        let mut out = String::new();
        self.write(&mut out, None, 0);
        out
    }

    /// `JSON.stringify(value, null, 2)`.
    pub fn stringify_pretty(&self) -> String {
        let mut out = String::new();
        self.write(&mut out, Some(2), 0);
        out
    }

    fn write(&self, out: &mut String, indent: Option<usize>, depth: usize) {
        match self {
            JsonValue::Null => out.push_str("null"),
            JsonValue::Bool(value) => out.push_str(if *value { "true" } else { "false" }),
            JsonValue::Number(value) => {
                if value.is_finite() {
                    out.push_str(&number_to_string(*value));
                } else {
                    out.push_str("null");
                }
            }
            JsonValue::String(units) => push_json_utf16(out, units),
            JsonValue::Array(items) => {
                if items.is_empty() {
                    out.push_str("[]");
                    return;
                }
                out.push('[');
                for (index, item) in items.iter().enumerate() {
                    if index > 0 {
                        out.push(',');
                    }
                    newline(out, indent, depth + 1);
                    item.write(out, indent, depth + 1);
                }
                newline(out, indent, depth);
                out.push(']');
            }
            JsonValue::Object(entries) => {
                if entries.is_empty() {
                    out.push_str("{}");
                    return;
                }
                out.push('{');
                for (index, (key, value)) in ordered(entries).into_iter().enumerate() {
                    if index > 0 {
                        out.push(',');
                    }
                    newline(out, indent, depth + 1);
                    push_json_utf16(out, key);
                    out.push(':');
                    if indent.is_some() {
                        out.push(' ');
                    }
                    value.write(out, indent, depth + 1);
                }
                newline(out, indent, depth);
                out.push('}');
            }
        }
    }
}

fn newline(out: &mut String, indent: Option<usize>, depth: usize) {
    if let Some(width) = indent {
        out.push('\n');
        for _ in 0..width * depth {
            out.push(' ');
        }
    }
}

/// Nesting beyond this is refused (treated as unparseable) rather than recursed into: no marker nests deeper than a
/// handful of levels.
const MAX_DEPTH: usize = 2_048;

fn convert(document: &Document, id: NodeId, depth: usize) -> Option<JsonValue> {
    if depth > MAX_DEPTH {
        return None;
    }
    Some(match document.node(id) {
        Node::Null => JsonValue::Null,
        Node::Bool(value) => JsonValue::Bool(*value),
        Node::Number(value) => JsonValue::Number(*value),
        Node::String(units) => JsonValue::String(units.clone()),
        Node::Array(items) => JsonValue::Array(
            items
                .iter()
                .map(|item| convert(document, *item, depth + 1))
                .collect::<Option<_>>()?,
        ),
        Node::Object(entries) => JsonValue::Object(
            entries
                .iter()
                .map(|(key, value)| Some((key.clone(), convert(document, *value, depth + 1)?)))
                .collect::<Option<_>>()?,
        ),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn javascript_key_order_and_pretty_print() {
        let value = JsonValue::parse(r#"{"b":1,"2":[],"a":{"x":[1,"y"]},"1":{}}"#).expect("json");
        assert_eq!(
            value.stringify(),
            r#"{"1":{},"2":[],"b":1,"a":{"x":[1,"y"]}}"#
        );
        assert_eq!(
            value.stringify_pretty(),
            "{\n  \"1\": {},\n  \"2\": [],\n  \"b\": 1,\n  \"a\": {\n    \"x\": [\n      1,\n      \"y\"\n    ]\n  }\n}"
        );
    }
}
