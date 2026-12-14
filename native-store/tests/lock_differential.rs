//! Differential test of the erden.lock codec, the dependency projection and the store path rules: replays
//! `tests/goldens/{lock-parse,lock-serialize,lock-projection,lock-consistency,store-path}.jsonl` (captured from the TypeScript by `scripts/capture-goldens.mjs`) and reports
//! every mismatch at once.

use std::path::Path;

use erden_store::contracts::lock::consistency::{
    ManifestLockProjection, check_lock_consistency, make_empty_lockfile,
};
use erden_store::contracts::lock::schema::decode_lockfile_structure;
use erden_store::contracts::lock::{
    LockToolRequirement, LockToolchain, LockfileError, ProjectionInput,
    encode_manifest_dependency_projection, manifest_dependency_projection_sha256, parse_lockfile,
    serialize_lockfile,
};
use erden_store::store::{StoreEnvironment, resolve_default_store_root};
use erden_store::store_path::{
    encode_store_path_report, render_store_path_error, render_store_path_report, store_path,
};
use erden_store::yaml::Value as YamlValue;
use serde_json::{Value, json};

fn goldens(name: &str) -> Vec<Value> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/goldens")
        .join(name);
    std::fs::read_to_string(path)
        .expect("golden file")
        .lines()
        .map(|line| serde_json::from_str(line).expect("golden JSON line"))
        .collect()
}

fn unhex(text: &str) -> Vec<u8> {
    (0..text.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&text[i..i + 2], 16).expect("hex"))
        .collect()
}

fn lock_error(error: &LockfileError) -> Value {
    json!({ "error": { "code": error.code.as_str(), "message": error.message } })
}

fn to_yaml_value(value: &Value) -> YamlValue {
    match value {
        Value::Null => YamlValue::Null,
        Value::Bool(flag) => YamlValue::Bool(*flag),
        Value::Number(number) => YamlValue::Number(number.as_f64().expect("number")),
        Value::String(text) => YamlValue::String(text.clone()),
        Value::Array(items) => YamlValue::Seq(items.iter().map(to_yaml_value).collect()),
        Value::Object(entries) => YamlValue::Map(
            entries
                .iter()
                .map(|(key, value)| (erden_store::yaml::Key::new(key), to_yaml_value(value)))
                .collect(),
        ),
    }
}

fn report(failures: &[String], total: usize, label: &str) {
    if !failures.is_empty() {
        let shown: Vec<&String> = failures.iter().take(40).collect();
        panic!(
            "{label}: {} of {total} cases differ:\n{}",
            failures.len(),
            shown
                .iter()
                .map(|s| s.as_str())
                .collect::<Vec<_>>()
                .join("\n")
        );
    }
}

#[test]
fn lock_parse() {
    let cases = goldens("lock-parse.jsonl");
    let mut failures = Vec::new();
    for case in &cases {
        let bytes = match (case.get("text"), case.get("hex")) {
            (Some(text), _) => text.as_str().expect("text").as_bytes().to_vec(),
            (None, Some(hex)) => unhex(hex.as_str().expect("hex")),
            _ => panic!("case input"),
        };
        let actual = match parse_lockfile(&bytes) {
            Ok(_) => json!({ "ok": true }),
            Err(error) => lock_error(&error),
        };
        if actual != case["result"] {
            failures.push(format!(
                "{}: expected {} got {}",
                case["label"], case["result"], actual
            ));
        }
    }
    report(&failures, cases.len(), "parse");
}

#[test]
fn lock_serialize() {
    let cases = goldens("lock-serialize.jsonl");
    let mut failures = Vec::new();
    for case in &cases {
        let value = to_yaml_value(&case["input"]);
        let actual =
            match decode_lockfile_structure(&value).and_then(|lock| serialize_lockfile(&lock)) {
                Ok(text) => json!({ "ok": text }),
                Err(error) => lock_error(&error),
            };
        if actual != case["result"] {
            failures.push(format!(
                "{}: expected {} got {}",
                case["label"], case["result"], actual
            ));
        }
    }
    report(&failures, cases.len(), "serialize");
}

#[test]
fn projection() {
    let cases = goldens("lock-projection.jsonl");
    let mut failures = Vec::new();
    for case in &cases {
        let input = &case["input"];
        let projection = ProjectionInput {
            canonical_iri: input["canonicalIri"].as_str().expect("iri").to_owned(),
            alias: input["alias"].as_str().expect("alias").to_owned(),
            registry_origin: input["registryOrigin"].as_str().map(str::to_owned),
            dependencies: input["dependencies"]
                .as_object()
                .expect("dependencies")
                .iter()
                .map(|(key, value)| (key.clone(), value.as_str().expect("range").to_owned()))
                .collect(),
        };
        let actual = match encode_manifest_dependency_projection(&projection) {
            Ok(bytes) => json!({ "ok": {
                "bytes": String::from_utf8(bytes).expect("utf8"),
                "sha256": manifest_dependency_projection_sha256(&projection).expect("digest"),
            }}),
            Err(error) => lock_error(&error),
        };
        if actual != case["result"] {
            failures.push(format!(
                "{}: expected {} got {}",
                case["input"], case["result"], actual
            ));
        }
    }
    report(&failures, cases.len(), "projection");
}

#[test]
fn store_paths() {
    let cases = goldens("store-path.jsonl");
    let mut failures = Vec::new();
    for case in &cases {
        let environment = &case["environment"];
        let environment = StoreEnvironment {
            platform: environment["platform"]
                .as_str()
                .expect("platform")
                .to_owned(),
            local_app_data: environment
                .get("localAppData")
                .and_then(Value::as_str)
                .map(str::to_owned),
            xdg_data_home: environment
                .get("xdgDataHome")
                .and_then(Value::as_str)
                .map(str::to_owned),
            user_home: environment["userHome"].as_str().expect("home").to_owned(),
        };
        let resolved = match resolve_default_store_root(&environment) {
            Ok(root) => json!({ "ok": root }),
            Err(error) => {
                json!({ "error": { "code": error.code.as_str(), "message": error.message } })
            }
        };
        let (result, rendered_error) = match store_path(&environment) {
            Ok(report) => (
                json!({ "ok": {
                    "storeRoot": report.store_root,
                    "rendered": render_store_path_report(&report),
                    "encoded": encode_store_path_report(&report),
                }}),
                Value::Null,
            ),
            Err(error) => (
                json!({ "error": { "code": error.code, "message": error.message } }),
                Value::String(render_store_path_error(&error)),
            ),
        };
        let actual =
            json!({ "resolved": resolved, "result": result, "renderedError": rendered_error });
        let expected = json!({
            "resolved": case["resolved"],
            "result": case["result"],
            "renderedError": case["renderedError"],
        });
        if actual != expected {
            failures.push(format!(
                "{}: expected {expected} got {actual}",
                case["environment"]
            ));
        }
    }
    report(&failures, cases.len(), "store paths");
}

fn manifest_projection(value: &Value) -> ManifestLockProjection {
    ManifestLockProjection {
        canonical_iri: value["canonicalIri"].as_str().expect("iri").to_owned(),
        alias: value["alias"].as_str().expect("alias").to_owned(),
        registry: value
            .get("registry")
            .and_then(Value::as_str)
            .map(str::to_owned),
        dependencies: value["dependencies"]
            .as_object()
            .expect("dependencies")
            .iter()
            .map(|(key, value)| (key.clone(), value.as_str().expect("range").to_owned()))
            .collect(),
    }
}

fn toolchain_of(value: &Value) -> LockToolchain {
    let tool = |key: &str| LockToolRequirement {
        version: value[key]["version"].as_str().expect("version").to_owned(),
        sha256: value[key]["sha256"].as_str().expect("sha256").to_owned(),
    };
    LockToolchain {
        validator: tool("validator"),
        reasoner: tool("reasoner"),
    }
}

#[test]
fn lock_consistency() {
    let cases = goldens("lock-consistency.jsonl");
    let mut failures = Vec::new();
    for case in &cases {
        let manifest = manifest_projection(&case["manifest"]);
        let toolchain = toolchain_of(&case["toolchain"]);
        let actual = if case["kind"] == "consistency" {
            let lock =
                decode_lockfile_structure(&to_yaml_value(&case["lock"])).expect("golden lock");
            match check_lock_consistency(&manifest, &toolchain, &lock) {
                Ok(reasons) => {
                    json!({ "ok": reasons.iter().map(|reason| reason.as_str()).collect::<Vec<_>>() })
                }
                Err(error) => lock_error(&error),
            }
        } else {
            match make_empty_lockfile(&manifest, &toolchain)
                .and_then(|lock| serialize_lockfile(&lock))
            {
                Ok(text) => json!({ "ok": text }),
                Err(error)
                    if error.message
                        == "A canonical empty lock requires an empty dependency map" =>
                {
                    json!({ "error": { "code": "exception", "message": "TypeError" } })
                }
                Err(error) => lock_error(&error),
            }
        };
        if actual != case["result"] {
            failures.push(format!(
                "{}: expected {} got {}",
                case["label"], case["result"], actual
            ));
        }
    }
    report(&failures, cases.len(), "consistency");
}
