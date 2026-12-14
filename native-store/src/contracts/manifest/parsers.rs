//! parsers.ts: the syntax of each manifest format, the manifest rules in their order (cli-too-old first, then the
//! preliminary rules, then the schema), normalization and `parseManifestText`.

use std::collections::HashMap;

use super::diagnostics::{
    DiagnosticCode, ManifestDiagnostic, ManifestParseError, ManifestPath, PathSegment,
    SourceLocation, location_at_offset, path_key, suggest_known_field,
};
use super::jsonc::{self, NodeKind};
use super::model::{LintSeverity, ManifestLint, ManifestSources, ManifestV1, OutsideProfilePolicy};
use super::rules::{
    MANIFEST_FIELD_SINCE, MANIFEST_JSON_SCHEMA_URL, ManifestFormat, is_citation_root_name,
    is_exact_tools_version, is_future_flag_name, is_lint_rule_name, is_trimmed,
    manifest_format_for_explicit_filename, manifest_format_for_filename,
    minimum_tools_version_for_fields, requires_newer_tools,
};
use super::value::{
    JsObject, JsStr, JsValue, compare_js, js, js_object_order, json_quote, lossy, well_formed,
};
use crate::contracts::identity::{
    is_absolute_iri, is_canonical_ontology_iri, is_registry_origin, is_scoped_alias,
    normalize_registry_origin,
};

/// Where each path of the parsed value was written.
pub type Locations = HashMap<ManifestPath, SourceLocation>;

/// What a format's parser hands to the manifest rules.
pub struct ParsedSyntax {
    pub value: JsValue,
    pub locations: Locations,
}

/// A failure of `parseManifestText` other than diagnostics.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ManifestTextError {
    /// `ManifestParseError`.
    Parse(ManifestParseError),
    /// `TypeError: Unsupported Erden manifest filename: <name>`.
    UnsupportedFilename(String),
    /// JavaScript ran out of stack (`RangeError: Maximum call stack size exceeded`) on a deeply nested document.
    StackOverflow,
}

impl ManifestTextError {
    /// The thrown error's `name` and `message`, as JavaScript reports them.
    pub fn name_and_message(&self) -> (&'static str, String) {
        match self {
            Self::Parse(error) => ("ManifestParseError", error.message()),
            Self::UnsupportedFilename(name) => (
                "TypeError",
                format!("Unsupported Erden manifest filename: {name}"),
            ),
            Self::StackOverflow => ("RangeError", "Maximum call stack size exceeded".to_owned()),
        }
    }
}

impl From<ManifestParseError> for ManifestTextError {
    fn from(error: ManifestParseError) -> Self {
        Self::Parse(error)
    }
}

const ROOT_FIELDS: [&str; 16] = [
    "$schema",
    "alias",
    "canonicalIri",
    "citationRoots",
    "dependencies",
    "description",
    "futureFlags",
    "lint",
    "outsideProfile",
    "provides",
    "registry",
    "requires",
    "schemaVersion",
    "sources",
    "title",
    "ownedIriPrefixes",
];
const SOURCE_FIELDS: [&str; 3] = ["competencyQuestions", "ontology", "shapes"];
const LINT_FIELDS: [&str; 2] = ["allowedImports", "rules"];
const REQUIRES_FIELDS: [&str; 1] = ["cli"];

fn key_path(parent: &[PathSegment], key: &JsStr) -> ManifestPath {
    let mut path = parent.to_vec();
    path.push(PathSegment::Key(key.clone()));
    path
}

fn names(names: &[&str]) -> ManifestPath {
    names.iter().map(|name| PathSegment::key(name)).collect()
}

/// `locationForPath`.
fn location_for_path(
    locations: &Locations,
    path: &[PathSegment],
    fallback: &SourceLocation,
) -> SourceLocation {
    for length in (0..=path.len()).rev() {
        if let Some(found) = locations.get(&path[..length]) {
            return found.clone();
        }
    }
    fallback.clone()
}

// ---------------------------------------------------------------------------------------------------------------
// JSON and JSONC

/// The JavaScript stack the TypeScript has for a cleanly parsed JSON manifest, as a budget: on Node.js 26's default
/// stack, with a warm JIT, it fails with a RangeError past 1942 nested arrays or 3301 nested objects (its location walk
/// and `getNodeValue` recurse). A cold process goes deeper, so documents between these bounds and about 5000 levels
/// may differ (see the report's divergences). A document with syntax errors fails only past the parse bound,
/// `jsonc::MAX_NESTING`.
const CLEAN_STACK_BUDGET: usize = 1942 * 17;
const ARRAY_FRAME: usize = 17;
const OBJECT_FRAME: usize = 10;

/// The weighted nesting cost of the deepest path.
fn stack_cost(tree: &jsonc::Tree) -> usize {
    let mut worst = 0;
    let mut pending: Vec<(usize, usize)> = tree.root.map(|root| (root, 0)).into_iter().collect();
    while let Some((id, cost)) = pending.pop() {
        let node = tree.node(id);
        let cost = match node.kind {
            NodeKind::Array => cost + ARRAY_FRAME,
            NodeKind::Object => cost + OBJECT_FRAME,
            _ => cost,
        };
        worst = worst.max(cost);
        for child in &node.children {
            pending.push((*child, cost));
        }
    }
    worst
}

fn json_syntax(
    file_path: &str,
    text: &[u16],
    format: ManifestFormat,
) -> Result<ParsedSyntax, ManifestTextError> {
    let label = format.as_str().to_uppercase();
    let (tree, errors) = jsonc::parse_tree(text, format == ManifestFormat::Json)
        .map_err(|_| ManifestTextError::StackOverflow)?;
    let cost = stack_cost(&tree);
    let mut diagnostics: Vec<ManifestDiagnostic> = errors
        .iter()
        .map(|error| {
            ManifestDiagnostic::new(
                DiagnosticCode::Syntax,
                format!("Invalid {label} syntax: {}", error.error.name()),
                Vec::new(),
                location_at_offset(file_path, text, error.offset),
            )
        })
        .collect();
    let mut locations = Locations::new();
    let root_offset = tree.root.map_or(0, |root| tree.node(root).offset);
    locations.insert(Vec::new(), location_at_offset(file_path, text, root_offset));
    // The location walk (`visit`), iteratively in the same order.
    let mut pending: Vec<(usize, ManifestPath)> = tree
        .root
        .map(|root| (root, Vec::new()))
        .into_iter()
        .collect();
    visit_now(
        &tree,
        file_path,
        text,
        &mut pending,
        &mut locations,
        &mut diagnostics,
    );
    if !diagnostics.is_empty() {
        return Err(ManifestParseError::new(diagnostics).into());
    }
    let Some(root) = tree.root else {
        return Err(ManifestParseError::new(vec![ManifestDiagnostic::new(
            DiagnosticCode::Syntax,
            format!("The {label} manifest is empty"),
            Vec::new(),
            location_at_offset(file_path, text, 0),
        )])
        .into());
    };
    if cost > CLEAN_STACK_BUDGET {
        return Err(ManifestTextError::StackOverflow);
    }
    Ok(ParsedSyntax {
        value: jsonc::node_value(&tree, root).unwrap_or(JsValue::Null),
        locations,
    })
}

/// Runs the location walk over `pending` (a stack, last first) depth first, as the recursive `visit` does.
fn visit_now(
    tree: &jsonc::Tree,
    file_path: &str,
    text: &[u16],
    pending: &mut Vec<(usize, ManifestPath)>,
    locations: &mut Locations,
    diagnostics: &mut Vec<ManifestDiagnostic>,
) {
    // Frames: a node to enter, or the remaining properties of an object being walked.
    enum Frame {
        Enter(usize, ManifestPath),
        Properties {
            object: usize,
            next: usize,
            path: ManifestPath,
            seen: Vec<JsStr>,
        },
    }
    let mut stack: Vec<Frame> = pending
        .drain(..)
        .map(|(id, path)| Frame::Enter(id, path))
        .collect();
    while let Some(frame) = stack.pop() {
        match frame {
            Frame::Enter(id, path) => {
                let node = tree.node(id);
                locations.insert(
                    path.clone(),
                    location_at_offset(file_path, text, node.offset),
                );
                match node.kind {
                    NodeKind::Object => stack.push(Frame::Properties {
                        object: id,
                        next: 0,
                        path,
                        seen: Vec::new(),
                    }),
                    NodeKind::Array => {
                        for (index, child) in node.children.iter().enumerate().rev() {
                            let mut child_path = path.clone();
                            child_path.push(PathSegment::Index(index));
                            stack.push(Frame::Enter(*child, child_path));
                        }
                    }
                    _ => {}
                }
            }
            Frame::Properties {
                object,
                next,
                path,
                mut seen,
            } => {
                let node = tree.node(object);
                let mut index = next;
                while index < node.children.len() {
                    let property = tree.node(node.children[index]);
                    index += 1;
                    let Some(key_node) = property.children.first().map(|key| tree.node(*key))
                    else {
                        continue;
                    };
                    let jsonc::Literal::String(key) = &key_node.value else {
                        continue;
                    };
                    let child_path = key_path(&path, key);
                    let key_location = location_at_offset(file_path, text, key_node.offset);
                    locations.insert(child_path.clone(), key_location.clone());
                    if seen.contains(key) {
                        diagnostics.push(ManifestDiagnostic::new(
                            DiagnosticCode::DuplicateKey,
                            format!("Duplicate key {} is not allowed", json_quote(key)),
                            child_path.clone(),
                            key_location,
                        ));
                    }
                    seen.push(key.clone());
                    if let Some(value) = property.children.get(1) {
                        stack.push(Frame::Properties {
                            object,
                            next: index,
                            path: path.clone(),
                            seen,
                        });
                        stack.push(Frame::Enter(*value, child_path));
                        break;
                    }
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------------------------------------------
// The manifest rules

fn unknown_field_diagnostics(
    value: &JsValue,
    locations: &Locations,
    fallback: &SourceLocation,
    format: ManifestFormat,
) -> Vec<ManifestDiagnostic> {
    let Some(record) = value.as_record() else {
        return Vec::new();
    };
    let mut diagnostics = Vec::new();
    let mut check = |record: &JsObject, parent: &[&str], fields: &[&str]| {
        for key in record.sorted_keys() {
            if fields.iter().any(|field| js(field) == *key) {
                continue;
            }
            let path = key_path(&names(parent), key);
            let mut diagnostic = ManifestDiagnostic::new(
                DiagnosticCode::UnknownField,
                format!("Unknown manifest field {}", json_quote(key)),
                path.clone(),
                location_for_path(locations, &path, fallback),
            );
            diagnostic.suggestion = suggest_known_field(key, fields);
            diagnostics.push(diagnostic);
        }
    };
    check(record, &[], &ROOT_FIELDS);
    if let Some(sources) = record.get("sources").and_then(JsValue::as_record) {
        check(sources, &["sources"], &SOURCE_FIELDS);
    }
    if let Some(lint) = record.get("lint").and_then(JsValue::as_record) {
        check(lint, &["lint"], &LINT_FIELDS);
    }
    if let Some(requires) = record.get("requires").and_then(JsValue::as_record) {
        check(requires, &["requires"], &REQUIRES_FIELDS);
    }
    if matches!(format, ManifestFormat::Yaml | ManifestFormat::Toml) && record.has("$schema") {
        let path = names(&["$schema"]);
        diagnostics.push(ManifestDiagnostic::new(
            DiagnosticCode::UnsupportedField,
            "$schema is supported only by JSON and JSONC manifests".to_owned(),
            path.clone(),
            location_for_path(locations, &path, fallback),
        ));
    }
    diagnostics
}

fn schema_version_diagnostics(
    value: &JsValue,
    locations: &Locations,
    fallback: &SourceLocation,
) -> Vec<ManifestDiagnostic> {
    let Some(record) = value.as_record() else {
        return Vec::new();
    };
    let path = names(&["schemaVersion"]);
    let location = location_for_path(locations, &path, fallback);
    let (code, message) = match record.get("schemaVersion") {
        None => (
            DiagnosticCode::MissingSchemaVersion,
            "schemaVersion is required and must be the integer 1; $schema does not replace it"
                .to_owned(),
        ),
        Some(JsValue::Number(number)) if number.is_finite() && number.trunc() == *number => {
            if *number == 1.0 {
                return Vec::new();
            }
            (
                DiagnosticCode::UnsupportedSchemaVersion,
                format!(
                    "Unsupported schemaVersion {}; supported versions: 1",
                    erden_package_format::js::number_to_string(*number)
                ),
            )
        }
        Some(_) => (
            DiagnosticCode::InvalidSchemaVersion,
            "schemaVersion must be an integer; the only supported value is 1".to_owned(),
        ),
    };
    vec![ManifestDiagnostic::new(code, message, path, location)]
}

fn declared_minimum_cli_version(value: &JsValue) -> Option<String> {
    let cli = value
        .as_record()?
        .get("requires")?
        .as_record()?
        .get("cli")?
        .as_str()?;
    let cli = well_formed(cli)?;
    is_exact_tools_version(&cli).then_some(cli)
}

fn cli_too_old_diagnostic(
    value: &JsValue,
    locations: &Locations,
    fallback: &SourceLocation,
    tools_version: Option<&str>,
) -> Option<ManifestDiagnostic> {
    let required = declared_minimum_cli_version(value)?;
    let tools = tools_version?;
    let record = value.as_record()?;
    if !requires_newer_tools(&required, tools) {
        return None;
    }
    let mut unknown: Vec<&JsStr> = record
        .keys()
        .filter(|key| !ROOT_FIELDS.iter().any(|field| js(field) == **key))
        .collect();
    unknown.sort_by(|left, right| compare_js(left, right));
    let path = names(&["requires", "cli"]);
    let suffix = if unknown.is_empty() {
        String::new()
    } else {
        format!(
            ". It uses {} this release does not know: {}",
            if unknown.len() == 1 {
                "a field"
            } else {
                "fields"
            },
            unknown
                .iter()
                .map(|key| json_quote(key))
                .collect::<Vec<_>>()
                .join(", ")
        )
    };
    let mut diagnostic = ManifestDiagnostic::new(
        DiagnosticCode::CliTooOld,
        format!(
            "This manifest needs Erden CLI {required} or newer; this is Erden CLI {tools}{suffix}"
        ),
        path.clone(),
        location_for_path(locations, &path, fallback),
    );
    diagnostic.minimum_cli_version = Some(required);
    Some(diagnostic)
}

fn requires_too_low_diagnostics(
    value: &JsValue,
    locations: &Locations,
    fallback: &SourceLocation,
    since: &[(&str, &str)],
) -> Vec<ManifestDiagnostic> {
    let Some(record) = value.as_record() else {
        return Vec::new();
    };
    let fields: Vec<JsStr> = record.keys().cloned().collect();
    let Some((version, field)) = minimum_tools_version_for_fields(&fields, since) else {
        return Vec::new();
    };
    let declared = declared_minimum_cli_version(value);
    if let Some(declared) = &declared
        && !requires_newer_tools(&version, declared)
    {
        return Vec::new();
    }
    let path = names(&[&field]);
    let field_text = json_quote(&js(&field));
    let mut diagnostic = ManifestDiagnostic::new(
        DiagnosticCode::RequiresTooLow,
        format!(
            "Field {field_text} needs Erden CLI {version} or newer, and the manifest {}; set \"requires\": {{ \"cli\": {} }} so an older CLI can name the release it needs",
            declared.map_or_else(
                || "does not say so".to_owned(),
                |declared| format!("says {declared}")
            ),
            json_quote(&js(&version)),
        ),
        path.clone(),
        location_for_path(locations, &path, fallback),
    );
    diagnostic.minimum_cli_version = Some(version);
    vec![diagnostic]
}

/// `manifestRequiresDiagnostics`: the `requires-too-low` rule over an explicit field history.
pub fn manifest_requires_diagnostics(
    value: &JsValue,
    since: &[(&str, &str)],
) -> Vec<ManifestDiagnostic> {
    let fallback = SourceLocation {
        file: "<manifest-value>".to_owned(),
        line: 1,
        column: 1,
        offset: 0,
    };
    let mut locations = Locations::new();
    locations.insert(Vec::new(), fallback.clone());
    requires_too_low_diagnostics(value, &locations, &fallback, since)
}

fn dependency_identifier_diagnostics(
    value: &JsValue,
    locations: &Locations,
    fallback: &SourceLocation,
) -> Vec<ManifestDiagnostic> {
    let Some(dependencies) = value
        .as_record()
        .and_then(|record| record.get("dependencies"))
        .and_then(JsValue::as_record)
    else {
        return Vec::new();
    };
    let mut diagnostics = Vec::new();
    for identifier in dependencies.sorted_keys() {
        if well_formed(identifier)
            .is_some_and(|text| is_scoped_alias(&text) || is_canonical_ontology_iri(&text))
        {
            continue;
        }
        let path = key_path(&names(&["dependencies"]), identifier);
        diagnostics.push(ManifestDiagnostic::new(
            DiagnosticCode::InvalidDependencyIdentifier,
            "Dependency identifiers must be a scoped alias or an absolute canonical ontology IRI"
                .to_owned(),
            path.clone(),
            location_for_path(locations, &path, fallback),
        ));
    }
    diagnostics
}

fn citation_root_name_diagnostics(
    value: &JsValue,
    locations: &Locations,
    fallback: &SourceLocation,
) -> Vec<ManifestDiagnostic> {
    let Some(roots) = value
        .as_record()
        .and_then(|record| record.get("citationRoots"))
        .and_then(JsValue::as_record)
    else {
        return Vec::new();
    };
    let mut diagnostics = Vec::new();
    for name in roots.sorted_keys() {
        if well_formed(name).is_some_and(|text| is_citation_root_name(&text)) {
            continue;
        }
        let path = key_path(&names(&["citationRoots"]), name);
        diagnostics.push(ManifestDiagnostic::new(
            DiagnosticCode::Validation,
            "Citation-root names must be non-empty, well-formed Unicode with no leading or trailing whitespace".to_owned(),
            path.clone(),
            location_for_path(locations, &path, fallback),
        ));
    }
    diagnostics
}

fn validation(
    path: ManifestPath,
    message: &str,
    locations: &Locations,
    fallback: &SourceLocation,
) -> ManifestDiagnostic {
    let location = location_for_path(locations, &path, fallback);
    ManifestDiagnostic::new(
        DiagnosticCode::Validation,
        message.to_owned(),
        path,
        location,
    )
}

fn lint_rule_diagnostics(
    value: &JsValue,
    locations: &Locations,
    fallback: &SourceLocation,
) -> Vec<ManifestDiagnostic> {
    let Some(lint) = value
        .as_record()
        .and_then(|record| record.get("lint"))
        .and_then(JsValue::as_record)
    else {
        return Vec::new();
    };
    let mut diagnostics = Vec::new();
    let empty = JsObject::new();
    let allowed = lint
        .get("allowedImports")
        .and_then(JsValue::as_record)
        .unwrap_or(&empty);
    for iri in allowed.sorted_keys() {
        let path = key_path(&names(&["lint", "allowedImports"]), iri);
        let reason = allowed
            .entries()
            .iter()
            .find(|(name, _)| name == iri)
            .map(|(_, value)| value);
        if !well_formed(iri).is_some_and(|text| is_absolute_iri(&text)) {
            diagnostics.push(validation(
                path,
                "An allowed import is keyed by the absolute IRI the owl:imports names",
                locations,
                fallback,
            ));
        } else if !reason
            .and_then(JsValue::as_str)
            .is_some_and(|reason| !js_trim(reason).is_empty())
        {
            diagnostics.push(validation(
                path,
                "An allowed import needs its reason as a non-empty string",
                locations,
                fallback,
            ));
        }
    }
    let rules = lint
        .get("rules")
        .and_then(JsValue::as_record)
        .unwrap_or(&empty);
    for rule in rules.sorted_keys() {
        let path = key_path(&names(&["lint", "rules"]), rule);
        let severity = rules
            .entries()
            .iter()
            .find(|(name, _)| name == rule)
            .map(|(_, value)| value);
        if !well_formed(rule).is_some_and(|text| is_lint_rule_name(&text)) {
            diagnostics.push(validation(
                path,
                "Lint rule names look like erden/import-without-dependency",
                locations,
                fallback,
            ));
        } else if !severity.and_then(JsValue::as_str).is_some_and(|value| {
            [js("error"), js("off"), js("warn")]
                .iter()
                .any(|name| name == value)
        }) {
            diagnostics.push(validation(
                path,
                "A lint rule severity is \"off\", \"warn\" or \"error\"",
                locations,
                fallback,
            ));
        }
    }
    diagnostics
}

fn future_flag_diagnostics(
    value: &JsValue,
    locations: &Locations,
    fallback: &SourceLocation,
) -> Vec<ManifestDiagnostic> {
    let Some(flags) = value
        .as_record()
        .and_then(|record| record.get("futureFlags"))
        .and_then(JsValue::as_record)
    else {
        return Vec::new();
    };
    let mut diagnostics = Vec::new();
    for flag in flags.sorted_keys() {
        let path = key_path(&names(&["futureFlags"]), flag);
        let setting = flags
            .entries()
            .iter()
            .find(|(name, _)| name == flag)
            .map(|(_, value)| value);
        if !well_formed(flag).is_some_and(|text| is_future_flag_name(&text)) {
            diagnostics.push(validation(
                path,
                "Future flag names start with a lowercase ASCII letter followed by ASCII letters and digits, like nativeGate",
                locations,
                fallback,
            ));
        } else if !matches!(setting, Some(JsValue::Bool(_))) {
            diagnostics.push(validation(
                path,
                "A future flag is true or false",
                locations,
                fallback,
            ));
        }
    }
    diagnostics
}

/// `String.prototype.trim` on UTF-16.
fn js_trim(value: &[u16]) -> &[u16] {
    let space = |unit: &u16| char::from_u32(u32::from(*unit)).is_some_and(crate::js::is_js_space);
    let start = value
        .iter()
        .position(|unit| !space(unit))
        .unwrap_or(value.len());
    let end = value
        .iter()
        .rposition(|unit| !space(unit))
        .map_or(start, |index| index + 1);
    &value[start..end.max(start)]
}

// ---------------------------------------------------------------------------------------------------------------
// The schema (`RawManifestV1`), as Effect Schema decodes it with `errors: 'all'`

struct Issues {
    list: Vec<(ManifestPath, String)>,
}

impl Issues {
    fn push(&mut self, path: &[PathSegment], message: &str) {
        self.list.push((path.to_vec(), message.to_owned()));
    }
}

const EXPECTED_VALID: &str = "Expected a valid value";

fn child(path: &[PathSegment], name: &str) -> ManifestPath {
    let mut next = path.to_vec();
    next.push(PathSegment::key(name));
    next
}

/// How many of a string schema's filters a value fails. Effect reports every failed filter, each as
/// "Expected a valid value", so a value can earn several issues at one path.
type Filters<'a> = &'a dyn Fn(&[u16]) -> usize;

/// A string checked by filters: "Expected string" for another type, "Expected a valid value" per failed filter.
fn decode_string(
    value: &JsValue,
    path: &[PathSegment],
    issues: &mut Issues,
    filters: Filters<'_>,
) -> Option<String> {
    let Some(text) = value.as_str() else {
        issues.push(path, "Expected string");
        return None;
    };
    let failed = filters(text);
    for _ in 0..failed {
        issues.push(path, EXPECTED_VALID);
    }
    if failed == 0 { well_formed(text) } else { None }
}

/// `Schema.String.check(filter)`: one filter, which no string with a lone surrogate passes.
fn one(filter: fn(&str) -> bool) -> impl Fn(&[u16]) -> usize {
    move |units| usize::from(well_formed(units).is_none_or(|text| !filter(&text)))
}

/// `Schema.NonEmptyString.check(Schema.isTrimmed(), WellFormedUnicode)`, then `extra` if any. A lone surrogate
/// is neither empty nor whitespace, so the other filters see it as they would U+FFFD.
fn non_empty_trimmed_then(units: &[u16], extra: Option<fn(&str) -> bool>) -> usize {
    let text = lossy(units);
    usize::from(text.is_empty())
        + usize::from(!is_trimmed(&text))
        + usize::from(!super::value::is_well_formed(units))
        + extra.map_or(0, |filter| usize::from(!filter(&text)))
}

fn non_empty_trimmed(units: &[u16]) -> usize {
    non_empty_trimmed_then(units, None)
}

/// `ManifestPath`.
fn manifest_path(units: &[u16]) -> usize {
    non_empty_trimmed_then(units, Some(|text| !text.contains('\u{0}')))
}

/// `SemverRange`.
fn semver_range(units: &[u16]) -> usize {
    non_empty_trimmed_then(
        units,
        Some(erden_package_format::version_order::is_supported_range),
    )
}

/// `Schema.Array(item).check(filter)`: item issues first; the array's filter runs only on clean items.
fn decode_array(
    value: &JsValue,
    path: &[PathSegment],
    issues: &mut Issues,
    item: Filters<'_>,
    filter: &dyn Fn(&[String]) -> bool,
) -> Option<Vec<String>> {
    let JsValue::Array(items) = value else {
        issues.push(path, "Expected array");
        return None;
    };
    let before = issues.list.len();
    let mut decoded = Vec::new();
    for (index, element) in items.iter().enumerate() {
        let mut element_path = path.to_vec();
        element_path.push(PathSegment::Index(index));
        if let Some(text) = decode_string(element, &element_path, issues, item) {
            decoded.push(text);
        }
    }
    if issues.list.len() != before {
        return None;
    }
    if !filter(&decoded) {
        issues.push(path, EXPECTED_VALID);
        return None;
    }
    Some(decoded)
}

fn unique(values: &[String]) -> bool {
    values
        .iter()
        .enumerate()
        .all(|(index, value)| !values[..index].contains(value))
}

/// `Schema.Record(key, value)`: the keys are already checked by the preliminary rules.
fn decode_record<V>(
    value: &JsValue,
    path: &[PathSegment],
    issues: &mut Issues,
    item: ItemDecoder<'_, V>,
) -> Option<Vec<(String, V)>> {
    let Some(record) = value.as_record() else {
        issues.push(path, "Expected object");
        return None;
    };
    let before = issues.list.len();
    let mut decoded = Vec::new();
    for (key, element) in record.entries() {
        let mut element_path = path.to_vec();
        element_path.push(PathSegment::Key(key.clone()));
        if let Some(element) = item(element, &element_path, issues) {
            decoded.push((lossy(key), element));
        }
    }
    (issues.list.len() == before).then_some(decoded)
}

/// A record value's decoder.
type ItemDecoder<'a, V> = &'a dyn Fn(&JsValue, &[PathSegment], &mut Issues) -> Option<V>;

/// `lint`: its rules and its allowed imports, each when present.
type RawLint = (
    Option<Vec<(String, LintSeverity)>>,
    Option<Vec<(String, String)>>,
);

struct RawManifest {
    canonical_iri: String,
    alias: String,
    owned_iri_prefixes: Vec<String>,
    title: Option<String>,
    description: Option<String>,
    registry: Option<String>,
    outside_profile: Option<OutsideProfilePolicy>,
    provides: Option<Vec<String>>,
    requires_cli: Option<String>,
    sources: ManifestSources,
    citation_roots: Option<Vec<(String, String)>>,
    dependencies: Option<Vec<(String, String)>>,
    lint: Option<RawLint>,
    future_flags: Option<Vec<(String, bool)>>,
}

fn required<'a>(
    record: &'a JsObject,
    name: &str,
    path: &[PathSegment],
    issues: &mut Issues,
) -> Option<&'a JsValue> {
    let found = record.get(name);
    if found.is_none() {
        issues.push(&child(path, name), "Missing key");
    }
    found
}

fn decode_raw(value: &JsValue) -> Result<RawManifest, Vec<(ManifestPath, String)>> {
    let mut issues = Issues { list: Vec::new() };
    let root: ManifestPath = Vec::new();
    let Some(record) = value.as_record() else {
        return Err(vec![(root, "Expected object".to_owned())]);
    };
    let issues = &mut issues;
    if let Some(schema) = record.get("$schema")
        && schema.as_str() != Some(&js(MANIFEST_JSON_SCHEMA_URL)[..])
    {
        issues.push(
            &child(&root, "$schema"),
            &format!("Expected \"{MANIFEST_JSON_SCHEMA_URL}\""),
        );
    }
    // schemaVersion is the integer 1 here: the preliminary rules refuse anything else.
    let canonical_iri = required(record, "canonicalIri", &root, issues).and_then(|value| {
        decode_string(
            value,
            &child(&root, "canonicalIri"),
            issues,
            &one(is_canonical_ontology_iri),
        )
    });
    let alias = required(record, "alias", &root, issues).and_then(|value| {
        decode_string(value, &child(&root, "alias"), issues, &one(is_scoped_alias))
    });
    let owned_iri_prefixes =
        required(record, "ownedIriPrefixes", &root, issues).and_then(|value| {
            decode_array(
                value,
                &child(&root, "ownedIriPrefixes"),
                issues,
                &one(is_canonical_ontology_iri),
                &|items| !items.is_empty() && unique(items),
            )
        });
    let optional_string = |name: &str, issues: &mut Issues, filter: Filters<'_>| {
        record
            .get(name)
            .map(|value| decode_string(value, &child(&root, name), issues, filter))
    };
    let title = optional_string("title", issues, &non_empty_trimmed);
    let description = optional_string("description", issues, &non_empty_trimmed);
    let registry = optional_string("registry", issues, &one(is_registry_origin));
    let outside_profile =
        record
            .get("outsideProfile")
            .map(|value| match value.as_str().map(lossy).as_deref() {
                Some("refuse") => Some(OutsideProfilePolicy::Refuse),
                Some("report") => Some(OutsideProfilePolicy::Report),
                _ => {
                    issues.push(
                        &child(&root, "outsideProfile"),
                        "Expected \"refuse\" | \"report\"",
                    );
                    None
                }
            });
    let provides = record.get("provides").map(|value| {
        decode_array(
            value,
            &child(&root, "provides"),
            issues,
            &one(is_absolute_iri),
            &unique,
        )
    });
    let requires_cli = record.get("requires").map(|value| {
        let path = child(&root, "requires");
        let Some(requires) = value.as_record() else {
            issues.push(&path, "Expected object");
            return None;
        };
        required(requires, "cli", &path, issues).and_then(|cli| {
            decode_string(
                cli,
                &child(&path, "cli"),
                issues,
                &one(is_exact_tools_version),
            )
        })
    });
    let sources = required(record, "sources", &root, issues).and_then(|value| {
        let path = child(&root, "sources");
        let Some(sources) = value.as_record() else {
            issues.push(&path, "Expected object");
            return None;
        };
        let ontology = required(sources, "ontology", &path, issues).and_then(|value| {
            decode_array(
                value,
                &child(&path, "ontology"),
                issues,
                &manifest_path,
                &|items| !items.is_empty(),
            )
        });
        let shapes = sources.get("shapes").map(|value| {
            decode_array(
                value,
                &child(&path, "shapes"),
                issues,
                &manifest_path,
                &|_| true,
            )
        });
        let questions = sources.get("competencyQuestions").map(|value| {
            decode_array(
                value,
                &child(&path, "competencyQuestions"),
                issues,
                &manifest_path,
                &|_| true,
            )
        });
        Some(ManifestSources {
            ontology: ontology?,
            shapes: shapes.unwrap_or(Some(Vec::new()))?,
            competency_questions: questions.unwrap_or(Some(Vec::new()))?,
        })
    });
    let string_item = |filter: fn(&[u16]) -> usize| {
        move |value: &JsValue, path: &[PathSegment], issues: &mut Issues| {
            decode_string(value, path, issues, &filter)
        }
    };
    let citation_roots = record.get("citationRoots").map(|value| {
        decode_record(
            value,
            &child(&root, "citationRoots"),
            issues,
            &string_item(manifest_path),
        )
    });
    let dependencies = record.get("dependencies").map(|value| {
        decode_record(
            value,
            &child(&root, "dependencies"),
            issues,
            &string_item(semver_range),
        )
    });
    let lint = record.get("lint").map(|value| {
        let path = child(&root, "lint");
        let Some(lint) = value.as_record() else {
            issues.push(&path, "Expected object");
            return None;
        };
        let rules = lint.get("rules").map(|value| {
            decode_record(
                value,
                &child(&path, "rules"),
                issues,
                &|value, _, _| match value.as_str().map(lossy).as_deref() {
                    Some("off") => Some(LintSeverity::Off),
                    Some("warn") => Some(LintSeverity::Warn),
                    Some("error") => Some(LintSeverity::Error),
                    _ => None,
                },
            )
        });
        let allowed = lint.get("allowedImports").map(|value| {
            decode_record(
                value,
                &child(&path, "allowedImports"),
                issues,
                &string_item(non_empty_trimmed),
            )
        });
        Some((
            match rules {
                Some(rules) => Some(rules?),
                None => None,
            },
            match allowed {
                Some(allowed) => Some(allowed?),
                None => None,
            },
        ))
    });
    let future_flags = record.get("futureFlags").map(|value| {
        decode_record(
            value,
            &child(&root, "futureFlags"),
            issues,
            &|value, _, _| match value {
                JsValue::Bool(flag) => Some(*flag),
                _ => None,
            },
        )
    });
    if !issues.list.is_empty() {
        return Err(std::mem::take(&mut issues.list));
    }
    let unwrap = |value: Option<Option<String>>| value.map(|inner| inner.expect("decoded"));
    Ok(RawManifest {
        canonical_iri: canonical_iri.expect("decoded"),
        alias: alias.expect("decoded"),
        owned_iri_prefixes: owned_iri_prefixes.expect("decoded"),
        title: unwrap(title),
        description: unwrap(description),
        registry: unwrap(registry),
        outside_profile: outside_profile.map(|value| value.expect("decoded")),
        provides: provides.map(|value| value.expect("decoded")),
        requires_cli: unwrap(requires_cli),
        sources: sources.expect("decoded"),
        citation_roots: citation_roots.map(|value| value.expect("decoded")),
        dependencies: dependencies.map(|value| value.expect("decoded")),
        lint: lint.map(|value| value.expect("decoded")),
        future_flags: future_flags.map(|value| value.expect("decoded")),
    })
}

/// `sortedRecord`: sorted by UTF-16 order, then in the order JavaScript gives the rebuilt object.
fn sorted_record<V: Clone>(input: Option<&[(String, V)]>) -> Vec<(String, V)> {
    let mut entries: Vec<(String, V)> = input.map(<[_]>::to_vec).unwrap_or_default();
    entries.sort_by(|left, right| compare_js(&js(&left.0), &js(&right.0)));
    js_object_order(&entries)
}

fn sorted_strings(mut values: Vec<String>) -> Vec<String> {
    values.sort_by(|left, right| compare_js(&js(left), &js(right)));
    values
}

/// `normalizeManifest`.
fn normalize_manifest(raw: RawManifest) -> ManifestV1 {
    let rules = raw
        .lint
        .as_ref()
        .and_then(|lint| lint.0.clone())
        .unwrap_or_default();
    let allowed = raw
        .lint
        .as_ref()
        .and_then(|lint| lint.1.clone())
        .unwrap_or_default();
    ManifestV1 {
        canonical_iri: raw.canonical_iri,
        alias: raw.alias,
        owned_iri_prefixes: sorted_strings(raw.owned_iri_prefixes),
        title: raw.title,
        description: raw.description,
        registry: raw
            .registry
            .map(|registry| normalize_registry_origin(&registry).expect("checked registry origin")),
        outside_profile: raw.outside_profile,
        provides: raw
            .provides
            .filter(|values| !values.is_empty())
            .map(sorted_strings),
        requires_cli: raw.requires_cli,
        sources: raw.sources,
        citation_roots: sorted_record(raw.citation_roots.as_deref()),
        dependencies: sorted_record(raw.dependencies.as_deref()),
        lint: if rules.is_empty() && allowed.is_empty() {
            None
        } else {
            Some(ManifestLint {
                rules: sorted_record(Some(&rules)),
                allowed_imports: (!allowed.is_empty()).then(|| sorted_record(Some(&allowed))),
            })
        },
        future_flags: raw
            .future_flags
            .filter(|flags| !flags.is_empty())
            .map(|flags| sorted_record(Some(&flags))),
    }
}

fn validate_and_normalize(
    value: &JsValue,
    locations: &Locations,
    fallback: &SourceLocation,
    format: ManifestFormat,
    tools_version: Option<&str>,
) -> Result<ManifestV1, ManifestParseError> {
    if let Some(too_old) = cli_too_old_diagnostic(value, locations, fallback, tools_version) {
        return Err(ManifestParseError::new(vec![too_old]));
    }
    let mut preliminary = unknown_field_diagnostics(value, locations, fallback, format);
    preliminary.extend(requires_too_low_diagnostics(
        value,
        locations,
        fallback,
        &MANIFEST_FIELD_SINCE,
    ));
    preliminary.extend(schema_version_diagnostics(value, locations, fallback));
    preliminary.extend(dependency_identifier_diagnostics(
        value, locations, fallback,
    ));
    preliminary.extend(citation_root_name_diagnostics(value, locations, fallback));
    preliminary.extend(lint_rule_diagnostics(value, locations, fallback));
    preliminary.extend(future_flag_diagnostics(value, locations, fallback));
    if !preliminary.is_empty() {
        return Err(ManifestParseError::new(preliminary));
    }
    match decode_raw(value) {
        Ok(raw) => Ok(normalize_manifest(raw)),
        Err(issues) => Err(ManifestParseError::new(
            issues
                .into_iter()
                .map(|(path, message)| {
                    let location = location_for_path(locations, &path, fallback);
                    ManifestDiagnostic::new(DiagnosticCode::Validation, message, path, location)
                })
                .collect(),
        )),
    }
}

/// `normalizeManifestV1` of a JavaScript value. `tools_version` is what `declareErdenToolsVersion` declared.
pub fn normalize_manifest_v1(
    value: &JsValue,
    tools_version: Option<&str>,
) -> Result<ManifestV1, ManifestParseError> {
    let fallback = SourceLocation {
        file: "<manifest-value>".to_owned(),
        line: 1,
        column: 1,
        offset: 0,
    };
    let mut locations = Locations::new();
    locations.insert(Vec::new(), fallback.clone());
    validate_and_normalize(
        value,
        &locations,
        &fallback,
        ManifestFormat::Json,
        tools_version,
    )
}

// ---------------------------------------------------------------------------------------------------------------
// parseManifestText

/// `ResolvedManifestSourcesV1`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedManifestSources {
    pub ontology: Vec<String>,
    pub shapes: Vec<String>,
    pub competency_questions: Vec<String>,
}

/// `LoadedManifestV1`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoadedManifestV1 {
    pub format: ManifestFormat,
    pub file_path: String,
    pub project_root: String,
    pub manifest: ManifestV1,
    pub resolved_sources: ResolvedManifestSources,
    /// In JavaScript's key order of the record.
    pub resolved_citation_roots: Vec<(String, String)>,
}

/// `path.posix.resolve(...segments)` with `cwd` standing in for `process.cwd()`.
pub fn posix_resolve(cwd: &str, segments: &[&str]) -> String {
    let mut resolved = String::new();
    let mut absolute = false;
    for segment in segments.iter().rev().copied().chain(std::iter::once(cwd)) {
        if segment.is_empty() {
            continue;
        }
        resolved = if resolved.is_empty() {
            segment.to_owned()
        } else {
            format!("{segment}/{resolved}")
        };
        if segment.starts_with('/') {
            absolute = true;
            break;
        }
    }
    let mut parts: Vec<&str> = Vec::new();
    for part in resolved.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                if !absolute || !parts.is_empty() {
                    parts.pop();
                }
            }
            other => parts.push(other),
        }
    }
    format!("/{}", parts.join("/"))
}

fn posix_basename(path: &str) -> &str {
    let trimmed = path.trim_end_matches('/');
    trimmed.rsplit('/').next().unwrap_or("")
}

fn posix_dirname(path: &str) -> String {
    let trimmed = path.trim_end_matches('/');
    match trimmed.rfind('/') {
        Some(0) => "/".to_owned(),
        Some(index) => trimmed[..index].to_owned(),
        None if path.starts_with('/') => "/".to_owned(),
        None => ".".to_owned(),
    }
}

fn resolve_one(cwd: &str, project_root: &str, path: &str) -> String {
    if path.starts_with('/') {
        posix_resolve(cwd, &[path])
    } else {
        posix_resolve(cwd, &[project_root, path])
    }
}

/// The format parsers other than JSON. YAML and TOML hook in here.
fn parse_syntax(
    file_path: &str,
    text: &[u16],
    format: ManifestFormat,
) -> Result<ParsedSyntax, ManifestTextError> {
    match format {
        ManifestFormat::Json | ManifestFormat::Jsonc => json_syntax(file_path, text, format),
        ManifestFormat::Toml => super::toml::toml_syntax(file_path, text),
        ManifestFormat::Yaml => super::yaml::yaml_syntax(file_path, text),
    }
}

/// `parseManifestText({ filePath, text })` on POSIX. `cwd` is what `process.cwd()` returns, for a relative
/// `file_path`; `tools_version` is what the CLI declared with `declareErdenToolsVersion`.
pub fn parse_manifest_text(
    file_path: &str,
    text: &str,
    cwd: &str,
    tools_version: Option<&str>,
) -> Result<LoadedManifestV1, ManifestTextError> {
    std::thread::scope(|scope| {
        std::thread::Builder::new()
            .stack_size(PARSE_STACK_SIZE)
            .spawn_scoped(scope, || {
                parse_manifest_text_now(file_path, text, cwd, tools_version)
            })
            .expect("spawn the manifest parse thread")
            .join()
            .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
    })
}

/// The stack a manifest parse runs on. The syntax trees, the rules and the values they build recurse as deep as the
/// document nests (up to the stack budgets that model JavaScript's), so the parse must not depend on the caller's
/// stack (a runtime worker thread has 2 MiB). The memory is reserved, not committed.
const PARSE_STACK_SIZE: usize = 256 * 1024 * 1024;

fn parse_manifest_text_now(
    file_path: &str,
    text: &str,
    cwd: &str,
    tools_version: Option<&str>,
) -> Result<LoadedManifestV1, ManifestTextError> {
    let file_path = posix_resolve(cwd, &[file_path]);
    let filename = posix_basename(&file_path);
    let format = manifest_format_for_filename(filename)
        .or_else(|| manifest_format_for_explicit_filename(filename))
        .ok_or_else(|| ManifestTextError::UnsupportedFilename(filename.to_owned()))?;
    let text = text.strip_prefix('\u{FEFF}').unwrap_or(text);
    let units = js(text);
    let parsed = parse_syntax(&file_path, &units, format)?;
    let fallback = location_at_offset(&file_path, &units, 0);
    let manifest = validate_and_normalize(
        &parsed.value,
        &parsed.locations,
        &fallback,
        format,
        tools_version,
    )?;
    let project_root = posix_dirname(&file_path);
    let resolve = |paths: &[String]| -> Vec<String> {
        paths
            .iter()
            .map(|path| resolve_one(cwd, &project_root, path))
            .collect()
    };
    let resolved_sources = ResolvedManifestSources {
        ontology: resolve(&manifest.sources.ontology),
        shapes: resolve(&manifest.sources.shapes),
        competency_questions: resolve(&manifest.sources.competency_questions),
    };
    let mut roots: Vec<(String, String)> = manifest
        .citation_roots
        .iter()
        .map(|(name, path)| (name.clone(), resolve_one(cwd, &project_root, path)))
        .collect();
    roots.sort_by(|left, right| compare_js(&js(&left.0), &js(&right.0)));
    Ok(LoadedManifestV1 {
        format,
        file_path: file_path.clone(),
        project_root,
        resolved_citation_roots: js_object_order(&roots),
        manifest,
        resolved_sources,
    })
}

/// The `[path] -> location` key, exposed for the YAML and TOML parsers.
pub fn location_key(path: &[PathSegment]) -> String {
    path_key(path)
}
