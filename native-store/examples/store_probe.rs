//! The Rust side of scripts/differential-fs.mjs: reads one JSON request on stdin, runs the operation on the real
//! filesystem and prints the result as the TypeScript's JSON shape (`{"ok": ...}` or `{"error": {code, message}}`).

use std::io::Read;

use erden_store::contracts::lock::LockToolchain;
use erden_store::store::StoreError;
use erden_store::store::fsops::Ops;
use erden_store::store::marker::StoreProjectReferenceMarker;
use erden_store::store::object::inspect_store_index;
use serde_json::{Value, json};

fn error(error: &StoreError) -> Value {
    json!({ "error": { "code": error.code.as_str(), "message": error.message } })
}

fn toolchain(toolchain: &LockToolchain) -> Value {
    json!({
        "validator": { "version": toolchain.validator.version, "sha256": toolchain.validator.sha256 },
        "reasoner": { "version": toolchain.reasoner.version, "sha256": toolchain.reasoner.sha256 },
    })
}

fn generation(marker: &StoreProjectReferenceMarker, generation_sha256: &str, root_status: &str) -> Value {
    json!({
        "registrationId": marker.registration_id,
        "generationSha256": generation_sha256,
        "previous": marker.previous.as_ref().map(|key| json!({
            "registrationId": key.registration_id,
            "generationSha256": key.generation_sha256,
        })),
        "projectRoot": marker.project_root,
        "manifestPath": marker.manifest_path,
        "project": { "canonicalIri": marker.project.canonical_iri, "alias": marker.project.alias },
        "manifestSha256": marker.manifest_sha256,
        "lockSha256": marker.lock_sha256,
        "manifestDependencySha256": marker.manifest_dependency_sha256,
        "toolchain": toolchain(&marker.toolchain),
        "archiveSha256s": marker.archive_sha256s,
        "rootStatus": root_status,
    })
}

fn main() {
    let mut input = String::new();
    std::io::stdin().read_to_string(&mut input).expect("stdin");
    let request: Value = serde_json::from_str(&input).expect("request JSON");
    let ops = Ops::default();
    let result = match request["op"].as_str().expect("op") {
        "inspectStoreIndex" => {
            let decode_admin = |bytes: &[u8]| erden_store::store::admin::decode_store_admin_marker(bytes).map(|_| ());
            match inspect_store_index(&ops, request["storeRoot"].as_str().expect("storeRoot"), &decode_admin) {
                Ok(index) => json!({ "ok": {
                    "store": index.store,
                    "transaction": index.transaction,
                    "registrations": index.registrations.iter()
                        .map(|item| generation(&item.marker, &item.generation_sha256, item.root_status))
                        .collect::<Vec<_>>(),
                    "corruptRegistrationIds": index.corrupt_registration_ids,
                    "busyRegistrationIds": index.busy_registration_ids,
                    "objects": index.objects.iter().map(|object| json!({
                        "archiveSha256": object.archive_sha256,
                        "status": object.status,
                        "archiveByteSize": object.archive_byte_size,
                        "logicalByteSize": object.logical_byte_size,
                    })).collect::<Vec<_>>(),
                }}),
                Err(failure) => error(&failure),
            }
        }
        other => panic!("unknown op {other}"),
    };
    println!("{result}");
}
