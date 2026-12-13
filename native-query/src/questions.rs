//! `erden query --questions`: the root project's competency questions, each judged against its expectation, as
//! `runLocalQuestionsCommand` (apps/cli/src/local-query.ts) prints them, with packages/ontology/src/questions.ts's
//! metadata, rendering and judging, and the question discovery of `QueryProjectService.prepare`.
//!
//! The slice is the dataset's ([`crate::dataset::entailment::prepare`]): what it refuses, and a question selection
//! naming no question (a usage error), is refused here, so the caller runs the Node.js CLI.

use std::collections::HashMap;
use std::fs;
use std::path::Path;

use serde_json::Value;

use crate::dataset::Refusal;
use crate::dataset::entailment::{PreparedQuery, QueryOptions, Reason, Regime, prepare};
use crate::dataset::term::compare_utf16;
use crate::engine::{Format, Outcome, Query};
use crate::guarded::read_regular_file;
use crate::js_json::{JsParseError, Json, js_number, terminal_safe_json, terminal_text};
use crate::js_string;
use crate::scan::{Form, scan_sparql_query};
use crate::worker::{WorkerCommand, run_batch};

const DECLARED_GRAPH: &str = crate::dataset::DECLARED_GRAPH;
const INFERRED_GRAPH: &str = crate::dataset::INFERRED_GRAPH;
const MAXIMUM_EXPECTED_RESULTS_BYTES: u64 = 64 * 1_048_576;
const SIMPLE_ENTAILMENT: &str = "http://www.w3.org/ns/entailment/Simple";
const OWL_DIRECT_ENTAILMENT: &str = "http://www.w3.org/ns/entailment/OWL-Direct";
const ERDEN_PROFILE_NAMESPACE: &str = "https://erden.sh/ns/profile/";
const XSD_STRING: &str = "http://www.w3.org/2001/XMLSchema#string";
const RDF_LANG_STRING: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#langString";

/// `LOCAL_QUERY_EXIT`.
pub mod exit {
    pub const ANSWERED: i32 = 0;
    pub const REFUSED: i32 = 1;
    pub const OPERATIONAL: i32 = 3;
    pub const PARTIAL: i32 = 4;
}

/// A question's `# @tag` values.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Metadata {
    pub ask: Option<String>,
    pub expect: Option<String>,
    pub from: Option<String>,
    pub status: Option<String>,
    pub closes: Option<String>,
    pub regime: Option<String>,
}

/// `metadataValue`: the first line starting `# @tag`, trimmed, with continuation lines (`#` and ten or more blanks).
fn metadata_value(text: &str, tag: &str) -> Option<String> {
    let lines = js_string::split_lines(text);
    let marker = format!("# @{tag}");
    let index = lines.iter().position(|line| line.starts_with(&marker))?;
    let mut value = js_string::trim(&lines[index][marker.len()..]).to_owned();
    for line in &lines[index + 1..] {
        let rest = match line.strip_prefix('#') {
            Some(rest) => rest,
            None => break,
        };
        // `/^#\s{10,}/u.test(line)`, then `line.replace(/^#\s+/u, '')`.
        let blanks = rest
            .chars()
            .take_while(|&character| js_string::is_whitespace(character))
            .count();
        if blanks < 10 {
            break;
        }
        value.push(' ');
        value.push_str(js_string::trim_start(rest));
    }
    Some(value)
}

#[derive(Clone, Debug, PartialEq)]
pub enum Expectation {
    Rows { operator: &'static str, count: f64 },
    Results { file: String },
    Contains { file: String },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ResultsFormat {
    Json,
    Csv,
    Tsv,
}

/// `posix.extname(file).toLowerCase()` mapped to a W3C results format.
fn expected_results_format(file: &str) -> Option<ResultsFormat> {
    match js_string::to_lower_case(js_string::posix_extname(file)).as_str() {
        ".srj" | ".json" => Some(ResultsFormat::Json),
        ".csv" => Some(ResultsFormat::Csv),
        ".tsv" => Some(ResultsFormat::Tsv),
        _ => None,
    }
}

fn is_contained_path(file: &str) -> bool {
    let bytes = file.as_bytes();
    !file.starts_with('/')
        && !file.contains('\\')
        && !(bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':')
        && file
            .split('/')
            .all(|segment| !segment.is_empty() && segment != "." && segment != "..")
}

/// `parseCompetencyQuestionExpectation`.
pub fn parse_expectation(value: Option<&str>) -> Option<Expectation> {
    let text = js_string::trim(value.unwrap_or(""));
    if let Some(rest) = text.strip_prefix("rows") {
        let rest = rest.trim_start_matches(js_string::is_whitespace);
        let operator = ["==", ">=", "<=", ">", "<"]
            .into_iter()
            .find(|operator| rest.starts_with(operator));
        if let Some(operator) = operator {
            let digits = rest[operator.len()..].trim_start_matches(js_string::is_whitespace);
            if !digits.is_empty() && digits.bytes().all(|byte| byte.is_ascii_digit()) {
                return Some(Expectation::Rows {
                    operator,
                    count: digits.parse::<f64>().unwrap_or(f64::INFINITY),
                });
            }
        }
    }
    for (kind, rest) in [
        ("results", text.strip_prefix("results")),
        ("contains", text.strip_prefix("contains")),
    ] {
        let Some(rest) = rest else { continue };
        let file = rest.trim_start_matches(js_string::is_whitespace);
        if file.len() == rest.len() || file.is_empty() || file.chars().any(js_string::is_whitespace)
        {
            continue;
        }
        if is_contained_path(file) && expected_results_format(file).is_some() {
            return Some(if kind == "results" {
                Expectation::Results {
                    file: file.to_owned(),
                }
            } else {
                Expectation::Contains {
                    file: file.to_owned(),
                }
            });
        }
    }
    None
}

/// `questionRegime`: entailed unless `# @regime asserted`.
pub fn question_regime(metadata: &Metadata) -> Regime {
    if metadata.regime.as_deref().map(js_string::trim) == Some("asserted") {
        Regime::Asserted
    } else {
        Regime::Entailed
    }
}

/// `parseCompetencyQuestionMetadata`: the values and the `(code, message)` diagnostics.
pub fn parse_metadata(text: &str) -> (Metadata, Vec<(String, String)>) {
    let metadata = Metadata {
        ask: metadata_value(text, "ask"),
        expect: metadata_value(text, "expect"),
        from: metadata_value(text, "from"),
        status: metadata_value(text, "status"),
        closes: metadata_value(text, "closes"),
        regime: metadata_value(text, "regime"),
    };
    let mut diagnostics = Vec::new();
    let mut add = |code: &str, message: String| diagnostics.push((code.to_owned(), message));
    if metadata.ask.is_none() {
        add("missing-ask", "Missing # @ask metadata.".into());
    }
    match &metadata.expect {
        None => add("missing-expect", "Missing # @expect metadata.".into()),
        Some(expect) if parse_expectation(Some(expect)).is_none() => {
            add(
                "invalid-expectation",
                format!("Unparseable @expect: {expect}"),
            );
        }
        Some(_) => {}
    }
    if metadata.from.is_none() {
        add("missing-from", "Missing # @from metadata.".into());
    }
    if expected_to_fail(&metadata) && metadata.closes.is_none() {
        add(
            "missing-closes",
            "An expected-to-fail question must name # @closes.".into(),
        );
    }
    if let Some(regime) = &metadata.regime
        && regime != "asserted"
        && regime != "entailed"
    {
        add(
            "invalid-regime",
            format!("Unknown @regime: {regime} (asserted or entailed)"),
        );
    }
    (metadata, diagnostics)
}

/// `/EXPECTED TO FAIL/iu.test(status)`.
fn expected_to_fail(metadata: &Metadata) -> bool {
    metadata
        .status
        .as_deref()
        .is_some_and(js_string::contains_expected_to_fail)
}

/// The own properties of `Object.prototype` in Node.js 26 (`Object.getOwnPropertyNames(Object.prototype)`, sorted;
/// tests/goldens/js-strings.json records them).
pub const OBJECT_PROTOTYPE_PROPERTIES: [&str; 12] = [
    "__defineGetter__",
    "__defineSetter__",
    "__lookupGetter__",
    "__lookupSetter__",
    "__proto__",
    "constructor",
    "hasOwnProperty",
    "isPrototypeOf",
    "propertyIsEnumerable",
    "toLocaleString",
    "toString",
    "valueOf",
];

/// `portableLocator` (packages/ontology/src/order.ts): every backslash as a slash.
fn portable_locator(value: &str) -> String {
    value.replace('\\', "/")
}

/// `renderQuestion` with no placeholders (a root project's questions have none): every `{{ key }}` is missing and
/// becomes `{{key}}`.
pub fn render_question(text: &str) -> (String, Vec<String>) {
    let is_key =
        |character: char| character.is_ascii_alphanumeric() || matches!(character, '_' | '.' | '-');
    let mut out = String::with_capacity(text.len());
    let mut missing: Vec<String> = Vec::new();
    let mut rest = text;
    while let Some(start) = rest.find("{{") {
        let after = &rest[start + 2..];
        let inner = after.trim_start_matches(js_string::is_whitespace);
        let key_length = inner
            .find(|character: char| !is_key(character))
            .unwrap_or(inner.len());
        let tail = inner[key_length..].trim_start_matches(js_string::is_whitespace);
        if key_length > 0 && tail.starts_with("}}") {
            let key = &inner[..key_length];
            out.push_str(&rest[..start]);
            out.push_str("{{");
            out.push_str(key);
            out.push_str("}}");
            if !missing.iter().any(|seen| seen == key) {
                missing.push(key.to_owned());
            }
            rest = &tail[2..];
        } else {
            // The regex tries again one character on.
            let next = start + rest[start..].chars().next().map_or(1, char::len_utf8);
            out.push_str(&rest[..next]);
            rest = &rest[next..];
        }
    }
    out.push_str(rest);
    missing.sort_by(|left, right| compare_utf16(left, right));
    (out, missing)
}

/// `questionAnswerFormats`.
fn answer_formats(text: &str, expect: Option<&str>) -> Vec<Format> {
    let form = scan_sparql_query(text).form;
    let primary = if matches!(form, Some(Form::Construct | Form::Describe)) {
        Format::NTriples
    } else {
        Format::Json
    };
    let extra = match parse_expectation(expect) {
        Some(Expectation::Results { file } | Expectation::Contains { file }) => {
            expected_results_format(&file)
        }
        _ => None,
    };
    match extra {
        Some(ResultsFormat::Csv) => vec![primary, Format::Csv],
        Some(ResultsFormat::Tsv) => vec![primary, Format::Tsv],
        _ => vec![primary],
    }
}

/// `expectedResultsLocator`.
fn expected_results_locator(locator: &str, expect: Option<&str>) -> Option<String> {
    let file = match parse_expectation(expect)? {
        Expectation::Rows { .. } => return None,
        Expectation::Results { file } | Expectation::Contains { file } => file,
    };
    let separator = if locator.contains('\\') && !locator.contains('/') {
        '\\'
    } else {
        '/'
    };
    let directory = &locator[..locator.rfind(separator).unwrap_or(0)];
    Some(if directory.is_empty() {
        file
    } else {
        format!(
            "{directory}{separator}{}",
            file.split('/')
                .collect::<Vec<_>>()
                .join(&separator.to_string())
        )
    })
}

#[derive(Default)]
struct Answer {
    json: Option<String>,
    ntriples: Option<String>,
    csv: Option<String>,
    tsv: Option<String>,
}

struct Verdict {
    rows: Option<u64>,
    ok: bool,
    reason: String,
}

/// Where `jsonRows` would not give rows as the Node.js CLI does.
enum RowsError {
    /// JavaScript throws (a `TypeError` on a malformed result): the judge reports the file as not valid results.
    Invalid,
    /// A shape whose JavaScript coercions this port does not follow: the Node.js CLI judges it.
    Unsupported(&'static str),
}

/// `String(value)` for a URI term's value (`undefined` where it has none).
fn js_string(value: Option<&Json>) -> Result<String, RowsError> {
    Ok(match value {
        None => "undefined".into(),
        Some(Json::Null) => "null".into(),
        Some(Json::Bool(value)) => value.to_string(),
        Some(Json::Integer(value)) => value.to_string(),
        Some(Json::Number(value)) => js_number(*value),
        Some(Json::String(text)) => text.clone(),
        Some(Json::Array(_) | Json::Object(_)) => {
            return Err(RowsError::Unsupported(
                "a URI term whose value is not a scalar",
            ));
        }
    })
}

/// A term's string member (`xml:lang`, `datatype`) as `term[name] ?? fallback` gives it.
fn member_or<'a>(term: &'a Json, name: &str, fallback: &'a str) -> Result<&'a str, RowsError> {
    match term.get(name) {
        None | Some(Json::Null) => Ok(fallback),
        Some(Json::String(text)) => Ok(text),
        Some(_) => Err(RowsError::Unsupported(
            "a literal whose language or datatype is not a string",
        )),
    }
}

/// `termKey`: `None` where JavaScript's is `undefined` (`JSON.stringify` of a missing value). Values are written by
/// the crate's one `JSON.stringify` ([`Json::compact`]), so a nested term keeps its keys' order.
fn term_key(term: Option<&Json>) -> Result<Option<String>, RowsError> {
    let term = match term {
        None => return Ok(Some(String::new())),
        // `null.type` throws.
        Some(Json::Null) => return Err(RowsError::Invalid),
        Some(term) => term,
    };
    // A string, number, boolean or array has no own `type` or `value`: `JSON.stringify(undefined)`.
    let type_name = match term.get("type") {
        Some(Json::String(text)) => text.as_str(),
        _ => "",
    };
    let value = term.get("value");
    Ok(Some(match type_name {
        "bnode" => "_:".into(),
        "uri" => format!("<{}>", js_string(value)?),
        "literal" => {
            let language = member_or(term, "xml:lang", "")?;
            let datatype = if language.is_empty() {
                member_or(term, "datatype", XSD_STRING)?
            } else {
                RDF_LANG_STRING
            };
            let value = value.map_or_else(|| "undefined".to_owned(), Json::compact);
            format!("{value}@{language}^^{datatype}")
        }
        _ => return Ok(value.map(Json::compact)),
    }))
}

/// `jsonRows`: `None` for a boolean answer; the sorted variables (written as `JSON.stringify` writes them) and a row
/// key per binding.
fn json_rows(results: &Json) -> Result<Option<(String, Vec<String>)>, RowsError> {
    if results.get("boolean").is_some() {
        return Ok(None);
    }
    // `[...results.head.vars]`: a string spreads into its code points.
    let mut vars: Vec<String> = match results.get("head").and_then(|head| head.get("vars")) {
        Some(Json::Array(items)) => items
            .iter()
            .map(|name| match name {
                Json::String(text) => Ok(text.clone()),
                _ => Err(RowsError::Unsupported(
                    "a variable name that is not a string",
                )),
            })
            .collect::<Result<_, _>>()?,
        Some(Json::String(_)) => return Err(RowsError::Unsupported("variables given as a string")),
        _ => return Err(RowsError::Invalid),
    };
    vars.sort_by(|left, right| compare_utf16(left, right));
    let Some(Json::Array(bindings)) = results
        .get("results")
        .and_then(|inner| inner.get("bindings"))
    else {
        return Err(RowsError::Invalid);
    };
    let rows = bindings
        .iter()
        .map(|binding| {
            if !vars.is_empty() {
                match binding {
                    Json::Object(_) => {}
                    // `Object.hasOwn(null, name)` throws.
                    Json::Null => return Err(RowsError::Invalid),
                    _ => return Err(RowsError::Unsupported("a binding that is not an object")),
                }
            }
            let keys = vars
                .iter()
                .map(|name| {
                    term_key(binding.get(name)).map(|key| key.map_or(Json::Null, Json::String))
                })
                .collect::<Result<Vec<_>, _>>()?;
            Ok(Json::Array(keys).compact())
        })
        .collect::<Result<Vec<_>, _>>()?;
    let header = Json::Array(vars.into_iter().map(Json::String).collect()).compact();
    Ok(Some((header, rows)))
}

/// JavaScript truthiness.
fn truthy(value: &Json) -> bool {
    match value {
        Json::Null => false,
        Json::Bool(value) => *value,
        Json::Integer(value) => *value != 0,
        Json::Number(value) => *value != 0.0 && !value.is_nan(),
        Json::String(text) => !text.is_empty(),
        Json::Array(_) | Json::Object(_) => true,
    }
}

/// `left === right` for values of two `JSON.parse` calls: an array or object is never the other's.
fn strictly_equal(left: &Json, right: &Json) -> bool {
    let number = |value: &Json| match value {
        Json::Integer(value) => Some(*value as f64),
        Json::Number(value) => Some(*value),
        _ => None,
    };
    match (left, right) {
        (Json::Null, Json::Null) => true,
        (Json::Bool(left), Json::Bool(right)) => left == right,
        (Json::String(left), Json::String(right)) => left == right,
        _ => matches!((number(left), number(right)), (Some(left), Some(right)) if left == right),
    }
}

fn delimited_rows(text: &str, csv: bool) -> Vec<String> {
    let mut records: Vec<Vec<String>> = Vec::new();
    if !csv {
        for line in js_string::split_lines(text) {
            if !line.is_empty() {
                records.push(line.split('\t').map(str::to_owned).collect());
            }
        }
    } else {
        let characters: Vec<char> = text.chars().collect();
        let mut record: Vec<String> = Vec::new();
        let mut field = String::new();
        let mut quoted = false;
        let mut any = false;
        let mut index = 0;
        while index < characters.len() {
            let character = characters[index];
            any = true;
            if quoted {
                if character == '"' && characters.get(index + 1) == Some(&'"') {
                    field.push('"');
                    index += 1;
                } else if character == '"' {
                    quoted = false;
                } else {
                    field.push(character);
                }
            } else if character == '"' {
                quoted = true;
            } else if character == ',' {
                record.push(std::mem::take(&mut field));
            } else if character == '\n' || character == '\r' {
                if character == '\r' && characters.get(index + 1) == Some(&'\n') {
                    index += 1;
                }
                record.push(std::mem::take(&mut field));
                records.push(std::mem::take(&mut record));
                any = false;
            } else {
                field.push(character);
            }
            index += 1;
        }
        if any {
            record.push(field);
            records.push(record);
        }
    }
    let mut records = records.into_iter();
    let header = records.next().unwrap_or_default();
    let mut order: Vec<(String, usize)> = header
        .into_iter()
        .enumerate()
        .map(|(index, name)| (name, index))
        .collect();
    order.sort_by(|(left, _), (right, _)| compare_utf16(left, right));
    let blank = |cell: &str| -> String {
        let is_blank =
            cell.starts_with("_:") && (csv || !cell.chars().any(js_string::is_whitespace));
        if is_blank {
            "_:".into()
        } else {
            cell.to_owned()
        }
    };
    let mut rows = vec![
        serde_json::to_string(&order.iter().map(|(name, _)| name).collect::<Vec<_>>())
            .unwrap_or_default(),
    ];
    for record in records {
        let cells: Vec<String> = order
            .iter()
            .map(|(_, index)| blank(record.get(*index).map_or("", String::as_str)))
            .collect();
        rows.push(serde_json::to_string(&cells).unwrap_or_default());
    }
    rows
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Set,
    Sequence,
    Contains,
}

fn compare_rows(actual: &[String], expected: &[String], mode: Mode) -> (bool, usize, usize) {
    if mode == Mode::Sequence && actual == expected {
        return (true, 0, 0);
    }
    let mut remaining: HashMap<&str, usize> = HashMap::new();
    for row in actual {
        *remaining.entry(row.as_str()).or_default() += 1;
    }
    let mut missing = 0;
    for row in expected {
        match remaining.get_mut(row.as_str()) {
            Some(count) if *count > 0 => *count -= 1,
            _ => missing += 1,
        }
    }
    let unexpected: usize = remaining.values().sum();
    match mode {
        Mode::Contains => (missing == 0, missing, 0),
        Mode::Set => (missing == 0 && unexpected == 0, missing, unexpected),
        Mode::Sequence => (false, missing, unexpected),
    }
}

/// `judgeQuestionAnswer`.
///
/// Results are read with [`Json::parse_js`] and keys written with [`Json::compact`], so objects keep JavaScript
/// property order; a refusal hands the judgment to the Node.js CLI where this port does not follow JavaScript.
fn judge(
    expect: Option<&str>,
    answer: &Answer,
    expected: Option<&[u8]>,
    ordered: bool,
) -> Result<Verdict, Refusal> {
    let results: Option<Json> = match answer.json.as_deref().map(Json::parse_js) {
        None => None,
        Some(Ok(results)) => Some(results),
        Some(Err(_)) => return Err(Refusal("an answer this reader does not hold".into())),
    };
    let rows = match &results {
        None => answer
            .ntriples
            .as_deref()
            .unwrap_or("")
            .split('\n')
            .filter(|line| !line.is_empty())
            .count() as u64,
        Some(results) => match results.get("boolean") {
            Some(value) => u64::from(truthy(value)),
            None => match results
                .get("results")
                .and_then(|inner| inner.get("bindings"))
            {
                Some(Json::Array(bindings)) => bindings.len() as u64,
                _ => 0,
            },
        },
    };
    let verdict = |ok: bool, reason: String| {
        Ok(Verdict {
            rows: Some(rows),
            ok,
            reason,
        })
    };
    let Some(expectation) = parse_expectation(expect) else {
        return verdict(
            false,
            format!("unparseable @expect: {}", expect.unwrap_or("<missing>")),
        );
    };
    let (file, contains) = match expectation {
        Expectation::Rows { operator, count } => {
            let value = rows as f64;
            let ok = match operator {
                "==" => value == count,
                ">=" => value >= count,
                "<=" => value <= count,
                ">" => value > count,
                _ => value < count,
            };
            return verdict(
                ok,
                format!("{rows} rows, expected {operator} {}", js_number(count)),
            );
        }
        Expectation::Results { file } => (file, false),
        Expectation::Contains { file } => (file, true),
    };
    let Some(expected) = expected else {
        return verdict(
            false,
            format!("expected results file {file} could not be read"),
        );
    };
    let Ok(expected_text) = std::str::from_utf8(expected) else {
        return verdict(false, format!("expected results file {file} is not UTF-8"));
    };
    // TextDecoder drops one leading BOM.
    let expected_text = expected_text
        .strip_prefix('\u{feff}')
        .unwrap_or(expected_text);
    let format = expected_results_format(&file);
    let mode = if contains {
        Mode::Contains
    } else if ordered {
        Mode::Sequence
    } else {
        Mode::Set
    };
    let invalid = || {
        verdict(
            false,
            format!("expected results file {file} is not valid W3C results"),
        )
    };
    let (actual_rows, expected_rows) = if format == Some(ResultsFormat::Json) {
        let parsed = match Json::parse_js(expected_text) {
            Ok(parsed) => parsed,
            Err(JsParseError::Invalid) => return invalid(),
            Err(JsParseError::Unsupported) => {
                return Err(Refusal(format!(
                    "expected results file {file} holds JSON this reader does not"
                )));
            }
        };
        let Some(results) = &results else {
            return verdict(
                false,
                "a CONSTRUCT or DESCRIBE answer has no SPARQL results to compare".into(),
            );
        };
        // `'boolean' in parsed` throws for a primitive; an array has no `boolean`.
        if !matches!(parsed, Json::Object(_) | Json::Array(_)) {
            return invalid();
        }
        let parsed_boolean = parsed.get("boolean");
        let results_boolean = results.get("boolean");
        if parsed_boolean.is_some() || results_boolean.is_some() {
            let ok = matches!((parsed_boolean, results_boolean), (Some(left), Some(right)) if strictly_equal(left, right));
            return verdict(
                ok,
                if ok {
                    "results match".into()
                } else {
                    "results differ: the boolean answer differs".into()
                },
            );
        }
        // `jsonRows(results)` runs first: where it throws, the expected file is not read.
        let actual = match json_rows(results) {
            Ok(Some(actual)) => actual,
            Ok(None) | Err(RowsError::Invalid) => return invalid(),
            Err(RowsError::Unsupported(what)) => return Err(Refusal(what.into())),
        };
        let wanted = match json_rows(&parsed) {
            Ok(Some(wanted)) => wanted,
            Ok(None) | Err(RowsError::Invalid) => return invalid(),
            Err(RowsError::Unsupported(what)) => return Err(Refusal(what.into())),
        };
        let mut actual_rows = vec![actual.0];
        actual_rows.extend(actual.1);
        let mut expected_rows = vec![wanted.0];
        expected_rows.extend(wanted.1);
        (actual_rows, expected_rows)
    } else {
        let csv = format == Some(ResultsFormat::Csv);
        let Some(actual_text) = (if csv {
            answer.csv.as_deref()
        } else {
            answer.tsv.as_deref()
        }) else {
            let name = match format {
                Some(ResultsFormat::Csv) => "csv",
                Some(_) => "tsv",
                None => "null",
            };
            return verdict(false, format!("no {name} answer to compare"));
        };
        (
            delimited_rows(actual_text, csv),
            delimited_rows(expected_text, csv),
        )
    };
    if actual_rows[0] != expected_rows[0] {
        return verdict(false, "results differ: the variables differ".into());
    }
    let (ok, missing, unexpected) = compare_rows(&actual_rows[1..], &expected_rows[1..], mode);
    let noun = if contains { "contains" } else { "results" };
    if ok {
        return verdict(true, format!("{noun} match: {rows} rows, {file}"));
    }
    let detail = if missing == 0 && unexpected == 0 {
        "the order differs".to_owned()
    } else {
        format!("{missing} expected rows missing, {unexpected} unexpected")
    };
    verdict(false, format!("{noun} differ from {file}: {detail}"))
}

/// One loaded competency question of the root project.
#[derive(Clone, Debug)]
pub struct Question {
    pub id: String,
    pub locator: String,
    pub text: String,
    pub metadata: Metadata,
    pub diagnostics: Vec<(String, String)>,
}

fn utf8(bytes: Vec<u8>, path: &str) -> Result<String, Refusal> {
    let text = String::from_utf8(bytes).map_err(|_| Refusal(format!("{path} is not UTF-8")))?;
    Ok(text
        .strip_prefix('\u{feff}')
        .map(str::to_owned)
        .unwrap_or(text))
}

/// `discoverCompetencyQuestions` over the manifest's `sources.competencyQuestions`.
fn discover_questions(root: &Path) -> Result<Vec<Question>, Refusal> {
    // serde_json, not Json: only the source list is read, by name, and nothing of the manifest is written back, so
    // its key order cannot show; JSON it does not read (a lone surrogate) is a refusal for the Node.js CLI.
    let manifest: Value = serde_json::from_str(
        &String::from_utf8(
            read_regular_file(&root.join("erden.config.json"), None)
                .map_err(|error| Refusal(error.to_string()))?,
        )
        .map_err(|_| Refusal("the manifest is not UTF-8".into()))?,
    )
    .map_err(|error| Refusal(error.to_string()))?;
    let entries = match manifest.pointer("/sources/competencyQuestions") {
        None => return Ok(Vec::new()),
        Some(Value::Array(entries)) => entries.clone(),
        Some(_) => return Err(Refusal("competencyQuestions is not a list".into())),
    };
    let mut questions = Vec::new();
    for (index, entry) in entries.iter().enumerate() {
        let entry = entry
            .as_str()
            .ok_or_else(|| Refusal("a competency question source is not a string".into()))?;
        if entry.starts_with('/')
            || entry.contains('\\')
            || entry.split('/').any(|segment| segment == "..")
        {
            return Err(Refusal(
                "a competency question source is outside the native slice".into(),
            ));
        }
        let id = format!("root:competency-questions:{index:04}");
        let locator = posix_resolve(root.to_str().unwrap_or_default(), entry);
        let base = locator.rsplit('/').next().unwrap_or("");
        let is_file = base
            .rfind('.')
            .is_some_and(|dot| dot > 0 && base[dot..].eq_ignore_ascii_case(".rq"));
        let files: Vec<(String, String)> = if is_file {
            vec![(id, locator)]
        } else {
            let mut members: Vec<String> = Vec::new();
            for item in
                fs::read_dir(&locator).map_err(|error| Refusal(format!("{entry}: {error}")))?
            {
                let item = item.map_err(|error| Refusal(error.to_string()))?;
                if item.file_type().is_ok_and(|kind| kind.is_file())
                    && let Some(name) = item.file_name().to_str()
                    && js_string::to_lower_case(name).ends_with(".rq")
                {
                    members.push(format!("{locator}/{name}"));
                }
            }
            if members.is_empty() {
                return Err(Refusal(format!("{entry}: no .rq files")));
            }
            // As discovery.ts: sorted by `portableLocator`, and the id is `portableLocator(basename(locator))`.
            members.sort_by(|left, right| {
                compare_utf16(&portable_locator(left), &portable_locator(right))
            });
            members
                .into_iter()
                .map(|member| {
                    (
                        format!(
                            "{id}:{}",
                            portable_locator(member.rsplit('/').next().unwrap_or(""))
                        ),
                        member,
                    )
                })
                .collect()
        };
        for (id, locator) in files {
            let bytes = read_regular_file(Path::new(&locator), None)
                .map_err(|error| Refusal(format!("{locator}: {error}")))?;
            let text = utf8(bytes, &locator)?;
            let (metadata, diagnostics) = parse_metadata(&text);
            questions.push(Question {
                id,
                locator,
                text,
                metadata,
                diagnostics,
            });
        }
    }
    Ok(questions)
}

/// `path.posix.resolve(base, item)` for an absolute base.
fn posix_resolve(base: &str, item: &str) -> String {
    let joined = if item.starts_with('/') {
        item.to_owned()
    } else {
        format!("{base}/{item}")
    };
    let mut segments: Vec<&str> = Vec::new();
    for segment in joined.split('/') {
        match segment {
            "" | "." => {}
            ".." => {
                segments.pop();
            }
            segment => segments.push(segment),
        }
    }
    format!("/{}", segments.join("/"))
}

/// `relativeFile` of apps/cli/src/local-query.ts: the locator relative to the root with backslashes as slashes, or
/// the locator itself where it is the root or outside it. Locators here are resolved paths, so `relative` is the part
/// after the root.
fn relative_file(root: &str, locator: &str) -> String {
    match locator
        .strip_prefix(root)
        .and_then(|rest| rest.strip_prefix('/'))
    {
        Some(rest) if !rest.is_empty() => portable_locator(rest),
        _ => locator.to_owned(),
    }
}

fn reason_json(reason: &Reason) -> Json {
    match reason {
        Reason::EntailmentUnavailable { cause } => Json::object([
            ("code", Json::string("entailment-unavailable")),
            ("cause", Json::string(cause.clone())),
        ]),
        Reason::StatementsOutsideProfile { count } => Json::object([
            ("code", Json::string("statements-outside-profile")),
            (
                "count",
                Json::Integer(i64::try_from(*count).unwrap_or(i64::MAX)),
            ),
        ]),
    }
}

pub fn reason_text(reason: &Reason) -> String {
    match reason {
        Reason::EntailmentUnavailable { cause } => {
            format!(
                "entailment-unavailable: asserted answers only [{}]",
                terminal_text(cause)
            )
        }
        Reason::StatementsOutsideProfile { count } => {
            format!(
                "statements-outside-profile: {count} statements were not reasoned over (outsideProfile: report)"
            )
        }
    }
}

fn reason_code(reason: &Reason) -> &'static str {
    match reason {
        Reason::EntailmentUnavailable { .. } => "entailment-unavailable",
        Reason::StatementsOutsideProfile { .. } => "statements-outside-profile",
    }
}

/// `regimeText`.
pub fn regime_text(prepared: &PreparedQuery) -> String {
    match &prepared.entailment {
        None => "asserted (simple entailment: what the files say)".into(),
        Some(entailment) => format!(
            "entailed (OWL 2 Direct Semantics, profile {}, {} {}{})",
            terminal_text(entailment.profile["id"].as_str().unwrap_or("")),
            terminal_text(entailment.reasoner["name"].as_str().unwrap_or("")),
            terminal_text(entailment.reasoner["version"].as_str().unwrap_or("")),
            if entailment.cached {
                ", cached inferences"
            } else {
                ""
            }
        ),
    }
}

/// `labelLines`.
pub fn label_lines(prepared: &PreparedQuery) -> String {
    let mut lines = vec![format!("Regime: {}", regime_text(prepared))];
    if prepared.reasons.is_empty() {
        lines.push("Complete".into());
    } else {
        lines.push("Partial answer:".into());
        for reason in &prepared.reasons {
            lines.push(format!("  {}", reason_text(reason)));
        }
    }
    format!("{}\n", lines.join("\n"))
}

/// `regimeLabel`.
pub fn regime_label(prepared: &PreparedQuery) -> Json {
    match &prepared.entailment {
        None => Json::object([("entailmentRegime", Json::string(SIMPLE_ENTAILMENT))]),
        Some(entailment) => {
            // The cache entry's fields are read by name and written into this crate's own fixed key order.
            let field =
                |value: &Value, name: &str| Json::string(value[name].as_str().unwrap_or(""));
            Json::object([
                ("entailmentRegime", Json::string(OWL_DIRECT_ENTAILMENT)),
                (
                    "supportedEntailmentProfile",
                    Json::string(format!(
                        "{ERDEN_PROFILE_NAMESPACE}{}",
                        entailment.profile["id"].as_str().unwrap_or("")
                    )),
                ),
                (
                    "reasoner",
                    Json::object([
                        ("name", field(&entailment.reasoner, "name")),
                        ("version", field(&entailment.reasoner, "version")),
                        (
                            "calculusDigest",
                            field(&entailment.reasoner, "calculusDigest"),
                        ),
                    ]),
                ),
                ("inputDigest", Json::string(entailment.input_digest.clone())),
                (
                    "certificateDigest",
                    Json::string(entailment.certificate_digest.clone()),
                ),
                ("method", Json::string("materialized")),
                ("cached", Json::Bool(entailment.cached)),
            ])
        }
    }
}

pub fn completeness(reasons: &[Reason]) -> Json {
    Json::object([
        ("complete", Json::Bool(reasons.is_empty())),
        (
            "reasons",
            Json::Array(reasons.iter().map(reason_json).collect()),
        ),
    ])
}

/// What `erden query --questions` prints and exits with.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommandOutput {
    pub stdout: String,
    pub stderr: String,
    pub exit: i32,
}

/// The command's options besides the dataset's.
pub struct QuestionsOptions<'a> {
    /// The ids or paths after `--questions`; empty selects all.
    pub selection: &'a [String],
    /// The working directory a selected path is resolved against.
    pub cwd: &'a str,
    pub json: bool,
    pub timeout_seconds: u64,
    pub allow_incomplete: bool,
}

/// `runLocalQuestionsCommand` for the slice.
pub fn run_questions(
    root: &Path,
    dataset: &QueryOptions,
    command: &QuestionsOptions<'_>,
    worker: &WorkerCommand,
) -> Result<CommandOutput, Refusal> {
    let root_text = root
        .to_str()
        .ok_or_else(|| Refusal("the project root is not UTF-8".into()))?;
    let loaded = discover_questions(root)?;
    let mut questions: Vec<Question> = if command.selection.is_empty() {
        loaded
    } else {
        let paths: Vec<String> = command
            .selection
            .iter()
            .map(|item| posix_resolve(command.cwd, item))
            .collect();
        let matches = |question: &Question| {
            command
                .selection
                .iter()
                .zip(&paths)
                .any(|(name, path)| question.id == *name || question.locator == *path)
        };
        let unknown = command.selection.iter().zip(&paths).any(|(name, path)| {
            !loaded
                .iter()
                .any(|question| question.id == *name || question.locator == *path)
        });
        if unknown {
            return Err(Refusal(
                "a selection names no competency question (a usage error)".into(),
            ));
        }
        loaded
            .into_iter()
            .filter(|question| matches(question))
            .collect()
    };
    questions.sort_by(|left, right| compare_utf16(&left.id, &right.id));
    let only_asserted = dataset.regime.is_none()
        && !questions.is_empty()
        && questions
            .iter()
            .all(|question| question_regime(&question.metadata) == Regime::Asserted);
    let mut options = dataset.clone();
    if only_asserted {
        options.regime = Some(Regime::Asserted);
    }
    let mut prepared = prepare(root, &options)?;
    if only_asserted {
        prepared.entailed_unavailable = false;
    }
    if prepared.entailed_unavailable {
        return Ok(CommandOutput {
            stdout: String::new(),
            stderr: format!(
                "Erden query has no entailed answer.\n{}",
                label_lines(&prepared)
            ),
            exit: exit::PARTIAL,
        });
    }
    let unavailable = prepared
        .reasons
        .iter()
        .find(|reason| matches!(reason, Reason::EntailmentUnavailable { .. }));
    let outside = prepared
        .reasons
        .iter()
        .find(|reason| matches!(reason, Reason::StatementsOutsideProfile { .. }));

    struct Plan {
        regime: Regime,
        rendered: String,
        missing: Vec<String>,
        graphs: Vec<String>,
        formats: Vec<Format>,
        reasons: Vec<Reason>,
    }
    // `renderQuestion` reads `question.placeholders[rawKey]` from a plain object, so a key that names a property of
    // `Object.prototype` gets that property (function text) instead of staying missing: a bug of the Node.js CLI that
    // this port does not copy. Such a question is the Node.js CLI's until it looks keys up with `Object.hasOwn`.
    if let Some(key) = questions
        .iter()
        .flat_map(|question| render_question(&question.text).1)
        .find(|key| OBJECT_PROTOTYPE_PROPERTIES.contains(&key.as_str()))
    {
        return Err(Refusal(format!(
            "the placeholder {{{{{key}}}}} names an Object.prototype property"
        )));
    }
    let plans: Vec<Plan> = questions
        .iter()
        .map(|question| {
            let asked = question_regime(&question.metadata);
            let regime = if asked == Regime::Entailed && prepared.entailment.is_some() {
                Regime::Entailed
            } else {
                Regime::Asserted
            };
            let (rendered, missing) = render_question(&question.text);
            let graphs = if regime == Regime::Entailed {
                vec![DECLARED_GRAPH.to_owned(), INFERRED_GRAPH.to_owned()]
            } else {
                vec![DECLARED_GRAPH.to_owned()]
            };
            let formats = answer_formats(&rendered, question.metadata.expect.as_deref());
            let mut reasons = Vec::new();
            if asked == Regime::Entailed && regime == Regime::Asserted {
                reasons.push(unavailable.cloned().unwrap_or_else(|| {
                    Reason::EntailmentUnavailable {
                        cause: if dataset.regime == Some(Regime::Asserted) {
                            "regime-asserted-requested".into()
                        } else {
                            "not-run".into()
                        },
                    }
                }));
            }
            if regime == Regime::Entailed
                && let Some(outside) = outside
            {
                reasons.push(outside.clone());
            }
            Plan {
                regime,
                rendered,
                missing,
                graphs,
                formats,
                reasons,
            }
        })
        .collect();
    let queries: Vec<Query> = plans
        .iter()
        .filter(|plan| plan.missing.is_empty())
        .flat_map(|plan| {
            plan.formats.iter().map(|&format| Query {
                text: plan.rendered.clone(),
                default_graph: plan.graphs.clone(),
                named_graphs: plan
                    .graphs
                    .iter()
                    .chain(&prepared.project.dataset.source_graphs)
                    .cloned()
                    .collect(),
                format,
            })
        })
        .collect();
    let answers = if queries.is_empty() {
        Vec::new()
    } else {
        run_batch(
            worker,
            &prepared.project.dataset.nquads,
            &queries,
            command.timeout_seconds * 1000,
        )
    };

    let mut cursor = 0;
    let mut operational = false;
    let mut results: Vec<(Json, bool, bool, bool, String, Regime, Vec<Reason>)> = Vec::new();
    for (question, plan) in questions.iter().zip(&plans) {
        let file = relative_file(root_text, &question.locator);
        let expected_to_fail = expected_to_fail(&question.metadata);
        let verdict = if !plan.missing.is_empty() {
            Verdict {
                rows: None,
                ok: false,
                reason: format!(
                    "unknown placeholder(s): {}",
                    plan.missing
                        .iter()
                        .map(|key| format!("{{{{{key}}}}}"))
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
            }
        } else {
            let mut answer = Answer::default();
            let mut failure: Option<String> = None;
            for format in &plan.formats {
                let result = answers.get(cursor);
                cursor += 1;
                match result {
                    Some(Outcome::Complete { text, .. }) => {
                        let slot = match format {
                            Format::Json => &mut answer.json,
                            Format::NTriples => &mut answer.ntriples,
                            Format::Csv => &mut answer.csv,
                            Format::Tsv => &mut answer.tsv,
                        };
                        *slot = Some(text.clone());
                    }
                    other if failure.is_none() => {
                        failure = Some(match other {
                            Some(Outcome::QueryError(message)) => format!("query error: {message}"),
                            Some(Outcome::TimeLimit) => {
                                format!(
                                    "no answer within {} s (--timeout)",
                                    command.timeout_seconds
                                )
                            }
                            Some(Outcome::Unavailable(message)) => {
                                format!("the query engine is unavailable: {message}")
                            }
                            _ => "the query engine is unavailable".into(),
                        });
                        operational |= !matches!(other, Some(Outcome::QueryError(_)));
                    }
                    _ => {}
                }
            }
            match failure {
                Some(reason) => Verdict {
                    rows: None,
                    ok: false,
                    reason,
                },
                None => {
                    // `runtime.readFile(locator, MAXIMUM_EXPECTED_RESULTS_BYTES)`, null when it throws.
                    let expected = match expected_results_locator(
                        &question.locator,
                        question.metadata.expect.as_deref(),
                    ) {
                        None => None,
                        Some(locator) => {
                            match read_regular_file(
                                Path::new(&locator),
                                Some(MAXIMUM_EXPECTED_RESULTS_BYTES),
                            ) {
                                Ok(bytes) => Some(bytes),
                                Err(error) if error.kind() == std::io::ErrorKind::Unsupported => {
                                    return Err(Refusal(error.to_string()));
                                }
                                Err(_) => None,
                            }
                        }
                    };
                    judge(
                        question.metadata.expect.as_deref(),
                        &answer,
                        expected.as_deref(),
                        scan_sparql_query(&plan.rendered).ordered,
                    )?
                }
            }
        };
        let metadata_blocks = !question.diagnostics.is_empty();
        let documented = expected_to_fail
            && !verdict.ok
            && question.metadata.closes.is_some()
            && !metadata_blocks;
        let ok = verdict.ok && !metadata_blocks;
        let blocking = metadata_blocks || (!verdict.ok && !documented);
        let reason = if metadata_blocks {
            format!(
                "{}; {}",
                verdict.reason,
                question
                    .diagnostics
                    .iter()
                    .map(|(_, message)| message.as_str())
                    .collect::<Vec<_>>()
                    .join(" ")
            )
        } else {
            verdict.reason
        };
        let regime_name = if plan.regime == Regime::Entailed {
            "entailed"
        } else {
            "asserted"
        };
        let json = Json::object([
            ("id", Json::string(question.id.clone())),
            ("file", Json::string(file.clone())),
            (
                "ask",
                Json::optional_string(question.metadata.ask.as_deref()),
            ),
            (
                "expect",
                Json::optional_string(question.metadata.expect.as_deref()),
            ),
            ("regime", Json::string(regime_name)),
            (
                "rows",
                verdict.rows.map_or(Json::Null, |rows| {
                    Json::Integer(i64::try_from(rows).unwrap_or(i64::MAX))
                }),
            ),
            ("ok", Json::Bool(ok)),
            ("blocking", Json::Bool(blocking)),
            ("expectedToFail", Json::Bool(expected_to_fail)),
            ("reason", Json::string(reason.clone())),
            ("completeness", completeness(&plan.reasons)),
        ]);
        results.push((
            json,
            ok,
            blocking,
            plan.reasons.is_empty(),
            format!("{file}\u{0}{reason}"),
            plan.regime,
            plan.reasons.clone(),
        ));
    }
    let met = results.iter().filter(|result| result.1).count();
    let failed = results.iter().filter(|result| result.2).count();
    let incomplete = results.iter().filter(|result| !result.3).count();
    let exit = if operational {
        exit::OPERATIONAL
    } else if failed > 0 {
        exit::REFUSED
    } else if incomplete > 0 && !command.allow_incomplete {
        exit::PARTIAL
    } else {
        exit::ANSWERED
    };
    let count = |value: usize| Json::Integer(i64::try_from(value).unwrap_or(i64::MAX));
    if command.json {
        let dataset = &prepared.project.dataset;
        let document = Json::object([
            ("schema", Json::string("erden.local-questions-result/v1")),
            (
                "project",
                Json::object([
                    (
                        "canonicalIri",
                        Json::string(prepared.project.canonical_iri.clone()),
                    ),
                    (
                        "manifest",
                        Json::string(prepared.project.manifest_file.clone()),
                    ),
                ]),
            ),
            ("regime", regime_label(&prepared)),
            ("completeness", completeness(&prepared.reasons)),
            (
                "dataset",
                Json::object([(
                    "quadCounts",
                    Json::object([
                        ("declared", count(dataset.declared)),
                        ("inferred", count(dataset.inferred)),
                    ]),
                )]),
            ),
            (
                "summary",
                Json::object([
                    ("questions", count(results.len())),
                    ("met", count(met)),
                    ("failed", count(failed)),
                    ("incomplete", count(incomplete)),
                ]),
            ),
            (
                "questions",
                Json::Array(results.iter().map(|result| result.0.clone()).collect()),
            ),
        ]);
        return Ok(CommandOutput {
            stdout: format!("{}\n", terminal_safe_json(&document.pretty())),
            stderr: String::new(),
            exit,
        });
    }
    let lines: Vec<String> = results
        .iter()
        .map(
            |(_, ok, blocking, complete, file_reason, regime, reasons)| {
                let status = if *ok {
                    "met"
                } else if *blocking {
                    "FAILED"
                } else {
                    "expected to fail"
                };
                let (file, reason) = file_reason.split_once('\u{0}').unwrap_or((file_reason, ""));
                let partial = if *complete {
                    String::new()
                } else {
                    format!(
                        " (partial: {})",
                        reasons
                            .iter()
                            .map(reason_code)
                            .collect::<Vec<_>>()
                            .join(", ")
                    )
                };
                let regime = if *regime == Regime::Entailed {
                    "entailed"
                } else {
                    "asserted"
                };
                format!(
                    "{status:<16} {}: {} [{regime}]{partial}",
                    terminal_text(file),
                    terminal_text(reason)
                )
            },
        )
        .collect();
    let stdout = format!(
        "{}{}{} {}: {met} met, {failed} failed, {incomplete} partial\n{}",
        lines.join("\n"),
        if lines.is_empty() { "" } else { "\n" },
        results.len(),
        if results.len() == 1 {
            "question"
        } else {
            "questions"
        },
        label_lines(&prepared)
    );
    Ok(CommandOutput {
        stdout,
        stderr: String::new(),
        exit,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Node.js's `parseCompetencyQuestionMetadata`, `parseCompetencyQuestionExpectation` and `judgeQuestionAnswer`
    /// for the cases in tests/goldens/js-strings.json (scripts/capture-js-strings.mjs).
    #[test]
    fn question_helpers_match_node() {
        let golden: serde_json::Value =
            serde_json::from_str(include_str!("../tests/goldens/js-strings.json")).unwrap();
        let text = |value: &serde_json::Value| value.as_str().map(str::to_owned);
        assert_eq!(
            serde_json::json!(OBJECT_PROTOTYPE_PROPERTIES),
            golden["objectPrototype"]
        );
        for case in golden["metadata"].as_array().unwrap() {
            let (metadata, diagnostics) = parse_metadata(case["text"].as_str().unwrap());
            let wanted = &case["metadata"];
            assert_eq!(
                metadata,
                Metadata {
                    ask: text(&wanted["ask"]),
                    expect: text(&wanted["expect"]),
                    from: text(&wanted["from"]),
                    status: text(&wanted["status"]),
                    closes: text(&wanted["closes"]),
                    regime: text(&wanted["regime"]),
                },
                "{case}"
            );
            let codes: Vec<&str> = diagnostics.iter().map(|(code, _)| code.as_str()).collect();
            assert_eq!(serde_json::json!(codes), case["codes"], "{case}");
        }
        for case in golden["expectations"].as_array().unwrap() {
            let wanted = &case["expectation"];
            let expected = match wanted["kind"].as_str() {
                None => None,
                Some("rows") => Some(Expectation::Rows {
                    operator: ["==", ">=", "<=", ">", "<"]
                        .into_iter()
                        .find(|operator| wanted["operator"] == *operator)
                        .unwrap(),
                    count: wanted["count"].as_f64().unwrap(),
                }),
                Some("results") => Some(Expectation::Results {
                    file: text(&wanted["file"]).unwrap(),
                }),
                Some(_) => Some(Expectation::Contains {
                    file: text(&wanted["file"]).unwrap(),
                }),
            };
            assert_eq!(
                parse_expectation(case["value"].as_str()),
                expected,
                "{case}"
            );
        }
        let answer = Answer {
            json: Some(
                r#"{"head":{"vars":["x"]},"results":{"bindings":[{"x":{"type":"literal","value":"a"}}]}}"#.into(),
            ),
            tsv: Some("?x\n\"a\"\n".into()),
            csv: Some("x\r\na\r\n".into()),
            ..Answer::default()
        };
        for case in golden["judged"].as_array().unwrap() {
            let expect = format!("results {}", case["file"].as_str().unwrap());
            let verdict = judge(
                Some(&expect),
                &answer,
                Some(case["expected"].as_str().unwrap().as_bytes()),
                false,
            )
            .ok()
            .unwrap();
            assert_eq!(verdict.ok, case["ok"], "{case}");
            assert_eq!(verdict.reason, case["reason"], "{case}");
        }
    }

    /// `judgeQuestionAnswer` in Node.js on the same answer and files.
    #[test]
    fn json_results_keep_their_key_order() {
        let answer = Answer {
            json: Some(
                r#"{"head":{"vars":["t"]},"results":{"bindings":[{"t":{"type":"triple","value":{"subject":{"type":"uri","value":"a:s"},"predicate":{"type":"uri","value":"a:p"},"object":{"type":"uri","value":"a:o"}}}}]}}"#
                    .into(),
            ),
            ..Answer::default()
        };
        let judge_with = |expected: &str| {
            judge(
                Some("results e.srj"),
                &answer,
                Some(expected.as_bytes()),
                false,
            )
            .ok()
            .map(|verdict| (verdict.ok, verdict.reason))
        };
        let same = r#"{"head":{"vars":["t"]},"results":{"bindings":[{"t":{"value":{"subject":{"type":"uri","value":"a:s"},"predicate":{"type":"uri","value":"a:p"},"object":{"type":"uri","value":"a:o"}},"type":"triple"}}]}}"#;
        assert_eq!(
            judge_with(same),
            Some((true, "results match: 1 rows, e.srj".into()))
        );
        let reordered = same.replace(
            r#"{"subject":{"type":"uri","value":"a:s"},"predicate":{"type":"uri","value":"a:p"},"object":{"type":"uri","value":"a:o"}}"#,
            r#"{"object":{"type":"uri","value":"a:o"},"predicate":{"type":"uri","value":"a:p"},"subject":{"type":"uri","value":"a:s"}}"#,
        );
        assert_eq!(
            judge_with(&reordered),
            Some((
                false,
                "results differ from e.srj: 1 expected rows missing, 1 unexpected".into()
            ))
        );
        // Only `===`: an object is never another parse's, and `1` is not `true`.
        let boolean = Answer {
            json: Some(r#"{"head":{},"boolean":true}"#.into()),
            ..Answer::default()
        };
        for (expected, ok) in [
            (r#"{"boolean":true}"#, true),
            (r#"{"boolean":1}"#, false),
            (r#"[]"#, false),
        ] {
            let verdict = judge(
                Some("results e.srj"),
                &boolean,
                Some(expected.as_bytes()),
                false,
            )
            .ok()
            .unwrap();
            assert_eq!(verdict.ok, ok, "{expected}");
        }
        assert!(
            judge(
                Some("results e.srj"),
                &boolean,
                Some(br#"{"boolean":"\ud800"}"#),
                false
            )
            .is_err()
        );
    }

    #[test]
    fn expectations_parse_like_the_node_cli() {
        assert_eq!(
            parse_expectation(Some(" rows >= 2 ")),
            Some(Expectation::Rows {
                operator: ">=",
                count: 2.0
            })
        );
        assert_eq!(
            parse_expectation(Some("rows>2")),
            Some(Expectation::Rows {
                operator: ">",
                count: 2.0
            })
        );
        assert_eq!(parse_expectation(Some("rows = 2")), None);
        assert_eq!(
            parse_expectation(Some("results expected/a.SRJ")),
            Some(Expectation::Results {
                file: "expected/a.SRJ".into()
            })
        );
        assert_eq!(parse_expectation(Some("contains ../a.csv")), None);
        assert_eq!(parse_expectation(Some("results a.txt")), None);
        assert_eq!(parse_expectation(Some("results .json")), None);
        assert_eq!(
            render_question("a {{ x }} {{{y}} {{z").0,
            "a {{x}} {{{y}} {{z"
        );
        assert_eq!(js_number(1e21), "1e+21");
        assert_eq!(js_number(1.5e300), "1.5e+300");
        assert_eq!(
            js_number(1_000_000_000_000_000_100.0),
            "1000000000000000100"
        );
        assert_eq!(js_number(123.0), "123");
        assert_eq!(js_number(0.0), "0");
        assert_eq!(
            metadata_value("# @ask  What?\n#           more\n#  no", "ask").as_deref(),
            Some("What? more")
        );
    }

    #[test]
    fn delimited_rows_make_blank_nodes_equal() {
        assert_eq!(
            delimited_rows("b,a\r\n_:x,\"1,2\"\r\n", true),
            vec!["[\"a\",\"b\"]".to_owned(), "[\"1,2\",\"_:\"]".to_owned()]
        );
        assert_eq!(
            delimited_rows("?a\n_:b c\n", false),
            vec!["[\"?a\"]".to_owned(), "[\"_:b c\"]".to_owned()]
        );
    }
}
