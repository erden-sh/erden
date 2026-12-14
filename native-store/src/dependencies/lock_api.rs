//! The lock codec entry points the resolver and the fixture registry use (packages/contracts/src/lock).

pub use crate::contracts::lock::projection::{
    ProjectionInput, manifest_dependency_projection_sha256,
};
pub use crate::contracts::lock::{
    decode_lock_package_node, decode_lock_toolchain, decode_lockfile_value, serialize_lockfile,
};
