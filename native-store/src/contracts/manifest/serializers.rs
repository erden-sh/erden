//! serializers.ts: the canonical JSON, YAML and TOML text of a manifest.

use super::diagnostics::ManifestParseError;
use super::model::{LintSeverity, ManifestV1, OutsideProfilePolicy};
use super::parsers::normalize_manifest_v1;
use super::rules::{MANIFEST_JSON_SCHEMA_URL, ManifestSerializationFormat};
use super::value::{JsObject, JsValue, compare_js, js, json_quote, json_stringify};

fn severity(value: LintSeverity) -> &'static str {
    match value {
        LintSeverity::Off => "off",
        LintSeverity::Warn => "warn",
        LintSeverity::Error => "error",
    }
}

fn outside(value: OutsideProfilePolicy) -> &'static str {
    match value {
        OutsideProfilePolicy::Refuse => "refuse",
        OutsideProfilePolicy::Report => "report",
    }
}

fn strings(values: &[String]) -> JsValue {
    JsValue::Array(values.iter().map(|value| JsValue::string(value)).collect())
}

fn record<V>(entries: &[(String, V)], value: impl Fn(&V) -> JsValue) -> JsValue {
    let mut object = JsObject::new();
    for (key, item) in entries {
        object.set(js(key), value(item));
    }
    JsValue::Object(object)
}

/// The `ManifestV1` object the TypeScript holds for this manifest.
pub fn manifest_to_js(manifest: &ManifestV1) -> JsValue {
    let mut object = JsObject::new();
    let mut set = |key: &str, value: JsValue| object.set(js(key), value);
    set("schemaVersion", JsValue::Number(1.0));
    set("canonicalIri", JsValue::string(&manifest.canonical_iri));
    set("alias", JsValue::string(&manifest.alias));
    set("ownedIriPrefixes", strings(&manifest.owned_iri_prefixes));
    if let Some(title) = &manifest.title {
        set("title", JsValue::string(title));
    }
    if let Some(description) = &manifest.description {
        set("description", JsValue::string(description));
    }
    if let Some(registry) = &manifest.registry {
        set("registry", JsValue::string(registry));
    }
    if let Some(policy) = manifest.outside_profile {
        set("outsideProfile", JsValue::string(outside(policy)));
    }
    if let Some(provides) = &manifest.provides {
        set("provides", strings(provides));
    }
    if let Some(cli) = &manifest.requires_cli {
        set(
            "requires",
            record(&[("cli".to_owned(), cli.clone())], |value| {
                JsValue::string(value)
            }),
        );
    }
    let mut sources = JsObject::new();
    sources.set(js("ontology"), strings(&manifest.sources.ontology));
    sources.set(js("shapes"), strings(&manifest.sources.shapes));
    sources.set(
        js("competencyQuestions"),
        strings(&manifest.sources.competency_questions),
    );
    set("sources", JsValue::Object(sources));
    set(
        "citationRoots",
        record(&manifest.citation_roots, |value| JsValue::string(value)),
    );
    set(
        "dependencies",
        record(&manifest.dependencies, |value| JsValue::string(value)),
    );
    if let Some(lint) = &manifest.lint {
        let mut object = JsObject::new();
        object.set(
            js("rules"),
            record(&lint.rules, |value| JsValue::string(severity(*value))),
        );
        if let Some(allowed) = &lint.allowed_imports {
            object.set(
                js("allowedImports"),
                record(allowed, |value| JsValue::string(value)),
            );
        }
        set("lint", JsValue::Object(object));
    }
    if let Some(flags) = &manifest.future_flags {
        set("futureFlags", record(flags, |value| JsValue::Bool(*value)));
    }
    JsValue::Object(object)
}

fn sorted<V: Clone>(entries: &[(String, V)]) -> Vec<(String, V)> {
    let mut entries = entries.to_vec();
    entries.sort_by(|left, right| compare_js(&js(&left.0), &js(&right.0)));
    entries
}

fn canonical_object(manifest: &ManifestV1) -> JsValue {
    let mut object = JsObject::new();
    let mut set = |key: &str, value: JsValue| object.set(js(key), value);
    set("$schema", JsValue::string(MANIFEST_JSON_SCHEMA_URL));
    set("schemaVersion", JsValue::Number(1.0));
    set("canonicalIri", JsValue::string(&manifest.canonical_iri));
    set("alias", JsValue::string(&manifest.alias));
    set("ownedIriPrefixes", strings(&manifest.owned_iri_prefixes));
    if let Some(title) = &manifest.title {
        set("title", JsValue::string(title));
    }
    if let Some(description) = &manifest.description {
        set("description", JsValue::string(description));
    }
    if let Some(registry) = &manifest.registry {
        set("registry", JsValue::string(registry));
    }
    if let Some(policy) = manifest.outside_profile {
        set("outsideProfile", JsValue::string(outside(policy)));
    }
    if let Some(provides) = &manifest.provides {
        set("provides", strings(provides));
    }
    if let Some(cli) = &manifest.requires_cli {
        set(
            "requires",
            record(&[("cli".to_owned(), cli.clone())], |value| {
                JsValue::string(value)
            }),
        );
    }
    let mut sources = JsObject::new();
    sources.set(js("ontology"), strings(&manifest.sources.ontology));
    if !manifest.sources.shapes.is_empty() {
        sources.set(js("shapes"), strings(&manifest.sources.shapes));
    }
    if !manifest.sources.competency_questions.is_empty() {
        sources.set(
            js("competencyQuestions"),
            strings(&manifest.sources.competency_questions),
        );
    }
    set("sources", JsValue::Object(sources));
    if !manifest.citation_roots.is_empty() {
        set(
            "citationRoots",
            record(&sorted(&manifest.citation_roots), |value| {
                JsValue::string(value)
            }),
        );
    }
    if !manifest.dependencies.is_empty() {
        set(
            "dependencies",
            record(&sorted(&manifest.dependencies), |value| {
                JsValue::string(value)
            }),
        );
    }
    if let Some(lint) = &manifest.lint {
        let mut object = JsObject::new();
        if !lint.rules.is_empty() {
            object.set(
                js("rules"),
                record(&sorted(&lint.rules), |value| {
                    JsValue::string(severity(*value))
                }),
            );
        }
        if let Some(allowed) = &lint.allowed_imports {
            object.set(
                js("allowedImports"),
                record(&sorted(allowed), |value| JsValue::string(value)),
            );
        }
        set("lint", JsValue::Object(object));
    }
    if let Some(flags) = &manifest.future_flags {
        set(
            "futureFlags",
            record(&sorted(flags), |value| JsValue::Bool(*value)),
        );
    }
    JsValue::Object(object)
}

fn quoted(value: &str) -> String {
    json_quote(&js(value))
}

fn yaml_quoted(value: &str) -> String {
    let mut out = String::new();
    for character in quoted(value).chars() {
        if matches!(character as u32, 0x7f..=0x9f | 0xfffe | 0xffff) {
            out.push_str(&format!("\\u{:04x}", character as u32));
        } else {
            out.push(character);
        }
    }
    out
}

fn toml_quoted(value: &str) -> String {
    quoted(value).replace('\u{7f}', "\\u007f")
}

fn yaml_array(lines: &mut Vec<String>, indentation: &str, values: &[String]) {
    for value in values {
        lines.push(format!("{indentation}- {}", yaml_quoted(value)));
    }
}

fn serialize_yaml(manifest: &ManifestV1) -> String {
    let mut lines = vec![
        "schemaVersion: 1".to_owned(),
        format!("canonicalIri: {}", yaml_quoted(&manifest.canonical_iri)),
        format!("alias: {}", yaml_quoted(&manifest.alias)),
        "ownedIriPrefixes:".to_owned(),
    ];
    yaml_array(&mut lines, "  ", &manifest.owned_iri_prefixes);
    if let Some(title) = &manifest.title {
        lines.push(format!("title: {}", yaml_quoted(title)));
    }
    if let Some(description) = &manifest.description {
        lines.push(format!("description: {}", yaml_quoted(description)));
    }
    if let Some(registry) = &manifest.registry {
        lines.push(format!("registry: {}", yaml_quoted(registry)));
    }
    if let Some(policy) = manifest.outside_profile {
        lines.push(format!("outsideProfile: {}", yaml_quoted(outside(policy))));
    }
    if let Some(provides) = &manifest.provides {
        lines.push("provides:".to_owned());
        yaml_array(&mut lines, "  ", provides);
    }
    if let Some(cli) = &manifest.requires_cli {
        lines.push("requires:".to_owned());
        lines.push(format!("  cli: {}", yaml_quoted(cli)));
    }
    lines.push("sources:".to_owned());
    lines.push("  ontology:".to_owned());
    yaml_array(&mut lines, "    ", &manifest.sources.ontology);
    if !manifest.sources.shapes.is_empty() {
        lines.push("  shapes:".to_owned());
        yaml_array(&mut lines, "    ", &manifest.sources.shapes);
    }
    if !manifest.sources.competency_questions.is_empty() {
        lines.push("  competencyQuestions:".to_owned());
        yaml_array(&mut lines, "    ", &manifest.sources.competency_questions);
    }
    if !manifest.citation_roots.is_empty() {
        lines.push("citationRoots:".to_owned());
        for (name, path) in sorted(&manifest.citation_roots) {
            lines.push(format!("  {}: {}", yaml_quoted(&name), yaml_quoted(&path)));
        }
    }
    if !manifest.dependencies.is_empty() {
        lines.push("dependencies:".to_owned());
        for (name, range) in sorted(&manifest.dependencies) {
            lines.push(format!("  {}: {}", yaml_quoted(&name), yaml_quoted(&range)));
        }
    }
    if let Some(lint) = &manifest.lint {
        lines.push("lint:".to_owned());
        let rules: Vec<(String, String)> = lint
            .rules
            .iter()
            .map(|(name, value)| (name.clone(), severity(*value).to_owned()))
            .collect();
        let allowed = lint.allowed_imports.clone().unwrap_or_default();
        for (name, map) in [("rules", rules), ("allowedImports", allowed)] {
            if !map.is_empty() {
                lines.push(format!("  {name}:"));
                for (key, value) in sorted(&map) {
                    lines.push(format!(
                        "    {}: {}",
                        yaml_quoted(&key),
                        yaml_quoted(&value)
                    ));
                }
            }
        }
    }
    if let Some(flags) = &manifest.future_flags {
        lines.push("futureFlags:".to_owned());
        // `Object.entries(sortedFlags(...))`: flag names are never integer-like, so this is the sorted order.
        for (flag, enabled) in sorted(flags) {
            lines.push(format!("  {}: {enabled}", yaml_quoted(&flag)));
        }
    }
    format!("{}\n", lines.join("\n"))
}

fn toml_array(values: &[String]) -> String {
    format!(
        "[{}]",
        values
            .iter()
            .map(|value| toml_quoted(value))
            .collect::<Vec<_>>()
            .join(", ")
    )
}

fn serialize_toml(manifest: &ManifestV1) -> String {
    let mut lines = vec![
        "schemaVersion = 1".to_owned(),
        format!("canonicalIri = {}", toml_quoted(&manifest.canonical_iri)),
        format!("alias = {}", toml_quoted(&manifest.alias)),
        format!(
            "ownedIriPrefixes = {}",
            toml_array(&manifest.owned_iri_prefixes)
        ),
    ];
    if let Some(title) = &manifest.title {
        lines.push(format!("title = {}", toml_quoted(title)));
    }
    if let Some(description) = &manifest.description {
        lines.push(format!("description = {}", toml_quoted(description)));
    }
    if let Some(registry) = &manifest.registry {
        lines.push(format!("registry = {}", toml_quoted(registry)));
    }
    if let Some(policy) = manifest.outside_profile {
        lines.push(format!("outsideProfile = {}", toml_quoted(outside(policy))));
    }
    if let Some(provides) = &manifest.provides {
        lines.push(format!("provides = {}", toml_array(provides)));
    }
    lines.push(String::new());
    lines.push("[sources]".to_owned());
    lines.push(format!(
        "ontology = {}",
        toml_array(&manifest.sources.ontology)
    ));
    if !manifest.sources.shapes.is_empty() {
        lines.push(format!("shapes = {}", toml_array(&manifest.sources.shapes)));
    }
    if !manifest.sources.competency_questions.is_empty() {
        lines.push(format!(
            "competencyQuestions = {}",
            toml_array(&manifest.sources.competency_questions)
        ));
    }
    if let Some(cli) = &manifest.requires_cli {
        lines.push(String::new());
        lines.push("[requires]".to_owned());
        lines.push(format!("cli = {}", toml_quoted(cli)));
    }
    if !manifest.citation_roots.is_empty() {
        lines.push(String::new());
        lines.push("[citationRoots]".to_owned());
        for (name, path) in sorted(&manifest.citation_roots) {
            lines.push(format!("{} = {}", toml_quoted(&name), toml_quoted(&path)));
        }
    }
    if !manifest.dependencies.is_empty() {
        lines.push(String::new());
        lines.push("[dependencies]".to_owned());
        for (name, range) in sorted(&manifest.dependencies) {
            lines.push(format!("{} = {}", toml_quoted(&name), toml_quoted(&range)));
        }
    }
    if let Some(lint) = &manifest.lint {
        let rules: Vec<(String, String)> = lint
            .rules
            .iter()
            .map(|(name, value)| (name.clone(), severity(*value).to_owned()))
            .collect();
        let allowed = lint.allowed_imports.clone().unwrap_or_default();
        for (name, map) in [("rules", rules), ("allowedImports", allowed)] {
            if !map.is_empty() {
                lines.push(String::new());
                lines.push(format!("[lint.{name}]"));
                for (key, value) in sorted(&map) {
                    lines.push(format!("{} = {}", toml_quoted(&key), toml_quoted(&value)));
                }
            }
        }
    }
    if let Some(flags) = &manifest.future_flags {
        lines.push(String::new());
        lines.push("[futureFlags]".to_owned());
        for (flag, enabled) in sorted(flags) {
            lines.push(format!("{} = {enabled}", toml_quoted(&flag)));
        }
    }
    format!("{}\n", lines.join("\n"))
}

/// `serializeManifestV1(manifest, format)`: the manifest is normalized first, as the TypeScript does with its input.
pub fn serialize_manifest_v1(
    manifest: &ManifestV1,
    format: ManifestSerializationFormat,
) -> Result<String, ManifestParseError> {
    serialize_manifest_value(&manifest_to_js(manifest), format)
}

/// `serializeManifestV1` of an arbitrary JavaScript value.
pub fn serialize_manifest_value(
    value: &JsValue,
    format: ManifestSerializationFormat,
) -> Result<String, ManifestParseError> {
    let manifest = normalize_manifest_v1(value, None)?;
    Ok(match format {
        ManifestSerializationFormat::Json | ManifestSerializationFormat::Jsonc => {
            format!("{}\n", json_stringify(&canonical_object(&manifest), 2))
        }
        ManifestSerializationFormat::Yml | ManifestSerializationFormat::Yaml => {
            serialize_yaml(&manifest)
        }
        ManifestSerializationFormat::Toml => serialize_toml(&manifest),
    })
}
