// Ported code: a port of jsonc-parser 3.3.1 (https://github.com/microsoft/node-jsonc-parser),
// Copyright (c) Microsoft, under the MIT License. The license text is in
// native-cli/qualification/ported/jsonc-parser@3.3.1/LICENSE.md (PORTED.json).
//! A port of jsonc-parser 3.3.1 (MIT, Microsoft): the scanner, `visit` and `parseTree` with their error recovery, and
//! `getNodeValue`. Offsets are UTF-16 code units, as in JavaScript.

use super::value::{JsObject, JsStr, JsValue};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Token {
    OpenBrace,
    CloseBrace,
    OpenBracket,
    CloseBracket,
    Comma,
    Colon,
    Null,
    True,
    False,
    String,
    Number,
    LineComment,
    BlockComment,
    LineBreak,
    Trivia,
    Unknown,
    Eof,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ScanError {
    None,
    UnexpectedEndOfComment,
    UnexpectedEndOfString,
    UnexpectedEndOfNumber,
    InvalidUnicode,
    InvalidEscapeCharacter,
    InvalidCharacter,
}

/// `ParseErrorCode`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParseErrorCode {
    InvalidSymbol,
    InvalidNumberFormat,
    PropertyNameExpected,
    ValueExpected,
    ColonExpected,
    CommaExpected,
    CloseBraceExpected,
    CloseBracketExpected,
    EndOfFileExpected,
    InvalidCommentToken,
    UnexpectedEndOfComment,
    UnexpectedEndOfString,
    UnexpectedEndOfNumber,
    InvalidUnicode,
    InvalidEscapeCharacter,
    InvalidCharacter,
}

impl ParseErrorCode {
    /// `printParseErrorCode`.
    pub fn name(self) -> &'static str {
        match self {
            Self::InvalidSymbol => "InvalidSymbol",
            Self::InvalidNumberFormat => "InvalidNumberFormat",
            Self::PropertyNameExpected => "PropertyNameExpected",
            Self::ValueExpected => "ValueExpected",
            Self::ColonExpected => "ColonExpected",
            Self::CommaExpected => "CommaExpected",
            Self::CloseBraceExpected => "CloseBraceExpected",
            Self::CloseBracketExpected => "CloseBracketExpected",
            Self::EndOfFileExpected => "EndOfFileExpected",
            Self::InvalidCommentToken => "InvalidCommentToken",
            Self::UnexpectedEndOfComment => "UnexpectedEndOfComment",
            Self::UnexpectedEndOfString => "UnexpectedEndOfString",
            Self::UnexpectedEndOfNumber => "UnexpectedEndOfNumber",
            Self::InvalidUnicode => "InvalidUnicode",
            Self::InvalidEscapeCharacter => "InvalidEscapeCharacter",
            Self::InvalidCharacter => "InvalidCharacter",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ParseError {
    pub error: ParseErrorCode,
    pub offset: usize,
    pub length: usize,
}

const CR: u16 = 13;
const LF: u16 = 10;

fn is_white_space(unit: u16) -> bool {
    unit == 32 || unit == 9
}

fn is_line_break(unit: u16) -> bool {
    unit == LF || unit == CR
}

fn is_digit(unit: u16) -> bool {
    (48..=57).contains(&unit)
}

struct Scanner<'a> {
    text: &'a [u16],
    pos: usize,
    value: JsStr,
    token_offset: usize,
    token: Token,
    scan_error: ScanError,
}

impl<'a> Scanner<'a> {
    fn new(text: &'a [u16]) -> Self {
        Self {
            text,
            pos: 0,
            value: Vec::new(),
            token_offset: 0,
            token: Token::Unknown,
            scan_error: ScanError::None,
        }
    }

    /// `charCodeAt`, with NaN (past the end) as None.
    fn at(&self, position: usize) -> Option<u16> {
        self.text.get(position).copied()
    }

    fn scan_hex_digits(&mut self, count: usize) -> i64 {
        let mut digits = 0;
        let mut value: i64 = 0;
        while digits < count {
            let Some(unit) = self.at(self.pos) else { break };
            let digit = match unit {
                48..=57 => unit - 48,
                65..=70 => unit - 65 + 10,
                97..=102 => unit - 97 + 10,
                _ => break,
            };
            value = value * 16 + i64::from(digit);
            self.pos += 1;
            digits += 1;
        }
        if digits < count { -1 } else { value }
    }

    fn scan_number(&mut self) -> JsStr {
        let start = self.pos;
        if self.at(self.pos) == Some(48) {
            self.pos += 1;
        } else {
            self.pos += 1;
            while self.at(self.pos).is_some_and(is_digit) {
                self.pos += 1;
            }
        }
        if self.at(self.pos) == Some(46) {
            self.pos += 1;
            if self.at(self.pos).is_some_and(is_digit) {
                self.pos += 1;
                while self.at(self.pos).is_some_and(is_digit) {
                    self.pos += 1;
                }
            } else {
                self.scan_error = ScanError::UnexpectedEndOfNumber;
                return self.text[start..self.pos].to_vec();
            }
        }
        let mut end = self.pos;
        if matches!(self.at(self.pos), Some(69 | 101)) {
            self.pos += 1;
            // `pos < length && ch === '+' || ch === '-'`: the minus test runs even past the end (NaN never matches).
            if matches!(self.at(self.pos), Some(43 | 45)) {
                self.pos += 1;
            }
            if self.at(self.pos).is_some_and(is_digit) {
                self.pos += 1;
                while self.at(self.pos).is_some_and(is_digit) {
                    self.pos += 1;
                }
                end = self.pos;
            } else {
                self.scan_error = ScanError::UnexpectedEndOfNumber;
            }
        }
        self.text[start..end].to_vec()
    }

    fn scan_string(&mut self) -> JsStr {
        let len = self.text.len();
        let mut result: JsStr = Vec::new();
        let mut start = self.pos;
        loop {
            if self.pos >= len {
                result.extend_from_slice(&self.text[start..self.pos]);
                self.scan_error = ScanError::UnexpectedEndOfString;
                break;
            }
            let unit = self.text[self.pos];
            if unit == 34 {
                result.extend_from_slice(&self.text[start..self.pos]);
                self.pos += 1;
                break;
            }
            if unit == 92 {
                result.extend_from_slice(&self.text[start..self.pos]);
                self.pos += 1;
                if self.pos >= len {
                    self.scan_error = ScanError::UnexpectedEndOfString;
                    break;
                }
                let escaped = self.text[self.pos];
                self.pos += 1;
                match escaped {
                    34 => result.push(34),
                    92 => result.push(92),
                    47 => result.push(47),
                    98 => result.push(8),
                    102 => result.push(12),
                    110 => result.push(10),
                    114 => result.push(13),
                    116 => result.push(9),
                    117 => {
                        let code = self.scan_hex_digits(4);
                        if code >= 0 {
                            result.push(code as u16);
                        } else {
                            self.scan_error = ScanError::InvalidUnicode;
                        }
                    }
                    _ => self.scan_error = ScanError::InvalidEscapeCharacter,
                }
                start = self.pos;
                continue;
            }
            if unit <= 0x1f {
                if is_line_break(unit) {
                    result.extend_from_slice(&self.text[start..self.pos]);
                    self.scan_error = ScanError::UnexpectedEndOfString;
                    break;
                }
                self.scan_error = ScanError::InvalidCharacter;
            }
            self.pos += 1;
        }
        result
    }

    fn is_unknown_content(unit: u16) -> bool {
        !(is_white_space(unit)
            || is_line_break(unit)
            || matches!(unit, 125 | 93 | 123 | 91 | 34 | 58 | 44 | 47))
    }

    fn scan(&mut self) -> Token {
        self.token = self.scan_inner();
        self.token
    }

    fn scan_inner(&mut self) -> Token {
        let len = self.text.len();
        self.value = Vec::new();
        self.scan_error = ScanError::None;
        self.token_offset = self.pos;
        if self.pos >= len {
            self.token_offset = len;
            return Token::Eof;
        }
        let unit = self.text[self.pos];
        if is_white_space(unit) {
            while self.at(self.pos).is_some_and(is_white_space) {
                self.pos += 1;
            }
            return Token::Trivia;
        }
        if is_line_break(unit) {
            self.pos += 1;
            if unit == CR && self.at(self.pos) == Some(LF) {
                self.pos += 1;
            }
            return Token::LineBreak;
        }
        match unit {
            123 => {
                self.pos += 1;
                Token::OpenBrace
            }
            125 => {
                self.pos += 1;
                Token::CloseBrace
            }
            91 => {
                self.pos += 1;
                Token::OpenBracket
            }
            93 => {
                self.pos += 1;
                Token::CloseBracket
            }
            58 => {
                self.pos += 1;
                Token::Colon
            }
            44 => {
                self.pos += 1;
                Token::Comma
            }
            34 => {
                self.pos += 1;
                self.value = self.scan_string();
                Token::String
            }
            47 => {
                if self.at(self.pos + 1) == Some(47) {
                    self.pos += 2;
                    while self.pos < len && !is_line_break(self.text[self.pos]) {
                        self.pos += 1;
                    }
                    return Token::LineComment;
                }
                if self.at(self.pos + 1) == Some(42) {
                    self.pos += 2;
                    let safe_length = len.saturating_sub(1);
                    let mut closed = false;
                    while self.pos < safe_length {
                        let current = self.text[self.pos];
                        if current == 42 && self.at(self.pos + 1) == Some(47) {
                            self.pos += 2;
                            closed = true;
                            break;
                        }
                        self.pos += 1;
                        if is_line_break(current) && current == CR && self.at(self.pos) == Some(LF)
                        {
                            self.pos += 1;
                        }
                    }
                    if !closed {
                        self.pos += 1;
                        self.scan_error = ScanError::UnexpectedEndOfComment;
                    }
                    return Token::BlockComment;
                }
                self.pos += 1;
                Token::Unknown
            }
            45 => {
                self.pos += 1;
                if self.pos == len || !is_digit(self.text[self.pos]) {
                    return Token::Unknown;
                }
                let mut number = vec![45];
                number.extend(self.scan_number());
                self.value = number;
                Token::Number
            }
            48..=57 => {
                self.value = self.scan_number();
                Token::Number
            }
            _ => {
                while self.pos < len && Self::is_unknown_content(self.text[self.pos]) {
                    self.pos += 1;
                }
                if self.token_offset != self.pos {
                    let word = &self.text[self.token_offset..self.pos];
                    if word == [116, 114, 117, 101] {
                        return Token::True;
                    }
                    if word == [102, 97, 108, 115, 101] {
                        return Token::False;
                    }
                    if word == [110, 117, 108, 108] {
                        return Token::Null;
                    }
                    return Token::Unknown;
                }
                self.pos += 1;
                Token::Unknown
            }
        }
    }
}

/// A node of the `parseTree` DOM.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NodeKind {
    Object,
    Array,
    Property,
    String,
    Number,
    Boolean,
    Null,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Literal {
    None,
    String(JsStr),
    Number(f64),
    Boolean(bool),
    Null,
}

#[derive(Debug, Clone)]
pub struct Node {
    pub kind: NodeKind,
    /// The artificial root has offset -1, which nothing reads.
    pub offset: usize,
    pub children: Vec<usize>,
    pub value: Literal,
    parent: Option<usize>,
}

/// The tree `parseTree` returns, in an arena: `root` is None for an empty document.
#[derive(Debug)]
pub struct Tree {
    pub nodes: Vec<Node>,
    pub root: Option<usize>,
}

impl Tree {
    pub fn node(&self, id: usize) -> &Node {
        &self.nodes[id]
    }
}

/// JavaScript's recursion ran out of stack: `RangeError: Maximum call stack size exceeded`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StackOverflow;

/// The deepest nesting the parse follows before failing as JavaScript's recursive descent does on Node.js 26's
/// default stack (measured between 4985 and 5215 levels, depending on JIT state). The Rust parse itself does not
/// recurse.
pub const MAX_NESTING: usize = 4_985;

struct Parser<'a> {
    scanner: Scanner<'a>,
    disallow_comments: bool,
    errors: Vec<ParseError>,
    nodes: Vec<Node>,
    current: usize,
}

impl Parser<'_> {
    fn push_node(&mut self, kind: NodeKind, offset: usize, value: Literal) -> usize {
        let id = self.nodes.len();
        self.nodes.push(Node {
            kind,
            offset,
            children: Vec::new(),
            value,
            parent: Some(self.current),
        });
        self.nodes[self.current].children.push(id);
        id
    }

    fn ensure_property_complete(&mut self) {
        if self.nodes[self.current].kind == NodeKind::Property {
            self.current = self.nodes[self.current].parent.expect("property parent");
        }
    }

    fn on_error(&mut self, error: ParseErrorCode) {
        self.errors.push(ParseError {
            error,
            offset: self.scanner.token_offset,
            length: self.scanner.pos - self.scanner.token_offset,
        });
    }

    fn scan_next(&mut self) -> Token {
        loop {
            let token = self.scanner.scan();
            match self.scanner.scan_error {
                ScanError::InvalidUnicode => self.on_error(ParseErrorCode::InvalidUnicode),
                ScanError::InvalidEscapeCharacter => {
                    self.on_error(ParseErrorCode::InvalidEscapeCharacter)
                }
                ScanError::UnexpectedEndOfNumber => {
                    self.on_error(ParseErrorCode::UnexpectedEndOfNumber)
                }
                ScanError::UnexpectedEndOfComment => {
                    if !self.disallow_comments {
                        self.on_error(ParseErrorCode::UnexpectedEndOfComment);
                    }
                }
                ScanError::UnexpectedEndOfString => {
                    self.on_error(ParseErrorCode::UnexpectedEndOfString)
                }
                ScanError::InvalidCharacter => self.on_error(ParseErrorCode::InvalidCharacter),
                ScanError::None => {}
            }
            match token {
                Token::LineComment | Token::BlockComment => {
                    if self.disallow_comments {
                        self.on_error(ParseErrorCode::InvalidCommentToken);
                    }
                }
                Token::Unknown => self.on_error(ParseErrorCode::InvalidSymbol),
                Token::Trivia | Token::LineBreak => {}
                other => return other,
            }
        }
    }

    fn handle_error(
        &mut self,
        error: ParseErrorCode,
        skip_until_after: &[Token],
        skip_until: &[Token],
    ) {
        self.on_error(error);
        if skip_until_after.len() + skip_until.len() > 0 {
            let mut token = self.scanner.token;
            while token != Token::Eof {
                if skip_until_after.contains(&token) {
                    self.scan_next();
                    break;
                } else if skip_until.contains(&token) {
                    break;
                }
                token = self.scan_next();
            }
        }
    }

    fn parse_string(&mut self, is_value: bool) {
        let value = self.scanner.value.clone();
        let offset = self.scanner.token_offset;
        if is_value {
            self.push_node(NodeKind::String, offset, Literal::String(value));
            self.ensure_property_complete();
        } else {
            let property = self.push_node(NodeKind::Property, offset, Literal::None);
            self.current = property;
            self.push_node(NodeKind::String, offset, Literal::String(value));
        }
        self.scan_next();
    }

    fn parse_literal(&mut self) -> bool {
        let offset = self.scanner.token_offset;
        let (kind, value) = match self.scanner.token {
            Token::Number => {
                let text = String::from_utf16_lossy(&self.scanner.value);
                let mut number = text.parse::<f64>().unwrap_or(f64::NAN);
                if number.is_nan() {
                    self.handle_error(ParseErrorCode::InvalidNumberFormat, &[], &[]);
                    number = 0.0;
                }
                (NodeKind::Number, Literal::Number(number))
            }
            Token::Null => (NodeKind::Null, Literal::Null),
            Token::True => (NodeKind::Boolean, Literal::Boolean(true)),
            Token::False => (NodeKind::Boolean, Literal::Boolean(false)),
            _ => return false,
        };
        self.push_node(kind, offset, value);
        self.ensure_property_complete();
        self.scan_next();
        true
    }

    /// Starts a value where `context` expects one: a scalar completes at once, a container opens a frame.
    fn start_value(
        &mut self,
        context: Context,
        frames: &mut Vec<Frame>,
    ) -> Result<Option<bool>, StackOverflow> {
        match self.scanner.token {
            Token::OpenBracket | Token::OpenBrace => {
                if frames.len() >= MAX_NESTING {
                    return Err(StackOverflow);
                }
                let object = self.scanner.token == Token::OpenBrace;
                let offset = self.scanner.token_offset;
                let kind = if object {
                    NodeKind::Object
                } else {
                    NodeKind::Array
                };
                let node = self.push_node(kind, offset, Literal::None);
                self.current = node;
                self.scan_next();
                frames.push(Frame {
                    object,
                    needs_comma: false,
                    context,
                });
                Ok(None)
            }
            Token::String => {
                self.parse_string(true);
                Ok(Some(true))
            }
            _ => Ok(Some(self.parse_literal())),
        }
    }

    /// What `parseValue`'s caller does with its result.
    fn deliver(&mut self, parsed: bool, context: Context, frames: &mut [Frame]) {
        match context {
            Context::Root => {
                if !parsed {
                    self.handle_error(ParseErrorCode::ValueExpected, &[], &[]);
                } else if self.scanner.token != Token::Eof {
                    self.handle_error(ParseErrorCode::EndOfFileExpected, &[], &[]);
                }
            }
            Context::ArrayItem => {
                if !parsed {
                    self.handle_error(
                        ParseErrorCode::ValueExpected,
                        &[],
                        &[Token::CloseBracket, Token::Comma],
                    );
                }
                if let Some(frame) = frames.last_mut() {
                    frame.needs_comma = true;
                }
            }
            Context::PropertyValue => {
                if !parsed {
                    self.handle_error(
                        ParseErrorCode::ValueExpected,
                        &[],
                        &[Token::CloseBrace, Token::Comma],
                    );
                }
                if let Some(frame) = frames.last_mut() {
                    frame.needs_comma = true;
                }
            }
        }
    }

    /// `parseValue` at the root, with `parseObject`, `parseProperty` and `parseArray` run on an explicit stack.
    fn parse_root(&mut self) -> Result<(), StackOverflow> {
        let mut frames: Vec<Frame> = Vec::new();
        if let Some(parsed) = self.start_value(Context::Root, &mut frames)? {
            self.deliver(parsed, Context::Root, &mut frames);
            return Ok(());
        }
        while let Some(frame) = frames.last().copied() {
            let close = if frame.object {
                Token::CloseBrace
            } else {
                Token::CloseBracket
            };
            if self.scanner.token != close && self.scanner.token != Token::Eof {
                if self.scanner.token == Token::Comma {
                    if !frame.needs_comma {
                        self.handle_error(ParseErrorCode::ValueExpected, &[], &[]);
                    }
                    // onSeparator(','): a pending property ends here.
                    self.ensure_property_complete();
                    self.scan_next();
                } else if frame.needs_comma {
                    self.handle_error(ParseErrorCode::CommaExpected, &[], &[]);
                }
                if !frame.object {
                    if let Some(parsed) = self.start_value(Context::ArrayItem, &mut frames)? {
                        self.deliver(parsed, Context::ArrayItem, &mut frames);
                    }
                    continue;
                }
                // parseProperty.
                if self.scanner.token != Token::String {
                    self.handle_error(
                        ParseErrorCode::PropertyNameExpected,
                        &[],
                        &[Token::CloseBrace, Token::Comma],
                    );
                    self.handle_error(
                        ParseErrorCode::ValueExpected,
                        &[],
                        &[Token::CloseBrace, Token::Comma],
                    );
                    if let Some(frame) = frames.last_mut() {
                        frame.needs_comma = true;
                    }
                    continue;
                }
                self.parse_string(false);
                if self.scanner.token == Token::Colon {
                    self.scan_next();
                    if let Some(parsed) = self.start_value(Context::PropertyValue, &mut frames)? {
                        self.deliver(parsed, Context::PropertyValue, &mut frames);
                    }
                } else {
                    self.handle_error(
                        ParseErrorCode::ColonExpected,
                        &[],
                        &[Token::CloseBrace, Token::Comma],
                    );
                    if let Some(frame) = frames.last_mut() {
                        frame.needs_comma = true;
                    }
                }
                continue;
            }
            frames.pop();
            if frame.object {
                // onObjectEnd.
                self.ensure_property_complete();
            }
            self.current = self.nodes[self.current].parent.expect("container parent");
            self.ensure_property_complete();
            if self.scanner.token != close {
                let code = if frame.object {
                    ParseErrorCode::CloseBraceExpected
                } else {
                    ParseErrorCode::CloseBracketExpected
                };
                self.handle_error(code, &[close], &[]);
            } else {
                self.scan_next();
            }
            self.deliver(true, frame.context, &mut frames);
        }
        Ok(())
    }
}

/// Where a parsed value goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Context {
    Root,
    ArrayItem,
    PropertyValue,
}

/// An open object or array.
#[derive(Debug, Clone, Copy)]
struct Frame {
    object: bool,
    needs_comma: bool,
    context: Context,
}

/// `parseTree(text, errors, { allowEmptyContent: false, allowTrailingComma: false, disallowComments })`.
pub fn parse_tree(
    text: &[u16],
    disallow_comments: bool,
) -> Result<(Tree, Vec<ParseError>), StackOverflow> {
    let mut parser = Parser {
        scanner: Scanner::new(text),
        disallow_comments,
        errors: Vec::new(),
        nodes: vec![Node {
            kind: NodeKind::Array,
            offset: 0,
            children: Vec::new(),
            value: Literal::None,
            parent: None,
        }],
        current: 0,
    };
    parser.scan_next();
    if parser.scanner.token == Token::Eof {
        parser.handle_error(ParseErrorCode::ValueExpected, &[], &[]);
    } else {
        parser.parse_root()?;
    }
    let root = parser.nodes[0].children.first().copied();
    Ok((
        Tree {
            nodes: parser.nodes,
            root,
        },
        parser.errors,
    ))
}

/// `getNodeValue`: None where JavaScript gives `undefined` (a property node). Iterative, post-order.
pub fn node_value(tree: &Tree, id: usize) -> Option<JsValue> {
    if tree.node(id).kind == NodeKind::Property {
        return None;
    }
    let mut values: Vec<Option<JsValue>> = vec![None; tree.nodes.len()];
    let mut stack: Vec<(usize, bool)> = vec![(id, false)];
    while let Some((current, expanded)) = stack.pop() {
        let node = tree.node(current);
        if !expanded {
            stack.push((current, true));
            for child in node.children.iter().rev() {
                stack.push((*child, false));
            }
            continue;
        }
        values[current] = match node.kind {
            NodeKind::Array => Some(JsValue::Array(
                node.children
                    .iter()
                    .map(|child| values[*child].take().unwrap_or(JsValue::Null))
                    .collect(),
            )),
            NodeKind::Object => {
                let mut object = JsObject::new();
                for property in &node.children {
                    let property = tree.node(*property);
                    if let (Some(key), Some(value)) =
                        (property.children.first(), property.children.get(1))
                    {
                        let Literal::String(name) = &tree.node(*key).value else {
                            continue;
                        };
                        if let Some(value) = values[*value].take() {
                            object.set(name.clone(), value);
                        }
                    }
                }
                Some(JsValue::Object(object))
            }
            NodeKind::Property => None,
            NodeKind::String | NodeKind::Number | NodeKind::Boolean | NodeKind::Null => {
                Some(match &node.value {
                    Literal::String(value) => JsValue::String(value.clone()),
                    Literal::Number(value) => JsValue::Number(*value),
                    Literal::Boolean(value) => JsValue::Bool(*value),
                    _ => JsValue::Null,
                })
            }
        };
    }
    values[id].take()
}
