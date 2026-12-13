//! `decodeCheckProjectReport` of packages/contracts/src/check/report.ts, for the report the native gate writes or
//! replays from its state: the Node.js CLI decodes the gate's report with it and refuses one it rejects
//! (`CHECK_NATIVE_GATE_REFUSED`, `runNativeGate` in packages/project/src/check/native-gate.ts), so the front answers
//! only from a report it accepts. The front also requires the bytes `encodeCheckProjectReport` writes for that report,
//! which the CLI prints for `--json`.
//!
//! The schema is generated from the Effect schema (src/generated/check_report.rs, scripts/native-cli-generated/
//! check_report.mjs). The semantic assertions after it are ported here by hand from `assertCanonicalOrdering`,
//! `assertUnreasonedSemantics`, `assertUndeclaredAnnotationProperties` and `assertReportSemantics`; the generated
//! verdict cases hold the port to the TypeScript decoder, and `PORTED_FROM` to the source it was ported from.
//!
//! Rejecting a report the CLI accepts costs only the hand-off; accepting one it rejects would answer where the CLI
//! refuses. So where JavaScript's semantics would need care (a number past 2^53, a sum that could round), the port
//! rejects.

use std::borrow::Cow;
use std::cmp::Ordering;
use std::collections::HashSet;

use erden_gate::canonical::{canonical, cmp_utf16, push_string};
use serde_json::Value;

use crate::generated::check_report::{
    NODES, Node, NumberCheck, Pattern, SHACL_UNSUPPORTED_CONSTRUCT_CODE, StringCheck,
    UNDECLARED_ANNOTATION_PROPERTY_WARNING, UNREASONED_EXAMPLE_LIMIT,
};

/// SHA-256 of the packages/contracts/src/check/report.ts this port follows. When the generated
/// `REPORT_SOURCE_SHA256` differs, review the semantic checks below against the changed source, then update it.
#[cfg(test)]
const PORTED_FROM: &str = "1733a9df922de609aa2c361962c1062aa6c76c8a2846d9d65cb180a908cb6788";

/// `Number.MAX_SAFE_INTEGER`: JavaScript computes exactly up to it.
const MAX_SAFE_INTEGER: i64 = (1 << 53) - 1;

/// The gate's report, when `decodeCheckProjectReport` accepts it and `encodeCheckProjectReport` writes it back as
/// these very bytes.
pub fn decode(bytes: &[u8]) -> Option<Value> {
    let report: Value = serde_json::from_slice(bytes).ok()?;
    if !accepts(&report) {
        return None;
    }
    let mut encoded = canonical(&report);
    encoded.push('\n');
    (encoded.as_bytes() == bytes).then_some(report)
}

/// Whether `decodeCheckProjectReport` accepts `report`.
fn accepts(report: &Value) -> bool {
    conforms(0, report)
        && canonical_ordering(report).is_some()
        && unreasoned_semantics(report).is_some()
        && undeclared_annotation_properties(report).is_some()
        && report_semantics(report).is_some()
}

/// Whether `value` is a value of the schema node `NODES[index]`.
fn conforms(index: u16, value: &Value) -> bool {
    match &NODES[usize::from(index)] {
        Node::Object(fields) => {
            let Value::Object(members) = value else {
                return false;
            };
            let mut present = 0;
            for field in *fields {
                match members.get(field.name) {
                    Some(member) if conforms(field.node, member) => present += 1,
                    Some(_) => return false,
                    None if field.optional => {}
                    None => return false,
                }
            }
            // A member the schema does not name is an error (`onExcessProperty: 'error'`).
            present == members.len()
        }
        Node::Array {
            head,
            rest,
            min,
            max,
        } => {
            let Value::Array(items) = value else {
                return false;
            };
            items.len() >= (*min).max(head.len())
                && max.is_none_or(|max| items.len() <= max)
                && items
                    .iter()
                    .enumerate()
                    .all(|(position, item)| match head.get(position) {
                        Some(&node) => conforms(node, item),
                        None => rest.is_some_and(|node| conforms(node, item)),
                    })
        }
        Node::Union(members) => members.iter().any(|&node| conforms(node, value)),
        Node::Texts(texts) => value.as_str().is_some_and(|text| texts.contains(&text)),
        Node::Integer(expected) => integer(value) == Some(*expected),
        Node::String(checks) => value
            .as_str()
            .is_some_and(|text| checks.iter().all(|check| string_check(check, text))),
        // Every number of the report is an integer; a fractional one is left to the CLI.
        Node::Number(checks) => integer(value).is_some_and(|number| {
            checks.iter().all(|check| match check {
                NumberCheck::Int => true,
                NumberCheck::AtLeast(minimum) => number >= *minimum,
                NumberCheck::Above(minimum) => number > *minimum,
            })
        }),
        Node::Boolean => value.is_boolean(),
        Node::Null => value.is_null(),
    }
}

/// A safe integer written as one (`1.0` and `1e0` are left to the CLI).
fn integer(value: &Value) -> Option<i64> {
    value
        .as_i64()
        .filter(|number| (-MAX_SAFE_INTEGER..=MAX_SAFE_INTEGER).contains(number))
}

fn utf16_length(text: &str) -> usize {
    if text.is_ascii() {
        text.len()
    } else {
        text.encode_utf16().count()
    }
}

fn string_check(check: &StringCheck, text: &str) -> bool {
    match check {
        StringCheck::MinLength(minimum) => utf16_length(text) >= *minimum,
        StringCheck::MaxLength(maximum) => utf16_length(text) <= *maximum,
        // A Rust string is well-formed: serde_json refuses a lone surrogate escape.
        StringCheck::WellFormed => true,
        StringCheck::PortablePath => portable_path(text),
        StringCheck::Pattern(pattern) => match pattern {
            Pattern::AbsoluteIri => absolute_iri(text),
            Pattern::Sha256 => text.strip_prefix("sha256:").is_some_and(|hex| {
                hex.len() == 64
                    && hex
                        .bytes()
                        .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
            }),
            Pattern::Identifier => identifier(text),
            Pattern::PackageAlias => text
                .strip_prefix('@')
                .and_then(|rest| rest.split_once('/'))
                .is_some_and(|(scope, name)| alias_part(scope) && alias_part(name)),
            Pattern::ParserIdentity => text.split_once('@').is_some_and(|(name, version)| {
                leading(name, |byte| byte.is_ascii_lowercase() || byte.is_ascii_digit())
                    && name.bytes().all(|byte| {
                        byte.is_ascii_lowercase()
                            || byte.is_ascii_digit()
                            || byte == b'.'
                            || byte == b'-'
                    })
                    && leading(version, |byte| byte.is_ascii_alphanumeric())
                    && version
                        .bytes()
                        .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'+' | b'-'))
            }),
        },
    }
}

/// Whether `text` starts with a byte `first` accepts.
fn leading(text: &str, first: impl Fn(u8) -> bool) -> bool {
    text.bytes().next().is_some_and(first)
}

/// `/^[A-Za-z0-9][A-Za-z0-9._:/#-]*$/u`
fn identifier(text: &str) -> bool {
    leading(text, |byte| byte.is_ascii_alphanumeric())
        && text
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b':' | b'/' | b'#' | b'-'))
}

/// `[a-z0-9][a-z0-9-]*`
fn alias_part(text: &str) -> bool {
    leading(text, |byte| byte.is_ascii_lowercase() || byte.is_ascii_digit())
        && text
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
}

/// `/^[A-Za-z][A-Za-z0-9+.-]*:(?!.*[\s\u0000-\u001f\u007f-\u009f\uD800-\uDFFF])[\s\S]+$/u`. A scheme character is
/// never a colon, so the scheme ends at the first one. The lookahead's `.` stops at a line terminator, but every line
/// terminator is itself in `\s`: so it rejects any such character anywhere after the colon.
fn absolute_iri(text: &str) -> bool {
    let Some((scheme, rest)) = text.split_once(':') else {
        return false;
    };
    leading(scheme, |byte| byte.is_ascii_alphabetic())
        && scheme
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'+' | b'.' | b'-'))
        && !rest.is_empty()
        && !rest.chars().any(|character| {
            // JavaScript's `\s` is Unicode White_Space and U+FEFF.
            character.is_whitespace() || character == '\u{feff}' || javascript_control(character)
        })
}

/// `[\u0000-\u001f\u007f-\u009f]`
fn javascript_control(character: char) -> bool {
    matches!(character, '\u{0}'..='\u{1f}' | '\u{7f}'..='\u{9f}')
}

/// The `PortablePath` filter: a non-empty relative path with forward slashes, no controls, and no empty, `.` or `..`
/// segment.
fn portable_path(text: &str) -> bool {
    let bytes = text.as_bytes();
    !text.is_empty()
        && !text.chars().any(javascript_control)
        && !text.contains('\\')
        && !text.starts_with('/')
        && !(bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':')
        && text
            .split('/')
            .all(|segment| !segment.is_empty() && segment != "." && segment != "..")
}

// The semantic checks. They run on a report that conforms to the schema, so a member is there exactly when the
// schema says, with its type; the accessors read it so.

fn text(value: &Value) -> &str {
    value.as_str().unwrap_or_default()
}

fn items(value: &Value) -> &[Value] {
    value.as_array().map_or(&[], Vec::as_slice)
}

fn number(value: &Value) -> i64 {
    value.as_i64().unwrap_or_default()
}

fn flag(value: &Value) -> bool {
    value.as_bool().unwrap_or_default()
}

/// A member the schema makes optional: None when absent.
fn optional<'a>(value: &'a Value, name: &str) -> Option<&'a Value> {
    value.get(name)
}

/// `cond ? ok : throw`, as an Option to chain with `?`.
fn ensure(condition: bool) -> Option<()> {
    condition.then_some(())
}

/// `assertSorted`: every key strictly after the one before, by UTF-16 code units.
fn strictly<'a>(values: &'a [Value], key: impl Fn(&'a Value) -> Cow<'a, str>) -> Option<()> {
    ensure(
        values
            .windows(2)
            .all(|pair| cmp_utf16(&key(&pair[0]), &key(&pair[1])) == Ordering::Less),
    )
}

/// `assertNondecreasing`: every key at or after the one before.
fn nondecreasing<'a>(values: &'a [Value], key: impl Fn(&'a Value) -> Cow<'a, str>) -> Option<()> {
    ensure(
        values
            .windows(2)
            .all(|pair| cmp_utf16(&key(&pair[0]), &key(&pair[1])) != Ordering::Greater),
    )
}

fn itself(value: &Value) -> Cow<'_, str> {
    Cow::Borrowed(text(value))
}

/// The member `name` of each value, as the key.
fn member(name: &'static str) -> impl Fn(&Value) -> Cow<'_, str> {
    move |value| Cow::Borrowed(text(&value[name]))
}

/// Parts joined with NUL, as the TypeScript keys are.
fn joined(parts: &[&str]) -> Cow<'static, str> {
    Cow::Owned(parts.join("\0"))
}

/// `JSON.stringify` of an array of strings.
fn strings_json(values: &[Value]) -> String {
    let mut out = String::from("[");
    for (position, value) in values.iter().enumerate() {
        if position > 0 {
            out.push(',');
        }
        push_string(&mut out, text(value));
    }
    out.push(']');
    out
}

/// `JSON.stringify` of decoded owners: their members in schema order.
fn owners_json(owners: &[Value]) -> String {
    let mut out = String::from("[");
    for (position, owner) in owners.iter().enumerate() {
        if position > 0 {
            out.push(',');
        }
        out.push_str("{\"role\":");
        push_string(&mut out, text(&owner["role"]));
        out.push_str(",\"canonicalIri\":");
        push_string(&mut out, text(&owner["canonicalIri"]));
        out.push_str(",\"ownedIriPrefixes\":");
        out.push_str(&strings_json(items(&owner["ownedIriPrefixes"])));
        out.push('}');
    }
    out.push(']');
    out
}

fn owner_key(owner: &Value) -> Cow<'_, str> {
    joined(&[text(&owner["role"]), text(&owner["canonicalIri"])])
}

fn owners_sorted(owners: &[Value]) -> Option<()> {
    strictly(owners, owner_key)?;
    for owner in owners {
        strictly(items(&owner["ownedIriPrefixes"]), itself)?;
    }
    Some(())
}

/// `compareCheckReportLocations`
fn compare_locations(left: &Value, right: &Value) -> Ordering {
    cmp_utf16(text(&left["file"]), text(&right["file"]))
        .then(number(&left["line"]).cmp(&number(&right["line"])))
        .then(number(&left["column"]).cmp(&number(&right["column"])))
}

/// `compareUnsupportedShaclConstructs`
fn compare_unsupported(left: &Value, right: &Value) -> Ordering {
    let at = |item: &Value, name: &str| optional(item, "location").map_or(0, |location| number(&location[name]));
    cmp_utf16(text(&left["file"]), text(&right["file"]))
        .then(at(left, "line").cmp(&at(right, "line")))
        .then(at(left, "column").cmp(&at(right, "column")))
        .then_with(|| cmp_utf16(text(&left["kind"]), text(&right["kind"])))
        .then_with(|| cmp_utf16(left["shape"].as_str().unwrap_or(""), right["shape"].as_str().unwrap_or("")))
        .then_with(|| cmp_utf16(text(&left["construct"]), text(&right["construct"])))
        .then_with(|| cmp_utf16(text(&left["message"]), text(&right["message"])))
        .then_with(|| cmp_utf16(text(&left["sourceId"]), text(&right["sourceId"])))
}

/// The files of the reported sources of `stage`.
fn stage_files<'a>(report: &'a Value, stage: &str) -> HashSet<&'a str> {
    items(&report["sources"]["files"])
        .iter()
        .filter(|item| item["stage"] == stage)
        .map(|item| text(&item["file"]))
        .collect()
}

/// The IDs of the reported sources of `stage`.
fn stage_ids<'a>(report: &'a Value, stage: &str) -> HashSet<&'a str> {
    items(&report["sources"]["files"])
        .iter()
        .filter(|item| item["stage"] == stage)
        .map(|item| text(&item["id"]))
        .collect()
}

/// `assertCanonicalOrdering`
fn canonical_ordering(report: &Value) -> Option<()> {
    let sources = &report["sources"];
    strictly(items(&sources["selectors"]), |item| {
        joined(&[text(&item["stage"]), text(&item["id"])])
    })?;
    strictly(items(&sources["files"]), |item| {
        joined(&[text(&item["stage"]), text(&item["file"]), text(&item["id"])])
    })?;
    strictly(items(&sources["citationRoots"]), member("name"))?;
    let reasoning = &report["reasoning"];
    let diagnostics = items(&reasoning["diagnostics"]);
    strictly(diagnostics, |item| {
        joined(&[
            text(&item["severity"]),
            text(&item["code"]),
            text(&item["message"]),
            &strings_json(items(&item["axiomIds"])),
        ])
    })?;
    let ontology_files = stage_files(report, "ontology");
    for diagnostic in diagnostics {
        let axioms = items(&diagnostic["axiomIds"]);
        strictly(axioms, itself)?;
        let locations = optional(diagnostic, "locations").map_or(&[][..], items);
        ensure(
            locations
                .windows(2)
                .all(|pair| compare_locations(&pair[0], &pair[1]) == Ordering::Less),
        )?;
        ensure(optional(diagnostic, "locations").is_none() || !axioms.is_empty())?;
        ensure(
            locations
                .iter()
                .all(|location| ontology_files.contains(text(&location["file"]))),
        )?;
    }
    let inferred = items(&reasoning["inferred"]);
    strictly(inferred, member("id"))?;
    for inference in inferred {
        strictly(items(&inference["premiseIds"]), itself)?;
        strictly(items(&inference["contributingSourceIds"]), itself)?;
        owners_sorted(items(&inference["contributingOwners"]))?;
    }
    let lemmas = optional(reasoning, "lemmas").map_or(&[][..], items);
    strictly(lemmas, member("id"))?;
    for lemma in lemmas {
        strictly(items(&lemma["premiseIds"]), itself)?;
    }
    let unsatisfiable = items(&reasoning["unsatisfiableClasses"]);
    strictly(unsatisfiable, |item| {
        joined(&[
            text(&item["classIri"]),
            text(&item["justificationDigest"]),
            &strings_json(items(&item["premiseIds"])),
            &strings_json(items(&item["contributingSourceIds"])),
            &owners_json(items(&item["contributingOwners"])),
        ])
    })?;
    for item in unsatisfiable {
        strictly(items(&item["premiseIds"]), itself)?;
        strictly(items(&item["contributingSourceIds"]), itself)?;
        owners_sorted(items(&item["contributingOwners"]))?;
    }
    let stages = &report["stages"];
    let borrowed = &stages["core"]["borrowedTerms"];
    if !borrowed.is_null() {
        strictly(items(&borrowed["used"]), itself)?;
        strictly(items(&borrowed["declared"]), itself)?;
        strictly(items(&borrowed["missing"]), itself)?;
    }
    let domain_range = &stages["core"]["propertyDomainRange"];
    if !domain_range.is_null() {
        strictly(items(&domain_range["properties"]), itself)?;
        strictly(items(&domain_range["findings"]), member("property"))?;
    }
    let shacl = &stages["shacl"]["details"];
    if !shacl.is_null() {
        let findings = items(&shacl["findings"]);
        nondecreasing(findings, |item| {
            joined(&[
                text(&item["severity"]),
                item["focus"].as_str().unwrap_or(""),
                item["path"].as_str().unwrap_or(""),
                item["shape"].as_str().unwrap_or(""),
                text(&item["message"]),
                &strings_json(items(&item["shapeSourceIds"])),
                &owners_json(items(&item["shapeOwners"])),
            ])
        })?;
        for finding in findings {
            strictly(items(&finding["shapeSourceIds"]), itself)?;
            owners_sorted(items(&finding["shapeOwners"]))?;
        }
        let shapes = items(&shacl["shapes"]);
        strictly(shapes, member("shape"))?;
        for shape in shapes {
            strictly(items(&shape["sourceIds"]), itself)?;
            owners_sorted(items(&shape["owners"]))?;
        }
        strictly(items(&shacl["selfTest"]), member("shape"))?;
        strictly(items(&shacl["sourceDigests"]), member("sourceId"))?;
        let unsupported = optional(shacl, "unsupported").map_or(&[][..], items);
        ensure(
            unsupported
                .windows(2)
                .all(|pair| compare_unsupported(&pair[0], &pair[1]) != Ordering::Greater),
        )?;
    }
    let advisory = optional(report, "advisoryCompetencyQuestions").unwrap_or(&Value::Null);
    for questions in [&stages["competencyQuestions"]["details"], advisory] {
        if questions.is_null() {
            continue;
        }
        let questions = items(&questions["questions"]);
        strictly(questions, member("id"))?;
        for question in questions {
            owners_sorted(std::slice::from_ref(&question["owner"]))?;
            strictly(items(&question["metadataDiagnostics"]), |item| {
                joined(&[text(&item["code"]), text(&item["message"])])
            })?;
        }
    }
    let citations = &stages["citations"]["details"];
    if !citations.is_null() {
        let citations = items(&citations["citations"]);
        strictly(citations, member("observation"))?;
        for citation in citations {
            strictly(items(&citation["affectedFacts"]), itself)?;
            let diagnostics = items(&citation["metadataDiagnostics"]);
            strictly(diagnostics, |item| {
                joined(&[text(&item["predicate"]), &strings_json(items(&item["values"]))])
            })?;
            for diagnostic in diagnostics {
                strictly(items(&diagnostic["values"]), itself)?;
            }
            nondecreasing(items(&citation["files"]), |item| {
                let exists = match &item["exists"] {
                    Value::Bool(true) => "true",
                    Value::Bool(false) => "false",
                    _ => "null",
                };
                joined(&[text(&item["path"]), exists, item["gitState"].as_str().unwrap_or("")])
            })?;
        }
    }
    strictly(items(&report["warnings"]), |item| {
        joined(&[text(&item["stage"]), text(&item["code"]), text(&item["message"])])
    })
}

/// A sum of counts, None past `Number.MAX_SAFE_INTEGER` (where JavaScript's would round).
fn safe_sum(mut values: impl Iterator<Item = i64>) -> Option<i64> {
    values
        .try_fold(0_i64, |total, value| total.checked_add(value))
        .filter(|total| *total <= MAX_SAFE_INTEGER)
}

/// `assertUnreasonedSemantics`
fn unreasoned_semantics(report: &Value) -> Option<()> {
    let Some(unreasoned) = optional(report, "unreasoned") else {
        return Some(());
    };
    let ontology_files = stage_files(report, "ontology");
    let files_ok = |files: &[Value]| {
        strictly(files, itself)?;
        ensure(files.iter().all(|file| ontology_files.contains(text(file))))
    };
    let constructs = items(&unreasoned["constructs"]);
    strictly(constructs, |item| {
        joined(&[text(&item["group"]), text(&item["construct"])])
    })?;
    for construct in constructs {
        let examples = items(&construct["examples"]);
        let example_statements =
            safe_sum(examples.iter().map(|item| number(&item["statementCount"])))?;
        let finding_count = number(&construct["findingCount"]);
        let statement_count = number(&construct["statementCount"]);
        let listed = i64::try_from(examples.len()).ok()?;
        let limit = i64::try_from(UNREASONED_EXAMPLE_LIMIT).ok()?;
        ensure(
            listed == finding_count.min(limit)
                && example_statements <= statement_count
                && statement_count - example_statements >= finding_count - listed,
        )?;
        for example in examples {
            files_ok(items(&example["files"]))?;
            if let Some(location) = optional(example, "location") {
                ensure(ontology_files.contains(text(&location["file"])))?;
            }
        }
        if let Some(owl) = optional(construct, "owlConstructs") {
            let owl = items(owl);
            strictly(owl, member("name"))?;
            ensure(safe_sum(owl.iter().map(|item| number(&item["findingCount"])))? <= finding_count)?;
        }
    }
    let findings = safe_sum(constructs.iter().map(|item| number(&item["findingCount"])))?;
    let statements = safe_sum(constructs.iter().map(|item| number(&item["statementCount"])))?;
    ensure(
        findings == number(&unreasoned["findingCount"])
            && statements == number(&unreasoned["statementCount"]),
    )?;
    let imports = items(&unreasoned["imports"]);
    strictly(imports, |item| {
        joined(&[text(&item["iri"]), text(&item["ontology"])])
    })?;
    for item in imports {
        files_ok(items(&item["files"]))?;
    }
    Some(())
}

/// `assertUndeclaredAnnotationProperties`
fn undeclared_annotation_properties(report: &Value) -> Option<()> {
    let Some(properties) = optional(report, "undeclaredAnnotationProperties") else {
        return Some(());
    };
    let properties = items(properties);
    let ontology_files = stage_files(report, "ontology");
    strictly(properties, member("property"))?;
    for item in properties {
        let files = items(&item["files"]);
        strictly(files, itself)?;
        ensure(files.iter().all(|file| ontology_files.contains(text(file))))?;
        if let Some(first_use) = optional(item, "firstUse") {
            ensure(ontology_files.contains(text(&first_use["file"])))?;
        }
    }
    Some(())
}

/// `undeclaredAnnotationPropertyWarning`
fn undeclared_annotation_property_warning(item: &Value) -> String {
    let at = match optional(item, "firstUse") {
        None => items(&item["files"]).first().map_or("", text).to_owned(),
        Some(first_use) => format!(
            "{}:{}:{}",
            text(&first_use["file"]),
            number(&first_use["line"]),
            number(&first_use["column"])
        ),
    };
    let count = number(&item["statementCount"]);
    let noun = if count == 1 { "statement" } else { "statements" };
    format!(
        "{} is used in {count} {noun} without a declaration, so it is read as an annotation property and not reasoned over (first use at {at}); declare it to make this explicit",
        text(&item["property"])
    )
}

/// `exactCodes`: the stage's failure codes are exactly `expected`, sorted.
fn exact_codes(stage: &Value, expected: &[&str]) -> Option<()> {
    let mut expected = expected.to_vec();
    expected.sort_by(|left, right| cmp_utf16(left, right));
    let actual = items(&stage["failureCodes"]);
    ensure(actual.len() == expected.len() && actual.iter().zip(&expected).all(|(code, want)| code == want))
}

fn status(stage: &Value) -> &str {
    text(&stage["status"])
}

fn executed(stage: &Value) -> bool {
    matches!(status(stage), "passed" | "failed")
}

/// `assertReportSemantics`
fn report_semantics(report: &Value) -> Option<()> {
    let stages = &report["stages"];
    let sources_stage = &stages["sources"];
    let reasoning_stage = &stages["reasoning"];
    let core = &stages["core"];
    let shacl_stage = &stages["shacl"];
    let questions_stage = &stages["competencyQuestions"];
    let citations_stage = &stages["citations"];
    let summaries = [
        sources_stage,
        reasoning_stage,
        core,
        shacl_stage,
        questions_stage,
        citations_stage,
    ];
    for stage in summaries {
        let codes = items(&stage["failureCodes"]);
        ensure(!(status(stage) == "failed" && codes.is_empty()))?;
        ensure(!(status(stage) != "failed" && !codes.is_empty()))?;
        strictly(codes, itself)?;
    }
    ensure(status(sources_stage) == "passed")?;
    let files = items(&report["sources"]["files"]);
    let count = |stage: &str| {
        i64::try_from(files.iter().filter(|item| item["stage"] == stage).count()).unwrap_or(-1)
    };
    ensure(
        number(&sources_stage["ontologyFiles"]) == count("ontology")
            && number(&sources_stage["shapeFiles"]) == count("shapes")
            && number(&sources_stage["competencyQuestionFiles"]) == count("competency-questions"),
    )?;
    for source in files {
        let media_type = optional(source, "mediaType").is_some();
        let parser = optional(source, "parser").is_some();
        let graph_hash = optional(source, "graphHash").is_some();
        let identified = media_type || parser;
        ensure(
            media_type == parser
                && (source["stage"] == "ontology" || !(identified || graph_hash))
                && !(graph_hash && !identified),
        )?;
    }
    // `assertUnreasonedSemantics` and `assertUndeclaredAnnotationProperties` run here in the TypeScript; `accepts`
    // runs them before this, which decides the same.
    let mut source_ids = HashSet::new();
    for source in files {
        ensure(source_ids.insert(text(&source["id"])))?;
    }
    let ontology_ids = stage_ids(report, "ontology");
    let shape_ids = stage_ids(report, "shapes");
    let question_ids = stage_ids(report, "competency-questions");
    ensure(!ontology_ids.is_empty())?;
    let selectors = items(&report["sources"]["selectors"]);
    let selector_ids: HashSet<&str> = selectors.iter().map(|item| text(&item["id"])).collect();
    ensure(selector_ids.len() == selectors.len())?;
    let selector_count =
        |stage: &str| selectors.iter().filter(|item| item["stage"] == stage).count();
    ensure(
        selector_count("ontology") != 0
            && (selector_count("shapes") > 0) == !shape_ids.is_empty()
            && (selector_count("competency-questions") > 0) == !question_ids.is_empty(),
    )?;
    let reasoning = &report["reasoning"];
    let inferred = items(&reasoning["inferred"]);
    let unsatisfiable = items(&reasoning["unsatisfiableClasses"]);
    for derived in inferred.iter().chain(unsatisfiable) {
        let contributing = items(&derived["contributingSourceIds"]);
        ensure(
            !contributing.is_empty()
                && !items(&derived["contributingOwners"]).is_empty()
                && contributing.iter().all(|id| ontology_ids.contains(text(id))),
        )?;
    }
    let inferred_count = number(&reasoning["inferredStatementCount"]);
    let materialized_count = number(&reasoning["materializedStatementCount"]);
    ensure(
        usize::try_from(inferred_count).ok() == Some(inferred.len())
            && materialized_count <= inferred_count,
    )?;
    let outcome = text(&reasoning["outcome"]);
    let consistency = reasoning["consistency"].as_str();
    let negative = &reasoning["negativeOutcome"];
    let diagnostics = items(&reasoning["diagnostics"]);
    let consistent_decision = outcome == "decided" && consistency == Some("consistent");
    let reasoner_error = diagnostics.iter().any(|item| item["severity"] == "error");
    if outcome == "decided" {
        ensure(negative.is_null())?;
    } else {
        ensure(negative.get("outcome").and_then(Value::as_str) == Some(outcome))?;
    }
    ensure(outcome == "decided" || !diagnostics.is_empty())?;
    ensure(optional(reasoning, "completeness").is_none() || consistent_decision)?;
    if consistent_decision && !reasoner_error {
        ensure(status(reasoning_stage) == "passed")?;
        exact_codes(reasoning_stage, &[])?;
    } else {
        ensure(status(reasoning_stage) == "failed" && report["outcome"] == "failed")?;
        ensure(outcome == "decided" || consistency.is_none())?;
        ensure(
            outcome != "decided"
                || consistency == Some("inconsistent")
                || (consistency == Some("consistent") && reasoner_error),
        )?;
        ensure(
            inferred.is_empty()
                && optional(reasoning, "lemmas").is_none()
                && unsatisfiable.is_empty()
                && inferred_count == 0
                && materialized_count == 0,
        )?;
        let expected = if outcome == "decided" {
            if consistency == Some("inconsistent") {
                "global-inconsistency"
            } else {
                "reasoner-error-diagnostic"
            }
        } else {
            negative.get("reason").and_then(Value::as_str)?
        };
        exact_codes(reasoning_stage, &[expected])?;
    }
    if status(reasoning_stage) == "failed" {
        ensure(
            [core, shacl_stage, questions_stage, citations_stage]
                .iter()
                .all(|stage| status(stage) == "not-run"),
        )?;
    } else {
        ensure(
            !matches!(status(core), "not-run" | "skipped")
                && !matches!(status(citations_stage), "not-run" | "skipped"),
        )?;
        let shacl_executed = executed(shacl_stage);
        if number(&sources_stage["shapeFiles"]) == 0 {
            ensure(status(shacl_stage) == "skipped")?;
        } else {
            ensure(shacl_executed)?;
        }
        if number(&sources_stage["competencyQuestionFiles"]) == 0 {
            ensure(status(questions_stage) == "skipped")?;
        } else {
            ensure(executed(questions_stage))?;
        }
    }
    for stage in [shacl_stage, questions_stage, citations_stage] {
        let details = &stage["details"];
        ensure(details.is_null() != executed(stage))?;
        ensure(details.is_null() || flag(&details["conforms"]) == (status(stage) == "passed"))?;
    }
    let borrowed = &core["borrowedTerms"];
    let domain_range = &core["propertyDomainRange"];
    let core_details = !borrowed.is_null() && !domain_range.is_null();
    ensure(core_details == executed(core))?;
    ensure(borrowed.is_null() == domain_range.is_null())?;
    if core_details {
        let declared = items(&borrowed["declared"]);
        let expected_missing: Vec<&Value> = items(&borrowed["used"])
            .iter()
            .filter(|iri| !declared.contains(iri))
            .collect();
        let missing = items(&borrowed["missing"]);
        let borrowed_conforms = flag(&borrowed["conforms"]);
        ensure(
            missing.len() == expected_missing.len()
                && missing.iter().zip(&expected_missing).all(|(left, right)| left == *right)
                && borrowed_conforms == missing.is_empty(),
        )?;
        let findings = items(&domain_range["findings"]);
        let properties = items(&domain_range["properties"]);
        let range_conforms = flag(&domain_range["conforms"]);
        ensure(
            range_conforms == findings.is_empty()
                && findings.iter().all(|item| properties.contains(&item["property"])),
        )?;
        ensure((borrowed_conforms && range_conforms) == (status(core) == "passed"))?;
        let mut codes = Vec::new();
        if !borrowed_conforms {
            codes.push("borrowed-terms");
        }
        if !range_conforms {
            codes.push("property-domain-range");
        }
        exact_codes(core, &codes)?;
    }
    let shacl = &shacl_stage["details"];
    if !shacl.is_null() {
        shacl_semantics(report, shacl_stage, shacl, &shape_ids)?;
    }
    let questions_ok = |questions: &Value| questions_semantics(report, questions, &question_ids);
    if let Some(advisory) = optional(report, "advisoryCompetencyQuestions") {
        ensure(status(reasoning_stage) == "failed")?;
        ensure(items(&advisory["questions"]).iter().all(|item| {
            item["execution"] != "executed"
                || optional(item, "regime").is_some_and(|regime| regime == "asserted")
        }))?;
        questions_ok(advisory)?;
    }
    let questions = &questions_stage["details"];
    if !questions.is_null() {
        questions_ok(questions)?;
        let conforms = flag(&questions["conforms"]);
        exact_codes(
            questions_stage,
            if conforms { &[] } else { &["competency-question-conformance"] },
        )?;
    }
    let citations = &citations_stage["details"];
    if !citations.is_null() {
        citations_semantics(citations)?;
        let conforms = flag(&citations["conforms"]);
        exact_codes(citations_stage, if conforms { &[] } else { &["citation-conformance"] })?;
    }
    warnings_projection(report)?;
    let failed = summaries.iter().any(|stage| status(stage) == "failed");
    let incomplete = [core, citations_stage]
        .iter()
        .any(|stage| matches!(status(stage), "skipped" | "not-run"));
    ensure(report["outcome"] == if failed { "failed" } else { "passed" })?;
    ensure(!(report["outcome"] == "passed" && incomplete))
}

/// The SHACL part of `assertReportSemantics`, for a step with details.
fn shacl_semantics(
    report: &Value,
    stage: &Value,
    shacl: &Value,
    shape_ids: &HashSet<&str>,
) -> Option<()> {
    let findings = items(&shacl["findings"]);
    let shapes = items(&shacl["shapes"]);
    let self_tests = items(&shacl["selfTest"]);
    let unsupported = optional(shacl, "unsupported");
    let severity = |name: &str| {
        i64::try_from(findings.iter().filter(|item| item["severity"] == name).count()).unwrap_or(-1)
    };
    let violations = severity("Violation");
    let counts = &shacl["counts"];
    let conforms = flag(&shacl["conforms"]);
    ensure(
        number(&counts["violation"]) == violations
            && number(&counts["warning"]) == severity("Warning")
            && number(&counts["info"]) == severity("Info")
            && conforms
                == (violations == 0
                    && self_tests.iter().all(|item| flag(&item["fired"]))
                    && unsupported.is_none()),
    )?;
    let sourced = |ids: &Value, owners: &Value| {
        let ids = items(ids);
        !ids.is_empty()
            && !items(owners).is_empty()
            && ids.iter().all(|id| shape_ids.contains(text(id)))
    };
    ensure(
        findings
            .iter()
            .all(|item| sourced(&item["shapeSourceIds"], &item["shapeOwners"]))
            && shapes
                .iter()
                .all(|item| sourced(&item["sourceIds"], &item["owners"])),
    )?;
    ensure(shapes.iter().all(|item| {
        usize::try_from(number(&item["resultCount"])).ok()
            == Some(findings.iter().filter(|finding| finding["shape"] == item["shape"]).count())
    }))?;
    ensure(
        shapes
            .iter()
            .all(|item| (item["targetKind"] == "none") == item["targetTerm"].is_null())
            && self_tests
                .iter()
                .all(|item| flag(&item["fired"]) == item["reason"].is_null()),
    )?;
    ensure(
        shapes.len() == self_tests.len()
            && shapes
                .iter()
                .zip(self_tests)
                .all(|(shape, test)| shape["shape"] == test["shape"])
            && findings.iter().all(|item| {
                item["shape"].is_string() && shapes.iter().any(|shape| shape["shape"] == item["shape"])
            }),
    )?;
    let mut expected: Vec<(&str, &str)> = items(&report["sources"]["files"])
        .iter()
        .filter(|item| item["stage"] == "shapes")
        .map(|item| (text(&item["id"]), text(&item["contentDigest"])))
        .collect();
    // `Array.prototype.sort` is stable, as `sort_by` is.
    expected.sort_by(|left, right| cmp_utf16(left.0, right.0));
    let digests = items(&shacl["sourceDigests"]);
    ensure(
        digests.len() == expected.len()
            && digests.iter().zip(&expected).all(|(item, (id, digest))| {
                text(&item["sourceId"]) == *id && text(&item["contentDigest"]) == *digest
            }),
    )?;
    if let Some(unsupported) = unsupported {
        ensure(findings.is_empty() && shapes.is_empty() && self_tests.is_empty())?;
        // A `Map` keeps the last file of an ID; the IDs are unique by now.
        let shape_file = |id: &str| {
            items(&report["sources"]["files"])
                .iter()
                .rev()
                .find(|item| item["stage"] == "shapes" && item["id"] == id)
                .map(|item| text(&item["file"]))
        };
        ensure(items(unsupported).iter().all(|item| {
            let file = text(&item["file"]);
            shape_file(text(&item["sourceId"])) == Some(file)
                && optional(item, "location").is_none_or(|location| location["file"] == file)
        }))?;
    }
    let codes: &[&str] = if unsupported.is_some() {
        &[SHACL_UNSUPPORTED_CONSTRUCT_CODE]
    } else if conforms {
        &[]
    } else {
        &["shacl-conformance"]
    };
    exact_codes(stage, codes)
}

/// `assertQuestions` of `assertReportSemantics`.
fn questions_semantics(report: &Value, questions: &Value, question_ids: &HashSet<&str>) -> Option<()> {
    let list = items(&questions["questions"]);
    let count = |execution: &str| {
        i64::try_from(list.iter().filter(|item| item["execution"] == execution).count()).unwrap_or(-1)
    };
    ensure(
        number(&questions["executed"]) == count("executed")
            && number(&questions["dormant"]) == count("dormant-dependency")
            && flag(&questions["conforms"]) == list.iter().all(|item| !flag(&item["blocking"])),
    )?;
    let question_file = |id: &str| {
        items(&report["sources"]["files"])
            .iter()
            .rev()
            .find(|item| item["stage"] == "competency-questions" && item["id"] == id)
            .map(|item| text(&item["file"]))
    };
    ensure(
        list.len() == question_ids.len()
            && list
                .iter()
                .all(|item| question_file(text(&item["id"])) == Some(text(&item["file"]))),
    )?;
    ensure(list.iter().all(|item| {
        let role = &item["owner"]["role"];
        let blocking = flag(&item["blocking"]);
        if item["execution"] == "dormant-dependency" {
            return role == "dependency"
                && item["rows"].is_null()
                && item["ok"].is_null()
                && !blocking;
        }
        let Some(ok) = item["ok"].as_bool() else {
            return false;
        };
        if role != "root" {
            return false;
        }
        let diagnostics = !items(&item["metadataDiagnostics"]).is_empty();
        let documented_expected_failure =
            flag(&item["expectedToFail"]) && !ok && !item["closes"].is_null() && !diagnostics;
        let expected_blocking = diagnostics || (!ok && !documented_expected_failure);
        blocking == expected_blocking && !(item["rows"].is_null() && (ok || !blocking))
    }))
}

/// The citation part of `assertReportSemantics`, for a stage with details.
fn citations_semantics(citations: &Value) -> Option<()> {
    let list = items(&citations["citations"]);
    ensure(
        usize::try_from(number(&citations["warnings"])).ok()
            == Some(list.iter().filter(|item| flag(&item["warning"])).count())
            && flag(&citations["conforms"]) == list.iter().all(|item| !flag(&item["blocking"])),
    )?;
    const BLOCKING: [&str; 4] = [
        "ambiguous-metadata",
        "unsafe-source-path",
        "missing-source-path",
        "commit-not-in-repo",
    ];
    const WARNING: [&str; 2] = ["changed-since", "uncommitted-edit"];
    const PRIORITY: [&str; 7] = [
        "commit-not-in-repo",
        "changed-since",
        "uncommitted-edit",
        "not-in-git",
        "no-commit-cited",
        "git-unavailable",
        "unchanged",
    ];
    for citation in list {
        let status = text(&citation["status"]);
        let files = items(&citation["files"]);
        let no_evidence = || {
            files
                .iter()
                .all(|file| file["exists"].is_null() && file["gitState"].is_null())
        };
        ensure(
            !files.is_empty()
                && flag(&citation["blocking"]) == BLOCKING.contains(&status)
                && flag(&citation["warning"]) == WARNING.contains(&status)
                && (status == "ambiguous-metadata") == !items(&citation["metadataDiagnostics"]).is_empty()
                && files
                    .iter()
                    .all(|file| file["gitState"].is_null() || file["exists"] == true),
        )?;
        ensure(!matches!(status, "ambiguous-metadata" | "unsafe-source-path") || no_evidence())?;
        ensure(status != "ok")?;
        let expected_state = PRIORITY.iter().find(|state| {
            files
                .iter()
                .any(|file| file["gitState"].as_str() == Some(**state))
        });
        ensure(status != "missing-source-path" || files.iter().any(|file| file["exists"] == false))?;
        ensure(status != "no-source-root" || no_evidence())?;
        ensure(
            matches!(status, "ambiguous-metadata" | "unsafe-source-path" | "no-source-root")
                || files.iter().all(|file| match file["exists"] {
                    Value::Bool(true) => !file["gitState"].is_null(),
                    Value::Bool(false) => file["gitState"].is_null(),
                    _ => false,
                }),
        )?;
        ensure(
            matches!(
                status,
                "ambiguous-metadata" | "unsafe-source-path" | "missing-source-path" | "no-source-root"
            ) || files
                .iter()
                .all(|file| file["exists"] == true && !file["gitState"].is_null()),
        )?;
        ensure(
            expected_state.is_none_or(|state| {
                matches!(status, "missing-source-path" | "ambiguous-metadata" | "unsafe-source-path")
                    || status == *state
            }),
        )?;
    }
    Some(())
}

/// The top-level warnings: exactly the projection of the report's evidence, deduplicated and sorted.
fn warnings_projection(report: &Value) -> Option<()> {
    let stages = &report["stages"];
    let reasoning = &report["reasoning"];
    let mut rows: Vec<(&str, Cow<'_, str>, String)> = Vec::new();
    for item in items(&reasoning["diagnostics"]) {
        if item["severity"] == "warning" {
            rows.push(("reasoning", itself(&item["code"]), text(&item["message"]).to_owned()));
        }
    }
    for item in items(&reasoning["unsatisfiableClasses"]) {
        rows.push((
            "reasoning",
            Cow::Borrowed("unsatisfiable-class"),
            format!("{} is unsatisfiable", text(&item["classIri"])),
        ));
    }
    for item in optional(report, "undeclaredAnnotationProperties").map_or(&[][..], items) {
        rows.push((
            "reasoning",
            Cow::Borrowed(UNDECLARED_ANNOTATION_PROPERTY_WARNING),
            undeclared_annotation_property_warning(item),
        ));
    }
    let shacl = &stages["shacl"]["details"];
    for item in items(&shacl["findings"]) {
        let severity = text(&item["severity"]);
        if severity == "Violation" {
            continue;
        }
        let code = match severity {
            "Warning" => "shacl-warning",
            "Info" => "shacl-info",
            _ => "shacl-non-violation",
        };
        let focus = item["focus"]
            .as_str()
            .map_or(String::new(), |focus| format!(" (focus: {focus})"));
        rows.push((
            "shacl",
            Cow::Borrowed(code),
            format!("[{severity}] {}{focus}", text(&item["message"])),
        ));
    }
    let citations = items(&stages["citations"]["details"]["citations"]);
    for item in citations {
        if flag(&item["warning"]) {
            let status = text(&item["status"]);
            rows.push((
                "citations",
                Cow::Borrowed(status),
                format!("{} has citation status {status}", text(&item["observation"])),
            ));
        }
    }
    for item in citations {
        let status = text(&item["status"]);
        if matches!(status, "no-source-root" | "git-unavailable" | "not-in-git" | "no-commit-cited") {
            rows.push((
                "citations",
                Cow::Borrowed(status),
                format!("{} could not be fully checked: {status}", text(&item["observation"])),
            ));
        }
    }
    let mut keyed: Vec<(String, usize)> = rows
        .iter()
        .enumerate()
        .map(|(index, (stage, code, message))| (format!("{stage}\0{code}\0{message}"), index))
        .collect();
    keyed.sort_by(|left, right| cmp_utf16(&left.0, &right.0));
    keyed.dedup_by(|right, left| right.0 == left.0);
    let warnings = items(&report["warnings"]);
    ensure(
        warnings.len() == keyed.len()
            && warnings.iter().zip(&keyed).all(|(warning, (_, index))| {
                let (stage, code, message) = &rows[*index];
                warning["stage"] == *stage
                    && text(&warning["code"]) == code.as_ref()
                    && text(&warning["message"]) == message.as_str()
            }),
    )
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::{PORTED_FROM, accepts, decode};
    use crate::generated::check_report::{BASES, REPORT_SOURCE_SHA256, VERDICT_CASES};

    #[test]
    fn the_port_follows_the_current_decoder() {
        assert_eq!(
            REPORT_SOURCE_SHA256, PORTED_FROM,
            "packages/contracts/src/check/report.ts changed: review src/commands/check/report.rs against it, then \
             update PORTED_FROM"
        );
    }

    /// Applies an edit at a JSON pointer: sets the value, or removes the member.
    fn apply(report: &mut Value, pointer: &str, value: Option<Value>) {
        let (parent, last) = pointer.rsplit_once('/').unwrap();
        let last = last.replace("~1", "/").replace("~0", "~");
        let target = report.pointer_mut(parent).unwrap();
        match (target, value) {
            (Value::Object(members), Some(value)) => {
                members.insert(last, value);
            }
            (Value::Object(members), None) => {
                members.remove(&last);
            }
            (Value::Array(items), Some(value)) => items[last.parse::<usize>().unwrap()] = value,
            (target, value) => panic!("cannot apply {pointer} = {value:?} to {target}"),
        }
    }

    #[test]
    fn decides_as_the_typescript_decoder() {
        let mut disagreements = Vec::new();
        for case in VERDICT_CASES {
            let mut report: Value = serde_json::from_str(BASES[case.base]).unwrap();
            // An edit whose value JSON cannot carry (a lone surrogate) is rejected when it is read.
            let mut readable = true;
            for edit in case.edits {
                match edit.value.map(serde_json::from_str::<Value>) {
                    Some(Err(_)) => readable = false,
                    Some(Ok(value)) => apply(&mut report, edit.pointer, Some(value)),
                    None => apply(&mut report, edit.pointer, None),
                }
            }
            let accepted = readable && accepts(&report);
            if accepted != (case.verdict == "accepted") {
                disagreements.push(format!("{}: the decoder says {:?}", case.name, case.verdict));
            }
        }
        assert!(disagreements.is_empty(), "{}", disagreements.join("\n"));
    }

    #[test]
    fn requires_the_bytes_the_cli_writes() {
        for base in BASES {
            let mut bytes = base.as_bytes().to_vec();
            bytes.push(b'\n');
            // The bases are as JSON.stringify writes them, not canonical: canonicalize first.
            let report: Value = serde_json::from_slice(&bytes).unwrap();
            let mut canonical = erden_gate::canonical::canonical(&report);
            canonical.push('\n');
            assert!(decode(canonical.as_bytes()).is_some());
            assert!(decode(canonical.trim_end().as_bytes()).is_none(), "no final newline");
            assert!(decode(format!("{canonical}\n").as_bytes()).is_none(), "two final newlines");
            assert!(decode(format!(" {canonical}").as_bytes()).is_none(), "a leading space");
            let pretty = serde_json::to_string_pretty(&report).unwrap() + "\n";
            assert!(decode(pretty.as_bytes()).is_none(), "indented");
        }
        let pass: Value = serde_json::from_str(BASES[0]).unwrap();
        let mut canonical = erden_gate::canonical::canonical(&pass);
        canonical.push('\n');
        let fraction = canonical.replacen("\"inputAxiomCount\":26", "\"inputAxiomCount\":26.0", 1);
        assert_ne!(fraction, canonical);
        assert!(decode(fraction.as_bytes()).is_none(), "a count written 26.0");
        let escaped = canonical.replacen("\"schema\":\"erden", "\"schema\":\"\\u0065rden", 1);
        assert_ne!(escaped, canonical);
        assert!(decode(escaped.as_bytes()).is_none(), "an escape JSON.stringify does not write");
    }
}
