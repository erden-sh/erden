//! The lexer of packages/contracts/src/release-query/lexer.ts. It runs over UTF-16 code units, as JavaScript strings
//! do: positions, slices and lengths are in units, and an index past the end reads as `NaN` (here [`NONE`]), which
//! compares false with every code.

use std::collections::VecDeque;

use super::model::{Result, limits as L, reject};

/// `charCodeAt` past the end: `NaN` in JavaScript. Every comparison the lexer makes with it is false.
const NONE: i32 = -1;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Token {
    Iri(String),
    Pname {
        prefix: String,
        local: String,
    },
    Variable(String),
    Str(String),
    Language(String),
    Number {
        datatype: &'static str,
        lexical: String,
    },
    Word {
        value: String,
        upper: String,
    },
    Punct(&'static str),
    End,
}

impl Token {
    pub fn is_punct(&self, value: &str) -> bool {
        matches!(self, Token::Punct(punct) if *punct == value)
    }
    pub fn is_word(&self, upper: &str) -> bool {
        matches!(self, Token::Word { upper: found, .. } if found == upper)
    }
}

const TWO_CHARACTER: [&str; 6] = ["^^", "!=", "<=", ">=", "&&", "||"];
const ONE_CHARACTER: [&str; 18] = [
    "{", "}", "(", ")", ".", ";", ",", "*", "/", "|", "^", "?", "!", "=", "<", ">", "+", "-",
];

fn is_ascii_letter(code: i32) -> bool {
    (65..=90).contains(&code) || (97..=122).contains(&code)
}
fn is_digit(code: i32) -> bool {
    (48..=57).contains(&code)
}
fn is_name_character(code: i32) -> bool {
    is_ascii_letter(code) || is_digit(code) || code == 95
}
fn is_local_character(code: i32) -> bool {
    is_name_character(code) || code == 45 || code == 46
}
fn is_iri_character(code: i32) -> bool {
    // IRIREF excludes <>"{}|^`\ and every code point up to and including U+0020.
    code > 0x20 && ![60, 62, 34, 123, 125, 124, 94, 96, 92].contains(&code)
}

/// UTF-16 units to a Rust string. Every slice the lexer takes ends at an ASCII code or the text's end, so it never
/// splits a surrogate pair of the well-formed input.
fn string(units: &[u16]) -> String {
    String::from_utf16(units).expect("slices of well-formed text are well-formed")
}

fn ascii(units: &[u16]) -> String {
    units.iter().map(|&unit| char::from(unit as u8)).collect()
}

/// JavaScript `String.prototype.isWellFormed`: no lone surrogate.
pub fn is_well_formed(text: &[u16]) -> bool {
    char::decode_utf16(text.iter().copied()).all(|decoded| decoded.is_ok())
}

/// `Buffer.byteLength` of well-formed UTF-16: its UTF-8 length.
fn utf8_length(text: &[u16]) -> usize {
    char::decode_utf16(text.iter().copied())
        .map(|decoded| decoded.map_or(3, char::len_utf8))
        .sum()
}

/// `/^[A-Za-z][A-Za-z0-9+.-]*:/u`.
fn is_absolute_iri(value: &[u16]) -> bool {
    let Some((&first, rest)) = value.split_first() else {
        return false;
    };
    if !is_ascii_letter(i32::from(first)) {
        return false;
    }
    for &unit in rest {
        let code = i32::from(unit);
        if code == 58 {
            return true;
        }
        if !(is_ascii_letter(code) || is_digit(code) || code == 43 || code == 46 || code == 45) {
            return false;
        }
    }
    false
}

/// `/^[A-Za-z]{1,8}(?:-[A-Za-z0-9]{1,8})*$/u`.
fn is_language_tag(value: &[u16]) -> bool {
    value
        .split(|&unit| unit == 45)
        .enumerate()
        .all(|(index, segment)| {
            (1..=8).contains(&segment.len())
                && segment.iter().all(|&unit| {
                    let code = i32::from(unit);
                    is_ascii_letter(code) || (index > 0 && is_digit(code))
                })
        })
}

/// `decodeReleaseQueryBytes`: strict UTF-8 decoding of a transport body before parsing. A BOM or a malformed byte
/// sequence is rejected (`TextDecoder('utf-8', { fatal: true, ignoreBOM: true })` and `std::str::from_utf8` both
/// follow the WHATWG decoder: no overlong forms, no encoded surrogates, nothing past U+10FFFF).
pub fn decode_bytes(bytes: &[u8]) -> Result<&str> {
    if bytes.len() > L::MAX_QUERY_BYTES {
        return reject("query-too-large");
    }
    if bytes.starts_with(&[0xef, 0xbb, 0xbf]) {
        return reject("encoding-invalid");
    }
    match std::str::from_utf8(bytes) {
        Ok(text) => Ok(text),
        Err(_) => reject("encoding-invalid"),
    }
}

/// Whole-text checks that run before any token: size, encoding, controls, and codepoint escapes anywhere.
pub fn check_text(text: &[u16]) -> Result<()> {
    if !is_well_formed(text) {
        return reject("encoding-invalid");
    }
    if utf8_length(text) > L::MAX_QUERY_BYTES {
        return reject("query-too-large");
    }
    if text.first() == Some(&0xfeff) {
        return reject("encoding-invalid");
    }
    for (index, &code) in text.iter().enumerate() {
        if code < 0x20 && code != 9 && code != 10 && code != 13 {
            return reject("encoding-invalid");
        }
        // SPARQL 1.1 section 19.2 decodes \u and \U before parsing, including inside strings and comments.
        if code == 92 && matches!(text.get(index + 1), Some(117 | 85)) {
            return reject("escape-forbidden");
        }
    }
    Ok(())
}

/// Linear, lazily evaluated tokenizer: a token is lexed (and may reject) only when the parser first peeks past it.
pub struct Lexer<'a> {
    text: &'a [u16],
    position: usize,
    count: usize,
    buffer: VecDeque<Token>,
}

impl<'a> Lexer<'a> {
    pub fn new(text: &'a [u16]) -> Result<Self> {
        check_text(text)?;
        Ok(Lexer {
            text,
            position: 0,
            count: 0,
            buffer: VecDeque::new(),
        })
    }

    fn at(&self, index: usize) -> i32 {
        self.text.get(index).map_or(NONE, |&unit| i32::from(unit))
    }

    fn skip_trivia(&mut self) {
        while self.position < self.text.len() {
            let code = self.at(self.position);
            if code == 32 || code == 9 || code == 10 || code == 13 {
                self.position += 1;
            } else if code == 35 {
                while self.position < self.text.len()
                    && self.at(self.position) != 10
                    && self.at(self.position) != 13
                {
                    self.position += 1;
                }
            } else {
                return;
            }
        }
    }

    fn iri_or_operator(&mut self) -> Result<Token> {
        let position = self.position;
        if self.at(position + 1) == 60 {
            return reject("triple-term-forbidden");
        }
        let mut end = position + 1;
        while end < self.text.len() && is_iri_character(self.at(end)) {
            end += 1;
        }
        if self.at(end) == 62 {
            let value = &self.text[position + 1..end];
            self.position = end + 1;
            if utf8_length(value) > L::MAX_IRI_BYTES {
                return reject("term-limit");
            }
            if !is_absolute_iri(&value[..value.len().min(256)]) {
                return reject("relative-iri-forbidden");
            }
            return Ok(Token::Iri(string(value)));
        }
        if self.at(position + 1) == 61 {
            self.position += 2;
            return Ok(Token::Punct("<="));
        }
        self.position += 1;
        Ok(Token::Punct("<"))
    }

    fn string_literal(&mut self) -> Result<Token> {
        let quote = self.at(self.position);
        let long = self.at(self.position + 1) == quote && self.at(self.position + 2) == quote;
        self.position += if long { 3 } else { 1 };
        let mut value: Vec<u16> = Vec::new();
        let mut chunk = self.position;
        loop {
            if self.position >= self.text.len() {
                return reject("syntax");
            }
            let code = self.at(self.position);
            if code == quote {
                if !long {
                    value.extend_from_slice(&self.text[chunk..self.position]);
                    self.position += 1;
                    break;
                }
                if self.at(self.position + 1) == quote && self.at(self.position + 2) == quote {
                    // A long string may end with up to two extra quote characters before the closing triple.
                    let mut extra = 0;
                    while extra < 2 && self.at(self.position + 3 + extra) == quote {
                        extra += 1;
                    }
                    value.extend_from_slice(&self.text[chunk..self.position + extra]);
                    self.position += 3 + extra;
                    break;
                }
                self.position += 1;
            } else if code == 92 {
                value.extend_from_slice(&self.text[chunk..self.position]);
                let escaped = self.at(self.position + 1);
                let decoded: Option<u16> = match escaped {
                    116 => Some(9),
                    110 => Some(10),
                    114 => Some(13),
                    34 => Some(34),
                    39 => Some(39),
                    92 => Some(92),
                    _ => None,
                };
                let Some(decoded) = decoded else {
                    return reject(if escaped == 98 || escaped == 102 {
                        "escape-forbidden"
                    } else {
                        "syntax"
                    });
                };
                value.push(decoded);
                self.position += 2;
                chunk = self.position;
            } else if !long && (code == 10 || code == 13) {
                return reject("syntax");
            } else {
                self.position += 1;
            }
        }
        if utf8_length(&value) > L::MAX_LITERAL_BYTES {
            return reject("term-limit");
        }
        Ok(Token::Str(string(&value)))
    }

    fn number(&mut self) -> Result<Token> {
        let start = self.position;
        let mut datatype = "integer";
        while is_digit(self.at(self.position)) {
            self.position += 1;
        }
        if self.at(self.position) == 46 && is_digit(self.at(self.position + 1)) {
            datatype = "decimal";
            self.position += 1;
            while is_digit(self.at(self.position)) {
                self.position += 1;
            }
        }
        let exponent = self.at(self.position);
        if exponent == 101 || exponent == 69 {
            let mut cursor = self.position + 1;
            if self.at(cursor) == 43 || self.at(cursor) == 45 {
                cursor += 1;
            }
            if !is_digit(self.at(cursor)) {
                return reject("syntax");
            }
            while is_digit(self.at(cursor)) {
                cursor += 1;
            }
            datatype = "double";
            self.position = cursor;
        }
        let lexical = &self.text[start..self.position];
        if lexical.len() > L::MAX_LITERAL_BYTES {
            return reject("term-limit");
        }
        if is_name_character(self.at(self.position)) {
            return reject("syntax");
        }
        Ok(Token::Number {
            datatype,
            lexical: ascii(lexical),
        })
    }

    fn variable(&mut self) -> Result<Option<Token>> {
        let first = self.at(self.position + 1);
        if !is_name_character(first) {
            return Ok(None);
        }
        if is_digit(first) {
            return reject("syntax");
        }
        let mut end = self.position + 1;
        while is_name_character(self.at(end)) {
            end += 1;
        }
        if end - self.position - 1 > L::MAX_VARIABLE_LENGTH {
            return reject("term-limit");
        }
        let name = ascii(&self.text[self.position + 1..end]);
        self.position = end;
        Ok(Some(Token::Variable(name)))
    }

    fn local(&mut self, start: usize) -> Result<String> {
        let mut end = start;
        if is_name_character(self.at(end)) {
            end += 1;
            while is_local_character(self.at(end)) {
                end += 1;
            }
            while self.at(end - 1) == 46 {
                end -= 1;
            }
        }
        let after = self.at(end);
        if after == 92 {
            return reject("escape-forbidden");
        }
        if after == 37 || after == 58 || after > 127 {
            return reject("syntax");
        }
        self.position = end;
        let value = &self.text[start..end];
        if value.len() > L::MAX_IRI_BYTES {
            return reject("term-limit");
        }
        Ok(ascii(value))
    }

    fn word_or_name(&mut self) -> Result<Token> {
        let mut end = self.position;
        while is_local_character(self.at(end)) {
            end += 1;
        }
        let run = &self.text[self.position..end];
        if self.at(end) == 58
            && run
                .first()
                .is_some_and(|&unit| is_ascii_letter(i32::from(unit)))
            && run.last() != Some(&46)
            && run.len() <= 128
        {
            let prefix = ascii(run);
            let local = self.local(end + 1)?;
            return Ok(Token::Pname { prefix, local });
        }
        end = self.position;
        while is_name_character(self.at(end)) {
            end += 1;
        }
        let value = &self.text[self.position..end];
        if self.at(end) == 58 {
            return reject("syntax");
        }
        if value.len() > 64 {
            return reject("syntax");
        }
        let value = ascii(value);
        self.position = end;
        let upper = value.to_ascii_uppercase();
        Ok(Token::Word { value, upper })
    }

    fn lex_one(&mut self) -> Result<Token> {
        self.skip_trivia();
        if self.position >= self.text.len() {
            return Ok(Token::End);
        }
        let position = self.position;
        let code = self.at(position);
        if code == 60 {
            return self.iri_or_operator();
        }
        if code == 34 || code == 39 {
            return self.string_literal();
        }
        if code == 63 || code == 36 {
            if let Some(found) = self.variable()? {
                return Ok(found);
            }
            if code == 36 {
                return reject("syntax");
            }
        }
        if is_digit(code) || (code == 46 && is_digit(self.at(position + 1))) {
            return self.number();
        }
        if code == 64 {
            let mut end = position + 1;
            while is_local_character(self.at(end)) && self.at(end) != 46 {
                end += 1;
            }
            let value = &self.text[position + 1..end];
            if !is_language_tag(&value[..value.len().min(64)]) {
                return reject(if value.len() > L::MAX_LANGUAGE_BYTES {
                    "term-limit"
                } else {
                    "syntax"
                });
            }
            if value.len() > L::MAX_LANGUAGE_BYTES {
                return reject("term-limit");
            }
            let value = ascii(value);
            self.position = end;
            return Ok(Token::Language(value));
        }
        if code == 95 && self.at(position + 1) == 58 {
            return reject("blank-node-forbidden");
        }
        if code == 91 {
            return reject("blank-node-forbidden");
        }
        if code == 58 {
            let local = self.local(position + 1)?;
            return Ok(Token::Pname {
                prefix: String::new(),
                local,
            });
        }
        if is_ascii_letter(code) || code == 95 {
            return self.word_or_name();
        }
        if code == 92 {
            return reject("syntax");
        }
        let pair = &self.text[position..(position + 2).min(self.text.len())];
        if let Some(found) = TWO_CHARACTER
            .iter()
            .find(|candidate| candidate.encode_utf16().eq(pair.iter().copied()))
        {
            self.position += 2;
            return Ok(Token::Punct(found));
        }
        let single = &self.text[position..position + 1];
        if let Some(found) = ONE_CHARACTER
            .iter()
            .find(|candidate| candidate.encode_utf16().eq(single.iter().copied()))
        {
            self.position += 1;
            return Ok(Token::Punct(found));
        }
        reject("syntax")
    }

    fn fill(&mut self, offset: usize) -> Result<()> {
        while self.buffer.len() <= offset {
            if let Some(Token::End) = self.buffer.back() {
                self.buffer.push_back(Token::End);
                continue;
            }
            let token = self.lex_one()?;
            if token != Token::End {
                self.count += 1;
                if self.count > L::MAX_TOKENS {
                    return reject("token-limit");
                }
            }
            self.buffer.push_back(token);
        }
        Ok(())
    }

    pub fn peek_at(&mut self, offset: usize) -> Result<Token> {
        self.fill(offset)?;
        Ok(self.buffer.get(offset).cloned().unwrap_or(Token::End))
    }

    pub fn peek(&mut self) -> Result<Token> {
        self.peek_at(0)
    }

    pub fn next(&mut self) -> Result<Token> {
        self.fill(0)?;
        Ok(self.buffer.pop_front().unwrap_or(Token::End))
    }
}
