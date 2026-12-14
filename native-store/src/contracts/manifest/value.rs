//! The JavaScript values a manifest parser hands to the manifest rules: strings are UTF-16 (a JSON `\ud800` escape
//! survives, as in JavaScript), numbers are doubles, and objects keep JavaScript's own-key order (integer-like keys
//! first, ascending, then the others in insertion order).

use std::cmp::Ordering;

/// A JavaScript string: UTF-16 code units.
pub type JsStr = Vec<u16>;

/// The UTF-16 code units of a Rust string.
pub fn js(value: &str) -> JsStr {
    value.encode_utf16().collect()
}

/// A Rust string from UTF-16, each lone surrogate as U+FFFD (what Node.js writes to a UTF-8 stream).
pub fn lossy(value: &[u16]) -> String {
    String::from_utf16_lossy(value)
}

/// `String.prototype.isWellFormed`.
pub fn is_well_formed(value: &[u16]) -> bool {
    char::decode_utf16(value.iter().copied()).all(|item| item.is_ok())
}

/// The string when it is well formed.
pub fn well_formed(value: &[u16]) -> Option<String> {
    String::from_utf16(value).ok()
}

/// `JSON.stringify` of a JavaScript string.
pub fn json_quote(value: &[u16]) -> String {
    let mut out = String::new();
    erden_package_format::json::push_json_utf16(&mut out, value);
    out
}

/// JavaScript's `<` on strings: UTF-16 code unit order.
pub fn compare_js(left: &[u16], right: &[u16]) -> Ordering {
    left.cmp(right)
}

/// Whether a property key is an array index (a canonical decimal below 2^32 - 1), which JavaScript orders first.
pub fn array_index(key: &[u16]) -> Option<u32> {
    if key.is_empty() || key.len() > 10 {
        return None;
    }
    if key.len() > 1 && key[0] == u16::from(b'0') {
        return None;
    }
    let mut value: u64 = 0;
    for unit in key {
        if !(u16::from(b'0')..=u16::from(b'9')).contains(unit) {
            return None;
        }
        value = value * 10 + u64::from(unit - u16::from(b'0'));
    }
    if value >= u64::from(u32::MAX) {
        return None;
    }
    Some(value as u32)
}

#[derive(Debug, Clone, PartialEq)]
pub enum JsValue {
    Null,
    Bool(bool),
    Number(f64),
    /// A `bigint` (TOML integers beyond the safe range), as its decimal text.
    BigInt(String),
    String(JsStr),
    Array(Vec<JsValue>),
    Object(JsObject),
}

impl JsValue {
    /// `typeof value === 'object' && value !== null && !Array.isArray(value)`.
    pub fn as_record(&self) -> Option<&JsObject> {
        match self {
            Self::Object(object) => Some(object),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<&[u16]> {
        match self {
            Self::String(value) => Some(value),
            _ => None,
        }
    }

    pub fn string(value: &str) -> Self {
        Self::String(js(value))
    }
}

/// A plain object's own enumerable string-keyed properties in JavaScript order.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct JsObject {
    entries: Vec<(JsStr, JsValue)>,
}

impl JsObject {
    pub fn new() -> Self {
        Self::default()
    }

    /// `object[key] = value`: an existing key keeps its place; a new array index goes among the indices in
    /// ascending order, any other new key last.
    pub fn set(&mut self, key: JsStr, value: JsValue) {
        if let Some(entry) = self.entries.iter_mut().find(|(name, _)| *name == key) {
            entry.1 = value;
            return;
        }
        if let Some(index) = array_index(&key) {
            let position = self
                .entries
                .iter()
                .position(|(name, _)| array_index(name).is_none_or(|other| other > index))
                .unwrap_or(self.entries.len());
            self.entries.insert(position, (key, value));
        } else {
            self.entries.push((key, value));
        }
    }

    pub fn get(&self, key: &str) -> Option<&JsValue> {
        let key = js(key);
        self.entries
            .iter()
            .find(|(name, _)| *name == key)
            .map(|(_, value)| value)
    }

    pub fn has(&self, key: &str) -> bool {
        self.get(key).is_some()
    }

    /// `Object.keys`.
    pub fn keys(&self) -> impl Iterator<Item = &JsStr> {
        self.entries.iter().map(|(name, _)| name)
    }

    pub fn entries(&self) -> &[(JsStr, JsValue)] {
        &self.entries
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// `Object.keys(object).sort(compareCodePoints)`.
    pub fn sorted_keys(&self) -> Vec<&JsStr> {
        let mut keys: Vec<&JsStr> = self.keys().collect();
        keys.sort_by(|left, right| compare_js(left, right));
        keys
    }
}

/// `Object.fromEntries(entries)` as an ordered list: JavaScript's own-key order of the resulting object.
pub fn js_object_order<V: Clone>(entries: &[(String, V)]) -> Vec<(String, V)> {
    let mut object: Vec<(JsStr, usize)> = Vec::new();
    let mut values: Vec<(String, V)> = Vec::new();
    for (key, value) in entries {
        let units = js(key);
        if let Some(found) = object.iter().find(|(name, _)| *name == units) {
            values[found.1].1 = value.clone();
            continue;
        }
        let slot = values.len();
        values.push((key.clone(), value.clone()));
        if let Some(index) = array_index(&units) {
            let position = object
                .iter()
                .position(|(name, _)| array_index(name).is_none_or(|other| other > index))
                .unwrap_or(object.len());
            object.insert(position, (units, slot));
        } else {
            object.push((units, slot));
        }
    }
    object
        .into_iter()
        .map(|(_, slot)| values[slot].clone())
        .collect()
}

/// `JSON.stringify(value, null, indent)` for plain data.
pub fn json_stringify(value: &JsValue, indent: usize) -> String {
    let mut out = String::new();
    write_json(&mut out, value, indent, 0);
    out
}

fn write_json(out: &mut String, value: &JsValue, indent: usize, depth: usize) {
    match value {
        JsValue::Null => out.push_str("null"),
        JsValue::Bool(flag) => out.push_str(if *flag { "true" } else { "false" }),
        JsValue::Number(number) => {
            if number.is_finite() {
                out.push_str(&erden_package_format::js::number_to_string(*number));
            } else {
                out.push_str("null");
            }
        }
        JsValue::BigInt(text) => out.push_str(text),
        JsValue::String(text) => out.push_str(&json_quote(text)),
        JsValue::Array(items) => {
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
                write_json(out, item, indent, depth + 1);
            }
            newline(out, indent, depth);
            out.push(']');
        }
        JsValue::Object(object) => {
            if object.is_empty() {
                out.push_str("{}");
                return;
            }
            out.push('{');
            for (index, (key, item)) in object.entries().iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                newline(out, indent, depth + 1);
                out.push_str(&json_quote(key));
                out.push(':');
                if indent > 0 {
                    out.push(' ');
                }
                write_json(out, item, indent, depth + 1);
            }
            newline(out, indent, depth);
            out.push('}');
        }
    }
}

fn newline(out: &mut String, indent: usize, depth: usize) {
    if indent > 0 {
        out.push('\n');
        for _ in 0..indent * depth {
            out.push(' ');
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn integer_keys_come_first() {
        let mut object = JsObject::new();
        for key in ["b", "10", "a", "2", "4294967295", "01"] {
            object.set(js(key), JsValue::Null);
        }
        let keys: Vec<String> = object.keys().map(|key| lossy(key)).collect();
        assert_eq!(keys, ["2", "10", "b", "a", "4294967295", "01"]);
    }
}
