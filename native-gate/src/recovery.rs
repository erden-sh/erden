//! The `erden.error/v1` line a failed check writes to standard error under `--json`, as apps/cli/src/recovery.ts
//! writes it (`writeCliFailure`), from the recovery catalog generated out of packages/contracts/src/recovery/catalog.ts
//! (src/recovery_catalog.rs, `node scripts/generate-native-cli.mjs`).

use serde_json::Value;

use crate::recovery_catalog::{CATALOG, CLI_VERSION_PLACEHOLDER};

/// The Erden CLI's version: apps/cli/package.json's, read when this crate is built (build.rs).
pub const CLI_VERSION: &str = env!("ERDEN_CLI_VERSION");

/// `writeCliFailure` lists at most this many related codes.
const MAXIMUM_RELATED: usize = 6;

fn entry(code: &str) -> Option<&'static str> {
    CATALOG
        .binary_search_by(|(candidate, _)| candidate.as_bytes().cmp(code.as_bytes()))
        .ok()
        .map(|index| CATALOG[index].1)
}

/// `hasErrorRecovery`: whether the catalog has an entry for `code`.
pub fn has_recovery(code: &str) -> bool {
    entry(code).is_some()
}

/// `JSON.stringify(errorRecovery(code, { cliVersion }))` for a code the catalog has.
pub fn recovery_json(code: &str) -> Option<String> {
    entry(code).map(|json| json.replace(CLI_VERSION_PLACEHOLDER, CLI_VERSION))
}

/// `checkReportFailureCodes` of apps/cli/src/recovery.ts: the error diagnostics of the reasoning, then each stage's
/// failure codes in the report schema's stage order, each once.
pub fn report_failure_codes(report: &Value) -> Vec<String> {
    let mut codes: Vec<String> = Vec::new();
    let mut add = |code: &str| {
        if !codes.iter().any(|item| item == code) {
            codes.push(code.to_owned());
        }
    };
    if let Some(diagnostics) = report["reasoning"]["diagnostics"].as_array() {
        for diagnostic in diagnostics {
            if diagnostic["severity"] == "error" {
                if let Some(code) = diagnostic["code"].as_str() {
                    add(code);
                }
            }
        }
    }
    for stage in [
        "sources",
        "reasoning",
        "core",
        "shacl",
        "competencyQuestions",
        "citations",
    ] {
        if let Some(list) = report["stages"][stage]["failureCodes"].as_array() {
            for code in list {
                if let Some(code) = code.as_str() {
                    add(code);
                }
            }
        }
    }
    codes
}

/// The `erden.error/v1` line, newline included, for a failure without diagnostics, stage or causes: what the CLI
/// writes for `CHECK_FAILED`. `related` are the codes that explain it, most specific first; as `writeCliFailure`
/// does, the failure's own code, codes the catalog does not have and repeats are left out, and at most six are kept.
pub fn error_document(
    command: &str,
    code: &str,
    message: &str,
    exit_code: i32,
    related: &[String],
) -> Option<Vec<u8>> {
    let recovery = recovery_json(code)?;
    let mut kept: Vec<&str> = Vec::new();
    for candidate in related {
        if candidate != code && has_recovery(candidate) && !kept.contains(&candidate.as_str()) {
            kept.push(candidate);
        }
    }
    kept.truncate(MAXIMUM_RELATED);
    let string = |value: &str| serde_json::to_string(value).unwrap_or_default();
    let mut line = format!(
        "{{\"schema\":\"erden.error/v1\",\"command\":{},\"code\":{},\"message\":{},\"exitCode\":{exit_code},\"cliVersion\":{},\"diagnostics\":[],\"recovery\":{recovery}",
        string(command),
        string(code),
        string(message),
        string(CLI_VERSION),
    );
    if !kept.is_empty() {
        let items: Vec<String> = kept.iter().filter_map(|item| recovery_json(item)).collect();
        line.push_str(&format!(",\"related\":[{}]", items.join(",")));
    }
    line.push_str("}\n");
    Some(line.into_bytes())
}

/// What `erden check --json` writes to standard error when the project did not pass: the `CHECK_FAILED` line with
/// the report's failure codes as related codes.
pub fn check_failed(command: &str, report: &Value) -> Option<Vec<u8>> {
    error_document(
        command,
        "CHECK_FAILED",
        "The check ran and the project did not pass it",
        1,
        &report_failure_codes(report),
    )
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{CATALOG, check_failed, error_document, has_recovery, report_failure_codes};

    #[test]
    fn catalog_is_sorted_and_has_the_check_codes() {
        assert!(
            CATALOG
                .windows(2)
                .all(|pair| pair[0].0.as_bytes() < pair[1].0.as_bytes())
        );
        for code in [
            "CHECK_FAILED",
            "CLI_USAGE",
            "shacl-conformance",
            "competency-question-conformance",
        ] {
            assert!(has_recovery(code), "{code}");
        }
        assert!(!has_recovery("no-such-code"));
    }

    #[test]
    fn related_codes_follow_the_cli() {
        let report = json!({
            "reasoning": { "diagnostics": [
                { "severity": "warning", "code": "borrowed-terms" },
                { "severity": "error", "code": "competency-question-conformance" },
            ] },
            "stages": {
                "citations": { "failureCodes": ["no-such-code"] },
                "shacl": { "failureCodes": ["shacl-conformance", "competency-question-conformance"] },
                "core": { "failureCodes": ["CHECK_FAILED"] },
            },
        });
        assert_eq!(
            report_failure_codes(&report),
            [
                "competency-question-conformance",
                "CHECK_FAILED",
                "shacl-conformance",
                "no-such-code"
            ]
        );
        let line = String::from_utf8(check_failed("check", &report).unwrap()).unwrap();
        let value: serde_json::Value = serde_json::from_str(&line).unwrap();
        let related: Vec<&str> = value["related"]
            .as_array()
            .unwrap()
            .iter()
            .map(|item| item["code"].as_str().unwrap())
            .collect();
        assert_eq!(
            related,
            ["competency-question-conformance", "shacl-conformance"]
        );
        assert!(line.ends_with("}\n") && !line[..line.len() - 1].contains('\n'));
        let bare = String::from_utf8(error_document("check", "CHECK_FAILED", "m", 1, &[]).unwrap())
            .unwrap();
        assert!(!bare.contains("\"related\""));
    }
}
