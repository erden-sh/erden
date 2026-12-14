//! `JSON.parse` as V8 does it, for the generated manifest: strict ECMA-404 syntax, strings as UTF-16 (so an escaped
//! unpaired surrogate survives, as it does in JavaScript), numbers as doubles, the last duplicate key winning, and no
//! nesting limit. The parse is iterative and the values live in an arena, so deep nesting cannot overflow the stack.
//! Written from ECMA-404 and ECMA-262's `JSON.parse`, not ported from V8: no V8 code is in this file.

pub type NodeId = usize;

#[derive(Debug)]
pub enum Node {
    Null,
    Bool(bool),
    Number(f64),
    String(Vec<u16>),
    Array(Vec<NodeId>),
    /// Keys in first-insertion order; a repeated key replaces the value in place.
    Object(Vec<(Vec<u16>, NodeId)>),
}

#[derive(Debug)]
pub struct Document {
    pub nodes: Vec<Node>,
    pub root: NodeId,
}

impl Document {
    pub fn node(&self, id: NodeId) -> &Node {
        &self.nodes[id]
    }

    /// An object's own property, as `object[key]` reads it.
    pub fn get(&self, id: NodeId, key: &str) -> Option<NodeId> {
        match self.node(id) {
            Node::Object(entries) => {
                let key: Vec<u16> = key.encode_utf16().collect();
                entries
                    .iter()
                    .find(|(name, _)| *name == key)
                    .map(|(_, value)| *value)
            }
            _ => None,
        }
    }
}

enum Frame {
    Array(NodeId),
    Object(NodeId, Option<Vec<u16>>),
}

struct Parser<'a> {
    bytes: &'a [u8],
    text: &'a str,
    position: usize,
    nodes: Vec<Node>,
}

pub struct SyntaxError;

impl<'a> Parser<'a> {
    fn skip_whitespace(&mut self) {
        while let Some(&byte) = self.bytes.get(self.position) {
            if matches!(byte, b' ' | b'\t' | b'\n' | b'\r') {
                self.position += 1;
            } else {
                break;
            }
        }
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.position).copied()
    }

    fn expect_literal(&mut self, literal: &str) -> Result<(), SyntaxError> {
        if self.bytes[self.position..].starts_with(literal.as_bytes()) {
            self.position += literal.len();
            Ok(())
        } else {
            Err(SyntaxError)
        }
    }

    fn push(&mut self, node: Node) -> NodeId {
        self.nodes.push(node);
        self.nodes.len() - 1
    }

    fn parse_number(&mut self) -> Result<f64, SyntaxError> {
        let start = self.position;
        if self.peek() == Some(b'-') {
            self.position += 1;
        }
        match self.peek() {
            Some(b'0') => self.position += 1,
            Some(b'1'..=b'9') => {
                while matches!(self.peek(), Some(b'0'..=b'9')) {
                    self.position += 1;
                }
            }
            _ => return Err(SyntaxError),
        }
        if self.peek() == Some(b'.') {
            self.position += 1;
            if !matches!(self.peek(), Some(b'0'..=b'9')) {
                return Err(SyntaxError);
            }
            while matches!(self.peek(), Some(b'0'..=b'9')) {
                self.position += 1;
            }
        }
        if matches!(self.peek(), Some(b'e' | b'E')) {
            self.position += 1;
            if matches!(self.peek(), Some(b'+' | b'-')) {
                self.position += 1;
            }
            if !matches!(self.peek(), Some(b'0'..=b'9')) {
                return Err(SyntaxError);
            }
            while matches!(self.peek(), Some(b'0'..=b'9')) {
                self.position += 1;
            }
        }
        self.text[start..self.position]
            .parse::<f64>()
            .map_err(|_| SyntaxError)
    }

    fn parse_string(&mut self) -> Result<Vec<u16>, SyntaxError> {
        // At the opening quote.
        self.position += 1;
        let mut out: Vec<u16> = Vec::new();
        loop {
            let rest = &self.text[self.position..];
            let mut chars = rest.chars();
            let character = chars.next().ok_or(SyntaxError)?;
            self.position += character.len_utf8();
            match character {
                '"' => return Ok(out),
                '\\' => {
                    let escape = self.peek().ok_or(SyntaxError)?;
                    self.position += 1;
                    match escape {
                        b'"' => out.push(0x22),
                        b'\\' => out.push(0x5C),
                        b'/' => out.push(0x2F),
                        b'b' => out.push(0x08),
                        b'f' => out.push(0x0C),
                        b'n' => out.push(0x0A),
                        b'r' => out.push(0x0D),
                        b't' => out.push(0x09),
                        b'u' => {
                            let hex = self
                                .text
                                .get(self.position..self.position + 4)
                                .ok_or(SyntaxError)?;
                            if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
                                return Err(SyntaxError);
                            }
                            out.push(u16::from_str_radix(hex, 16).map_err(|_| SyntaxError)?);
                            self.position += 4;
                        }
                        _ => return Err(SyntaxError),
                    }
                }
                control if (control as u32) < 0x20 => return Err(SyntaxError),
                other => {
                    let mut buffer = [0u16; 2];
                    out.extend_from_slice(other.encode_utf16(&mut buffer));
                }
            }
        }
    }

    /// One scalar value, or the start of a container (pushed on `stack`).
    fn parse_value_start(&mut self, stack: &mut Vec<Frame>) -> Result<Option<NodeId>, SyntaxError> {
        self.skip_whitespace();
        match self.peek().ok_or(SyntaxError)? {
            b'{' => {
                self.position += 1;
                let id = self.push(Node::Object(Vec::new()));
                stack.push(Frame::Object(id, None));
                Ok(None)
            }
            b'[' => {
                self.position += 1;
                let id = self.push(Node::Array(Vec::new()));
                stack.push(Frame::Array(id));
                Ok(None)
            }
            b'"' => {
                let value = self.parse_string()?;
                Ok(Some(self.push(Node::String(value))))
            }
            b't' => {
                self.expect_literal("true")?;
                Ok(Some(self.push(Node::Bool(true))))
            }
            b'f' => {
                self.expect_literal("false")?;
                Ok(Some(self.push(Node::Bool(false))))
            }
            b'n' => {
                self.expect_literal("null")?;
                Ok(Some(self.push(Node::Null)))
            }
            b'-' | b'0'..=b'9' => {
                let value = self.parse_number()?;
                Ok(Some(self.push(Node::Number(value))))
            }
            _ => Err(SyntaxError),
        }
    }

    fn attach(&mut self, frame: &mut Frame, value: NodeId) {
        match frame {
            Frame::Array(id) => {
                if let Node::Array(items) = &mut self.nodes[*id] {
                    items.push(value);
                }
            }
            Frame::Object(id, key) => {
                let key = key.take().unwrap_or_default();
                if let Node::Object(entries) = &mut self.nodes[*id] {
                    if let Some(entry) = entries.iter_mut().find(|(name, _)| *name == key) {
                        entry.1 = value;
                    } else {
                        entries.push((key, value));
                    }
                }
            }
        }
    }

    fn parse(mut self) -> Result<Document, SyntaxError> {
        let mut stack: Vec<Frame> = Vec::new();
        // `pending` is a value completed at this step, to be attached to the innermost open container.
        let mut pending = self.parse_value_start(&mut stack)?;
        // Whether the innermost container has just been opened (so `]`/`}` may close it at once).
        let mut fresh = pending.is_none();
        loop {
            if let Some(value) = pending.take() {
                let Some(frame) = stack.last_mut() else {
                    self.skip_whitespace();
                    if self.position != self.bytes.len() {
                        return Err(SyntaxError);
                    }
                    return Ok(Document {
                        nodes: self.nodes,
                        root: value,
                    });
                };
                let mut frame = std::mem::replace(frame, Frame::Array(usize::MAX));
                self.attach(&mut frame, value);
                *stack.last_mut().expect("frame") = frame;
                fresh = false;
            }
            self.skip_whitespace();
            let top = stack.last().ok_or(SyntaxError)?;
            let (is_object, id) = match top {
                Frame::Array(id) => (false, *id),
                Frame::Object(id, _) => (true, *id),
            };
            let close = if is_object { b'}' } else { b']' };
            if self.peek() == Some(close) {
                self.position += 1;
                stack.pop();
                pending = Some(id);
                continue;
            }
            if !fresh {
                if self.peek() != Some(b',') {
                    return Err(SyntaxError);
                }
                self.position += 1;
                self.skip_whitespace();
            }
            if is_object {
                if self.peek() != Some(b'"') {
                    return Err(SyntaxError);
                }
                let key = self.parse_string()?;
                self.skip_whitespace();
                if self.peek() != Some(b':') {
                    return Err(SyntaxError);
                }
                self.position += 1;
                if let Some(Frame::Object(_, slot)) = stack.last_mut() {
                    *slot = Some(key);
                }
            }
            pending = self.parse_value_start(&mut stack)?;
            fresh = pending.is_none();
        }
    }
}

/// `JSON.parse` of already-decoded text.
pub fn parse(text: &str) -> Result<Document, SyntaxError> {
    Parser {
        bytes: text.as_bytes(),
        text,
        position: 0,
        nodes: Vec::new(),
    }
    .parse()
}

/// `JSON.stringify` of a UTF-16 string: well-formed strings as usual, unpaired surrogates as lowercase `\udxxx`.
pub fn push_json_utf16(out: &mut String, value: &[u16]) {
    out.push('"');
    for item in char::decode_utf16(value.iter().copied()) {
        match item {
            Ok(character) => {
                let mut buffer = [0u8; 4];
                crate::js::push_json_escaped(out, character.encode_utf8(&mut buffer));
            }
            Err(error) => out.push_str(&format!("\\u{:04x}", error.unpaired_surrogate())),
        }
    }
    out.push('"');
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ok(text: &str) -> bool {
        parse(text).is_ok()
    }

    #[test]
    fn syntax() {
        assert!(ok("{}"));
        assert!(ok("[]"));
        assert!(ok(
            " [1, -0, 1.5e3, \"a\\ud800\", true, null, {\"a\": [ ]}] "
        ));
        assert!(!ok("[1,]"));
        assert!(!ok("{\"a\":1,}"));
        assert!(!ok("[01]"));
        assert!(!ok("[1.]"));
        assert!(!ok("[,1]"));
        assert!(!ok("{,}"));
        assert!(!ok("[1 2]"));
        assert!(!ok("\"\t\""));
        assert!(!ok("[] x"));
        assert!(ok(&format!(
            "{}{}",
            "[".repeat(100_000),
            "]".repeat(100_000)
        )));
    }

    #[test]
    fn last_key_wins() {
        let document = parse("{\"a\":1,\"a\":2}").ok().expect("parse");
        let value = document.get(document.root, "a").expect("a");
        assert!(matches!(document.node(value), Node::Number(n) if *n == 2.0));
    }
}
