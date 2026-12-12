//! The lock codec entry points the resolver and the fixture registry use (packages/contracts/src/lock).
//!
//! TEMPORARY: these stand-ins fail loudly until the lock codec of rust/store is merged; they are then replaced by
//! re-exports of `crate::contracts::lock`.

pub use crate::contracts::lock::LockfileError;
use crate::contracts::lock::{LockPackageNode, LockToolchain, LockfileV1};

pub struct ProjectionInput {
    pub canonical_iri: String,
    pub alias: String,
    pub registry_origin: Option<String>,
    pub dependencies: Vec<(String, String)>,
}

pub fn manifest_dependency_projection_sha256(
    input: &ProjectionInput,
) -> Result<String, LockfileError> {
    let _ = (
        &input.canonical_iri,
        &input.alias,
        &input.registry_origin,
        &input.dependencies,
    );
    todo!("lock codec")
}

pub fn decode_lockfile_value(_: LockfileV1) -> Result<LockfileV1, LockfileError> {
    todo!("lock codec")
}

pub fn serialize_lockfile(_: &LockfileV1) -> Result<String, LockfileError> {
    todo!("lock codec")
}

pub fn decode_lock_toolchain(_: &LockToolchain) -> Result<(), LockfileError> {
    todo!("lock codec")
}

pub fn decode_lock_package_node(_: &LockPackageNode) -> Result<(), LockfileError> {
    todo!("lock codec")
}
