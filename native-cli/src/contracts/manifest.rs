//! The manifest and lock checks of the project-state inspection, for the manifests the front takes: a strict subset
//! of what packages/contracts/src/manifest accepts. A manifest outside the subset is not refused here; the front hands
//! the command to the Node.js CLI, which decides. So every rule below may be stricter than the contract, never looser.

use std::collections::BTreeMap;
use std::fmt;

use serde::de::{self, Deserialize, Deserializer, MapAccess, SeqAccess, Visitor};
use serde_json::Value;

use crate::generated::flags::FUTURE_FLAGS_SINCE;

const SCHEMA_URL: &str = "https://erden.dev/schemas/manifest/v1.json";
/// `LOCKFILE_LIMITS.maxScalarBytes`: the canonical IRI and alias are lock scalars.
const MAX_LOCK_SCALAR_BYTES: usize = 1_024;

/// What the lock check and the check need from an accepted manifest.
#[derive(Debug, PartialEq, Eq)]
pub struct Identity {
    pub canonical_iri: String,
    pub alias: String,
    /// `futureFlags.nativeGate`, when the manifest sets it.
    pub native_gate: Option<bool>,
}

/// The identity of a manifest the front takes, or None for any other manifest. The manifest is JSON (no byte order
/// mark, no duplicate key) with these fields only: `$schema` (the v1 URL), `schemaVersion` 1, `canonicalIri`,
/// `alias`, `ownedIriPrefixes`, `title`, `description`, `sources`, `citationRoots`, an empty `dependencies`,
/// `requires` and `futureFlags`. `cli_version` is the CLI's own version, which `requires.cli` may not exceed (the CLI refuses that
/// manifest as `cli-too-old`).
pub fn accepted(bytes: &[u8], cli_version: &str) -> Option<Identity> {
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
                | "citationRoots"
                | "dependencies"
                | "requires"
                | "futureFlags"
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
    // `citationRoots` is the native gate's plain roots (`load` in native-gate/src/gate.rs): an object of names to paths,
    // each a trimmed, non-empty text, the path with no backslash or NUL. A name is the contract's `CitationRootName`
    // (trimmed, non-empty; Rust's whitespace is a superset of JavaScript's `\s` but for U+FEFF, which is added).
    if let Some(roots) = object.get("citationRoots") {
        for (name, path) in roots.as_object()? {
            let path = path.as_str()?;
            if !trimmed_text(name) || !trimmed_text(path) || path.contains(['\\', '\0']) {
                return None;
            }
        }
    }
    if let Some(dependencies) = object.get("dependencies")
        && !dependencies.as_object()?.is_empty()
    {
        return None;
    }
    // `requires` is exactly `{ "cli": "<x.y.z>" }`, a release no newer than this CLI (a canary, x.y.z-rc.n, reads the
    // manifests of the release x.y.z it leads to, as the Node.js CLI does). A prerelease or build suffix, or any other
    // shape, is the Node.js CLI's to judge.
    let required = match object.get("requires") {
        None => None,
        Some(requires) => {
            let requires = requires.as_object()?;
            if requires.len() != 1 {
                return None;
            }
            let required = plain_version(requires.get("cli")?.as_str()?)?;
            if required > release_version(cli_version)? {
                return None;
            }
            Some(required)
        }
    };
    // `futureFlags` maps names of the contract's shape to booleans, and needs a manifest that requires the release
    // that reads it (or the CLI refuses it as `requires-too-low`). A name this release does not know is accepted, as
    // the CLI accepts it; only `erden lint` reports it.
    let mut native_gate = None;
    if let Some(flags) = object.get("futureFlags") {
        let flags = flags.as_object()?;
        let since = plain_version(FUTURE_FLAGS_SINCE)?;
        if required.is_none_or(|required| required < since) {
            return None;
        }
        for (name, value) in flags {
            if !future_flag_name(name) {
                return None;
            }
            let value = value.as_bool()?;
            if name == "nativeGate" {
                native_gate = Some(value);
            }
        }
    }
    Some(Identity {
        canonical_iri: canonical_iri.to_owned(),
        alias: alias.to_owned(),
        native_gate,
    })
}

/// The release a CLI version is or leads to: `x.y.z` for a release, and for a canary `x.y.z-rc.n`; None otherwise.
fn release_version(text: &str) -> Option<(u64, u64, u64)> {
    match text.split_once("-rc.") {
        Some((release, candidate))
            if !candidate.is_empty() && candidate.bytes().all(|byte| byte.is_ascii_digit()) =>
        {
            plain_version(release)
        }
        Some(_) => None,
        None => plain_version(text),
    }
}

/// `x.y.z` with no leading zeros and nothing after it, as (major, minor, patch); None for any other text, including
/// a semantic version with a prerelease or build part.
fn plain_version(text: &str) -> Option<(u64, u64, u64)> {
    let mut parts = text.split('.');
    let mut number = || {
        let part = parts.next()?;
        if part.is_empty()
            || part.len() > 15
            || !part.bytes().all(|byte| byte.is_ascii_digit())
            || (part.len() > 1 && part.starts_with('0'))
        {
            return None;
        }
        part.parse::<u64>().ok()
    };
    let version = (number()?, number()?, number()?);
    parts.next().is_none().then_some(version)
}

/// `^[a-z][A-Za-z0-9]*$`, the contract's future flag name.
fn future_flag_name(name: &str) -> bool {
    let mut bytes = name.bytes();
    bytes.next().is_some_and(|first| first.is_ascii_lowercase())
        && bytes.all(|byte| byte.is_ascii_alphanumeric())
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
pub fn scoped_alias(value: &str) -> bool {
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
    use super::{
        Identity, accepted, canonical_iri_shape, plain_version, release_version, scoped_alias,
    };
    use crate::contracts::lock::empty_lock;

    /// The release on main before the one that reads `futureFlags`, and that release.
    const BEFORE: &str = "0.3.0";
    const SINCE: &str = "0.4.0";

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
        for version in [BEFORE, SINCE] {
            assert_eq!(
                accepted(PASS.as_bytes(), version),
                Some(Identity {
                    canonical_iri: "https://example.invalid/erden/latency-gate/pass".to_owned(),
                    alias: "@example/latency-gate-pass".to_owned(),
                    native_gate: None,
                })
            );
        }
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
                "\"requires\": {\"cli\": \"0.3.1\"}, \"title\"",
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
            assert_eq!(accepted(case.as_bytes(), BEFORE), None, "{case}");
        }
        assert!(
            accepted(
                PASS.replacen("\"title\"", "\"dependencies\": {}, \"title\"", 1)
                    .as_bytes(),
                BEFORE
            )
            .is_some()
        );
    }

    /// PASS with `extra` (JSON members and a trailing comma) before its title.
    fn with(extra: &str) -> String {
        PASS.replacen("\"title\"", &format!("{extra} \"title\""), 1)
    }

    fn flag(manifest: &str, version: &str) -> Option<Option<bool>> {
        accepted(manifest.as_bytes(), version).map(|identity| identity.native_gate)
    }

    /// The plain citation roots the native gate reads; any other shape is the Node.js CLI's to judge.
    #[test]
    fn takes_plain_citation_roots() {
        for roots in [
            r#"{}"#,
            r#"{"default": "."}"#,
            r#"{"default": ".", "docs": "docs/notes", "Ünïcode name": "a b"}"#,
        ] {
            assert!(
                accepted(
                    with(&format!("\"citationRoots\": {roots},")).as_bytes(),
                    BEFORE
                )
                .is_some(),
                "{roots}"
            );
        }
        for roots in [
            r#"[]"#,
            r#""default""#,
            r#"{"default": 1}"#,
            r#"{"default": ""}"#,
            r#"{"default": " ."}"#,
            r#"{"default": ". "}"#,
            r#"{"default": "a\\b"}"#,
            r#"{"default": "a\u0000b"}"#,
            r#"{"": "."}"#,
            r#"{" default": "."}"#,
            r#"{"default\ufeff": "."}"#,
            r#"{"default\n": "."}"#,
            r#"{"default": ".", "default": "docs"}"#,
            r#"{"default": "\ud800"}"#,
        ] {
            assert_eq!(
                accepted(
                    with(&format!("\"citationRoots\": {roots},")).as_bytes(),
                    BEFORE
                ),
                None,
                "{roots}"
            );
        }
    }

    #[test]
    fn requires_a_release_no_newer_than_this_cli() {
        for (required, version, taken) in [
            ("0.3.0", BEFORE, true),
            ("0.2.9", BEFORE, true),
            ("0.4.0", BEFORE, false),
            ("0.3.0", SINCE, true),
            ("0.4.0", SINCE, true),
            ("0.4.1", SINCE, false),
            ("1.0.0", SINCE, false),
        ] {
            let manifest = with(&format!("\"requires\": {{\"cli\": \"{required}\"}},"));
            assert_eq!(
                flag(&manifest, version).is_some(),
                taken,
                "{required} on {version}"
            );
        }
        // Shapes the CLI may accept or refuse; the Node.js CLI judges them.
        for requires in [
            "{\"cli\": \"0.3.0-rc.1\"}",
            "{\"cli\": \"0.3.0+build\"}",
            "{\"cli\": \"00.3.0\"}",
            "{\"cli\": \"0.3\"}",
            "{\"cli\": \"0.3.0.0\"}",
            "{\"cli\": \" 0.3.0\"}",
            "{\"cli\": 3}",
            "{}",
            "{\"cli\": \"0.3.0\", \"node\": \"26\"}",
            "\"0.3.0\"",
            "null",
        ] {
            let manifest = with(&format!("\"requires\": {requires},"));
            assert_eq!(flag(&manifest, SINCE), None, "{requires}");
        }
        // A canary reads the manifests of the release it leads to, and no later one.
        for (required, taken) in [("0.3.0", true), ("0.4.0", true), ("0.4.1", false)] {
            let manifest = with(&format!("\"requires\": {{\"cli\": \"{required}\"}},"));
            assert_eq!(
                flag(&manifest, "0.4.0-rc.1").is_some(),
                taken,
                "{required} on 0.4.0-rc.1"
            );
        }
        // A CLI version the front cannot compare sends every manifest with `requires` on.
        for version in ["0.4.0-rc.", "0.4.0-rc.x", "0.4.0-beta.1", "0.4.0+b"] {
            assert_eq!(
                flag(&with("\"requires\": {\"cli\": \"0.3.0\"},"), version),
                None,
                "{version}"
            );
        }
        assert_eq!(release_version("0.4.0-rc.12"), Some((0, 4, 0)));
        assert_eq!(plain_version("10.20.30"), Some((10, 20, 30)));
        assert!(plain_version("0.10.0").unwrap() > plain_version("0.9.0").unwrap());
    }

    #[test]
    fn reads_future_flags_only_from_a_manifest_that_requires_the_release_that_reads_them() {
        let requires = |version: &str| format!("\"requires\": {{\"cli\": \"{version}\"}},");
        let on = with(&format!(
            "{} \"futureFlags\": {{\"nativeGate\": true}},",
            requires(SINCE)
        ));
        let off = with(&format!(
            "{} \"futureFlags\": {{\"nativeGate\": false}},",
            requires(SINCE)
        ));
        let others = with(&format!(
            "{} \"futureFlags\": {{\"laterFlag\": true, \"x2\": false}},",
            requires(SINCE)
        ));
        let empty = with(&format!("{} \"futureFlags\": {{}},", requires(SINCE)));
        // The release that reads futureFlags: the manifest's setting, or none.
        assert_eq!(flag(&on, SINCE), Some(Some(true)));
        assert_eq!(flag(&off, SINCE), Some(Some(false)));
        assert_eq!(flag(&others, SINCE), Some(None));
        assert_eq!(flag(&empty, SINCE), Some(None));
        // The release before it refuses the manifest as cli-too-old: the Node.js CLI's.
        for manifest in [&on, &off, &others, &empty] {
            assert_eq!(flag(manifest, BEFORE), None, "{manifest}");
        }
        // requires-too-low: futureFlags without requires, or with an older one.
        for manifest in [
            with("\"futureFlags\": {\"nativeGate\": false},"),
            with("\"futureFlags\": {},"),
            with(&format!(
                "{} \"futureFlags\": {{\"nativeGate\": false}},",
                requires("0.3.0")
            )),
        ] {
            assert_eq!(flag(&manifest, SINCE), None, "{manifest}");
        }
        // Names and values the contract refuses.
        for flags in [
            "{\"nativeGate\": \"false\"}",
            "{\"nativeGate\": 0}",
            "{\"nativeGate\": null}",
            "{\"NativeGate\": false}",
            "{\"native-gate\": false}",
            "{\"1flag\": true}",
            "{\"\": true}",
            "{\"nativeGaté\": true}",
            "{\"nativeGate\": false, \"nativeGate\": true}",
            "[]",
            "true",
        ] {
            let manifest = with(&format!("{} \"futureFlags\": {flags},", requires(SINCE)));
            assert_eq!(flag(&manifest, SINCE), None, "{flags}");
        }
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

    /// The bench projects and examples/erden-demo, whose citation root the front takes (erden-20).
    #[test]
    fn renders_the_committed_bench_lock() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        for name in [
            "bench/latency/fixtures/pass",
            "bench/latency/fixtures/fail",
            "examples/erden-demo",
        ] {
            let directory = root.join(name);
            let manifest = std::fs::read(directory.join("erden.config.json")).unwrap();
            let lock = std::fs::read(directory.join("erden.lock")).unwrap();
            let identity = accepted(&manifest, crate::CLI_VERSION).expect(name);
            assert_eq!(
                String::from_utf8(empty_lock(&identity)).unwrap(),
                String::from_utf8(lock).unwrap()
            );
        }
    }
}
