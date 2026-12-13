//! A failed command's standard error, as apps/cli/src/recovery.ts `writeCliFailure` writes it: with `--json`, one
//! `erden.error/v1` line; without, the command's own lines, then the causes and the recovery lines (cause, fix, docs).
//! The catalog is generated from packages/contracts/src/recovery/catalog.ts (src/generated/recovery.rs).
//!
//! `write_failure` returns None, and the command hands off, where this port does not decide exactly: a code the
//! catalog does not have (the CLI then writes a generic recovery), or a `cli-too-old` diagnostic (whose recovery names
//! the release the manifest needs).
#![allow(dead_code)] // The ports use them.

use serde_json::Value;

use crate::generated::recovery::{CATALOG, CLI_VERSION_PLACEHOLDER};
use crate::output::{json_string, terminal_text};

/// `writeCliFailure` lists at most this many related codes, and this many causes.
const MAXIMUM_RELATED: usize = 6;
const MAXIMUM_CAUSES: usize = 4;
/// A cause's message is cut to this many UTF-16 code units.
const MAXIMUM_CAUSE_MESSAGE: usize = 300;

fn entry(code: &str) -> Option<&'static (&'static str, &'static str, &'static str)> {
    CATALOG
        .binary_search_by(|(candidate, _, _)| candidate.as_bytes().cmp(code.as_bytes()))
        .ok()
        .map(|index| &CATALOG[index])
}

/// `hasErrorRecovery`: whether the catalog has an entry for `code`.
pub fn has_recovery(code: &str) -> bool {
    entry(code).is_some()
}

/// `JSON.stringify(errorRecovery(code, { cliVersion }))` for a code the catalog has.
pub fn recovery_json(code: &str) -> Option<String> {
    entry(code).map(|(_, json, _)| json.replace(CLI_VERSION_PLACEHOLDER, crate::CLI_VERSION))
}

/// `renderErrorRecovery(errorRecovery(code, { cliVersion }))` for a code the catalog has: the lines, newline ended.
pub fn recovery_text(code: &str) -> Option<String> {
    entry(code).map(|(_, _, text)| text.replace(CLI_VERSION_PLACEHOLDER, crate::CLI_VERSION))
}

/// A diagnostic of a failure (`CliErrorDiagnostic`).
#[derive(Clone, Debug, Default)]
pub struct Diagnostic {
    pub code: String,
    pub message: String,
    /// The file, relative to the project; with `line`, the line and column (1 unless given).
    pub file: Option<String>,
    pub line: Option<u64>,
    pub column: Option<u64>,
}

/// A coded error below the failure (`causesBelow`): code and message as the error carries them.
#[derive(Clone, Debug)]
pub struct Cause {
    pub code: String,
    pub message: String,
}

/// One failed command (`CliFailure` of apps/cli/src/recovery.ts, with `cliVersion` the front's own).
#[derive(Debug, Default)]
pub struct Failure<'a> {
    pub command: &'a str,
    pub json: bool,
    pub code: &'a str,
    pub message: &'a str,
    pub exit_code: i32,
    pub stage: Option<&'a str>,
    /// The command's own lines, newline ended, printed first without `--json`.
    pub rendered: &'a str,
    /// Diagnostics the rendering already lists.
    pub diagnostics: &'a [Diagnostic],
    /// The diagnostics of a `ManifestParseError` below the error (`manifestDiagnosticsBelow`): used only when
    /// `diagnostics` is empty, and then also printed, one line each, without `--json`.
    pub manifest_diagnostics: Option<&'a [Diagnostic]>,
    /// Every coded error below the failure, outermost first, before `causesBelow` filters them; at most the eight
    /// errors below it that `causesBelow` would visit.
    pub causes: &'a [Cause],
    /// More codes that explain the failure, most specific first.
    pub related_codes: &'a [&'a str],
}

/// `\s` of a JavaScript regular expression.
fn js_space(character: char) -> bool {
    matches!(
        character,
        '\t' | '\n' | '\u{b}' | '\u{c}' | '\r' | ' ' | '\u{a0}' | '\u{1680}' | '\u{2000}'
            ..='\u{200a}'
                | '\u{2028}'
                | '\u{2029}'
                | '\u{202f}'
                | '\u{205f}'
                | '\u{3000}'
                | '\u{feff}'
    )
}

/// `/(?:^|[\s'"(=:])(?:\/[^\s/]|[A-Za-z]:[\\/]|\\\\)/u`: an absolute POSIX or Windows path anywhere in a message.
fn holds_absolute_path(message: &str) -> bool {
    let characters: Vec<char> = message.chars().collect();
    (0..characters.len()).any(|start| {
        let boundary = start == 0 || {
            let before = characters[start - 1];
            js_space(before) || matches!(before, '\'' | '"' | '(' | '=' | ':')
        };
        let at = |offset: usize| characters.get(start + offset).copied();
        boundary
            && match (at(0), at(1), at(2)) {
                (Some('/'), Some(next), _) => !js_space(next) && next != '/',
                (Some(letter), Some(':'), Some('\\' | '/')) => letter.is_ascii_alphabetic(),
                (Some('\\'), Some('\\'), _) => true,
                _ => false,
            }
    })
}

/// `/^[A-Za-z][A-Za-z0-9_-]{2,127}$/u`.
fn cause_code(code: &str) -> bool {
    let bytes = code.as_bytes();
    (3..=128).contains(&bytes.len())
        && bytes[0].is_ascii_alphabetic()
        && bytes[1..]
            .iter()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
}

/// `message.slice(0, 300)`: the first 300 UTF-16 code units, a surrogate pair not split.
fn first_code_units(message: &str, maximum: usize) -> Option<String> {
    let mut units = 0;
    let mut out = String::new();
    for character in message.chars() {
        units += character.len_utf16();
        if units > maximum {
            // JavaScript would keep half a surrogate pair here; a string that ends in one is not decided here.
            return (units - character.len_utf16() == maximum).then_some(out);
        }
        out.push(character);
    }
    Some(out)
}

/// `causesBelow`, from the coded errors below the failure.
pub(crate) fn causes_below(causes: &[Cause]) -> Option<Vec<Cause>> {
    let mut kept: Vec<Cause> = Vec::new();
    for cause in causes {
        if kept.len() == MAXIMUM_CAUSES {
            break;
        }
        if !cause_code(&cause.code) {
            continue;
        }
        let repeat = kept
            .last()
            .is_some_and(|last| last.code == cause.code && last.message == cause.message);
        if !repeat {
            let message = if holds_absolute_path(&cause.message) {
                String::new()
            } else {
                first_code_units(&cause.message, MAXIMUM_CAUSE_MESSAGE)?
            };
            kept.push(Cause {
                code: cause.code.clone(),
                message,
            });
        }
    }
    Some(kept)
}

fn diagnostic_json(diagnostic: &Diagnostic) -> String {
    let mut out = format!(
        "{{\"code\":{},\"message\":{}",
        json_string(&diagnostic.code),
        json_string(&diagnostic.message)
    );
    if let Some(file) = &diagnostic.file {
        out.push_str(&format!(",\"file\":{}", json_string(file)));
    }
    if let Some(line) = diagnostic.line {
        out.push_str(&format!(",\"line\":{line}"));
    }
    if let Some(column) = diagnostic.column {
        out.push_str(&format!(",\"column\":{column}"));
    }
    out.push('}');
    out
}

/// `diagnosticLine` of apps/cli/src/recovery.ts.
fn diagnostic_line(diagnostic: &Diagnostic) -> String {
    let location = match &diagnostic.file {
        None => String::new(),
        Some(file) => match diagnostic.line {
            None => format!("{} ", terminal_text(file)),
            Some(line) => format!(
                "{}:{line}:{} ",
                terminal_text(file),
                diagnostic.column.unwrap_or(1)
            ),
        },
    };
    format!(
        "- {location}[{}] {}",
        terminal_text(&diagnostic.code),
        terminal_text(&diagnostic.message)
    )
}

/// What `writeCliFailure` writes to standard error for `failure`, or None where the front hands off (see above).
pub fn write_failure(failure: &Failure) -> Option<Vec<u8>> {
    let hidden = if failure.diagnostics.is_empty() {
        failure.manifest_diagnostics
    } else {
        None
    };
    let diagnostics: Vec<&Diagnostic> = failure
        .diagnostics
        .iter()
        .chain(hidden.unwrap_or_default())
        .collect();
    if diagnostics
        .iter()
        .any(|diagnostic| diagnostic.code == "cli-too-old")
    {
        return None;
    }
    let causes = causes_below(failure.causes)?;
    let mut related: Vec<&str> = Vec::new();
    for code in failure
        .related_codes
        .iter()
        .copied()
        .chain(
            diagnostics
                .iter()
                .map(|diagnostic| diagnostic.code.as_str()),
        )
        .chain(causes.iter().rev().map(|cause| cause.code.as_str()))
    {
        if code != failure.code && has_recovery(code) && !related.contains(&code) {
            related.push(code);
        }
    }
    related.truncate(MAXIMUM_RELATED);
    let recovery = recovery_json(failure.code)?;
    if failure.json {
        let mut line = format!(
            "{{\"schema\":\"erden.error/v1\",\"command\":{},\"code\":{},\"message\":{},\"exitCode\":{},\"cliVersion\":{}",
            json_string(failure.command),
            json_string(failure.code),
            json_string(failure.message),
            failure.exit_code,
            json_string(crate::CLI_VERSION),
        );
        if let Some(stage) = failure.stage {
            line.push_str(&format!(",\"stage\":{}", json_string(stage)));
        }
        let items: Vec<String> = diagnostics
            .iter()
            .map(|item| diagnostic_json(item))
            .collect();
        line.push_str(&format!(",\"diagnostics\":[{}]", items.join(",")));
        if !causes.is_empty() {
            let items: Vec<String> = causes
                .iter()
                .map(|cause| {
                    format!(
                        "{{\"code\":{},\"message\":{}}}",
                        json_string(&cause.code),
                        json_string(&cause.message)
                    )
                })
                .collect();
            line.push_str(&format!(",\"causes\":[{}]", items.join(",")));
        }
        line.push_str(&format!(",\"recovery\":{recovery}"));
        if !related.is_empty() {
            let items: Vec<String> = related
                .iter()
                .filter_map(|code| recovery_json(code))
                .collect();
            line.push_str(&format!(",\"related\":[{}]", items.join(",")));
        }
        line.push_str("}\n");
        return Some(line.into_bytes());
    }
    let mut out = failure.rendered.to_owned();
    if let Some(hidden) = hidden {
        let lines: Vec<String> = hidden.iter().map(diagnostic_line).collect();
        out.push_str(&format!("{}\n", lines.join("\n")));
    }
    for cause in &causes {
        let message = if cause.message.is_empty() {
            String::new()
        } else {
            format!(" {}", terminal_text(&cause.message))
        };
        out.push_str(&format!(
            "Caused by: [{}]{message}\n",
            terminal_text(&cause.code)
        ));
    }
    if related.is_empty() {
        out.push_str(&recovery_text(failure.code)?);
    } else {
        for code in &related {
            out.push_str(&format!(
                "\n[{}]\n{}",
                terminal_text(code),
                recovery_text(code)?
            ));
        }
        let docs: Value = serde_json::from_str(&recovery).ok()?;
        out.push_str(&format!(
            "\n[{}]\nDocs: {}\n",
            terminal_text(failure.code),
            docs["docs"].as_str()?
        ));
    }
    Some(out.into_bytes())
}

/// The `CLI_USAGE` failure of `usageFailure` (apps/cli/src/main.ts): `Erden usage error: <message>`, a blank line,
/// the help, then the recovery lines; or the `erden.error/v1` line under `--json`. Exit code 2.
pub fn usage_failure(command: &str, message: &str, json: bool) -> Option<crate::commands::Answer> {
    let rendered = format!(
        "Erden usage error: {}\n\n{}\n",
        terminal_text(message),
        crate::generated::help::CLI_HELP
    );
    let stderr = write_failure(&Failure {
        command,
        json,
        code: "CLI_USAGE",
        message,
        exit_code: crate::contracts::exit::USAGE,
        rendered: &rendered,
        ..Failure::default()
    })?;
    Some(crate::commands::Answer {
        stdout: Vec::new(),
        stderr,
        code: crate::contracts::exit::USAGE,
        check_path: None,
    })
}

#[cfg(test)]
mod tests {
    use super::{Cause, Diagnostic, Failure, has_recovery, usage_failure, write_failure};
    use crate::generated::recovery::{
        CATALOG, CLI_VERSION_PLACEHOLDER, SAMPLE_RELATED_JSON, SAMPLE_RELATED_TEXT,
        SAMPLE_USAGE_JSON, SAMPLE_USAGE_TEXT,
    };

    fn expected(sample: &str) -> String {
        sample.replace(CLI_VERSION_PLACEHOLDER, crate::CLI_VERSION)
    }

    #[test]
    fn the_catalog_is_sorted() {
        assert!(
            CATALOG
                .windows(2)
                .all(|pair| pair[0].0.as_bytes() < pair[1].0.as_bytes())
        );
        assert!(has_recovery("CLI_USAGE"));
        assert!(!has_recovery("no-such-code"));
    }

    /// The samples of scripts/native-cli-generated/recovery.mjs, as `writeCliFailure` wrote them.
    #[test]
    fn writes_what_write_cli_failure_writes() {
        for (json, sample) in [(false, SAMPLE_USAGE_TEXT), (true, SAMPLE_USAGE_JSON)] {
            let answer =
                usage_failure("erden", "help does not accept additional arguments", json).unwrap();
            assert_eq!(String::from_utf8(answer.stderr).unwrap(), expected(sample));
            assert_eq!(answer.code, 2);
        }
        let diagnostics = [Diagnostic {
            code: "manifest-invalid".to_owned(),
            message: "bad \u{2028} field".to_owned(),
            file: Some("erden.config.json".to_owned()),
            line: Some(3),
            column: Some(5),
        }];
        let cause = |code: &str, message: &str| Cause {
            code: code.to_owned(),
            message: message.to_owned(),
        };
        let causes = [
            cause("STORE_INVALID_INPUT", "outer"),
            cause("STORE_INVALID_INPUT", "outer"),
            cause("ab", "too short a code"),
            cause("INNER_CODE", "at /tmp/x"),
        ];
        let related = [
            "CHECK_FAILED",
            "INSTALL_PROJECT_MANIFEST_UNAVAILABLE",
            "no-such-code",
            "CHECK_FAILED",
            "CLI_USAGE",
        ];
        for (json, sample) in [(false, SAMPLE_RELATED_TEXT), (true, SAMPLE_RELATED_JSON)] {
            let written = write_failure(&Failure {
                command: "install",
                json,
                code: "INSTALL_PROJECT_MANIFEST_UNAVAILABLE",
                message: "The manifest \u{7} could not be read",
                exit_code: 3,
                stage: Some("manifest"),
                rendered: "Erden could not install [INSTALL_PROJECT_MANIFEST_UNAVAILABLE]\n",
                diagnostics: &diagnostics,
                manifest_diagnostics: None,
                causes: &causes,
                related_codes: &related,
            })
            .unwrap();
            assert_eq!(
                String::from_utf8(written).unwrap(),
                expected(sample),
                "json: {json}"
            );
        }
    }

    #[test]
    fn finds_absolute_paths_as_the_cli_does() {
        for message in [
            "at /tmp/x",
            "/a",
            "path=/x",
            "C:\\x",
            "(\\\\server",
            "'d:/x",
            "a:/b",
        ] {
            assert!(super::holds_absolute_path(message), "{message}");
        }
        for message in ["a/b", "//", "/ x", "1:\\x", "outer"] {
            assert!(!super::holds_absolute_path(message), "{message}");
        }
    }

    /// One `erden.error/v1` line: the front's (for the ports) is the gate's (for the check), on the gate's platform.
    #[cfg(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu"))]
    #[test]
    fn the_check_failed_line_is_the_gates() {
        let report = serde_json::json!({
            "outcome": "failed",
            "reasoning": { "diagnostics": [{ "severity": "error", "code": "shacl-conformance" }] },
            "stages": { "shacl": { "failureCodes": ["shacl-conformance", "competency-question-conformance"] } },
        });
        let codes = erden_gate::recovery::report_failure_codes(&report);
        let related: Vec<&str> = codes.iter().map(String::as_str).collect();
        let front = write_failure(&Failure {
            command: "check",
            json: true,
            code: "CHECK_FAILED",
            message: "The check ran and the project did not pass it",
            exit_code: 1,
            related_codes: &related,
            ..Failure::default()
        });
        assert_eq!(front, erden_gate::recovery::check_failed("check", &report));
    }
}
