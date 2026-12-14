// Ported code. The Turtle and N-Triples reader below is a port of N3.js 2.1.1 (the `n3` package,
// https://github.com/rdfjs/N3.js, src/N3Lexer.js and src/N3Parser.js), Copyright (c) 2012-present
// Ruben Verborgh, under the MIT License. The license text is in native-cli/qualification/ported/n3@2.1.1/
// (PORTED.json) and in the native front's third-party notices.
//! A Turtle and N-Triples reader that gives the quads n3 2.1.1 gives Erden for the same text.
//!
//! Erden parses `.ttl` and `.nt` sources with n3's `Parser` (packages/ontology/src/source-formats/parse.ts): a
//! `blankNodePrefix` of `erden_<sha256(source id)>_`, so `_:x` becomes `erden_…_x`, and a data factory whose
//! `blankNode()` without a name returns `erden_…_/anonymous/<n>`, numbered from 1 in the order n3 calls it. This
//! reader follows n3's lexer and parser token for token: the same token rules (including n3's own leniencies, such as
//! `\-` in strings), the same base-IRI resolution (`_resolveRelativeIRI`, `_removeDotSegments`), the same lexical forms
//! (numbers and booleans verbatim, language tags and directions lower-cased) and the same blank-node numbering.
//!
//! It is strict where n3 is: what n3 refuses, it refuses. It refuses more than n3 in a few places on purpose (RDF 1.2
//! reifiers, annotations and triple terms, `VERSION`, astral escapes past U+10FFFF, `--` after a language tag that is
//! not `--ltr` or `--rtl`); a refusal means the caller does not answer natively, so the messages are not n3's.

use super::term::{Literal, Term, Triple};

const RDF: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#";
const XSD: &str = "http://www.w3.org/2001/XMLSchema#";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal(pub String);

impl std::fmt::Display for Refusal {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(formatter)
    }
}

type Result<T> = std::result::Result<T, Refusal>;

fn refuse<T>(message: impl Into<String>) -> Result<T> {
    Err(Refusal(message.into()))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Syntax {
    Turtle,
    NTriples,
    /// Read by Oxigraph (super::formats), not by this reader.
    RdfXml,
    /// Read by Oxigraph (super::formats), not by this reader.
    JsonLd,
}

/// Parses one source's text (already decoded as strict UTF-8, its first BOM removed as `TextDecoder` does).
pub fn parse(
    text: &str,
    syntax: Syntax,
    base_iri: &str,
    blank_prefix: &str,
) -> Result<Vec<Triple>> {
    if matches!(syntax, Syntax::RdfXml | Syntax::JsonLd) {
        return refuse("RDF/XML and JSON-LD are not Turtle");
    }
    // n3's lexer strips one more leading BOM of its own.
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let tokens = Lexer::new(text, syntax == Syntax::NTriples).tokenize()?;
    let mut parser = Parser {
        tokens,
        index: 0,
        line_mode: syntax == Syntax::NTriples,
        base: Base::new(base_iri)?,
        prefixes: Vec::new(),
        blank_prefix: blank_prefix.to_owned(),
        anonymous: 0,
        depth: 0,
        triples: Vec::new(),
    };
    parser.document()?;
    Ok(parser.triples)
}

// ---------------------------------------------------------------------------------------------------------------
// Lexer

#[derive(Debug, Clone, PartialEq, Eq)]
enum Token {
    Iri(String),
    TypeIri(String),
    Prefixed {
        prefix: String,
        local: String,
    },
    Type {
        prefix: String,
        local: String,
    },
    Prefix(String),
    Blank(String),
    /// A string literal; a following language tag or datatype is a separate token.
    String(String),
    /// A number or boolean: its lexical form and datatype.
    Typed {
        lexical: String,
        datatype: &'static str,
    },
    Langcode(String),
    Dircode(String),
    AtPrefix,
    AtBase,
    SparqlPrefix,
    SparqlBase,
    A,
    Dot,
    Comma,
    Semicolon,
    OpenBracket,
    CloseBracket,
    OpenParen,
    CloseParen,
    Eof,
}

impl Token {
    /// The lexer's `_previousMarker` classes that change how later text is read.
    fn marker(&self) -> Marker {
        match self {
            Token::String(_) | Token::Typed { .. } => Marker::Literal,
            Token::Langcode(_) => Marker::Langcode,
            Token::AtPrefix | Token::SparqlPrefix => Marker::Prefix,
            _ => Marker::Other,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Marker {
    Other,
    Literal,
    Langcode,
    Prefix,
}

struct Lexer<'a> {
    input: &'a str,
    position: usize,
    line_mode: bool,
    previous: Marker,
}

fn is_base_char(c: char) -> bool {
    matches!(c,
        'A'..='Z' | 'a'..='z' | '\u{c0}'..='\u{d6}' | '\u{d8}'..='\u{f6}' | '\u{f8}'..='\u{2ff}' |
        '\u{370}'..='\u{37d}' | '\u{37f}'..='\u{1fff}' | '\u{200c}' | '\u{200d}' | '\u{2070}'..='\u{218f}' |
        '\u{2c00}'..='\u{2fef}' | '\u{3001}'..='\u{d7ff}' | '\u{f900}'..='\u{fdcf}' | '\u{fdf0}'..='\u{fffd}' |
        '\u{10000}'..='\u{effff}')
}

/// `[\-0-9A-Z_a-z\xb7\xc0-\xd6\xd8-\xf6\xf8-ͽͿ-῿‌‍‿⁀⁰-↏…]` plus astral.
fn is_name_char(c: char) -> bool {
    matches!(c,
        '-' | '0'..='9' | 'A'..='Z' | '_' | 'a'..='z' | '\u{b7}' | '\u{c0}'..='\u{d6}' | '\u{d8}'..='\u{f6}' |
        '\u{f8}'..='\u{37d}' | '\u{37f}'..='\u{1fff}' | '\u{200c}' | '\u{200d}' | '\u{203f}' | '\u{2040}' |
        '\u{2070}'..='\u{218f}' | '\u{2c00}'..='\u{2fef}' | '\u{3001}'..='\u{d7ff}' | '\u{f900}'..='\u{fdcf}' |
        '\u{fdf0}'..='\u{fffd}' | '\u{10000}'..='\u{effff}')
}

/// The first character of a local name: `[0-:A-Z_a-z…]` (digits and `:` included) plus astral.
fn is_local_first(c: char) -> bool {
    matches!(c, '0'..=':' | '_') || is_base_char(c)
}

/// A later character of a local name, the dot excluded: `[\-0-:A-Z_a-z\xb7…]` plus astral.
fn is_local_char(c: char) -> bool {
    c == ':' || is_name_char(c)
}

fn is_local_escape(c: char) -> bool {
    matches!(c, '!' | '#'..='/' | ';' | '=' | '?' | '@' | '_' | '~')
}

fn is_space(c: char) -> bool {
    // A terminator lookahead in n3 accepts any `\s`, but only these are ever skipped between tokens, so another
    // space character fails on the next token in n3 and here alike.
    matches!(c, ' ' | '\t' | '\n' | '\r')
}

impl<'a> Lexer<'a> {
    fn new(input: &'a str, line_mode: bool) -> Self {
        Lexer {
            input,
            position: 0,
            line_mode,
            previous: Marker::Other,
        }
    }

    fn rest(&self) -> &'a str {
        &self.input[self.position..]
    }

    fn tokenize(mut self) -> Result<Vec<Token>> {
        let mut tokens = Vec::new();
        loop {
            self.skip()?;
            if self.position >= self.input.len() {
                tokens.push(Token::Eof);
                return Ok(tokens);
            }
            let token = self.token()?;
            self.previous = token.marker();
            tokens.push(token);
        }
    }

    /// `_newline`, `_whitespace`, and a final comment (`_endOfFile`): spaces and tabs, a comment that runs to the end
    /// of its line, and line breaks.
    fn skip(&mut self) -> Result<()> {
        loop {
            let rest = self.rest().as_bytes();
            let mut index = 0;
            while index < rest.len() && (rest[index] == b' ' || rest[index] == b'\t') {
                index += 1;
            }
            if index < rest.len() && rest[index] == b'#' {
                while index < rest.len() && rest[index] != b'\n' && rest[index] != b'\r' {
                    index += 1;
                }
            }
            match rest.get(index) {
                None => {
                    self.position = self.input.len();
                    return Ok(());
                }
                Some(b'\r') if rest.get(index + 1) == Some(&b'\n') => self.position += index + 2,
                Some(b'\r' | b'\n') => self.position += index + 1,
                Some(_) => {
                    self.position += index;
                    return Ok(());
                }
            }
        }
    }

    fn token(&mut self) -> Result<Token> {
        let rest = self.rest();
        let first = rest.chars().next().unwrap_or('\0');
        match first {
            '^' => {
                if !rest.starts_with("^^") {
                    return refuse("unexpected ^");
                }
                self.position += 2;
                if self.rest().starts_with('<') {
                    match self.iri()? {
                        Token::Iri(value) => Ok(Token::TypeIri(value)),
                        _ => refuse("a datatype must be an IRI"),
                    }
                } else if self.line_mode {
                    refuse("a datatype must be an IRI")
                } else {
                    match self.prefixed()? {
                        Token::Prefixed { prefix, local } => Ok(Token::Type { prefix, local }),
                        _ => refuse("a datatype must be an IRI"),
                    }
                }
            }
            '<' => self.iri(),
            '>' => refuse("RDF 1.2 reified triples are not read natively"),
            '_' => self.blank(),
            '"' => self.string('"'),
            '\'' if !self.line_mode => self.string('\''),
            '@' => self.at(),
            '.' => {
                let next = rest[1..].chars().next();
                if next.is_none_or(|c| !c.is_ascii_digit()) {
                    self.position += 1;
                    return Ok(Token::Dot);
                }
                self.number()
            }
            '0'..='9' | '+' | '-' => {
                if rest[1..].starts_with('-') {
                    if self.previous == Marker::Langcode {
                        for (text, value) in [("--ltr", "ltr"), ("--rtl", "rtl")] {
                            if rest.starts_with(text) {
                                self.position += text.len();
                                return Ok(Token::Dircode(value.to_owned()));
                            }
                        }
                        return refuse(
                            "a base direction other than --ltr or --rtl is not read natively",
                        );
                    }
                    return refuse("unexpected --");
                }
                self.number()
            }
            'B' | 'b' | 'P' | 'p' | 'G' | 'g' | 'V' | 'v' if !self.line_mode => {
                for keyword in ["PREFIX", "BASE", "VERSION", "GRAPH"] {
                    if rest.len() > keyword.len()
                        && rest.is_char_boundary(keyword.len())
                        && rest[..keyword.len()].eq_ignore_ascii_case(keyword)
                        && rest[keyword.len()..]
                            .starts_with(|c: char| is_space(c) || c == '#' || c == '<')
                    {
                        self.position += keyword.len();
                        return match keyword {
                            "PREFIX" => Ok(Token::SparqlPrefix),
                            "BASE" => Ok(Token::SparqlBase),
                            _ => refuse(format!("{keyword} is not read natively")),
                        };
                    }
                }
                self.inconclusive()
            }
            'f' | 't' if !self.line_mode => {
                for word in ["true", "false"] {
                    if rest.starts_with(word)
                        && rest[word.len()..]
                            .starts_with(|c: char| is_space(c) || ".,;#()[]{}\"'<>".contains(c))
                    {
                        self.position += word.len();
                        return Ok(Token::Typed {
                            lexical: word.to_owned(),
                            datatype: "boolean",
                        });
                    }
                }
                self.inconclusive()
            }
            'a' if !self.line_mode => {
                if rest[1..].starts_with(|c: char| is_space(c) || "#()[]{}\"'<>".contains(c)) {
                    self.position += 1;
                    return Ok(Token::A);
                }
                self.inconclusive()
            }
            ',' | ';' | '[' | ']' | '(' | ')' if !self.line_mode => {
                if rest.starts_with(")>>") {
                    return refuse("RDF 1.2 triple terms are not read natively");
                }
                self.position += 1;
                Ok(match first {
                    ',' => Token::Comma,
                    ';' => Token::Semicolon,
                    '[' => Token::OpenBracket,
                    ']' => Token::CloseBracket,
                    '(' => Token::OpenParen,
                    _ => Token::CloseParen,
                })
            }
            '~' | '{' | '}' | '|' => {
                refuse("RDF 1.2 annotations, reifiers and graphs are not read natively")
            }
            '!' | '=' | '?' => refuse(format!("unexpected {first}")),
            _ if self.line_mode => refuse(format!("unexpected {first}")),
            _ => self.inconclusive(),
        }
    }

    fn inconclusive(&mut self) -> Result<Token> {
        if self.line_mode {
            return refuse("unexpected name");
        }
        if self.previous == Marker::Prefix {
            if let Some(token) = self.prefix_declaration() {
                return Ok(token);
            }
        }
        self.prefixed()
    }

    /// The PN_PREFIX at the start of `text` (possibly empty), as n3's regular expression reads it.
    fn pn_prefix(text: &str) -> usize {
        let mut chars = text.char_indices().peekable();
        match chars.peek() {
            Some(&(_, c)) if is_base_char(c) => {
                chars.next();
            }
            _ => return 0,
        }
        let mut end = text.chars().next().map_or(0, char::len_utf8);
        loop {
            let rest = &text[end..];
            let mut iter = rest.chars();
            match iter.next() {
                Some('.') => match iter.next() {
                    Some(c) if is_name_char(c) => end += 1 + c.len_utf8(),
                    _ => return end,
                },
                Some(c) if is_name_char(c) => end += c.len_utf8(),
                _ => return end,
            }
        }
    }

    /// `_prefix`: a prefix name and its colon, followed by `#`, a space or `<`.
    fn prefix_declaration(&mut self) -> Option<Token> {
        let rest = self.rest();
        let end = Self::pn_prefix(rest);
        if !rest[end..].starts_with(':') {
            return None;
        }
        if !rest[end + 1..].starts_with(|c: char| c == '#' || c == '<' || is_space(c)) {
            return None;
        }
        let name = rest[..end].to_owned();
        self.position += end + 1;
        Some(Token::Prefix(name))
    }

    /// `_prefixed`: a prefixed name, its local part unescaped.
    fn prefixed(&mut self) -> Result<Token> {
        let rest = self.rest();
        let prefix_end = Self::pn_prefix(rest);
        if !rest[prefix_end..].starts_with(':') {
            return refuse("expected a prefixed name");
        }
        let local_start = prefix_end + 1;
        let bytes = rest.as_bytes();
        // One local-name unit at `at`: its length, and whether it is a dot.
        let unit = |at: usize, first: bool| -> Option<(usize, bool)> {
            let c = rest[at..].chars().next()?;
            if c == '%' {
                let hex = |i: usize| bytes.get(at + i).is_some_and(u8::is_ascii_hexdigit);
                return (hex(1) && hex(2)).then_some((3, false));
            }
            if c == '\\' {
                let next = rest[at + 1..].chars().next()?;
                return is_local_escape(next).then_some((1 + next.len_utf8(), false));
            }
            if first {
                return is_local_first(c).then_some((c.len_utf8(), false));
            }
            if c == '.' {
                return Some((1, true));
            }
            is_local_char(c).then_some((c.len_utf8(), false))
        };
        let mut end = local_start;
        let mut last_non_dot = local_start;
        if let Some((length, _)) = unit(local_start, true) {
            end += length;
            last_non_dot = end;
            while let Some((length, dot)) = unit(end, false) {
                end += length;
                if !dot {
                    last_non_dot = end;
                }
            }
        }
        let end = last_non_dot;
        let after = &rest[end..];
        let terminated = after.is_empty() || after.starts_with([' ', '\t']) || {
            let after = after.strip_prefix('.').unwrap_or(after);
            after.is_empty()
                || after.starts_with(|c: char| is_space(c) || ",;!^#()[]{}\"'<>".contains(c))
        };
        if !terminated {
            return refuse("expected a prefixed name");
        }
        let prefix = rest[..prefix_end].to_owned();
        let local =
            unescape(&rest[local_start..end]).ok_or_else(|| Refusal("invalid escape".into()))?;
        self.position += end;
        // `[ \t]+` after the name is part of the token; skipping it later is the same.
        Ok(Token::Prefixed { prefix, local })
    }

    fn iri(&mut self) -> Result<Token> {
        let rest = self.rest();
        debug_assert!(rest.starts_with('<'));
        if rest.starts_with("<<") {
            return refuse("RDF 1.2 reified triples and triple terms are not read natively");
        }
        let Some(close) = rest[1..].find(|c: char| matches!(c, ' ' | '<' | '>' | '{' | '}')) else {
            return refuse("unterminated IRI");
        };
        let close = close + 1;
        if !rest[close..].starts_with('>') {
            return refuse("invalid IRI");
        }
        let raw = &rest[1..close];
        let value = if raw.contains('\\') {
            // `_iri` admits a backslash only before u or U.
            let mut iter = raw.char_indices();
            while let Some((_, c)) = iter.next() {
                if c == '\\' && !matches!(iter.next(), Some((_, 'u' | 'U'))) {
                    return refuse("invalid IRI escape");
                }
            }
            unescape(raw).ok_or_else(|| Refusal("invalid IRI escape".into()))?
        } else {
            raw.to_owned()
        };
        if value.chars().any(|c| c <= ' ' || "<>\\\"{}|^`".contains(c)) {
            return refuse("invalid IRI");
        }
        self.position += close + 1;
        Ok(Token::Iri(value))
    }

    fn blank(&mut self) -> Result<Token> {
        let rest = self.rest();
        if !rest.starts_with("_:") {
            return refuse("unexpected _");
        }
        let label = &rest[2..];
        let mut chars = label.chars();
        let Some(first) = chars
            .next()
            .filter(|&c| c.is_ascii_digit() || c == '_' || is_base_char(c))
        else {
            return refuse("invalid blank node label");
        };
        let mut end = first.len_utf8();
        loop {
            let mut iter = label[end..].chars();
            match iter.next() {
                Some('.') => match iter.next() {
                    Some(c) if is_name_char(c) => end += 1 + c.len_utf8(),
                    _ => break,
                },
                Some(c) if is_name_char(c) => end += c.len_utf8(),
                _ => break,
            }
        }
        let after = &label[end..];
        let terminated = after.is_empty() || after.starts_with([' ', '\t']) || {
            let after = after.strip_prefix('.').unwrap_or(after);
            after.is_empty()
                || after.starts_with(|c: char| is_space(c) || ",;:#()[]{}\"'<>".contains(c))
        };
        if !terminated {
            return refuse("invalid blank node label");
        }
        let value = label[..end].to_owned();
        self.position += 2 + end;
        Ok(Token::Blank(value))
    }

    /// `_simpleQuotedString` and `_parseLiteral`.
    fn string(&mut self, quote: char) -> Result<Token> {
        let rest = self.rest();
        let triple: &str = if quote == '"' { "\"\"\"" } else { "'''" };
        let opening = if rest.starts_with(triple) {
            triple
        } else {
            &rest[..1]
        };
        if opening.len() == 3 && self.line_mode {
            return refuse("long strings are not N-Triples");
        }
        // The simple form needs a character after the closing quote; without one, n3 falls back to the long search,
        // which needs at least three characters of input.
        if opening.len() == 1 {
            let body_end = rest[1..]
                .find(|c: char| c == quote || c == '\\' || c == '\r' || c == '\n')
                .map(|i| i + 1);
            if let Some(end) = body_end {
                if rest[end..].starts_with(quote)
                    && rest[end + 1..].chars().next().is_some_and(|c| c != quote)
                {
                    let value = rest[1..end].to_owned();
                    self.position += end + 1;
                    return Ok(Token::String(value));
                }
            }
        }
        if rest.len() < 3 {
            return refuse("unterminated string");
        }
        let mut search = opening.len();
        while let Some(found) = rest[search..].find(opening) {
            let closing = search + found;
            let backslashes = rest[..closing]
                .bytes()
                .rev()
                .take_while(|&b| b == b'\\')
                .count();
            if backslashes % 2 == 0 {
                let raw = &rest[opening.len()..closing];
                if opening.len() == 1 && raw.contains(['\r', '\n']) {
                    return refuse("a short string cannot hold a line break");
                }
                let value = unescape(raw).ok_or_else(|| Refusal("invalid string escape".into()))?;
                self.position += closing + opening.len();
                return Ok(Token::String(value));
            }
            search = closing + 1;
        }
        refuse("unterminated string")
    }

    fn at(&mut self) -> Result<Token> {
        let rest = &self.rest()[1..];
        if self.previous == Marker::Literal {
            let bytes = rest.as_bytes();
            let mut end = 0;
            while end < bytes.len() && bytes[end].is_ascii_alphabetic() {
                end += 1;
            }
            if end > 0 {
                loop {
                    if bytes.get(end) == Some(&b'-')
                        && bytes.get(end + 1).is_some_and(u8::is_ascii_alphanumeric)
                    {
                        end += 1;
                        while end < bytes.len() && bytes[end].is_ascii_alphanumeric() {
                            end += 1;
                        }
                    } else {
                        break;
                    }
                }
                // The lookahead needs one more character that is not a letter or digit.
                if end < bytes.len() && &rest[..end] != "version" {
                    let tag = &rest[..end];
                    if tag.split('-').any(|subtag| subtag.len() > 8) {
                        return refuse("a language subtag longer than 8 characters");
                    }
                    self.position += 1 + end;
                    return Ok(Token::Langcode(tag.to_owned()));
                }
            }
        }
        if self.line_mode {
            return refuse("unexpected @");
        }
        let bytes = rest.as_bytes();
        let mut end = 0;
        while end < bytes.len() && bytes[end].is_ascii_alphabetic() {
            end += 1;
        }
        if end == 0
            || !rest[end..].starts_with(|c: char| is_space(c) || c == '#' || c == '<' || c == ':')
        {
            return refuse("unexpected @");
        }
        let keyword = &rest[..end];
        self.position += 1 + end;
        match keyword {
            "prefix" => Ok(Token::AtPrefix),
            "base" => Ok(Token::AtBase),
            "version" => refuse("@version is not read natively"),
            _ => refuse(format!("unexpected @{keyword}")),
        }
    }

    /// `_number`: `^[\-+]?(?:(\d+\.\d*|\.?\d+)[eE][\-+]?|\d*(\.)?)\d+` and a terminator.
    fn number(&mut self) -> Result<Token> {
        if self.line_mode {
            return refuse("numbers are not N-Triples");
        }
        let rest = self.rest();
        let bytes = rest.as_bytes();
        let digits = |from: usize| {
            bytes[from..]
                .iter()
                .take_while(|b| b.is_ascii_digit())
                .count()
        };
        let terminated = |at: usize| {
            let after = &rest[at..];
            let after = after.strip_prefix('.').unwrap_or(after);
            after.is_empty()
                || after.starts_with(|c: char| is_space(c) || ",;:#()[]{}\"'<>".contains(c))
        };
        let start = usize::from(matches!(bytes.first(), Some(b'+' | b'-')));
        // Exponent forms first, as the alternation orders them.
        let mantissas: [Option<usize>; 2] = [
            {
                let whole = digits(start);
                (whole > 0 && bytes.get(start + whole) == Some(&b'.'))
                    .then(|| start + whole + 1 + digits(start + whole + 1))
            },
            {
                let dot = usize::from(bytes.get(start) == Some(&b'.'));
                let count = digits(start + dot);
                (count > 0).then_some(start + dot + count)
            },
        ];
        for mantissa in mantissas.into_iter().flatten() {
            if matches!(bytes.get(mantissa), Some(b'e' | b'E')) {
                let mut at = mantissa + 1;
                if matches!(bytes.get(at), Some(b'+' | b'-')) {
                    at += 1;
                }
                let count = digits(at);
                if count > 0 && terminated(at + count) {
                    self.position += at + count;
                    return Ok(Token::Typed {
                        lexical: rest[..at + count].to_owned(),
                        datatype: "double",
                    });
                }
            }
        }
        // `\d*(\.)?\d+`: a decimal when a dot and digits follow the integer part, else an integer.
        let whole = digits(start);
        if bytes.get(start + whole) == Some(&b'.') {
            let fraction = digits(start + whole + 1);
            if fraction > 0 && terminated(start + whole + 1 + fraction) {
                let end = start + whole + 1 + fraction;
                self.position += end;
                return Ok(Token::Typed {
                    lexical: rest[..end].to_owned(),
                    datatype: "decimal",
                });
            }
        }
        if whole > 0 && terminated(start + whole) {
            self.position += start + whole;
            return Ok(Token::Typed {
                lexical: rest[..start + whole].to_owned(),
                datatype: "integer",
            });
        }
        refuse("invalid number")
    }
}

/// n3's `_unescape`: `\uXXXX`, `\UXXXXXXXX` and its fixed escapes; None where n3 reports an invalid escape.
fn unescape(text: &str) -> Option<String> {
    if !text.contains('\\') {
        return Some(text.to_owned());
    }
    let mut output = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            output.push(c);
            continue;
        }
        let escaped = chars.next()?;
        let hex = |chars: &mut std::str::Chars<'_>, count: usize| -> Option<Option<u32>> {
            let lookahead: String = chars.clone().take(count).collect();
            if lookahead.len() == count && lookahead.bytes().all(|b| b.is_ascii_hexdigit()) {
                for _ in 0..count {
                    chars.next();
                }
                Some(u32::from_str_radix(&lookahead, 16).ok())
            } else {
                None
            }
        };
        match escaped {
            'u' | 'U' => {
                let count = if escaped == 'u' { 4 } else { 8 };
                match hex(&mut chars, count) {
                    // Surrogates are invalid in n3; past U+10FFFF n3 builds a different character, so refuse.
                    Some(Some(code)) => output.push(char::from_u32(code)?),
                    Some(None) => return None,
                    // Not followed by enough hex digits: n3 reads `\u` as an unknown escape.
                    None => return None,
                }
            }
            '\\' | '\'' | '"' | '_' | '~' | '.' | '-' | '!' | '$' | '&' | '(' | ')' | '*' | '+'
            | ',' | ';' | '=' | '/' | '?' | '#' | '@' | '%' => output.push(escaped),
            'n' => output.push('\n'),
            'r' => output.push('\r'),
            't' => output.push('\t'),
            'f' => output.push('\u{c}'),
            'b' => output.push('\u{8}'),
            _ => return None,
        }
    }
    Some(output)
}

// ---------------------------------------------------------------------------------------------------------------
// Base IRI resolution: n3's `_setBase`, `_resolveIRI`, `_resolveRelativeIRI` and `_removeDotSegments`.

struct Base {
    base: String,
    path: String,
    root: String,
    scheme: String,
}

fn scheme_length(iri: &str) -> Option<usize> {
    let bytes = iri.as_bytes();
    if !bytes.first()?.is_ascii_alphabetic() {
        return None;
    }
    let mut index = 1;
    while index < bytes.len()
        && (bytes[index].is_ascii_alphanumeric() || b"+.-".contains(&bytes[index]))
    {
        index += 1;
    }
    (bytes.get(index) == Some(&b':')).then_some(index + 1)
}

impl Base {
    fn new(iri: &str) -> Result<Self> {
        let base = iri.split('#').next().unwrap_or_default().to_owned();
        if base.is_empty() {
            return refuse("an empty base IRI is not read natively");
        }
        let path = if !base.contains('/') {
            base.clone()
        } else {
            let query = base.find('?').unwrap_or(base.len());
            let cut = base[..query].rfind('/').map_or(0, |slash| slash + 1);
            base[..cut].to_owned()
        };
        let Some(scheme_end) = scheme_length(&base) else {
            return refuse("a base IRI without a scheme is not read natively");
        };
        let mut root_end = scheme_end;
        if base[scheme_end..].starts_with("//") {
            root_end = scheme_end
                + 2
                + base[scheme_end + 2..]
                    .find('/')
                    .unwrap_or(base.len() - scheme_end - 2);
        }
        Ok(Base {
            path,
            root: base[..root_end].to_owned(),
            scheme: base[..scheme_end].to_owned(),
            base,
        })
    }

    fn resolve(&self, iri: &str) -> Option<String> {
        if scheme_length(iri).is_some() {
            return Some(iri.to_owned());
        }
        if iri.is_empty() {
            return Some(self.base.clone());
        }
        match iri.as_bytes()[0] {
            b'#' => Some(format!("{}{iri}", self.base)),
            b'?' => Some(format!(
                "{}{iri}",
                &self.base[..self.base.find('?').unwrap_or(self.base.len())]
            )),
            b'/' => {
                let prefix = if iri.as_bytes().get(1) == Some(&b'/') {
                    &self.scheme
                } else {
                    &self.root
                };
                Some(format!("{prefix}{}", remove_dot_segments(iri)))
            }
            _ => {
                let first_segment = iri.split('/').next().unwrap_or_default();
                if first_segment.contains(':') {
                    return None;
                }
                Some(remove_dot_segments(&format!("{}{iri}", self.path)))
            }
        }
    }
}

fn has_dot_segment(iri: &str) -> bool {
    // `/(^|\/)\.\.?($|[/#?])/`
    let bytes = iri.as_bytes();
    for index in 0..bytes.len() {
        if bytes[index] != b'.' || (index > 0 && bytes[index - 1] != b'/') {
            continue;
        }
        let mut end = index + 1;
        if bytes.get(end) == Some(&b'.') {
            end += 1;
        }
        if matches!(bytes.get(end), None | Some(b'/' | b'#' | b'?')) {
            return true;
        }
        // `..x`: the single-dot reading may still match.
        if matches!(bytes.get(index + 1), None | Some(b'/' | b'#' | b'?')) {
            return true;
        }
    }
    false
}

/// A literal port of n3's `_removeDotSegments` (ASCII positions only, so byte indexing is exact).
fn remove_dot_segments(iri: &str) -> String {
    if !has_dot_segment(iri) {
        return iri.to_owned();
    }
    let bytes = iri.as_bytes();
    let length = bytes.len() as isize;
    let at = |i: isize| -> Option<u8> {
        if i >= 0 && i < length {
            Some(bytes[i as usize])
        } else {
            None
        }
    };
    // `String.prototype.substring`: negative bounds are 0, and the bounds swap when reversed.
    let sub = |from: isize, to: isize| -> &str {
        let from = from.clamp(0, length) as usize;
        let to = to.clamp(0, length) as usize;
        let (from, to) = if from > to { (to, from) } else { (from, to) };
        &iri[from..to]
    };
    let mut result = String::new();
    let mut i: isize = -1;
    let mut path_start: isize = -1;
    let mut segment_start: isize = 0;
    let mut next: Option<u8> = Some(b'/');
    while i < length {
        match next {
            Some(b':') => {
                if path_start < 0 {
                    i += 1;
                    if at(i) == Some(b'/') {
                        i += 1;
                        if at(i) == Some(b'/') {
                            loop {
                                path_start = i + 1;
                                if path_start < length && at(path_start) != Some(b'/') {
                                    i = path_start;
                                } else {
                                    break;
                                }
                            }
                        }
                    }
                }
            }
            Some(b'?' | b'#') => {
                i = length;
            }
            Some(b'/') => {
                if at(i + 1) == Some(b'.') {
                    i += 1;
                    next = at(i + 1);
                    match next {
                        Some(b'/') => {
                            result.push_str(sub(segment_start, i - 1));
                            segment_start = i + 1;
                        }
                        None | Some(b'?' | b'#') => {
                            return format!(
                                "{result}{}{}",
                                sub(segment_start, i),
                                sub(i + 1, length)
                            );
                        }
                        Some(b'.') => {
                            i += 1;
                            next = at(i + 1);
                            if matches!(next, None | Some(b'/' | b'?' | b'#')) {
                                result.push_str(sub(segment_start, i - 2));
                                // `result.lastIndexOf('/')` in UTF-16 units equals the byte search for an ASCII '/'
                                // only through `>= pathStart`, which compares positions in the input; both are
                                // byte positions here.
                                let last = result.rfind('/').map_or(-1, |p| p as isize);
                                segment_start = last;
                                if segment_start >= path_start {
                                    // `substr(0, -1)` is empty.
                                    result.truncate(segment_start.max(0) as usize);
                                }
                                if next != Some(b'/') {
                                    return format!("{result}/{}", sub(i + 1, length));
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
    format!("{result}{}", sub(segment_start, length))
}

// ---------------------------------------------------------------------------------------------------------------
// Parser

struct Parser {
    tokens: Vec<Token>,
    index: usize,
    line_mode: bool,
    base: Base,
    prefixes: Vec<(String, String)>,
    blank_prefix: String,
    anonymous: u64,
    triples: Vec<Triple>,
    /// The blank node property lists and collections open around the current token.
    depth: usize,
}

/// How deeply blank node property lists and collections may nest. The parser recurses once per level (n3 keeps an
/// explicit stack, and parses any depth); deeper input is refused, so the Node.js CLI reads it, before the recursion
/// could exhaust the thread's stack. Ontologies nest a few levels.
pub const MAX_NESTING: usize = 128;

impl Parser {
    fn peek(&self) -> &Token {
        &self.tokens[self.index]
    }

    fn next(&mut self) -> Token {
        let token = self.tokens[self.index].clone();
        if self.index + 1 < self.tokens.len() {
            self.index += 1;
        }
        token
    }

    /// The data factory's `blankNode()` without a name.
    fn fresh(&mut self) -> Term {
        self.anonymous += 1;
        Term::Blank(format!(
            "{}/anonymous/{}",
            self.blank_prefix, self.anonymous
        ))
    }

    fn emit(&mut self, subject: Term, predicate: Term, object: Term) {
        self.triples.push(Triple {
            subject,
            predicate,
            object,
        });
    }

    fn document(&mut self) -> Result<()> {
        loop {
            match self.next() {
                Token::Eof => return Ok(()),
                Token::AtPrefix => {
                    self.prefix()?;
                    self.expect_dot()?;
                }
                Token::SparqlPrefix => self.prefix()?,
                Token::AtBase => {
                    self.base_declaration()?;
                    self.expect_dot()?;
                }
                Token::SparqlBase => self.base_declaration()?,
                token => {
                    self.statement(token)?;
                }
            }
        }
    }

    fn expect_dot(&mut self) -> Result<()> {
        match self.next() {
            Token::Dot => Ok(()),
            _ => refuse("expected a dot"),
        }
    }

    fn prefix(&mut self) -> Result<()> {
        let Token::Prefix(name) = self.next() else {
            return refuse("expected a prefix name");
        };
        let Token::Iri(iri) = self.next() else {
            return refuse("expected an IRI");
        };
        let Some(value) = self.base.resolve(&iri) else {
            return refuse("invalid IRI");
        };
        if let Some(entry) = self.prefixes.iter_mut().find(|(prefix, _)| *prefix == name) {
            entry.1 = value;
        } else {
            self.prefixes.push((name, value));
        }
        Ok(())
    }

    fn base_declaration(&mut self) -> Result<()> {
        let Token::Iri(iri) = self.next() else {
            return refuse("expected an IRI");
        };
        match self.resolve(&iri) {
            Some(value) if !value.is_empty() => {
                self.base = Base::new(&value)?;
                Ok(())
            }
            _ => refuse("expected a valid base IRI"),
        }
    }

    fn resolve(&self, iri: &str) -> Option<String> {
        if self.line_mode {
            return scheme_length(iri).map(|_| iri.to_owned());
        }
        self.base.resolve(iri)
    }

    /// `_readEntity` for IRIs, prefixed names and labeled blank nodes.
    fn entity(&self, token: &Token) -> Result<Term> {
        match token {
            Token::Iri(iri) | Token::TypeIri(iri) => match self.resolve(iri) {
                Some(value) => Ok(Term::Iri(value)),
                None => refuse("invalid IRI"),
            },
            Token::Prefixed { prefix, local } | Token::Type { prefix, local } => {
                match self.prefixes.iter().find(|(name, _)| name == prefix) {
                    Some((_, iri)) => Ok(Term::Iri(format!("{iri}{local}"))),
                    None => refuse(format!("undefined prefix {prefix}:")),
                }
            }
            Token::Blank(label) => Ok(Term::Blank(format!("{}{label}", self.blank_prefix))),
            _ => refuse("expected an entity"),
        }
    }

    /// One statement at the top: a subject, then predicates and objects, then a dot.
    fn statement(&mut self, first: Token) -> Result<()> {
        match first {
            Token::OpenBracket => {
                let subject = self.fresh();
                if *self.peek() == Token::CloseBracket {
                    self.next();
                    self.predicate_object_list(&subject, false)?;
                } else {
                    self.predicate_object_list(&subject, false)?;
                    if self.next() != Token::CloseBracket {
                        return refuse("expected ]");
                    }
                    // `_readPredicateAfterBlank`: a dot may end the statement here.
                    if *self.peek() == Token::Dot {
                        self.next();
                        return Ok(());
                    }
                    self.predicate_object_list(&subject, false)?;
                }
            }
            Token::OpenParen => {
                let subject = self.collection()?;
                self.predicate_object_list(&subject, false)?;
            }
            token @ (Token::Iri(_) | Token::Prefixed { .. } | Token::Blank(_)) => {
                let subject = self.entity(&token)?;
                self.predicate_object_list(&subject, false)?;
            }
            _ => return refuse("expected a subject"),
        }
        self.expect_dot()
    }

    /// predicate objectList (`;` (predicate objectList)?)*, inside brackets when `nested`.
    /// Enters one more level of nesting, or refuses past [`MAX_NESTING`].
    fn enter(&mut self) -> Result<()> {
        self.depth += 1;
        if self.depth > MAX_NESTING {
            return refuse(format!(
                "blank node property lists and collections nest more than {MAX_NESTING} deep"
            ));
        }
        Ok(())
    }

    fn predicate_object_list(&mut self, subject: &Term, nested: bool) -> Result<()> {
        if nested {
            self.enter()?;
        }
        let result = self.predicate_object_list_inner(subject, nested);
        if nested {
            self.depth -= 1;
        }
        result
    }

    fn predicate_object_list_inner(&mut self, subject: &Term, nested: bool) -> Result<()> {
        loop {
            let predicate = match self.next() {
                Token::A => Term::Iri(format!("{RDF}type")),
                token @ (Token::Iri(_) | Token::Prefixed { .. }) => self.entity(&token)?,
                _ => return refuse("expected a predicate"),
            };
            loop {
                let object = self.object()?;
                self.emit(subject.clone(), predicate.clone(), object);
                if *self.peek() == Token::Comma {
                    self.next();
                    continue;
                }
                break;
            }
            if *self.peek() != Token::Semicolon {
                return Ok(());
            }
            while *self.peek() == Token::Semicolon {
                self.next();
            }
            let ends = if nested {
                Token::CloseBracket
            } else {
                Token::Dot
            };
            if *self.peek() == ends {
                return Ok(());
            }
        }
    }

    fn object(&mut self) -> Result<Term> {
        match self.next() {
            Token::OpenBracket => {
                let node = self.fresh();
                if *self.peek() == Token::CloseBracket {
                    self.next();
                    return Ok(node);
                }
                self.predicate_object_list(&node, true)?;
                if self.next() != Token::CloseBracket {
                    return refuse("expected ]");
                }
                Ok(node)
            }
            Token::OpenParen => self.collection(),
            Token::String(value) => self.literal_tail(value),
            Token::Typed { lexical, datatype } => Ok(Term::Literal(Literal::typed(
                lexical,
                format!("{XSD}{datatype}"),
            ))),
            token @ (Token::Iri(_) | Token::Prefixed { .. } | Token::Blank(_)) => {
                self.entity(&token)
            }
            _ => refuse("expected an object"),
        }
    }

    /// A string's optional language tag (and direction) or datatype.
    fn literal_tail(&mut self, value: String) -> Result<Term> {
        match self.peek().clone() {
            token @ (Token::TypeIri(_) | Token::Type { .. }) => {
                self.next();
                let Term::Iri(datatype) = self.entity(&token)? else {
                    unreachable!()
                };
                if datatype == format!("{RDF}langString")
                    || datatype == format!("{RDF}dirLangString")
                {
                    return refuse("a language-tagged string with an explicit datatype");
                }
                Ok(Term::Literal(Literal::typed(value, datatype)))
            }
            Token::Langcode(language) => {
                self.next();
                let direction = if let Token::Dircode(direction) = self.peek().clone() {
                    self.next();
                    Some(direction)
                } else {
                    None
                };
                Ok(Term::Literal(Literal::tagged(
                    value,
                    language.to_ascii_lowercase(),
                    direction,
                )))
            }
            _ => Ok(Term::Literal(Literal::typed(value, format!("{XSD}string")))),
        }
    }

    /// `( … )`: rdf:nil when empty, else the head of fresh list nodes, each allocated as n3 allocates them.
    fn collection(&mut self) -> Result<Term> {
        self.enter()?;
        let result = self.collection_inner();
        self.depth -= 1;
        result
    }

    fn collection_inner(&mut self) -> Result<Term> {
        let first = format!("{RDF}first");
        let rest = format!("{RDF}rest");
        let nil = Term::Iri(format!("{RDF}nil"));
        let mut head: Option<Term> = None;
        let mut previous: Option<Term> = None;
        loop {
            let token = self.next();
            if token == Token::CloseParen {
                return Ok(match (head, previous) {
                    (Some(head), Some(previous)) => {
                        self.emit(previous, Term::Iri(rest), nil);
                        head
                    }
                    _ => nil,
                });
            }
            // The list node first, then (for `[`) the item's own node: n3's `_readListItem` order.
            let cell = match &token {
                Token::Iri(_) | Token::Prefixed { .. } | Token::Blank(_) => {
                    let item = self.entity(&token)?;
                    let cell = self.fresh();
                    self.emit(cell.clone(), Term::Iri(first.clone()), item);
                    cell
                }
                Token::OpenBracket => {
                    let cell = self.fresh();
                    let item = self.fresh();
                    if *self.peek() == Token::CloseBracket {
                        self.next();
                    } else {
                        self.predicate_object_list(&item, true)?;
                        if self.next() != Token::CloseBracket {
                            return refuse("expected ]");
                        }
                    }
                    self.emit(cell.clone(), Term::Iri(first.clone()), item);
                    cell
                }
                Token::OpenParen => {
                    let cell = self.fresh();
                    let item = self.collection()?;
                    self.emit(cell.clone(), Term::Iri(first.clone()), item);
                    cell
                }
                Token::String(_) | Token::Typed { .. } => {
                    let cell = self.fresh();
                    let item = match token {
                        Token::String(value) => self.literal_tail(value)?,
                        Token::Typed { lexical, datatype } => {
                            Term::Literal(Literal::typed(lexical, format!("{XSD}{datatype}")))
                        }
                        _ => unreachable!(),
                    };
                    self.emit(cell.clone(), Term::Iri(first.clone()), item);
                    cell
                }
                _ => return refuse("unexpected token in a collection"),
            };
            match &previous {
                Some(previous) => {
                    self.emit(previous.clone(), Term::Iri(rest.clone()), cell.clone())
                }
                None => head = Some(cell.clone()),
            }
            previous = Some(cell);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deep_nesting_is_refused_not_overflowed() {
        // On a 4 MiB stack (a debug build recurses in larger frames than a release one): unbounded recursion would
        // overflow it long before a million levels.
        let worker = std::thread::Builder::new()
            .stack_size(4 * 1024 * 1024)
            .spawn(|| {
                let depth = 1_000_000;
                let lists = format!(
                    "<a:s> <a:p> {} .",
                    format!("{}{}", "( ".repeat(depth), ") ".repeat(depth))
                );
                let blanks = format!(
                    "<a:s> <a:p> {}<a:o>{} .",
                    "[ <a:p> ".repeat(depth),
                    " ]".repeat(depth)
                );
                let mixed = format!(
                    "<a:s> <a:p> {}<a:o>{} .",
                    "( [ <a:p> ".repeat(depth / 2),
                    " ] )".repeat(depth / 2)
                );
                let subject = format!(
                    "{}{} <a:p> <a:o> .",
                    "[ <a:p> ".repeat(depth),
                    "<a:o> ]".repeat(depth)
                );
                for text in [lists, blanks, mixed, subject] {
                    assert!(parse(&text, Syntax::Turtle, "http://e/", "p_").is_err());
                }
                let allowed = MAX_NESTING;
                let lists = format!(
                    "<a:s> <a:p> {}{} .",
                    "( ".repeat(allowed),
                    ") ".repeat(allowed)
                );
                assert!(parse(&lists, Syntax::Turtle, "http://e/", "p_").is_ok());
                let blanks = format!(
                    "<a:s> <a:p> {}<a:o>{} .",
                    "[ <a:p> ".repeat(allowed),
                    " ]".repeat(allowed)
                );
                assert!(parse(&blanks, Syntax::Turtle, "http://e/", "p_").is_ok());
                let deeper = format!(
                    "<a:s> <a:p> {}{} .",
                    "( ".repeat(allowed + 1),
                    ") ".repeat(allowed + 1)
                );
                assert!(parse(&deeper, Syntax::Turtle, "http://e/", "p_").is_err());
            })
            .unwrap();
        worker.join().unwrap();
    }

    #[test]
    fn dot_segments_follow_n3() {
        assert_eq!(remove_dot_segments("http://a/b/c/./../../g"), "http://a/g");
        assert_eq!(remove_dot_segments("http://a/b/c/."), "http://a/b/c/");
        assert_eq!(remove_dot_segments("http://a/b/c/.."), "http://a/b/");
        assert_eq!(remove_dot_segments("http://a/b/../../../g"), "http://a/g");
        assert_eq!(
            remove_dot_segments("http://a/b/c?x/../y"),
            "http://a/b/c?x/../y"
        );
    }

    #[test]
    fn numbers_follow_n3() {
        let parse_one = |text: &str| {
            let triples = parse(
                &format!("<a:s> <a:p> {text} ."),
                Syntax::Turtle,
                "http://e/",
                "p_",
            )
            .unwrap();
            match &triples[0].object {
                Term::Literal(literal) => (literal.value.clone(), literal.datatype.clone()),
                _ => panic!(),
            }
        };
        assert_eq!(parse_one("+01").1, format!("{XSD}integer"));
        assert_eq!(parse_one("1.0").1, format!("{XSD}decimal"));
        assert_eq!(parse_one(".5").1, format!("{XSD}decimal"));
        assert_eq!(parse_one("1.e5").1, format!("{XSD}double"));
        assert_eq!(parse_one("-1E-5").0, "-1E-5");
        assert_eq!(parse_one("1").0, "1");
    }
}
