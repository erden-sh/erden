//! JSON as JavaScript writes it: an object's keys in JavaScript property order, and `JSON.stringify(value, null, 2)`
//! indents.
//!
//! JavaScript property order: the keys that are array indices (canonical decimal integers 0 to 2^32 - 2) first, in
//! ascending numeric order, then the other keys in insertion order. `JSON.parse` builds objects that way and
//! `JSON.stringify` writes them that way, so `{"b":1,"1":2,"a":3,"0":4}` reads back as `{"0":4,"1":2,"b":1,"a":3}`.
//! Every [`Json::Object`] this module builds is in that order, and the writers order one built elsewhere.

use std::fmt::Write as _;

#[derive(Clone, Debug, PartialEq)]
pub enum Json {
    Null,
    Bool(bool),
    /// Integers only: every number Erden's answers print is a count.
    Integer(i64),
    String(String),
    Array(Vec<Json>),
    Object(Vec<(String, Json)>),
}

impl Json {
    pub fn object<const N: usize>(entries: [(&str, Json); N]) -> Self {
        Self::Object(js_property_order(
            entries
                .into_iter()
                .map(|(key, value)| (key.to_owned(), value))
                .collect(),
        ))
    }

    pub fn string(text: impl Into<String>) -> Self {
        Self::String(text.into())
    }

    pub fn optional_string(text: Option<&str>) -> Self {
        text.map_or(Self::Null, Self::string)
    }

    /// From a serde_json value whose maps came from this crate's own fixed key order (a `json!` with sorted keys is
    /// not; use [`Json::object`] for output).
    pub fn from_value(value: &serde_json::Value) -> Self {
        match value {
            serde_json::Value::Null => Self::Null,
            serde_json::Value::Bool(value) => Self::Bool(*value),
            serde_json::Value::Number(number) => Self::Integer(number.as_i64().unwrap_or_default()),
            serde_json::Value::String(text) => Self::String(text.clone()),
            serde_json::Value::Array(items) => {
                Self::Array(items.iter().map(Self::from_value).collect())
            }
            serde_json::Value::Object(map) => Self::Object(js_property_order(
                map.iter()
                    .map(|(key, value)| (key.clone(), Self::from_value(value)))
                    .collect(),
            )),
        }
    }

    /// `JSON.parse(text)` where every number is absent: `None` for anything else (a number, a lone surrogate, text
    /// that is not JSON). An object keeps its keys' first positions; a repeated key takes the last value, as
    /// `JSON.parse` does.
    pub fn parse(text: &str) -> Option<Self> {
        let mut parser = JsonParser {
            bytes: text.as_bytes(),
            text,
            index: 0,
        };
        let value = parser.value(0)?;
        parser.blank();
        (parser.index == parser.bytes.len()).then_some(value)
    }

    /// `JSON.stringify(value)`.
    pub fn compact(&self) -> String {
        match self {
            Self::Null => "null".into(),
            Self::Bool(value) => value.to_string(),
            Self::Integer(value) => value.to_string(),
            Self::String(text) => quote(text),
            Self::Array(items) => format!(
                "[{}]",
                items
                    .iter()
                    .map(Self::compact)
                    .collect::<Vec<_>>()
                    .join(",")
            ),
            Self::Object(entries) => format!(
                "{{{}}}",
                in_property_order(entries)
                    .into_iter()
                    .map(|(key, value)| format!("{}:{}", quote(key), value.compact()))
                    .collect::<Vec<_>>()
                    .join(",")
            ),
        }
    }

    /// `JSON.stringify(value, null, 2)`.
    pub fn pretty(&self) -> String {
        let mut out = String::new();
        self.write(&mut out, 0);
        out
    }

    fn write(&self, out: &mut String, depth: usize) {
        match self {
            Self::Null => out.push_str("null"),
            Self::Bool(value) => out.push_str(if *value { "true" } else { "false" }),
            Self::Integer(value) => {
                let _ = write!(out, "{value}");
            }
            Self::String(text) => out.push_str(&quote(text)),
            Self::Array(items) if items.is_empty() => out.push_str("[]"),
            Self::Object(entries) if entries.is_empty() => out.push_str("{}"),
            Self::Array(items) => {
                out.push('[');
                for (index, item) in items.iter().enumerate() {
                    out.push_str(if index == 0 { "\n" } else { ",\n" });
                    indent(out, depth + 1);
                    item.write(out, depth + 1);
                }
                out.push('\n');
                indent(out, depth);
                out.push(']');
            }
            Self::Object(entries) => {
                out.push('{');
                for (index, (key, value)) in in_property_order(entries).into_iter().enumerate() {
                    out.push_str(if index == 0 { "\n" } else { ",\n" });
                    indent(out, depth + 1);
                    out.push_str(&quote(key));
                    out.push_str(": ");
                    value.write(out, depth + 1);
                }
                out.push('\n');
                indent(out, depth);
                out.push('}');
            }
        }
    }
}

/// Whether `key` is an array index, which JavaScript orders before an object's other keys: the canonical decimal
/// text (no sign, no leading zero, no fraction) of an integer from 0 to 2^32 - 2.
pub fn is_array_index(key: &str) -> bool {
    let canonical = !key.is_empty()
        && key.bytes().all(|byte| byte.is_ascii_digit())
        && (key == "0" || !key.starts_with('0'));
    canonical
        && key
            .parse::<u64>()
            .is_ok_and(|index| index < u64::from(u32::MAX))
}

/// `entries` in JavaScript property order: array indices ascending, then the other keys as they came.
pub fn js_property_order<K: AsRef<str>, T>(entries: Vec<(K, T)>) -> Vec<(K, T)> {
    if !entries.iter().any(|(key, _)| is_array_index(key.as_ref())) {
        return entries;
    }
    let (mut indices, others): (Vec<_>, Vec<_>) = entries
        .into_iter()
        .partition(|(key, _)| is_array_index(key.as_ref()));
    indices.sort_by_key(|(key, _)| key.as_ref().parse::<u32>().unwrap_or_default());
    indices.extend(others);
    indices
}

/// The entries of an object, which may have been built outside this module, in JavaScript property order.
fn in_property_order(entries: &[(String, Json)]) -> Vec<(&String, &Json)> {
    js_property_order(entries.iter().map(|(key, value)| (key, value)).collect())
}

/// The nesting [`Json::parse`] reads: SPARQL results nest a few levels (deeper for nested triple terms).
const MAX_PARSE_DEPTH: usize = 512;

struct JsonParser<'a> {
    bytes: &'a [u8],
    text: &'a str,
    index: usize,
}

impl JsonParser<'_> {
    fn blank(&mut self) {
        while self
            .bytes
            .get(self.index)
            .is_some_and(|byte| matches!(byte, b' ' | b'\t' | b'\n' | b'\r'))
        {
            self.index += 1;
        }
    }

    fn literal(&mut self, word: &str, value: Json) -> Option<Json> {
        self.text[self.index..].starts_with(word).then(|| {
            self.index += word.len();
            value
        })
    }

    fn value(&mut self, depth: usize) -> Option<Json> {
        if depth > MAX_PARSE_DEPTH {
            return None;
        }
        self.blank();
        match *self.bytes.get(self.index)? {
            b'n' => self.literal("null", Json::Null),
            b't' => self.literal("true", Json::Bool(true)),
            b'f' => self.literal("false", Json::Bool(false)),
            b'"' => self.string().map(Json::String),
            b'[' => {
                self.index += 1;
                let mut items = Vec::new();
                self.blank();
                if self.bytes.get(self.index) == Some(&b']') {
                    self.index += 1;
                    return Some(Json::Array(items));
                }
                loop {
                    items.push(self.value(depth + 1)?);
                    self.blank();
                    match *self.bytes.get(self.index)? {
                        b',' => self.index += 1,
                        b']' => {
                            self.index += 1;
                            return Some(Json::Array(items));
                        }
                        _ => return None,
                    }
                }
            }
            b'{' => {
                self.index += 1;
                let mut entries: Vec<(String, Json)> = Vec::new();
                self.blank();
                if self.bytes.get(self.index) == Some(&b'}') {
                    self.index += 1;
                    return Some(Json::Object(js_property_order(entries)));
                }
                loop {
                    self.blank();
                    if self.bytes.get(self.index) != Some(&b'"') {
                        return None;
                    }
                    let key = self.string()?;
                    self.blank();
                    if self.bytes.get(self.index) != Some(&b':') {
                        return None;
                    }
                    self.index += 1;
                    let value = self.value(depth + 1)?;
                    match entries.iter_mut().find(|(seen, _)| *seen == key) {
                        Some(entry) => entry.1 = value,
                        None => entries.push((key, value)),
                    }
                    self.blank();
                    match *self.bytes.get(self.index)? {
                        b',' => self.index += 1,
                        b'}' => {
                            self.index += 1;
                            return Some(Json::Object(js_property_order(entries)));
                        }
                        _ => return None,
                    }
                }
            }
            // Numbers are left to the Node.js CLI: JavaScript's number formatting is not ported.
            _ => None,
        }
    }

    fn hex4(&mut self) -> Option<u32> {
        let digits = self.text.get(self.index..self.index + 4)?;
        if !digits.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return None;
        }
        self.index += 4;
        u32::from_str_radix(digits, 16).ok()
    }

    fn string(&mut self) -> Option<String> {
        self.index += 1;
        let mut out = String::new();
        loop {
            let start = self.index;
            while let Some(&byte) = self.bytes.get(self.index) {
                if byte == b'"' || byte == b'\\' || byte < 0x20 {
                    break;
                }
                self.index += 1;
            }
            out.push_str(&self.text[start..self.index]);
            match *self.bytes.get(self.index)? {
                b'"' => {
                    self.index += 1;
                    return Some(out);
                }
                b'\\' => {
                    self.index += 1;
                    let escape = *self.bytes.get(self.index)?;
                    self.index += 1;
                    match escape {
                        b'"' => out.push('"'),
                        b'\\' => out.push('\\'),
                        b'/' => out.push('/'),
                        b'b' => out.push('\u{8}'),
                        b'f' => out.push('\u{c}'),
                        b'n' => out.push('\n'),
                        b'r' => out.push('\r'),
                        b't' => out.push('\t'),
                        b'u' => {
                            let unit = self.hex4()?;
                            let code = if (0xD800..0xDC00).contains(&unit) {
                                if self.text.get(self.index..self.index + 2) != Some("\\u") {
                                    return None;
                                }
                                self.index += 2;
                                let low = self.hex4()?;
                                if !(0xDC00..0xE000).contains(&low) {
                                    return None;
                                }
                                0x10000 + ((unit - 0xD800) << 10) + (low - 0xDC00)
                            } else {
                                unit
                            };
                            out.push(char::from_u32(code)?);
                        }
                        _ => return None,
                    }
                }
                _ => return None,
            }
        }
    }
}

fn indent(out: &mut String, depth: usize) {
    for _ in 0..depth {
        out.push_str("  ");
    }
}

/// `JSON.stringify` of a string.
pub fn quote(text: &str) -> String {
    serde_json::to_string(text).unwrap_or_default()
}

/// `terminalSafeJson` (apps/cli/src/local-query.ts): C1 controls, the Arabic letter mark, bidi controls and the line
/// and paragraph separators as `\uXXXX`.
pub fn terminal_safe_json(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for character in text.chars() {
        let code = u32::from(character);
        if matches!(code, 0x7F..=0x9F | 0x61C | 0x200E | 0x200F | 0x2028 | 0x2029 | 0x202A..=0x202E | 0x2066..=0x2069)
        {
            let _ = write!(out, "\\u{code:04x}");
        } else {
            out.push(character);
        }
    }
    out
}

/// `terminalText` (apps/cli/src/registry.ts).
pub fn terminal_text(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for character in text.chars() {
        let code = u32::from(character);
        match character {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            _ if matches!(
                code,
                0x00..=0x1F | 0x7F..=0x9F | 0x61C | 0x200E | 0x200F | 0x2028 | 0x2029 | 0x202A..=0x202E | 0x2066..=0x206F
            ) =>
            {
                let _ = write!(out, "\\u{code:04x}");
            }
            _ => out.push(character),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pretty_matches_json_stringify() {
        let value = Json::object([
            ("a", Json::Array(vec![])),
            ("b", Json::Object(vec![])),
            (
                "c",
                Json::Array(vec![Json::Integer(1), Json::Null, Json::string("x\u{1}")]),
            ),
        ]);
        assert_eq!(
            value.pretty(),
            "{\n  \"a\": [],\n  \"b\": {},\n  \"c\": [\n    1,\n    null,\n    \"x\\u0001\"\n  ]\n}"
        );
        assert_eq!(terminal_text("a\\b\n\u{202e}"), "a\\\\b\\n\\u202e");
    }

    #[test]
    fn array_indices_at_their_boundaries() {
        for key in ["0", "1", "10", "4294967294"] {
            assert!(is_array_index(key), "{key}");
        }
        for key in [
            "",
            "01",
            "00",
            "4294967295",
            "4294967296",
            "-1",
            "1.0",
            "+1",
            " 1",
            "1e3",
            "\u{661}",
        ] {
            assert!(!is_array_index(key), "{key}");
        }
    }

    /// `JSON.stringify(JSON.parse(text))` in Node.js, for each object here (string values: this reader takes no
    /// numbers).
    #[test]
    fn objects_follow_javascript_property_order() {
        for (text, expected) in [
            (
                r#"{"b":"v1","1":"v2","a":"v3","0":"v4"}"#,
                r#"{"0":"v4","1":"v2","b":"v1","a":"v3"}"#,
            ),
            (
                r#"{"4294967295":"v1","4294967294":"v2","01":"v3","-1":"v4","1.0":"v5","0":"v6"}"#,
                r#"{"0":"v6","4294967294":"v2","4294967295":"v1","01":"v3","-1":"v4","1.0":"v5"}"#,
            ),
            (
                r#"{"10":"v1","9":"v2","x":{"2":"v3","1":"v4"}}"#,
                r#"{"9":"v2","10":"v1","x":{"1":"v4","2":"v3"}}"#,
            ),
            (r#"{"1":"v1","a":"v2","1":"v3"}"#, r#"{"1":"v3","a":"v2"}"#),
        ] {
            let parsed = Json::parse(text).unwrap();
            assert_eq!(parsed.compact(), expected, "{text}");
            assert_eq!(Json::parse(&parsed.pretty()).unwrap(), parsed, "{text}");
        }
        // An object built in code is written in that order too.
        let built = Json::Object(vec![
            ("2".into(), Json::Integer(1)),
            ("a".into(), Json::Integer(2)),
            ("1".into(), Json::Integer(3)),
        ]);
        assert_eq!(built.compact(), r#"{"1":3,"2":1,"a":2}"#);
        assert_eq!(built.pretty(), "{\n  \"1\": 3,\n  \"2\": 1,\n  \"a\": 2\n}");
        assert_eq!(
            Json::object([("2", Json::Null), ("1", Json::Null)]),
            Json::Object(vec![("1".into(), Json::Null), ("2".into(), Json::Null)])
        );
    }
}
