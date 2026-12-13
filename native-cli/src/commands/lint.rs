//! `erden lint`: `lintCommand` in apps/cli/src/main.ts. The front answers what it decides without the ontology: the
//! usage errors, and the manifest the lint cannot find (`discoverManifest` of packages/project/src/manifest: none in
//! the directory or any parent, more than one in a directory, or a `--config` path that is missing, no file or of an
//! unsupported extension). Linting a project it finds (its sources, the lock and the installed closure) is the
//! Node.js CLI's.

use std::fs;

use super::{Answer, Invocation, Outcome};
use crate::contracts::exit;
use crate::contracts::recovery::usage_failure;
use crate::generated::lint::{
    AMBIGUOUS, INVALID_PATH, MANIFEST_ERROR_HEADER, MANIFEST_FILENAMES, NOT_FOUND,
    REASON_EXTENSION, REASON_MISSING, REASON_NOT_A_FILE, SUPPORTED_MANIFEST_EXTENSIONS,
};
use crate::paths;

pub const NAMES: &[&str] = &["lint"];

/// What `lintCommand` parsed.
#[derive(Debug, Default, PartialEq, Eq)]
struct Options {
    project: Option<String>,
    config: Option<String>,
}

/// `RELEASE_VERSION` of apps/cli/src/main.ts: `^\d+\.\d+\.\d+(?:-[0-9A-Za-z.-]+)?(?:\+[0-9A-Za-z.-]+)?$`.
fn release_version(value: &str) -> bool {
    let (core, build) = match value.split_once('+') {
        Some((core, build)) => (core, Some(build)),
        None => (value, None),
    };
    let (core, pre) = match core.split_once('-') {
        Some((core, pre)) => (core, Some(pre)),
        None => (core, None),
    };
    let tail = |text: &str| {
        !text.is_empty()
            && text
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'.' || byte == b'-')
    };
    let numbers: Vec<&str> = core.split('.').collect();
    numbers.len() == 3
        && numbers
            .iter()
            .all(|number| !number.is_empty() && number.bytes().all(|byte| byte.is_ascii_digit()))
        && pre.is_none_or(tail)
        && build.is_none_or(tail)
}

/// `lintCommand`'s argument loop with `requireValue` and `markOnce`: the options, or the usage error's message.
fn parse(arguments: &[String]) -> Result<Options, String> {
    let mut options = Options::default();
    let mut positional: Vec<String> = Vec::new();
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
            "--json" => mark_once("--json")?,
            "--config" => {
                mark_once("--config")?;
                options.config = Some(require_value(index, argument)?);
                index += 1;
            }
            "--release-version" => {
                mark_once("--release-version")?;
                let value = require_value(index, argument)?;
                index += 1;
                if !release_version(&value) {
                    return Err("--release-version requires an exact version such as 1.2.3".to_owned());
                }
            }
            _ if argument.starts_with('-') => return Err(format!("unknown lint flag: {argument}")),
            _ => positional.push(argument.to_owned()),
        }
        index += 1;
    }
    if positional.len() > 1 {
        return Err("lint accepts at most one project directory".to_owned());
    }
    if options.config.is_some() && !positional.is_empty() {
        return Err("lint cannot combine a project directory with --config".to_owned());
    }
    options.project = positional.pop();
    Ok(options)
}

/// `template` with each `@@NAME@@` of `values` replaced, in one pass (a value may hold any text).
fn fill(template: &str, values: &[(&str, &str)]) -> String {
    let mut out = String::new();
    let mut rest = template;
    'scan: while !rest.is_empty() {
        for (name, value) in values {
            let placeholder = format!("@@{name}@@");
            if let Some(after) = rest.strip_prefix(placeholder.as_str()) {
                out.push_str(value);
                rest = after;
                continue 'scan;
            }
        }
        let mut characters = rest.chars();
        out.extend(characters.next());
        rest = characters.as_str();
    }
    out
}

/// What `discoverManifest` would fail with (the error's message), or None when it finds a manifest (or the front
/// cannot tell).
fn discovery_error(cwd: &str, options: &Options) -> Option<String> {
    let is_file = |path: &str| fs::metadata(path).is_ok_and(|meta| meta.is_file());
    if let Some(config) = &options.config {
        let path = paths::resolve(cwd, config);
        let reason = match fs::metadata(&path) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => REASON_MISSING,
            Err(_) => return None,
            Ok(meta) if !meta.is_file() => REASON_NOT_A_FILE,
            Ok(_) if !SUPPORTED_MANIFEST_EXTENSIONS
                .iter()
                .any(|extension| paths::basename(&path).ends_with(extension)) =>
            {
                REASON_EXTENSION
            }
            Ok(_) => return None,
        };
        return Some(fill(INVALID_PATH, &[("REASON", reason), ("PATH", &path)]));
    }
    let from = match &options.project {
        Some(project) => paths::resolve(cwd, project),
        None => paths::normalize(cwd),
    };
    // `initialSearchDirectory`: a file starts the search in its directory.
    let mut directory = match fs::metadata(&from) {
        Ok(meta) if !meta.is_dir() => paths::dirname(&from).to_owned(),
        Ok(_) => from.clone(),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => from.clone(),
        Err(_) => return None,
    };
    loop {
        let candidates: Vec<String> = MANIFEST_FILENAMES
            .iter()
            .map(|name| paths::join(&directory, name))
            .filter(|path| is_file(path))
            .collect();
        match candidates.len() {
            0 => {}
            1 => return None,
            _ => {
                let mut candidates = candidates;
                candidates.sort_unstable();
                return Some(fill(
                    AMBIGUOUS,
                    &[
                        ("CANDIDATES", &candidates.join(", ")),
                        ("DIRECTORY", &directory),
                    ],
                ));
            }
        }
        let parent = paths::dirname(&directory).to_owned();
        if parent == directory {
            return Some(fill(NOT_FOUND, &[("FROM", &from)]));
        }
        directory = parent;
    }
}

/// `terminalText` of packages/project/src/lint/render.ts: every escape is a `\uXXXX`.
fn terminal_text(value: &str) -> String {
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

pub fn run(invocation: &Invocation) -> Outcome {
    let options = match parse(invocation.rest) {
        Ok(options) => options,
        Err(message) => {
            // `runCli` reads `--json` from every argument.
            let json = invocation.rest.iter().any(|argument| argument == "--json");
            return match usage_failure("lint", &message, json) {
                Some(answer) => Outcome::Answered(answer),
                None => Outcome::HandOff,
            };
        }
    };
    let Some(cwd) = std::env::current_dir()
        .ok()
        .and_then(|cwd| cwd.to_str().map(str::to_owned))
    else {
        return Outcome::HandOff;
    };
    match discovery_error(&cwd, &options) {
        // `renderLintError` of the LINT_MANIFEST_INVALID error, its one detail the discovery error's message.
        Some(message) => Outcome::Answered(Answer {
            stdout: Vec::new(),
            stderr: format!("{MANIFEST_ERROR_HEADER}  {}\n", terminal_text(&message)).into_bytes(),
            code: exit::OPERATIONAL,
            check_path: None,
        }),
        None => Outcome::HandOff,
    }
}

#[cfg(test)]
mod tests {
    use super::{Options, fill, parse, release_version};

    fn arguments(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| (*value).to_owned()).collect()
    }

    #[test]
    fn parses_as_lint_command() {
        assert_eq!(
            parse(&arguments(&["--json", "dir", "--release-version", "1.2.3-rc.1+b.2"])),
            Ok(Options {
                project: Some("dir".to_owned()),
                config: None,
            })
        );
        for (values, message) in [
            (&["--json", "--json"][..], "--json may be specified only once"),
            (&["--config"][..], "--config requires a value"),
            (&["--config", "--json"][..], "--config requires a value"),
            (&["--release-version", "1.2"][..], "--release-version requires an exact version such as 1.2.3"),
            (&["-x"][..], "unknown lint flag: -x"),
            (&["a", "b"][..], "lint accepts at most one project directory"),
            (&["a", "--config", "c.json"][..], "lint cannot combine a project directory with --config"),
        ] {
            assert_eq!(parse(&arguments(values)), Err(message.to_owned()), "{values:?}");
        }
    }

    #[test]
    fn release_versions_are_the_cli_pattern() {
        for good in ["1.2.3", "0.0.0", "01.2.3", "1.2.3-a", "1.2.3-a.b-c", "1.2.3+x", "1.2.3-..+--", "1.2.3-a+b"] {
            assert!(release_version(good), "{good}");
        }
        for bad in ["1.2", "1.2.3.4", "v1.2.3", "1.2.3-", "1.2.3+", "1.2.3-a+b+c", "1.2.3_a", "１.2.3", ""] {
            assert!(!release_version(bad), "{bad}");
        }
    }

    #[test]
    fn fills_placeholders_once() {
        assert_eq!(
            fill("in @@A@@: @@B@@", &[("B", "@@A@@"), ("A", "/x@@B@@")]),
            "in /x@@B@@: @@A@@"
        );
    }
}
