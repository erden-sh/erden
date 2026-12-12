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

fn generation(
    marker: &StoreProjectReferenceMarker,
    generation_sha256: &str,
    root_status: &str,
) -> Value {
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

fn yaml_value(value: &Value) -> erden_store::yaml::Value {
    use erden_store::yaml::Value as Yaml;
    match value {
        Value::Null => Yaml::Null,
        Value::Bool(flag) => Yaml::Bool(*flag),
        Value::Number(number) => Yaml::Number(number.as_f64().expect("number")),
        Value::String(text) => Yaml::String(text.clone()),
        Value::Array(items) => Yaml::Seq(items.iter().map(yaml_value).collect()),
        Value::Object(entries) => Yaml::Map(
            entries
                .iter()
                .map(|(key, value)| (key.clone(), yaml_value(value)))
                .collect(),
        ),
    }
}

fn lock_of(request: &Value) -> erden_store::contracts::lock::LockfileV1 {
    erden_store::contracts::lock::schema::decode_lockfile_structure(&yaml_value(&request["lock"]))
        .expect("a valid lock")
}

fn str_of<'a>(value: &'a Value, key: &str) -> &'a str {
    value[key]
        .as_str()
        .unwrap_or_else(|| panic!("{key} must be a string"))
}

fn tool_of(value: &Value) -> erden_store::contracts::lock::LockToolRequirement {
    erden_store::contracts::lock::LockToolRequirement {
        version: str_of(value, "version").to_owned(),
        sha256: str_of(value, "sha256").to_owned(),
    }
}

fn toolchain_of(value: &Value) -> LockToolchain {
    LockToolchain {
        validator: tool_of(&value["validator"]),
        reasoner: tool_of(&value["reasoner"]),
    }
}

fn node_of(value: &Value) -> erden_store::contracts::lock::LockPackageNode {
    erden_store::contracts::lock::LockPackageNode {
        canonical_iri: str_of(value, "canonicalIri").to_owned(),
        version: str_of(value, "version").to_owned(),
        archive_sha256: str_of(value, "archiveSha256").to_owned(),
        dependencies: value["dependencies"]
            .as_array()
            .expect("dependencies")
            .iter()
            .map(|edge| erden_store::contracts::lock::LockPackageEdge {
                requested: str_of(edge, "requested").to_owned(),
                canonical_iri: str_of(edge, "canonicalIri").to_owned(),
                version: str_of(edge, "version").to_owned(),
                archive_sha256: str_of(edge, "archiveSha256").to_owned(),
            })
            .collect(),
    }
}

fn unhex(text: &str) -> Vec<u8> {
    (0..text.len())
        .step_by(2)
        .map(|index| u8::from_str_radix(&text[index..index + 2], 16).expect("hex"))
        .collect()
}

/// `archiveHex` as one byte array, or `archivePath` streamed in 64 KiB chunks.
fn archive_of(request: &Value) -> erden_store::store::put::ArchiveSource {
    use erden_store::store::put::ArchiveSource;
    if let Some(path) = request["archivePath"].as_str() {
        let bytes = std::fs::read(path).expect("archive file");
        let chunks: Vec<_> = bytes
            .chunks(64 * 1024)
            .map(|chunk| Ok(chunk.to_vec()))
            .collect();
        return ArchiveSource::Chunks(Box::new(chunks.into_iter()));
    }
    ArchiveSource::Bytes(unhex(str_of(request, "archiveHex")))
}

fn put_input_of(request: &Value) -> erden_store::store::put::PutPackageInput {
    erden_store::store::put::PutPackageInput {
        store_root: str_of(request, "storeRoot").to_owned(),
        expected: node_of(&request["expected"]),
        toolchain: toolchain_of(&request["toolchain"]),
        archive: archive_of(request),
    }
}

fn now_ms() -> i128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock")
        .as_millis() as i128
}

fn inspection(value: &erden_store::store::txn::PackageInspection) -> Value {
    json!({
        "status": value.status,
        "archiveSha256": value.archive_sha256,
        "canonicalIri": value.canonical_iri,
        "version": value.version,
        "fileCount": value.file_count,
    })
}

fn main() {
    let mut input = String::new();
    std::io::stdin().read_to_string(&mut input).expect("stdin");
    let request: Value = serde_json::from_str(&input).expect("request JSON");
    let ops = Ops::default();
    let result = match request["op"].as_str().expect("op") {
        "inspectStoreIndex" => {
            let decode_admin = |bytes: &[u8]| {
                erden_store::store::admin::decode_store_admin_marker(bytes).map(|_| ())
            };
            match inspect_store_index(
                &ops,
                request["storeRoot"].as_str().expect("storeRoot"),
                &decode_admin,
            ) {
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
        "pruneStore" => {
            let input = erden_store::store::prune::PruneStoreInput {
                store_root: request["storeRoot"].as_str().expect("storeRoot").to_owned(),
                registration_generations: request["registrationGenerations"]
                    .as_array()
                    .expect("registrationGenerations")
                    .iter()
                    .map(|key| {
                        (
                            key["registrationId"]
                                .as_str()
                                .expect("registrationId")
                                .to_owned(),
                            key["generationSha256"]
                                .as_str()
                                .expect("generationSha256")
                                .to_owned(),
                        )
                    })
                    .collect(),
                archive_sha256s: request["archiveSha256s"]
                    .as_array()
                    .expect("archiveSha256s")
                    .iter()
                    .map(|digest| digest.as_str().expect("digest").to_owned())
                    .collect(),
            };
            let token = request["token"].as_str().expect("token").to_owned();
            let mut next_token = || token.clone();
            let now_ms = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_millis() as i128;
            let mut effects = erden_store::store::prune::Effects {
                token: &mut next_token,
                now_ms,
            };
            match erden_store::store::prune::prune_store(&ops, &input, &mut effects) {
                Ok(result) => {
                    let text = erden_store::store::prune::prune_result_json(&result).stringify();
                    json!({ "ok": serde_json::from_str::<Value>(&text).expect("result JSON") })
                }
                Err(failure) => error(&failure),
            }
        }
        "inspectInstall" => {
            let project_root = request["projectRoot"].as_str().expect("projectRoot");
            match erden_store::store::install::inspect_install(
                &ops,
                project_root,
                &lock_of(&request),
            ) {
                Ok(inspection) => json!({ "ok": {
                    "status": inspection.status,
                    "manifestDependencySha256": inspection.manifest_dependency_sha256,
                    "packages": inspection.packages,
                }}),
                Err(failure) => error(&failure),
            }
        }
        "pathForLayer" => {
            let project_root = request["projectRoot"].as_str().expect("projectRoot");
            let identifier = request["identifier"].as_str().expect("identifier");
            match erden_store::store::install::path_for_layer(
                &ops,
                project_root,
                &lock_of(&request),
                identifier,
            ) {
                Ok(layer) => json!({ "ok": {
                    "identifier": layer.identifier,
                    "canonicalIri": layer.canonical_iri,
                    "version": layer.version,
                    "archiveSha256": layer.archive_sha256,
                    "path": layer.path,
                }}),
                Err(failure) => error(&failure),
            }
        }
        "resolveInstalledClosure" => {
            let project_root = request["projectRoot"].as_str().expect("projectRoot");
            match erden_store::store::install::resolve_installed_closure(
                &ops,
                project_root,
                &lock_of(&request),
            ) {
                Ok(closure) => {
                    let reads: Vec<Value> = request["reads"]
                        .as_array()
                        .expect("reads")
                        .iter()
                        .map(|read| {
                            let canonical_iri =
                                read["canonicalIri"].as_str().expect("canonicalIri");
                            let path = read["path"].as_str().expect("path");
                            match closure.read_file(&ops, canonical_iri, path) {
                                Ok(file) => json!({ "ok": {
                                    "path": file.file.path,
                                    "byteSize": file.file.byte_size,
                                    "sha256": file.file.sha256,
                                    "logicalMode": file.file.logical_mode,
                                    "bytesSha256": erden_store::js::sha256_hex(&file.bytes),
                                }}),
                                Err(failure) => error(&failure),
                            }
                        })
                        .collect();
                    json!({ "ok": {
                        "lockSha256": closure.lock_sha256,
                        "manifestDependencySha256": closure.manifest_dependency_sha256,
                        "toolchain": toolchain(&closure.toolchain),
                        "layers": closure.layers.iter().map(|layer| json!({
                            "canonicalIri": layer.canonical_iri,
                            "version": layer.version,
                            "archiveSha256": layer.archive_sha256,
                            "identifiers": layer.identifiers,
                            "root": layer.root,
                            "files": layer.files.iter().map(|file| json!({
                                "path": file.path,
                                "byteSize": file.byte_size,
                                "sha256": file.sha256,
                                "logicalMode": file.logical_mode,
                            })).collect::<Vec<_>>(),
                        })).collect::<Vec<_>>(),
                    }, "reads": reads })
                }
                Err(failure) => error(&failure),
            }
        }
        "inspectPackage" => match erden_store::store::txn::inspect_package(
            &ops,
            str_of(&request, "storeRoot"),
            str_of(&request, "archiveSha256"),
            now_ms(),
        ) {
            Ok(value) => json!({ "ok": inspection(&value) }),
            Err(failure) => error(&failure),
        },
        "verifyLockAvailability" => match erden_store::store::txn::verify_lock_availability(
            &ops,
            str_of(&request, "storeRoot"),
            &lock_of(&request),
            now_ms(),
        ) {
            Ok(value) => json!({ "ok": {
                "status": value.status,
                "packages": value.packages,
                "missing": value.missing,
                "corrupt": value.corrupt,
                "busy": value.busy,
            }}),
            Err(failure) => error(&failure),
        },
        "put" | "repair" => {
            let token = str_of(&request, "token").to_owned();
            let mut next_token = || token.clone();
            let mut effects = erden_store::store::prune::Effects {
                token: &mut next_token,
                now_ms: now_ms(),
            };
            let input = put_input_of(&request);
            if request["op"] == "put" {
                match erden_store::store::put::put_package(&ops, input, &mut effects) {
                    Ok(value) => json!({ "ok": {
                        "status": value.status,
                        "archiveSha256": value.archive_sha256,
                        "canonicalIri": value.canonical_iri,
                        "version": value.version,
                        "fileCount": value.file_count,
                    }}),
                    Err(failure) => error(&failure),
                }
            } else {
                match erden_store::store::put::repair_package(&ops, input, &mut effects) {
                    Ok(value) => json!({ "ok": {
                        "status": value.status,
                        "cleanup": value.cleanup,
                        "archiveSha256": value.archive_sha256,
                        "canonicalIri": value.canonical_iri,
                        "version": value.version,
                        "fileCount": value.file_count,
                    }}),
                    Err(failure) => error(&failure),
                }
            }
        }
        "materialize" => {
            let token = str_of(&request, "token").to_owned();
            let mut next_token = || token.clone();
            let mut effects = erden_store::store::prune::Effects {
                token: &mut next_token,
                now_ms: now_ms(),
            };
            let input = erden_store::store::materialize::MaterializeLockInput {
                store_root: str_of(&request, "storeRoot").to_owned(),
                project_root: str_of(&request, "projectRoot").to_owned(),
                lock: lock_of(&request),
            };
            match erden_store::store::materialize::materialize(&ops, &input, &mut effects) {
                Ok(value) => json!({ "ok": {
                    "status": value.status,
                    "cleanup": value.cleanup,
                    "manifestDependencySha256": value.manifest_dependency_sha256,
                    "packages": value.packages,
                    "strategies": {
                        "clone": value.strategies.clone,
                        "hardlink": value.strategies.hardlink,
                        "copy": value.strategies.copy,
                    },
                }}),
                Err(failure) => error(&failure),
            }
        }
        "refreshProjectReference" => {
            let token = str_of(&request, "token").to_owned();
            let mut next_token = || token.clone();
            let mut effects = erden_store::store::prune::Effects {
                token: &mut next_token,
                now_ms: now_ms(),
            };
            let input = erden_store::store::reference::RefreshProjectReferenceInput {
                store_root: str_of(&request, "storeRoot").to_owned(),
                project_root: str_of(&request, "projectRoot").to_owned(),
                manifest_path: str_of(&request, "manifestPath").to_owned(),
                manifest_sha256: str_of(&request, "manifestSha256").to_owned(),
                lock: lock_of(&request),
            };
            match erden_store::store::reference::refresh_project_reference(
                &ops,
                &input,
                &mut effects,
            ) {
                Ok(value) => json!({ "ok": {
                    "status": value.status,
                    "registrationId": value.registration_id,
                    "generationSha256": value.generation_sha256,
                    "lockSha256": value.lock_sha256,
                    "packages": value.packages,
                }}),
                Err(failure) => error(&failure),
            }
        }
        other => panic!("unknown op {other}"),
    };
    println!("{result}");
}
