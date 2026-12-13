//! One batch of SPARQL queries over one N-Quads dataset, evaluated as the Node.js CLI's local query worker evaluates
//! them with the npm `oxigraph@0.5.9` build: `Store.load(nquads, {format: 'application/n-quads', no_transaction:
//! true})`, then for each query `Store.query(text, {results_format, default_graph, named_graphs})`
//! (oxigraph js/src/store.rs at v0.5.9), with that build's default GeoSPARQL functions.
//!
//! This module evaluates in the calling process. A stack overflow aborts a native process, so callers that need the
//! worker's failure semantics (a trap is an answer, the batch goes on in a fresh worker) use [`crate::worker`].

use std::time::Instant;

use oxigraph::io::{RdfFormat, RdfParser, RdfSerializer};
use oxigraph::model::{GraphName, NamedNode, NamedOrBlankNode};
use oxigraph::sparql::results::{QueryResultsFormat, QueryResultsSerializer};
use oxigraph::sparql::{QueryResults, SparqlEvaluator};
use oxigraph::store::Store;
use sha2::{Digest, Sha256};

use crate::entropy::Seeded;

/// The serialization of an answer: W3C SPARQL results, or N-Triples for graphs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Json,
    Csv,
    Tsv,
    NTriples,
}

impl Format {
    /// The `results_format` the worker passes for this format.
    pub fn media_type(self) -> &'static str {
        match self {
            Format::Json => "application/sparql-results+json",
            Format::Csv => "text/csv",
            Format::Tsv => "text/tab-separated-values",
            Format::NTriples => "application/n-triples",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Format::Json => "json",
            Format::Csv => "csv",
            Format::Tsv => "tsv",
            Format::NTriples => "ntriples",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "json" => Some(Format::Json),
            "csv" => Some(Format::Csv),
            "tsv" => Some(Format::Tsv),
            "ntriples" => Some(Format::NTriples),
            _ => None,
        }
    }
}

/// One query of a batch: its text, the graphs it sees, and the serialization of its answer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Query {
    pub text: String,
    /// The graphs whose union is the default graph (`FROM` in the query takes precedence).
    pub default_graph: Vec<String>,
    /// The graphs `GRAPH` may name (`FROM NAMED` in the query takes precedence).
    pub named_graphs: Vec<String>,
    pub format: Format,
}

/// What a query of a batch came to: `LocalQueryEngineResult`.
#[derive(Clone, Debug, PartialEq)]
pub enum Outcome {
    Complete {
        text: String,
        load_milliseconds: f64,
        query_milliseconds: f64,
    },
    /// The engine refused the query: a syntax error, or an evaluation error. The message is the engine's.
    QueryError(String),
    TimeLimit,
    /// The engine failed: a trap (`memory access out of bounds` for a stack overflow, `unreachable` for a panic), or
    /// the dataset did not load.
    Unavailable(String),
}

/// The worker's seed: the lowercase hex SHA-256 of the N-Quads.
pub fn seed_hex(nquads: &str) -> String {
    seed_hex_bytes(nquads.as_bytes())
}

/// The lowercase hex SHA-256 of `bytes`.
pub fn seed_hex_bytes(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut hex = String::with_capacity(64);
    for byte in digest {
        hex.push_str(&format!("{byte:02x}"));
    }
    hex
}

/// What [`evaluate`] reports as it goes.
pub enum Event {
    /// The dataset did not load: every query of the batch is unavailable with this message.
    LoadFailed(String),
    /// The next query's answer.
    Answer(Outcome),
}

/// Loads `nquads` and evaluates `queries` in order on the current thread, reporting each answer as it is ready. The
/// thread's engine entropy comes from `seed` for the duration; the thread must be fresh (see [`crate::entropy`]).
pub fn evaluate(seed: &str, nquads: &str, queries: &[Query], mut report: impl FnMut(Event)) {
    let _seeded = Seeded::new(seed);
    let load_started = Instant::now();
    let store = match load(nquads) {
        Ok(store) => store,
        Err(message) => {
            report(Event::LoadFailed(message));
            return;
        }
    };
    let load_milliseconds = milliseconds(load_started);
    for (index, query) in queries.iter().enumerate() {
        let started = Instant::now();
        let outcome = match run(&store, query) {
            Ok(text) => Outcome::Complete {
                text,
                load_milliseconds: if index == 0 { load_milliseconds } else { 0.0 },
                query_milliseconds: milliseconds(started),
            },
            Err(message) => Outcome::QueryError(message),
        };
        report(Event::Answer(outcome));
    }
}

fn milliseconds(started: Instant) -> f64 {
    started.elapsed().as_secs_f64() * 1000.0
}

fn load(nquads: &str) -> Result<Store, String> {
    let store = Store::new().map_err(|error| error.to_string())?;
    let mut loader = store.bulk_loader();
    loader
        .load_from_slice(RdfParser::from_format(RdfFormat::NQuads), nquads.as_bytes())
        .map_err(|error| error.to_string())?;
    loader.commit().map_err(|error| error.to_string())?;
    Ok(store)
}

fn named_node(iri: &str) -> Result<NamedNode, String> {
    NamedNode::new(iri).map_err(|error| error.to_string())
}

/// `Store.query` with a `results_format`, its errors as the JavaScript `Error` messages they become.
fn run(store: &Store, query: &Query) -> Result<String, String> {
    // The worker builds the graph terms with `oxigraph.namedNode` before it calls `query`.
    let default_graph = query
        .default_graph
        .iter()
        .map(|iri| named_node(iri).map(GraphName::from))
        .collect::<Result<Vec<_>, _>>()?;
    let named_graphs = query
        .named_graphs
        .iter()
        .map(|iri| named_node(iri).map(NamedOrBlankNode::from))
        .collect::<Result<Vec<_>, _>>()?;
    let mut evaluator = SparqlEvaluator::new();
    for (name, implementation) in spargeo::GEOSPARQL_EXTENSION_FUNCTIONS {
        evaluator = evaluator.with_custom_function(name.into(), implementation);
    }
    let mut prepared = evaluator
        .parse_query(&query.text)
        .map_err(|error| error.to_string())?;
    prepared.dataset_mut().set_default_graph(default_graph);
    prepared
        .dataset_mut()
        .set_available_named_graphs(named_graphs);
    let results = prepared
        .on_store(store)
        .execute()
        .map_err(|error| error.to_string())?;
    let media_type = query.format.media_type();
    match results {
        QueryResults::Solutions(solutions) => {
            let format = results_format(media_type)?;
            let mut serializer = QueryResultsSerializer::from_format(format)
                .serialize_solutions_to_writer(Vec::new(), solutions.variables().into())
                .map_err(|error| error.to_string())?;
            for solution in solutions {
                let solution = solution.map_err(|error| error.to_string())?;
                serializer
                    .serialize(&solution)
                    .map_err(|error| error.to_string())?;
            }
            utf8(serializer.finish().map_err(|error| error.to_string())?)
        }
        QueryResults::Graph(triples) => {
            let format = RdfFormat::from_media_type(media_type)
                .ok_or_else(|| format!("Not supported RDF format media type: {media_type}"))?;
            let mut serializer = RdfSerializer::from_format(format).for_writer(Vec::new());
            for triple in triples {
                let triple = triple.map_err(|error| error.to_string())?;
                serializer
                    .serialize_triple(&triple)
                    .map_err(|error| error.to_string())?;
            }
            utf8(serializer.finish().map_err(|error| error.to_string())?)
        }
        QueryResults::Boolean(value) => {
            let format = results_format(media_type)?;
            utf8(
                QueryResultsSerializer::from_format(format)
                    .serialize_boolean_to_writer(Vec::new(), value)
                    .map_err(|error| error.to_string())?,
            )
        }
    }
}

fn results_format(media_type: &str) -> Result<QueryResultsFormat, String> {
    QueryResultsFormat::from_media_type(media_type).ok_or_else(|| {
        format!("Not supported SPARQL query results format media type: {media_type}")
    })
}

fn utf8(bytes: Vec<u8>) -> Result<String, String> {
    String::from_utf8(bytes).map_err(|error| error.to_string())
}

/// Runs a batch in this process on a fresh thread (a fresh `rand` thread generator), without the worker's isolation:
/// a stack overflow in the engine aborts the process. Tests and tools that control their queries use it.
pub fn run_in_process(nquads: &str, queries: &[Query], stack_bytes: usize) -> Vec<Outcome> {
    let seed = seed_hex(nquads);
    std::thread::scope(|scope| {
        std::thread::Builder::new()
            .name("erden-query".into())
            .stack_size(stack_bytes)
            .spawn_scoped(scope, || {
                let mut outcomes = Vec::with_capacity(queries.len());
                evaluate(&seed, nquads, queries, |event| match event {
                    Event::LoadFailed(message) => {
                        outcomes = queries
                            .iter()
                            .map(|_| Outcome::Unavailable(message.clone()))
                            .collect();
                    }
                    Event::Answer(outcome) => outcomes.push(outcome),
                });
                outcomes
            })
            .expect("a query thread")
            .join()
            .unwrap_or_else(|_| {
                queries
                    .iter()
                    .map(|_| Outcome::Unavailable("unreachable".into()))
                    .collect()
            })
    })
}
