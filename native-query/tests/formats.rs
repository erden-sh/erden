//! RDF/XML and JSON-LD sources against packages/ontology's `parseOntologySource` (scripts/capture.mjs): where the
//! TypeScript assembly reads a source, this reader gives the same statements in the same order with the same
//! blank-node labels; where it reports an error (a guard refusal, a parse error, a named graph, a triple term, bytes
//! that are not UTF-8), this reader refuses, so the caller runs the Node.js CLI to report it.

use std::fs;
use std::path::{Path, PathBuf};

use erden_query::dataset::project::decode_source_text;
use erden_query::dataset::term::ntriples_line;
use erden_query::dataset::{Refusal, Source, Syntax, assemble, parse_source};
use serde_json::Value;

const SOURCE_ID: &str = "root:ontology:0000";
const BASE_IRI: &str = "https://example.invalid/erden/query-corpus/sources";

fn crate_path(relative: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join(relative)
}

fn read_json(path: &Path) -> Value {
    serde_json::from_str(
        &fs::read_to_string(path).unwrap_or_else(|error| panic!("{}: {error}", path.display())),
    )
    .unwrap()
}

fn base64(text: &str) -> Vec<u8> {
    const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut bytes = Vec::new();
    let mut buffer = 0u32;
    let mut bits = 0;
    for byte in text.bytes().filter(|&byte| byte != b'=') {
        let value = ALPHABET
            .iter()
            .position(|&candidate| candidate == byte)
            .expect("base64") as u32;
        buffer = (buffer << 6) | value;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            bytes.push((buffer >> bits) as u8);
            buffer &= (1 << bits) - 1;
        }
    }
    bytes
}

fn syntax(media_type: &str) -> Syntax {
    match media_type {
        "application/rdf+xml" => Syntax::RdfXml,
        "application/ld+json" => Syntax::JsonLd,
        other => panic!("unexpected media type {other}"),
    }
}

fn read(bytes: Vec<u8>, syntax: Syntax) -> Result<Vec<String>, Refusal> {
    let text = decode_source_text(bytes).ok_or_else(|| Refusal("not UTF-8".into()))?;
    let source = Source {
        id: SOURCE_ID.into(),
        syntax,
        base_iri: BASE_IRI.into(),
        text,
    };
    let triples = parse_source(&source)?;
    Ok(triples
        .iter()
        .map(|triple| {
            let mut line = String::new();
            ntriples_line(
                &mut line,
                &triple.subject,
                &triple.predicate,
                &triple.object,
            );
            line
        })
        .collect())
}

#[test]
fn sources_read_as_the_typescript_assembly_reads_them() {
    let corpus = read_json(&crate_path("tests/corpus/corpus.json"));
    let mut failures = Vec::new();
    let (mut read_cases, mut refused_cases) = (0, 0);
    for case in corpus["sources"].as_array().unwrap() {
        let name = case["name"].as_str().unwrap();
        let golden = read_json(&crate_path(&format!("tests/goldens/sources/{name}.json")));
        let bytes = match case.get("base64").and_then(Value::as_str) {
            Some(encoded) => base64(encoded),
            None => case["text"].as_str().unwrap().as_bytes().to_vec(),
        };
        let native = read(bytes, syntax(case["mediaType"].as_str().unwrap()));
        match (golden["outcome"].as_str().unwrap(), native) {
            ("statements", Ok(lines)) => {
                let expected: Vec<&str> = golden["lines"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|line| line.as_str().unwrap())
                    .collect();
                if lines == expected {
                    read_cases += 1;
                } else {
                    failures.push(format!(
                        "{name}: statements differ\n--- expected ---\n{}\n--- got ---\n{}",
                        expected.join("\n"),
                        lines.join("\n")
                    ));
                }
            }
            ("statements", Err(refusal)) => failures.push(format!(
                "{name}: TypeScript reads it, native refused: {refusal}"
            )),
            (_, Ok(lines)) => failures.push(format!(
                "{name}: TypeScript reports {} {}, native read {} statements",
                golden["code"],
                golden["reason"],
                lines.len()
            )),
            (_, Err(_)) => refused_cases += 1,
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    assert!(
        read_cases > 0 && refused_cases > 0,
        "{read_cases} read, {refused_cases} refused"
    );
}

#[test]
fn a_source_this_reader_refuses_refuses_the_whole_assembly() {
    let good = Source {
        id: "root:ontology:0000".into(),
        syntax: Syntax::Turtle,
        base_iri: BASE_IRI.into(),
        text: "<a:s> <a:p> <a:o> .".into(),
    };
    let remote = Source {
        id: "root:ontology:0001".into(),
        syntax: Syntax::JsonLd,
        base_iri: BASE_IRI.into(),
        text: "{\"@context\": \"context.jsonld\", \"@id\": \"a:s\"}".into(),
    };
    assert!(assemble(std::slice::from_ref(&good)).is_ok());
    assert!(assemble(&[good, remote]).is_err());
}
