//! A small RDF/XML reader for ontology files the gate is willing to check.
//!
//! Erden's full reader is Oxigraph (MIT OR Apache-2.0). This slice does not link it. It reads the
//! subset the latency fixtures generate: a single `rdf:RDF` document, typed node elements,
//! `rdf:Description`, `rdf:resource`, property attributes, and plain literals. XML comments and
//! attribute order are not part of the graph. A document type declaration or a general entity is
//! refused, which is the same fail-closed idea as Erden's RDF/XML pre-scan.

use crate::turtle::{Object, ParseError, RDF_TYPE, Triple};

const RDF: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#";

pub fn parse(text: &str, blanks: &mut u32) -> Result<Vec<Triple>, ParseError> {
    if has_doctype_or_entity(text) {
        return Err(ParseError {
            message: "this gate refuses RDF/XML document type declarations and entities".to_owned(),
        });
    }
    let mut parser = Parser {
        bytes: text.as_bytes(),
        index: 0,
        blanks,
        triples: Vec::new(),
        ns: Vec::new(),
    };
    parser.ns.push(std::collections::BTreeMap::new());
    parser.skip_misc()?;
    parser.parse_root()?;
    parser.skip_misc()?;
    if parser.index < parser.bytes.len() {
        return Err(ParseError {
            message: "RDF/XML has trailing markup".to_owned(),
        });
    }
    Ok(parser.triples)
}

fn has_doctype_or_entity(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    lower.contains("<!doctype") || lower.contains("<!entity")
}

struct Parser<'a> {
    bytes: &'a [u8],
    index: usize,
    blanks: &'a mut u32,
    triples: Vec<Triple>,
    ns: Vec<std::collections::BTreeMap<String, String>>,
}

struct Start {
    iri: String,
    empty: bool,
    attrs: std::collections::BTreeMap<String, String>,
}

impl Parser<'_> {
    fn parse_root(&mut self) -> Result<(), ParseError> {
        let start = self.read_start()?;
        if start.iri != format!("{RDF}RDF") {
            return self.fail("RDF/XML root must be rdf:RDF");
        }
        if start.empty {
            return Ok(());
        }
        loop {
            self.skip_misc()?;
            if self.starts_with(b"</") {
                self.read_end(&start.iri)?;
                return Ok(());
            }
            if self.index >= self.bytes.len() {
                return self.fail("unclosed rdf:RDF");
            }
            self.parse_node()?;
        }
    }

    fn parse_node(&mut self) -> Result<(), ParseError> {
        let start = self.read_start()?;
        let subject = if let Some(about) = start.attrs.get(&format!("{RDF}about")) {
            Object::Iri(about.clone())
        } else {
            *self.blanks += 1;
            Object::Blank(format!("n3-{}", self.blanks))
        };
        if start.iri != format!("{RDF}Description") {
            self.triples.push(Triple {
                subject: subject.clone(),
                predicate: RDF_TYPE.to_owned(),
                object: Object::Iri(start.iri.clone()),
            });
        }
        for (predicate, lexical) in &start.attrs {
            if is_syntax_attr(predicate) {
                continue;
            }
            self.triples.push(Triple {
                subject: subject.clone(),
                predicate: predicate.clone(),
                object: Object::Literal {
                    lexical: lexical.clone(),
                    datatype: "http://www.w3.org/2001/XMLSchema#string".to_owned(),
                    language: None,
                },
            });
        }
        if start.empty {
            return Ok(());
        }
        loop {
            self.skip_misc()?;
            if self.starts_with(b"</") {
                self.read_end(&start.iri)?;
                return Ok(());
            }
            self.parse_property(&subject)?;
        }
    }

    fn parse_property(&mut self, subject: &Object) -> Result<(), ParseError> {
        let start = self.read_start()?;
        if start.attrs.contains_key(&format!("{RDF}parseType")) {
            return self.fail("this gate does not read rdf:parseType");
        }
        if let Some(resource) = start.attrs.get(&format!("{RDF}resource")) {
            self.triples.push(Triple {
                subject: subject.clone(),
                predicate: start.iri.clone(),
                object: Object::Iri(resource.clone()),
            });
            if !start.empty {
                self.skip_misc()?;
                self.read_end(&start.iri)?;
            }
            return Ok(());
        }
        if start.empty {
            return self.fail("an RDF/XML property has no object");
        }
        let lexical = self.read_text()?;
        self.skip_misc()?;
        if !self.starts_with(b"</") {
            return self.fail("this gate does not read nested RDF/XML resource elements");
        }
        self.read_end(&start.iri)?;
        let datatype = start
            .attrs
            .get(&format!("{RDF}datatype"))
            .cloned()
            .unwrap_or_else(|| "http://www.w3.org/2001/XMLSchema#string".to_owned());
        self.triples.push(Triple {
            subject: subject.clone(),
            predicate: start.iri,
            object: Object::Literal {
                lexical,
                datatype,
                language: None,
            },
        });
        Ok(())
    }

    fn read_start(&mut self) -> Result<Start, ParseError> {
        self.expect(b"<")?;
        if self.starts_with(b"/") || self.starts_with(b"!") || self.starts_with(b"?") {
            return self.fail("expected an RDF/XML start tag");
        }
        let qname = self.read_name()?;
        let mut raw = Vec::new();
        loop {
            self.skip_space();
            if self.starts_with(b"/>") {
                self.index += 2;
                return self.finish_start(qname, raw, true);
            }
            if self.starts_with(b">") {
                self.index += 1;
                return self.finish_start(qname, raw, false);
            }
            let key = self.read_name()?;
            self.skip_space();
            self.expect(b"=")?;
            self.skip_space();
            let value = self.read_quoted()?;
            raw.push((key, value));
        }
    }

    fn finish_start(
        &mut self,
        qname: String,
        raw: Vec<(String, String)>,
        empty: bool,
    ) -> Result<Start, ParseError> {
        let mut local = self.ns.last().cloned().unwrap_or_default();
        for (key, value) in &raw {
            if key == "xmlns" {
                local.insert(String::new(), value.clone());
            } else if let Some(prefix) = key.strip_prefix("xmlns:") {
                local.insert(prefix.to_owned(), value.clone());
            }
        }
        self.ns.push(local);
        let iri = self.expand(&qname)?;
        let mut attrs = std::collections::BTreeMap::new();
        for (key, value) in raw {
            if key == "xmlns" || key.starts_with("xmlns:") {
                continue;
            }
            attrs.insert(self.expand(&key)?, value);
        }
        if empty {
            self.ns.pop();
        }
        Ok(Start { iri, empty, attrs })
    }

    fn read_end(&mut self, iri: &str) -> Result<(), ParseError> {
        self.expect(b"</")?;
        let qname = self.read_name()?;
        self.skip_space();
        self.expect(b">")?;
        let got = self.expand(&qname)?;
        self.ns.pop();
        if got != iri {
            return self.fail("RDF/XML end tag does not match");
        }
        Ok(())
    }

    fn expand(&self, qname: &str) -> Result<String, ParseError> {
        let map = self.ns.last().ok_or_else(|| ParseError {
            message: "RDF/XML namespace stack is empty".to_owned(),
        })?;
        if let Some((prefix, local)) = qname.split_once(':') {
            let ns = map.get(prefix).ok_or_else(|| ParseError {
                message: format!("RDF/XML prefix {prefix} is not declared"),
            })?;
            return Ok(format!("{ns}{local}"));
        }
        let ns = map.get("").ok_or_else(|| ParseError {
            message: format!("RDF/XML name {qname} has no namespace"),
        })?;
        Ok(format!("{ns}{qname}"))
    }

    fn read_name(&mut self) -> Result<String, ParseError> {
        let start = self.index;
        while self.index < self.bytes.len() {
            let byte = self.bytes[self.index];
            if byte.is_ascii_alphanumeric() || matches!(byte, b':' | b'_' | b'-' | b'.') {
                self.index += 1;
            } else {
                break;
            }
        }
        if self.index == start {
            return self.fail("expected an XML name");
        }
        self.text_from(start)
    }

    fn read_quoted(&mut self) -> Result<String, ParseError> {
        let quote = *self.bytes.get(self.index).ok_or_else(|| ParseError {
            message: "truncated RDF/XML attribute".to_owned(),
        })?;
        if quote != b'"' && quote != b'\'' {
            return self.fail("RDF/XML attribute values must be quoted");
        }
        self.index += 1;
        let start = self.index;
        while self.index < self.bytes.len() && self.bytes[self.index] != quote {
            self.index += 1;
        }
        let raw = self.text_from(start)?;
        self.expect(&[quote])?;
        decode_entities(&raw)
    }

    fn read_text(&mut self) -> Result<String, ParseError> {
        let mut out = String::new();
        loop {
            if self.index >= self.bytes.len() {
                return self.fail("unclosed RDF/XML element");
            }
            if self.starts_with(b"<!--") {
                self.skip_comment()?;
                continue;
            }
            if self.bytes[self.index] == b'<' {
                return Ok(out);
            }
            let start = self.index;
            while self.index < self.bytes.len()
                && self.bytes[self.index] != b'<'
                && self.bytes[self.index] != b'&'
            {
                self.index += 1;
            }
            out.push_str(&self.text_from(start)?);
            if self.index < self.bytes.len() && self.bytes[self.index] == b'&' {
                out.push_str(&self.read_entity()?);
            }
        }
    }

    fn read_entity(&mut self) -> Result<String, ParseError> {
        self.expect(b"&")?;
        let start = self.index;
        while self.index < self.bytes.len() && self.bytes[self.index] != b';' {
            self.index += 1;
        }
        let name = self.text_from(start)?;
        self.expect(b";")?;
        decode_one(&name)
    }

    fn skip_misc(&mut self) -> Result<(), ParseError> {
        loop {
            self.skip_space();
            if self.starts_with(b"<!--") {
                self.skip_comment()?;
                continue;
            }
            if self.starts_with(b"<?") {
                if let Some(end) = find_at(self.bytes, self.index, b"?>") {
                    self.index = end + 2;
                    continue;
                }
                return self.fail("unclosed XML declaration");
            }
            return Ok(());
        }
    }

    fn skip_comment(&mut self) -> Result<(), ParseError> {
        if let Some(end) = find_at(self.bytes, self.index, b"-->") {
            self.index = end + 3;
            return Ok(());
        }
        self.fail("unclosed XML comment")
    }

    fn skip_space(&mut self) {
        while self.index < self.bytes.len() && self.bytes[self.index].is_ascii_whitespace() {
            self.index += 1;
        }
    }

    fn starts_with(&self, needle: &[u8]) -> bool {
        self.bytes[self.index..].starts_with(needle)
    }

    fn expect(&mut self, needle: &[u8]) -> Result<(), ParseError> {
        if self.starts_with(needle) {
            self.index += needle.len();
            return Ok(());
        }
        self.fail("RDF/XML markup is not the subset this gate reads")
    }

    fn text_from(&self, start: usize) -> Result<String, ParseError> {
        std::str::from_utf8(&self.bytes[start..self.index])
            .map(str::to_owned)
            .map_err(|_| ParseError {
                message: "RDF/XML is not UTF-8".to_owned(),
            })
    }

    fn fail<T>(&self, message: &str) -> Result<T, ParseError> {
        Err(ParseError {
            message: message.to_owned(),
        })
    }
}

fn is_syntax_attr(iri: &str) -> bool {
    iri.starts_with(RDF)
        || iri == "http://www.w3.org/XML/1998/namespacelang"
        || iri.starts_with("http://www.w3.org/XML/1998/namespace")
}

fn decode_entities(text: &str) -> Result<String, ParseError> {
    if !text.contains('&') {
        return Ok(text.to_owned());
    }
    let mut out = String::new();
    let mut rest = text;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        let after = &rest[at + 1..];
        let Some(end) = after.find(';') else {
            return Err(ParseError {
                message: "truncated RDF/XML entity".to_owned(),
            });
        };
        out.push_str(&decode_one(&after[..end])?);
        rest = &after[end + 1..];
    }
    out.push_str(rest);
    Ok(out)
}

fn decode_one(name: &str) -> Result<String, ParseError> {
    let ch = match name {
        "amp" => '&',
        "lt" => '<',
        "gt" => '>',
        "quot" => '"',
        "apos" => '\'',
        _ => {
            return Err(ParseError {
                message: "this gate refuses general RDF/XML entities".to_owned(),
            });
        }
    };
    Ok(ch.to_string())
}

fn find_at(bytes: &[u8], from: usize, needle: &[u8]) -> Option<usize> {
    bytes[from..]
        .windows(needle.len())
        .position(|window| window == needle)
        .map(|at| from + at)
}

#[cfg(test)]
mod tests {
    use super::parse;
    use crate::turtle::{self, Object};

    const TURTLE: &str = "\
@prefix g: <https://example.invalid/g#> .
@prefix owl: <http://www.w3.org/2002/07/owl#> .
@prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .
g:A a owl:Class ; rdfs:subClassOf g:B .
g:B a owl:Class .
g:n a g:A ; g:label \"item\" .
";

    fn xml(swapped: bool, comment: bool) -> String {
        let attrs = if swapped {
            "g:label=\"item\" rdf:about=\"https://example.invalid/g#n\""
        } else {
            "rdf:about=\"https://example.invalid/g#n\" g:label=\"item\""
        };
        let note = if comment {
            "  <!-- vendor comment -->\n"
        } else {
            ""
        };
        format!(
            "<?xml version=\"1.0\"?>\n\
<rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\" xmlns:owl=\"http://www.w3.org/2002/07/owl#\" xmlns:rdfs=\"http://www.w3.org/2000/01/rdf-schema#\" xmlns:g=\"https://example.invalid/g#\">\n\
{note}\
  <owl:Class rdf:about=\"https://example.invalid/g#A\">\n\
    <rdfs:subClassOf rdf:resource=\"https://example.invalid/g#B\"/>\n\
  </owl:Class>\n\
  <owl:Class rdf:about=\"https://example.invalid/g#B\"/>\n\
  <g:A {attrs}/>\n\
</rdf:RDF>\n"
        )
    }

    fn key(triples: &[crate::turtle::Triple]) -> Vec<String> {
        let mut lines = triples
            .iter()
            .map(|triple| {
                format!(
                    "{} {} {}",
                    show(&triple.subject),
                    triple.predicate,
                    show(&triple.object)
                )
            })
            .collect::<Vec<_>>();
        lines.sort();
        lines
    }

    fn show(object: &Object) -> String {
        match object {
            Object::Iri(iri) => iri.clone(),
            Object::Blank(label) => label.clone(),
            Object::Literal { lexical, .. } => lexical.clone(),
        }
    }

    #[test]
    fn comments_and_attribute_order_do_not_change_the_graph() {
        let mut blanks = 0;
        let turtle = turtle::parse(TURTLE, &mut blanks).expect("turtle");
        blanks = 0;
        let from_xml = parse(&xml(false, false), &mut blanks).expect("xml");
        blanks = 0;
        let swapped = parse(&xml(true, true), &mut blanks).expect("swapped");
        assert_eq!(key(&turtle), key(&from_xml));
        assert_eq!(key(&from_xml), key(&swapped));
    }

    #[test]
    fn doctype_is_refused() {
        let mut blanks = 0;
        let text = "<!DOCTYPE rdf:RDF [<!ENTITY x \"y\">]><rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\"/>";
        assert!(parse(text, &mut blanks).is_err());
    }
}
