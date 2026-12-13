//! Differential test of the YAML port: replays every input of `tests/goldens/yaml.jsonl` (captured from the `yaml`
//! package by `scripts/capture-yaml-goldens.mjs`) and compares a JSON projection of the document: errors,
//! warnings, document comments, the node tree with decorations and ranges, and `toJS` with alias limits 100 and 0.
//! Large projections are compared by the SHA-256 of their canonical JSON. Every mismatch is collected before the
//! test fails; `YAML_DIFF_FILTER=<label substring>` narrows the run and `YAML_DIFF_SHOW=<n>` prints more detail.

use std::collections::BTreeMap;
use std::path::Path;

use erden_package_format::js::{json_string, number_to_string};
use erden_store::yaml::{
    Document, Node, NodeKind, Pair, ScalarValue, SeqItem, Value, YamlError, parse_document, to_js,
};
use serde_json::{Value as Json, json};
use sha2::{Digest, Sha256};

/// The kinds of input where the port knowingly differs from the package (see `src/yaml/mod.rs`).
const COLLECTION_KEY: &str =
    "toJS of a collection or alias map key (the package stringifies the node as YAML)";
const COLLECTION_KEY_CLEAN: &str =
    "toJS of a collection or alias map key in a document without errors or warnings";
const CYCLIC_ALIAS: &str =
    "toJS of an alias inside its own anchored collection (the package builds a cyclic value)";
const STACK_DEPTH: &str =
    "nesting deep enough to exhaust V8's stack (RESOURCE_EXHAUSTION in the package)";
const PACKAGE_THREW: &str =
    "parseDocument itself throws (V8's stack runs out in the package's parser)";

/// Whether a map key is a collection, or an alias to one (the package stringifies those keys as YAML).
fn has_collection_key(root: &Node) -> bool {
    let mut collections: Vec<&str> = Vec::new();
    let mut keys: Vec<&Node> = Vec::new();
    let mut pending = vec![root];
    while let Some(node) = pending.pop() {
        if let (Some(anchor), NodeKind::Map(_) | NodeKind::Seq(_)) = (&node.anchor, &node.kind) {
            collections.push(anchor);
        }
        let mut pairs: Vec<&Pair> = Vec::new();
        match &node.kind {
            NodeKind::Map(map) => pairs.extend(map.iter()),
            NodeKind::Seq(items) => {
                for item in items {
                    match item {
                        SeqItem::Node(n) => pending.push(n),
                        SeqItem::Pair(p) => pairs.push(p),
                    }
                }
            }
            _ => {}
        }
        for pair in pairs {
            keys.push(&pair.key);
            pending.push(&pair.key);
            if let Some(value) = &pair.value {
                pending.push(value);
            }
        }
    }
    keys.iter().any(|key| match &key.kind {
        NodeKind::Map(_) | NodeKind::Seq(_) => true,
        NodeKind::Alias(source) => collections.contains(&source.as_str()),
        _ => false,
    })
}

/// Which known divergence explains a mismatch, if any.
fn known_divergence(
    case: &Json,
    document: &Document,
    js100: &Json,
    differing: &[&str],
) -> Option<&'static str> {
    if case.get("threw").is_some() {
        return Some(PACKAGE_THREW);
    }
    if case["resourceExhausted"] == Json::Bool(true) {
        return Some(STACK_DEPTH);
    }
    let only_js = differing.iter().all(|name| name.starts_with("js"));
    if only_js
        && js100["error"]
            .as_str()
            .is_some_and(|e| e.starts_with("Cyclic alias"))
    {
        return Some(CYCLIC_ALIAS);
    }
    if only_js && document.contents.as_ref().is_some_and(has_collection_key) {
        if document.errors.is_empty() && document.warnings.is_empty() {
            return Some(COLLECTION_KEY_CLEAN);
        }
        return Some(COLLECTION_KEY);
    }
    None
}

fn num(value: f64) -> Json {
    let text = if value == 0.0 && value.is_sign_negative() {
        "-0".to_owned()
    } else {
        number_to_string(value)
    };
    json!({ "n": text })
}

fn scalar(value: &ScalarValue) -> Json {
    match value {
        ScalarValue::Null => Json::Null,
        ScalarValue::Bool(b) => Json::Bool(*b),
        ScalarValue::Number(n) => num(*n),
        ScalarValue::String(s) => Json::String(s.clone()),
        ScalarValue::IllFormed(units) => Json::String(String::from_utf16_lossy(units)),
        ScalarValue::Opaque(kind) => json!({ "other": format!("[object {kind}]") }),
        // The goldens record a Buffer by its class; tests/manifest_differential.rs compares its bytes.
        ScalarValue::Bytes(_) => json!({ "other": "[object Uint8Array]" }),
    }
}

fn opt(value: &Option<String>) -> Json {
    value
        .as_ref()
        .map_or(Json::Null, |s| Json::String(s.clone()))
}

fn node(node: &Node) -> Json {
    let mut out = serde_json::Map::new();
    match &node.kind {
        NodeKind::Scalar(value) => {
            out.insert("k".into(), json!("scalar"));
            out.insert("v".into(), scalar(value));
        }
        NodeKind::Alias(source) => {
            out.insert("k".into(), json!("alias"));
            out.insert("source".into(), json!(source));
        }
        NodeKind::Map(pairs) => {
            out.insert("k".into(), json!("map"));
            out.insert(
                "items".into(),
                Json::Array(pairs.iter().map(pair).collect()),
            );
        }
        NodeKind::Seq(items) => {
            out.insert("k".into(), json!("seq"));
            let items = items
                .iter()
                .map(|item| match item {
                    SeqItem::Node(n) => self::node(n),
                    SeqItem::Pair(p) => pair(p),
                })
                .collect();
            out.insert("items".into(), Json::Array(items));
        }
    }
    out.insert("anchor".into(), opt(&node.anchor));
    out.insert("tag".into(), opt(&node.tag));
    out.insert("comment".into(), opt(&node.comment));
    out.insert("commentBefore".into(), opt(&node.comment_before));
    out.insert(
        "range".into(),
        json!([node.range.0, node.range.1, node.range.2]),
    );
    out.insert("flow".into(), json!(node.flow));
    Json::Object(out)
}

/// An object built without `json!`, which would deep-copy nested values (quadratic on deep documents).
fn object(entries: Vec<(&str, Json)>) -> Json {
    Json::Object(
        entries
            .into_iter()
            .map(|(k, v)| (k.to_owned(), v))
            .collect(),
    )
}

fn pair(pair: &Pair) -> Json {
    object(vec![
        ("k", json!("pair")),
        ("key", node(&pair.key)),
        ("value", pair.value.as_ref().map_or(Json::Null, node)),
        ("comment", opt(&pair.comment)),
        ("commentBefore", opt(&pair.comment_before)),
    ])
}

/// A canonical array index (`"0"` to `"4294967294"`), which JavaScript lists first, in numeric order.
fn array_index(key: &str) -> Option<u32> {
    let n: u32 = key.parse().ok()?;
    (n != u32::MAX && n.to_string() == key).then_some(n)
}

fn value(v: &Value) -> Json {
    match v {
        Value::Null => Json::Null,
        Value::Bool(b) => Json::Bool(*b),
        Value::Number(n) => num(*n),
        Value::String(s) => Json::String(s.clone()),
        // The goldens hold a lone surrogate as U+FFFD (what a UTF-8 stream from Node.js carries).
        Value::IllFormed(units) => Json::String(String::from_utf16_lossy(units)),
        Value::Opaque(kind) if kind == "Symbol" => json!({ "other": "symbol" }),
        Value::Opaque(kind) => json!({ "other": format!("[object {kind}]") }),
        Value::Bytes(_) => json!({ "other": "[object Uint8Array]" }),
        Value::Seq(items) => object(vec![("s", Json::Array(items.iter().map(value).collect()))]),
        Value::Map(entries) => {
            let entries: Vec<(String, &Value)> =
                entries.iter().map(|(k, v)| (k.lossy(), v)).collect();
            let mut indexed: Vec<(u32, &(String, &Value))> = entries
                .iter()
                .filter_map(|entry| array_index(&entry.0).map(|n| (n, entry)))
                .collect();
            indexed.sort_by_key(|(n, _)| *n);
            let ordered = indexed.into_iter().map(|(_, entry)| entry).chain(
                entries
                    .iter()
                    .filter(|entry| array_index(&entry.0).is_none()),
            );
            object(vec![(
                "m",
                Json::Array(
                    ordered
                        .map(|(k, v)| Json::Array(vec![Json::String(k.clone()), value(v)]))
                        .collect(),
                ),
            )])
        }
    }
}

fn errors(list: &[YamlError]) -> Json {
    Json::Array(
        list.iter()
            .map(|e| json!({ "code": e.code, "message": e.message, "pos": [e.pos.0, e.pos.1] }))
            .collect(),
    )
}

fn js(document: &Document, max: i64) -> Json {
    match to_js(document, max) {
        Ok(v) => object(vec![("ok", value(&v))]),
        Err(e) => json!({ "error": e.message }),
    }
}

fn canonical(value: &Json, out: &mut String) {
    match value {
        Json::Array(items) => {
            out.push('[');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                canonical(item, out);
            }
            out.push(']');
        }
        Json::Object(map) => {
            let sorted: BTreeMap<&String, &Json> = map.iter().collect();
            out.push('{');
            for (i, (key, item)) in sorted.into_iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                out.push_str(&json_string(key));
                out.push(':');
                canonical(item, out);
            }
            out.push('}');
        }
        Json::String(s) => out.push_str(&json_string(s)),
        other => out.push_str(&other.to_string()),
    }
}

/// Whether the port's projection matches the golden one, which may be a digest.
fn matches(golden: &Json, actual: &Json) -> bool {
    if let Some(obj) = golden.as_object()
        && obj.len() == 1
        && let Some(Json::String(digest)) = obj.get("sha256")
    {
        let mut text = String::new();
        canonical(actual, &mut text);
        let hash: String = Sha256::digest(text.as_bytes())
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        return &hash == digest;
    }
    golden == actual
}

fn input(case: &Json, bases: &Json) -> String {
    if let Some(text) = case["text"].as_str() {
        return text.to_owned();
    }
    let base: Vec<u16> = bases[case["base"].as_str().expect("base")]
        .as_str()
        .expect("base text")
        .encode_utf16()
        .collect();
    let splice = &case["splice"];
    let prefix = splice["prefix"].as_u64().expect("prefix") as usize;
    let suffix = splice["suffix"].as_u64().expect("suffix") as usize;
    let mut units = base[..prefix].to_vec();
    units.extend(splice["middle"].as_str().expect("middle").encode_utf16());
    units.extend_from_slice(&base[base.len() - suffix..]);
    String::from_utf16(&units).expect("well-formed input")
}

fn short(value: &Json) -> String {
    let text = value.to_string();
    if text.len() > 600 {
        format!(
            "{}…",
            &text[..text.char_indices().nth(600).map_or(text.len(), |(i, _)| i)]
        )
    } else {
        text
    }
}

#[test]
fn yaml_port_matches_the_package() {
    // Deeply nested inputs make deep projections.
    std::thread::Builder::new()
        .stack_size(1 << 30)
        .spawn(run)
        .expect("spawn")
        .join()
        .unwrap_or_else(|panic| std::panic::resume_unwind(panic));
}

fn run() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/goldens/yaml.jsonl");
    let text = std::fs::read_to_string(&path).expect("golden file");
    let mut lines = text.lines().filter(|line| !line.is_empty());
    let header: Json = serde_json::from_str(lines.next().expect("header")).expect("header JSON");
    let cases: Vec<Json> = lines
        .map(|line| serde_json::from_str(line).expect("case JSON"))
        .collect();
    let filter = std::env::var("YAML_DIFF_FILTER").ok();
    let show: usize = std::env::var("YAML_DIFF_SHOW")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(20);
    let mut total = 0usize;
    let mut failures: Vec<(String, Vec<String>)> = Vec::new();
    let mut known_hits = 0usize;
    let mut known_kinds: BTreeMap<&str, usize> = BTreeMap::new();
    for case in &cases {
        let label = case["label"].as_str().expect("label").to_owned();
        if filter.as_ref().is_some_and(|f| !label.contains(f.as_str())) {
            continue;
        }
        total += 1;
        let text = input(case, &header["bases"]);
        let result = std::panic::catch_unwind(|| {
            let document = parse_document(&text);
            let js100 = js(&document, 100);
            let js0 = js(&document, 0);
            (document, js100, js0)
        });
        let mut diffs = Vec::new();
        let mut known = None;
        match result {
            Err(_) => diffs.push("panicked".to_owned()),
            Ok((document, js100, js0)) => {
                let contents = document.contents.as_ref().map_or(Json::Null, node);
                let fields: [(&str, Json); 7] = [
                    ("errors", errors(&document.errors)),
                    ("warnings", errors(&document.warnings)),
                    ("comment", opt(&document.comment)),
                    ("commentBefore", opt(&document.comment_before)),
                    ("contents", contents),
                    ("js100", js100.clone()),
                    ("js0", js0),
                ];
                let mut differing = Vec::new();
                for (name, actual) in fields {
                    let golden = match (name, case.get(name)) {
                        ("js0", None) => &case["js100"],
                        (_, Some(g)) => g,
                        (_, None) => &Json::Null,
                    };
                    if !matches(golden, &actual) {
                        differing.push(name);
                        diffs.push(format!(
                            "{name}:\n    want {}\n    got  {}",
                            short(golden),
                            short(&actual)
                        ));
                    }
                }
                if !differing.is_empty() {
                    known = known_divergence(case, &document, &js100, &differing);
                }
            }
        }
        if !diffs.is_empty() {
            if let Some(reason) = known {
                known_hits += 1;
                *known_kinds.entry(reason).or_default() += 1;
            } else {
                failures.push((
                    format!(
                        "{label} {}",
                        json_string(&text.chars().take(200).collect::<String>())
                    ),
                    diffs,
                ));
            }
        }
    }
    let mut families: BTreeMap<String, usize> = BTreeMap::new();
    for (label, _) in &failures {
        *families
            .entry(label.split(['/', ' ']).next().unwrap_or("").to_owned())
            .or_default() += 1;
    }
    for (reason, count) in &known_kinds {
        eprintln!("known divergence x{count}: {reason}");
    }
    for (label, diffs) in failures.iter().take(show) {
        eprintln!("MISMATCH {label}");
        for diff in diffs {
            eprintln!("  {diff}");
        }
    }
    eprintln!(
        "yaml differential: {total} cases, {} match, {} known divergences, {} mismatches {families:?}",
        total - failures.len() - known_hits,
        known_hits,
        failures.len()
    );
    assert!(failures.is_empty(), "{} YAML mismatches", failures.len());
}
