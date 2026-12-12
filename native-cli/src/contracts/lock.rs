//! erden.lock, as packages/contracts serializes it (`serializeLockfile`): for now the lock of a project without
//! dependencies, the one lock the front holds a project to.

use sha2::{Digest, Sha256};

use crate::contracts::manifest::Identity;
use crate::generated::lock::EMPTY_LOCK_TAIL;
use crate::hex;
use crate::output::json_string;

/// The canonical erden.lock of a project without dependencies, as `erden install` writes it for this toolchain. A
/// lock with these exact bytes is canonical and current; any other lock goes to the Node.js CLI.
pub fn empty_lock(identity: &Identity) -> Vec<u8> {
    let canonical_iri = json_string(&identity.canonical_iri);
    let alias = json_string(&identity.alias);
    let projection = format!(
        "{{\"canonicalIri\":{canonical_iri},\"alias\":{alias},\"registryOrigin\":null,\"dependencies\":[]}}\n"
    );
    let digest = hex(&Sha256::digest(projection.as_bytes()));
    format!(
        "lockfileVersion: 1\nregistryOrigin: null\nmanifestDependencySha256: \"{digest}\"\nroot:\n  canonicalIri: {canonical_iri}\n  alias: {alias}\n{EMPTY_LOCK_TAIL}"
    )
    .into_bytes()
}
