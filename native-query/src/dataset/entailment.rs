//! The entailed regime from the entailment cache: what `QueryProjectService.prepare` (packages/project/src/query/
//! operation.ts) does with `erden.entailment-cache/v2` (packages/project/src/query/entailment-cache.ts) before it
//! would run the reasoner.
//!
//! A hit adds the cached inferences as the inferred graph; a cached refusal labels the answer
//! `entailment-unavailable`, exactly as the Node.js CLI does. A miss needs a reasoning run, which this crate does not
//! do yet, so it is refused and the caller runs the Node.js CLI, which reasons and writes the entry the next query
//! reads. Nothing here writes the cache: on a hit or a cached refusal the Node.js CLI does not write it either.

use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use super::Refusal;
use super::project::{PreparedProject, prepare_asserted};
use crate::engine::seed_hex_bytes;
use crate::guarded::read_regular_file;

/// The cache schema the key and every entry name.
pub const ENTAILMENT_CACHE_SCHEMA: &str = "erden.entailment-cache/v2";

/// The reasoner of the current toolchain: its version and the hex SHA-256 its calculus digest names.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReasonerPin {
    pub version: String,
    pub sha256: String,
}

/// The reasoner limits a cached refusal was decided under (`ReasonerLimits`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReasonerLimits {
    pub max_wall_time_ms: u64,
    pub max_input_axioms: u64,
    pub max_inferences: u64,
    pub max_request_bytes: u64,
}

/// `DEFAULT_REASONER_LIMITS` (packages/ontology/src/reasoner/limits.ts).
pub const DEFAULT_REASONER_LIMITS: ReasonerLimits = ReasonerLimits {
    max_wall_time_ms: 30_000,
    max_input_axioms: 100_000,
    max_inferences: 100_000,
    max_request_bytes: 16_777_216,
};

/// The regime a caller asks for; `None` in [`QueryOptions`] is the default (entailed when it can be had).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Regime {
    Asserted,
    Entailed,
}

#[derive(Clone, Debug)]
pub struct QueryOptions {
    pub regime: Option<Regime>,
    pub reasoner: ReasonerPin,
    pub limits: ReasonerLimits,
    /// The entailment cache directory ([`default_cache_directory`]); `None` disables the cache, as a relative one does.
    pub cache_directory: Option<PathBuf>,
    /// Test seam: name each source in the cache key as if the project were at the second path instead of the first
    /// (goldens are captured at a fixed path; the harness copies the project elsewhere).
    #[doc(hidden)]
    pub locator_alias: Option<(String, String)>,
}

/// `entailment` of a prepared query: whose inferences the dataset holds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entailment {
    /// `{ name, version, calculusDigest }` as the cache entry holds it.
    pub reasoner: Value,
    /// `{ id, digest }`.
    pub profile: Value,
    pub input_digest: String,
    pub certificate_digest: String,
    pub cached: bool,
}

/// A completeness reason this slice can give (`LocalQueryCompletenessReason`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Reason {
    EntailmentUnavailable { cause: String },
    StatementsOutsideProfile { count: u64 },
}

/// `PreparedProjectQuery` for the slice, without questions.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreparedQuery {
    pub project: PreparedProject,
    pub entailment: Option<Entailment>,
    pub entailed_unavailable: bool,
    pub reasons: Vec<Reason>,
}

impl PreparedQuery {
    pub fn regime(&self) -> &'static str {
        if self.entailment.is_some() {
            "entailed"
        } else {
            "asserted"
        }
    }

    /// The fields of `PreparedProjectQuery` the dataset and the labels come from, with the Node.js CLI's key names.
    /// For the differential harness, which compares it field by field: never written where the Node.js CLI's key
    /// order would show.
    pub fn summary(&self) -> Value {
        let dataset = &self.project.dataset;
        json!({
            "canonicalIri": self.project.canonical_iri,
            "manifestFile": self.project.manifest_file,
            "regime": self.regime(),
            "entailment": self.entailment.as_ref().map(|entailment| json!({
                "reasoner": entailment.reasoner,
                "profile": entailment.profile,
                "inputDigest": entailment.input_digest,
                "certificateDigest": entailment.certificate_digest,
                "cached": entailment.cached,
            })),
            "entailedUnavailable": self.entailed_unavailable,
            "reasons": self.reasons.iter().map(|reason| match reason {
                Reason::EntailmentUnavailable { cause } => json!({ "code": "entailment-unavailable", "cause": cause }),
                Reason::StatementsOutsideProfile { count } => json!({ "code": "statements-outside-profile", "count": count }),
            }).collect::<Vec<_>>(),
            "dataset": {
                "defaultGraph": dataset.default_graph,
                "namedGraphs": dataset.named_graphs,
                "sourceGraphs": dataset.source_graphs,
                "quadCounts": { "declared": dataset.declared, "inferred": dataset.inferred },
            },
        })
    }
}

/// `defaultEntailmentCacheDirectory`: `$XDG_CACHE_HOME/erden/entailments/v1` or `~/.cache/erden/entailments/v1`, and
/// `%LOCALAPPDATA%\Erden\cache\entailments\v1` on Windows. `home` is `os.homedir()`.
pub fn default_cache_directory(
    environment: impl Fn(&str) -> Option<String>,
    home: Option<&str>,
) -> Option<PathBuf> {
    if cfg!(windows) {
        let local = environment("LOCALAPPDATA").filter(|local| !local.is_empty())?;
        let local = PathBuf::from(local);
        return local.is_absolute().then(|| {
            local
                .join("Erden")
                .join("cache")
                .join("entailments")
                .join("v1")
        });
    }
    if let Some(xdg) = environment("XDG_CACHE_HOME").filter(|xdg| xdg.starts_with('/')) {
        return Some(PathBuf::from(posix_join(&[
            &xdg,
            "erden",
            "entailments",
            "v1",
        ])));
    }
    let home = home.filter(|home| home.starts_with('/'))?;
    Some(PathBuf::from(posix_join(&[
        home,
        ".cache",
        "erden",
        "entailments",
        "v1",
    ])))
}

/// `path.posix.join` for an absolute first part and plain names: separators collapsed, no trailing one.
fn posix_join(parts: &[&str]) -> String {
    let mut segments: Vec<&str> = Vec::new();
    for part in parts {
        for segment in part.split('/') {
            match segment {
                "" | "." => {}
                ".." => {
                    segments.pop();
                }
                segment => segments.push(segment),
            }
        }
    }
    format!("/{}", segments.join("/"))
}

/// `entailmentCacheKey`: the reasoner's identity and, for every source in assembly order, its id, file, owner,
/// format, base IRI, outside-profile policy and content digest.
pub fn cache_key(
    project: &PreparedProject,
    reasoner: &ReasonerPin,
    locator_alias: Option<&(String, String)>,
) -> String {
    let policy = if project.outside_profile_report {
        "report"
    } else {
        "refuse"
    };
    let sources: Vec<Value> = project
        .sources
        .iter()
        .map(|source| {
            let locator = match locator_alias {
                Some((from, to)) if source.locator.starts_with(from.as_str()) => {
                    format!("{to}{}", &source.locator[from.len()..])
                }
                _ => source.locator.clone(),
            };
            json!([
                source.id,
                locator,
                project.canonical_iri,
                "root",
                project.owned_iri_prefixes,
                source.media_type,
                project.canonical_iri,
                policy,
                source.content_digest,
            ])
        })
        .collect();
    let preimage = json!([
        ENTAILMENT_CACHE_SCHEMA,
        reasoner.version,
        reasoner.sha256,
        sources
    ]);
    format!("sha256:{}", seed_hex_bytes(js_json(&preimage).as_bytes()))
}

/// `JSON.stringify` of a value made of strings, arrays and integers: serde_json escapes the same characters (quote,
/// backslash, the C0 controls with the same short forms and lowercase `\u00xx`). Only arrays reach it (the cache
/// key's preimage and the limits key), so serde_json's sorted object keys never show.
fn js_json(value: &Value) -> String {
    serde_json::to_string(value).unwrap_or_default()
}

fn limits_key(limits: &ReasonerLimits) -> String {
    let text = js_json(&json!([
        limits.max_wall_time_ms,
        limits.max_input_axioms,
        limits.max_inferences,
        limits.max_request_bytes
    ]));
    seed_hex_bytes(text.as_bytes())[..16].to_owned()
}

/// The largest cache entry read: the inferences of `maxInferences` statements fit with room to spare. A larger file
/// is refused, and the Node.js CLI reads it.
pub const MAX_CACHE_ENTRY_BYTES: u64 = 256 * 1_048_576;

/// `JSON.parse(readFileSync(path, 'utf8'))`: `Ok(None)` where the Node.js CLI's `readJson` gives `null` (no such
/// file, no permission, not JSON). A file the guarded reader will not read (a symbolic link, a FIFO, a directory, a
/// file replaced while it was opened, one over [`MAX_CACHE_ENTRY_BYTES`]) is a refusal, never a miss: the Node.js
/// CLI would read it (or wait on it) and decide, perhaps to serve it.
///
/// serde_json: an entry's fields are read by name and none is written back in the entry's own key order.
fn read_json(path: &Path) -> Result<Option<Value>, Refusal> {
    match read_regular_file(path, Some(MAX_CACHE_ENTRY_BYTES)) {
        Ok(bytes) if bytes.len() as u64 > MAX_CACHE_ENTRY_BYTES => Err(Refusal(format!(
            "{} is larger than this reader reads",
            path.display()
        ))),
        Ok(bytes) => Ok(serde_json::from_str(&String::from_utf8_lossy(&bytes)).ok()),
        Err(error)
            if matches!(
                error.kind(),
                ErrorKind::NotFound | ErrorKind::PermissionDenied
            ) =>
        {
            Ok(None)
        }
        Err(error) => Err(Refusal(format!("{}: {error}", path.display()))),
    }
}

fn text(value: &Value) -> Option<&str> {
    value.as_str().filter(|text| !text.is_empty())
}

/// `Number.isSafeInteger` of a JSON number.
fn safe_integer(value: &Value) -> Option<u64> {
    const MAX_SAFE: f64 = 9_007_199_254_740_991.0;
    let number = value.as_f64()?;
    if number.fract() != 0.0 || number.abs() > MAX_SAFE {
        return None;
    }
    // A negative count would be safe in JavaScript; the Node.js CLI would print it. Refuse it as a miss here.
    (number >= 0.0).then(|| number as u64)
}

/// A decoded `outcome: 'entailed'` entry.
struct EntailedEntry {
    reasoner: Value,
    profile: Value,
    input_digest: String,
    certificate_digest: String,
    outside_profile_statements: u64,
    ntriples: String,
    statement_count: u64,
}

/// The reasoner's name, profile id and profile digest an entry must record (`REASONER_PROFILE_ID`,
/// `REASONER_PROFILE_SHA256` of reasoner/protocol/src/profile.ts).
pub const REASONER_NAME: &str = "erden-reasoner";
pub const REASONER_PROFILE_ID: &str = "erden-required-constructs-v2";
pub const REASONER_PROFILE_SHA256: &str =
    "sha256:ff36438e2500497ed8dc8b955cf7033c9bed781495c214793c0ba6859bbede5f";

/// `/^sha256:[0-9a-f]{64}$/u`.
fn qualified_digest(text: &str) -> bool {
    text.strip_prefix("sha256:").is_some_and(|hex| {
        hex.len() == 64
            && hex
                .bytes()
                .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
    })
}

/// `decodeEntailed`: `None` is a miss. The provenance must be the current reasoner's and profile's.
fn decode_entailed(value: &Value, key: &str, pin: &ReasonerPin) -> Option<EntailedEntry> {
    if value.get("schema")?.as_str()? != ENTAILMENT_CACHE_SCHEMA
        || value.get("key")?.as_str()? != key
        || value.get("outcome")?.as_str()? != "entailed"
    {
        return None;
    }
    let ntriples = value.get("ntriples")?.as_str()?;
    if value.get("ntriplesSha256")?.as_str()? != seed_hex_bytes(ntriples.as_bytes()) {
        return None;
    }
    let statement_count = safe_integer(value.get("statementCount")?)?;
    let outside_profile_statements = safe_integer(value.get("outsideProfileStatements")?)?;
    let input_digest = value
        .get("inputDigest")?
        .as_str()
        .filter(|digest| qualified_digest(digest))?;
    let certificate_digest = value
        .get("certificateDigest")?
        .as_str()
        .filter(|digest| qualified_digest(digest))?;
    let reasoner = value.get("reasoner")?;
    let profile = value.get("profile")?;
    let calculus = format!("sha256:{}", pin.sha256);
    if !reasoner.is_object()
        || reasoner.get("name")?.as_str()? != REASONER_NAME
        || reasoner.get("version")?.as_str()? != pin.version
        || reasoner.get("calculusDigest")?.as_str()? != calculus
        || !profile.is_object()
        || profile.get("id")?.as_str()? != REASONER_PROFILE_ID
        || profile.get("digest")?.as_str()? != REASONER_PROFILE_SHA256
    {
        return None;
    }
    Some(EntailedEntry {
        reasoner: json!({ "name": REASONER_NAME, "version": pin.version, "calculusDigest": calculus }),
        profile: json!({ "id": REASONER_PROFILE_ID, "digest": REASONER_PROFILE_SHA256 }),
        input_digest: input_digest.to_owned(),
        certificate_digest: certificate_digest.to_owned(),
        outside_profile_statements,
        ntriples: ntriples.to_owned(),
        statement_count,
    })
}

/// `decodeUnavailable`: the cause, or `None` for a miss.
fn decode_unavailable(value: &Value, key: &str, limits: &ReasonerLimits) -> Option<String> {
    let stored = value.get("limits")?;
    let same = |name: &str, expected: u64| {
        stored.get(name).and_then(Value::as_f64) == Some(expected as f64)
    };
    if value.get("schema")?.as_str()? != ENTAILMENT_CACHE_SCHEMA
        || value.get("key")?.as_str()? != key
        || value.get("outcome")?.as_str()? != "unavailable"
        || !stored.is_object()
        || !same("maxWallTimeMs", limits.max_wall_time_ms)
        || !same("maxInputAxioms", limits.max_input_axioms)
        || !same("maxInferences", limits.max_inferences)
        || !same("maxRequestBytes", limits.max_request_bytes)
    {
        return None;
    }
    text(value.get("cause")?).map(str::to_owned)
}

/// `QueryProjectService.prepare({ from: root, regime })` for the slice: the asserted dataset of
/// [`prepare_asserted`], and for the entailed or default regime, the entailment cache's answer. A cache miss is a
/// refusal: the Node.js CLI reasons.
pub fn prepare(root: &Path, options: &QueryOptions) -> Result<PreparedQuery, Refusal> {
    let mut project = prepare_asserted(root)?;
    let mut prepared = PreparedQuery {
        project: project.clone(),
        entailment: None,
        entailed_unavailable: false,
        reasons: Vec::new(),
    };
    if options.regime == Some(Regime::Asserted) {
        return Ok(prepared);
    }
    let Some(directory) = options
        .cache_directory
        .as_ref()
        .filter(|directory| directory.is_absolute())
    else {
        return Err(Refusal(
            "the entailment cache is disabled, so the Node.js CLI reasons".into(),
        ));
    };
    let key = cache_key(&project, &options.reasoner, options.locator_alias.as_ref());
    let hex = &key["sha256:".len()..];
    if let Some(entry) = read_json(&directory.join(format!("{hex}.json")))?
        .and_then(|value| decode_entailed(&value, &key, &options.reasoner))
    {
        project.dataset.add_inferred(
            &entry.ntriples,
            usize::try_from(entry.statement_count).unwrap_or(usize::MAX),
        )?;
        prepared.project = project;
        if entry.outside_profile_statements > 0 {
            prepared.reasons.push(Reason::StatementsOutsideProfile {
                count: entry.outside_profile_statements,
            });
        }
        prepared.entailment = Some(Entailment {
            reasoner: entry.reasoner,
            profile: entry.profile,
            input_digest: entry.input_digest,
            certificate_digest: entry.certificate_digest,
            cached: true,
        });
        return Ok(prepared);
    }
    let unavailable = directory.join(format!(
        "{hex}.unavailable-{}.json",
        limits_key(&options.limits)
    ));
    if let Some(cause) =
        read_json(&unavailable)?.and_then(|value| decode_unavailable(&value, &key, &options.limits))
    {
        prepared
            .reasons
            .push(Reason::EntailmentUnavailable { cause });
        prepared.entailed_unavailable = options.regime == Some(Regime::Entailed);
        return Ok(prepared);
    }
    Err(Refusal(
        "the entailment cache has no entry for these sources, so the Node.js CLI reasons".into(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cache_directories_follow_the_node_cli() {
        if cfg!(windows) {
            return;
        }
        let none = |_: &str| None;
        assert_eq!(
            default_cache_directory(none, Some("/h")),
            Some(PathBuf::from("/h/.cache/erden/entailments/v1"))
        );
        assert_eq!(default_cache_directory(none, Some("h")), None);
        assert_eq!(default_cache_directory(none, None), None);
        let xdg = |name: &str| (name == "XDG_CACHE_HOME").then(|| "/x//y/".to_owned());
        assert_eq!(
            default_cache_directory(xdg, None),
            Some(PathBuf::from("/x/y/erden/entailments/v1"))
        );
        let relative = |name: &str| (name == "XDG_CACHE_HOME").then(|| "x".to_owned());
        assert_eq!(
            default_cache_directory(relative, Some("/h")),
            Some(PathBuf::from("/h/.cache/erden/entailments/v1"))
        );
    }

    #[test]
    fn limits_key_matches_the_node_cli() {
        // Node.js: sha256(JSON.stringify([30000, 100000, 100000, 16777216])).slice(0, 16)
        assert_eq!(limits_key(&DEFAULT_REASONER_LIMITS), "b329b57ddcd5b26d");
    }
}
