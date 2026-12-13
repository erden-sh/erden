//! codec.ts: the canonical erden.lock YAML writer and the strict reader. A lock is accepted only when the canonical
//! rendering of its decoded value gives back exactly its bytes, so every failure is a matter of classification: the
//! checks run in the TypeScript's order (size, UTF-8, BOM and CR, directives, the strict YAML parse, the node
//! inspection, the version, the schema, the truth rules, and last the round trip).

use super::model::*;
use super::schema::{decode_lockfile_structure, decode_lockfile_structure_typed};
use super::truth::assert_lockfile_truth;
use crate::js::json_string;
use crate::yaml::{self, Node, NodeKind, ScalarValue, SeqItem, Value};

fn syntax(message: &str) -> LockfileError {
    LockfileError::new(LockfileErrorCode::Syntax, message)
}

fn render_direct_dependencies(lock: &LockfileV1, lines: &mut Vec<String>) {
    if lock.direct_dependencies.is_empty() {
        lines.push("directDependencies: []".to_owned());
        return;
    }
    lines.push("directDependencies:".to_owned());
    for direct in &lock.direct_dependencies {
        lines.push(format!(
            "  - identifier: {}",
            json_string(&direct.identifier)
        ));
        lines.push(format!("    requested: {}", json_string(&direct.requested)));
        lines.push(format!(
            "    canonicalIri: {}",
            json_string(&direct.canonical_iri)
        ));
        lines.push(format!("    version: {}", json_string(&direct.version)));
        lines.push(format!(
            "    archiveSha256: {}",
            json_string(&direct.archive_sha256)
        ));
    }
}

fn render_alias_mappings(lock: &LockfileV1, lines: &mut Vec<String>) {
    if lock.alias_mappings.is_empty() {
        lines.push("aliasMappings: []".to_owned());
        return;
    }
    lines.push("aliasMappings:".to_owned());
    for mapping in &lock.alias_mappings {
        lines.push(format!("  - alias: {}", json_string(&mapping.alias)));
        lines.push(format!(
            "    canonicalIri: {}",
            json_string(&mapping.canonical_iri)
        ));
    }
}

fn render_packages(lock: &LockfileV1, lines: &mut Vec<String>) {
    if lock.packages.is_empty() {
        lines.push("packages: []".to_owned());
        return;
    }
    lines.push("packages:".to_owned());
    for node in &lock.packages {
        lines.push(format!(
            "  - canonicalIri: {}",
            json_string(&node.canonical_iri)
        ));
        lines.push(format!("    version: {}", json_string(&node.version)));
        lines.push(format!(
            "    archiveSha256: {}",
            json_string(&node.archive_sha256)
        ));
        if node.dependencies.is_empty() {
            lines.push("    dependencies: []".to_owned());
        } else {
            lines.push("    dependencies:".to_owned());
            for edge in &node.dependencies {
                lines.push(format!(
                    "      - requested: {}",
                    json_string(&edge.requested)
                ));
                lines.push(format!(
                    "        canonicalIri: {}",
                    json_string(&edge.canonical_iri)
                ));
                lines.push(format!("        version: {}", json_string(&edge.version)));
                lines.push(format!(
                    "        archiveSha256: {}",
                    json_string(&edge.archive_sha256)
                ));
            }
        }
    }
}

/// `renderLockfile`: the canonical text of an already checked lock.
pub fn render_lockfile(lock: &LockfileV1) -> String {
    let mut lines = vec![
        format!("lockfileVersion: {LOCKFILE_VERSION}"),
        format!(
            "registryOrigin: {}",
            lock.registry_origin
                .as_deref()
                .map_or_else(|| "null".to_owned(), json_string)
        ),
        format!(
            "manifestDependencySha256: {}",
            json_string(&lock.manifest_dependency_sha256)
        ),
        "root:".to_owned(),
        format!("  canonicalIri: {}", json_string(&lock.root.canonical_iri)),
        format!("  alias: {}", json_string(&lock.root.alias)),
    ];
    render_direct_dependencies(lock, &mut lines);
    render_alias_mappings(lock, &mut lines);
    render_packages(lock, &mut lines);
    lines.push("toolchain:".to_owned());
    lines.push("  validator:".to_owned());
    lines.push(format!(
        "    version: {}",
        json_string(&lock.toolchain.validator.version)
    ));
    lines.push(format!(
        "    sha256: {}",
        json_string(&lock.toolchain.validator.sha256)
    ));
    lines.push("  reasoner:".to_owned());
    lines.push(format!(
        "    version: {}",
        json_string(&lock.toolchain.reasoner.version)
    ));
    lines.push(format!(
        "    sha256: {}",
        json_string(&lock.toolchain.reasoner.sha256)
    ));
    lines.push("counts:".to_owned());
    lines.push(format!(
        "  directDependencies: {}",
        lock.counts.direct_dependencies
    ));
    lines.push(format!("  aliasMappings: {}", lock.counts.alias_mappings));
    lines.push(format!("  packages: {}", lock.counts.packages));
    lines.push(format!("  edges: {}", lock.counts.edges));
    let mut text = lines.join("\n");
    text.push('\n');
    text
}

/// `decodeLockfileValue` on a typed value: the schema (with its collection preflight), then the truth rules.
pub fn decode_lockfile_value(lock: LockfileV1) -> Result<LockfileV1, LockfileError> {
    decode_lockfile_structure_typed(&lock)?;
    assert_lockfile_truth(&lock)?;
    Ok(lock)
}

/// `serializeLockfile`.
pub fn serialize_lockfile(lock: &LockfileV1) -> Result<String, LockfileError> {
    decode_lockfile_structure_typed(lock)?;
    assert_lockfile_truth(lock)?;
    let rendered = render_lockfile(lock);
    if rendered.len() > limits::MAX_BYTES {
        return Err(LockfileError::new(
            LockfileErrorCode::Truth,
            "The canonical erden.lock output exceeds the v1 byte bound",
        ));
    }
    parse_lockfile(rendered.as_bytes())?;
    Ok(rendered)
}

/// `serializeLockfileBytes`.
pub fn serialize_lockfile_bytes(lock: &LockfileV1) -> Result<Vec<u8>, LockfileError> {
    serialize_lockfile(lock).map(String::into_bytes)
}

/// The directive test `/^(?:%YAML|%TAG|---|\.\.\.)(?:[ \t]|$)/mu`: with the `m` flag a line starts after any line
/// terminator (LF, CR, U+2028, U+2029) and `$` matches before one.
fn has_document_directive(text: &str) -> bool {
    let is_terminator = |c: char| matches!(c, '\n' | '\r' | '\u{2028}' | '\u{2029}');
    let mut line_start = 0;
    let check = |start: usize| {
        let rest = &text[start..];
        ["%YAML", "%TAG", "---", "..."].iter().any(|prefix| {
            rest.strip_prefix(prefix).is_some_and(|after| {
                after.is_empty()
                    || after.starts_with([' ', '\t'])
                    || after.starts_with(is_terminator)
            })
        })
    };
    if check(0) {
        return true;
    }
    for (index, character) in text.char_indices() {
        if is_terminator(character) {
            line_start = index + character.len_utf8();
            if check(line_start) {
                return true;
            }
        }
    }
    let _ = line_start;
    false
}

fn decorated(node: &Node) -> bool {
    matches!(node.kind, NodeKind::Alias(_))
        || node.anchor.is_some()
        || node.tag.is_some()
        || node.comment.is_some()
        || node.comment_before.is_some()
}

enum Pending<'a> {
    Node(&'a Node),
    /// A pair inside a sequence: the TypeScript pushes it but, not being a node, never descends into it.
    SeqPair,
}

/// `inspectYamlNode`.
fn inspect_yaml_node(root: Option<&Node>) -> Result<(), LockfileError> {
    let mut pending: Vec<(Pending<'_>, usize)> = root
        .map(|node| (Pending::Node(node), 1))
        .into_iter()
        .collect();
    let mut visited = 0usize;
    while let Some((item, depth)) = pending.pop() {
        visited += 1;
        if visited > limits::MAX_YAML_NODES {
            return Err(syntax("erden.lock exceeds the YAML node bound"));
        }
        if depth > limits::MAX_GRAPH_DEPTH {
            return Err(syntax("erden.lock exceeds the YAML depth bound"));
        }
        let Pending::Node(node) = item else {
            continue;
        };
        if decorated(node) {
            return Err(syntax(
                "erden.lock does not allow YAML aliases, anchors, explicit tags, or comments",
            ));
        }
        match &node.kind {
            NodeKind::Scalar(ScalarValue::String(value))
                if value.len() > limits::MAX_SCALAR_BYTES =>
            {
                return Err(syntax("erden.lock exceeds the YAML scalar byte bound"));
            }
            // Node.js counts a lone surrogate as the three UTF-8 bytes of U+FFFD, as the lossy text does.
            NodeKind::Scalar(ScalarValue::IllFormed(units))
                if String::from_utf16_lossy(units).len() > limits::MAX_SCALAR_BYTES =>
            {
                return Err(syntax("erden.lock exceeds the YAML scalar byte bound"));
            }
            NodeKind::Map(pairs) => {
                for pair in pairs {
                    if pair.comment.is_some() || pair.comment_before.is_some() {
                        return Err(syntax("erden.lock does not allow YAML comments"));
                    }
                    let key = match &pair.key.kind {
                        NodeKind::Scalar(ScalarValue::String(key)) => key.clone(),
                        NodeKind::Scalar(ScalarValue::IllFormed(units)) => {
                            String::from_utf16_lossy(units)
                        }
                        _ => return Err(syntax("erden.lock mapping keys must be strings")),
                    };
                    if pair.key.anchor.is_some() || pair.key.tag.is_some() {
                        return Err(syntax(
                            "erden.lock does not allow tagged or anchored mapping keys",
                        ));
                    }
                    if matches!(
                        key.as_str(),
                        "<<" | "__proto__" | "constructor" | "prototype"
                    ) {
                        return Err(syntax("erden.lock contains an unsafe or merge mapping key"));
                    }
                    pending.push((Pending::Node(&pair.key), depth + 1));
                    if let Some(value) = &pair.value {
                        pending.push((Pending::Node(value), depth + 1));
                    }
                }
            }
            NodeKind::Seq(items) => {
                for item in items {
                    match item {
                        SeqItem::Node(child) => pending.push((Pending::Node(child), depth + 1)),
                        SeqItem::Pair(_) => pending.push((Pending::SeqPair, depth + 1)),
                    }
                }
            }
            _ => {}
        }
    }
    Ok(())
}

/// `parseLockfile` of bytes.
pub fn parse_lockfile(bytes: &[u8]) -> Result<LockfileV1, LockfileError> {
    if bytes.len() > limits::MAX_BYTES {
        return Err(syntax("erden.lock exceeds the maximum byte size"));
    }
    let text = std::str::from_utf8(bytes).map_err(|_| syntax("erden.lock is not valid UTF-8"))?;
    parse_lockfile_text(text)
}

/// `parseLockfile` of a string (always well formed in Rust).
pub fn parse_lockfile_text(text: &str) -> Result<LockfileV1, LockfileError> {
    if text.len() > limits::MAX_BYTES {
        return Err(syntax("erden.lock exceeds the maximum byte size"));
    }
    if text.starts_with('\u{feff}') || text.contains('\r') {
        return Err(syntax(
            "erden.lock must be well-formed UTF-8 with LF line endings and no BOM",
        ));
    }
    if has_document_directive(text) {
        return Err(syntax(
            "erden.lock exceeds its byte bound or uses YAML document directives",
        ));
    }
    let document = yaml::parse_document(text);
    if !document.errors.is_empty() || !document.warnings.is_empty() || document.contents.is_none() {
        return Err(syntax("erden.lock is not one strict YAML 1.2 document"));
    }
    inspect_yaml_node(document.contents.as_ref())?;
    let value = yaml::to_js(&document, 0)
        .map_err(|_| syntax("erden.lock YAML values could not be decoded safely"))?;
    if let Value::Map(entries) = &value
        && let Some((_, version)) = entries
            .iter()
            .rev()
            .find(|(key, _)| key == "lockfileVersion")
        && !matches!(version, Value::Number(number) if *number == f64::from(LOCKFILE_VERSION))
    {
        return Err(LockfileError::new(
            LockfileErrorCode::Version,
            "erden.lock uses an unsupported lockfile version",
        ));
    }
    let lock = decode_lockfile_structure(&value)?;
    assert_lockfile_truth(&lock)?;
    if render_lockfile(&lock) != text {
        return Err(LockfileError::new(
            LockfileErrorCode::Noncanonical,
            "erden.lock bytes do not use the canonical v1 YAML representation",
        ));
    }
    Ok(lock)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn directives() {
        assert!(has_document_directive("---\n"));
        assert!(has_document_directive("a: 1\n... \n"));
        assert!(has_document_directive("a: 1\u{2028}%YAML"));
        assert!(!has_document_directive("a: ---\n"));
        assert!(!has_document_directive("----\n"));
    }
}
