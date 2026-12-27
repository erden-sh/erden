// Ported code. The Turtle lexer and parser below are a port of N3.js 2.1.1 (the `n3` package,
// https://github.com/rdfjs/N3.js, src/N3Lexer.js and src/N3Parser.js), Copyright (c) 2012-present
// Ruben Verborgh, under the MIT License. The canonical N-Quads literal escaping and line order follow
// rdf-canonize 5.0.0 (https://github.com/digitalbazaar/rdf-canonize, lib/NQuads.js), Copyright (c)
// 2016-2021 Digital Bazaar, Inc., under the BSD 3-Clause License. Both license texts are in
// native-cli/qualification/ported/ (PORTED.json) and in the native front's third-party notices.
//! A Turtle reader that gives the statements n3 2.1.1 gives, in n3's order, or refuses.
//!
//! The lexer follows n3's token rules for Turtle (not N3): unescaped IRIs, prefixed names with
//! n3's character classes and escapes, labeled and anonymous blank nodes, short and long strings
//! in either quote with n3's escape set, language tags, `^^` datatypes, integers, decimals, doubles
//! and booleans (the lexical form as written), collections, `@prefix`/`PREFIX` and `@base`/`BASE`
//! with n3's relative IRI resolution. RDF 1.2 syntax (triple terms, reifiers, annotations,
//! directional language tags, `VERSION`), escaped IRIs, and relative IRIs without a base are
//! refused, so the caller hands the project to the full check.
//!
//! Blank nodes are labeled as the check labels them: shape files use n3's process-wide counter
//! (`n3-<n>`, and they are parsed twice, as `erden check` does); ontology sources use the source
//! prefix (`<prefix>/anonymous/<n>` from 1, and `<prefix><name>` for `_:name`). Statements come out
//! in the order n3 emits them, and `locate` gives each the line and column the check's position
//! reader gives it.

use std::collections::BTreeMap;

const XSD_STRING: &str = "http://www.w3.org/2001/XMLSchema#string";
const XSD_INTEGER: &str = "http://www.w3.org/2001/XMLSchema#integer";
const XSD_DECIMAL: &str = "http://www.w3.org/2001/XMLSchema#decimal";
const XSD_DOUBLE: &str = "http://www.w3.org/2001/XMLSchema#double";
const XSD_BOOLEAN: &str = "http://www.w3.org/2001/XMLSchema#boolean";
pub const RDF_LANG_STRING: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#langString";
const RDF_DIR_LANG_STRING: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#dirLangString";
const RDF_FIRST: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#first";
const RDF_REST: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#rest";
const RDF_NIL: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#nil";
pub const RDF_TYPE: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#type";

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Object {
    Iri(String),
    Blank(String),
    Literal {
        lexical: String,
        datatype: String,
        language: Option<String>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Triple {
    pub subject: Object,
    pub predicate: String,
    pub object: Object,
}

#[derive(Debug)]
pub struct ParseError {
    pub message: String,
}

impl std::fmt::Display for ParseError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.message.fmt(formatter)
    }
}

/// Where a statement is written: 1-based line and column, columns in UTF-16 code units.
#[allow(dead_code)]
// Positions and source labels are what the undeclared-annotation report needs; the tests compare them with n3.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Position {
    pub line: u32,
    pub column: u32,
}

/// How blank nodes are labeled.
pub enum Labels<'a> {
    /// n3's process-wide counter: `n3-<n>`. Labeled blank nodes are refused.
    Counter(&'a mut u32),
    /// A source prefix, as the check's ontology parse sets it: `<prefix><label>` for a labeled
    /// blank node, `<prefix>/anonymous/<n>` for an anonymous one.
    #[allow(dead_code)]
    Source(&'a str),
    /// The check's statement locator for texts outside assembly (`locateTurtleText`, used for
    /// shapes): `<prefix><label>` for a labeled blank node, `<prefix>located_<n>` otherwise.
    Located(&'a str),
}

pub struct Options<'a> {
    /// The base IRI relative IRIs resolve against (the project's canonical IRI); None refuses them.
    pub base: Option<&'a str>,
    pub labels: Labels<'a>,
}

/// Parse with n3's counter labels and no base IRI.
pub fn parse(text: &str, blanks: &mut u32) -> Result<Vec<Triple>, ParseError> {
    parse_with(
        text,
        Options {
            base: None,
            labels: Labels::Counter(blanks),
        },
    )
}

pub fn parse_with(text: &str, options: Options<'_>) -> Result<Vec<Triple>, ParseError> {
    let mut parser = Parser::new(text, options, false)?;
    parser.document()?;
    Ok(parser.triples)
}

/// The statements and, for each, where the check's position reader places it: at the predicate,
/// or at the object when that is on a later line (or when the predicate is `a`).
#[allow(dead_code)] // Positions and source labels are what the undeclared-annotation report needs; the tests compare them with n3.
pub fn locate(text: &str, options: Options<'_>) -> Result<Vec<(Triple, Position)>, ParseError> {
    let mut parser = Parser::new(text, options, true)?;
    parser.document()?;
    let lines = LineIndex::new(parser.lexer.text);
    let marks = std::mem::take(&mut parser.marks);
    Ok(parser
        .triples
        .into_iter()
        .zip(marks)
        .map(|(triple, mark)| (triple, lines.position(mark)))
        .collect())
}

/// A token's place as n3 records it: its line, and its start in UTF-16 units from where the
/// current line chunk began.
#[derive(Clone, Copy, Debug, Default)]
struct Mark {
    line: u32,
    #[allow(dead_code)]
    start: u32,
}

#[derive(Clone, Debug, PartialEq)]
enum Kind {
    Iri(String),
    Prefixed(String, String),
    Blank(String),
    /// A literal: its value, and the datatype numbers and booleans carry.
    Literal(String, Option<&'static str>),
    Lang(String),
    /// The datatype after `^^`, as an IRI or a prefixed name.
    TypeIri(String),
    TypePrefixed(String, String),
    PrefixName(String),
    AtPrefix,
    AtBase,
    SparqlPrefix,
    SparqlBase,
    A,
    Punct(u8),
    Eof,
}

#[derive(Clone, Debug)]
struct Token {
    kind: Kind,
    mark: Mark,
}

fn fail<T>(message: impl Into<String>) -> Result<T, ParseError> {
    Err(ParseError {
        message: message.into(),
    })
}

fn utf16_len(text: &str) -> u32 {
    text.chars().map(char::len_utf16).sum::<usize>() as u32
}

/// JavaScript's `\s`.
fn js_space(c: char) -> bool {
    matches!(
        c,
        '\t' | '\n' | '\u{0B}' | '\u{0C}' | '\r' | ' ' | '\u{A0}' | '\u{1680}' | '\u{2000}'
            ..='\u{200A}'
                | '\u{2028}'
                | '\u{2029}'
                | '\u{202F}'
                | '\u{205F}'
                | '\u{3000}'
                | '\u{FEFF}'
    )
}

/// Whether `c` (None at the end of the input) is in `[\s` + `set` + `]`.
fn space_or(c: Option<char>, set: &str) -> bool {
    c.is_some_and(|c| js_space(c) || set.contains(c))
}

/// n3's lookahead `(?=\.?[set])`, at the end of input as if a space followed (n3 retries there).
fn dot_then(rest: &str, set: &str) -> bool {
    let after = rest.strip_prefix('.').unwrap_or(rest);
    match after.chars().next() {
        None => true,
        c => space_or(c, set),
    }
}

struct Lexer<'a> {
    text: &'a str,
    index: usize,
    line: u32,
    /// Byte index where the current line chunk began (after a newline and its indentation).
    chunk: usize,
    previous: Option<Kind>,
    track: bool,
}

impl<'a> Lexer<'a> {
    fn rest(&self) -> &'a str {
        &self.text[self.index..]
    }

    /// n3's `_newline` rule repeatedly, then `[ \t]+`.
    fn skip_space(&mut self) {
        loop {
            let bytes = self.rest().as_bytes();
            let mut at = 0;
            while at < bytes.len() && (bytes[at] == b' ' || bytes[at] == b'\t') {
                at += 1;
            }
            if at < bytes.len() && bytes[at] == b'#' {
                while at < bytes.len() && bytes[at] != b'\n' && bytes[at] != b'\r' {
                    at += 1;
                }
            }
            let newline = if bytes[at..].starts_with(b"\r\n") {
                2
            } else if at < bytes.len() && (bytes[at] == b'\n' || bytes[at] == b'\r') {
                1
            } else {
                0
            };
            if newline == 0 {
                break;
            }
            at += newline;
            while at < bytes.len() && (bytes[at] == b' ' || bytes[at] == b'\t') {
                at += 1;
            }
            self.index += at;
            self.line += 1;
            self.chunk = self.index;
        }
        while matches!(self.rest().as_bytes().first(), Some(b' ' | b'\t')) {
            self.index += 1;
        }
    }

    fn mark(&self, skip: usize) -> Mark {
        Mark {
            line: self.line,
            start: if self.track {
                utf16_len(&self.text[self.chunk..self.index + skip])
            } else {
                0
            },
        }
    }

    fn next(&mut self) -> Result<Token, ParseError> {
        self.skip_space();
        let rest = self.rest();
        // n3's end of file: nothing left but a comment.
        if rest.is_empty() || (rest.starts_with('#') && !rest.contains(['\n', '\r'])) {
            self.index = self.text.len();
            return Ok(Token {
                kind: Kind::Eof,
                mark: self.mark(0),
            });
        }
        let line = self.line;
        let previous = self.previous.take();
        let (kind, length) = self.token(rest, previous.as_ref())?;
        // A datatype token starts after its `^^`, as n3 measures it.
        let skip = if matches!(kind, Kind::TypeIri(_) | Kind::TypePrefixed(..)) {
            2
        } else {
            0
        };
        let mut mark = self.mark(skip);
        mark.line = line;
        self.index += length;
        self.previous = Some(kind.clone());
        Ok(Token { kind, mark })
    }

    fn token(
        &mut self,
        rest: &'a str,
        previous: Option<&Kind>,
    ) -> Result<(Kind, usize), ParseError> {
        let bytes = rest.as_bytes();
        let first = bytes[0];
        match first {
            b'^' => {
                if bytes.get(1) != Some(&b'^') {
                    return fail("this gate does not read `^` paths");
                }
                let after = &rest[2..];
                if after.starts_with('<') {
                    let (iri, length) = iri_token(after)?;
                    return Ok((Kind::TypeIri(iri), 2 + length));
                }
                let (prefix, local, length) = prefixed_token(after)?;
                Ok((Kind::TypePrefixed(prefix, local), 2 + length))
            }
            b'<' => {
                if bytes.get(1) == Some(&b'<') {
                    return fail("this gate does not read RDF 1.2 triple terms");
                }
                let (iri, length) = iri_token(rest)?;
                Ok((Kind::Iri(iri), length))
            }
            b'_' => {
                let (label, length) = blank_token(rest)?;
                Ok((Kind::Blank(label), length))
            }
            b'"' | b'\'' => {
                let (value, length) = self.string_token(rest)?;
                Ok((Kind::Literal(value, None), length))
            }
            b'@' => {
                if matches!(previous, Some(Kind::Literal(..))) {
                    if let Some((tag, length)) = lang_token(rest) {
                        if tag != "version" {
                            if matches!(previous, Some(Kind::Literal(_, Some(_)))) {
                                return fail("a language tag after a number or boolean");
                            }
                            if tag.split('-').any(|part| part.len() > 8) {
                                return fail("a language subtag is longer than 8 characters");
                            }
                            if rest[length..].starts_with('-') {
                                return fail("this gate does not read directional language tags");
                            }
                            return Ok((Kind::Lang(tag.to_ascii_lowercase()), length));
                        }
                    }
                }
                let word_end = 1 + rest[1..]
                    .bytes()
                    .take_while(u8::is_ascii_alphabetic)
                    .count();
                if word_end > 1 && space_or(rest[word_end..].chars().next(), "#<:") {
                    match &rest[..word_end] {
                        "@prefix" => return Ok((Kind::AtPrefix, word_end)),
                        "@base" => return Ok((Kind::AtBase, word_end)),
                        _ => {}
                    }
                }
                fail("unexpected `@`")
            }
            b'.' if !bytes.get(1).is_some_and(u8::is_ascii_digit) => Ok((Kind::Punct(b'.'), 1)),
            b'.' | b'0'..=b'9' | b'+' | b'-' => {
                if bytes.get(1) == Some(&b'-') {
                    return fail("unexpected `--`");
                }
                number_token(rest)
            }
            b',' | b';' | b'[' | b']' | b'(' => Ok((Kind::Punct(first), 1)),
            b')' => {
                if rest.starts_with(")>>") {
                    return fail("this gate does not read RDF 1.2 triple terms");
                }
                Ok((Kind::Punct(b')'), 1))
            }
            b'{' | b'}' | b'~' | b'|' | b'=' | b'!' | b'?' | b'>' => {
                fail(format!("this gate does not read `{}`", first as char))
            }
            _ => {
                if matches!(first, b'B' | b'b' | b'P' | b'p' | b'G' | b'g' | b'V' | b'v') {
                    for (word, kind) in [
                        ("PREFIX", Some(Kind::SparqlPrefix)),
                        ("BASE", Some(Kind::SparqlBase)),
                        ("VERSION", None),
                        ("GRAPH", None),
                    ] {
                        if rest.len() >= word.len()
                            && rest.is_char_boundary(word.len())
                            && rest[..word.len()].eq_ignore_ascii_case(word)
                            && space_or(rest[word.len()..].chars().next(), "#<")
                        {
                            return match kind {
                                Some(kind) => Ok((kind, word.len())),
                                None => fail(format!("this gate does not read {word}")),
                            };
                        }
                    }
                }
                if first == b't' || first == b'f' {
                    for word in ["true", "false"] {
                        if rest.starts_with(word)
                            && space_or(rest[word.len()..].chars().next(), ".,;#()[]{}\"'<>")
                        {
                            return Ok((
                                Kind::Literal(word.to_owned(), Some(XSD_BOOLEAN)),
                                word.len(),
                            ));
                        }
                    }
                }
                if first == b'a' && space_or(rest[1..].chars().next(), "#()[]{}\"'<>") {
                    return Ok((Kind::A, 1));
                }
                if matches!(previous, Some(Kind::AtPrefix | Kind::SparqlPrefix)) {
                    if let Some((name, length)) = prefix_declaration(rest) {
                        return Ok((Kind::PrefixName(name), length));
                    }
                }
                let (prefix, local, length) = prefixed_token(rest)?;
                Ok((Kind::Prefixed(prefix, local), length))
            }
        }
    }

    /// A string in `"`, `'`, `"""` or `'''`, unescaped, as n3's `_parseLiteral` reads it.
    fn string_token(&mut self, rest: &str) -> Result<(String, usize), ParseError> {
        let opening = if rest.starts_with("\"\"\"") {
            "\"\"\""
        } else if rest.starts_with("'''") {
            "'''"
        } else if rest.starts_with('"') {
            "\""
        } else {
            "'"
        };
        let mut from = opening.len();
        loop {
            let Some(found) = rest[from..].find(opening) else {
                return fail("an unterminated string");
            };
            let closing = from + found;
            let backslashes = rest[..closing]
                .bytes()
                .rev()
                .take_while(|byte| *byte == b'\\')
                .count();
            if backslashes % 2 == 0 {
                let raw = &rest[opening.len()..closing];
                let lines = count_lines(raw);
                if opening.len() == 1 && lines != 0 {
                    return fail("a short string spans lines");
                }
                self.line += lines;
                let value = unescape(raw).ok_or(ParseError {
                    message: "an invalid string escape".to_owned(),
                })?;
                return Ok((value, closing + opening.len()));
            }
            from = closing + 1;
        }
    }
}

/// Line breaks as `split(/\r\n|\r|\n/)` counts them.
fn count_lines(text: &str) -> u32 {
    let bytes = text.as_bytes();
    let mut count = 0;
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'\r' => {
                count += 1;
                if bytes.get(index + 1) == Some(&b'\n') {
                    index += 1;
                }
            }
            b'\n' => count += 1,
            _ => {}
        }
        index += 1;
    }
    count
}

/// n3's `_unescape`: `\uXXXX`, `\UXXXXXXXX` (no surrogates) and its fixed escapes.
fn unescape(raw: &str) -> Option<String> {
    if !raw.contains('\\') {
        return Some(raw.to_owned());
    }
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        let escaped = chars.next()?;
        let digits = match escaped {
            'u' => 4,
            'U' => 8,
            _ => 0,
        };
        if digits > 0 {
            let hex: String = chars.clone().take(digits).collect();
            if hex.len() == digits && hex.bytes().all(|byte| byte.is_ascii_hexdigit()) {
                for _ in 0..digits {
                    chars.next();
                }
                let code = u32::from_str_radix(&hex, 16).ok()?;
                // Surrogates are refused by n3; past U+10FFFF there is no character either.
                out.push(char::from_u32(code)?);
                continue;
            }
            return None;
        }
        out.push(match escaped {
            'n' => '\n',
            'r' => '\r',
            't' => '\t',
            'f' => '\u{0C}',
            'b' => '\u{08}',
            '\\' | '\'' | '"' | '_' | '~' | '.' | '-' | '!' | '$' | '&' | '(' | ')' | '*' | '+'
            | ',' | ';' | '=' | '/' | '?' | '#' | '@' | '%' => escaped,
            _ => return None,
        });
    }
    Some(out)
}

/// `<…>` without escapes, as n3's `_unescapedIri` reads it, with the spaces and tabs it consumes.
fn iri_token(rest: &str) -> Result<(String, usize), ParseError> {
    let body = &rest[1..];
    let Some(end) = body.find('>') else {
        return fail("an unterminated IRI");
    };
    let iri = &body[..end];
    if iri
        .chars()
        .any(|c| c <= ' ' || matches!(c, '<' | '\\' | '"' | '{' | '}' | '|' | '^' | '`'))
    {
        return fail("this gate reads IRIs without escapes or illegal characters");
    }
    let mut length = 1 + end + 1;
    length += rest[length..]
        .bytes()
        .take_while(|byte| *byte == b' ' || *byte == b'\t')
        .count();
    Ok((iri.to_owned(), length))
}

/// `@tag(-sub)*` followed by a character that is not a letter or digit.
fn lang_token(rest: &str) -> Option<(String, usize)> {
    let bytes = rest.as_bytes();
    let letters = bytes[1..]
        .iter()
        .take_while(|byte| byte.is_ascii_alphabetic())
        .count();
    if letters == 0 {
        return None;
    }
    let mut at = 1 + letters;
    while bytes.get(at) == Some(&b'-') {
        let run = bytes[at + 1..]
            .iter()
            .take_while(|byte| byte.is_ascii_alphanumeric())
            .count();
        if run == 0 {
            break;
        }
        at += 1 + run;
    }
    match bytes.get(at) {
        None => None,
        Some(byte) if byte.is_ascii_alphanumeric() => None,
        Some(_) => Some((rest[1..at].to_owned(), at)),
    }
}

/// n3's number pattern, as written: integer, decimal or double.
fn number_token(rest: &str) -> Result<(Kind, usize), ParseError> {
    let bytes = rest.as_bytes();
    let digits = |from: usize| {
        bytes[from.min(bytes.len())..]
            .iter()
            .take_while(|b| b.is_ascii_digit())
            .count()
    };
    let sign = usize::from(matches!(bytes.first(), Some(b'+' | b'-')));
    // A double: (\d+\.\d*|\.?\d+)[eE][-+]?\d+
    let whole = digits(sign);
    let mut mantissas = Vec::new();
    if whole > 0 && bytes.get(sign + whole) == Some(&b'.') {
        mantissas.push(sign + whole + 1 + digits(sign + whole + 1));
    }
    if whole > 0 {
        mantissas.push(sign + whole);
    } else if bytes.get(sign) == Some(&b'.') && digits(sign + 1) > 0 {
        mantissas.push(sign + 1 + digits(sign + 1));
    }
    let mut double = None;
    for after in mantissas {
        if matches!(bytes.get(after), Some(b'e' | b'E')) {
            let mut exponent = after + 1;
            if matches!(bytes.get(exponent), Some(b'+' | b'-')) {
                exponent += 1;
            }
            let count = digits(exponent);
            if count > 0 {
                double = Some(exponent + count);
                break;
            }
        }
    }
    let (end, datatype) = if let Some(end) = double {
        (end, XSD_DOUBLE)
    } else if bytes.get(sign + whole) == Some(&b'.') && digits(sign + whole + 1) > 0 {
        (sign + whole + 1 + digits(sign + whole + 1), XSD_DECIMAL)
    } else if whole > 0 {
        (sign + whole, XSD_INTEGER)
    } else {
        return fail("not a number");
    };
    if !dot_then(&rest[end..], ",;:#()[]{}\"'<>") {
        return fail("this gate does not read that number");
    }
    Ok((Kind::Literal(rest[..end].to_owned(), Some(datatype)), end))
}

/// The first character of a prefix (PN_CHARS_BASE as n3 spells it).
fn pn_base(c: char) -> bool {
    matches!(c,
        'A'..='Z' | 'a'..='z' | '\u{C0}'..='\u{D6}' | '\u{D8}'..='\u{F6}' | '\u{F8}'..='\u{2FF}'
        | '\u{370}'..='\u{37D}' | '\u{37F}'..='\u{1FFF}' | '\u{200C}'..='\u{200D}'
        | '\u{2070}'..='\u{218F}' | '\u{2C00}'..='\u{2FEF}' | '\u{3001}'..='\u{D7FF}'
        | '\u{F900}'..='\u{FDCF}' | '\u{FDF0}'..='\u{FFFD}' | '\u{10000}'..='\u{EFFFF}')
}

/// The characters after the first in n3's names (PN_CHARS).
fn pn_chars(c: char) -> bool {
    matches!(c,
        '-' | '0'..='9' | 'A'..='Z' | '_' | 'a'..='z' | '\u{B7}' | '\u{C0}'..='\u{D6}'
        | '\u{D8}'..='\u{F6}' | '\u{F8}'..='\u{37D}' | '\u{37F}'..='\u{1FFF}'
        | '\u{200C}'..='\u{200D}' | '\u{203F}'..='\u{2040}' | '\u{2070}'..='\u{218F}'
        | '\u{2C00}'..='\u{2FEF}' | '\u{3001}'..='\u{D7FF}' | '\u{F900}'..='\u{FDCF}'
        | '\u{FDF0}'..='\u{FFFD}' | '\u{10000}'..='\u{EFFFF}')
}

/// The byte length of `first (\.?rest)*` at the start of `text` (0 when `first` does not match).
fn dotted_name(text: &str, first: impl Fn(char) -> bool) -> usize {
    let mut chars = text.chars();
    match chars.next() {
        Some(c) if first(c) => {}
        _ => return 0,
    }
    let mut end = text.chars().next().map_or(0, char::len_utf8);
    loop {
        let rest = &text[end..];
        let mut step = 0;
        if rest.starts_with('.') {
            step = 1;
        }
        match rest[step..].chars().next() {
            Some(c) if pn_chars(c) => end += step + c.len_utf8(),
            _ => return end,
        }
    }
}

/// `name:` before `#`, whitespace or `<`, after `@prefix` or `PREFIX`.
fn prefix_declaration(rest: &str) -> Option<(String, usize)> {
    let length = dotted_name(rest, pn_base);
    if rest[length..].starts_with(':') && space_or(rest[length + 1..].chars().next(), "#<") {
        return Some((rest[..length].to_owned(), length + 1));
    }
    None
}

/// A prefixed name: (prefix, unescaped local, length with the spaces and tabs n3 consumes).
fn prefixed_token(rest: &str) -> Result<(String, String, usize), ParseError> {
    let prefix_end = dotted_name(rest, pn_base);
    if !rest[prefix_end..].starts_with(':') {
        return fail(format!(
            "unexpected `{}`",
            rest.chars().take(20).collect::<String>()
        ));
    }
    let local_start = prefix_end + 1;
    let text = &rest[local_start..];
    // The longest run of local characters (dots included), then the trailing dots given back.
    let mut end = 0;
    let mut first = true;
    let mut iter = text.char_indices();
    while let Some((index, c)) = iter.next() {
        if c == '%' {
            let hex = &text.as_bytes()[index + 1..];
            if hex.len() >= 2 && hex[0].is_ascii_hexdigit() && hex[1].is_ascii_hexdigit() {
                iter.next();
                iter.next();
                end = index + 3;
                first = false;
                continue;
            }
            break;
        }
        if c == '\\' {
            match text[index + 1..].chars().next() {
                Some(next) if "!#$%&'()*+,-./;=?@_~".contains(next) => {
                    iter.next();
                    end = index + 2;
                    first = false;
                    continue;
                }
                _ => break,
            }
        }
        let accepted = if first {
            pn_base(c) || c.is_ascii_digit() || c == ':' || c == '_'
        } else {
            pn_chars(c) || c == ':' || c == '.'
        };
        if !accepted {
            break;
        }
        first = false;
        end = index + c.len_utf8();
    }
    let mut local_end = end;
    while text[..local_end].ends_with('.') && !text[..local_end].ends_with("\\.") {
        local_end -= 1;
    }
    let after = &text[local_end..];
    let mut length = local_start + local_end;
    let spaces = after
        .bytes()
        .take_while(|b| *b == b' ' || *b == b'\t')
        .count();
    if spaces > 0 {
        length += spaces;
    } else if !dot_then(after, ",;!^#()[]{}\"'<>") {
        return fail("this gate does not read that prefixed name");
    }
    let local = unescape(&text[..local_end]).ok_or(ParseError {
        message: "an invalid name escape".to_owned(),
    })?;
    Ok((rest[..prefix_end].to_owned(), local, length))
}

/// `_:name` as n3's blank pattern reads it.
fn blank_token(rest: &str) -> Result<(String, usize), ParseError> {
    if !rest.starts_with("_:") {
        return fail("unexpected `_`");
    }
    let text = &rest[2..];
    let end = dotted_name(text, |c| pn_base(c) || c.is_ascii_digit() || c == '_');
    if end == 0 {
        return fail("an empty blank node label");
    }
    let after = &text[end..];
    let mut length = 2 + end;
    let spaces = after
        .bytes()
        .take_while(|b| *b == b' ' || *b == b'\t')
        .count();
    if spaces > 0 {
        length += spaces;
    } else if !dot_then(after, ",;:#()[]{}\"'<>") {
        return fail("this gate does not read that blank node label");
    }
    Ok((text[..end].to_owned(), length))
}

/// A term with the place the check's factory notes for it (None for n3's constants).
#[derive(Clone)]
struct Term {
    value: Object,
    mark: Option<Mark>,
}

/// n3's base IRI parts (`_setBase`).
struct Base {
    base: String,
    path: String,
    root: String,
    scheme: String,
}

fn scheme_length(iri: &str) -> Option<usize> {
    let end = iri.find(':')?;
    let scheme = &iri[..end];
    (scheme
        .chars()
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic())
        && scheme
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '.' | '-')))
    .then_some(end + 1)
}

impl Base {
    fn new(iri: &str) -> Self {
        let iri = iri.split('#').next().unwrap_or("").to_owned();
        let path = if !iri.contains('/') {
            iri.clone()
        } else {
            let without_query = match iri.find('?') {
                Some(query) => &iri[..query],
                None => &iri[..],
            };
            let cut = without_query.rfind('/').map_or(0, |slash| slash + 1);
            iri[..cut].to_owned()
        };
        let scheme_end = scheme_length(&iri).unwrap_or(0);
        let mut root_end = scheme_end;
        if iri[scheme_end..].starts_with("//") {
            root_end = scheme_end
                + 2
                + iri[scheme_end + 2..]
                    .find('/')
                    .unwrap_or(iri.len() - scheme_end - 2);
        }
        Base {
            root: iri[..root_end].to_owned(),
            scheme: iri[..scheme_end].to_owned(),
            path,
            base: iri,
        }
    }
}

struct Parser<'a> {
    lexer: Lexer<'a>,
    labels: Labels<'a>,
    anonymous: u32,
    base: Option<Base>,
    prefixes: BTreeMap<String, String>,
    triples: Vec<Triple>,
    /// For each statement, where the position reader places it (when tracking).
    marks: Vec<Mark>,
    track: bool,
    token: Token,
    /// How many `[ … ]` and `( … )` enclose the current token.
    depth: u32,
}

/// The deepest nesting of blank node property lists and collections read. The reader descends
/// recursively, so deeper text is refused rather than allowed to overflow the stack; the check's
/// projects nest a few levels.
pub const MAX_NESTING: u32 = 256;

impl<'a> Parser<'a> {
    fn new(text: &'a str, options: Options<'a>, track: bool) -> Result<Self, ParseError> {
        // The check decodes with a BOM stripped; n3 would strip one more, which this refuses.
        let text = text.strip_prefix('\u{FEFF}').unwrap_or(text);
        if text.starts_with('\u{FEFF}') {
            return fail("this gate does not read a second byte order mark");
        }
        let mut lexer = Lexer {
            text,
            index: 0,
            line: 1,
            chunk: 0,
            previous: None,
            track,
        };
        let token = lexer.next()?;
        Ok(Parser {
            lexer,
            labels: options.labels,
            anonymous: 0,
            base: options.base.map(Base::new),
            prefixes: BTreeMap::new(),
            triples: Vec::new(),
            marks: Vec::new(),
            track,
            token,
            depth: 0,
        })
    }

    /// Run `read` one nesting level deeper, refusing past `MAX_NESTING`.
    fn nested<T>(
        &mut self,
        read: impl FnOnce(&mut Self) -> Result<T, ParseError>,
    ) -> Result<T, ParseError> {
        if self.depth >= MAX_NESTING {
            return fail(format!(
                "this gate reads blank nodes and collections nested at most {MAX_NESTING} deep"
            ));
        }
        self.depth += 1;
        let read = read(self);
        self.depth -= 1;
        read
    }

    fn advance(&mut self) -> Result<Token, ParseError> {
        let next = self.lexer.next()?;
        Ok(std::mem::replace(&mut self.token, next))
    }

    fn is_punct(&self, byte: u8) -> bool {
        self.token.kind == Kind::Punct(byte)
    }

    fn expect_punct(&mut self, byte: u8) -> Result<(), ParseError> {
        if !self.is_punct(byte) {
            return fail(format!(
                "expected `{}` on line {}",
                byte as char, self.token.mark.line
            ));
        }
        self.advance()?;
        Ok(())
    }

    fn anonymous(&mut self, mark: Mark) -> Term {
        let label = match &mut self.labels {
            Labels::Counter(counter) => {
                let label = format!("n3-{}", **counter);
                **counter += 1;
                label
            }
            Labels::Source(prefix) => {
                self.anonymous += 1;
                format!("{prefix}/anonymous/{}", self.anonymous)
            }
            Labels::Located(prefix) => {
                self.anonymous += 1;
                format!("{prefix}located_{}", self.anonymous)
            }
        };
        Term {
            value: Object::Blank(label),
            mark: Some(mark),
        }
    }

    /// n3's `_resolveIRI`.
    fn resolve(&self, iri: &str) -> Result<String, ParseError> {
        if scheme_length(iri).is_some() {
            return Ok(iri.to_owned());
        }
        let Some(base) = &self.base else {
            return fail("a relative IRI without a base");
        };
        Ok(if iri.is_empty() {
            base.base.clone()
        } else if iri.starts_with('#') {
            format!("{}{iri}", base.base)
        } else if iri.starts_with('?') {
            let cut = base.base.find('?').unwrap_or(base.base.len());
            format!("{}{iri}", &base.base[..cut])
        } else if iri.starts_with("//") {
            if base.scheme.is_empty() {
                return fail("a scheme-relative IRI against a base without a scheme");
            }
            format!("{}{}", base.scheme, remove_dot_segments(iri))
        } else if iri.starts_with('/') {
            format!("{}{}", base.root, remove_dot_segments(iri))
        } else {
            let first_segment = iri.split('/').next().unwrap_or("");
            if first_segment.contains(':') {
                return fail("a relative IRI with a colon in its first segment");
            }
            remove_dot_segments(&format!("{}{iri}", base.path))
        })
    }

    fn entity(&mut self, token: Token) -> Result<Term, ParseError> {
        let value = match token.kind {
            Kind::Iri(iri) | Kind::TypeIri(iri) => self.resolve(&iri)?,
            Kind::Prefixed(prefix, local) | Kind::TypePrefixed(prefix, local) => {
                let Some(namespace) = self.prefixes.get(&prefix) else {
                    return fail(format!("undefined prefix {prefix}:"));
                };
                format!("{namespace}{local}")
            }
            Kind::Blank(name) => {
                return match &self.labels {
                    Labels::Counter(_) => {
                        fail("this gate does not read labeled blank nodes in shapes")
                    }
                    Labels::Source(prefix) | Labels::Located(prefix) => Ok(Term {
                        value: Object::Blank(format!("{prefix}{name}")),
                        mark: Some(token.mark),
                    }),
                };
            }
            other => return fail(format!("expected an entity, not {other:?}")),
        };
        Ok(Term {
            value: Object::Iri(value),
            mark: Some(token.mark),
        })
    }

    fn emit(&mut self, subject: &Term, predicate: &Term, object: &Term) {
        let Object::Iri(predicate_iri) = &predicate.value else {
            unreachable!("predicates are IRIs");
        };
        if self.track {
            let mark = match (predicate.mark, object.mark) {
                (Some(at_predicate), Some(at_object)) if at_object.line > at_predicate.line => {
                    at_object
                }
                (Some(at_predicate), _) => at_predicate,
                (None, Some(at_object)) => at_object,
                (None, None) => subject.mark.unwrap_or(self.token.mark),
            };
            self.marks.push(mark);
        }
        self.triples.push(Triple {
            subject: subject.value.clone(),
            predicate: predicate_iri.clone(),
            object: object.value.clone(),
        });
    }

    fn constant(iri: &str) -> Term {
        Term {
            value: Object::Iri(iri.to_owned()),
            mark: None,
        }
    }

    fn document(&mut self) -> Result<(), ParseError> {
        loop {
            match self.token.kind.clone() {
                Kind::Eof => return Ok(()),
                Kind::AtPrefix | Kind::SparqlPrefix => {
                    let sparql = self.token.kind == Kind::SparqlPrefix;
                    self.advance()?;
                    let Kind::PrefixName(name) = self.token.kind.clone() else {
                        return fail("expected a prefix name");
                    };
                    self.advance()?;
                    let token = self.advance()?;
                    if !matches!(token.kind, Kind::Iri(_)) {
                        return fail("expected an IRI after a prefix");
                    }
                    let Object::Iri(iri) = self.entity(token)?.value else {
                        return fail("expected an IRI after a prefix");
                    };
                    self.prefixes.insert(name, iri);
                    if !sparql {
                        self.expect_punct(b'.')?;
                    }
                }
                Kind::AtBase | Kind::SparqlBase => {
                    let sparql = self.token.kind == Kind::SparqlBase;
                    self.advance()?;
                    let Kind::Iri(iri) = self.token.kind.clone() else {
                        return fail("expected an IRI after a base");
                    };
                    self.advance()?;
                    let resolved = self.resolve(&iri)?;
                    if resolved.is_empty() {
                        return fail("an empty base IRI");
                    }
                    self.base = Some(Base::new(&resolved));
                    if !sparql {
                        self.expect_punct(b'.')?;
                    }
                }
                _ => self.statement()?,
            }
        }
    }

    fn statement(&mut self) -> Result<(), ParseError> {
        let token = self.advance()?;
        match token.kind {
            Kind::Punct(b'[') => {
                let subject = self.anonymous(token.mark);
                if self.is_punct(b']') {
                    self.advance()?;
                    self.predicate_object_list(&subject, b'.')?;
                } else {
                    self.predicate_object_list(&subject, b']')?;
                    self.expect_punct(b']')?;
                    if !self.is_punct(b'.') {
                        self.predicate_object_list(&subject, b'.')?;
                    }
                }
            }
            Kind::Punct(b'(') => {
                let subject = self.collection()?;
                self.predicate_object_list(&subject, b'.')?;
            }
            Kind::Iri(_) | Kind::Prefixed(..) | Kind::Blank(_) => {
                let subject = self.entity(token)?;
                self.predicate_object_list(&subject, b'.')?;
            }
            other => return fail(format!("unexpected {other:?} as a subject")),
        }
        self.expect_punct(b'.')
    }

    /// predicate objects (`;` predicate objects)*, ending before `end` (`.` or `]`).
    fn predicate_object_list(&mut self, subject: &Term, end: u8) -> Result<(), ParseError> {
        loop {
            let token = self.advance()?;
            let predicate = match token.kind {
                Kind::A => Self::constant(RDF_TYPE),
                Kind::Iri(_) | Kind::Prefixed(..) => self.entity(token)?,
                other => return fail(format!("expected a predicate, not {other:?}")),
            };
            loop {
                let object = self.object()?;
                self.emit(subject, &predicate, &object);
                if !self.is_punct(b',') {
                    break;
                }
                self.advance()?;
            }
            if self.is_punct(b';') {
                while self.is_punct(b';') {
                    self.advance()?;
                }
                if self.is_punct(end) {
                    return Ok(());
                }
                continue;
            }
            if self.is_punct(end) {
                return Ok(());
            }
            return fail(format!(
                "expected punctuation on line {}",
                self.token.mark.line
            ));
        }
    }

    fn object(&mut self) -> Result<Term, ParseError> {
        let token = self.advance()?;
        match token.kind {
            Kind::Literal(value, datatype) => self.literal(value, datatype, token.mark),
            Kind::Punct(b'[') => {
                let blank = self.anonymous(token.mark);
                self.property_list(&blank)?;
                Ok(blank)
            }
            Kind::Punct(b'(') => self.collection(),
            Kind::Iri(_) | Kind::Prefixed(..) | Kind::Blank(_) => self.entity(token),
            other => fail(format!("expected an object, not {other:?}")),
        }
    }

    /// The rest of `[ … ]` after its `[`.
    fn property_list(&mut self, blank: &Term) -> Result<(), ParseError> {
        self.nested(|parser| parser.property_list_body(blank))
    }

    fn property_list_body(&mut self, blank: &Term) -> Result<(), ParseError> {
        if !self.is_punct(b']') {
            self.predicate_object_list(blank, b']')?;
        }
        self.expect_punct(b']')
    }

    /// A literal's term: numbers and booleans at their token, strings where n3 completes them
    /// (at the language or datatype token, else at the token after the string).
    fn literal(
        &mut self,
        value: String,
        typed: Option<&'static str>,
        mark: Mark,
    ) -> Result<Term, ParseError> {
        let literal =
            |lexical: String, datatype: &str, language: Option<String>, mark: Mark| Term {
                value: Object::Literal {
                    lexical,
                    datatype: datatype.to_owned(),
                    language,
                },
                mark: Some(mark),
            };
        if let Some(datatype) = typed {
            return Ok(literal(value, datatype, None, mark));
        }
        match self.token.kind.clone() {
            Kind::Lang(tag) => {
                let at = self.advance()?.mark;
                Ok(literal(value, RDF_LANG_STRING, Some(tag), at))
            }
            Kind::TypeIri(_) | Kind::TypePrefixed(..) => {
                let token = self.advance()?;
                let at = token.mark;
                let Object::Iri(datatype) = self.entity(token)?.value else {
                    return fail("a datatype must be an IRI");
                };
                if datatype == RDF_LANG_STRING || datatype == RDF_DIR_LANG_STRING {
                    return fail("a language-tagged string with an explicit datatype");
                }
                Ok(literal(value, &datatype, None, at))
            }
            _ => Ok(literal(value, XSD_STRING, None, self.token.mark)),
        }
    }

    /// A collection after its `(`: its head, with the cells emitted in n3's order and the closing
    /// `rdf:rest rdf:nil` emitted at the `)`.
    fn collection(&mut self) -> Result<Term, ParseError> {
        let (head, last) = self.cells()?;
        if let Some(last) = last {
            self.emit(&last, &Self::constant(RDF_REST), &Self::constant(RDF_NIL));
        }
        Ok(head)
    }

    /// The cells of a collection up to its `)`: the head and the last cell (None when empty).
    fn cells(&mut self) -> Result<(Term, Option<Term>), ParseError> {
        self.nested(Self::cells_body)
    }

    fn cells_body(&mut self) -> Result<(Term, Option<Term>), ParseError> {
        let mut head: Option<Term> = None;
        let mut previous: Option<Term> = None;
        loop {
            if self.is_punct(b')') {
                self.advance()?;
                return Ok(match (head, previous) {
                    (Some(head), Some(last)) => (head, Some(last)),
                    _ => (Self::constant(RDF_NIL), None),
                });
            }
            let token = self.advance()?;
            let cell = match token.kind {
                Kind::Punct(b'[') => {
                    let cell = self.anonymous(token.mark);
                    let item = self.anonymous(token.mark);
                    self.link(&mut head, previous.as_ref(), &cell);
                    self.emit(&cell, &Self::constant(RDF_FIRST), &item);
                    self.property_list(&item)?;
                    cell
                }
                Kind::Punct(b'(') => {
                    let cell = self.anonymous(token.mark);
                    self.link(&mut head, previous.as_ref(), &cell);
                    let (inner, last) = self.cells()?;
                    self.emit(&cell, &Self::constant(RDF_FIRST), &inner);
                    if let Some(last) = last {
                        self.emit(&last, &Self::constant(RDF_REST), &Self::constant(RDF_NIL));
                    }
                    cell
                }
                Kind::Literal(value, typed) => {
                    let cell = self.anonymous(token.mark);
                    self.link(&mut head, previous.as_ref(), &cell);
                    let item = self.literal(value, typed, token.mark)?;
                    self.emit(&cell, &Self::constant(RDF_FIRST), &item);
                    cell
                }
                Kind::Iri(_) | Kind::Prefixed(..) | Kind::Blank(_) => {
                    let mark = token.mark;
                    let item = self.entity(token)?;
                    let cell = self.anonymous(mark);
                    self.link(&mut head, previous.as_ref(), &cell);
                    self.emit(&cell, &Self::constant(RDF_FIRST), &item);
                    cell
                }
                other => return fail(format!("unexpected {other:?} in a list")),
            };
            previous = Some(cell);
        }
    }

    fn link(&mut self, head: &mut Option<Term>, previous: Option<&Term>, cell: &Term) {
        match previous {
            None => *head = Some(cell.clone()),
            Some(previous) => self.emit(previous, &Self::constant(RDF_REST), cell),
        }
    }
}

/// n3's `_removeDotSegments`, over characters (n3 counts UTF-16 units; the two agree on the
/// characters that decide anything here).
fn remove_dot_segments(iri: &str) -> String {
    let bytes = iri.as_bytes();
    let has_dots = iri.match_indices('.').any(|(index, _)| {
        if index != 0 && bytes[index - 1] != b'/' {
            return false;
        }
        let mut end = index + 1;
        if bytes.get(end) == Some(&b'.') {
            end += 1;
        }
        end == bytes.len() || matches!(bytes[end], b'/' | b'#' | b'?')
    });
    if !has_dots {
        return iri.to_owned();
    }
    let chars: Vec<char> = iri.chars().collect();
    let length = chars.len() as isize;
    let at = |i: isize| -> Option<char> {
        if i >= 0 && i < length {
            Some(chars[i as usize])
        } else {
            None
        }
    };
    let substring = |from: isize, to: isize| -> String {
        let from = from.clamp(0, length) as usize;
        let to = to.clamp(0, length) as usize;
        if from >= to {
            String::new()
        } else {
            chars[from..to].iter().collect()
        }
    };
    let mut result: Vec<char> = Vec::new();
    let mut i: isize = -1;
    let mut path_start: isize = -1;
    let mut segment_start: isize = 0;
    let mut next = Some('/');
    while i < length {
        match next {
            Some(':') => {
                if path_start < 0 {
                    i += 1;
                    if at(i) == Some('/') {
                        i += 1;
                        if at(i) == Some('/') {
                            loop {
                                path_start = i + 1;
                                if path_start < length && at(path_start) != Some('/') {
                                    i = path_start;
                                } else {
                                    break;
                                }
                            }
                        }
                    }
                }
            }
            Some('?') | Some('#') => {
                i = length;
            }
            Some('/') => {
                if at(i + 1) == Some('.') {
                    i += 1;
                    next = at(i + 1);
                    match next {
                        Some('/') => {
                            result.extend(substring(segment_start, i - 1).chars());
                            segment_start = i + 1;
                        }
                        None | Some('?') | Some('#') => {
                            let kept: String = result.iter().collect();
                            return format!(
                                "{kept}{}{}",
                                substring(segment_start, i),
                                substring(i + 1, length)
                            );
                        }
                        Some('.') => {
                            i += 1;
                            next = at(i + 1);
                            if matches!(next, None | Some('/') | Some('?') | Some('#')) {
                                result.extend(substring(segment_start, i - 2).chars());
                                segment_start = result
                                    .iter()
                                    .rposition(|c| *c == '/')
                                    .map_or(-1, |found| found as isize);
                                if segment_start >= path_start {
                                    result.truncate(segment_start.max(0) as usize);
                                }
                                if next != Some('/') {
                                    let kept: String = result.iter().collect();
                                    return format!("{kept}/{}", substring(i + 1, length));
                                }
                                segment_start = i + 1;
                            }
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }
        i += 1;
        next = at(i);
    }
    let kept: String = result.iter().collect();
    format!("{kept}{}", substring(segment_start, length))
}

/// Line starts of a text, in UTF-16 units, for the check's token positions.
#[allow(dead_code)] // Positions and source labels are what the undeclared-annotation report needs; the tests compare them with n3.
struct LineIndex {
    starts: Vec<u32>,
    /// Each line's count of leading spaces and tabs.
    indents: Vec<u32>,
    length: u32,
}

#[allow(dead_code)]
impl LineIndex {
    fn new(text: &str) -> Self {
        let units: Vec<u16> = text.encode_utf16().collect();
        let mut starts = vec![0u32];
        for (index, unit) in units.iter().enumerate() {
            if *unit == 10 || (*unit == 13 && units.get(index + 1) != Some(&10)) {
                starts.push(index as u32 + 1);
            }
        }
        let indents = starts
            .iter()
            .map(|start| {
                let mut index = *start as usize;
                while index < units.len() && (units[index] == 32 || units[index] == 9) {
                    index += 1;
                }
                index as u32 - start
            })
            .collect();
        LineIndex {
            starts,
            indents,
            length: units.len() as u32,
        }
    }

    /// `tokenPosition` of the check's position reader.
    fn position(&self, mark: Mark) -> Position {
        let line = mark.line as usize;
        let base = if mark.line == 1 {
            1
        } else {
            self.indents.get(line - 1).map_or(1, |indent| indent + 1)
        };
        let column = base + mark.start;
        let start = self.starts.get(line - 1).copied().unwrap_or(0);
        let next = self.starts.get(line).copied().unwrap_or(self.length);
        Position {
            line: mark.line,
            column: if column <= next.saturating_sub(start) {
                column
            } else {
                base
            },
        }
    }
}

/// N-Triples for one graph. Blank labels are `prefix0`, `prefix1`, … in first-seen order.
/// `labels` maps each original blank id to the wire label (without `_:`).
pub fn ntriples(triples: &[Triple], prefix: &str) -> (String, Vec<String>) {
    let mut labels: Vec<String> = Vec::new();
    let mut text = String::new();
    for triple in triples {
        write_triple(&mut text, triple, prefix, &mut labels);
    }
    (text, labels)
}

/// Append one N-Triples line, `<s> <p> <o> .` and a newline, to `out`.
pub fn write_triple(out: &mut String, triple: &Triple, prefix: &str, labels: &mut Vec<String>) {
    write_term(out, &triple.subject, prefix, labels);
    out.push_str(" <");
    out.push_str(&triple.predicate);
    out.push_str("> ");
    write_term(out, &triple.object, prefix, labels);
    out.push_str(" .\n");
}

fn write_term(out: &mut String, term: &Object, prefix: &str, labels: &mut Vec<String>) {
    match term {
        Object::Iri(iri) => {
            out.push('<');
            out.push_str(iri);
            out.push('>');
        }
        Object::Blank(label) => {
            let index = if let Some(found) = labels.iter().position(|item| item == label) {
                found
            } else {
                labels.push(label.clone());
                labels.len() - 1
            };
            out.push_str("_:");
            out.push_str(prefix);
            out.push_str(&index.to_string());
        }
        Object::Literal {
            lexical,
            datatype,
            language,
        } => {
            out.push('"');
            escape_lexical(out, lexical);
            out.push('"');
            if let Some(language) = language {
                out.push('@');
                out.push_str(language);
            } else if datatype != XSD_STRING {
                out.push_str("^^<");
                out.push_str(datatype);
                out.push('>');
            }
        }
    }
}

/// Canonical N-Quads literal escaping (rdf-canonize): `\b \t \n \f \r \" \\`, the other C0
/// controls and DEL as `\uXXXX`.
fn escape_lexical(out: &mut String, lexical: &str) {
    for character in lexical.chars() {
        match character {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{08}' => out.push_str("\\b"),
            '\u{0C}' => out.push_str("\\f"),
            ch if (ch as u32) < 0x20 || ch == '\u{7F}' => {
                out.push_str(&format!("\\u{:04X}", ch as u32));
            }
            ch => out.push(ch),
        }
    }
}

/// RDFC-1.0 canonical N-Quads for a blank-free graph: the distinct statements sorted as
/// rdf-canonize sorts them (by UTF-16 code units), one trailing LF per line.
pub fn graph_hash(triples: &[Triple]) -> Result<String, ParseError> {
    use sha2::{Digest, Sha256};
    // Every line goes into one buffer; the ranges are sorted by their text, then hashed in order,
    // each followed by its newline. Same bytes as sorting and joining owned lines.
    let mut text = String::new();
    let mut ranges = Vec::with_capacity(triples.len());
    let mut labels = Vec::new();
    if triples.iter().any(|triple| {
        matches!(triple.subject, Object::Blank(_)) || matches!(triple.object, Object::Blank(_))
    }) {
        return blank_graph_hash(triples);
    }
    for triple in triples {
        let start = text.len();
        write_triple(&mut text, triple, "b", &mut labels);
        ranges.push(start..text.len() - 1);
    }
    if text.is_ascii() {
        ranges.sort_unstable_by(|left, right| text[left.clone()].cmp(&text[right.clone()]));
    } else {
        ranges.sort_unstable_by(|left, right| {
            text[left.clone()]
                .encode_utf16()
                .cmp(text[right.clone()].encode_utf16())
        });
    }
    ranges.dedup_by(|left, right| text[left.clone()] == text[right.clone()]);
    let mut hasher = Sha256::new();
    for range in ranges {
        hasher.update(text[range].as_bytes());
        hasher.update(b"\n");
    }
    Ok(format!("sha256:{:x}", hasher.finalize()))
}

/// A triple's N-Quads line, without its newline, with each blank node written as `name` gives it.
fn quad_line(triple: &Triple, name: &dyn Fn(&str) -> String) -> String {
    let mut out = String::new();
    let mut none = Vec::new();
    let mut term = |out: &mut String, term: &Object| match term {
        Object::Blank(label) => {
            out.push_str("_:");
            out.push_str(&name(label));
        }
        other => write_term(out, other, "", &mut none),
    };
    term(&mut out, &triple.subject);
    out.push_str(" <");
    out.push_str(&triple.predicate);
    out.push_str("> ");
    term(&mut out, &triple.object);
    out.push_str(" .");
    out
}

fn utf16_sort(lines: &mut [String]) {
    lines.sort_by(|left, right| left.encode_utf16().cmp(right.encode_utf16()));
}

/// RDFC-1.0 for a graph whose blank nodes each have a unique first-degree hash, which names
/// them all without the N-degree step: every blank node of an Erden restriction is the object of
/// a statement about a different class or property. Any other graph is refused.
fn blank_graph_hash(triples: &[Triple]) -> Result<String, ParseError> {
    use sha2::{Digest, Sha256};
    let mut unique: Vec<&Triple> = Vec::new();
    {
        let mut seen = std::collections::HashSet::new();
        for triple in triples {
            if seen.insert(triple) {
                unique.push(triple);
            }
        }
    }
    let mut mentions: std::collections::BTreeMap<&str, Vec<&Triple>> =
        std::collections::BTreeMap::new();
    for triple in &unique {
        for term in [&triple.subject, &triple.object] {
            if let Object::Blank(label) = term {
                let list = mentions.entry(label.as_str()).or_default();
                if !list.iter().any(|item| std::ptr::eq(*item, *triple)) {
                    list.push(triple);
                }
            }
        }
    }
    let mut hashes: Vec<(String, &str)> = Vec::new();
    for (label, quads) in &mentions {
        let mut lines: Vec<String> = quads
            .iter()
            .map(|triple| {
                let mut line = quad_line(triple, &|other: &str| {
                    if other == *label {
                        "a".to_owned()
                    } else {
                        "z".to_owned()
                    }
                });
                line.push('\n');
                line
            })
            .collect();
        utf16_sort(&mut lines);
        let mut hasher = Sha256::new();
        for line in &lines {
            hasher.update(line.as_bytes());
        }
        hashes.push((format!("{:x}", hasher.finalize()), label));
    }
    hashes.sort();
    if hashes.windows(2).any(|pair| pair[0].0 == pair[1].0) {
        return Err(ParseError {
            message:
                "this gate hashes graphs whose blank nodes each have a unique first-degree hash"
                    .to_owned(),
        });
    }
    let canonical: std::collections::HashMap<&str, String> = hashes
        .iter()
        .enumerate()
        .map(|(index, (_, label))| (*label, format!("c14n{index}")))
        .collect();
    let mut lines: Vec<String> = unique
        .iter()
        .map(|triple| quad_line(triple, &|label: &str| canonical[label].clone()))
        .collect();
    utf16_sort(&mut lines);
    lines.dedup();
    let mut hasher = Sha256::new();
    for line in &lines {
        hasher.update(line.as_bytes());
        hasher.update(b"\n");
    }
    Ok(format!("sha256:{:x}", hasher.finalize()))
}

#[cfg(test)]
mod tests {
    use super::{Labels, Object, Options, graph_hash, locate, parse, parse_with};

    #[test]
    fn pass_ontology_graph_hash_matches_the_golden_report() {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../bench/latency/fixtures/pass/ontology.ttl"
        );
        let text = std::fs::read_to_string(path).expect("ontology");
        let mut blanks = 0;
        let triples = parse(&text, &mut blanks).expect("parse");
        let hash = graph_hash(&triples).expect("hash");
        assert_eq!(
            hash,
            "sha256:35fe82264a1c86e33142b7c359df86a05d434c274508cf91bd796f25873eabce"
        );
        assert_eq!(blanks, 0);
    }

    fn ontology(text: &str) -> Vec<super::Triple> {
        parse_with(
            text,
            Options {
                base: Some("https://example.invalid/dir/base"),
                labels: Labels::Source("erden_x_"),
            },
        )
        .expect("parse")
    }

    #[test]
    fn reads_strings_numbers_and_names_as_n3_does() {
        let triples = ontology(
            "@prefix ex: <https://example.invalid/e#> .\n\
             ex:a ex:p \"\"\"two\nlines\"\"\"@EN-gb , 'it\\'s'^^ex:t, -1.5e3, .5, 7, true ;\n\
               ex:q <#frag>, <>, ex:b.c, \"caf\\u00e9 \\\"q\\\"\", <../up> .\n",
        );
        let objects: Vec<&Object> = triples.iter().map(|triple| &triple.object).collect();
        assert_eq!(
            objects[0],
            &Object::Literal {
                lexical: "two\nlines".into(),
                datatype: super::RDF_LANG_STRING.into(),
                language: Some("en-gb".into())
            }
        );
        assert!(
            matches!(objects[1], Object::Literal { lexical, datatype, .. } if lexical == "it's" && datatype == "https://example.invalid/e#t")
        );
        assert!(
            matches!(objects[2], Object::Literal { lexical, datatype, .. } if lexical == "-1.5e3" && datatype.ends_with("double"))
        );
        assert!(
            matches!(objects[3], Object::Literal { lexical, datatype, .. } if lexical == ".5" && datatype.ends_with("decimal"))
        );
        assert!(
            matches!(objects[4], Object::Literal { datatype, .. } if datatype.ends_with("integer"))
        );
        assert!(
            matches!(objects[5], Object::Literal { datatype, .. } if datatype.ends_with("boolean"))
        );
        assert_eq!(
            objects[6],
            &Object::Iri("https://example.invalid/dir/base#frag".into())
        );
        assert_eq!(
            objects[7],
            &Object::Iri("https://example.invalid/dir/base".into())
        );
        assert_eq!(
            objects[8],
            &Object::Iri("https://example.invalid/e#b.c".into())
        );
        assert!(matches!(objects[9], Object::Literal { lexical, .. } if lexical == "café \"q\""));
        assert_eq!(
            objects[10],
            &Object::Iri("https://example.invalid/up".into())
        );
    }

    #[test]
    fn lists_and_blank_labels_follow_n3() {
        let triples = ontology(
            "@prefix ex: <https://example.invalid/e#> .\nex:a ex:p ( ex:b [ ex:q 1 ] ) ; ex:r _:x .\n",
        );
        let text: Vec<String> = triples
            .iter()
            .map(|triple| {
                format!(
                    "{:?} {} {:?}",
                    triple.subject, triple.predicate, triple.object
                )
            })
            .collect();
        assert_eq!(text.len(), 7, "{text:#?}");
        assert!(
            text[0].contains("anonymous/1")
                && text[0].ends_with("Iri(\"https://example.invalid/e#b\")")
        );
        assert!(
            text[1].contains("anonymous/1")
                && text[1].contains("rest")
                && text[1].contains("anonymous/2")
        );
        assert!(
            text[2].contains("anonymous/2")
                && text[2].contains("first")
                && text[2].contains("anonymous/3")
        );
        assert!(text[3].contains("anonymous/3") && text[3].contains("#q"));
        assert!(text[4].contains("nil"));
        assert!(text[5].contains("#p") && text[5].contains("anonymous/1"));
        assert!(text[6].contains("erden_x_x"));
        let mut blanks = 0;
        assert!(parse("<a:s> <a:p> _:x .", &mut blanks).is_err());
        for bad in [
            "<a:s> <a:p> 1.2.3 .",
            "<a:s> <a:p> \"a\nb\" .",
            "<a:s> <a:p> <<a:x>> .",
            "<a:s> <a:p> ex:x .",
            "<a:s> <a:p> \"x\"^^ <a:t> .",
            "<a:s> <a:p> \"x\"@en--ltr .",
            "<a:s> <a:p> <rel> .",
        ] {
            assert!(parse(bad, &mut blanks).is_err(), "{bad}");
        }
    }

    /// Writes, for each `.ttl` file under `$TURTLE_CORPUS`, the located statements as JSON lines
    /// (or the refusal), for comparison with n3 by `native-gate/scripts/turtle-diff.mjs`.
    #[test]
    #[ignore]
    fn dump_corpus() {
        let Ok(dir) = std::env::var("TURTLE_CORPUS") else {
            return;
        };
        let mut out = String::new();
        let mut names: Vec<_> = std::fs::read_dir(&dir)
            .expect("corpus")
            .map(|entry| entry.expect("entry").path())
            .filter(|path| path.extension().is_some_and(|ext| ext == "ttl"))
            .collect();
        names.sort();
        let term = |object: &Object| match object {
            Object::Iri(iri) => serde_json::json!({ "iri": iri }),
            Object::Blank(label) => serde_json::json!({ "blank": label }),
            Object::Literal {
                lexical,
                datatype,
                language,
            } => {
                serde_json::json!({ "value": lexical, "datatype": datatype, "language": language.clone().unwrap_or_default() })
            }
        };
        for path in names {
            let text = std::fs::read_to_string(&path).expect("read");
            let name = path.file_name().unwrap().to_string_lossy().to_string();
            match locate(
                &text,
                Options {
                    base: Some("https://example.invalid/dir/base"),
                    labels: Labels::Source("erden_x_"),
                },
            ) {
                Ok(located) => {
                    let lines: Vec<_> = located
                        .iter()
                        .map(|(triple, position)| {
                            serde_json::json!([
                                term(&triple.subject),
                                triple.predicate,
                                term(&triple.object),
                                position.line,
                                position.column
                            ])
                        })
                        .collect();
                    out.push_str(&serde_json::json!({ "file": name, "quads": lines }).to_string());
                }
                Err(error) => out.push_str(
                    &serde_json::json!({ "file": name, "error": error.message }).to_string(),
                ),
            }
            out.push('\n');
        }
        std::fs::write(format!("{dir}/rust.jsonl"), out).expect("write");
    }

    #[test]
    fn locates_statements_as_the_position_reader_does() {
        let text = "@prefix ex: <https://example.invalid/e#> .\n\nex:a a ex:C ;\n    ex:label \"é\" ,\n      \"x\" ;\n    ex:note\n      \"y\"^^ex:t .\n";
        let located = locate(
            text,
            Options {
                base: None,
                labels: Labels::Source("p"),
            },
        )
        .expect("locate");
        let places: Vec<(u32, u32)> = located
            .iter()
            .map(|(_, position)| (position.line, position.column))
            .collect();
        // `a`: at its object. Same-line objects: at the predicate. A string on a later line: at the
        // token after it; a typed one: at its
        // datatype, after the `^^`.
        assert_eq!(places, vec![(3, 8), (4, 5), (5, 11), (7, 12)]);
    }
}
