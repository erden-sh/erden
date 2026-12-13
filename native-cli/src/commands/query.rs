//! `erden query`: `runQueryCommand` in apps/cli/src/query.ts. The front answers a local query of a project
//! (`runLocalQueryCommand` of apps/cli/src/local-query.ts) with `--file` or `--questions`, where native-query reads the
//! project and the reasoner is the pinned one (linux x64, glibc; src/commands/query/local.rs). A query of a registry
//! release, `--stdin`, `--config`, every usage error, and whatever native-query refuses are the Node.js CLI's.

use super::{Invocation, Outcome};

#[cfg(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu"))]
mod local;

pub const NAMES: &[&str] = &["query"];

/// Where the query comes from.
#[cfg_attr(
    not(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu")),
    allow(dead_code)
)]
#[derive(Debug, PartialEq, Eq)]
pub enum Source {
    File(String),
    /// `--questions` and the ids or paths after it.
    Questions(Vec<String>),
}

/// `LocalQueryOutput`.
#[cfg_attr(
    not(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu")),
    allow(dead_code)
)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Output {
    Table,
    Json,
    SparqlJson,
    Csv,
    Tsv,
}

/// `LocalQueryArguments` the front answers: no `--config`, no `--stdin`.
#[cfg_attr(
    not(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu")),
    allow(dead_code)
)]
#[derive(Debug, PartialEq, Eq)]
pub struct LocalArguments {
    pub project: Option<String>,
    pub source: Source,
    /// `Some(true)` for `--regime entailed`, `Some(false)` for `asserted`.
    pub entailed: Option<bool>,
    pub output: Output,
    pub timeout_seconds: u64,
    pub allow_incomplete: bool,
    pub registry_compatible: bool,
}

pub fn run(invocation: &Invocation) -> Outcome {
    let Some(arguments) = local_arguments(invocation.rest) else {
        return Outcome::HandOff;
    };
    native(&arguments).map_or(Outcome::HandOff, Outcome::Answered)
}

#[cfg(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu"))]
fn native(arguments: &LocalArguments) -> Option<super::Answer> {
    local::run(arguments)
}

#[cfg(not(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu")))]
fn native(_arguments: &LocalArguments) -> Option<super::Answer> {
    None
}

/// `QUERY_VALUE_FLAGS` of query.ts.
const QUERY_VALUE_FLAGS: [&str; 5] = ["--file", "--registry", "--config", "--regime", "--timeout"];

/// Whether `queriesRegistryRelease` could take the arguments as a registry query: the first positional argument holds
/// an `@` (a scoped alias, or `<alias-or-IRI>@<version>`). Stricter than the CLI, which also reads the identifier: a
/// project directory with an `@` in its name goes to the CLI too.
fn may_query_a_registry_release(rest: &[String]) -> bool {
    let mut index = 0;
    while index < rest.len() {
        let argument = rest[index].as_str();
        if QUERY_VALUE_FLAGS.contains(&argument) {
            index += 1;
        } else if !argument.starts_with('-') {
            return argument.contains('@');
        }
        index += 1;
    }
    false
}

/// `parseLocalQueryArguments`, or None where the CLI reports a usage error or the front leaves the arguments to it.
pub fn local_arguments(rest: &[String]) -> Option<LocalArguments> {
    const VALUE_FLAGS: [&str; 4] = ["--file", "--config", "--regime", "--timeout"];
    const SWITCHES: [&str; 9] = [
        "--stdin",
        "--offline",
        "--allow-incomplete",
        "--registry-compatible",
        "--questions",
        "--json",
        "--sparql-json",
        "--csv",
        "--tsv",
    ];
    if may_query_a_registry_release(rest) {
        return None;
    }
    let mut positional: Vec<&str> = Vec::new();
    let mut selection: Vec<String> = Vec::new();
    let mut values: Vec<(&str, &str)> = Vec::new();
    let mut seen: Vec<&str> = Vec::new();
    let mut selecting = false;
    let mut index = 0;
    while index < rest.len() {
        let argument = rest[index].as_str();
        if selecting && !argument.starts_with('-') {
            selection.push(argument.to_owned());
            index += 1;
            continue;
        }
        selecting = argument == "--questions";
        if VALUE_FLAGS.contains(&argument) || SWITCHES.contains(&argument) {
            if seen.contains(&argument) {
                return None;
            }
            seen.push(argument);
        }
        if VALUE_FLAGS.contains(&argument) {
            let value = rest.get(index + 1)?.as_str();
            if value.starts_with('-') {
                return None;
            }
            values.push((argument, value));
            index += 1;
        } else if argument.starts_with('-') && !SWITCHES.contains(&argument) {
            // `--registry` and unknown flags: usage errors.
            return None;
        } else if !argument.starts_with('-') {
            positional.push(argument);
        }
        index += 1;
    }
    let value = |flag: &str| values.iter().find(|(name, _)| *name == flag).map(|(_, value)| *value);
    if positional.len() > 1 || value("--config").is_some() || seen.contains(&"--stdin") {
        // A usage error, or what the front leaves to the CLI (`--config`, standard input).
        return None;
    }
    let file = value("--file");
    let questions = seen.contains(&"--questions");
    if usize::from(file.is_some()) + usize::from(questions) != 1 {
        return None;
    }
    let outputs: Vec<&str> =
        ["--json", "--sparql-json", "--csv", "--tsv"].into_iter().filter(|flag| seen.contains(flag)).collect();
    if outputs.len() > 1 {
        return None;
    }
    if questions && (outputs.iter().any(|flag| *flag != "--json") || seen.contains(&"--registry-compatible")) {
        return None;
    }
    let entailed = match value("--regime") {
        None => None,
        Some("asserted") => Some(false),
        Some("entailed") => Some(true),
        Some(_) => return None,
    };
    let timeout = value("--timeout").unwrap_or("60");
    // `/^[1-9][0-9]{0,5}$/u`
    if !(1..=6).contains(&timeout.len())
        || !timeout.bytes().all(|byte| byte.is_ascii_digit())
        || timeout.starts_with('0')
    {
        return None;
    }
    let timeout_seconds = match value("--timeout") {
        None => crate::generated::query::DEFAULT_LOCAL_QUERY_TIMEOUT_SECONDS,
        Some(timeout) => timeout.parse().ok()?,
    };
    let output = match outputs.first().copied() {
        None => Output::Table,
        Some("--json") => Output::Json,
        Some("--sparql-json") => Output::SparqlJson,
        Some("--csv") => Output::Csv,
        _ => Output::Tsv,
    };
    Some(LocalArguments {
        project: positional.first().map(|project| (*project).to_owned()),
        source: match file {
            Some(file) => Source::File(file.to_owned()),
            None => Source::Questions(selection),
        },
        entailed,
        output,
        timeout_seconds,
        allow_incomplete: seen.contains(&"--allow-incomplete"),
        registry_compatible: seen.contains(&"--registry-compatible"),
    })
}

#[cfg(test)]
mod tests {
    use super::{LocalArguments, Output, Source, local_arguments};

    fn parse(arguments: &[&str]) -> Option<LocalArguments> {
        local_arguments(&arguments.iter().map(|argument| (*argument).to_owned()).collect::<Vec<_>>())
    }

    #[test]
    fn reads_the_arguments_as_the_cli_does() {
        let parsed = parse(&["dir", "--file", "q.rq", "--csv", "--regime", "asserted", "--timeout", "5"]).unwrap();
        assert_eq!(parsed.project.as_deref(), Some("dir"));
        assert_eq!(parsed.source, Source::File("q.rq".into()));
        assert_eq!((parsed.output, parsed.entailed, parsed.timeout_seconds), (Output::Csv, Some(false), 5));
        let parsed = parse(&["--questions", "a.rq", "root:x", "--json", "--offline"]).unwrap();
        assert_eq!(parsed.source, Source::Questions(vec!["a.rq".into(), "root:x".into()]));
        assert_eq!(parsed.project, None);
        // A positional after another flag is the project, not a selection.
        let parsed = parse(&["--questions", "--json", "dir"]).unwrap();
        assert_eq!((parsed.project.as_deref(), parsed.source), (Some("dir"), Source::Questions(Vec::new())));
        for usage in [
            &["--file", "q.rq", "--file", "r.rq"][..],
            &["--file", "q.rq", "--questions"],
            &[],
            &["--file", "q.rq", "--csv", "--tsv"],
            &["--questions", "--csv"],
            &["--questions", "--registry-compatible"],
            &["--file", "q.rq", "--regime", "both"],
            &["--file", "q.rq", "--timeout", "0"],
            &["--file", "q.rq", "--timeout", "1000000"],
            &["--file", "q.rq", "--timeout", "-1"],
            &["--file", "-q.rq"],
            &["--file", "q.rq", "--registry", "https://example.invalid"],
            &["--file", "q.rq", "--unknown"],
            &["a", "b", "--file", "q.rq"],
            // Left to the CLI: standard input, --config, a registry release.
            &["--stdin"],
            &["--file", "q.rq", "--config", "erden.config.json"],
            &["@example/x@1.0.0", "--file", "q.rq"],
        ] {
            assert_eq!(parse(usage), None, "{usage:?}");
        }
    }
}
