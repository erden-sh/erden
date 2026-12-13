//! Assembly refusals: what the native slice leaves to the Node.js CLI.

use erden_query::dataset::{Source, Syntax, assemble};

fn source(text: &str, syntax: Syntax) -> Source {
    Source {
        id: "root:ontology:0000".into(),
        syntax,
        base_iri: "https://example.invalid/base".into(),
        text: text.into(),
    }
}

#[test]
fn refuses_what_n3_refuses_or_this_reader_does_not_read() {
    for text in [
        "<a:s> <a:p> <a:o>",                     // no final dot
        "<a:s> <a:p> \"x\"@abcdefghi .",         // a subtag longer than 8
        "<a:s> <a:p> << <a:a> <a:b> <a:c> >> .", // RDF 1.2 reified triple
        "<a:s> <a:p> <a:o> {| <a:q> <a:r> |} .", // annotation
        "<a:s> <a:p> \"x\"^^<http://www.w3.org/1999/02/22-rdf-syntax-ns#langString> .",
        "ex:s ex:p ex:o .",                           // undefined prefix
        "@prefix ex: <a:> . ex:s ex:p ex:\u{e000} .", // not a name character
        "<a:s> <a:p> 'line\nbreak' .",
        "<a:s> <a:p> \"\\q\" .", // unknown escape
        "<a:s> <a:p> <a b> .",
    ] {
        assert!(assemble(&[source(text, Syntax::Turtle)]).is_err(), "{text}");
    }
    // A trailing semicolon before the dot is Turtle, and n3 reads it.
    assert!(assemble(&[source("<a:s> <a:p> \"x\" ; .", Syntax::Turtle)]).is_ok());
    // N-Triples: no relative IRIs, no prefixes, no numbers.
    for text in [
        "<s> <a:p> <a:o> .",
        "@prefix ex: <a:> .",
        "<a:s> <a:p> 1 .",
        "<a:s> <a:p> \"\"\"x\"\"\" .",
    ] {
        assert!(
            assemble(&[source(text, Syntax::NTriples)]).is_err(),
            "{text}"
        );
    }
}
