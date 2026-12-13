//! The asserted dataset of a local query, byte for byte as the Node.js CLI assembles it
//! (packages/project/src/query/operation.ts with packages/ontology's assembly, `questionGraphQuads`,
//! `localQueryNTriples` and `localQueryNQuads`).
//!
//! The N-Quads must be identical: their SHA-256 seeds the engine's blank-node labels, and their counts are reported.
//! Assembly keeps one provenance entry per distinct statement, sorted by Erden's `quadKey` in JavaScript string order
//! (UTF-16 code units); the declared graph holds every entry, each source's graph the entries it asserts. At the
//! engine boundary a blank-node label becomes `b` plus the hex SHA-256 of the assembled label.

pub mod entailment;
pub mod formats;
pub mod project;
pub mod term;
pub mod turtle;

use std::collections::HashMap;

use sha2::{Digest, Sha256};

use self::term::{Term, Triple, compare_utf16, ntriples_line, quad_key};
pub use self::turtle::{Refusal, Syntax};

/// The default graph of a local query: what the sources assert.
pub const DECLARED_GRAPH: &str = "urn:erden:release-query:v1:graph:declared";
/// The inferred graph of a local query (the entailed regime only).
pub const INFERRED_GRAPH: &str = "urn:erden:release-query:v1:graph:inferred";

/// One parsed ontology source of the root project.
#[derive(Clone, Debug)]
pub struct Source {
    /// Its source id: `root:ontology:0000`, or `root:ontology:0000:<file>` under a directory selector.
    pub id: String,
    pub syntax: Syntax,
    /// The project's canonical IRI.
    pub base_iri: String,
    /// The text, decoded as strict UTF-8 with its BOM removed.
    pub text: String,
}

/// The dataset of an asserted local query.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Dataset {
    pub nquads: String,
    pub default_graph: Vec<String>,
    pub named_graphs: Vec<String>,
    pub source_graphs: Vec<String>,
    /// `quadCounts.declared`: the distinct asserted statements.
    pub declared: usize,
    /// `quadCounts.inferred`: the inferred statements in the dataset (the entailed regime only).
    pub inferred: usize,
}

impl Dataset {
    /// Adds the inferred graph: `ntriples` as the entailment cache holds them (`localQueryNQuads` in
    /// packages/ontology/src/local-query/dataset.ts), and the statement count the entry records.
    pub fn add_inferred(&mut self, ntriples: &str, statements: usize) -> Result<(), Refusal> {
        for line in ntriples.split('\n') {
            if line.is_empty() {
                continue;
            }
            // The Node.js CLI throws here; the caller runs it to report that.
            let Some(statement) = line.strip_suffix(" .") else {
                return Err(Refusal(
                    "an inferred line is not one N-Triples statement".into(),
                ));
            };
            self.nquads.push_str(statement);
            self.nquads.push_str(" <");
            self.nquads.push_str(INFERRED_GRAPH);
            self.nquads.push_str("> .\n");
        }
        self.default_graph = vec![DECLARED_GRAPH.to_owned(), INFERRED_GRAPH.to_owned()];
        let mut named_graphs = self.default_graph.clone();
        named_graphs.extend(self.source_graphs.iter().cloned());
        self.named_graphs = named_graphs;
        self.inferred = statements;
        Ok(())
    }
}

fn hex(bytes: &[u8]) -> String {
    let mut text = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        text.push_str(&format!("{byte:02x}"));
    }
    text
}

fn sha256_hex(text: &str) -> String {
    hex(&Sha256::digest(text.as_bytes()))
}

/// `sourceBlankNodePrefix`: `erden_<sha256(source id)>_`.
pub fn source_blank_prefix(source_id: &str) -> String {
    format!("erden_{}_", sha256_hex(source_id))
}

/// `sourceGraphIri`: `urn:erden:source:` and the id through `encodeURIComponent`, colons kept.
pub fn source_graph_iri(source_id: &str) -> String {
    let mut iri = String::from("urn:erden:source:");
    for byte in source_id.bytes() {
        if byte.is_ascii_alphanumeric() || b"-_.!~*'():".contains(&byte) {
            iri.push(byte as char);
        } else {
            iri.push_str(&format!("%{byte:02X}"));
        }
    }
    iri
}

fn oxigraph_term(term: &Term) -> Term {
    match term {
        Term::Blank(label) => Term::Blank(format!("b{}", sha256_hex(label))),
        other => other.clone(),
    }
}

/// `parseOntologySourceText`: one source's statements, with the parser its format names.
pub fn parse_source(source: &Source) -> Result<Vec<Triple>, Refusal> {
    let prefix = source_blank_prefix(&source.id);
    match source.syntax {
        Syntax::Turtle | Syntax::NTriples => {
            turtle::parse(&source.text, source.syntax, &source.base_iri, &prefix)
        }
        Syntax::RdfXml => formats::parse(&source.text, formats::RDF_XML, &source.base_iri, &prefix),
        Syntax::JsonLd => formats::parse(&source.text, formats::JSON_LD, &source.base_iri, &prefix),
    }
}

/// Assembles the sources in order. Refuses when a source does not parse as this reader parses it.
pub fn assemble(sources: &[Source]) -> Result<Dataset, Refusal> {
    struct Entry {
        triple: Triple,
        sources: Vec<usize>,
    }
    let mut entries: HashMap<String, Entry> = HashMap::new();
    for (index, source) in sources.iter().enumerate() {
        let triples =
            parse_source(source).map_err(|refusal| Refusal(format!("{}: {refusal}", source.id)))?;
        for triple in triples {
            let entry = entries.entry(quad_key(&triple)).or_insert_with(|| Entry {
                triple,
                sources: Vec::new(),
            });
            if !entry.sources.contains(&index) {
                entry.sources.push(index);
            }
        }
    }
    let mut provenance: Vec<(String, Entry)> = entries.into_iter().collect();
    provenance.sort_by(|left, right| compare_utf16(&left.0, &right.0));

    let mut lines: Vec<String> = Vec::with_capacity(provenance.len());
    let mut by_source: Vec<Vec<usize>> = vec![Vec::new(); sources.len()];
    for (position, (_, entry)) in provenance.iter().enumerate() {
        let triple = &entry.triple;
        let mut line = String::new();
        ntriples_line(
            &mut line,
            &oxigraph_term(&triple.subject),
            &triple.predicate,
            &oxigraph_term(&triple.object),
        );
        lines.push(line);
        for &source in &entry.sources {
            by_source[source].push(position);
        }
    }
    let mut source_order: Vec<usize> = (0..sources.len())
        .filter(|&index| !by_source[index].is_empty())
        .collect();
    source_order.sort_by(|&left, &right| compare_utf16(&sources[left].id, &sources[right].id));

    let mut nquads = String::new();
    let mut graph_lines = |graph: &str, positions: &mut dyn Iterator<Item = usize>| {
        for position in positions {
            let line = &lines[position];
            nquads.push_str(&line[..line.len() - 2]);
            nquads.push_str(" <");
            nquads.push_str(graph);
            nquads.push_str("> .\n");
        }
    };
    graph_lines(DECLARED_GRAPH, &mut (0..lines.len()));
    let mut source_graphs = Vec::new();
    for &index in &source_order {
        let graph = source_graph_iri(&sources[index].id);
        graph_lines(&graph, &mut by_source[index].iter().copied());
        source_graphs.push(graph);
    }
    let mut named_graphs = vec![DECLARED_GRAPH.to_owned()];
    named_graphs.extend(source_graphs.iter().cloned());
    Ok(Dataset {
        nquads,
        default_graph: vec![DECLARED_GRAPH.to_owned()],
        named_graphs,
        source_graphs,
        declared: provenance.len(),
        inferred: 0,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn source_graph_iris_encode_like_encode_uri_component() {
        assert_eq!(
            source_graph_iri("root:ontology:0000"),
            "urn:erden:source:root:ontology:0000"
        );
        assert_eq!(
            source_graph_iri("root:ontology:0000:a b.ttl"),
            "urn:erden:source:root:ontology:0000:a%20b.ttl"
        );
        assert_eq!(
            source_graph_iri("root:ontology:0000:é.ttl"),
            "urn:erden:source:root:ontology:0000:%C3%A9.ttl"
        );
    }
}
