//! The differential harness: the corpus in tests/corpus, run natively and compared with the goldens the Node.js CLI
//! produced (scripts/capture.mjs writes tests/goldens). Not part of the engine's interface.
//!
//! - Datasets: the asserted N-Quads of every corpus project, byte for byte, with their graphs and counts.
//! - CLI cases: `erden query <project> --file <query> --regime asserted` with `--sparql-json`, `--csv`, `--tsv`, or
//!   `--json` (for graph queries, whose N-Triples it holds): standard output against the native answer.
//! - Engine cases: batches through `runLocalQueries` (timeouts, traps, errors, entropy across queries) against
//!   [`crate::worker::run_batch`].
//!
//! A case is compared byte for byte, except an answer whose order SPARQL leaves open (no ORDER BY, or ties under it:
//! the sweep, and the CLI cases with `"order": "unordered"`). Such an answer may come in another order than the
//! golden's (native-query/DIVERGENCES.md 1), so it is compared by [`canonical`] form: the same header and the same
//! multiset of rows. One that matches only so is reported as `reordered`, which passes.

use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

use serde_json::Value;
use sha2::Digest as _;

use crate::dataset::project::prepare_asserted;
use crate::engine::{Format, Outcome, Query};
use crate::worker::{WorkerCommand, run_batch};

pub struct Report {
    pub passed: bool,
    pub text: String,
    pub exact: usize,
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

enum Verdict {
    Exact,
    /// The same answer in another order: an unordered answer whose canonical form matches.
    Reordered,
    Differs(String),
}

/// A JSON container while `json_parts` scans a document.
struct Frame {
    object: bool,
    /// The keys seen so far in an object, decoded.
    keys: std::collections::HashSet<String>,
    /// The key whose value comes next, in an object.
    key: Option<String>,
    /// Whether the next string in an object is a key.
    expect_key: bool,
    /// Whether this is the top-level object's `results` object.
    results: bool,
}

/// The parts of SPARQL JSON results as raw text: the fixed parts (everything up to the `[` of `results.bindings`, the
/// whitespace around each binding, and everything from the `]` on) and each binding's text. None unless `text` is one
/// JSON document whose top-level object has exactly one `results.bindings` array, and no object repeats a key.
fn json_parts(text: &str) -> Option<(Vec<&str>, Vec<&str>)> {
    serde_json::from_str::<Value>(text).ok()?;
    let bytes = text.as_bytes();
    let mut stack: Vec<Frame> = Vec::new();
    // The `[` of the bindings array, the depth inside it, the commas at that depth and the `]`.
    let mut open: Option<usize> = None;
    let mut depth = 0;
    let mut commas = Vec::new();
    let mut close: Option<usize> = None;
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'"' => {
                let mut end = index + 1;
                while bytes[end] != b'"' {
                    end += if bytes[end] == b'\\' { 2 } else { 1 };
                }
                if let Some(top) = stack.last_mut()
                    && top.object
                    && top.expect_key
                {
                    let key: String = serde_json::from_str(&text[index..=end]).ok()?;
                    if !top.keys.insert(key.clone()) {
                        return None;
                    }
                    top.key = Some(key);
                    top.expect_key = false;
                }
                index = end;
            }
            character @ (b'{' | b'[') => {
                let parent = stack.last();
                let key = parent.and_then(|frame| frame.key.as_deref());
                let results = character == b'{'
                    && stack.len() == 1
                    && parent.is_some_and(|frame| frame.object)
                    && key == Some("results");
                if character == b'['
                    && parent.is_some_and(|frame| frame.results)
                    && key == Some("bindings")
                {
                    if open.is_some() {
                        return None;
                    }
                    open = Some(index);
                    depth = stack.len() + 1;
                }
                stack.push(Frame {
                    object: character == b'{',
                    keys: std::collections::HashSet::new(),
                    key: None,
                    expect_key: character == b'{',
                    results,
                });
            }
            b'}' | b']' => {
                if open.is_some() && close.is_none() && stack.len() == depth {
                    close = Some(index);
                }
                stack.pop();
            }
            b',' => {
                if let Some(top) = stack.last_mut()
                    && top.object
                {
                    top.expect_key = true;
                }
                if open.is_some() && close.is_none() && stack.len() == depth {
                    commas.push(index);
                }
            }
            _ => {}
        }
        index += 1;
    }
    let (open, close) = (open?, close?);
    let space: &[char] = &[' ', '\t', '\n', '\r'];
    let inner = &text[open + 1..close];
    if inner.trim_matches(space).is_empty() {
        return Some((vec![&text[..=open], inner, &text[close..]], Vec::new()));
    }
    let mut fixed = vec![&text[..=open]];
    let mut records = Vec::new();
    let bounds: Vec<usize> = std::iter::once(open)
        .chain(commas)
        .chain(std::iter::once(close))
        .collect();
    for pair in bounds.windows(2) {
        let raw = &text[pair[0] + 1..pair[1]];
        let record = raw.trim_matches(space);
        let start = raw.len() - raw.trim_start_matches(space).len();
        fixed.push(&raw[..start]);
        fixed.push(&raw[start + record.len()..]);
        records.push(record);
    }
    fixed.push(&text[close..]);
    Some((fixed, records))
}

/// The CSV records of `text`, each with its CRLF (the last may have none): split at CRLF outside quoted fields.
fn csv_records(text: &str) -> Vec<&str> {
    let mut records = Vec::new();
    let mut quoted = false;
    let mut start = 0;
    let bytes = text.as_bytes();
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'"' => quoted = !quoted,
            b'\r' if !quoted && bytes.get(index + 1) == Some(&b'\n') => {
                index += 1;
                records.push(&text[start..=index]);
                start = index + 1;
            }
            _ => {}
        }
        index += 1;
    }
    if start < text.len() {
        records.push(&text[start..]);
    }
    records
}

/// The canonical form of an unordered answer: its fixed parts, then its records sorted by their UTF-8 bytes, each part
/// written as its byte length, `:` and its bytes. Only the order of the records is free: a record keeps its terminator
/// and its own bytes, so a missing final line break, another line ending, whitespace, key order or escapes are
/// differences, not a reordering. SPARQL JSON results: the raw text of each binding, and the rest of the document as it
/// is (`json_parts`). CSV and TSV: the header record, then the other records. N-Triples: the lines. Text that does not
/// parse in its format is its own form. scripts/canonical.mjs computes the same form for the digests of large sweep
/// answers.
pub fn canonical(text: &str, format: Format) -> String {
    let (fixed, mut rows): (Vec<&str>, Vec<&str>) = match format {
        Format::Json => match json_parts(text) {
            Some(parts) => parts,
            None => return format!("bytes:{text}"),
        },
        Format::Csv | Format::Tsv => {
            let records: Vec<&str> = if format == Format::Csv {
                csv_records(text)
            } else {
                text.split_inclusive('\n').collect()
            };
            match records.split_first() {
                Some((header, rows)) => (vec![*header], rows.to_vec()),
                None => (vec![""], Vec::new()),
            }
        }
        Format::NTriples => (vec![""], text.split_inclusive('\n').collect()),
    };
    rows.sort_unstable();
    let mut out = String::from("canonical:");
    for part in fixed.iter().chain(&rows) {
        let _ = write!(out, "{}:{part}", part.len());
    }
    out
}

fn sha256_hex(text: &str) -> String {
    sha2::Sha256::digest(text.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// An answer whose order is open: byte for byte, or else by canonical form.
fn compare_unordered(expected: &str, actual: &str, format: Format) -> Verdict {
    match compare_text(expected, actual) {
        Verdict::Differs(detail) => {
            if canonical(expected, format) == canonical(actual, format) {
                Verdict::Reordered
            } else {
                Verdict::Differs(format!("not the same rows in any order; {detail}"))
            }
        }
        verdict => verdict,
    }
}

fn compare_text(expected: &str, actual: &str) -> Verdict {
    if expected == actual {
        Verdict::Exact
    } else {
        Verdict::Differs(first_difference(expected, actual))
    }
}

fn first_difference(expected: &str, actual: &str) -> String {
    let position = expected
        .bytes()
        .zip(actual.bytes())
        .take_while(|(a, b)| a == b)
        .count();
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
        Outcome::QueryError(message) => {
            serde_json::json!({"outcome": "query-error", "message": message})
        }
        Outcome::TimeLimit => serde_json::json!({"outcome": "time-limit"}),
        Outcome::Unavailable(message) => {
            serde_json::json!({"outcome": "unavailable", "message": message})
        }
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
    copy(&corpus.join("projects").join(name), &target)
        .map_err(|error| format!("{name}: {error}"))?;
    fs::canonicalize(&target).map_err(|error| format!("{name}: {error}"))
}

struct Tally {
    text: String,
    known: usize,
    exact: usize,
    reordered: usize,
    failed: usize,
}

impl Tally {
    fn record(&mut self, name: &str, verdict: Verdict) {
        match verdict {
            Verdict::Exact => {
                self.exact += 1;
                let _ = writeln!(self.text, "exact     {name}");
            }
            Verdict::Reordered => {
                self.reordered += 1;
                let _ = writeln!(self.text, "reordered {name}");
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
        reordered: 0,
        failed: 0,
    };
    if let Err(error) = run_cases(&corpus, goldens, worker, &mut tally) {
        tally.failed += 1;
        let _ = writeln!(tally.text, "ERROR     {error}");
    }
    let _ = writeln!(
        tally.text,
        "{} exact, {} reordered, {} known divergences, {} differ",
        tally.exact, tally.reordered, tally.known, tally.failed
    );
    Report {
        passed: tally.failed == 0,
        text: tally.text,
        exact: tally.exact,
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
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

fn run_cases(
    corpus: &Path,
    goldens: &Path,
    worker: &WorkerCommand,
    tally: &mut Tally,
) -> Result<(), String> {
    let manifest = read_json(&corpus.join("corpus.json"))?;
    let scratch_root =
        std::env::temp_dir().join(format!("erden-query-harness-{}", std::process::id()));
    let _ = fs::remove_dir_all(&scratch_root);
    fs::create_dir_all(&scratch_root).map_err(|error| error.to_string())?;
    let result = (|| {
        let mut projects = std::collections::HashMap::new();
        for name in manifest
            .get("projects")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let name = name.as_str().unwrap_or_default();
            let root = scratch_project(corpus, name, &scratch_root)?;
            // A large dataset's golden is its SHA-256 (scripts/capture.mjs).
            let digest_file = goldens.join("projects").join(format!("{name}.nq.sha256"));
            let golden_digest = fs::read_to_string(&digest_file)
                .ok()
                .map(|text| text.trim().to_owned());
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
                                Verdict::Differs(format!(
                                    "SHA-256 expected {expected} got {actual}"
                                ))
                            }
                        }
                        None => compare_text(&golden_nquads, &dataset.nquads),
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
                            verdict = Verdict::Differs(format!(
                                "{key}: expected {} got {value}",
                                golden[key]
                            ));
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

        for case in manifest
            .get("cli")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let name = string(case, "name");
            let project = projects
                .get(string(case, "project"))
                .ok_or_else(|| format!("{name}: unknown project"))?;
            let text = query_text(corpus, case)?;
            let unordered = string(case, "order") == "unordered";
            for output in case
                .get("outputs")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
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
                let outcome = run_batch(
                    worker,
                    &project.nquads,
                    std::slice::from_ref(&query),
                    60_000,
                )
                .remove(0);
                let stdout = string(&golden, "stdout");
                let compare = |expected: &str, actual: &str| {
                    if unordered {
                        compare_unordered(expected, actual, format)
                    } else {
                        compare_text(expected, actual)
                    }
                };
                let verdict = match (&outcome, golden.get("exit").and_then(Value::as_i64)) {
                    (Outcome::Complete { text, .. }, Some(0)) => match output {
                        "sparql-json" => {
                            let mut native = terminal_safe_json(text);
                            if !text.ends_with('\n') {
                                native.push('\n');
                            }
                            // Ordering is compared on the engine's text; the transform only escapes characters.
                            compare(stdout, &native)
                        }
                        "json" => {
                            let envelope: Value =
                                serde_json::from_str(stdout).map_err(|error| error.to_string())?;
                            compare(string(&envelope["result"], "ntriples"), text)
                        }
                        _ => compare(stdout, text),
                    },
                    (outcome, exit) => {
                        Verdict::Differs(format!("native {outcome:?}, Node.js exit {exit:?}"))
                    }
                };
                tally.record(&label, verdict);
            }
        }

        // The sweep: generated queries with no ORDER BY over whole projects, in one batch per project, each compared as
        // an unordered answer.
        for name in manifest
            .get("sweep")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let name = name.as_str().unwrap_or_default();
            let project = projects
                .get(name)
                .ok_or_else(|| format!("sweep {name}: unknown project"))?;
            let golden = read_json(&goldens.join("sweep").join(format!("{name}.json")))?;
            let cases = golden
                .get("cases")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            let mut queries = Vec::new();
            for case in &cases {
                queries.push(Query {
                    text: string(case, "query").to_owned(),
                    default_graph: project.default_graph.clone(),
                    named_graphs: project.named_graphs.clone(),
                    format: Format::from_name(string(case, "format"))
                        .ok_or_else(|| format!("sweep {name}: format"))?,
                });
            }
            let formats: Vec<Format> = queries.iter().map(|query| query.format).collect();
            // The sweep is about answers and their order, not time: a generous budget, so a slow (debug) build under
            // load does not turn an answer into a time limit.
            let outcomes = run_batch(worker, &project.nquads, &queries, 600_000);
            for (index, ((outcome, case), format)) in
                outcomes.iter().zip(&cases).zip(&formats).enumerate()
            {
                let expected = &case["result"];
                let verdict = match (outcome, string(expected, "outcome")) {
                    (Outcome::Complete { text, .. }, "complete") => {
                        match expected.get("canonicalSha256") {
                            // A large answer's golden is the SHA-256 of its canonical form (scripts/capture.mjs).
                            Some(digest) => {
                                let actual = sha256_hex(&canonical(text, *format));
                                if digest.as_str() == Some(actual.as_str()) {
                                    Verdict::Exact
                                } else {
                                    Verdict::Differs(format!(
                                        "canonical SHA-256 {actual}, expected {digest}"
                                    ))
                                }
                            }
                            None => compare_unordered(string(expected, "text"), text, *format),
                        }
                    }
                    _ if outcome_value(outcome) == *expected => Verdict::Exact,
                    _ => Verdict::Differs(format!(
                        "expected {expected} got {}",
                        outcome_value(outcome)
                    )),
                };
                let first_line = string(case, "query")
                    .lines()
                    .nth(2)
                    .unwrap_or_default()
                    .to_owned();
                tally.record(
                    &format!(
                        "sweep {name} #{index} {} {first_line}",
                        string(case, "format")
                    ),
                    verdict,
                );
            }
            if outcomes.len() != cases.len() {
                tally.record(
                    &format!("sweep {name}"),
                    Verdict::Differs(format!(
                        "{} results, expected {}",
                        outcomes.len(),
                        cases.len()
                    )),
                );
            }
        }

        for case in manifest
            .get("engine")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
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
                    let nquads = fs::read_to_string(corpus.join(file))
                        .map_err(|error| format!("{file}: {error}"))?;
                    (
                        nquads,
                        strings(&case["defaultGraph"]),
                        strings(&case["namedGraphs"]),
                    )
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
                    format: Format::from_name(string(spec, "format"))
                        .ok_or_else(|| format!("{name}: format"))?,
                });
            }
            let milliseconds = case
                .get("milliseconds")
                .and_then(Value::as_u64)
                .unwrap_or(60_000);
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
                    Verdict::Differs(format!(
                        "{} results, expected {}",
                        outcomes.len(),
                        expected.len()
                    )),
                );
                continue;
            }
            for (index, (outcome, expected)) in outcomes.iter().zip(&expected).enumerate() {
                let label = format!("engine {name} #{index}");
                let actual = outcome_value(outcome);
                let verdict = match (outcome, string(expected, "outcome")) {
                    (Outcome::Complete { text, .. }, "complete") => {
                        compare_text(string(expected, "text"), text)
                    }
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

#[cfg(test)]
mod tests {
    use super::*;

    fn reordered(expected: &str, actual: &str, format: Format) -> bool {
        matches!(
            compare_unordered(expected, actual, format),
            Verdict::Reordered
        )
    }

    #[test]
    fn an_unordered_answer_matches_in_any_order_and_only_with_the_same_rows() {
        let json = r#"{"head":{"vars":["s","n"]},"results":{"bindings":[{"s":{"type":"uri","value":"a"},"n":{"type":"literal","value":"1"}},{"n":{"type":"literal","value":"2"},"s":{"type":"uri","value":"b"}}]}}"#;
        let swapped = r#"{"head":{"vars":["s","n"]},"results":{"bindings":[{"n":{"type":"literal","value":"2"},"s":{"type":"uri","value":"b"}},{"s":{"type":"uri","value":"a"},"n":{"type":"literal","value":"1"}}]}}"#;
        assert!(reordered(json, swapped, Format::Json));
        assert!(!reordered(
            json,
            &swapped.replace("\"2\"", "\"3\""),
            Format::Json
        ));
        // The head is compared exactly.
        assert!(!reordered(
            json,
            &swapped.replace(r#"["s","n"]"#, r#"["n","s"]"#),
            Format::Json
        ));
        assert!(matches!(
            compare_unordered(json, json, Format::Json),
            Verdict::Exact
        ));

        assert!(reordered(
            "s,n\r\na,1\r\nb,2\r\n",
            "s,n\r\nb,2\r\na,1\r\n",
            Format::Csv
        ));
        // A quoted field may hold a line break; it stays in its record.
        assert!(reordered(
            "s\r\n\"x\r\ny\"\r\nz\r\n",
            "s\r\nz\r\n\"x\r\ny\"\r\n",
            Format::Csv
        ));
        assert!(!reordered(
            "s,n\r\na,1\r\nb,2\r\n",
            "s,n\r\na,1\r\na,1\r\n",
            Format::Csv
        ));
        // The header is not a row.
        assert!(!reordered(
            "s\r\na\r\nb\r\n",
            "a\r\ns\r\nb\r\n",
            Format::Csv
        ));
        assert!(reordered("?s\n<a>\n<b>\n", "?s\n<b>\n<a>\n", Format::Tsv));
        assert!(reordered(
            "<a> <p> <b> .\n<b> <p> <c> .\n",
            "<b> <p> <c> .\n<a> <p> <b> .\n",
            Format::NTriples
        ));
        assert!(!reordered(
            "<a> <p> <b> .\n",
            "<a> <p> <c> .\n",
            Format::NTriples
        ));
        // A record keeps its terminator: a missing final line break or another line ending is not a reordering.
        assert!(!reordered("?s\n<a>\n<b>\n", "?s\n<b>\n<a>", Format::Tsv));
        assert!(!reordered("s\r\na\r\nb\r\n", "s\r\nb\r\na", Format::Csv));
        assert!(!reordered(
            "<a> <p> <b> .\n<b> <p> <c> .\n",
            "<b> <p> <c> .\n<a> <p> <b> .",
            Format::NTriples
        ));
        assert!(!reordered(
            "?s\n<a>\n<b>\n",
            "?s\r\n<b>\r\n<a>\r\n",
            Format::Tsv
        ));
        assert!(!reordered(json, &format!("{swapped}\n"), Format::Json));
        // Only the order of the bindings is free: key order, whitespace and escapes are compared byte for byte, even
        // with a single binding, and a repeated key fails closed.
        let one = r#"{"head":{"vars":["s"]},"results":{"bindings":[{"s":{"type":"literal","value":"é"}}]}}"#;
        assert!(!reordered(one, &one.replace('é', "\\u00e9"), Format::Json));
        assert!(!reordered(
            one,
            &one.replace(r#""type":"literal","#, r#""type": "literal","#),
            Format::Json
        ));
        assert!(!reordered(
            one,
            &one.replace(
                r#"{"type":"literal","value":"é"}"#,
                r#"{"value":"é","type":"literal"}"#
            ),
            Format::Json
        ));
        assert!(!reordered(
            one,
            &one.replace(r#"{"head""#, r#"{ "head""#),
            Format::Json
        ));
        let repeated = r#"{"head":{"vars":["s"]},"results":{"bindings":[{"s":{"type":"uri","value":"a","value":"b"}},{"s":{"type":"uri","value":"c"}}]}}"#;
        let repeated_swapped = r#"{"head":{"vars":["s"]},"results":{"bindings":[{"s":{"type":"uri","value":"c"}},{"s":{"type":"uri","value":"a","value":"b"}}]}}"#;
        assert!(canonical(repeated, Format::Json).starts_with("bytes:"));
        assert!(!reordered(repeated, repeated_swapped, Format::Json));
        // Pretty-printed results, and a binding holding a comma, a bracket and a quote.
        let pretty = |bindings: &[&str]| {
            format!(
                "{{\n  \"head\": {{\"vars\": [\"s\"]}},\n  \"results\": {{\"bindings\": [\n    {}\n  ]}}\n}}\n",
                bindings.join(",\n    ")
            )
        };
        let (a, b) = (
            r#"{"s":{"type":"uri","value":"a"}}"#,
            r#"{"s":{"type":"literal","value":"x, ] \" ["}}"#,
        );
        assert!(reordered(&pretty(&[a, b]), &pretty(&[b, a]), Format::Json));
        assert!(!reordered(&pretty(&[a, b]), &pretty(&[b, b]), Format::Json));
    }
}
