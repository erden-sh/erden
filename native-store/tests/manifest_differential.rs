//! Differential test of the manifest contract: replays `tests/goldens/manifest.json` (captured from packages/contracts
//! by `scripts/capture-manifest-goldens.mjs`) through the Rust port and compares results, diagnostics and serializer
//! text. Every mismatch is collected before the test fails.

use std::path::Path;

use erden_store::contracts::manifest::jsonc;
use erden_store::contracts::manifest::parsers::LoadedManifestV1;
use erden_store::contracts::manifest::serializers::{manifest_to_js, serialize_manifest_value};
use erden_store::contracts::manifest::toml::date_is_valid;
use erden_store::contracts::manifest::value::{JsObject, JsValue, js, json_stringify};
use erden_store::contracts::manifest::{
    ManifestParseError, ManifestSerializationFormat, ManifestTextError, PathText,
    parse_manifest_text,
};
use serde_json::{Value, json};

fn golden() -> Value {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/goldens/manifest.json");
    serde_json::from_str(&std::fs::read_to_string(path).expect("golden file")).expect("golden JSON")
}

fn strings(values: &[String]) -> JsValue {
    JsValue::Array(values.iter().map(|value| JsValue::string(value)).collect())
}

fn loaded_json(loaded: &LoadedManifestV1) -> String {
    let mut object = JsObject::new();
    object.set(js("format"), JsValue::string(loaded.format.as_str()));
    object.set(js("filePath"), JsValue::string(&loaded.file_path));
    object.set(js("projectRoot"), JsValue::string(&loaded.project_root));
    object.set(js("manifest"), manifest_to_js(&loaded.manifest));
    let mut sources = JsObject::new();
    sources.set(js("ontology"), strings(&loaded.resolved_sources.ontology));
    sources.set(js("shapes"), strings(&loaded.resolved_sources.shapes));
    sources.set(
        js("competencyQuestions"),
        strings(&loaded.resolved_sources.competency_questions),
    );
    object.set(js("resolvedSources"), JsValue::Object(sources));
    let mut roots = JsObject::new();
    for (name, path) in &loaded.resolved_citation_roots {
        roots.set(js(name), JsValue::string(path));
    }
    object.set(js("resolvedCitationRoots"), JsValue::Object(roots));
    json_stringify(&JsValue::Object(object), 0)
}

fn parse_error_json(error: &ManifestParseError) -> Value {
    let diagnostics: Vec<Value> = error
        .diagnostics
        .iter()
        .map(|diagnostic| {
            let path: Vec<Value> = diagnostic
                .path_text()
                .into_iter()
                .map(|segment| match segment {
                    PathText::Key(name) => json!(name),
                    PathText::Index(index) => json!(index),
                })
                .collect();
            let mut value = json!({
                "code": diagnostic.code.as_str(),
                "message": diagnostic.message,
                "path": path,
                "location": {
                    "file": diagnostic.location.file,
                    "line": diagnostic.location.line,
                    "column": diagnostic.location.column,
                    "offset": diagnostic.location.offset,
                },
            });
            if let Some(suggestion) = &diagnostic.suggestion {
                value["suggestion"] = json!(suggestion);
            }
            if let Some(version) = &diagnostic.minimum_cli_version {
                value["minimumCliVersion"] = json!(version);
            }
            value
        })
        .collect();
    json!({ "error": { "name": "ManifestParseError", "message": error.message(), "diagnostics": diagnostics } })
}

fn text_error_json(error: &ManifestTextError) -> Value {
    match error {
        ManifestTextError::Parse(error) => parse_error_json(error),
        other => {
            let (name, message) = other.name_and_message();
            json!({ "error": { "name": name, "message": message } })
        }
    }
}

fn case_text(case: &Value) -> String {
    if let Some(text) = case["text"].as_str() {
        return text.to_owned();
    }
    let units: Vec<u16> = case["units"]
        .as_array()
        .expect("units")
        .iter()
        .map(|unit| unit.as_u64().expect("unit") as u16)
        .collect();
    String::from_utf16_lossy(&units)
}

/// Cases whose difference is a known divergence of a port this one rests on, with the reason.
const KNOWN_DIVERGENCES: &[(&str, &str)] = &[(
    "raw-yaml/double-lone-surrogate",
    "the YAML port holds U+FFFD for a lone surrogate from a \\u escape, so the title is well formed",
)];

#[test]
fn parse_manifest_text_matches() {
    let mismatches = {
        let golden = golden();
        let cwd = golden["cwd"].as_str().expect("cwd").to_owned();
        let mut mismatches = Vec::new();
        for case in golden["parse"].as_array().expect("parse") {
            let label = case["label"].as_str().expect("label");
            let file_path = case["filePath"].as_str().expect("filePath");
            let text = case_text(case);
            let tools = case["tools"].as_str();
            let actual = match parse_manifest_text(file_path, &text, &cwd, tools) {
                Ok(loaded) => json!({ "ok": loaded_json(&loaded) }),
                Err(error) => text_error_json(&error),
            };
            if actual != case["result"] {
                if let Some((_, reason)) = KNOWN_DIVERGENCES.iter().find(|(name, _)| *name == label)
                {
                    eprintln!("known divergence {label}: {reason}");
                    continue;
                }
                mismatches.push(format!(
                    "{label}\n  expected {}\n  actual   {}",
                    truncate(&case["result"].to_string()),
                    truncate(&actual.to_string())
                ));
            }
        }
        mismatches
    };
    assert!(
        mismatches.is_empty(),
        "{} mismatches:\n{}",
        mismatches.len(),
        mismatches.join("\n")
    );
}

fn truncate(text: &str) -> String {
    if text.len() > 1500 {
        let mut end = 1500;
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        format!("{}...", &text[..end])
    } else {
        text.to_owned()
    }
}

#[test]
fn serialize_manifest_matches() {
    let golden = golden();
    let mut mismatches = Vec::new();
    for case in golden["serialize"].as_array().expect("serialize") {
        let label = case["label"].as_str().expect("label");
        let format = match case["format"].as_str().expect("format") {
            "json" => ManifestSerializationFormat::Json,
            "jsonc" => ManifestSerializationFormat::Jsonc,
            "yml" => ManifestSerializationFormat::Yml,
            "yaml" => ManifestSerializationFormat::Yaml,
            "toml" => ManifestSerializationFormat::Toml,
            other => panic!("format {other}"),
        };
        let units = js(case["value"].as_str().expect("value"));
        let (tree, errors) = jsonc::parse_tree(&units, true).expect("value JSON");
        assert!(errors.is_empty(), "{label}: value JSON");
        let value = jsonc::node_value(&tree, tree.root.expect("root")).expect("value");
        let actual = match serialize_manifest_value(&value, format) {
            Ok(text) => json!({ "ok": text }),
            Err(error) => parse_error_json(&error),
        };
        if actual != case["result"] {
            mismatches.push(format!(
                "{label} ({})\n  expected {}\n  actual   {}",
                case["format"],
                truncate(&case["result"].to_string()),
                truncate(&actual.to_string())
            ));
        }
    }
    assert!(
        mismatches.is_empty(),
        "{} mismatches:\n{}",
        mismatches.len(),
        mismatches.join("\n")
    );
}

#[test]
fn toml_date_validity_matches_v8() {
    let golden = golden();
    let mut mismatches = Vec::new();
    for case in golden["dates"].as_array().expect("dates") {
        let text = case[0].as_str().expect("date text");
        let expected = case[1].as_bool().expect("validity");
        if date_is_valid(text) != expected {
            mismatches.push(format!("{text}: expected {expected}"));
        }
    }
    assert!(
        mismatches.is_empty(),
        "{} mismatches:\n{}",
        mismatches.len(),
        mismatches.join("\n")
    );
}
