//! The differential harness: the corpus in tests/corpus, run natively and compared with the goldens the Node.js CLI
//! produced (scripts/capture.mjs writes tests/goldens). Not part of the engine's interface.
//!
//! - Datasets: the asserted N-Quads of every corpus project, byte for byte, with their graphs and counts.
//! - CLI cases: `erden query <project> --file <query> --regime asserted` with `--sparql-json`, `--csv`, `--tsv`, or
//!   `--json` (for graph queries, whose N-Triples it holds): standard output against the native answer.
//! - Engine cases: batches through `runLocalQueries` (timeouts, traps, errors, entropy across queries) against
//!   [`crate::worker::run_batch`].
//!
//! A case is compared byte for byte. A case the corpus marks `unordered` (no ORDER BY, or ties under it) passes as a
//! multiset when its bytes differ, and is reported as such: hash-based operators order solutions differently in the
//! WebAssembly build (native-query/DIVERGENCES.md).

use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::dataset::project::prepare_asserted;
use crate::engine::{Format, Outcome, Query};
use crate::worker::{WorkerCommand, run_batch};

pub struct Report {
    pub passed: bool,
    pub text: String,
    pub exact: usize,
    pub multiset: usize,
    pub failed: usize,
}

/// The corpus beside the goldens: `<crate>/tests/corpus`.
pub fn corpus_directory() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/corpus")
}

fn read_json(path: &Path) -> Result<Value, String> {
    let text = fs::read_to_string(path).map_err(|error| format!("{}: {error}", path.display()))?;
    serde_json::from_str(&text).map_err(|error| format!("{}: {error}", path.display()))
}

fn string<'a>(value: &'a Value, key: &str) -> &'a str {
    value.get(key).and_then(Value::as_str).unwrap_or_default()
}

/// A query's text: a file of the corpus, inline text, or a generated deep nesting.
pub fn query_text(corpus: &Path, spec: &Value) -> Result<String, String> {
    if let Some(file) = spec.get("query").and_then(Value::as_str) {
        return fs::read_to_string(corpus.join(file)).map_err(|error| format!("{file}: {error}"));
    }
    if let Some(text) = spec.get("text").and_then(Value::as_str) {
        return Ok(text.to_owned());
    }
    if let Some(generate) = spec.get("generate") {
        let depth = generate.get("depth").and_then(Value::as_u64).unwrap_or(1) as usize;
        return match string(generate, "kind") {
            "groups" => Ok(format!(
                "SELECT * WHERE {}?s ?p ?o{}",
                "{".repeat(depth),
                "}".repeat(depth)
            )),
            "parens" => Ok(format!(
                "SELECT * WHERE {{ FILTER({}1{}) }}",
                "(".repeat(depth),
                ")".repeat(depth)
            )),
            kind => Err(format!("unknown generated query {kind}")),
        };
    }
    Err("a query needs query, text or generate".into())
}

/// The CLI's `terminalSafeJson`.
pub fn terminal_safe_json(text: &str) -> String {
    let mut output = String::with_capacity(text.len());
    for c in text.chars() {
        if matches!(c, '\u{7f}'..='\u{9f}' | '\u{61c}' | '\u{200e}' | '\u{200f}' | '\u{2028}' | '\u{2029}'
            | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        {
            let _ = write!(output, "\\u{:04x}", c as u32);
        } else {
            output.push(c);
        }
    }
    output
}

/// CSV records: line breaks inside quoted fields stay in their record.
fn csv_records(text: &str) -> Vec<String> {
    let mut records = Vec::new();
    let mut current = String::new();
    let mut quoted = false;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '"' {
            quoted = !quoted;
        }
        if !quoted && (c == '\n' || (c == '\r' && chars.peek() == Some(&'\n'))) {
            if c == '\r' {
                chars.next();
            }
            records.push(std::mem::take(&mut current));
            continue;
        }
        current.push(c);
    }
    if !current.is_empty() {
        records.push(current);
    }
    records
}

/// Whether two answers are the same multiset of solutions (or statements), in `format`.
pub fn same_multiset(format: Format, left: &str, right: &str) -> bool {
    match format {
        Format::Json => {
            let (Ok(left), Ok(right)) = (
                serde_json::from_str::<Value>(left),
                serde_json::from_str::<Value>(right),
            ) else {
                return false;
            };
            if left.get("head") != right.get("head") || left.get("boolean") != right.get("boolean") {
                return false;
            }
            let bindings = |value: &Value| {
                let mut rows: Vec<String> = value
                    .pointer("/results/bindings")
                    .and_then(Value::as_array)
                    .map(|rows| rows.iter().map(|row| canonical(row)).collect())
                    .unwrap_or_default();
                rows.sort();
                rows
            };
            bindings(&left) == bindings(&right)
        }
        Format::Csv | Format::Tsv | Format::NTriples => {
            let records = |text: &str| -> (Option<String>, Vec<String>) {
                let mut records = if format == Format::Csv {
                    csv_records(text)
                } else {
                    text.lines().map(str::to_owned).collect()
                };
                let header = (format != Format::NTriples && !records.is_empty()).then(|| records.remove(0));
                records.sort();
                (header, records)
            };
            records(left) == records(right)
        }
    }
}

/// JSON with object keys sorted, for comparing bindings whatever their key order.
fn canonical(value: &Value) -> String {
    match value {
        Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            let parts: Vec<String> = keys
                .into_iter()
                .map(|key| format!("{}:{}", Value::String(key.clone()), canonical(&map[key])))
                .collect();
            format!("{{{}}}", parts.join(","))
        }
        Value::Array(items) => format!("[{}]", items.iter().map(canonical).collect::<Vec<_>>().join(",")),
        other => other.to_string(),
    }
}

enum Verdict {
    Exact,
    Multiset,
    Differs(String),
}

fn compare_text(format: Format, unordered: bool, expected: &str, actual: &str) -> Verdict {
    if expected == actual {
        Verdict::Exact
    } else if unordered && same_multiset(format, expected, actual) {
        Verdict::Multiset
    } else {
        Verdict::Differs(first_difference(expected, actual))
    }
}

fn first_difference(expected: &str, actual: &str) -> String {
    let position = expected.bytes().zip(actual.bytes()).take_while(|(a, b)| a == b).count();
    let window = |text: &str| {
        let mut start = position.saturating_sub(60);
        while !text.is_char_boundary(start) {
            start -= 1;
        }
        let mut end = (position + 60).min(text.len());
        while !text.is_char_boundary(end) {
            end += 1;
        }
        format!("{:?}", &text[start..end])
    };
    format!(
        "at byte {position}: expected {} got {}",
        window(expected),
        window(actual)
    )
}

fn outcome_value(outcome: &Outcome) -> Value {
    match outcome {
        Outcome::Complete { text, .. } => serde_json::json!({"outcome": "complete", "text": text}),
        Outcome::QueryError(message) => serde_json::json!({"outcome": "query-error", "message": message}),
        Outcome::TimeLimit => serde_json::json!({"outcome": "time-limit"}),
        Outcome::Unavailable(message) => serde_json::json!({"outcome": "unavailable", "message": message}),
    }
}

/// Copies a corpus project to a scratch directory with the modes the Node.js CLI requires (0644 files, 0755 dirs).
pub fn scratch_project(corpus: &Path, name: &str, scratch: &Path) -> Result<PathBuf, String> {
    fn copy(from: &Path, to: &Path) -> std::io::Result<()> {
        fs::create_dir_all(to)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(to, fs::Permissions::from_mode(0o755))?;
        }
        for entry in fs::read_dir(from)? {
            let entry = entry?;
            let target = to.join(entry.file_name());
            if entry.file_type()?.is_dir() {
                copy(&entry.path(), &target)?;
            } else {
                fs::copy(entry.path(), &target)?;
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    fs::set_permissions(&target, fs::Permissions::from_mode(0o644))?;
                }
            }
        }
        Ok(())
    }
    let target = scratch.join(name);
    copy(&corpus.join("projects").join(name), &target).map_err(|error| format!("{name}: {error}"))?;
    fs::canonicalize(&target).map_err(|error| format!("{name}: {error}"))
}

struct Tally {
    text: String,
    known: usize,
    exact: usize,
    multiset: usize,
    failed: usize,
}

impl Tally {
    fn record(&mut self, name: &str, verdict: Verdict) {
        match verdict {
            Verdict::Exact => {
                self.exact += 1;
                let _ = writeln!(self.text, "exact     {name}");
            }
            Verdict::Multiset => {
                self.multiset += 1;
                let _ = writeln!(self.text, "multiset  {name}");
            }
            Verdict::Differs(detail) => {
                self.failed += 1;
                let _ = writeln!(self.text, "DIFFERS   {name}: {detail}");
            }
        }
    }
}

/// Runs the corpus against the goldens in `goldens`, with `worker` as the query worker.
pub fn run(goldens: &Path, worker: &WorkerCommand) -> Report {
    let corpus = corpus_directory();
    let mut tally = Tally {
        text: String::new(),
        known: 0,
        exact: 0,
        multiset: 0,
        failed: 0,
    };
    if let Err(error) = run_cases(&corpus, goldens, worker, &mut tally) {
        tally.failed += 1;
        let _ = writeln!(tally.text, "ERROR     {error}");
    }
    let _ = writeln!(
        tally.text,
        "{} exact, {} as multisets (unordered), {} known divergences, {} differ",
        tally.exact, tally.multiset, tally.known, tally.failed
    );
    Report {
        passed: tally.failed == 0,
        text: tally.text,
        exact: tally.exact,
        multiset: tally.multiset,
        failed: tally.failed,
    }
}

struct Prepared {
    nquads: String,
    default_graph: Vec<String>,
    named_graphs: Vec<String>,
}

fn strings(value: &Value) -> Vec<String> {
    value
        .as_array()
        .map(|items| items.iter().filter_map(Value::as_str).map(str::to_owned).collect())
        .unwrap_or_default()
}

fn run_cases(corpus: &Path, goldens: &Path, worker: &WorkerCommand, tally: &mut Tally) -> Result<(), String> {
    let manifest = read_json(&corpus.join("corpus.json"))?;
    let scratch_root = std::env::temp_dir().join(format!("erden-query-harness-{}", std::process::id()));
    let _ = fs::remove_dir_all(&scratch_root);
    fs::create_dir_all(&scratch_root).map_err(|error| error.to_string())?;
    let result = (|| {
        let mut projects = std::collections::HashMap::new();
        for name in manifest.get("projects").and_then(Value::as_array).into_iter().flatten() {
            let name = name.as_str().unwrap_or_default();
            let root = scratch_project(corpus, name, &scratch_root)?;
            // A large dataset's golden is its SHA-256 (scripts/capture.mjs).
            let digest_file = goldens.join("projects").join(format!("{name}.nq.sha256"));
            let golden_digest = fs::read_to_string(&digest_file).ok().map(|text| text.trim().to_owned());
            let mut golden_nquads = match golden_digest {
                Some(_) => String::new(),
                None => fs::read_to_string(goldens.join("projects").join(format!("{name}.nq")))
                    .map_err(|error| format!("{name}.nq: {error}"))?,
            };
            let golden = read_json(&goldens.join("projects").join(format!("{name}.json")))?;
            match prepare_asserted(&root) {
                Err(refusal) => tally.record(
                    &format!("dataset {name}"),
                    Verdict::Differs(format!("refused: {refusal}")),
                ),
                Ok(prepared) => {
                    let dataset = &prepared.dataset;
                    let mut verdict = match &golden_digest {
                        Some(expected) => {
                            let actual = crate::engine::seed_hex(&dataset.nquads);
                            if *expected == actual {
                                // Only the digest is kept, so the native bytes, which have it, stand in for the golden.
                                golden_nquads = dataset.nquads.clone();
                                Verdict::Exact
                            } else {
                                Verdict::Differs(format!("SHA-256 expected {expected} got {actual}"))
                            }
                        }
                        None => compare_text(Format::NTriples, false, &golden_nquads, &dataset.nquads),
                    };
                    let fields = [
                        ("defaultGraph", serde_json::json!(dataset.default_graph)),
                        ("namedGraphs", serde_json::json!(dataset.named_graphs)),
                        ("sourceGraphs", serde_json::json!(dataset.source_graphs)),
                        ("declared", serde_json::json!(dataset.declared)),
                        ("canonicalIri", serde_json::json!(prepared.canonical_iri)),
                        ("manifestFile", serde_json::json!(prepared.manifest_file)),
                    ];
                    for (key, value) in fields {
                        if matches!(verdict, Verdict::Exact) && golden.get(key) != Some(&value) {
                            verdict = Verdict::Differs(format!("{key}: expected {} got {value}", golden[key]));
                        }
                    }
                    tally.record(&format!("dataset {name}"), verdict);
                }
            }
            // The goldens' dataset drives the query cases, so an assembly difference does not hide engine results.
            projects.insert(
                name.to_owned(),
                Prepared {
                    nquads: golden_nquads,
                    default_graph: strings(&golden["defaultGraph"]),
                    named_graphs: strings(&golden["namedGraphs"]),
                },
            );
        }

        for case in manifest.get("cli").and_then(Value::as_array).into_iter().flatten() {
            let name = string(case, "name");
            let project = projects
                .get(string(case, "project"))
                .ok_or_else(|| format!("{name}: unknown project"))?;
            let text = query_text(corpus, case)?;
            let unordered = string(case, "order") == "unordered";
            for output in case.get("outputs").and_then(Value::as_array).into_iter().flatten() {
                let output = output.as_str().unwrap_or_default();
                let label = format!("cli {name} --{output}");
                let golden = read_json(&goldens.join("cli").join(format!("{name}.{output}.json")))?;
                let format = match output {
                    "sparql-json" => Format::Json,
                    "csv" => Format::Csv,
                    "tsv" => Format::Tsv,
                    "json" => Format::NTriples,
                    _ => return Err(format!("{label}: unknown output")),
                };
                let query = Query {
                    text: text.clone(),
                    default_graph: project.default_graph.clone(),
                    named_graphs: project.named_graphs.clone(),
                    format,
                };
                let outcome = run_batch(worker, &project.nquads, std::slice::from_ref(&query), 60_000).remove(0);
                let stdout = string(&golden, "stdout");
                let verdict = match (&outcome, golden.get("exit").and_then(Value::as_i64)) {
                    (Outcome::Complete { text, .. }, Some(0)) => match output {
                        "sparql-json" => {
                            let mut native = terminal_safe_json(text);
                            if !text.ends_with('\n') {
                                native.push('\n');
                            }
                            // Ordering is compared on the engine's text; the transform only escapes characters.
                            compare_text(format, unordered, stdout, &native)
                        }
                        "json" => {
                            let envelope: Value = serde_json::from_str(stdout).map_err(|error| error.to_string())?;
                            compare_text(format, unordered, string(&envelope["result"], "ntriples"), text)
                        }
                        _ => compare_text(format, unordered, stdout, text),
                    },
                    (outcome, exit) => Verdict::Differs(format!("native {outcome:?}, Node.js exit {exit:?}")),
                };
                tally.record(&label, verdict);
            }
        }

        for case in manifest.get("engine").and_then(Value::as_array).into_iter().flatten() {
            let name = string(case, "name");
            let golden = read_json(&goldens.join("engine").join(format!("{name}.json")))?;
            let (nquads, default_graph, named_graphs) =
                if let Some(project) = case.get("project").and_then(Value::as_str) {
                    let project = projects
                        .get(project)
                        .ok_or_else(|| format!("{name}: unknown project"))?;
                    (
                        project.nquads.clone(),
                        project.default_graph.clone(),
                        project.named_graphs.clone(),
                    )
                } else {
                    let file = string(case, "dataset");
                    let nquads = fs::read_to_string(corpus.join(file)).map_err(|error| format!("{file}: {error}"))?;
                    (nquads, strings(&case["defaultGraph"]), strings(&case["namedGraphs"]))
                };
            let specs = case
                .get("queries")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            let mut queries = Vec::new();
            for spec in &specs {
                queries.push(Query {
                    text: query_text(corpus, spec)?,
                    default_graph: default_graph.clone(),
                    named_graphs: named_graphs.clone(),
                    format: Format::from_name(string(spec, "format")).ok_or_else(|| format!("{name}: format"))?,
                });
            }
            let milliseconds = case.get("milliseconds").and_then(Value::as_u64).unwrap_or(60_000);
            // A known divergence is reported, not failed: the corpus keeps it so a change on either side shows.
            let known = case.get("known").and_then(Value::as_str);
            let outcomes = run_batch(worker, &nquads, &queries, milliseconds);
            let expected = golden
                .get("results")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            if expected.len() != outcomes.len() {
                tally.record(
                    &format!("engine {name}"),
                    Verdict::Differs(format!("{} results, expected {}", outcomes.len(), expected.len())),
                );
                continue;
            }
            for (index, ((outcome, expected), spec)) in outcomes.iter().zip(&expected).zip(&specs).enumerate() {
                let label = format!("engine {name} #{index}");
                let actual = outcome_value(outcome);
                let verdict = match (outcome, string(expected, "outcome")) {
                    (Outcome::Complete { text, .. }, "complete") => compare_text(
                        queries[index].format,
                        string(spec, "order") == "unordered",
                        string(expected, "text"),
                        text,
                    ),
                    _ if actual == *expected => Verdict::Exact,
                    _ => Verdict::Differs(format!("expected {expected} got {actual}")),
                };
                match (known, verdict) {
                    (Some(reason), Verdict::Differs(detail)) => {
                        tally.known += 1;
                        let _ = writeln!(tally.text, "known     {label}: {reason}: {detail}");
                    }
                    (_, verdict) => tally.record(&label, verdict),
                }
            }
        }
        Ok(())
    })();
    let _ = fs::remove_dir_all(&scratch_root);
    result
}
