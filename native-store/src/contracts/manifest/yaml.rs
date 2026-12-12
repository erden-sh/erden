//! The YAML manifest syntax: parsers.ts `yamlSyntax` and `yamlNodeOffset`, over the crate's port of the `yaml`
//! package ([`crate::yaml`]).

use super::diagnostics::{
    DiagnosticCode, ManifestDiagnostic, ManifestParseError, ManifestPath, PathSegment,
    location_at_offset,
};
use super::parsers::{Locations, ManifestTextError, ParsedSyntax};
use super::value::{JsObject, JsValue, js};
use crate::yaml::{self, Node, NodeKind, ScalarValue, SeqItem, Value};

/// The deepest nesting of collections the package composes on Node.js 26's default stack; past it the package
/// reports `RESOURCE_EXHAUSTION` ("Maximum call stack size exceeded") at a position that depends on the engine.
/// The port composes any depth, so the manifest refuses such documents here, with the package's message (at the
/// start of the text rather than the engine's position).
const MAX_DEPTH: usize = 775;

/// `yamlNodeOffset(node)`: `node.range[0]`, or 0 for a node without a range (a pair).
fn node_offset(node: Option<&Node>) -> usize {
    node.map_or(0, |node| node.range.0)
}

fn syntax(file_path: &str, text: &[u16], message: String, offset: usize) -> ManifestTextError {
    ManifestParseError::new(vec![ManifestDiagnostic::new(
        DiagnosticCode::Syntax,
        message,
        Vec::new(),
        location_at_offset(file_path, text, offset),
    )])
    .into()
}

/// The deepest nesting of maps and sequences under `root`.
fn depth(root: &Node) -> usize {
    let mut deepest = 0;
    let mut pending: Vec<(&Node, usize)> = vec![(root, 0)];
    while let Some((node, level)) = pending.pop() {
        match &node.kind {
            NodeKind::Map(pairs) => {
                deepest = deepest.max(level + 1);
                for pair in pairs {
                    pending.push((&pair.key, level + 1));
                    if let Some(value) = &pair.value {
                        pending.push((value, level + 1));
                    }
                }
            }
            NodeKind::Seq(items) => {
                deepest = deepest.max(level + 1);
                for item in items {
                    match item {
                        SeqItem::Node(node) => pending.push((node, level + 1)),
                        SeqItem::Pair(pair) => {
                            pending.push((&pair.key, level + 2));
                            if let Some(value) = &pair.value {
                                pending.push((value, level + 2));
                            }
                        }
                    }
                }
            }
            NodeKind::Scalar(_) | NodeKind::Alias(_) => {}
        }
    }
    deepest
}

/// The `visit` walk: a location for every path, and a diagnostic for every mapping key that is not a string.
fn locations(
    file_path: &str,
    text: &[u16],
    root: Option<&Node>,
    diagnostics: &mut Vec<ManifestDiagnostic>,
) -> Locations {
    let mut locations = Locations::new();
    locations.insert(
        Vec::new(),
        location_at_offset(file_path, text, node_offset(root)),
    );
    enum Visit<'a> {
        Node(&'a Node),
        /// A pair as a sequence item: it has no range.
        Pair,
    }
    let mut pending: Vec<(Visit<'_>, ManifestPath)> = root
        .map(|root| (Visit::Node(root), Vec::new()))
        .into_iter()
        .collect();
    while let Some((visit, path)) = pending.pop() {
        let node = match visit {
            Visit::Pair => {
                locations.insert(path, location_at_offset(file_path, text, 0));
                continue;
            }
            Visit::Node(node) => node,
        };
        locations.insert(
            path.clone(),
            location_at_offset(file_path, text, node.range.0),
        );
        let mut children: Vec<(Visit<'_>, ManifestPath)> = Vec::new();
        match &node.kind {
            NodeKind::Map(pairs) => {
                for pair in pairs {
                    let NodeKind::Scalar(ScalarValue::String(key)) = &pair.key.kind else {
                        diagnostics.push(ManifestDiagnostic::new(
                            DiagnosticCode::Syntax,
                            "YAML mapping keys must be strings; quote numeric, boolean, and other typed keys explicitly".to_owned(),
                            path.clone(),
                            location_at_offset(file_path, text, pair.key.range.0),
                        ));
                        continue;
                    };
                    let mut child_path = path.clone();
                    child_path.push(PathSegment::Key(js(key)));
                    locations.insert(
                        child_path.clone(),
                        location_at_offset(file_path, text, pair.key.range.0),
                    );
                    if let Some(value) = &pair.value {
                        children.push((Visit::Node(value), child_path));
                    }
                }
            }
            NodeKind::Seq(items) => {
                for (index, item) in items.iter().enumerate() {
                    let mut child_path = path.clone();
                    child_path.push(PathSegment::Index(index));
                    children.push((
                        match item {
                            SeqItem::Node(node) => Visit::Node(node),
                            SeqItem::Pair(_) => Visit::Pair,
                        },
                        child_path,
                    ));
                }
            }
            NodeKind::Scalar(_) | NodeKind::Alias(_) => {}
        }
        // Depth first, in document order.
        pending.extend(children.into_iter().rev());
    }
    locations
}

/// `document.toJS()`'s value as the manifest rules see it.
fn to_js_value(value: &Value) -> JsValue {
    match value {
        Value::Null => JsValue::Null,
        Value::Bool(value) => JsValue::Bool(*value),
        Value::Number(number) => JsValue::Number(*number),
        Value::String(text) => JsValue::String(js(text)),
        Value::Seq(items) => JsValue::Array(items.iter().map(to_js_value).collect()),
        Value::Map(entries) => {
            let mut object = JsObject::new();
            for (key, value) in entries {
                object.set(js(key), to_js_value(value));
            }
            JsValue::Object(object)
        }
        // A `Date`, `Set` or `Map` is an object without own enumerable properties to the rules. A `Uint8Array`
        // (`!!binary`, YAML 1.1 only) would show its bytes as index keys; the port does not keep them. A `Symbol`
        // is neither a string, a boolean, an array nor an object, like the non-finite number that stands in for it.
        Value::Opaque(class) if class == "Symbol" => JsValue::Number(f64::NAN),
        Value::Opaque(_) => JsValue::Object(JsObject::new()),
    }
}

/// The stack the YAML work runs on: the port composes and converts recursively, and nesting up to [`MAX_DEPTH`] must
/// not depend on the caller's stack.
const STACK_SIZE: usize = 256 * 1024 * 1024;

/// parsers.ts `yamlSyntax(filePath, text)`.
pub fn yaml_syntax(file_path: &str, text: &[u16]) -> Result<ParsedSyntax, ManifestTextError> {
    std::thread::scope(|scope| {
        std::thread::Builder::new()
            .stack_size(STACK_SIZE)
            .spawn_scoped(scope, || yaml_syntax_now(file_path, text))
            .expect("spawn the YAML manifest thread")
            .join()
            .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
    })
}

fn yaml_syntax_now(file_path: &str, text: &[u16]) -> Result<ParsedSyntax, ManifestTextError> {
    let document = yaml::parse_document(&String::from_utf16_lossy(text));
    let diagnostics: Vec<ManifestDiagnostic> = document
        .errors
        .iter()
        .map(|error| {
            ManifestDiagnostic::new(
                if error.code == "DUPLICATE_KEY" {
                    DiagnosticCode::DuplicateKey
                } else {
                    DiagnosticCode::Syntax
                },
                error.message.clone(),
                Vec::new(),
                location_at_offset(file_path, text, error.pos.0),
            )
        })
        .collect();
    if !diagnostics.is_empty() {
        return Err(ManifestParseError::new(diagnostics).into());
    }
    if document
        .contents
        .as_ref()
        .is_some_and(|root| depth(root) > MAX_DEPTH)
    {
        return Err(syntax(
            file_path,
            text,
            "Maximum call stack size exceeded".to_owned(),
            0,
        ));
    }
    let mut diagnostics = Vec::new();
    let locations = locations(
        file_path,
        text,
        document.contents.as_ref(),
        &mut diagnostics,
    );
    if !diagnostics.is_empty() {
        return Err(ManifestParseError::new(diagnostics).into());
    }
    match yaml::to_js(&document, 100) {
        Ok(value) => Ok(ParsedSyntax {
            value: to_js_value(&value),
            locations,
        }),
        Err(error) => Err(syntax(file_path, text, error.message, 0)),
    }
}
