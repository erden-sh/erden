//! A Turtle reader for the latency-bench slice.
//!
//! Blank nodes are labeled `n3-<n>` from a caller-owned counter, which is how n3 2.1.1 labels them
//! in one process (the prefix passed to its parser is not the label). Ontology files in this slice
//! have no blank nodes. Shape files are parsed twice, as `erden check` does (a preflight, then the
//! load that the report's `sourceShape` labels come from).

use std::collections::BTreeMap;

const XSD_STRING: &str = "http://www.w3.org/2001/XMLSchema#string";
const XSD_INTEGER: &str = "http://www.w3.org/2001/XMLSchema#integer";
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

pub fn parse(text: &str, blanks: &mut u32) -> Result<Vec<Triple>, ParseError> {
    let mut parser = Parser {
        bytes: text.as_bytes(),
        index: 0,
        prefixes: BTreeMap::new(),
        blanks,
        triples: Vec::new(),
    };
    parser.parse_document()?;
    Ok(parser.triples)
}

struct Parser<'a> {
    bytes: &'a [u8],
    index: usize,
    prefixes: BTreeMap<String, String>,
    blanks: &'a mut u32,
    triples: Vec<Triple>,
}

impl Parser<'_> {
    fn parse_document(&mut self) -> Result<(), ParseError> {
        loop {
            self.skip()?;
            if self.index >= self.bytes.len() {
                return Ok(());
            }
            if self.starts_with(b"@prefix") {
                self.parse_prefix()?;
                continue;
            }
            if self.starts_with(b"@base") {
                return self.fail("this gate does not read @base");
            }
            self.parse_statement()?;
        }
    }

    fn parse_prefix(&mut self) -> Result<(), ParseError> {
        self.bump(b"@prefix".len());
        self.skip()?;
        let name = self.read_prefix_name()?;
        self.skip()?;
        if self.peek() != Some(b':') {
            return self.fail("a prefix declaration needs a colon");
        }
        self.bump(1);
        self.skip()?;
        let iri = self.read_iri()?;
        self.skip()?;
        self.expect(b'.')?;
        self.prefixes.insert(name, iri);
        Ok(())
    }

    fn parse_statement(&mut self) -> Result<(), ParseError> {
        let subject = self.parse_subject()?;
        self.predicate_list(subject)?;
        self.skip()?;
        self.expect(b'.')?;
        Ok(())
    }

    fn predicate_list(&mut self, subject: Object) -> Result<(), ParseError> {
        loop {
            self.skip()?;
            if self.peek() == Some(b']') || self.peek() == Some(b'.') {
                return Ok(());
            }
            let predicate = self.parse_predicate()?;
            loop {
                self.skip()?;
                let object = self.parse_object()?;
                self.triples.push(Triple {
                    subject: subject.clone(),
                    predicate: predicate.clone(),
                    object,
                });
                self.skip()?;
                if self.peek() == Some(b',') {
                    self.bump(1);
                    continue;
                }
                break;
            }
            self.skip()?;
            if self.peek() == Some(b';') {
                self.bump(1);
                self.skip()?;
                if self.peek() == Some(b'.') || self.peek() == Some(b']') {
                    return Ok(());
                }
                continue;
            }
            return Ok(());
        }
    }

    fn parse_subject(&mut self) -> Result<Object, ParseError> {
        self.skip()?;
        if self.peek() == Some(b'[') {
            return self.parse_blank();
        }
        if self.peek() == Some(b'<') {
            return Ok(Object::Iri(self.read_iri()?));
        }
        Ok(Object::Iri(self.read_prefixed()?))
    }

    fn parse_predicate(&mut self) -> Result<String, ParseError> {
        self.skip()?;
        if self.peek() == Some(b'a') {
            let next = self.bytes.get(self.index + 1).copied();
            if next.is_none_or(|byte| {
                byte.is_ascii_whitespace() || matches!(byte, b';' | b',' | b'.' | b']')
            }) {
                self.bump(1);
                return Ok(RDF_TYPE.to_owned());
            }
        }
        if self.peek() == Some(b'<') {
            return self.read_iri();
        }
        self.read_prefixed()
    }

    fn parse_object(&mut self) -> Result<Object, ParseError> {
        self.skip()?;
        match self.peek() {
            Some(b'[') => self.parse_blank(),
            Some(b'<') => Ok(Object::Iri(self.read_iri()?)),
            Some(b'"') => self.parse_string(),
            Some(b'+') | Some(b'-') | Some(b'0'..=b'9') => self.parse_number(),
            _ => Ok(Object::Iri(self.read_prefixed()?)),
        }
    }

    fn parse_blank(&mut self) -> Result<Object, ParseError> {
        self.expect(b'[')?;
        let label = format!("n3-{}", self.blanks);
        *self.blanks += 1;
        let blank = Object::Blank(label);
        self.skip()?;
        if self.peek() != Some(b']') {
            self.predicate_list(blank.clone())?;
        }
        self.skip()?;
        self.expect(b']')?;
        Ok(blank)
    }

    fn parse_string(&mut self) -> Result<Object, ParseError> {
        self.expect(b'"')?;
        let mut lexical = String::new();
        loop {
            let byte = self.next_byte()?;
            match byte {
                b'"' => break,
                b'\\' => {
                    let escaped = self.next_byte()?;
                    lexical.push(match escaped {
                        b'"' => '"',
                        b'\\' => '\\',
                        b'n' => '\n',
                        b'r' => '\r',
                        b't' => '\t',
                        _ => return self.fail("unsupported string escape"),
                    });
                }
                byte => lexical.push(byte as char),
            }
        }
        self.skip_spaces();
        if self.peek() == Some(b'^') {
            self.bump(1);
            self.expect(b'^')?;
            let datatype = if self.peek() == Some(b'<') {
                self.read_iri()?
            } else {
                self.read_prefixed()?
            };
            return Ok(Object::Literal {
                lexical,
                datatype,
                language: None,
            });
        }
        if self.peek() == Some(b'@') {
            self.bump(1);
            let language = self.read_while(|byte| byte.is_ascii_alphanumeric() || byte == b'-');
            if language.is_empty() {
                return self.fail("a language tag is empty");
            }
            return Ok(Object::Literal {
                lexical,
                datatype: "http://www.w3.org/1999/02/22-rdf-syntax-ns#langString".to_owned(),
                language: Some(language),
            });
        }
        Ok(Object::Literal {
            lexical,
            datatype: XSD_STRING.to_owned(),
            language: None,
        })
    }

    fn parse_number(&mut self) -> Result<Object, ParseError> {
        let lexical = self.read_while(|byte| byte.is_ascii_digit() || matches!(byte, b'+' | b'-'));
        if lexical.is_empty() || !lexical.bytes().any(|byte| byte.is_ascii_digit()) {
            return self.fail("not an integer literal");
        }
        if self.peek() == Some(b'.') || self.peek() == Some(b'e') || self.peek() == Some(b'E') {
            return self.fail("this gate reads integer literals only");
        }
        Ok(Object::Literal {
            lexical,
            datatype: XSD_INTEGER.to_owned(),
            language: None,
        })
    }

    fn read_iri(&mut self) -> Result<String, ParseError> {
        self.expect(b'<')?;
        let mut iri = String::new();
        loop {
            let byte = self.next_byte()?;
            match byte {
                b'>' => break,
                b' ' | b'<' | b'\n' | b'\r' | b'\t' => {
                    return self.fail("an IRI contains whitespace");
                }
                byte => iri.push(byte as char),
            }
        }
        if iri.is_empty() {
            return self.fail("an IRI is empty");
        }
        Ok(iri)
    }

    fn read_prefixed(&mut self) -> Result<String, ParseError> {
        let name = self.read_prefix_name()?;
        if self.peek() != Some(b':') {
            return self.fail("a prefixed name needs a colon");
        }
        self.bump(1);
        let local = self.read_while(|byte| {
            byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'.' | b'/')
        });
        let Some(iri) = self.prefixes.get(&name) else {
            return self.fail(&format!("unknown prefix {name}"));
        };
        Ok(format!("{iri}{local}"))
    }

    fn read_prefix_name(&mut self) -> Result<String, ParseError> {
        let name = self.read_while(|byte| byte.is_ascii_alphanumeric() || byte == b'_');
        if name.is_empty() {
            return self.fail("expected a name");
        }
        Ok(name)
    }

    fn read_while(&mut self, class: impl Fn(u8) -> bool) -> String {
        let start = self.index;
        while self.peek().is_some_and(&class) {
            self.index += 1;
        }
        String::from_utf8_lossy(&self.bytes[start..self.index]).into_owned()
    }

    fn skip(&mut self) -> Result<(), ParseError> {
        loop {
            self.skip_spaces();
            if self.peek() == Some(b'#') {
                while self.peek().is_some_and(|byte| byte != b'\n') {
                    self.index += 1;
                }
                continue;
            }
            return Ok(());
        }
    }

    fn skip_spaces(&mut self) {
        while self.peek().is_some_and(|byte| byte.is_ascii_whitespace()) {
            self.index += 1;
        }
    }

    fn expect(&mut self, byte: u8) -> Result<(), ParseError> {
        if self.peek() != Some(byte) {
            return self.fail(&format!("expected '{}'", byte as char));
        }
        self.bump(1);
        Ok(())
    }

    fn next_byte(&mut self) -> Result<u8, ParseError> {
        let Some(byte) = self.peek() else {
            return self.fail("unexpected end of file");
        };
        self.bump(1);
        Ok(byte)
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.index).copied()
    }

    fn starts_with(&self, prefix: &[u8]) -> bool {
        self.bytes[self.index..].starts_with(prefix)
    }

    fn bump(&mut self, count: usize) {
        self.index += count;
    }

    fn fail<T>(&self, message: &str) -> Result<T, ParseError> {
        Err(ParseError {
            message: format!("{message} at byte {}", self.index),
        })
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

fn escape_lexical(out: &mut String, lexical: &str) {
    for character in lexical.chars() {
        match character {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            ch => out.push(ch),
        }
    }
}

/// RDFC-1.0 canonical N-Quads for a blank-free graph: sorted N-Quads, one trailing LF per line.
pub fn graph_hash(triples: &[Triple]) -> Result<String, ParseError> {
    use sha2::{Digest, Sha256};
    // Every line goes into one buffer; the ranges are sorted by their text, then hashed in order,
    // each followed by its newline. Same bytes as sorting and joining owned lines.
    let mut text = String::new();
    let mut ranges = Vec::with_capacity(triples.len());
    let mut labels = Vec::new();
    for triple in triples {
        if matches!(triple.subject, Object::Blank(_)) || matches!(triple.object, Object::Blank(_)) {
            return Err(ParseError {
                message: "this gate hashes ontology graphs that have no blank nodes".to_owned(),
            });
        }
        let start = text.len();
        write_triple(&mut text, triple, "b", &mut labels);
        ranges.push(start..text.len() - 1);
    }
    ranges.sort_unstable_by(|left, right| text[left.clone()].cmp(&text[right.clone()]));
    let mut hasher = Sha256::new();
    for range in ranges {
        hasher.update(text[range].as_bytes());
        hasher.update(b"\n");
    }
    Ok(format!("sha256:{:x}", hasher.finalize()))
}

#[cfg(test)]
mod tests {
    use super::{graph_hash, parse};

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
}
