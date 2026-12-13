//! `erden query [project-dir] --file <path>`: one query over the project, as `runLocalQueryCommand`
//! (apps/cli/src/local-query.ts) answers it from the query's bytes on. Reading the query file, the arguments and the
//! recovery lines of a failure are the caller's (native-cli): this module says which failure, with the CLI's code,
//! message and first line, and the caller writes it as `writeCliFailure` does.
//!
//! `Err(Refusal)` hands the command to the Node.js CLI: a dataset outside the slice ([`prepare`]), an answer this port
//! does not render byte for byte (a number in the results, a table cell whose grapheme count is not decided here).

use std::path::Path;

use crate::dataset::Refusal;
use crate::dataset::entailment::{PreparedQuery, QueryOptions, Reason, prepare};
use crate::engine::{Format, Outcome, Query};
use crate::js_json::{Json, quote, terminal_safe_json, terminal_text};
use crate::questions::{CommandOutput, completeness, exit, label_lines, reason_text, regime_label};
use crate::release_query::registry_refusal;
use crate::scan::{Form, is_js_space, scan_sparql_query};
use crate::worker::{WorkerCommand, run_batch};

/// `MAXIMUM_LOCAL_QUERY_BYTES`.
pub const MAXIMUM_LOCAL_QUERY_BYTES: u64 = 1_048_576;

/// `LocalQueryOutput`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Output {
    Table,
    Json,
    SparqlJson,
    Csv,
    Tsv,
}

impl Output {
    fn flag(self) -> &'static str {
        match self {
            Output::Table => "table",
            Output::Json => "json",
            Output::SparqlJson => "sparql-json",
            Output::Csv => "csv",
            Output::Tsv => "tsv",
        }
    }
}

/// The command's options besides the dataset's.
pub struct LocalQueryOptions {
    pub output: Output,
    pub timeout_seconds: u64,
    pub allow_incomplete: bool,
    pub registry_compatible: bool,
}

/// A failure the CLI writes with `writeCliFailure` (`json: false`, `command: 'query'`): its code, message, first
/// line and exit code. `stderr` is what the CLI wrote before it (the registry warning).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Failure {
    pub stderr: String,
    pub code: &'static str,
    pub message: String,
    pub rendered: String,
    pub exit: i32,
}

/// What the command printed, or the failure it ended with.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Answer {
    Output(CommandOutput),
    Failure(Failure),
}

/// `refuse(context, code, detail)`.
pub fn refusal(stderr: String, code: &'static str, detail: Option<&str>) -> Answer {
    Answer::Failure(Failure {
        stderr,
        code,
        message: detail.map_or_else(
            || "Erden query refused".into(),
            |detail| format!("Erden query refused: {detail}"),
        ),
        rendered: match detail {
            None => format!("Erden query refused [{code}]\n"),
            Some(detail) => format!("Erden query refused [{code}: {}]\n", terminal_text(detail)),
        },
        exit: exit::REFUSED,
    })
}

/// `engineFormat`.
fn engine_format(output: Output, form: Option<Form>) -> Option<Format> {
    if matches!(form, Some(Form::Construct | Form::Describe)) {
        return matches!(output, Output::Table | Output::Json).then_some(Format::NTriples);
    }
    Some(match output {
        Output::Csv => Format::Csv,
        Output::Tsv => Format::Tsv,
        _ => Format::Json,
    })
}

/// The query's bytes up to the dataset: `Some` when the CLI stops before it prepares the project (a refusal), with
/// what it wrote; otherwise the decoded text, its scan's form and engine format, and the registry warning.
pub struct Checked {
    text: String,
    form: Option<Form>,
    format: Format,
    refusal: Option<String>,
    stderr: String,
}

/// `runLocalQueryCommand` from the bytes it read to `prepareLocalQuery`: what it refuses, or what it goes on with.
/// `None` for an empty query (a usage error the caller leaves to the CLI).
pub fn check(bytes: &[u8], options: &LocalQueryOptions) -> Option<Result<Checked, Answer>> {
    if bytes.len() as u64 > MAXIMUM_LOCAL_QUERY_BYTES {
        let detail = format!("more than {MAXIMUM_LOCAL_QUERY_BYTES} bytes");
        return Some(Err(refusal(
            String::new(),
            "LOCAL_QUERY_TOO_LARGE",
            Some(&detail),
        )));
    }
    if bytes.is_empty() {
        return None;
    }
    // `new TextDecoder('utf-8', { fatal: true })`: strict, one leading BOM removed.
    let Ok(text) = std::str::from_utf8(bytes) else {
        return Some(Err(refusal(
            String::new(),
            "LOCAL_QUERY_INVALID",
            Some("the query is not UTF-8"),
        )));
    };
    let text = text.strip_prefix('\u{feff}').unwrap_or(text).to_owned();
    let scan = scan_sparql_query(&text);
    if scan.form == Some(Form::Update) {
        let detail = "local query runs queries, not SPARQL Update";
        return Some(Err(refusal(
            String::new(),
            "LOCAL_QUERY_UPDATE_FORBIDDEN",
            Some(detail),
        )));
    }
    if scan.service {
        let detail = "local query never reaches the network (SERVICE)";
        return Some(Err(refusal(
            String::new(),
            "LOCAL_QUERY_SERVICE_FORBIDDEN",
            Some(detail),
        )));
    }
    let Some(format) = engine_format(options.output, scan.form) else {
        let detail = format!(
            "--{} holds SELECT and ASK answers; CONSTRUCT and DESCRIBE print N-Triples or --json",
            options.output.flag()
        );
        return Some(Err(refusal(
            String::new(),
            "LOCAL_QUERY_FORMAT_UNSUITED",
            Some(&detail),
        )));
    };
    let refused = registry_refusal(&text);
    let mut stderr = String::new();
    if let Some(reason) = &refused {
        if options.registry_compatible {
            return Some(Err(refusal(
                String::new(),
                "RELEASE_QUERY_REJECTED",
                Some(reason),
            )));
        }
        stderr.push_str(&format!(
            "Warning: the registry's query language refuses this query ({}), so it runs only locally, not on a published release.\n",
            terminal_text(reason)
        ));
    }
    Some(Ok(Checked {
        text,
        form: scan.form,
        format,
        refusal: refused,
        stderr,
    }))
}

/// The rest of `runLocalQueryCommand`: the project's dataset, the query, and its answer as the CLI prints it.
pub fn run_query(
    root: &Path,
    dataset: &QueryOptions,
    bytes: &[u8],
    checked: Checked,
    options: &LocalQueryOptions,
    worker: &WorkerCommand,
) -> Result<Answer, Refusal> {
    let Checked {
        text,
        form,
        format,
        refusal: refused,
        mut stderr,
    } = checked;
    let prepared = prepare(root, dataset)?;
    if prepared.entailed_unavailable {
        let reasons: Vec<String> = prepared
            .reasons
            .iter()
            .filter(|reason| matches!(reason, Reason::EntailmentUnavailable { .. }))
            .map(reason_text)
            .collect();
        stderr.push_str(&format!(
            "Erden query has no entailed answer: {}\n{}",
            reasons.join("; "),
            label_lines(&prepared)
        ));
        return Ok(Answer::Output(CommandOutput {
            stdout: String::new(),
            stderr,
            exit: exit::PARTIAL,
        }));
    }
    let data = &prepared.project.dataset;
    let query = Query {
        text: text.clone(),
        default_graph: data.default_graph.clone(),
        named_graphs: data.named_graphs.clone(),
        format,
    };
    let outcome = run_batch(
        worker,
        &data.nquads,
        std::slice::from_ref(&query),
        options.timeout_seconds * 1000,
    )
    .into_iter()
    .next()
    .unwrap_or_else(|| Outcome::Unavailable("the query engine stopped without an answer".into()));
    let answer = match outcome {
        Outcome::Complete { text, .. } => text,
        Outcome::QueryError(message) => {
            return Ok(refusal(stderr, "LOCAL_QUERY_INVALID", Some(&message)));
        }
        Outcome::TimeLimit => {
            let seconds = options.timeout_seconds;
            return Ok(Answer::Failure(Failure {
                stderr,
                code: "CLI_QUERY_TIMEOUT",
                message: format!(
                    "Erden query could not complete: no answer within {seconds} s (--timeout)"
                ),
                rendered: format!(
                    "Erden query could not complete [CLI_QUERY_TIMEOUT]: no answer within {seconds} s (--timeout)\n"
                ),
                exit: exit::OPERATIONAL,
            }));
        }
        Outcome::Unavailable(message) => {
            return Ok(Answer::Failure(Failure {
                stderr,
                code: "LOCAL_QUERY_ENGINE_UNAVAILABLE",
                message: "Erden query could not complete: the local query engine is unavailable"
                    .into(),
                rendered: format!(
                    "Erden query could not complete [LOCAL_QUERY_ENGINE_UNAVAILABLE]: {}\n",
                    terminal_text(&message)
                ),
                exit: exit::OPERATIONAL,
            }));
        }
    };
    let code = if prepared.reasons.is_empty() || options.allow_incomplete {
        exit::ANSWERED
    } else {
        exit::PARTIAL
    };
    let stdout = match options.output {
        Output::Json => {
            let result = if format == Format::NTriples {
                Json::object([("ntriples", Json::string(answer))])
            } else {
                Json::parse(&answer).ok_or_else(|| {
                    Refusal("the answer holds what this port does not print".into())
                })?
            };
            let form = match form {
                Some(Form::Select) => Json::string("select"),
                Some(Form::Ask) => Json::string("ask"),
                Some(Form::Construct) => Json::string("construct"),
                Some(Form::Describe) => Json::string("describe"),
                Some(Form::Update) => Json::string("update"),
                None => Json::Null,
            };
            let warnings = match &refused {
                None => Vec::new(),
                Some(reason) => vec![Json::object([
                    ("code", Json::string("registry-refuses")),
                    ("reason", Json::string(reason.clone())),
                ])],
            };
            let document = Json::object([
                ("schema", Json::string("erden.local-query-result/v1")),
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
                (
                    "query",
                    Json::object([
                        ("form", form),
                        ("sha256", Json::string(crate::engine::seed_hex_bytes(bytes))),
                    ]),
                ),
                ("regime", regime_label(&prepared)),
                ("completeness", completeness(&prepared.reasons)),
                (
                    "dataset",
                    Json::object([("quadCounts", quad_counts(&prepared))]),
                ),
                ("warnings", Json::Array(warnings)),
                ("result", result),
            ]);
            format!("{}\n", terminal_safe_json(&document.pretty()))
        }
        Output::Table if format == Format::Json => {
            let results =
                Json::parse(&answer).ok_or_else(|| Refusal("the answer holds a number".into()))?;
            let table = render_sparql_table(&results)
                .ok_or_else(|| Refusal("a table this port does not lay out".into()))?;
            format!("{table}{}", label_lines(&prepared))
        }
        _ => {
            let mut stdout = if options.output == Output::SparqlJson {
                terminal_safe_json(&answer)
            } else {
                answer.clone()
            };
            if options.output == Output::SparqlJson && !answer.ends_with('\n') {
                stdout.push('\n');
            }
            stderr.push_str(&label_lines(&prepared));
            stdout
        }
    };
    Ok(Answer::Output(CommandOutput {
        stdout,
        stderr,
        exit: code,
    }))
}

fn quad_counts(prepared: &PreparedQuery) -> Json {
    let count = |value: usize| Json::Integer(i64::try_from(value).unwrap_or(i64::MAX));
    let data = &prepared.project.dataset;
    Json::object([
        ("declared", count(data.declared)),
        ("inferred", count(data.inferred)),
    ])
}

/// `String(value)` of a term's value as `JSON.parse` gave it.
fn js_string(value: &Json) -> Option<String> {
    match value {
        Json::String(text) => Some(text.clone()),
        Json::Bool(value) => Some(value.to_string()),
        Json::Null => Some("null".into()),
        Json::Integer(value) => Some(value.to_string()),
        // `String([...])` and `String({...})` are not ported.
        _ => None,
    }
}

fn field<'a>(entries: &'a [(String, Json)], name: &str) -> Option<&'a Json> {
    entries
        .iter()
        .find(|(key, _)| key == name)
        .map(|(_, value)| value)
}

/// `termText`, or `None` where this port does not write it (a triple term).
fn term_text(term: Option<&Json>) -> Option<String> {
    let Some(term) = term else {
        return Some(String::new());
    };
    let Json::Object(entries) = term else {
        return None;
    };
    let value = field(entries, "value").unwrap_or(&Json::Null);
    match field(entries, "type") {
        Some(Json::String(kind)) if kind == "uri" => Some(format!("<{}>", js_string(value)?)),
        Some(Json::String(kind)) if kind == "bnode" => Some(format!("_:{}", js_string(value)?)),
        Some(Json::String(kind)) if kind == "triple" => None,
        _ => {
            let lexical = quote(&js_string(value)?);
            match (field(entries, "xml:lang"), field(entries, "datatype")) {
                (Some(language), _) => Some(format!("{lexical}@{}", js_string(language)?)),
                (None, Some(datatype)) => Some(format!("{lexical}^^<{}>", js_string(datatype)?)),
                (None, None) => Some(lexical),
            }
        }
    }
}

/// Whether every character of `text` is one grapheme cluster and one UTF-16 unit by itself, whatever stands beside it,
/// so that `Intl.Segmenter`'s grapheme count and `padEnd`'s unit count are both its character count. Conservative:
/// Latin, Greek, Cyrillic, general punctuation, CJK ideographs and Hangul syllables, nothing that combines or joins.
fn simple_width(text: &str) -> bool {
    text.chars().all(|character| {
        matches!(u32::from(character),
            0x20..=0x7E | 0xA0..=0x2FF | 0x370..=0x482 | 0x48A..=0x52F | 0x2010..=0x2027 | 0x2030..=0x205E
                | 0x4E00..=0x9FFF | 0xAC00..=0xD7A3)
    })
}

/// `renderSparqlTable`, or `None` where its layout is not decided here.
fn render_sparql_table(results: &Json) -> Option<String> {
    let Json::Object(entries) = results else {
        return None;
    };
    if let Some(boolean) = field(entries, "boolean") {
        return match boolean {
            Json::Bool(value) => Some(format!("{value}\n")),
            _ => None,
        };
    }
    let Some(Json::Object(head)) = field(entries, "head") else {
        return None;
    };
    let Some(Json::Array(vars)) = field(head, "vars") else {
        return None;
    };
    let columns: Vec<String> = vars
        .iter()
        .map(|name| js_string(name))
        .collect::<Option<_>>()?;
    let Some(Json::Object(results)) = field(entries, "results") else {
        return None;
    };
    let Some(Json::Array(bindings)) = field(results, "bindings") else {
        return None;
    };
    let mut rows: Vec<Vec<String>> = Vec::with_capacity(bindings.len());
    for binding in bindings {
        let Json::Object(binding) = binding else {
            return None;
        };
        let row = columns
            .iter()
            .map(|name| term_text(field(binding, name)).map(|text| terminal_text(&text)))
            .collect::<Option<Vec<_>>>()?;
        rows.push(row);
    }
    let header: Vec<String> = columns.iter().map(|name| format!("?{name}")).collect();
    if !header
        .iter()
        .chain(rows.iter().flatten())
        .all(|cell| simple_width(cell))
    {
        return None;
    }
    let widths: Vec<usize> = (0..header.len())
        .map(|column| {
            rows.iter()
                .map(|row| row[column].chars().count())
                .chain(std::iter::once(header[column].chars().count()))
                .max()
                .unwrap_or(0)
        })
        .collect();
    let line = |cells: &[String]| -> String {
        let padded: Vec<String> = cells
            .iter()
            .enumerate()
            .map(|(column, cell)| format!("{cell:<width$}", width = widths[column]))
            .collect();
        // `trimEnd()`: JavaScript's white space and line terminators.
        padded
            .join(" | ")
            .trim_end_matches(|character: char| {
                u16::try_from(u32::from(character)).is_ok_and(is_js_space)
            })
            .to_owned()
    };
    let mut table = String::new();
    if !columns.is_empty() {
        let mut lines = vec![line(&header)];
        lines.extend(rows.iter().map(|row| line(row)));
        table = format!("{}\n", lines.join("\n"));
    }
    let count = bindings.len();
    Some(format!(
        "{table}{count} {}\n",
        if count == 1 { "row" } else { "rows" }
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tables_lay_out_as_the_node_cli() {
        let results = Json::parse(
            r#"{"head":{"vars":["s","label"]},"results":{"bindings":[{"s":{"type":"uri","value":"http://e/a"},"label":{"type":"literal","value":"A \"b\"","xml:lang":"en"}},{"s":{"type":"bnode","value":"x1"}}]}}"#,
        )
        .unwrap();
        assert_eq!(
            render_sparql_table(&results).unwrap(),
            // terminalText doubles the backslashes termText's JSON quoting wrote; trimEnd keeps the last separator.
            "?s           | ?label\n<http://e/a> | \"A \\\\\"b\\\\\"\"@en\n_:x1         |\n2 rows\n"
        );
        assert_eq!(
            render_sparql_table(&Json::parse(r#"{"head":{},"boolean":false}"#).unwrap()).unwrap(),
            "false\n"
        );
        let empty = Json::parse(r#"{"head":{"vars":[]},"results":{"bindings":[{}]}}"#).unwrap();
        assert_eq!(render_sparql_table(&empty).unwrap(), "1 row\n");
        let combining =
            Json::parse(r#"{"head":{"vars":["x"]},"results":{"bindings":[{"x":{"type":"literal","value":"é"}}]}}"#)
                .unwrap();
        assert!(render_sparql_table(&combining).is_none());
    }

    #[test]
    fn json_parses_in_order_without_numbers() {
        let value = Json::parse(r#" {"b":1} "#);
        assert!(value.is_none());
        let value = Json::parse(r#"{"b":"x","a":[true,null],"b":"y","😀":"é"}"#).unwrap();
        assert_eq!(value.compact(), r#"{"b":"y","a":[true,null],"😀":"é"}"#);
        assert!(Json::parse(r#""\ud83d""#).is_none());
        assert!(Json::parse("[1,]").is_none());
    }
}
