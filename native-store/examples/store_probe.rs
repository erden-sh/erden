//! The Rust side of scripts/differential-fs.mjs: reads one JSON request on stdin, runs the operation on the real
//! filesystem and prints the result as the TypeScript's JSON shape (`{"ok": ...}` or `{"error": {code, message}}`).

use std::io::Read;

use erden_store::commit::{Committed, commit};
use erden_store::contracts::lock::LockToolchain;
use erden_store::store::StoreError;
use erden_store::store::error::Cause;
use erden_store::store::fsops::Ops;
use erden_store::store::marker::StoreProjectReferenceMarker;
use erden_store::store::object::inspect_store_index;
use serde_json::{Value, json};

/// The probe drives each operation the differential asks for: it has no hand-off to decide.
#[allow(clippy::disallowed_methods)]
const COMMITTED: Committed = commit();

fn error(error: &StoreError) -> Value {
    json!({ "error": { "code": error.code.as_str(), "message": error.message, "causes": causes(&error.causes) } })
}

/// The errors below a failure, `[code, message]` each; scripts/differential-fs.mjs compares what the CLI's
/// `causesBelow` keeps of them with what it keeps of the TypeScript's.
fn causes(causes: &[Cause]) -> Value {
    Value::Array(
        causes
            .iter()
            .map(|cause| json!([cause.code, cause.message]))
            .collect(),
    )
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
                .map(|(key, value)| (erden_store::yaml::Key::new(key), yaml_value(value)))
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

fn lock_toolchain_of(value: &Value) -> LockToolchain {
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
        toolchain: lock_toolchain_of(&request["toolchain"]),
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
    let op = request["op"].as_str().expect("op");
    let result = match op {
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
            match erden_store::store::prune::prune_store(&COMMITTED, &ops, &input, &mut effects) {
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
            &COMMITTED,
            &ops,
            str_of(&request, "storeRoot"),
            str_of(&request, "archiveSha256"),
            now_ms(),
        ) {
            Ok(value) => json!({ "ok": inspection(&value) }),
            Err(failure) => error(&failure),
        },
        "verifyLockAvailability" => match erden_store::store::txn::verify_lock_availability(
            &COMMITTED,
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
                match erden_store::store::put::put_package(&COMMITTED, &ops, input, &mut effects) {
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
                match erden_store::store::put::repair_package(&COMMITTED, &ops, input, &mut effects)
                {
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
            match erden_store::store::materialize::materialize(
                &COMMITTED,
                &ops,
                &input,
                &mut effects,
            ) {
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
                &COMMITTED,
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
        "inspectProjectLock" => {
            use erden_store::project_lock::{ProjectLockInspection, inspect_project_lock};
            let input = lock_input(&request);
            match inspect_project_lock(&input) {
                Ok(ProjectLockInspection::Missing) => {
                    json!({ "ok": { "status": "missing", "lock": null, "canonicalBytes": null, "reasons": [] } })
                }
                Ok(ProjectLockInspection::Available {
                    canonical_bytes, ..
                }) => json!({ "ok": {
                    "status": "available",
                    "canonicalBytes": String::from_utf8(canonical_bytes).expect("utf8"),
                    "reasons": [],
                }}),
                Ok(ProjectLockInspection::Stale {
                    canonical_bytes,
                    reasons,
                    ..
                }) => json!({ "ok": {
                    "status": "stale",
                    "canonicalBytes": String::from_utf8(canonical_bytes).expect("utf8"),
                    "reasons": reasons.iter().map(|reason| reason.as_str()).collect::<Vec<_>>(),
                }}),
                Err(failure) => {
                    json!({ "error": { "code": failure.code.as_str(), "message": failure.message } })
                }
            }
        }
        "writeProjectLock" => {
            use erden_store::project_lock::{WriteProjectLockInput, write_project_lock};
            let project = lock_input(&request);
            let lock = lock_of(&request);
            let token = request["token"].as_str().expect("token").to_owned();
            match write_project_lock(
                &COMMITTED,
                &WriteProjectLockInput { project, lock },
                &mut || token.clone(),
            ) {
                Ok(result) => json!({ "ok": {
                    "status": result.status(),
                    "cleanup": result.cleanup.as_str(),
                    "bytes": result.bytes,
                    "sha256": result.sha256,
                }}),
                Err(failure) => {
                    json!({ "error": { "code": failure.code.as_str(), "message": failure.message } })
                }
            }
        }
        "inspectDependencyState" => {
            use erden_store::project_dependency_state::{
                InspectStateInput, inspect_project_dependency_state,
            };
            use erden_store::project_lock::ProjectLockInspection;
            let input = InspectStateInput {
                from: request
                    .get("from")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
                explicit_path: request
                    .get("explicitPath")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
                cwd: request["cwd"].as_str().expect("cwd").to_owned(),
                toolchain: toolchain_of(&request),
                tools_version: None,
            };
            match inspect_project_dependency_state(&input) {
                Ok(inspection) => {
                    let (status, reasons) = match &inspection.lock_inspection {
                        ProjectLockInspection::Missing => ("missing", Vec::new()),
                        ProjectLockInspection::Available { .. } => ("available", Vec::new()),
                        ProjectLockInspection::Stale { reasons, .. } => (
                            "stale",
                            reasons.iter().map(|reason| reason.as_str()).collect(),
                        ),
                    };
                    json!({ "ok": {
                        "filePath": inspection.project.file_path,
                        "projectRoot": inspection.project.project_root,
                        "canonicalIri": inspection.project.manifest.canonical_iri,
                        "alias": inspection.project.manifest.alias,
                        "manifestBytes": String::from_utf8_lossy(&inspection.manifest_bytes),
                        "lockStatus": status,
                        "reasons": reasons,
                    }})
                }
                Err(failure) => {
                    json!({ "error": { "code": failure.code.as_str(), "message": failure.message, "causes": causes(&failure.causes) } })
                }
            }
        }
        "storeStatus" | "storePrune" => {
            use erden_store::project_dependency_state::NodeStateInspector;
            use erden_store::store_maintenance::{
                PruneMode, StoreMaintenanceRuntime, encode_store_prune_report,
                encode_store_status_report, render_store_maintenance_error,
                render_store_prune_report, render_store_status_report, store_prune, store_status,
            };
            let store_root = request["storeRoot"].as_str().expect("storeRoot").to_owned();
            let toolchain = toolchain_of(&request);
            let token = request["token"]
                .as_str()
                .unwrap_or("tttttttttttttttt")
                .to_owned();
            let now = request["nowMs"].as_i64().unwrap_or(0) as i128;
            let root_fn = move || Some(store_root.clone());
            let toolchain_fn = move || Some(toolchain.clone());
            let now_fn = move || now;
            let mut token_fn = move || token.clone();
            let mut runtime = StoreMaintenanceRuntime {
                default_store_root: &root_fn,
                current_toolchain: &toolchain_fn,
                ops: Ops::default(),
                token: &mut token_fn,
                now_ms: &now_fn,
            };
            let states = NodeStateInspector {
                cwd: request["cwd"].as_str().expect("cwd").to_owned(),
                tools_version: None,
            };
            if op == "storeStatus" {
                match store_status(&states, &runtime) {
                    Ok(report) => json!({ "ok": {
                        "json": encode_store_status_report(&report),
                        "text": render_store_status_report(&report),
                    }}),
                    Err(error) => json!({ "error": {
                        "code": error.code.as_str(),
                        "message": error.message,
                        "text": render_store_maintenance_error(&error),
                        "causes": causes(&error.causes),
                    }}),
                }
            } else {
                match store_prune(
                    &states,
                    &mut runtime,
                    if request["dryRun"].as_bool().unwrap_or(false) {
                        PruneMode::DryRun
                    } else {
                        PruneMode::Prune(&COMMITTED)
                    },
                ) {
                    Ok(report) => json!({ "ok": {
                        "json": encode_store_prune_report(&report),
                        "text": render_store_prune_report(&report),
                    }}),
                    Err(error) => json!({ "error": {
                        "code": error.code.as_str(),
                        "message": error.message,
                        "text": render_store_maintenance_error(&error),
                        "causes": causes(&error.causes),
                    }}),
                }
            }
        }
        "projectPath" => {
            use erden_store::project_path::{
                ProjectPathOptions, encode_project_path_report, project_path,
                render_project_path_error, render_project_path_report,
            };
            let toolchain = toolchain_of(&request);
            let options = ProjectPathOptions {
                identifier: request["identifier"]
                    .as_str()
                    .expect("identifier")
                    .to_owned(),
                from: request
                    .get("from")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
                manifest_path: request
                    .get("manifestPath")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
                cwd: request["cwd"].as_str().expect("cwd").to_owned(),
                tools_version: None,
            };
            match project_path(&options, &move || Some(toolchain.clone()), &ops) {
                Ok(report) => json!({ "ok": {
                    "json": encode_project_path_report(&report),
                    "text": render_project_path_report(&report),
                }}),
                Err(failure) => json!({ "error": {
                    "code": failure.code.as_str(),
                    "message": failure.message,
                    "text": render_project_path_error(&failure),
                }}),
            }
        }
        "writeDependencyState" | "recoverDependencyState" => {
            use erden_store::project_dependency_state::write::{
                ManifestWrite, RecoverStateInput, WriteStateInput,
                recover_project_dependency_state, write_project_dependency_state,
            };
            use erden_store::project_dependency_state::{
                InspectStateInput, inspect_project_dependency_state,
            };
            let cwd = request["cwd"].as_str().expect("cwd").to_owned();
            let from = request
                .get("from")
                .and_then(Value::as_str)
                .map(str::to_owned);
            let explicit_path = request
                .get("explicitPath")
                .and_then(Value::as_str)
                .map(str::to_owned);
            let outcome = if op == "recoverDependencyState" {
                recover_project_dependency_state(
                    &COMMITTED,
                    &RecoverStateInput {
                        from,
                        explicit_path,
                        project_root: request
                            .get("projectRoot")
                            .and_then(Value::as_str)
                            .map(str::to_owned),
                        cwd,
                        toolchain: toolchain_of(&request),
                        tools_version: None,
                    },
                )
                .map(|state| state_summary(&state))
            } else {
                inspect_project_dependency_state(&InspectStateInput {
                    from,
                    explicit_path,
                    cwd: cwd.clone(),
                    toolchain: toolchain_of(&request),
                    tools_version: None,
                })
                .and_then(|inspection| {
                    if let Some(after) = request.get("afterInspect") {
                        // The differential's own fixture change between the inspection and the write.
                        #[allow(clippy::disallowed_methods)]
                        std::fs::write(
                            after["path"].as_str().expect("path"),
                            after["text"].as_str().expect("text"),
                        )
                        .expect("afterInspect write");
                    }
                    let manifest = match request.get("manifestText").and_then(Value::as_str) {
                        None => ManifestWrite::Preserve,
                        Some(text) => ManifestWrite::Replace(Box::new(
                            erden_store::contracts::manifest::parse_manifest_text(
                                "/var/empty/erden.config.json",
                                text,
                                &cwd,
                                None,
                            )
                            .expect("replacement manifest")
                            .manifest,
                        )),
                    };
                    let token = request["token"].as_str().expect("token").to_owned();
                    write_project_dependency_state(
                        &COMMITTED,
                        &WriteStateInput {
                            revision: &inspection.revision,
                            manifest,
                            lock: lock_of(&request),
                        },
                        &mut || token.clone(),
                    )
                })
                .map(|result| {
                    json!({
                        "status": result.status,
                        "cleanup": "clean",
                        "manifest": {
                            "status": result.manifest.status,
                            "byteSize": result.manifest.byte_size,
                            "sha256": result.manifest.sha256,
                        },
                        "lock": {
                            "status": result.lock.status,
                            "byteSize": result.lock.byte_size,
                            "sha256": result.lock.sha256,
                        },
                        "state": state_summary(&result.state),
                    })
                })
            };
            match outcome {
                Ok(value) => json!({ "ok": value }),
                Err(failure) => {
                    json!({ "error": { "code": failure.code.as_str(), "message": failure.message, "causes": causes(&failure.causes) } })
                }
            }
        }
        "installProject" | "addDependency" | "removeDependency" | "updateDependencies" => {
            install_environment(&request)
        }
        other => panic!("unknown op {other}"),
    };
    println!("{result}");
}

#[cfg(unix)]
fn lock_input(request: &Value) -> erden_store::project_lock::InspectProjectLockInput {
    use erden_store::contracts::lock::consistency::ManifestLockProjection;
    let manifest = &request["manifest"];
    erden_store::project_lock::InspectProjectLockInput {
        project_root: request["projectRoot"]
            .as_str()
            .expect("projectRoot")
            .to_owned(),
        manifest: ManifestLockProjection {
            canonical_iri: manifest["canonicalIri"].as_str().expect("iri").to_owned(),
            alias: manifest["alias"].as_str().expect("alias").to_owned(),
            registry: manifest
                .get("registry")
                .and_then(Value::as_str)
                .map(str::to_owned),
            dependencies: manifest["dependencies"]
                .as_object()
                .expect("dependencies")
                .iter()
                .map(|(key, value)| (key.clone(), value.as_str().expect("range").to_owned()))
                .collect(),
        },
        toolchain: toolchain_of(request),
    }
}

#[cfg(unix)]
fn toolchain_of(request: &Value) -> LockToolchain {
    use erden_store::contracts::lock::LockToolRequirement;
    let tool = |key: &str| LockToolRequirement {
        version: request["toolchain"][key]["version"]
            .as_str()
            .expect("version")
            .to_owned(),
        sha256: request["toolchain"][key]["sha256"]
            .as_str()
            .expect("sha256")
            .to_owned(),
    };
    LockToolchain {
        validator: tool("validator"),
        reasoner: tool("reasoner"),
    }
}

#[cfg(unix)]
fn state_summary(inspection: &erden_store::project_dependency_state::StateInspection) -> Value {
    use erden_store::project_lock::ProjectLockInspection;
    let (status, reasons) = match &inspection.lock_inspection {
        ProjectLockInspection::Missing => ("missing", Vec::new()),
        ProjectLockInspection::Available { .. } => ("available", Vec::new()),
        ProjectLockInspection::Stale { reasons, .. } => (
            "stale",
            reasons.iter().map(|reason| reason.as_str()).collect(),
        ),
    };
    json!({
        "filePath": inspection.project.file_path,
        "projectRoot": inspection.project.project_root,
        "canonicalIri": inspection.project.manifest.canonical_iri,
        "alias": inspection.project.manifest.alias,
        "manifestBytes": String::from_utf8_lossy(&inspection.manifest_bytes),
        "lockStatus": status,
        "reasons": reasons,
    })
}

/// Drives install, add, remove and update against a fixture registry (or the unavailable one).
fn install_environment(request: &Value) -> Value {
    use erden_store::dependencies::registry::{
        CatalogAliasResolution, FixtureDependencyRegistry, FixtureRegistryInput,
        FixtureRegistryPackage, UnavailableDependencyRegistry,
    };
    use erden_store::dependencies::resolver::RegistrySource;
    use erden_store::project_dependencies::{
        DependencyOptions, add_project_dependency, encode_dependencies_report,
        encode_update_report, remove_project_dependency, render_dependencies_error,
        render_dependencies_report, render_update_error, render_update_report,
        update_project_dependencies,
    };
    use erden_store::project_install::{
        InstallOptions, InstallRegistry, InstallRuntime, encode_install_report, install_project,
        node_transaction_residue, render_install_error, render_install_report,
    };
    let text = |value: &Value, key: &str| value[key].as_str().expect(key).to_owned();
    let optional = |key: &str| request.get(key).and_then(Value::as_str).map(str::to_owned);
    let fixture = request
        .get("registry")
        .filter(|value| !value.is_null())
        .map(|registry| {
            FixtureDependencyRegistry::new(FixtureRegistryInput {
                registry_origin: text(registry, "registryOrigin"),
                aliases: registry["aliases"]
                    .as_array()
                    .expect("aliases")
                    .iter()
                    .map(|item| CatalogAliasResolution {
                        alias: text(item, "alias"),
                        canonical_iri: text(item, "canonicalIri"),
                    })
                    .collect(),
                packages: registry["packages"]
                    .as_array()
                    .expect("packages")
                    .iter()
                    .map(|item| FixtureRegistryPackage {
                        canonical_iri: text(item, "canonicalIri"),
                        version: text(item, "version"),
                        archive_sha256: text(item, "archiveSha256"),
                        manifest:
                            erden_package_format::manifest::decode_canonical_package_manifest(
                                text(item, "manifestText").as_bytes(),
                            )
                            .expect("fixture manifest"),
                        archive: unhex(&text(item, "archive")),
                    })
                    .collect(),
            })
            .expect("fixture registry")
        });
    let unavailable_registry = UnavailableDependencyRegistry;
    let registry = match &fixture {
        Some(fixture) => InstallRegistry {
            source: RegistrySource::LegacyCatalog(fixture),
            archives: fixture,
        },
        None => InstallRegistry {
            source: RegistrySource::LegacyCatalog(&unavailable_registry),
            archives: &unavailable_registry,
        },
    };
    let cwd = text(request, "cwd");
    let store_root = text(request, "storeRoot");
    let toolchain = toolchain_of(request);
    let token = text(request, "token");
    let state_token = token.clone();
    let root_fn = move || Some(store_root.clone());
    let toolchain_fn = move || Some(toolchain.clone());
    let residue_cwd = cwd.clone();
    let residue_fn = move |from: Option<&str>, manifest_path: Option<&str>| {
        node_transaction_residue(&residue_cwd, from, manifest_path)
    };
    let mut token_fn = move || token.clone();
    let mut state_token_fn = move || state_token.clone();
    let mut runtime = InstallRuntime {
        cwd,
        tools_version: None,
        default_store_root: &root_fn,
        current_toolchain: &toolchain_fn,
        ops: Ops::default(),
        token: &mut token_fn,
        state_token: &mut state_token_fn,
        now_ms: &now_ms,
        transaction_residue: Some(&residue_fn),
    };
    let dependency_options = DependencyOptions {
        identifier: optional("identifier"),
        range: optional("range"),
        from: optional("from"),
        manifest_path: optional("manifestPath"),
        store_root: None,
    };
    let failure = |code: &str, message: &str, text: String, below: &[Cause]| json!({ "error": { "code": code, "message": message, "text": text, "causes": causes(below) } });
    match request["op"].as_str().expect("op") {
        "installProject" => {
            let options = InstallOptions {
                from: optional("from"),
                manifest_path: optional("manifestPath"),
                store_root: None,
                offline: request["offline"].as_bool().unwrap_or(false),
                frozen_lockfile: request["frozenLockfile"].as_bool().unwrap_or(false),
            };
            match install_project(&COMMITTED, &options, &registry, &mut runtime) {
                Ok(report) => {
                    json!({ "ok": { "json": encode_install_report(&report), "text": render_install_report(&report) } })
                }
                Err(error) => failure(
                    error.code.as_str(),
                    &error.message,
                    render_install_error(&error),
                    &error.causes,
                ),
            }
        }
        "updateDependencies" => {
            match update_project_dependencies(
                &COMMITTED,
                &dependency_options,
                &registry,
                &mut runtime,
            ) {
                Ok(report) => {
                    json!({ "ok": { "json": encode_update_report(&report), "text": render_update_report(&report) } })
                }
                Err(error) => failure(
                    error.code.as_str(),
                    &error.message,
                    render_update_error(&error),
                    &error.causes,
                ),
            }
        }
        op => {
            let result = if op == "addDependency" {
                add_project_dependency(&COMMITTED, &dependency_options, &registry, &mut runtime)
            } else {
                remove_project_dependency(&COMMITTED, &dependency_options, &registry, &mut runtime)
            };
            match result {
                Ok(report) => {
                    json!({ "ok": { "json": encode_dependencies_report(&report), "text": render_dependencies_report(&report) } })
                }
                Err(error) => failure(
                    error.code.as_str(),
                    &error.message,
                    render_dependencies_error(&error),
                    &error.causes,
                ),
            }
        }
    }
}
