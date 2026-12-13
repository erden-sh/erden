//! RDF/XML and JSON-LD ontology sources, read as packages/ontology/src/source-formats/parse.ts reads them: the same
//! guards first (rdfxml-guard.ts, jsonld-guard.ts), then Oxigraph's parser as the npm `oxigraph@0.5.9` build's
//! `parse([text], { format, base_iri })` runs it (`RdfParser::from_format(..).with_base_iri(..).for_reader(..)`, the
//! same oxrdfio, oxrdfxml and oxjsonld versions), and `convertTerm` with the `Relabeller`.
//!
//! The query path assembles sources tolerantly: a source the TypeScript assembly cannot read (a guard refusal, a parse
//! error, a named graph, a triple term) is left out and reported. This reader refuses in every such case, so the caller
//! runs the Node.js CLI, which reports it. The guards are ported on UTF-16 code units, as JavaScript indexes strings,
//! so their limits and scans see exactly what the TypeScript guards see.

use std::collections::{HashMap, HashSet};

use oxigraph::io::{RdfFormat, RdfParser};
use oxigraph::model::{GraphName, NamedOrBlankNode, Term as OxTerm};

use super::term::{Literal, Term, Triple};
use super::turtle::Refusal;

pub const RDF_XML: &str = "application/rdf+xml";
pub const JSON_LD: &str = "application/ld+json";

fn refuse<T>(message: impl Into<String>) -> Result<T, Refusal> {
    Err(Refusal(message.into()))
}

/// The stack the guards and the parser run on. Oxigraph's RDF/XML and JSON-LD readers recurse per nesting level, which
/// the guards bound at 128; a caller's thread (2 MiB for a test, less in a debug build's frames) may not hold that.
const PARSER_STACK_BYTES: usize = 64 * 1024 * 1024;

/// `parseOntologySourceText` for an RDF/XML or JSON-LD source: the guard, then the parse, on a thread with a stack
/// sized for the deepest input the guards let through.
pub fn parse(
    text: &str,
    media_type: &str,
    base_iri: &str,
    blank_prefix: &str,
) -> Result<Vec<Triple>, Refusal> {
    std::thread::scope(|scope| {
        std::thread::Builder::new()
            .name("erden-source-parser".into())
            .stack_size(PARSER_STACK_BYTES)
            .spawn_scoped(scope, || {
                guard_and_parse(text, media_type, base_iri, blank_prefix)
            })
            .map_err(|error| Refusal(format!("the source parser thread did not start: {error}")))?
            .join()
            // A WebAssembly trap is a parse error in the TypeScript assembly; a panic here is refused the same way.
            .unwrap_or_else(|_| refuse("the Oxigraph parser panicked"))
    })
}

fn guard_and_parse(
    text: &str,
    media_type: &str,
    base_iri: &str,
    blank_prefix: &str,
) -> Result<Vec<Triple>, Refusal> {
    let units: Vec<u16> = text.encode_utf16().collect();
    match media_type {
        RDF_XML => {
            if let Some(reason) = rdf_xml_guard_refusal(&units) {
                return refuse(format!("the RDF/XML guard refuses the source: {reason}"));
            }
        }
        JSON_LD => {
            if let Some(reason) = json_ld_structure_refusal(&units) {
                return refuse(format!("the JSON-LD guard refuses the source: {reason}"));
            }
            // Text that is not JSON is a parse error for Oxigraph too; the Node.js CLI reports it.
            let Some(document) = json_document(&units) else {
                return refuse("the JSON-LD source is not JSON");
            };
            if has_remote_context(&document) {
                return refuse("the JSON-LD source names a context that would have to be loaded");
            }
            if let Some(reason) = context_chain_refusal(&document) {
                return refuse(reason);
            }
        }
        _ => return refuse(format!("{media_type} is not read by Oxigraph")),
    }
    drop(units);
    parse_with_oxigraph(text, media_type, base_iri, blank_prefix)
}

/// `Relabeller`: blank nodes numbered in order of first appearance after the source's prefix.
struct Relabeller {
    prefix: String,
    labels: HashMap<String, String>,
}

impl Relabeller {
    fn label(&mut self, value: &str) -> String {
        let next = self.labels.len() + 1;
        self.labels
            .entry(value.to_owned())
            .or_insert_with(|| format!("{}{next}", self.prefix))
            .clone()
    }
}

/// `convertTerm`: n3's `DataFactory` lower-cases the language (and direction) of a tagged literal.
fn convert(term: OxTerm, relabel: &mut Relabeller) -> Result<Term, Refusal> {
    Ok(match term {
        OxTerm::NamedNode(node) => Term::Iri(node.into_string()),
        OxTerm::BlankNode(node) => Term::Blank(relabel.label(node.as_str())),
        OxTerm::Literal(literal) => {
            let language = literal.language().unwrap_or_default().to_lowercase();
            if language.is_empty() {
                Literal::typed(
                    literal.value().to_owned(),
                    literal.datatype().as_str().to_owned(),
                )
                .into()
            } else {
                // n3 reads a tag back by its last `--`; a valid tag has none, and Oxigraph validates them.
                if language.contains("--") {
                    return refuse("a language tag holds --");
                }
                let direction = literal
                    .direction()
                    .map(|direction| direction.to_string().to_lowercase());
                Literal::tagged(literal.value().to_owned(), language, direction).into()
            }
        }
        OxTerm::Triple(_) => return refuse("RDF 1.2 triple terms are not read yet"),
    })
}

impl From<Literal> for Term {
    fn from(literal: Literal) -> Self {
        Term::Literal(literal)
    }
}

fn parse_with_oxigraph(
    text: &str,
    media_type: &str,
    base_iri: &str,
    blank_prefix: &str,
) -> Result<Vec<Triple>, Refusal> {
    // As the JavaScript binding's `rdf_format`: a media type names the format.
    let Some(format) = RdfFormat::from_media_type(media_type) else {
        return refuse(format!("{media_type} is not a format Oxigraph reads"));
    };
    let parser = RdfParser::from_format(format)
        .with_base_iri(base_iri)
        .map_err(|error| Refusal(format!("the base IRI is invalid: {error}")))?;
    let mut relabel = Relabeller {
        prefix: blank_prefix.to_owned(),
        labels: HashMap::new(),
    };
    let mut triples = Vec::new();
    // The binding reads an iterable input (`[text]`) through `for_reader`.
    for quad in parser.for_reader(text.as_bytes()) {
        let quad =
            quad.map_err(|error| Refusal(format!("Oxigraph does not parse the source: {error}")))?;
        if quad.graph_name != GraphName::DefaultGraph {
            return refuse("named graphs are not read yet; only the default graph is read");
        }
        let subject = match quad.subject {
            NamedOrBlankNode::NamedNode(node) => OxTerm::NamedNode(node),
            NamedOrBlankNode::BlankNode(node) => OxTerm::BlankNode(node),
        };
        let subject = convert(subject, &mut relabel)?;
        let predicate = Term::Iri(quad.predicate.into_string());
        let object = convert(quad.object, &mut relabel)?;
        triples.push(Triple {
            subject,
            predicate,
            object,
        });
    }
    Ok(triples)
}

// ---------------------------------------------------------------------------------------------------------------
// rdfxml-guard.ts

const MAX_INTERNAL_SUBSET_UNITS: usize = 64 * 1024;
const MAX_EXPANDED_ENTITY_BYTES: usize = 32 * 1024 * 1024;
const MAX_ELEMENT_DEPTH: i64 = 128;

fn units(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

/// `[ \t\r\n]`.
fn is_xml_space(unit: Option<u16>) -> bool {
    matches!(unit, Some(0x20 | 0x09 | 0x0D | 0x0A))
}

/// `/[A-Za-z_:À-￿]/u` on one code unit: a surrogate half is in the range.
fn is_name_start(unit: Option<u16>) -> bool {
    matches!(unit, Some(unit) if unit >= 0xC0 || matches!(unit, 0x41..=0x5A | 0x61..=0x7A | 0x5F | 0x3A))
}

/// `/[A-Za-z0-9_:.\-·À-￿]/u` on one code unit.
fn is_name_char(unit: Option<u16>) -> bool {
    is_name_start(unit) || matches!(unit, Some(0x30..=0x39 | 0x2E | 0x2D | 0xB7))
}

fn starts_with(text: &[u16], at: usize, keyword: &str) -> bool {
    let keyword = units(keyword);
    text.get(at..at + keyword.len()) == Some(&keyword[..])
}

fn index_of(text: &[u16], needle: &str, from: usize) -> Option<usize> {
    let needle = units(needle);
    if from > text.len() || needle.len() > text.len() {
        return None;
    }
    (from..=text.len() - needle.len())
        .find(|&index| text[index..index + needle.len()] == needle[..])
}

fn index_of_unit(text: &[u16], unit: u16, from: usize) -> Option<usize> {
    text.get(from..)?
        .iter()
        .position(|&candidate| candidate == unit)
        .map(|offset| from + offset)
}

/// `[...text.matchAll(/<keyword>/giu)]` positions: ASCII letters match either case (no other character folds to the
/// letters of DOCTYPE or ENTITY).
fn positions_ignoring_case(text: &[u16], keyword: &str) -> Vec<usize> {
    let keyword = units(keyword);
    let mut found = Vec::new();
    let mut index = 0;
    while index + keyword.len() <= text.len() {
        let matches = keyword
            .iter()
            .zip(&text[index..])
            .all(|(&expected, &actual)| {
                actual == expected
                    || (actual < 0x80
                        && (actual as u8).to_ascii_uppercase()
                            == (expected as u8).to_ascii_uppercase())
            });
        if matches {
            found.push(index);
            index += keyword.len();
        } else {
            index += 1;
        }
    }
    found
}

const QUOTE: u16 = b'"' as u16;
const APOSTROPHE: u16 = b'\'' as u16;
const AMPERSAND: u16 = b'&' as u16;
const PERCENT: u16 = b'%' as u16;
const GREATER: u16 = b'>' as u16;
const LESS: u16 = b'<' as u16;

fn encoding_refusal(text: &[u16]) -> Option<String> {
    // /^<\?xml[ \t\r\n][^>]*?\?>/u
    if !starts_with(text, 0, "<?xml") || !is_xml_space(text.get(5).copied()) {
        return None;
    }
    let close = index_of_unit(text, GREATER, 6)?;
    if close < 7 || text[close - 1] != u16::from(b'?') {
        return None;
    }
    let declaration = &text[..=close];
    // /encoding[ \t\r\n]*=[ \t\r\n]*(["'])([^"']*)\1/u
    let mut start = 0;
    while let Some(found) = index_of(declaration, "encoding", start) {
        start = found + 1;
        let mut index = found + "encoding".len();
        while is_xml_space(declaration.get(index).copied()) {
            index += 1;
        }
        if declaration.get(index) != Some(&u16::from(b'=')) {
            continue;
        }
        index += 1;
        while is_xml_space(declaration.get(index).copied()) {
            index += 1;
        }
        let Some(&quote) = declaration
            .get(index)
            .filter(|&&unit| unit == QUOTE || unit == APOSTROPHE)
        else {
            continue;
        };
        let value_start = index + 1;
        let mut end = value_start;
        while end < declaration.len() && declaration[end] != QUOTE && declaration[end] != APOSTROPHE
        {
            end += 1;
        }
        if declaration.get(end) != Some(&quote) {
            continue;
        }
        let name = String::from_utf16_lossy(&declaration[value_start..end]);
        return (name.to_lowercase() != "utf-8")
            .then(|| format!("the XML declaration names encoding {name}"));
    }
    None
}

struct Cursor<'a> {
    text: &'a [u16],
    position: usize,
}

impl Cursor<'_> {
    fn current(&self) -> Option<u16> {
        self.text.get(self.position).copied()
    }

    fn skip_whitespace(&mut self) {
        while is_xml_space(self.current()) {
            self.position += 1;
        }
    }

    fn read_name(&mut self, context: &str) -> Result<Vec<u16>, String> {
        let start = self.position;
        if !is_name_start(self.current()) {
            return Err(format!("{context} lacks a name"));
        }
        self.position += 1;
        while is_name_char(self.current()) {
            self.position += 1;
        }
        Ok(self.text[start..self.position].to_vec())
    }

    fn skip_past(&mut self, terminator: &str, context: &str) -> Result<(), String> {
        match index_of(self.text, terminator, self.position) {
            Some(end) => {
                self.position = end + terminator.len();
                Ok(())
            }
            None => Err(format!("{context} is not terminated")),
        }
    }

    fn starts_with(&self, keyword: &str) -> bool {
        starts_with(self.text, self.position, keyword)
    }

    /// `skipDeclaration`: to the closing `>`, honoring quoted literals, refusing any reference.
    fn skip_declaration(&mut self) -> Result<(), String> {
        let mut quote: Option<u16> = None;
        while let Some(unit) = self.current() {
            self.position += 1;
            if let Some(open) = quote {
                if unit == open {
                    quote = None;
                } else if unit == AMPERSAND || unit == PERCENT {
                    return Err("a markup declaration contains an entity reference".into());
                }
                continue;
            }
            if unit == QUOTE || unit == APOSTROPHE {
                quote = Some(unit);
            } else if unit == PERCENT {
                return Err("a markup declaration references a parameter entity".into());
            } else if unit == GREATER {
                return Ok(());
            }
        }
        Err("a markup declaration is not terminated".into())
    }
}

#[derive(Default)]
struct EntityDeclarations {
    sizes: HashMap<Vec<u16>, usize>,
    positions: HashSet<usize>,
}

fn read_entity(cursor: &mut Cursor<'_>, entities: &mut EntityDeclarations) -> Result<(), String> {
    entities.positions.insert(cursor.position);
    cursor.position += "<!ENTITY".len();
    cursor.skip_whitespace();
    if cursor.current() == Some(PERCENT) {
        return Err("the internal subset declares a parameter entity".into());
    }
    let name = cursor.read_name("an entity declaration")?;
    let shown = String::from_utf16_lossy(&name);
    if !is_xml_space(cursor.current()) {
        return Err(format!("entity {shown} is not followed by white space"));
    }
    if entities.sizes.contains_key(&name) {
        return Err(format!("entity {shown} is declared more than once"));
    }
    cursor.skip_whitespace();
    if cursor.starts_with("SYSTEM") || cursor.starts_with("PUBLIC") {
        return Err(format!("entity {shown} is an external entity"));
    }
    let Some(quote) = cursor
        .current()
        .filter(|&unit| unit == QUOTE || unit == APOSTROPHE)
    else {
        return Err(format!("entity {shown} has no quoted value"));
    };
    let Some(end) = index_of_unit(cursor.text, quote, cursor.position + 1) else {
        return Err(format!("entity {shown} has an unterminated value"));
    };
    let value = &cursor.text[cursor.position + 1..end];
    if value.contains(&AMPERSAND) || value.contains(&PERCENT) {
        return Err(format!("entity {shown} has a value that contains & or %"));
    }
    // `Buffer.byteLength(value, 'utf8')`: a lone surrogate counts as the three bytes of U+FFFD.
    let size = String::from_utf16_lossy(value).len();
    cursor.position = end + 1;
    cursor.skip_whitespace();
    if cursor.current() != Some(GREATER) {
        return Err(format!("entity {shown} declaration is not closed"));
    }
    cursor.position += 1;
    entities.sizes.insert(name, size);
    Ok(())
}

fn read_internal_subset(
    cursor: &mut Cursor<'_>,
    entities: &mut EntityDeclarations,
) -> Result<(), String> {
    let start = cursor.position;
    loop {
        if cursor.position - start > MAX_INTERNAL_SUBSET_UNITS {
            return Err("the internal subset is larger than 64 KiB".into());
        }
        cursor.skip_whitespace();
        let Some(unit) = cursor.current() else {
            return Err("the internal subset is not terminated".into());
        };
        if unit == u16::from(b']') {
            if cursor.position - start > MAX_INTERNAL_SUBSET_UNITS {
                return Err("the internal subset is larger than 64 KiB".into());
            }
            cursor.position += 1;
            return Ok(());
        }
        if cursor.starts_with("<!--") {
            cursor.skip_past("-->", "a comment in the internal subset")?;
        } else if cursor.starts_with("<?") {
            cursor.skip_past("?>", "a processing instruction in the internal subset")?;
        } else if cursor.starts_with("<!ENTITY") {
            read_entity(cursor, entities)?;
        } else if cursor.starts_with("<!ELEMENT")
            || cursor.starts_with("<!ATTLIST")
            || cursor.starts_with("<!NOTATION")
        {
            cursor.skip_declaration()?;
        } else if unit == PERCENT {
            return Err("the internal subset references a parameter entity".into());
        } else {
            return Err("the internal subset holds an unrecognized declaration".into());
        }
    }
}

/// `/[\s&;#<>"']/u` as the complement of an entity name's characters; `\s` is JavaScript's set.
fn ends_entity_name(unit: u16) -> bool {
    crate::scan::is_js_space(unit) || b"&;#<>\"'".iter().any(|&byte| unit == u16::from(byte))
}

/// `expandedBytes`: the replacement bytes of every `&name;` from `from` on, stopping past the bound.
fn expanded_bytes(text: &[u16], from: usize, sizes: &HashMap<Vec<u16>, usize>) -> usize {
    let mut total = 0;
    let mut index = from;
    while let Some(ampersand) = index_of_unit(text, AMPERSAND, index) {
        let mut end = ampersand + 1;
        while end < text.len() && !ends_entity_name(text[end]) {
            end += 1;
        }
        if end > ampersand + 1 && text.get(end) == Some(&u16::from(b';')) {
            total += sizes.get(&text[ampersand + 1..end]).copied().unwrap_or(0);
            if total > MAX_EXPANDED_ENTITY_BYTES {
                break;
            }
            index = end + 1;
        } else {
            index = ampersand + 1;
        }
    }
    total
}

/// `tagEnd`: the `>` closing the start tag at `start`, skipping quoted attribute values.
fn tag_end(text: &[u16], start: usize) -> Option<usize> {
    let mut quote: Option<u16> = None;
    for (index, &unit) in text.iter().enumerate().skip(start + 1) {
        if let Some(open) = quote {
            if unit == open {
                quote = None;
            }
        } else if unit == QUOTE || unit == APOSTROPHE {
            quote = Some(unit);
        } else if unit == GREATER {
            return Some(index);
        }
    }
    None
}

const MARKUP_TERMINATORS: [(&str, &str); 5] = [
    ("<!--", "-->"),
    ("<![CDATA[", "]]>"),
    ("<?", "?>"),
    ("<!", ">"),
    ("</", ">"),
];

fn nesting_refusal(text: &[u16], from: usize) -> Option<String> {
    let mut depth: i64 = 0;
    let mut index = index_of_unit(text, LESS, from);
    while let Some(at) = index {
        let markup = MARKUP_TERMINATORS
            .iter()
            .find(|(opening, _)| starts_with(text, at, opening));
        let end = match markup {
            None => {
                let end = tag_end(text, at);
                if let Some(end) = end
                    && text[end - 1] != u16::from(b'/')
                {
                    depth += 1;
                    if depth > MAX_ELEMENT_DEPTH {
                        return Some(format!(
                            "elements nest more than {MAX_ELEMENT_DEPTH} levels deep"
                        ));
                    }
                }
                end
            }
            Some((opening, closing)) => {
                let end = index_of(text, closing, at + opening.len())
                    .map(|terminator| terminator + closing.len() - 1);
                if *opening == "</" {
                    depth -= 1;
                }
                end
            }
        };
        let end = end?;
        index = index_of_unit(text, LESS, end + 1);
    }
    None
}

/// `documentTypeRefusal`: a refusal, or where the markup after the document type starts.
fn document_type(text: &[u16]) -> Result<usize, String> {
    let document_types = positions_ignoring_case(text, "<!DOCTYPE");
    let entity_declarations = positions_ignoring_case(text, "<!ENTITY");
    let Some(&first) = document_types.first() else {
        return if entity_declarations.is_empty() {
            Ok(0)
        } else {
            Err("an entity is declared outside a document type".into())
        };
    };
    if document_types.len() > 1 {
        return Err("the document declares more than one document type".into());
    }
    let mut cursor = Cursor {
        text,
        position: first + "<!DOCTYPE".len(),
    };
    let mut entities = EntityDeclarations::default();
    cursor.skip_whitespace();
    cursor.read_name("the document type")?;
    cursor.skip_whitespace();
    if cursor.starts_with("SYSTEM") || cursor.starts_with("PUBLIC") {
        return Err("the document type names an external DTD".into());
    }
    if cursor.current() == Some(u16::from(b'[')) {
        cursor.position += 1;
        read_internal_subset(&mut cursor, &mut entities)?;
        cursor.skip_whitespace();
    }
    if cursor.current() != Some(GREATER) {
        return Err("the document type declaration is not closed".into());
    }
    cursor.position += 1;
    if entity_declarations
        .iter()
        .any(|&position| position < first || position >= cursor.position)
    {
        return Err("an entity is declared outside the internal subset".into());
    }
    if entity_declarations
        .iter()
        .any(|position| !entities.positions.contains(position))
    {
        return Err("an entity declaration appears where the scan did not read it as one".into());
    }
    if expanded_bytes(text, cursor.position, &entities.sizes) > MAX_EXPANDED_ENTITY_BYTES {
        return Err("entity references expand to more than 32 MiB of text".into());
    }
    Ok(cursor.position)
}

/// `rdfXmlGuardRefusal`: the first reason the text must not reach the parser.
fn rdf_xml_guard_refusal(text: &[u16]) -> Option<String> {
    if let Some(refusal) = encoding_refusal(text) {
        return Some(refusal);
    }
    match document_type(text) {
        Ok(body) => nesting_refusal(text, body),
        Err(refusal) => Some(refusal),
    }
}

// ---------------------------------------------------------------------------------------------------------------
// jsonld-guard.ts

const MAX_JSON_NESTING: usize = 128;

/// `stringEnd`: the quote closing the string opening at `start`.
fn string_end(text: &[u16], start: usize) -> Option<usize> {
    let mut index = index_of_unit(text, QUOTE, start + 1);
    while let Some(at) = index {
        let mut backslashes = 0;
        while at >= 1 + backslashes && text[at - 1 - backslashes] == u16::from(b'\\') {
            backslashes += 1;
        }
        if backslashes % 2 == 0 {
            return Some(at);
        }
        index = index_of_unit(text, QUOTE, at + 1);
    }
    None
}

/// `JSON.parse` of a string literal (quotes included): lone surrogates are kept, as JavaScript keeps them.
fn json_string(literal: &[u16]) -> Option<Vec<u16>> {
    let mut parser = JsonParser {
        text: literal,
        position: 0,
        depth: 0,
    };
    let value = parser.string()?;
    (parser.position == literal.len()).then_some(value)
}

/// `jsonLdStructureRefusal`: nesting past the bound, or an object that repeats a key.
fn json_ld_structure_refusal(text: &[u16]) -> Option<String> {
    struct Frame {
        keys: Option<HashSet<Vec<u16>>>,
        expects_key: bool,
    }
    let mut frames: Vec<Frame> = Vec::new();
    let mut index = 0;
    while index < text.len() {
        let unit = text[index];
        if unit == QUOTE {
            let end = string_end(text, index)?;
            if let Some(frame) = frames.last_mut()
                && frame.expects_key
                && let Some(keys) = frame.keys.as_mut()
            {
                // Text the scan cannot follow is left to the parser.
                let key = json_string(&text[index..=end])?;
                if !keys.insert(key) {
                    return Some("an object repeats a key".into());
                }
                frame.expects_key = false;
            }
            index = end + 1;
            continue;
        }
        if unit == u16::from(b'{') || unit == u16::from(b'[') {
            if frames.len() >= MAX_JSON_NESTING {
                return Some(format!(
                    "objects and arrays nest more than {MAX_JSON_NESTING} levels deep"
                ));
            }
            let object = unit == u16::from(b'{');
            frames.push(Frame {
                keys: object.then(HashSet::new),
                expects_key: object,
            });
        } else if unit == u16::from(b'}') || unit == u16::from(b']') {
            frames.pop();
        } else if unit == u16::from(b',')
            && let Some(frame) = frames.last_mut()
            && frame.keys.is_some()
        {
            frame.expects_key = true;
        }
        index += 1;
    }
    None
}

/// A JSON value as `JSON.parse` builds it; an object keeps a repeated key's last value.
enum Json {
    Scalar,
    String(Vec<u16>),
    Array(Vec<Json>),
    Object(Vec<(Vec<u16>, Json)>),
}

impl Json {
    fn get(&self, key: &str) -> Option<&Json> {
        let key = units(key);
        match self {
            Json::Object(members) => members
                .iter()
                .rev()
                .find(|(name, _)| *name == key)
                .map(|(_, value)| value),
            _ => None,
        }
    }
}

/// `JSON.parse`, which follows the JSON grammar strictly. Deeper input than the guard allows is not parsed.
struct JsonParser<'a> {
    text: &'a [u16],
    position: usize,
    depth: usize,
}

impl JsonParser<'_> {
    fn current(&self) -> Option<u16> {
        self.text.get(self.position).copied()
    }

    fn whitespace(&mut self) {
        while matches!(self.current(), Some(0x20 | 0x09 | 0x0A | 0x0D)) {
            self.position += 1;
        }
    }

    fn literal(&mut self, word: &str) -> Option<Json> {
        starts_with(self.text, self.position, word).then(|| {
            self.position += word.len();
            Json::Scalar
        })
    }

    fn digits(&mut self) -> usize {
        let start = self.position;
        while matches!(self.current(), Some(0x30..=0x39)) {
            self.position += 1;
        }
        self.position - start
    }

    fn number(&mut self) -> Option<Json> {
        if self.current() == Some(u16::from(b'-')) {
            self.position += 1;
        }
        match self.current() {
            Some(0x30) => self.position += 1,
            Some(0x31..=0x39) => {
                self.digits();
            }
            _ => return None,
        }
        if self.current() == Some(u16::from(b'.')) {
            self.position += 1;
            if self.digits() == 0 {
                return None;
            }
        }
        if matches!(self.current(), Some(0x45 | 0x65)) {
            self.position += 1;
            if matches!(self.current(), Some(0x2B | 0x2D)) {
                self.position += 1;
            }
            if self.digits() == 0 {
                return None;
            }
        }
        Some(Json::Scalar)
    }

    fn string(&mut self) -> Option<Vec<u16>> {
        if self.current() != Some(QUOTE) {
            return None;
        }
        self.position += 1;
        let mut value = Vec::new();
        loop {
            let unit = self.current()?;
            self.position += 1;
            match unit {
                QUOTE => return Some(value),
                0x5C => {
                    let escape = self.current()?;
                    self.position += 1;
                    value.push(match escape {
                        0x22 | 0x5C | 0x2F => escape,
                        0x62 => 0x08,
                        0x66 => 0x0C,
                        0x6E => 0x0A,
                        0x72 => 0x0D,
                        0x74 => 0x09,
                        0x75 => {
                            let digits = self.text.get(self.position..self.position + 4)?;
                            let mut code = 0u16;
                            for &digit in digits {
                                code = code * 16
                                    + char::from_u32(u32::from(digit))?.to_digit(16)? as u16;
                            }
                            self.position += 4;
                            code
                        }
                        _ => return None,
                    });
                }
                0x00..=0x1F => return None,
                _ => value.push(unit),
            }
        }
    }

    fn value(&mut self) -> Option<Json> {
        self.whitespace();
        match self.current()? {
            0x7B => {
                self.depth += 1;
                if self.depth > 2 * MAX_JSON_NESTING {
                    return None;
                }
                self.position += 1;
                let mut members = Vec::new();
                self.whitespace();
                if self.current() == Some(0x7D) {
                    self.position += 1;
                } else {
                    loop {
                        self.whitespace();
                        let key = self.string()?;
                        self.whitespace();
                        if self.current() != Some(u16::from(b':')) {
                            return None;
                        }
                        self.position += 1;
                        let value = self.value()?;
                        members.push((key, value));
                        self.whitespace();
                        match self.current()? {
                            0x2C => self.position += 1,
                            0x7D => {
                                self.position += 1;
                                break;
                            }
                            _ => return None,
                        }
                    }
                }
                self.depth -= 1;
                Some(Json::Object(members))
            }
            0x5B => {
                self.depth += 1;
                if self.depth > 2 * MAX_JSON_NESTING {
                    return None;
                }
                self.position += 1;
                let mut items = Vec::new();
                self.whitespace();
                if self.current() == Some(0x5D) {
                    self.position += 1;
                } else {
                    loop {
                        items.push(self.value()?);
                        self.whitespace();
                        match self.current()? {
                            0x2C => self.position += 1,
                            0x5D => {
                                self.position += 1;
                                break;
                            }
                            _ => return None,
                        }
                    }
                }
                self.depth -= 1;
                Some(Json::Array(items))
            }
            QUOTE => self.string().map(Json::String),
            0x74 => self.literal("true"),
            0x66 => self.literal("false"),
            0x6E => self.literal("null"),
            _ => self.number(),
        }
    }
}

/// `JSON.parse` of the whole text, or `None` when it throws.
fn json_document(text: &[u16]) -> Option<Json> {
    let mut parser = JsonParser {
        text,
        position: 0,
        depth: 0,
    };
    let document = parser.value()?;
    parser.whitespace();
    (parser.position == text.len()).then_some(document)
}

/// `jsonLdRemoteContext` found a context to load: a string `@context`, a string in a `@context` array, or an
/// `@import` string, anywhere in the document.
fn has_remote_context(document: &Json) -> bool {
    let mut pending = vec![document];
    while let Some(value) = pending.pop() {
        match value {
            Json::Array(items) => pending.extend(items.iter()),
            Json::Object(members) => {
                match value.get("@context") {
                    Some(Json::String(_)) => return true,
                    Some(Json::Array(items))
                        if items.iter().any(|item| matches!(item, Json::String(_))) =>
                    {
                        return true;
                    }
                    _ => {}
                }
                if let Some(Json::String(_)) = value.get("@import") {
                    return true;
                }
                pending.extend(members.iter().map(|(_, member)| member));
            }
            Json::Scalar | Json::String(_) => {}
        }
    }
    false
}

/// The longest chain of term definitions one inline context may make Oxigraph define recursively. A term whose IRI
/// names another term of the same context (`"b": "a:x"`, `"b": "a"`, `"b": {"@id": "a:x"}`) defines that term first,
/// one native stack frame deeper each time; the WebAssembly build traps ("memory access out of bounds") from a chain
/// of about 1,300 terms, which the TypeScript assembly reports as a parse error. No guard there bounds it, so this
/// reader refuses chains far below that depth (real contexts chain a few prefixes at most).
const MAX_CONTEXT_CHAIN: usize = 128;

fn strings_into<'a>(value: &'a Json, output: &mut Vec<&'a [u16]>) {
    let mut pending = vec![value];
    while let Some(value) = pending.pop() {
        match value {
            Json::String(text) => output.push(text),
            Json::Array(items) => pending.extend(items.iter()),
            Json::Object(members) => {
                for (key, member) in members {
                    output.push(key);
                    pending.push(member);
                }
            }
            Json::Scalar => {}
        }
    }
}

/// The longest dependency chain in one context object, or `None` for a cycle (an error for Oxigraph as well).
fn longest_chain(members: &[(Vec<u16>, Json)]) -> Option<usize> {
    let index: HashMap<&[u16], usize> = members
        .iter()
        .enumerate()
        .map(|(position, (key, _))| (key.as_slice(), position))
        .collect();
    let colon = u16::from(b':');
    let edges: Vec<Vec<usize>> = members
        .iter()
        .enumerate()
        .map(|(position, (key, value))| {
            let mut strings = vec![key.as_slice()];
            strings_into(value, &mut strings);
            let mut targets: Vec<usize> = strings
                .iter()
                .flat_map(|text| {
                    let prefix = text
                        .iter()
                        .position(|&unit| unit == colon)
                        .map(|end| &text[..end]);
                    [Some(*text), prefix]
                })
                .flatten()
                .filter_map(|name| index.get(name).copied())
                .filter(|&target| target != position)
                .collect();
            targets.sort_unstable();
            targets.dedup();
            targets
        })
        .collect();
    // Iterative depth-first search: the chain may be far deeper than this thread should recurse.
    let mut length: Vec<Option<usize>> = vec![None; members.len()];
    let mut on_path = vec![false; members.len()];
    for start in 0..members.len() {
        if length[start].is_some() {
            continue;
        }
        let mut stack: Vec<(usize, usize)> = vec![(start, 0)];
        on_path[start] = true;
        while let Some(&mut (node, ref mut next)) = stack.last_mut() {
            if let Some(&target) = edges[node].get(*next) {
                *next += 1;
                if on_path[target] {
                    return None;
                }
                if length[target].is_none() {
                    on_path[target] = true;
                    stack.push((target, 0));
                }
            } else {
                let longest = edges[node]
                    .iter()
                    .filter_map(|&target| length[target])
                    .max()
                    .unwrap_or(0);
                length[node] = Some(longest + 1);
                on_path[node] = false;
                stack.pop();
            }
        }
    }
    Some(length.into_iter().flatten().max().unwrap_or(0))
}

/// Refuses an inline context whose term definitions chain deeper than [`MAX_CONTEXT_CHAIN`], or in a cycle.
fn context_chain_refusal(document: &Json) -> Option<String> {
    let mut pending = vec![document];
    while let Some(value) = pending.pop() {
        match value {
            Json::Array(items) => pending.extend(items.iter()),
            Json::Object(members) => {
                let contexts: Vec<&Json> = match value.get("@context") {
                    Some(Json::Array(items)) => items.iter().collect(),
                    Some(context) => vec![context],
                    None => Vec::new(),
                };
                for context in contexts {
                    if let Json::Object(definitions) = context {
                        match longest_chain(definitions) {
                            None => {
                                return Some(
                                    "an inline context defines its terms in a cycle".into(),
                                );
                            }
                            Some(chain) if chain > MAX_CONTEXT_CHAIN => {
                                return Some(format!(
                                    "an inline context chains {chain} term definitions (at most {MAX_CONTEXT_CHAIN})"
                                ));
                            }
                            Some(_) => {}
                        }
                    }
                }
                pending.extend(members.iter().map(|(_, member)| member));
            }
            Json::Scalar | Json::String(_) => {}
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rdf_xml(text: &str) -> Option<String> {
        rdf_xml_guard_refusal(&units(text))
    }

    fn json_ld(text: &str) -> Option<String> {
        json_ld_structure_refusal(&units(text))
    }

    #[test]
    fn rdf_xml_guard_reads_what_the_typescript_guard_reads() {
        assert!(rdf_xml("<?xml version=\"1.0\"?><a/>").is_none());
        assert!(rdf_xml("<?xml version=\"1.0\" encoding='UTF-8'?><a/>").is_none());
        assert!(rdf_xml("<?xml version=\"1.0\" encoding=\"ISO-8859-1\"?><a/>").is_some());
        // Not a declaration the pattern reads (no white space after `xml`).
        assert!(rdf_xml("<?xml?><a encoding=\"latin1\"/>").is_none());
        assert!(rdf_xml("<!DOCTYPE r [<!ENTITY a \"x\">]><r>&a;</r>").is_none());
        assert!(rdf_xml("<!doctype r [<!ENTITY a \"x\">]><r/>").is_none());
        assert!(rdf_xml("<!DOCTYPE r [<!ENTITY a \"x\"><!ENTITY a \"y\">]><r/>").is_some());
        assert!(rdf_xml("<!DOCTYPE r [<!-- <!ENTITY a \"x\"> -->]><r/>").is_some());
        assert!(rdf_xml("<!DOCTYPE r [<!ENTITY a SYSTEM \"x\">]><r/>").is_some());
        assert!(rdf_xml("<!DOCTYPE r SYSTEM \"x\"><r/>").is_some());
        assert!(rdf_xml("<!DOCTYPE r [<!ENTITY % a \"x\">]><r/>").is_some());
        assert!(rdf_xml("<!DOCTYPE r [<!ENTITY a \"&b;\">]><r/>").is_some());
        assert!(rdf_xml("<r/><!ENTITY a \"x\">").is_some());
        assert!(rdf_xml("<!DOCTYPE r><!DOCTYPE s><r/>").is_some());
        assert!(rdf_xml("<!DOCTYPE r [<!ELEMENT r ANY><!ATTLIST r a CDATA \"v\">]><r/>").is_none());
        assert!(rdf_xml("<!DOCTYPE r [<!ATTLIST r a CDATA \"&v;\">]><r/>").is_some());
        let deep = |depth: usize| format!("{}{}", "<a>".repeat(depth), "</a>".repeat(depth));
        assert!(rdf_xml(&deep(128)).is_none());
        assert!(rdf_xml(&deep(129)).is_some());
        let wide = format!(
            "<!DOCTYPE r [<!ENTITY a \"{}\">]><r>{}</r>",
            "x".repeat(1024),
            "&a;".repeat(33 * 1024)
        );
        assert!(rdf_xml(&wide).is_some());
    }

    #[test]
    fn json_ld_guard_reads_what_the_typescript_guard_reads() {
        assert!(json_ld("{\"a\": 1, \"b\": {\"a\": 2}}").is_none());
        assert!(json_ld("{\"a\": 1, \"\\u0061\": 2}").is_some());
        assert!(json_ld("{\"a\": [\"a\", \"a\"]}").is_none());
        let deep = |depth: usize| format!("{}{}", "[".repeat(depth), "]".repeat(depth));
        assert!(json_ld(&deep(128)).is_none());
        assert!(json_ld(&deep(129)).is_some());
        // Lone surrogates are distinct keys to `JSON.parse`.
        assert!(json_ld("{\"\\ud800\": 1, \"\\udc00\": 2}").is_none());
        assert!(json_ld("{\"\\ud800\": 1, \"\\uD800\": 2}").is_some());
        let remote = |text: &str| {
            json_document(&units(text)).is_some_and(|document| has_remote_context(&document))
        };
        assert!(remote("{\"@context\": \"https://example.invalid/c\"}"));
        assert!(remote("{\"@context\": [{\"a\": \"b:\"}, \"c.jsonld\"]}"));
        assert!(remote("{\"@context\": {\"@import\": \"c.jsonld\"}}"));
        assert!(remote("[{\"x\": {\"@context\": \"c\"}}]"));
        assert!(!remote(
            "{\"@context\": {\"a\": \"https://example.invalid/a\"}, \"a\": \"@context\"}"
        ));
        assert!(!remote("{\"@context\": \"c\""));
    }

    #[test]
    fn context_chains_are_bounded() {
        let chain = |length: usize, bare: bool| {
            let mut context = vec!["\"t0\": \"https://example.invalid/x#\"".to_owned()];
            for index in 1..length {
                let previous = index - 1;
                context.push(if bare {
                    format!("\"t{index}\": \"t{previous}\"")
                } else {
                    format!("\"t{index}\": {{\"@id\": \"t{previous}:a\", \"@type\": \"@id\"}}")
                });
            }
            let text = format!(
                "{{\"@context\": {{{}}}, \"@id\": \"t0:s\"}}",
                context.join(", ")
            );
            context_chain_refusal(&json_document(&units(&text)).unwrap())
        };
        assert!(chain(MAX_CONTEXT_CHAIN, false).is_none());
        assert!(chain(MAX_CONTEXT_CHAIN + 1, false).is_some());
        assert!(chain(MAX_CONTEXT_CHAIN + 1, true).is_some());
        assert!(chain(50_000, true).is_some());
        // Many terms on one prefix are a chain of two.
        let flat: Vec<String> = (0..5_000)
            .map(|index| format!("\"t{index}\": \"ex:t{index}\""))
            .collect();
        let text = format!(
            "{{\"@context\": {{\"ex\": \"https://example.invalid/x#\", {}}}}}",
            flat.join(", ")
        );
        assert!(context_chain_refusal(&json_document(&units(&text)).unwrap()).is_none());
        let cycle = "{\"@context\": {\"a\": \"b:x\", \"b\": \"a:y\"}}";
        assert!(context_chain_refusal(&json_document(&units(cycle)).unwrap()).is_some());
    }
}
