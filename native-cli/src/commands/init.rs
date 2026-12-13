//! `erden init <dir>`: `initCommand` in apps/cli/src/main.ts and the init service of packages/project/src/init.
//!
//! Its usage errors are answered on every platform. A new project is written natively on linux-x64-gnu, when:
//!
//! - the identity is one the front vouches the CLI accepts as given: a canonical IRI and owned prefixes of the shape
//!   `contracts::manifest::canonical_iri_shape` claims canonical, a scoped alias, no repeated prefix, lock scalars
//!   within their limit (any other identity is the CLI's, valid or not);
//! - the toolchain the lock names is the CLI's: the reasoner it would resolve is the front's verified engine, and its
//!   known-answer test passes (src/engines/known_answer.rs), as the CLI's toolchain inspection runs it;
//! - the target is decided before anything is written: every ancestor of its parent a directory and no link, the
//!   parent its own real path and writable, the target absent, no entry of the parent the same name by case or Unicode
//!   form (for an ASCII target name, where the front decides that exactly), the staging name within the name limit.
//!
//! Then the front writes as the CLI's transaction does: the files in a private staging directory beside the target,
//! the target directory, the lock and ontology moved in, the manifest last, the staging directory removed. Once it
//! starts writing it finishes as the CLI would, rolling back and reporting a failure. The refusals it answers before
//! that are the ones whose causes it names exactly: the target exists, an ancestor is no directory, an ancestor is
//! missing or cannot be read. The rest go to the CLI.

use super::{Invocation, Outcome};
use crate::contracts::recovery::usage_failure;

pub const NAMES: &[&str] = &["init"];

/// What `initCommand` parsed: the options of the init service and `--json`.
#[cfg_attr(
    not(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu")),
    allow(dead_code)
)]
#[derive(Debug, Default, PartialEq, Eq)]
struct Options {
    target: String,
    format: Option<String>,
    canonical_iri: Option<String>,
    alias: Option<String>,
    owned_iri_prefixes: Vec<String>,
    json: bool,
}

/// `initCommand`'s argument loop with `requireValue` and `markOnce`: the options, or the usage error's message.
fn parse(arguments: &[String]) -> Result<Options, String> {
    let mut options = Options::default();
    let mut positional = Vec::new();
    let mut seen: Vec<&str> = Vec::new();
    let mut mark_once = |flag: &'static str| {
        if seen.contains(&flag) {
            return Err(format!("{flag} may be specified only once"));
        }
        seen.push(flag);
        Ok(())
    };
    let require_value = |index: usize, flag: &str| match arguments.get(index + 1) {
        Some(value) if !value.starts_with('-') => Ok(value.clone()),
        _ => Err(format!("{flag} requires a value")),
    };
    let mut index = 0;
    while index < arguments.len() {
        let argument = arguments[index].as_str();
        match argument {
            "--json" => {
                mark_once("--json")?;
                options.json = true;
            }
            "--format" => {
                mark_once("--format")?;
                let value = require_value(index, argument)?;
                if !crate::generated::init::FORMATS.contains(&value.as_str()) {
                    return Err(format!("unsupported manifest format: {value}"));
                }
                options.format = Some(value);
                index += 1;
            }
            "--canonical-iri" => {
                mark_once("--canonical-iri")?;
                options.canonical_iri = Some(require_value(index, argument)?);
                index += 1;
            }
            "--alias" => {
                mark_once("--alias")?;
                options.alias = Some(require_value(index, argument)?);
                index += 1;
            }
            "--owned-prefix" => {
                options
                    .owned_iri_prefixes
                    .push(require_value(index, argument)?);
                index += 1;
            }
            _ if argument.starts_with('-') => return Err(format!("unknown init flag: {argument}")),
            _ => positional.push(argument.to_owned()),
        }
        index += 1;
    }
    match <[String; 1]>::try_from(positional) {
        Ok([target]) => {
            options.target = target;
            Ok(options)
        }
        Err(_) => Err("init requires exactly one target directory".to_owned()),
    }
}

pub fn run(invocation: &Invocation) -> Outcome {
    match parse(invocation.rest) {
        Ok(options) => project::init(&options),
        Err(message) => {
            // `runCli` reads `--json` from every argument.
            let json = invocation.rest.iter().any(|argument| argument == "--json");
            match usage_failure("init", &message, json) {
                Some(answer) => Outcome::Answered(answer),
                None => Outcome::HandOff,
            }
        }
    }
}

/// The project's files and reports, as the init service renders them.
#[cfg_attr(
    not(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu")),
    allow(dead_code)
)]
mod render {
    use serde::Serialize;
    use sha2::{Digest, Sha256};

    use crate::contracts::lock::empty_lock;
    use crate::contracts::manifest::{Identity, canonical_iri_shape, scoped_alias};
    use crate::generated::init::{
        DEFAULT_ALIAS, DEFAULT_CANONICAL_IRI, DESCRIPTION, ONTOLOGY_FILE, ONTOLOGY_TEMPLATE,
        REGISTRY, REPORT_SCHEMA, SCHEMA_URL, TITLE,
    };
    use crate::hex;
    use crate::output::json_string;

    /// `LOCKFILE_LIMITS.maxScalarBytes`: the canonical IRI and alias are lock scalars.
    const MAX_LOCK_SCALAR_BYTES: usize = 1_024;

    /// A new project's identity, normalized as `normalizeManifestV1` normalizes it.
    #[derive(Debug, PartialEq, Eq)]
    pub struct Project {
        pub format: String,
        pub canonical_iri: String,
        pub alias: String,
        /// Sorted, unique.
        pub owned_iri_prefixes: Vec<String>,
    }

    /// The project of these options, when the front vouches that the CLI accepts them as given; None for any other.
    pub fn project(
        format: Option<&str>,
        canonical_iri: Option<&str>,
        alias: Option<&str>,
        owned: &[String],
    ) -> Option<Project> {
        let canonical_iri = canonical_iri.unwrap_or(DEFAULT_CANONICAL_IRI);
        let alias = alias.unwrap_or(DEFAULT_ALIAS);
        let mut owned_iri_prefixes: Vec<String> = if owned.is_empty() {
            vec![if canonical_iri.ends_with(['#', '/']) {
                canonical_iri.to_owned()
            } else {
                format!("{canonical_iri}#")
            }]
        } else {
            owned.to_vec()
        };
        // The shapes are ASCII, so byte order is the contract's code point order.
        owned_iri_prefixes.sort_unstable();
        let unique = owned_iri_prefixes.windows(2).all(|pair| pair[0] != pair[1]);
        (canonical_iri_shape(canonical_iri)
            && canonical_iri.len() <= MAX_LOCK_SCALAR_BYTES
            && scoped_alias(alias)
            && alias.len() <= MAX_LOCK_SCALAR_BYTES
            && unique
            && owned_iri_prefixes
                .iter()
                .all(|prefix| canonical_iri_shape(prefix)))
        .then(|| Project {
            format: format.unwrap_or("json").to_owned(),
            canonical_iri: canonical_iri.to_owned(),
            alias: alias.to_owned(),
            owned_iri_prefixes,
        })
    }

    /// `yamlQuoted` of packages/contracts/src/manifest/serializers.ts.
    fn yaml_quoted(value: &str) -> String {
        let mut out = String::new();
        for character in json_string(value).chars() {
            if matches!(character, '\u{7f}'..='\u{9f}' | '\u{fffe}' | '\u{ffff}') {
                out.push_str(&format!("\\u{:04x}", u32::from(character)));
            } else {
                out.push(character);
            }
        }
        out
    }

    /// `tomlQuoted`.
    fn toml_quoted(value: &str) -> String {
        json_string(value).replace('\u{7f}', "\\u007f")
    }

    /// The manifest file's name (`FORMAT_FILE`) and text (`serializeManifestV1`) of the init manifest.
    pub fn manifest(project: &Project) -> (String, String) {
        let file = format!("erden.config.{}", project.format);
        let text = match project.format.as_str() {
            "yml" | "yaml" => {
                let mut lines = vec![
                    "schemaVersion: 1".to_owned(),
                    format!("canonicalIri: {}", yaml_quoted(&project.canonical_iri)),
                    format!("alias: {}", yaml_quoted(&project.alias)),
                    "ownedIriPrefixes:".to_owned(),
                ];
                lines.extend(
                    project
                        .owned_iri_prefixes
                        .iter()
                        .map(|prefix| format!("  - {}", yaml_quoted(prefix))),
                );
                lines.extend([
                    format!("title: {}", yaml_quoted(TITLE)),
                    format!("description: {}", yaml_quoted(DESCRIPTION)),
                    format!("registry: {}", yaml_quoted(REGISTRY)),
                    "sources:".to_owned(),
                    "  ontology:".to_owned(),
                    format!("    - {}", yaml_quoted(ONTOLOGY_FILE)),
                ]);
                format!("{}\n", lines.join("\n"))
            }
            "toml" => {
                let prefixes: Vec<String> = project
                    .owned_iri_prefixes
                    .iter()
                    .map(|prefix| toml_quoted(prefix))
                    .collect();
                [
                    "schemaVersion = 1".to_owned(),
                    format!("canonicalIri = {}", toml_quoted(&project.canonical_iri)),
                    format!("alias = {}", toml_quoted(&project.alias)),
                    format!("ownedIriPrefixes = [{}]", prefixes.join(", ")),
                    format!("title = {}", toml_quoted(TITLE)),
                    format!("description = {}", toml_quoted(DESCRIPTION)),
                    format!("registry = {}", toml_quoted(REGISTRY)),
                    String::new(),
                    "[sources]".to_owned(),
                    format!("ontology = [{}]\n", toml_quoted(ONTOLOGY_FILE)),
                ]
                .join("\n")
            }
            // json and jsonc: `JSON.stringify(canonicalObject(manifest, true), null, 2)`.
            _ => {
                let prefixes: Vec<String> = project
                    .owned_iri_prefixes
                    .iter()
                    .map(|prefix| format!("    {}", json_string(prefix)))
                    .collect();
                format!(
                    "{{\n  \"$schema\": {},\n  \"schemaVersion\": 1,\n  \"canonicalIri\": {},\n  \"alias\": {},\n  \"ownedIriPrefixes\": [\n{}\n  ],\n  \"title\": {},\n  \"description\": {},\n  \"registry\": {},\n  \"sources\": {{\n    \"ontology\": [\n      {}\n    ]\n  }}\n}}\n",
                    json_string(SCHEMA_URL),
                    json_string(&project.canonical_iri),
                    json_string(&project.alias),
                    prefixes.join(",\n"),
                    json_string(TITLE),
                    json_string(DESCRIPTION),
                    json_string(REGISTRY),
                    json_string(ONTOLOGY_FILE),
                )
            }
        };
        (file, text)
    }

    /// The template with each placeholder replaced in one pass, as `ontologyText`'s template literal fills it: a
    /// value that itself contains a placeholder stays as it is.
    pub fn fill(template: &str, values: &[(&str, &str)]) -> String {
        let mut out = String::with_capacity(template.len());
        let mut rest = template;
        'scan: while !rest.is_empty() {
            for (placeholder, value) in values {
                if let Some(after) = rest.strip_prefix(placeholder) {
                    out.push_str(value);
                    rest = after;
                    continue 'scan;
                }
            }
            let next = rest.chars().next().map_or(1, char::len_utf8);
            out.push_str(&rest[..next]);
            rest = &rest[next..];
        }
        out
    }

    /// The three files, sorted by path: the manifest, the canonical empty lock and the ontology.
    pub fn files(project: &Project) -> Vec<(String, Vec<u8>)> {
        let (manifest_file, manifest_text) = manifest(project);
        let lock = empty_lock(&Identity {
            canonical_iri: project.canonical_iri.clone(),
            alias: project.alias.clone(),
            native_gate: None,
        });
        let ontology = fill(
            ONTOLOGY_TEMPLATE,
            &[
                ("@@OWNED_PREFIX@@", &project.owned_iri_prefixes[0]),
                ("@@CANONICAL_IRI@@", &project.canonical_iri),
            ],
        );
        let mut files = vec![
            (manifest_file, manifest_text.into_bytes()),
            ("erden.lock".to_owned(), lock),
            (ONTOLOGY_FILE.to_owned(), ontology.into_bytes()),
        ];
        files.sort_by(|left, right| left.0.cmp(&right.0));
        files
    }

    /// `terminalText` of packages/project/src/init/render.ts: every escape is a `\uXXXX`.
    pub fn terminal_text(value: &str) -> String {
        let mut out = String::new();
        for character in value.replace('\\', "\\\\").chars() {
            if matches!(
                character,
                '\u{0}'..='\u{1f}'
                    | '\u{7f}'..='\u{9f}'
                    | '\u{61c}'
                    | '\u{200e}'
                    | '\u{200f}'
                    | '\u{2028}'
                    | '\u{2029}'
                    | '\u{202a}'..='\u{202e}'
                    | '\u{2066}'..='\u{206f}'
            ) {
                out.push_str(&format!("\\u{:04x}", u32::from(character)));
            } else {
                out.push(character);
            }
        }
        out
    }

    /// `renderInitProjectReport`.
    pub fn text_report(project: &Project, files: &[(String, Vec<u8>)]) -> String {
        let mut out = format!(
            "Initialized {} ({})\n",
            terminal_text(&project.alias),
            terminal_text(&project.canonical_iri)
        );
        for (path, _) in files {
            out.push_str(&format!("- {}\n", terminal_text(path)));
        }
        out
    }

    #[derive(Serialize)]
    struct ReportFile<'a> {
        bytes: usize,
        #[serde(rename = "contentDigest")]
        content_digest: String,
        path: &'a str,
    }

    #[derive(Serialize)]
    struct ReportManifest<'a> {
        alias: &'a str,
        #[serde(rename = "canonicalIri")]
        canonical_iri: &'a str,
        file: &'a str,
        format: &'a str,
        #[serde(rename = "ownedIriPrefixes")]
        owned_iri_prefixes: &'a [String],
    }

    #[derive(Serialize)]
    struct Report<'a> {
        files: Vec<ReportFile<'a>>,
        manifest: ReportManifest<'a>,
        outcome: &'a str,
        schema: &'a str,
    }

    /// `encodeInitProjectReport`.
    pub fn json_report(project: &Project, files: &[(String, Vec<u8>)]) -> Vec<u8> {
        let (manifest_file, _) = manifest(project);
        let mut out = crate::output::json(&Report {
            files: files
                .iter()
                .map(|(path, bytes)| ReportFile {
                    bytes: bytes.len(),
                    content_digest: format!("sha256:{}", hex(&Sha256::digest(bytes))),
                    path,
                })
                .collect(),
            manifest: ReportManifest {
                alias: &project.alias,
                canonical_iri: &project.canonical_iri,
                file: &manifest_file,
                format: &project.format,
                owned_iri_prefixes: &project.owned_iri_prefixes,
            },
            outcome: "initialized",
            schema: REPORT_SCHEMA,
        });
        out.push(b'\n');
        out
    }

    #[cfg(test)]
    mod tests {
        use super::{files, json_report, project, text_report};
        use crate::generated::init::SAMPLES;

        /// Every sample of the CLI's own init service, byte for byte.
        #[test]
        fn renders_as_the_init_service() {
            for sample in SAMPLES {
                let owned: Vec<String> = sample
                    .owned_iri_prefixes
                    .iter()
                    .map(|prefix| (*prefix).to_owned())
                    .collect();
                let project = project(
                    Some(sample.format),
                    sample.canonical_iri,
                    sample.alias,
                    &owned,
                )
                .expect("a sample the front vouches for");
                let written = files(&project);
                let expected: Vec<(String, Vec<u8>)> = sample
                    .files
                    .iter()
                    .map(|(path, text)| ((*path).to_owned(), text.as_bytes().to_vec()))
                    .collect();
                assert_eq!(
                    written, expected,
                    "{} {:?}",
                    sample.format, sample.canonical_iri
                );
                assert_eq!(text_report(&project, &written), sample.text);
                assert_eq!(
                    String::from_utf8(json_report(&project, &written)).unwrap(),
                    sample.json
                );
            }
        }

        #[test]
        fn leaves_other_identities_to_the_cli() {
            let none: &[String] = &[];
            assert!(project(None, Some("urn:example:x"), None, none).is_none());
            assert!(project(None, Some("https://example.org/a b"), None, none).is_none());
            assert!(project(None, None, Some("example/project"), none).is_none());
            assert!(project(None, Some("https://example.org/x#y"), None, none).is_none());
            let twice = [
                "https://example.org/a#".to_owned(),
                "https://example.org/a#".to_owned(),
            ];
            assert!(project(None, None, None, &twice).is_none());
            let long = format!("https://example.org/{}", "a".repeat(1100));
            assert!(project(None, Some(&long), None, none).is_none());
        }
    }
}

#[cfg(not(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu")))]
mod project {
    use super::{Options, Outcome};

    pub fn init(_options: &Options) -> Outcome {
        Outcome::HandOff
    }
}

#[cfg(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu"))]
mod project {
    use std::ffi::CString;
    use std::fs;
    use std::io::{self, Write};
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
    use std::path::{Path, PathBuf};

    use super::render::{self, terminal_text};
    use super::{Options, Outcome};
    use crate::commands::Answer;
    use crate::contracts::exit;
    use crate::contracts::recovery::{Cause, Failure, has_recovery, write_failure};
    use crate::engines::known_answer;
    use crate::generated::engines::REASONER_PACKAGE;
    use crate::generated::known_answers::REASONER_KNOWN_ANSWER;
    use crate::paths;

    /// The codes this command may report once it decides to write.
    const CODES: &[&str] = &[
        "INIT_PARENT_UNAVAILABLE",
        "INIT_ROLLBACK_UNSAFE",
        "INIT_TARGET_EXISTS",
        "INIT_TRANSACTION_FAILED",
    ];
    /// `NAME_MAX`, and what the staging name `.<name>.erden-init-<uuid>` adds to the target's name.
    const NAME_MAX: usize = 255;
    const STAGING_EXTRA: usize = ".".len() + ".erden-init-".len() + 36;

    /// An `InitProjectError`: its code, message and the coded errors below it, outermost first.
    struct InitError {
        code: &'static str,
        message: &'static str,
        causes: Vec<Cause>,
    }

    impl InitError {
        fn new(code: &'static str, message: &'static str, causes: Vec<Cause>) -> Self {
            InitError {
                code,
                message,
                causes,
            }
        }
    }

    /// What the CLI's transaction throws: a file system error, or its own error.
    enum Raised {
        Fs(Cause),
        Init(InitError),
    }

    /// The name Node.js gives an `errno` (libuv's), for the errors a file operation here meets.
    fn errno_name(error: &io::Error) -> Option<&'static str> {
        Some(match error.raw_os_error()? {
            libc::EPERM => "EPERM",
            libc::ENOENT => "ENOENT",
            libc::EIO => "EIO",
            libc::EACCES => "EACCES",
            libc::EBUSY => "EBUSY",
            libc::EEXIST => "EEXIST",
            libc::EXDEV => "EXDEV",
            libc::ENOTDIR => "ENOTDIR",
            libc::EISDIR => "EISDIR",
            libc::EINVAL => "EINVAL",
            libc::ENFILE => "ENFILE",
            libc::EMFILE => "EMFILE",
            libc::EFBIG => "EFBIG",
            libc::ENOSPC => "ENOSPC",
            libc::EROFS => "EROFS",
            libc::EMLINK => "EMLINK",
            libc::ENAMETOOLONG => "ENAMETOOLONG",
            libc::ENOTEMPTY => "ENOTEMPTY",
            libc::ELOOP => "ELOOP",
            libc::EDQUOT => "EDQUOT",
            _ => return None,
        })
    }

    /// A Node.js file system error as `causesBelow` reads it: its code, and a message that names the absolute path
    /// (so `causesBelow` leaves the message out, as it does for the CLI's).
    fn fs_cause(error: &io::Error, syscall: &str, path: &Path) -> Cause {
        let code = errno_name(error).unwrap_or("UNKNOWN");
        Cause {
            code: code.to_owned(),
            message: format!("{code}: {error}, {syscall} '{}'", path.display()),
        }
    }

    /// What `fail` writes for `error` (`renderInitProjectError` and the recovery lines), as the answer.
    fn failure(error: &InitError, json: bool) -> Option<Answer> {
        let rendered = format!(
            "Erden init failed [{}]: {}\n",
            terminal_text(error.code),
            terminal_text(error.message)
        );
        let stderr = write_failure(&Failure {
            command: "init",
            json,
            code: error.code,
            message: error.message,
            exit_code: exit::OPERATIONAL,
            rendered: &rendered,
            causes: &error.causes,
            ..Failure::default()
        })?;
        Some(Answer {
            stdout: Vec::new(),
            stderr,
            code: exit::OPERATIONAL,
            check_path: None,
        })
    }

    pub fn init(options: &Options) -> Outcome {
        decide(options).unwrap_or(Outcome::HandOff)
    }

    /// The outcome, or None to hand off; nothing is written, the engine records included, before every hand-off is
    /// decided.
    fn decide(options: &Options) -> Option<Outcome> {
        if !CODES.iter().all(|code| has_recovery(code)) {
            return None;
        }
        let project = render::project(
            options.format.as_deref(),
            options.canonical_iri.as_deref(),
            options.alias.as_deref(),
            &options.owned_iri_prefixes,
        )?;
        let files = render::files(&project);
        // The toolchain inspection of the lock: the reasoner the CLI would resolve, verified, and its known answer.
        let resolved = known_answer::resolved()?;
        known_answer::fixture(&resolved.reasoner_distribution, &REASONER_KNOWN_ANSWER)?;
        let records = crate::engines::verified()?;
        known_answer::passes(
            &resolved.reasoner_package,
            REASONER_PACKAGE.binary,
            &REASONER_KNOWN_ANSWER,
        )?;
        let cwd = std::env::current_dir().ok()?;
        let target = paths::resolve(cwd.to_str()?, &options.target);
        let ready = target_ready(&target)?;
        // Nothing hands the command off from here: the verification records may be written.
        records.keep();
        let answer = match ready {
            Err(error) => failure(&error, options.json)?,
            Ok((parent, token)) => {
                match commit(&parent, paths::basename(&target), &token, &files) {
                    Ok(()) => Answer::stdout(if options.json {
                        render::json_report(&project, &files)
                    } else {
                        render::text_report(&project, &files).into_bytes()
                    }),
                    // The front has written: it answers as the CLI would, whatever happens.
                    Err(error) => failure(&error, options.json).unwrap_or_else(|| Answer {
                        stdout: Vec::new(),
                        stderr: format!("Erden init failed [{}]: {}\n", error.code, error.message)
                            .into_bytes(),
                        code: exit::OPERATIONAL,
                        check_path: None,
                    }),
                }
            }
        };
        Some(Outcome::Answered(answer))
    }

    /// The portable identity (`portableIdentity`: NFC, then lowercase) of a directory entry, for comparison with an
    /// ASCII name: Some(identity) when it is ASCII, None when it cannot equal any ASCII name. Err for an entry with a
    /// character whose NFC form is ASCII (KELVIN SIGN, GREEK QUESTION MARK, GREEK VARIA), which the front leaves to
    /// the CLI.
    fn ascii_identity(entry: &[u8]) -> Result<Option<String>, ()> {
        let Ok(text) = std::str::from_utf8(entry) else {
            // Node.js decodes it with replacement characters, which are not ASCII.
            return Ok(None);
        };
        if text
            .chars()
            .any(|character| matches!(character, '\u{212a}' | '\u{37e}' | '\u{1fef}'))
        {
            return Err(());
        }
        Ok(text.is_ascii().then(|| text.to_ascii_lowercase()))
    }

    /// The checks of the CLI's commit before it writes: Some(Ok((parent, transaction token))) to write, Some(Err) for
    /// the CLI's refusal, None to hand off.
    fn target_ready(target: &str) -> Option<Result<(PathBuf, String), InitError>> {
        let name = paths::basename(target);
        let parent = paths::dirname(target);
        if name.is_empty() || !name.is_ascii() || name.len() + STAGING_EXTRA > NAME_MAX {
            return None;
        }
        // Every ancestor of the parent, from the root, a directory and no link.
        let mut ancestor = PathBuf::from("/");
        for segment in parent.split('/').filter(|segment| !segment.is_empty()) {
            ancestor.push(segment);
            match fs::symlink_metadata(&ancestor) {
                Ok(meta) if meta.file_type().is_dir() => {}
                Ok(_) => {
                    return Some(Err(InitError::new(
                        "INIT_PARENT_UNAVAILABLE",
                        "The target parent may not traverse a symbolic or reparse path",
                        Vec::new(),
                    )));
                }
                Err(error) => {
                    // Only the errors the front names as Node.js does.
                    errno_name(&error).filter(|code| {
                        matches!(
                            *code,
                            "ENOENT" | "ENOTDIR" | "EACCES" | "ELOOP" | "ENAMETOOLONG"
                        )
                    })?;
                    return Some(Err(InitError::new(
                        "INIT_PARENT_UNAVAILABLE",
                        "The target parent directory is unavailable",
                        vec![fs_cause(&error, "lstat", &ancestor)],
                    )));
                }
            }
        }
        let parent = PathBuf::from(parent);
        if fs::canonicalize(&parent).ok()? != parent {
            return None;
        }
        match fs::symlink_metadata(parent.join(name)) {
            Ok(_) => {
                return Some(Err(InitError::new(
                    "INIT_TARGET_EXISTS",
                    "The target already exists; Erden will not overwrite it",
                    Vec::new(),
                )));
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(_) => return None,
        }
        let wanted = name.to_ascii_lowercase();
        for entry in fs::read_dir(&parent).ok()? {
            let entry = entry.ok()?;
            if ascii_identity(entry.file_name().as_bytes()).ok()?.as_deref() == Some(&wanted) {
                return Some(Err(InitError::new(
                    "INIT_TARGET_EXISTS",
                    "A portable-equivalent target already exists; Erden will not overwrite it",
                    Vec::new(),
                )));
            }
        }
        // The CLI's first write is its staging directory in the parent.
        let parent_c = CString::new(parent.as_os_str().as_bytes()).ok()?;
        // SAFETY: access reads the NUL-terminated path and has no other preconditions.
        if unsafe { libc::access(parent_c.as_ptr(), libc::W_OK | libc::X_OK) } != 0 {
            return None;
        }
        let token = crate::session::random_uuid()?;
        Some(Ok((parent, token)))
    }

    /// What the transaction created, for the rollback.
    #[derive(Default)]
    struct Created {
        staging: Option<PathBuf>,
        files: Vec<PathBuf>,
        target: Option<PathBuf>,
    }

    impl Created {
        /// Removes what was created, files first; false when something could not be removed.
        fn roll_back(&self) -> bool {
            let mut clean = true;
            for path in self.files.iter().rev() {
                if fs::symlink_metadata(path).is_ok() && fs::remove_file(path).is_err() {
                    clean = false;
                }
            }
            for directory in [&self.target, &self.staging].into_iter().flatten() {
                if fs::symlink_metadata(directory).is_ok() && fs::remove_dir(directory).is_err() {
                    clean = false;
                }
            }
            clean
        }
    }

    fn write_new(path: &Path, bytes: &[u8]) -> io::Result<()> {
        fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(path)?
            .write_all(bytes)
    }

    /// The CLI's transaction. On a failure it rolls back what it created and returns the CLI's error for it.
    fn commit(
        parent: &Path,
        name: &str,
        token: &str,
        files: &[(String, Vec<u8>)],
    ) -> Result<(), InitError> {
        let mut created = Created::default();
        let Err(raised) = transaction(parent, name, token, files, &mut created) else {
            return Ok(());
        };
        if !created.roll_back() {
            let causes = match raised {
                Raised::Fs(cause) => vec![cause],
                Raised::Init(error) => {
                    let mut causes = vec![Cause {
                        code: error.code.to_owned(),
                        message: error.message.to_owned(),
                    }];
                    causes.extend(error.causes);
                    causes
                }
            };
            return Err(InitError::new(
                "INIT_ROLLBACK_UNSAFE",
                "Init left an inert target without a published manifest because ownership changed during rollback",
                causes,
            ));
        }
        Err(match raised {
            Raised::Fs(cause) => InitError::new(
                "INIT_TRANSACTION_FAILED",
                "The project could not be initialized; no scaffold was retained",
                vec![cause],
            ),
            Raised::Init(error) => error,
        })
    }

    fn transaction(
        parent: &Path,
        name: &str,
        token: &str,
        files: &[(String, Vec<u8>)],
        created: &mut Created,
    ) -> Result<(), Raised> {
        let fs_error =
            |error: io::Error, syscall: &str, path: &Path| Raised::Fs(fs_cause(&error, syscall, path));
        let staging = parent.join(format!(".{name}.erden-init-{token}"));
        fs::DirBuilder::new()
            .mode(0o700)
            .create(&staging)
            .map_err(|error| fs_error(error, "mkdir", &staging))?;
        created.staging = Some(staging.clone());
        for (path, bytes) in files {
            let output = staging.join(path);
            write_new(&output, bytes).map_err(|error| fs_error(error, "open", &output))?;
            created.files.push(output.clone());
            // The lock and the manifest are published at 0644, the ontology stays as written.
            if path == "erden.lock" || path.starts_with("erden.config.") {
                fs::set_permissions(&output, fs::Permissions::from_mode(0o644))
                    .map_err(|error| fs_error(error, "chmod", &output))?;
            }
        }
        let target = parent.join(name);
        if let Err(error) = fs::DirBuilder::new().mode(0o755).create(&target) {
            return Err(if error.kind() == io::ErrorKind::AlreadyExists {
                Raised::Init(InitError::new(
                    "INIT_TARGET_EXISTS",
                    "The target appeared during initialization; Erden did not overwrite it",
                    Vec::new(),
                ))
            } else {
                fs_error(error, "mkdir", &target)
            });
        }
        created.target = Some(target.clone());
        // The lock and the ontology first, the manifest last: a target with a manifest is a complete project.
        let (manifest, supports): (Vec<_>, Vec<_>) = files
            .iter()
            .partition(|(path, _)| path.starts_with("erden.config."));
        for (path, _) in supports.into_iter().chain(manifest) {
            let from = staging.join(path);
            let to = target.join(path);
            fs::rename(&from, &to).map_err(|error| fs_error(error, "rename", &from))?;
            created.files.retain(|file| *file != from);
            created.files.push(to);
        }
        fs::remove_dir(&staging).map_err(|error| fs_error(error, "rmdir", &staging))?;
        created.staging = None;
        Ok(())
    }

    #[cfg(test)]
    mod tests {
        use super::ascii_identity;

        #[test]
        fn compares_entries_as_portable_identities() {
            assert_eq!(ascii_identity(b"Project"), Ok(Some("project".to_owned())));
            assert_eq!(ascii_identity("café".as_bytes()), Ok(None));
            assert_eq!(ascii_identity(b"\xff"), Ok(None));
            assert_eq!(ascii_identity("\u{212a}it".as_bytes()), Err(()));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Options, parse};

    fn arguments(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| (*value).to_owned()).collect()
    }

    #[test]
    fn parses_as_init_command() {
        assert_eq!(
            parse(&arguments(&[
                "p",
                "--owned-prefix",
                "a",
                "--json",
                "--owned-prefix",
                "b",
                "--format",
                "toml"
            ])),
            Ok(Options {
                target: "p".to_owned(),
                format: Some("toml".to_owned()),
                owned_iri_prefixes: vec!["a".to_owned(), "b".to_owned()],
                json: true,
                ..Options::default()
            })
        );
        for (values, message) in [
            (&["p", "--json", "--json"][..], "--json may be specified only once"),
            (&["p", "--alias"][..], "--alias requires a value"),
            (&["p", "--alias", "--json"][..], "--alias requires a value"),
            (&["p", "--format", "xml"][..], "unsupported manifest format: xml"),
            (&["--format", "json", "--format", "json", "p"][..], "--format may be specified only once"),
            (&["p", "-x"][..], "unknown init flag: -x"),
            (&[][..], "init requires exactly one target directory"),
            (&["p", "q"][..], "init requires exactly one target directory"),
        ] {
            assert_eq!(parse(&arguments(values)), Err(message.to_owned()), "{values:?}");
        }
    }
}
