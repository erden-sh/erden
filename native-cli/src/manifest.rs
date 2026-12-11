//! The manifest and lock checks of the project-state inspection, for the manifests the front takes: a strict subset
//! of what packages/contracts/src/manifest accepts. A manifest outside the subset is not refused here; the front hands
//! the command to the Node.js CLI, which decides. So every rule below may be stricter than the contract, never looser.

use std::collections::BTreeMap;
use std::fmt;

use serde::de::{self, Deserialize, Deserializer, MapAccess, SeqAccess, Visitor};
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::generated::EMPTY_LOCK_TAIL;
use crate::hex;

const SCHEMA_URL: &str = "https://erden.dev/schemas/manifest/v1.json";
/// `LOCKFILE_LIMITS.maxScalarBytes`: the canonical IRI and alias are lock scalars.
const MAX_LOCK_SCALAR_BYTES: usize = 1_024;

/// What the lock check needs from an accepted manifest.
#[derive(Debug, PartialEq, Eq)]
pub struct Identity {
    pub canonical_iri: String,
    pub alias: String,
}

/// The identity of a manifest the front takes, or None for any other manifest. The manifest is JSON (no byte order
/// mark, no duplicate key) with these fields only: `$schema` (the v1 URL), `schemaVersion` 1, `canonicalIri`,
/// `alias`, `ownedIriPrefixes`, `title`, `description`, `sources` and an empty `dependencies`.
pub fn accepted(bytes: &[u8]) -> Option<Identity> {
    let text = std::str::from_utf8(bytes).ok()?;
    if text.starts_with('\u{feff}') {
        return None;
    }
    let Strict(value) = serde_json::from_str(text).ok()?;
    let object = value.as_object()?;
    for key in object.keys() {
        if !matches!(
            key.as_str(),
            "$schema"
                | "schemaVersion"
                | "canonicalIri"
                | "alias"
                | "ownedIriPrefixes"
                | "title"
                | "description"
                | "sources"
                | "dependencies"
        ) {
            return None;
        }
    }
    if let Some(schema) = object.get("$schema")
        && schema.as_str() != Some(SCHEMA_URL)
    {
        return None;
    }
    if object.get("schemaVersion")?.as_u64() != Some(1) {
        return None;
    }
    let canonical_iri = object.get("canonicalIri")?.as_str()?;
    let alias = object.get("alias")?.as_str()?;
    if !canonical_iri_shape(canonical_iri)
        || canonical_iri.len() > MAX_LOCK_SCALAR_BYTES
        || !scoped_alias(alias)
        || alias.len() > MAX_LOCK_SCALAR_BYTES
    {
        return None;
    }
    let prefixes = object.get("ownedIriPrefixes")?.as_array()?;
    if prefixes.is_empty() {
        return None;
    }
    let mut seen = Vec::with_capacity(prefixes.len());
    for prefix in prefixes {
        let prefix = prefix.as_str()?;
        // The report echoes the prefixes, and the CLI refuses a report whose prefixes are not strictly sorted
        // (decodeCheckProjectReport): an unsorted list is the Node.js CLI's to refuse. The prefixes are ASCII, so
        // byte order is JavaScript's string order.
        if !canonical_iri_shape(prefix) || seen.last().is_some_and(|last| *last >= prefix) {
            return None;
        }
        seen.push(prefix);
    }
    for key in ["title", "description"] {
        if let Some(value) = object.get(key)
            && !trimmed_text(value.as_str()?)
        {
            return None;
        }
    }
    let sources = object.get("sources")?.as_object()?;
    for (key, value) in sources {
        if !matches!(key.as_str(), "ontology" | "shapes" | "competencyQuestions") {
            return None;
        }
        for path in value.as_array()? {
            let path = path.as_str()?;
            if !trimmed_text(path) || path.contains('\0') {
                return None;
            }
        }
    }
    if sources.get("ontology")?.as_array()?.is_empty() {
        return None;
    }
    if let Some(dependencies) = object.get("dependencies")
        && !dependencies.as_object()?.is_empty()
    {
        return None;
    }
    Some(Identity {
        canonical_iri: canonical_iri.to_owned(),
        alias: alias.to_owned(),
    })
}

/// The canonical erden.lock of a project without dependencies, as `erden install` writes it for this toolchain. A
/// lock with these exact bytes is canonical and current; any other lock goes to the Node.js CLI.
pub fn empty_lock(identity: &Identity) -> Vec<u8> {
    let canonical_iri = json_string(&identity.canonical_iri);
    let alias = json_string(&identity.alias);
    let projection = format!(
        "{{\"canonicalIri\":{canonical_iri},\"alias\":{alias},\"registryOrigin\":null,\"dependencies\":[]}}\n"
    );
    let digest = hex(&Sha256::digest(projection.as_bytes()));
    format!(
        "lockfileVersion: 1\nregistryOrigin: null\nmanifestDependencySha256: \"{digest}\"\nroot:\n  canonicalIri: {canonical_iri}\n  alias: {alias}\n{EMPTY_LOCK_TAIL}"
    )
    .into_bytes()
}

fn json_string(value: &str) -> String {
    serde_json::to_string(value).unwrap_or_default()
}

/// Non-empty with nothing to trim: no leading or trailing character that `String.prototype.trim` removes. Rust's
/// `White_Space` plus U+FEFF covers the JavaScript set (and U+0085 besides, which only makes this stricter).
fn trimmed_text(value: &str) -> bool {
    let removable = |character: char| character.is_whitespace() || character == '\u{feff}';
    match (value.chars().next(), value.chars().next_back()) {
        (Some(first), Some(last)) => !removable(first) && !removable(last),
        _ => false,
    }
}

/// `^@[a-z0-9][a-z0-9-]*/[a-z0-9][a-z0-9-]*$`, the contract's scoped alias.
fn scoped_alias(value: &str) -> bool {
    let Some(rest) = value.strip_prefix('@') else {
        return false;
    };
    let Some((scope, name)) = rest.split_once('/') else {
        return false;
    };
    let part = |text: &str| {
        let mut characters = text.chars();
        matches!(characters.next(), Some(first) if first.is_ascii_lowercase() || first.is_ascii_digit())
            && characters.all(|character| {
                character.is_ascii_lowercase() || character.is_ascii_digit() || character == '-'
            })
    };
    part(scope) && part(name)
}

/// Characters a WHATWG URL serializer keeps as they are in the path of an http(s) URL; `%` is left out so that no
/// percent-encoding (or `%2e` dot segment) has to be reasoned about.
fn path_character(character: char) -> bool {
    character.is_ascii_alphanumeric() || "-._~!$&'()*+,;=:@/".contains(character)
}

/// An IRI shape that is certainly canonical under the contract's `isCanonicalOntologyIri` (the WHATWG serialization,
/// host letters in any case): `http://` or `https://`, a DNS host of ASCII letters, digits and inner hyphens whose
/// last label starts with a letter (so it is no IPv4 address) and no label is punycode, no user, port or query, a path
/// of plain characters without dot segments, and an optional fragment. Anything else is not claimed either way.
pub fn canonical_iri_shape(value: &str) -> bool {
    let Some(rest) = value
        .strip_prefix("https://")
        .or_else(|| value.strip_prefix("http://"))
    else {
        return false;
    };
    let Some(slash) = rest.find(['/', '?', '#']) else {
        return false;
    };
    if !rest[slash..].starts_with('/') {
        return false;
    }
    let host = &rest[..slash];
    let labels: Vec<&str> = host.split('.').collect();
    let label_ok = |label: &str| {
        let bytes = label.as_bytes();
        !bytes.is_empty()
            && bytes
                .iter()
                .all(|byte| byte.is_ascii_alphanumeric() || *byte == b'-')
            && bytes[0].is_ascii_alphanumeric()
            && bytes[bytes.len() - 1].is_ascii_alphanumeric()
            && !label.to_ascii_lowercase().starts_with("xn--")
    };
    if !labels.iter().all(|label| label_ok(label))
        || !labels
            .last()
            .is_some_and(|label| label.as_bytes()[0].is_ascii_alphabetic())
    {
        return false;
    }
    let after = &rest[slash..];
    let (path, fragment) = match after.split_once('#') {
        Some((path, fragment)) => (path, Some(fragment)),
        None => (after, None),
    };
    if !path.chars().all(path_character)
        || path
            .split('/')
            .any(|segment| segment == "." || segment == "..")
    {
        return false;
    }
    fragment.is_none_or(|fragment| {
        fragment
            .chars()
            .all(|character| path_character(character) || character == '?')
    })
}

/// A JSON value that refuses a duplicate object key, as the manifest parser does (serde_json keeps the last one).
struct Strict(Value);

impl<'de> Deserialize<'de> for Strict {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_any(StrictVisitor).map(Strict)
    }
}

struct StrictVisitor;

impl<'de> Visitor<'de> for StrictVisitor {
    type Value = Value;

    fn expecting(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
        formatter.write_str("a JSON value")
    }

    fn visit_bool<E>(self, value: bool) -> Result<Value, E> {
        Ok(Value::Bool(value))
    }

    fn visit_i64<E>(self, value: i64) -> Result<Value, E> {
        Ok(Value::from(value))
    }

    fn visit_u64<E>(self, value: u64) -> Result<Value, E> {
        Ok(Value::from(value))
    }

    fn visit_f64<E>(self, value: f64) -> Result<Value, E> {
        Ok(Value::from(value))
    }

    fn visit_str<E>(self, value: &str) -> Result<Value, E> {
        Ok(Value::String(value.to_owned()))
    }

    fn visit_string<E>(self, value: String) -> Result<Value, E> {
        Ok(Value::String(value))
    }

    fn visit_unit<E>(self) -> Result<Value, E> {
        Ok(Value::Null)
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut sequence: A) -> Result<Value, A::Error> {
        let mut items = Vec::new();
        while let Some(Strict(item)) = sequence.next_element()? {
            items.push(item);
        }
        Ok(Value::Array(items))
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Value, A::Error> {
        let mut seen = BTreeMap::new();
        while let Some(key) = map.next_key::<String>()? {
            if seen.contains_key(&key) {
                return Err(de::Error::custom("duplicate key"));
            }
            let Strict(value) = map.next_value()?;
            seen.insert(key, value);
        }
        Ok(Value::Object(seen.into_iter().collect()))
    }
}

#[cfg(test)]
mod tests {
    use super::{Identity, accepted, canonical_iri_shape, empty_lock, scoped_alias};

    const PASS: &str = r#"{
    "schemaVersion": 1,
    "canonicalIri": "https://example.invalid/erden/latency-gate/pass",
    "alias": "@example/latency-gate-pass",
    "ownedIriPrefixes": ["https://example.invalid/erden/latency-gate/pass#"],
    "title": "Latency gate, conforming code graph",
    "sources": { "ontology": ["ontology.ttl"], "shapes": ["shapes.ttl"], "competencyQuestions": ["question.rq"] }
}"#;

    #[test]
    fn accepts_the_bench_manifest() {
        assert_eq!(
            accepted(PASS.as_bytes()),
            Some(Identity {
                canonical_iri: "https://example.invalid/erden/latency-gate/pass".to_owned(),
                alias: "@example/latency-gate-pass".to_owned(),
            })
        );
    }

    #[test]
    fn hands_everything_else_on() {
        let cases = [
            PASS.replacen("\"schemaVersion\": 1", "\"schemaVersion\": 1.0", 1),
            PASS.replacen(
                "\"schemaVersion\": 1,",
                "\"schemaVersion\": 1, \"schemaVersion\": 1,",
                1,
            ),
            PASS.replacen(
                "\"title\"",
                "\"registry\": \"https://registry.erden.sh\", \"title\"",
                1,
            ),
            PASS.replacen(
                "\"title\"",
                "\"dependencies\": {\"@a/b\": \"^1.0.0\"}, \"title\"",
                1,
            ),
            PASS.replacen(
                "\"title\"",
                "\"requires\": {\"cli\": \"0.3.0\"}, \"title\"",
                1,
            ),
            PASS.replacen("Latency gate,", " Latency gate,", 1),
            PASS.replacen("\"ontology.ttl\"", "\"\"", 1),
            PASS.replacen("\"shapes\"", "\"shape\"", 1),
            format!("\u{feff}{PASS}"),
            PASS.replacen("@example/", "@Example/", 1),
            PASS.replacen(
                "[\"https://example.invalid/erden/latency-gate/pass#\"]",
                "[]",
                1,
            ),
        ];
        for case in cases {
            assert_eq!(accepted(case.as_bytes()), None, "{case}");
        }
        assert!(
            accepted(
                PASS.replacen("\"title\"", "\"dependencies\": {}, \"title\"", 1)
                    .as_bytes()
            )
            .is_some()
        );
    }

    #[test]
    fn iri_shapes() {
        for good in [
            "https://example.invalid/",
            "http://Example.Invalid/a/b#",
            "https://a.b-c.org/x/y#z?w",
            "https://example.org/a//b",
        ] {
            assert!(canonical_iri_shape(good), "{good}");
        }
        for bad in [
            "https://example.invalid",
            "https://example.invalid#x",
            "https://example.invalid?x",
            "https://example.invalid/a?b",
            "https://example.invalid/a/../b",
            "https://example.invalid/./b",
            "https://example.invalid:443/",
            "https://user@example.invalid/",
            "https://1.2.3.4/",
            "https://xn--bcher-kva.example/",
            "https://-a.example/",
            "https://example.invalid/%7e",
            "https://example.invalid/a b",
            "ftp://example.invalid/",
            "HTTPS://example.invalid/",
            "https://exa_mple.invalid/",
        ] {
            assert!(!canonical_iri_shape(bad), "{bad}");
        }
    }

    #[test]
    fn aliases() {
        assert!(scoped_alias("@example/latency-gate-pass"));
        assert!(scoped_alias("@0/1"));
        assert!(!scoped_alias("@-a/b"));
        assert!(!scoped_alias("example/a"));
        assert!(!scoped_alias("@a/b/c"));
        assert!(!scoped_alias("@a/"));
    }

    #[test]
    fn renders_the_committed_bench_lock() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        for name in ["pass", "fail"] {
            let directory = root.join("bench/latency/fixtures").join(name);
            let manifest = std::fs::read(directory.join("erden.config.json")).unwrap();
            let lock = std::fs::read(directory.join("erden.lock")).unwrap();
            let identity = accepted(&manifest).expect(name);
            assert_eq!(
                String::from_utf8(empty_lock(&identity)).unwrap(),
                String::from_utf8(lock).unwrap()
            );
        }
    }
}
