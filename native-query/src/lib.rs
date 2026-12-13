//! Erden's local SPARQL query engine in Rust: the Oxigraph 0.5.9 the Node.js CLI pins (as the npm WebAssembly build
//! configures it: RDF 1.2, the GeoSPARQL functions, `NOW()` from a millisecond clock, blank-node identifiers from the
//! dataset's seeded entropy), run in a worker process with the Node.js worker's timeout and trap semantics, and the
//! asserted dataset of a project's own sources, assembled to the same N-Quads bytes.

// Without this cfg getrandom silently takes OS entropy, and blank-node labels stop matching the Node.js CLI.
#[cfg(not(getrandom_backend = "custom"))]
compile_error!(
    "build with RUSTFLAGS --cfg getrandom_backend=\"custom\" (native-query/.cargo/config.toml sets it for this crate; native-cli's builds pass it in RUSTFLAGS, as scripts/gate.mjs and release/build-front.mjs do)"
);

pub mod clock;
pub mod dataset;
pub mod engine;
pub mod entropy;
pub mod guarded;
#[doc(hidden)]
pub mod harness;
pub mod js_json;
pub mod js_string;
pub mod local;
pub mod questions;
pub mod release_query;
pub mod scan;
pub mod worker;

pub use engine::{Format, Outcome, Query};
