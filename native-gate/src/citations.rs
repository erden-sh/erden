//! Citations, as the check validates and reports them (`validateCitations` and `citationValue`).
//!
//! An observation is a subject of an asserted `ev:sourcePath` statement. Each of its source paths
//! is resolved against its citation root (`ev:sourceRoot`, else `default`), checked for existence,
//! and inspected with git as the check's git port does: `rev-parse --show-toplevel` in the file's
//! directory, then, for a cited commit (`ev:atCommit`), `cat-file -e`, `diff --name-only` and
//! `status --porcelain`. The result depends on the file system and the repository, not only on the
//! project's bytes, so a report with citations is never replayed from the cache.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::process::Command;

use serde_json::{Value, json};

use crate::canonical::{Utf16, cmp_utf16};
use crate::turtle::{Object, Triple};

const EVIDENCE: &str = "https://erden.sh/o/erden/evidence#";
const PROV_WAS_GENERATED_BY: &str = "http://www.w3.org/ns/prov#wasGeneratedBy";
const RDFS_LABEL: &str = "http://www.w3.org/2000/01/rdf-schema#label";

/// The citation stage's details, whether it conforms, the citation warnings, and the report's
/// `sources.citationRoots`.
pub struct Citations {
    pub details: Value,
    pub conforms: bool,
    pub warnings: Vec<Value>,
}

/// Node's `path.resolve` for absolute POSIX paths: `.` and `..` segments resolved lexically.
pub fn resolve(base: &str, path: &str) -> String {
    let joined = if path.starts_with('/') {
        path.to_owned()
    } else {
        format!("{base}/{path}")
    };
    let mut segments: Vec<&str> = Vec::new();
    for segment in joined.split('/') {
        match segment {
            "" | "." => {}
            ".." => {
                segments.pop();
            }
            other => segments.push(other),
        }
    }
    format!("/{}", segments.join("/"))
}

/// Node's `path.relative` between two resolved absolute POSIX paths.
pub fn relative(from: &str, to: &str) -> String {
    let from: Vec<&str> = from.split('/').filter(|item| !item.is_empty()).collect();
    let to: Vec<&str> = to.split('/').filter(|item| !item.is_empty()).collect();
    let common = from.iter().zip(&to).take_while(|(a, b)| a == b).count();
    let mut parts: Vec<&str> = vec![".."; from.len() - common];
    parts.extend(&to[common..]);
    parts.join("/")
}

fn control(c: char) -> bool {
    matches!(c, '\u{0}'..='\u{1F}' | '\u{7F}'..='\u{9F}')
}

/// The report's `isSafePortablePath`.
fn safe_portable(value: &str) -> bool {
    !value.is_empty()
        && !value.starts_with('/')
        && !drive(value)
        && !value.chars().any(control)
        && value
            .split('/')
            .all(|segment| !segment.is_empty() && segment != "." && segment != "..")
}

fn drive(value: &str) -> bool {
    let bytes = value.as_bytes();
    bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':'
}

/// The report's `portableRelativePath`.
pub fn portable_relative(root: &str, locator: &str, fallback: &str) -> String {
    let path = relative(root, locator).replace('\\', "/");
    if !path.starts_with('/') && safe_portable(&path) {
        path
    } else {
        fallback.to_owned()
    }
}

/// `isPortableRelativeSourcePath`: a relative path without `.`/`..` segments, backslashes,
/// drive letters or control characters. A contained path needs nothing more.
fn portable_source_path(value: &str) -> bool {
    !value.is_empty()
        && !value.starts_with('/')
        && !value.starts_with('\\')
        && !drive(value)
        && !value.chars().any(|c| c == '\\' || control(c))
        && value
            .split('/')
            .all(|segment| !segment.is_empty() && segment != "." && segment != "..")
}

fn object_value(object: &Object) -> &str {
    match object {
        Object::Iri(iri) => iri,
        Object::Blank(label) => label,
        Object::Literal { lexical, .. } => lexical,
    }
}

fn subject_iri(triple: &Triple) -> Option<&str> {
    match &triple.subject {
        Object::Iri(iri) => Some(iri),
        _ => None,
    }
}

/// A file's git state as the check's git port reports it.
fn git_state(absolute: &str, commit: Option<&str>) -> &'static str {
    let directory = Path::new(absolute)
        .parent()
        .map_or_else(|| Path::new("/").to_path_buf(), Path::to_path_buf);
    let run = |cwd: &Path, args: &[&str]| -> Result<String, bool> {
        match Command::new("git").args(args).current_dir(cwd).output() {
            Err(error) => Err(error.kind() == std::io::ErrorKind::NotFound),
            Ok(output) if output.status.success() => {
                Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
            }
            Ok(_) => Err(false),
        }
    };
    let repository = match run(&directory, &["rev-parse", "--show-toplevel"]) {
        Ok(root) => root,
        Err(true) => return "git-unavailable",
        Err(false) => return "not-in-git",
    };
    let Some(commit) = commit else {
        return "no-commit-cited";
    };
    let repository_path = Path::new(&repository);
    if run(
        repository_path,
        &["cat-file", "-e", &format!("{commit}^{{commit}}")],
    )
    .is_err()
    {
        return "commit-not-in-repo";
    }
    let path = relative(&resolve("/", &repository), absolute);
    let Ok(changed) = run(
        repository_path,
        &[
            "diff",
            "--name-only",
            &format!("{commit}..HEAD"),
            "--",
            &path,
        ],
    ) else {
        return "git-unavailable";
    };
    if !changed.is_empty() {
        return "changed-since";
    }
    match run(repository_path, &["status", "--porcelain", "--", &path]) {
        Ok(dirty) if !dirty.is_empty() => "uncommitted-edit",
        Ok(_) => "unchanged",
        Err(_) => "git-unavailable",
    }
}

const PRIORITY: [&str; 12] = [
    "ambiguous-metadata",
    "unsafe-source-path",
    "missing-source-path",
    "commit-not-in-repo",
    "changed-since",
    "uncommitted-edit",
    "not-in-git",
    "no-commit-cited",
    "git-unavailable",
    "no-source-root",
    "unchanged",
    "ok",
];

/// Validate the citations of `asserted` (the root project's statements) over `data` (asserted and
/// inferred), with `roots` the resolved citation roots by name.
pub fn validate(
    asserted: &[Triple],
    data: &[Triple],
    roots: &BTreeMap<String, String>,
) -> Citations {
    let source_path = format!("{EVIDENCE}sourcePath");
    // In the check's order, which numbers their fallback paths.
    let observations: BTreeSet<Utf16<&str>> = asserted
        .iter()
        .filter(|triple| triple.predicate == source_path)
        .filter_map(subject_iri)
        .map(Utf16)
        .collect();
    // subject -> predicate -> distinct objects, as RDF terms: a literal and a language-tagged
    // literal with the same text are two statements, as in the check's store.
    let mut index: BTreeMap<&str, BTreeMap<&str, Vec<&Object>>> = BTreeMap::new();
    let mut generated: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for triple in data {
        let Some(subject) = subject_iri(triple) else {
            continue;
        };
        let objects = index
            .entry(subject)
            .or_default()
            .entry(triple.predicate.as_str())
            .or_default();
        if !objects.contains(&&triple.object) {
            objects.push(&triple.object);
        }
        if triple.predicate == PROV_WAS_GENERATED_BY {
            if let Object::Iri(observation) = &triple.object {
                generated.entry(observation).or_default().push(subject);
            }
        }
    }
    // The check's `values`: the text of every statement's object, in code-point order.
    let values = |subject: &str, predicate: &str| -> Vec<String> {
        let mut found: Vec<String> = index
            .get(subject)
            .and_then(|by| by.get(predicate))
            .map(|objects| {
                objects
                    .iter()
                    .map(|object| object_value(object).to_owned())
                    .collect()
            })
            .unwrap_or_default();
        found.sort_by(|left, right| cmp_utf16(left, right));
        found
    };
    let mut citations = Vec::new();
    let mut warnings = Vec::new();
    let mut conforms = true;
    let mut warned = 0;
    for (citation_index, Utf16(observation)) in observations.iter().enumerate() {
        let mut diagnostics: Vec<(String, Vec<String>)> = Vec::new();
        // The check's `singularValue`: the distinct texts, one or none.
        let mut singular = |subject: &str, predicate: &str| -> Option<String> {
            let mut found = values(subject, predicate);
            found.dedup();
            if found.len() > 1 {
                diagnostics.push((predicate.to_owned(), found));
                return None;
            }
            found.into_iter().next()
        };
        let commit = singular(observation, &format!("{EVIDENCE}atCommit"));
        let repository = singular(observation, &format!("{EVIDENCE}inRepository"));
        let root_name = singular(observation, &format!("{EVIDENCE}sourceRoot"))
            .unwrap_or_else(|| "default".to_owned());
        let label = singular(observation, RDFS_LABEL);
        let root = roots.get(&root_name).or_else(|| roots.get("default"));
        let source_paths = values(observation, &source_path);
        let mut facts: Vec<String> = Vec::new();
        for fact in generated.get(observation).map(Vec::as_slice).unwrap_or(&[]) {
            facts.push(singular(fact, RDFS_LABEL).unwrap_or_else(|| (*fact).to_owned()));
        }
        facts.sort_by(|left, right| cmp_utf16(left, right));
        facts.dedup();
        let mut diagnostic_values: BTreeMap<String, Value> = BTreeMap::new();
        for (predicate, mut found) in diagnostics {
            found.sort_by(|left, right| cmp_utf16(left, right));
            found.dedup();
            let key = format!(
                "{predicate}\u{0}{}",
                serde_json::to_string(&found).unwrap_or_default()
            );
            diagnostic_values.insert(key, json!({"predicate": predicate, "values": found}));
        }
        let mut diagnostic_list: Vec<(String, Value)> = diagnostic_values.into_iter().collect();
        diagnostic_list.sort_by(|left, right| cmp_utf16(&left.0, &right.0));
        let ambiguous = !diagnostic_list.is_empty();
        let unsafe_path = source_paths.iter().any(|path| !portable_source_path(path));
        let fallback = |file_index: usize| {
            format!("external/citation-file/{citation_index:04}-{file_index:04}")
        };
        // (path, exists, gitState)
        let mut files: Vec<(String, Value, Value)> = Vec::new();
        let status: &str;
        if ambiguous || unsafe_path {
            for (file_index, path) in source_paths.iter().enumerate() {
                let logical = path.replace('\\', "/");
                let shown = if safe_portable(&logical) {
                    logical
                } else {
                    fallback(file_index)
                };
                files.push((shown, Value::Null, Value::Null));
            }
            status = if ambiguous {
                "ambiguous-metadata"
            } else {
                "unsafe-source-path"
            };
        } else {
            let mut states: BTreeSet<&str> = BTreeSet::new();
            let mut missing = false;
            for (file_index, path) in source_paths.iter().enumerate() {
                let Some(root) = root else {
                    let logical = path.replace('\\', "/");
                    let shown = if safe_portable(&logical) {
                        logical
                    } else {
                        fallback(file_index)
                    };
                    files.push((shown, Value::Null, Value::Null));
                    continue;
                };
                let absolute = resolve(root, path);
                let shown = portable_relative(root, &absolute, &fallback(file_index));
                if !Path::new(&absolute).exists() {
                    missing = true;
                    files.push((shown, Value::Bool(false), Value::Null));
                    continue;
                }
                let state = git_state(&absolute, commit.as_deref());
                states.insert(state);
                files.push((shown, Value::Bool(true), Value::String(state.to_owned())));
            }
            if root.is_none() {
                states.insert("no-source-root");
            }
            status = if missing {
                "missing-source-path"
            } else {
                PRIORITY
                    .iter()
                    .find(|item| states.contains(*item))
                    .copied()
                    .unwrap_or("ok")
            };
        }
        files.sort_by(|left, right| {
            let key = |item: &(String, Value, Value)| {
                format!(
                    "{}\u{0}{}\u{0}{}",
                    item.0,
                    match &item.1 {
                        Value::Bool(value) => value.to_string(),
                        _ => "null".to_owned(),
                    },
                    item.2.as_str().unwrap_or("")
                )
            };
            cmp_utf16(&key(left), &key(right))
        });
        let blocking = matches!(
            status,
            "unsafe-source-path"
                | "missing-source-path"
                | "commit-not-in-repo"
                | "ambiguous-metadata"
        );
        let warning = matches!(status, "changed-since" | "uncommitted-edit");
        conforms &= !blocking;
        if warning {
            warned += 1;
            warnings.push(json!({
                "stage": "citations",
                "code": status,
                "message": format!("{observation} has citation status {status}"),
            }));
        }
        if matches!(
            status,
            "no-source-root" | "git-unavailable" | "not-in-git" | "no-commit-cited"
        ) {
            warnings.push(json!({
                "stage": "citations",
                "code": status,
                "message": format!("{observation} could not be fully checked: {status}"),
            }));
        }
        citations.push(json!({
            "observation": observation,
            "label": label,
            "commit": commit,
            "repository": repository,
            "root": root_name,
            "affectedFacts": facts,
            "metadataDiagnostics": diagnostic_list.into_iter().map(|(_, value)| value).collect::<Vec<_>>(),
            "files": files
                .into_iter()
                .map(|(path, exists, state)| json!({"path": path, "exists": exists, "gitState": state}))
                .collect::<Vec<_>>(),
            "status": status,
            "blocking": blocking,
            "warning": warning,
        }));
    }
    citations.sort_by(|left, right| {
        cmp_utf16(
            left["observation"].as_str().unwrap_or(""),
            right["observation"].as_str().unwrap_or(""),
        )
    });
    Citations {
        details: json!({
            "conforms": conforms,
            "warnings": warned,
            "citations": citations,
        }),
        conforms,
        warnings,
    }
}

#[cfg(test)]
mod tests {
    use super::{portable_relative, relative, resolve};

    #[test]
    fn paths_resolve_as_node_resolves_them() {
        assert_eq!(resolve("/a/b", "."), "/a/b");
        assert_eq!(resolve("/a/b", "../c/./d"), "/a/c/d");
        assert_eq!(resolve("/a", "/x/../y"), "/y");
        assert_eq!(relative("/a/b", "/a/b"), "");
        assert_eq!(relative("/a/b", "/a/c/d"), "../c/d");
        assert_eq!(portable_relative("/a", "/a", "fallback"), "fallback");
        assert_eq!(portable_relative("/a", "/a/docs", "fallback"), "docs");
        assert_eq!(portable_relative("/a", "/b", "fallback"), "fallback");
    }
}
