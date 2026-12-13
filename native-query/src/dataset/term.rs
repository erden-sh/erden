// Ported code. The N-Triples term rendering and string escaping below follow the Writer of N3.js 2.1.1
// (the `n3` package, https://github.com/rdfjs/N3.js, src/N3Writer.js), Copyright (c) 2012-present
// Ruben Verborgh, under the MIT License. The license text is in native-cli/qualification/ported/n3@2.1.1/
// (PORTED.json) and in the native front's third-party notices.
//! RDF terms as n3 2.1.1 holds them for Erden's assembly, with the two renderings the assembly needs: n3's
//! N-Triples `Writer` and Erden's `quadKey` (packages/ontology/src/assembly.ts), whose order sorts provenance.

use std::cmp::Ordering;

const RDF_LANG_STRING: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#langString";
const RDF_DIR_LANG_STRING: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#dirLangString";
const XSD_STRING: &str = "http://www.w3.org/2001/XMLSchema#string";

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Literal {
    pub value: String,
    /// Lower-cased, as n3's `literal()` stores it; empty when untagged.
    pub language: String,
    /// `ltr`, `rtl`, or empty.
    pub direction: String,
    pub datatype: String,
}

impl Literal {
    /// `literal(value, namedNode(datatype))`: an `xsd:string` literal is a plain one.
    pub fn typed(value: String, datatype: String) -> Self {
        Literal {
            value,
            language: String::new(),
            direction: String::new(),
            datatype,
        }
    }

    pub fn tagged(value: String, language: String, direction: Option<String>) -> Self {
        let direction = direction.unwrap_or_default();
        let datatype = if direction.is_empty() {
            RDF_LANG_STRING
        } else {
            RDF_DIR_LANG_STRING
        };
        Literal {
            value,
            language,
            direction,
            datatype: datatype.to_owned(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Term {
    Iri(String),
    Blank(String),
    Literal(Literal),
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Triple {
    pub subject: Term,
    pub predicate: Term,
    pub object: Term,
}

/// n3's Writer escaping: `"`, `\`, `\t \n \r \b \f`, the other characters up to U+0019 (not U+001A–U+001F) as
/// `\uXXXX`, and every astral character as `\UXXXXXXXX`, hex in lower case.
fn escape_into(output: &mut String, text: &str) {
    for c in text.chars() {
        match c {
            '\\' => output.push_str("\\\\"),
            '"' => output.push_str("\\\""),
            '\t' => output.push_str("\\t"),
            '\n' => output.push_str("\\n"),
            '\r' => output.push_str("\\r"),
            '\u{8}' => output.push_str("\\b"),
            '\u{c}' => output.push_str("\\f"),
            '\0'..='\u{19}' => output.push_str(&format!("\\u{:04x}", c as u32)),
            '\u{10000}'.. => output.push_str(&format!("\\U{:08x}", c as u32)),
            _ => output.push(c),
        }
    }
}

fn write_term(output: &mut String, term: &Term) {
    match term {
        Term::Iri(iri) => {
            output.push('<');
            escape_into(output, iri);
            output.push('>');
        }
        Term::Blank(label) => {
            output.push_str("_:");
            output.push_str(label);
        }
        Term::Literal(literal) => {
            output.push('"');
            escape_into(output, &literal.value);
            output.push('"');
            if !literal.language.is_empty() {
                output.push('@');
                output.push_str(&literal.language);
                if !literal.direction.is_empty() {
                    output.push_str("--");
                    output.push_str(&literal.direction);
                }
            } else if literal.datatype != XSD_STRING {
                output.push_str("^^<");
                escape_into(output, &literal.datatype);
                output.push('>');
            }
        }
    }
}

/// `new Writer({ format: 'N-Triples' }).quadToString(s, p, o)` without the line end: `s p o .`.
pub fn ntriples_line(output: &mut String, subject: &Term, predicate: &Term, object: &Term) {
    write_term(output, subject);
    output.push(' ');
    write_term(output, predicate);
    output.push(' ');
    write_term(output, object);
    output.push_str(" .");
}

/// `JSON.stringify` of a string.
fn json_string_into(output: &mut String, text: &str) {
    output.push('"');
    for c in text.chars() {
        match c {
            '"' => output.push_str("\\\""),
            '\\' => output.push_str("\\\\"),
            '\u{8}' => output.push_str("\\b"),
            '\u{c}' => output.push_str("\\f"),
            '\n' => output.push_str("\\n"),
            '\r' => output.push_str("\\r"),
            '\t' => output.push_str("\\t"),
            '\0'..='\u{1f}' => output.push_str(&format!("\\u{:04x}", c as u32)),
            _ => output.push(c),
        }
    }
    output.push('"');
}

fn utf16_length(text: &str) -> usize {
    text.chars().map(char::len_utf16).sum()
}

fn term_key_into(output: &mut String, term: &Term) {
    match term {
        Term::Iri(iri) => {
            output.push('N');
            output.push_str(&utf16_length(iri).to_string());
            output.push(':');
            output.push_str(iri);
        }
        Term::Blank(label) => {
            output.push('B');
            output.push_str(&utf16_length(label).to_string());
            output.push(':');
            output.push_str(label);
        }
        Term::Literal(literal) => {
            output.push_str("L[");
            json_string_into(output, &literal.value);
            output.push(',');
            json_string_into(output, &literal.language);
            output.push(',');
            json_string_into(output, &literal.datatype);
            output.push(',');
            json_string_into(output, &literal.direction);
            output.push(']');
        }
    }
}

/// `quadKey(quad)` for a quad in the default graph.
pub fn quad_key(triple: &Triple) -> String {
    let mut key = String::new();
    term_key_into(&mut key, &triple.subject);
    key.push('|');
    term_key_into(&mut key, &triple.predicate);
    key.push('|');
    term_key_into(&mut key, &triple.object);
    key.push_str("|D");
    key
}

/// JavaScript's `<` on strings: UTF-16 code units, so an astral character sorts below U+E000–U+FFFF.
pub fn compare_utf16(left: &str, right: &str) -> Ordering {
    left.encode_utf16().cmp(right.encode_utf16())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utf16_order_differs_from_code_points() {
        assert_eq!(compare_utf16("\u{10000}", "\u{ffff}"), Ordering::Less);
        assert_eq!("\u{10000}".cmp("\u{ffff}"), Ordering::Greater);
    }

    #[test]
    fn writer_escapes_like_n3() {
        let mut line = String::new();
        let literal = Literal::typed("a\"\u{1a}\u{1}\u{1f600}".into(), XSD_STRING.into());
        ntriples_line(
            &mut line,
            &Term::Iri("x:\u{1f600}".into()),
            &Term::Iri("x:p".into()),
            &Term::Literal(literal),
        );
        assert_eq!(
            line,
            "<x:\\U0001f600> <x:p> \"a\\\"\u{1a}\\u0001\\U0001f600\" ."
        );
    }
}
