//! The asserted dataset of a project's own sources: the slice of `QueryProjectService.prepare({ regime: 'asserted' })`
//! this crate reproduces. A project is in the slice when its manifest is an `erden.config.json` that declares no
//! dependencies, its lock (if any) locks no packages, and every ontology selector names a Turtle, N-Triples, RDF/XML
//! or JSON-LD file, or a directory of Turtle files, that this reader parses. Anything else is refused, so the caller
//! runs the Node.js CLI; a refusal's text is for logs, not for users.
//!
//! Only what the dataset's bytes depend on is read here. The rest of the Node.js CLI's checks on a project (manifest
//! schema, lock integrity, the current toolchain, path policy) stay with the caller.

use std::fs;
use std::path::{Component, Path, PathBuf};

use serde_json::Value;

use super::term::compare_utf16;
use super::{Dataset, Refusal, Source, Syntax, assemble};
use crate::guarded::read_regular_file;

/// A project's asserted dataset and the fields of the answer that name the project.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreparedProject {
    pub canonical_iri: String,
    /// The manifest, relative to the project root.
    pub manifest_file: String,
    pub dataset: Dataset,
    /// The manifest's `ownedIriPrefixes`, in order.
    pub owned_iri_prefixes: Vec<String>,
    /// The manifest's `outsideProfile` is `report` (otherwise the policy is `refuse`).
    pub outside_profile_report: bool,
    /// The ontology sources in assembly order, as the entailment cache key names them.
    pub sources: Vec<SourceDescriptor>,
}

/// What the entailment cache key reads of one source descriptor besides the project's own fields.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SourceDescriptor {
    pub id: String,
    /// The absolute path the Node.js CLI reads the source from.
    pub locator: String,
    pub media_type: String,
    /// `sha256:` and the hex SHA-256 of the file's bytes.
    pub content_digest: String,
}

const MANIFEST: &str = "erden.config.json";
const OTHER_MANIFESTS: [&str; 4] = [
    "erden.config.jsonc",
    "erden.config.yml",
    "erden.config.yaml",
    "erden.config.toml",
];

fn refuse<T>(message: impl Into<String>) -> Result<T, Refusal> {
    Err(Refusal(message.into()))
}

/// Ontology file extensions Erden reads, or refuses by name; anything else is a directory selector.
const FILE_SELECTOR_EXTENSIONS: [&str; 8] = [
    ".ttl", ".nt", ".rdf", ".owl", ".jsonld", ".nq", ".trig", ".n3",
];

/// `path.extname`, lower-cased: a name that starts with its only dot has none.
fn lower_extension(locator: &str) -> String {
    let name = locator.rsplit(['/', '\\']).next().unwrap_or_default();
    match name.rfind('.') {
        Some(dot) if dot > 0 => name[dot..].to_ascii_lowercase(),
        _ => String::new(),
    }
}

fn regular_file(path: &Path) -> Result<fs::Metadata, Refusal> {
    let metadata = fs::symlink_metadata(path)
        .map_err(|error| Refusal(format!("{}: {error}", path.display())))?;
    if !metadata.file_type().is_file() {
        return refuse(format!("{} is not a regular file", path.display()));
    }
    Ok(metadata)
}

/// Strict UTF-8, one leading BOM removed: `new TextDecoder('utf-8', { fatal: true, ignoreBOM: false })`.
pub fn decode_source_text(bytes: Vec<u8>) -> Option<String> {
    let mut text = String::from_utf8(bytes).ok()?;
    if text.starts_with('\u{feff}') {
        text.drain(..3);
    }
    Some(text)
}

fn decode(bytes: Vec<u8>, path: &Path) -> Result<String, Refusal> {
    decode_source_text(bytes).ok_or_else(|| Refusal(format!("{} is not UTF-8", path.display())))
}

/// A manifest source entry as a relative path that stays inside the project.
fn relative_entry(entry: &str) -> Result<PathBuf, Refusal> {
    if entry.is_empty() || entry.contains('\\') || entry.contains('\0') {
        return refuse(format!("source {entry:?} is outside the native slice"));
    }
    let path = Path::new(entry);
    if path
        .components()
        .any(|component| !matches!(component, Component::Normal(_) | Component::CurDir))
    {
        return refuse(format!("source {entry:?} is outside the native slice"));
    }
    Ok(path.to_path_buf())
}

/// Reads the project at `root` (an absolute path) and assembles its asserted dataset.
pub fn prepare_asserted(root: &Path) -> Result<PreparedProject, Refusal> {
    if !root.is_absolute() {
        return refuse("the project root must be absolute");
    }
    // A path through a symbolic link is the Node.js CLI's to refuse.
    match fs::canonicalize(root) {
        Ok(real) if real == root => {}
        _ => return refuse("the project root is not its own real path"),
    }
    for other in OTHER_MANIFESTS {
        if fs::symlink_metadata(root.join(other)).is_ok() {
            return refuse(format!("{other} is outside the native slice"));
        }
    }
    let manifest_path = root.join(MANIFEST);
    let metadata = regular_file(&manifest_path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if metadata.permissions().mode() & 0o7777 != 0o644 {
            return refuse("the manifest's mode is not 0644");
        }
    }
    #[cfg(not(unix))]
    let _ = metadata;
    let manifest_text = decode(
        read_regular_file(&manifest_path, None)
            .map_err(|error| Refusal(format!("{MANIFEST}: {error}")))?,
        &manifest_path,
    )?;
    // serde_json: the manifest is read field by field and never written, so its key order cannot show.
    let manifest: Value = serde_json::from_str(&manifest_text)
        .map_err(|error| Refusal(format!("{MANIFEST}: {error}")))?;
    if manifest.get("schemaVersion") != Some(&Value::from(1)) {
        return refuse("the manifest schema version is outside the native slice");
    }
    let Some(canonical_iri) = manifest.get("canonicalIri").and_then(Value::as_str) else {
        return refuse("the manifest has no canonical IRI");
    };
    match manifest.get("dependencies") {
        None => {}
        Some(Value::Object(dependencies)) if dependencies.is_empty() => {}
        Some(_) => return refuse("dependencies are outside the native slice"),
    }
    let lock_path = root.join("erden.lock");
    if fs::symlink_metadata(&lock_path).is_ok() {
        regular_file(&lock_path)?;
        let lock = String::from_utf8(
            read_regular_file(&lock_path, None)
                .map_err(|error| Refusal(format!("erden.lock: {error}")))?,
        )
        .map_err(|_| Refusal("erden.lock is not UTF-8".into()))?;
        if !lock.lines().any(|line| line == "packages: []") {
            return refuse("a lock with packages is outside the native slice");
        }
    }
    let Some(entries) = manifest
        .pointer("/sources/ontology")
        .and_then(Value::as_array)
    else {
        return refuse("the manifest has no ontology sources");
    };
    if entries.is_empty() {
        return refuse("the manifest has no ontology sources");
    }

    let owned_iri_prefixes = match manifest.get("ownedIriPrefixes") {
        Some(Value::Array(items)) => items
            .iter()
            .map(|item| item.as_str().map(str::to_owned))
            .collect::<Option<Vec<_>>>()
            .ok_or_else(|| Refusal("an owned IRI prefix is not a string".into()))?,
        _ => return refuse("the manifest has no owned IRI prefixes"),
    };
    let outside_profile_report = match manifest.get("outsideProfile") {
        None => false,
        Some(Value::String(policy)) if policy == "report" => true,
        Some(Value::String(policy)) if policy == "refuse" => false,
        Some(_) => return refuse("the manifest's outsideProfile is outside the native slice"),
    };

    let mut sources = Vec::new();
    let mut descriptors = Vec::new();
    for (index, entry) in entries.iter().enumerate() {
        let Some(entry) = entry.as_str() else {
            return refuse("an ontology source is not a string");
        };
        let relative = relative_entry(entry)?;
        let locator = root.join(&relative);
        let id = format!("root:ontology:{index:04}");
        let extension = lower_extension(entry);
        if FILE_SELECTOR_EXTENSIONS.contains(&extension.as_str()) {
            // `sourceMediaType`: the descriptor's media type comes from the suffix, which agrees with the extension
            // here. TriG, N-Quads and N3 are refused by name (the Node.js CLI reports them).
            let (syntax, media_type) = match extension.as_str() {
                ".ttl" => (Syntax::Turtle, "text/turtle"),
                ".nt" => (Syntax::NTriples, "application/n-triples"),
                ".rdf" | ".owl" => (Syntax::RdfXml, "application/rdf+xml"),
                ".jsonld" => (Syntax::JsonLd, "application/ld+json"),
                _ => {
                    return refuse(format!(
                        "{entry}: TriG, N-Quads and N3 sources are refused by name"
                    ));
                }
            };
            let (source, descriptor) =
                read_source(&locator, id, syntax, canonical_iri, media_type)?;
            sources.push(source);
            descriptors.push(descriptor);
        } else {
            let listing =
                fs::read_dir(&locator).map_err(|error| Refusal(format!("{entry}: {error}")))?;
            let mut members: Vec<PathBuf> = Vec::new();
            // `isOntologyDirectoryMember`: a directory selector reads Turtle only, whatever else it holds.
            for item in listing {
                let item = item.map_err(|error| Refusal(format!("{entry}: {error}")))?;
                // `Dirent.isFile()`: a symbolic link is not a file.
                if item.file_type().is_ok_and(|kind| kind.is_file())
                    && item
                        .file_name()
                        .to_str()
                        .is_some_and(|name| name.to_lowercase().ends_with(".ttl"))
                {
                    members.push(item.path());
                }
            }
            if members.is_empty() {
                return refuse(format!("{entry}: no Turtle files"));
            }
            let text = |path: &PathBuf| {
                path.to_str()
                    .map(|text| text.replace('\\', "/"))
                    .unwrap_or_default()
            };
            members.sort_by(|left, right| compare_utf16(&text(left), &text(right)));
            for member in members {
                let Some(name) = member.file_name().and_then(|name| name.to_str()) else {
                    return refuse("a file name is not UTF-8");
                };
                let id = format!("{id}:{}", name.replace('\\', "/"));
                let (source, descriptor) =
                    read_source(&member, id, Syntax::Turtle, canonical_iri, "text/turtle")?;
                sources.push(source);
                descriptors.push(descriptor);
            }
        }
    }
    let dataset = assemble(&sources)?;
    Ok(PreparedProject {
        canonical_iri: canonical_iri.to_owned(),
        manifest_file: MANIFEST.to_owned(),
        dataset,
        owned_iri_prefixes,
        outside_profile_report,
        sources: descriptors,
    })
}

fn read_source(
    path: &Path,
    id: String,
    syntax: Syntax,
    base_iri: &str,
    media_type: &str,
) -> Result<(Source, SourceDescriptor), Refusal> {
    regular_file(path)?;
    let bytes = read_regular_file(path, None)
        .map_err(|error| Refusal(format!("{}: {error}", path.display())))?;
    let Some(locator) = path.to_str() else {
        return refuse("a source path is not UTF-8");
    };
    let descriptor = SourceDescriptor {
        id: id.clone(),
        locator: locator.to_owned(),
        media_type: media_type.to_owned(),
        content_digest: format!("sha256:{}", crate::engine::seed_hex_bytes(&bytes)),
    };
    Ok((
        Source {
            id,
            syntax,
            base_iri: base_iri.to_owned(),
            text: decode(bytes, path)?,
        },
        descriptor,
    ))
}
