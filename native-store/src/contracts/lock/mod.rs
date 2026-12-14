//! packages/contracts/src/lock: the erden.lock v1 model, its schema and truth rules, the canonical YAML codec and the
//! manifest dependency projection.

pub mod codec;
pub mod consistency;
pub mod model;
pub mod projection;
pub mod schema;
pub mod truth;

pub use codec::{
    decode_lockfile_value, parse_lockfile, parse_lockfile_text, render_lockfile,
    serialize_lockfile, serialize_lockfile_bytes,
};
pub use model::*;
pub use projection::{
    ProjectionInput, decode_projection_input, encode_manifest_dependency_projection,
    manifest_dependency_projection_sha256,
};
pub use schema::{decode_lock_package_node, decode_lock_toolchain};
pub use truth::assert_lockfile_truth;
