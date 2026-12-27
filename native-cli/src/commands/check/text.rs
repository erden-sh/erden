//! The text report of `erden check` (without `--json`): `renderCheckProjectReport` of
//! packages/project/src/check/render.ts for standard output, and for a check that did not pass what `writeCliFailure`
//! of apps/cli/src/recovery.ts writes to standard error (src/contracts/recovery.rs, from the generated catalog).
//!
//! The Node.js CLI writes this report the same way on a terminal and off one: no color, no width, nothing that reads
//! the environment, so neither does this port.
//!
//! The port covers what the native gate writes. A report with anything else (reasoning diagnostics or a failed
//! reasoning stage, unsatisfiable classes, unreasoned findings, advisory competency questions, a refused SHACL
//! step), or a field of a type the CLI would not render as it does here, gets None, and the
//! front runs the Node.js CLI before writing a byte.

use serde_json::{Map, Value};

use crate::contracts::recovery::{Failure, write_failure};
use crate::generated::check_text::SHACL_UNSUPPORTED_CONSTRUCT_CODE;

/// `terminalText` of render.ts (not recovery.ts's, src/output.rs, which writes line breaks and tabs as `\uXXXX`): a backslash doubled, line breaks and tabs as `\n`, `\r`, `\t`, and the other controls
/// and the bidirectional and line-separator characters as `\uXXXX`.
pub fn terminal_text(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for character in value.chars() {
        match character {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{0}'..='\u{1f}'
            | '\u{7f}'..='\u{9f}'
            | '\u{61c}'
            | '\u{200e}'
            | '\u{200f}'
            | '\u{2028}'
            | '\u{2029}'
            | '\u{202a}'..='\u{202e}'
            | '\u{2066}'..='\u{206f}' => {
                out.push_str(&format!("\\u{:04x}", u32::from(character)));
            }
            other => out.push(other),
        }
    }
    out
}

fn object(value: &Value) -> Option<&Map<String, Value>> {
    value.as_object()
}

fn text(value: &Value) -> Option<&str> {
    value.as_str()
}

/// `String(count)` of a JSON integer.
fn count(value: &Value) -> Option<u64> {
    value.as_u64()
}

fn list(value: &Value) -> Option<&Vec<Value>> {
    value.as_array()
}

/// `value?.[key] ?? []` where the result must be an array: an absent or null holder or field is empty.
fn optional_list<'a>(holder: Option<&'a Value>, key: &str) -> Option<&'a [Value]> {
    match holder {
        None | Some(Value::Null) => Some(&[]),
        Some(holder) => match object(holder)?.get(key) {
            None | Some(Value::Null) => Some(&[]),
            Some(value) => list(value).map(Vec::as_slice),
        },
    }
}

fn plural(count: u64, noun: &str) -> String {
    format!("{count} {noun}{}", if count == 1 { "" } else { "s" })
}

fn failure_codes(stage: &Value) -> Option<Vec<&str>> {
    list(&stage["failureCodes"])?.iter().map(text).collect()
}

fn joined_codes(codes: &[&str]) -> String {
    codes
        .iter()
        .map(|code| terminal_text(code))
        .collect::<Vec<_>>()
        .join(", ")
}

/// `stageLine`: a refused SHACL step reads `refused`.
fn stage_line(name: &str, stage: &Value) -> Option<String> {
    let codes = failure_codes(stage)?;
    let status = if codes.contains(&SHACL_UNSUPPORTED_CONSTRUCT_CODE) {
        "refused"
    } else {
        text(&stage["status"])?
    };
    Some(if codes.is_empty() {
        format!("{name}: {status}")
    } else {
        format!("{name}: {status} ({})", joined_codes(&codes))
    })
}

fn unfired_count(self_test: &[Value]) -> Option<u64> {
    let mut unfired = 0;
    for item in self_test {
        if !item["fired"].as_bool()? {
            unfired += 1;
        }
    }
    Some(unfired)
}

/// `shaclStageLine`: a failed SHACL stage says whether violations or unfired self-tests failed it.
fn shacl_stage_line(stage: &Value) -> Option<String> {
    let details = match object(stage)?.get("details")? {
        Value::Null => return stage_line("SHACL", stage),
        details => object(details)?,
    };
    // A refused step (`unsupported`) is the Node.js CLI's.
    if details.contains_key("unsupported") {
        return None;
    }
    if details.get("conforms")?.as_bool()? {
        return stage_line("SHACL", stage);
    }
    let self_test = list(details.get("selfTest")?)?;
    let unfired = unfired_count(self_test)?;
    let violation = count(&details.get("counts")?["violation"])?;
    let mut causes = Vec::new();
    if violation != 0 || unfired != 0 {
        causes.push(plural(violation, "violation"));
    }
    if unfired != 0 {
        causes.push(format!(
            "{unfired} of {} did not fire on {} self-test fixture{}",
            plural(self_test.len() as u64, "shape"),
            if unfired == 1 { "its" } else { "their" },
            if unfired == 1 { "" } else { "s" },
        ));
    }
    if causes.is_empty() {
        return stage_line("SHACL", stage);
    }
    let codes = failure_codes(stage)?;
    Some(format!(
        "SHACL: {} ({}: {})",
        text(&stage["status"])?,
        joined_codes(&codes),
        causes.join("; ")
    ))
}

/// `renderCheckProjectReport` for a report the native gate wrote, or None for one it does not write.
pub fn render_report(report: &Value) -> Option<String> {
    let root = object(report)?;
    if root.contains_key("unreasoned") || root.contains_key("advisoryCompetencyQuestions") {
        return None;
    }
    let warnings = list(root.get("warnings")?)?;
    let manifest = &report["manifest"];
    let reasoning = object(root.get("reasoning")?)?;
    if !list(reasoning.get("diagnostics")?)?.is_empty()
        || !list(reasoning.get("unsatisfiableClasses")?)?.is_empty()
    {
        return None;
    }
    let stages = object(root.get("stages")?)?;
    let stage = |name: &str| stages.get(name).filter(|stage| stage.is_object());
    let (sources, reasoning_stage, core, shacl, questions, citations) = (
        stage("sources")?,
        stage("reasoning")?,
        stage("core")?,
        stage("shacl")?,
        stage("competencyQuestions")?,
        stage("citations")?,
    );
    // A failed reasoning stage lists diagnostics and limits the native gate never reports.
    if text(&reasoning_stage["status"])? == "failed" {
        return None;
    }
    let outcome = text(root.get("outcome")?)?;
    let consistency = match reasoning.get("consistency")? {
        Value::Null => String::new(),
        value => format!(", {}", text(value)?),
    };
    let tool = reasoning.get("tool")?;
    let mut lines = vec![
        format!(
            "Erden check {}: {}",
            terminal_text(text(&manifest["alias"])?),
            outcome.to_ascii_uppercase()
        ),
        format!("Manifest: {}", terminal_text(text(&manifest["file"])?)),
        format!(
            "Ontology: {}",
            terminal_text(text(&manifest["canonicalIri"])?)
        ),
        format!(
            "Reasoner: {}@{} ({}{consistency})",
            terminal_text(text(&tool["name"])?),
            terminal_text(text(&tool["version"])?),
            text(reasoning.get("outcome")?)?,
        ),
    ];
    if !outcome.is_ascii() {
        return None;
    }
    if reasoning.contains_key("completeness") {
        lines.push("Completeness: checked at qualification, not on this run".to_owned());
    }
    lines.push(String::new());
    lines.push(stage_line("Sources", sources)?);
    lines.push(stage_line("Reasoning", reasoning_stage)?);
    lines.push(stage_line("Core ontology", core)?);
    lines.push(shacl_stage_line(shacl)?);
    lines.push(stage_line("Competency questions", questions)?);
    lines.push(stage_line("Citations", citations)?);

    let mut failures: Vec<String> = Vec::new();
    for iri in optional_list(object(core)?.get("borrowedTerms"), "missing")? {
        failures.push(format!(
            "[core] borrowed term lacks a declaration: {}",
            terminal_text(text(iri)?)
        ));
    }
    for finding in optional_list(object(core)?.get("propertyDomainRange"), "findings")? {
        failures.push(format!(
            "[core] {} is missing {}",
            terminal_text(text(&finding["property"])?),
            text(&finding["missing"])?
        ));
    }
    let details = object(shacl)?.get("details");
    for finding in optional_list(details, "findings")? {
        if text(&finding["severity"])? == "Violation" {
            let focus = match object(finding)?.get("focus")? {
                Value::Null => String::new(),
                focus => format!(" (focus: {})", terminal_text(text(focus)?)),
            };
            failures.push(format!(
                "[shacl] {}{focus}",
                terminal_text(text(&finding["message"])?)
            ));
        }
    }
    let self_test = optional_list(details, "selfTest")?;
    let unfired = unfired_count(self_test)?;
    if unfired > 0 {
        failures.push(format!(
            "[shacl/self-test] {} did not fire on {} self-test fixture{}, so SHACL fails even with no violation: a shape must be shown to catch a bad node before it counts. Give each an sx:selftestFixture literal that it flags",
            plural(unfired, "shape"),
            if unfired == 1 { "its" } else { "their" },
            if unfired == 1 { "" } else { "s" },
        ));
    }
    for item in self_test {
        if !item["fired"].as_bool()? {
            let reason = match object(item)?.get("reason")? {
                Value::Null => String::new(),
                reason => format!(": {}", terminal_text(text(reason)?)),
            };
            failures.push(format!(
                "[shacl] self-test did not fire for {}{reason}",
                terminal_text(text(&item["shape"])?)
            ));
        }
    }
    for question in optional_list(object(questions)?.get("details"), "questions")? {
        if question["blocking"].as_bool()? {
            failures.push(format!(
                "[competency-questions] {}: {}",
                terminal_text(text(&question["id"])?),
                terminal_text(text(&question["reason"])?)
            ));
        }
    }
    for citation in optional_list(object(citations)?.get("details"), "citations")? {
        if citation["blocking"].as_bool()? {
            failures.push(format!(
                "[citations] {}: {}",
                terminal_text(text(&citation["observation"])?),
                text(&citation["status"])?
            ));
            for diagnostic in list(object(citation)?.get("metadataDiagnostics")?)? {
                let values = list(diagnostic.get("values")?)?
                    .iter()
                    .map(|value| text(value).map(terminal_text))
                    .collect::<Option<Vec<_>>>()?;
                failures.push(format!(
                    "[citations] ambiguous {}: {}",
                    terminal_text(text(&diagnostic["predicate"])?),
                    values.join(", ")
                ));
            }
        }
    }
    if !failures.is_empty() {
        lines.push(String::new());
        lines.push("Failures:".to_owned());
        for failure in failures {
            lines.push(format!("- {failure}"));
        }
    }
    if !warnings.is_empty() {
        lines.push(String::new());
        lines.push("Warnings:".to_owned());
        for warning in warnings {
            lines.push(format!(
                "- [{}/{}] {}",
                text(&warning["stage"])?,
                terminal_text(text(&warning["code"])?),
                terminal_text(text(&warning["message"])?)
            ));
        }
    }
    let mut out = lines.join("\n");
    out.push('\n');
    Some(out)
}

/// What `writeCliFailure` writes without `--json` for `CHECK_FAILED` (`fail` in apps/cli/src/main.ts, with no
/// rendering of its own): the recovery of each failure code of the report (the catalog's, most specific first, at most
/// six), then the docs of `CHECK_FAILED`; or, with no such code, the recovery of `CHECK_FAILED`.
pub fn check_failed(command: &str, report: &Value) -> Option<Vec<u8>> {
    let codes = erden_gate::recovery::report_failure_codes(report);
    let related: Vec<&str> = codes.iter().map(String::as_str).collect();
    write_failure(&Failure {
        command,
        json: false,
        code: "CHECK_FAILED",
        message: "The check ran and the project did not pass it",
        exit_code: crate::contracts::exit::SEMANTIC_FAILURE,
        related_codes: &related,
        ..Failure::default()
    })
}

#[cfg(test)]
mod tests {
    use crate::generated::check_text::RENDER_CASES;
    use crate::generated::recovery::CLI_VERSION_PLACEHOLDER;

    use super::{check_failed, render_report, terminal_text};

    /// The reports the generator rendered with the TypeScript CLI (scripts/native-cli-generated/check_text.mjs)
    /// render the same.
    #[test]
    fn renders_as_the_cli_does() {
        for case in RENDER_CASES {
            let report: serde_json::Value = serde_json::from_str(case.report).unwrap();
            assert_eq!(
                render_report(&report).as_deref(),
                case.stdout,
                "{}",
                case.name
            );
            if case.stdout.is_some() {
                let stderr = (report["outcome"] != "passed").then(|| {
                    String::from_utf8(check_failed("check", &report).unwrap())
                        .unwrap()
                        .replace(crate::CLI_VERSION, CLI_VERSION_PLACEHOLDER)
                });
                assert_eq!(stderr.as_deref(), case.stderr, "{}", case.name);
            }
        }
        assert!(RENDER_CASES.iter().any(|case| case.stdout.is_none()));
    }

    #[test]
    fn escapes_as_terminal_text() {
        assert_eq!(
            terminal_text("a\\b\t\n\r\u{0}\u{7f}\u{9f}\u{a0}\u{202e}\u{2069}\u{2070}é"),
            "a\\\\b\\t\\n\\r\\u0000\\u007f\\u009f\u{a0}\\u202e\\u2069\u{2070}é"
        );
    }
}
