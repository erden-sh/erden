//! Erden's release query language (`erden.release-query-language/v1`), ported from
//! packages/contracts/src/release-query/{model,lexer,parser,canonical,errors}.ts with the same accepted language,
//! the same canonical text and digest, and the same first rejection reason for every input.
//!
//! The TypeScript parser runs over JavaScript strings, so this port runs over UTF-16 code units: lengths, slices and
//! the term budget of the serializer count units, while byte limits count UTF-8 (`Buffer.byteLength`). A Rust `&str`
//! is always well-formed; [`parse_release_query_utf16`] takes units, so a lone surrogate is still
//! `encoding-invalid`, as `String.prototype.isWellFormed` decides.

mod canonical;
mod lexer;
mod model;
mod parser;

pub use canonical::serialize;
pub use model::{
    AGGREGATES, Ast, CALLS, Element, Expression, Form, GRAPH_DECLARED, GRAPH_INFERRED, Group, GroupKey, LIMIT_REASONS,
    OrderKey, ParsedReleaseQuery, Path, Predicate, Projection, REJECTION_REASONS, RELEASE_QUERY_LANGUAGE, Rejection,
    SelectQuery, Term, TriplePattern, limits,
};

/// `parseReleaseQuery`: parse, validate, and canonicalize, or the closed reason of the first rejection.
pub fn parse_release_query(text: &str) -> Result<ParsedReleaseQuery, Rejection> {
    let units: Vec<u16> = text.encode_utf16().collect();
    canonical::parse_utf16(&units)
}

/// [`parse_release_query`] over UTF-16 code units, which may hold lone surrogates as a JavaScript string can.
pub fn parse_release_query_utf16(text: &[u16]) -> Result<ParsedReleaseQuery, Rejection> {
    canonical::parse_utf16(text)
}

/// `decodeReleaseQueryBytes`: a transport body as text, or `encoding-invalid` for a BOM or malformed UTF-8 and
/// `query-too-large` past the query bound.
pub fn decode_release_query_bytes(bytes: &[u8]) -> Result<&str, Rejection> {
    lexer::decode_bytes(bytes)
}

/// `registryRefusal` of apps/cli/src/local-query.ts: why the registry's query language would refuse this text, or
/// `None` when it accepts it. The CLI maps an exception other than `ReleaseQueryError` to `syntax`; this port has no
/// such exception. The TypeScript parser's recursion is bounded by its nesting limits, and none of the corpus's cases
/// (5,000 seeded mutations among them) throws anything else, so every refusal here is the closed reason itself.
pub fn registry_refusal(text: &str) -> Option<String> {
    parse_release_query(text)
        .err()
        .map(|rejection| rejection.reason.to_owned())
}
