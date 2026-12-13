//! `erden query [project-dir] --file <path>` and `--questions`, answered with native-query where the CLI would answer
//! the same: the project native-query reads (and the state inspection the native gate's check runs first,
//! src/inspect.rs), the pinned reasoner (the CLI inspects it before every local query), and the entailment cache's
//! answer where the regime is entailed. Anything else is the Node.js CLI's: a reasoner setting in the environment, no
//! cache directory, a project or dataset native-query refuses, a cache miss (the CLI reasons), an answer native-query
//! does not render, a failure the recovery catalog lacks.
//!
//! The query runs in the front's own executable as native-query's worker (src/main.rs serves it).

use std::path::Path;

use erden_query::dataset::entailment::{
    DEFAULT_REASONER_LIMITS, QueryOptions, ReasonerPin, Regime, default_cache_directory,
};
use erden_query::guarded::read_regular_file;
use erden_query::local::{self, LocalQueryOptions};
use erden_query::questions::{CommandOutput, QuestionsOptions, run_questions};
use erden_query::worker::WorkerCommand;

use super::{LocalArguments, Output, Source};
use crate::commands::Answer;
use crate::contracts::recovery::{Failure, write_failure};
use crate::generated::query::{
    MAXIMUM_LOCAL_QUERY_BYTES, REASONER_CALCULUS_SHA256, REASONER_VERSION,
};
use crate::{engines, inspect, paths};

/// Settings the front leaves to the CLI: the reasoner limits (`ERDEN_REASONER_MAX_*`, part of the cache key and
/// refused by the CLI when invalid) and a source-built reasoner (`ERDEN_REASONER_BIN`).
fn reasoner_settings_present() -> bool {
    std::env::vars_os().any(|(name, _)| name.as_encoded_bytes().starts_with(b"ERDEN_REASONER_"))
}

/// `defaultEntailmentCacheDirectory(process.env, process.platform, homedir())`, where `homedir()` is `HOME` when it is
/// set; without `HOME` (Node.js then reads the password database) the front leaves the query to the CLI.
fn cache_directory() -> Option<std::path::PathBuf> {
    let environment = |name: &str| std::env::var(name).ok();
    let home = std::env::var("HOME").ok();
    if home.is_none() && environment("XDG_CACHE_HOME").is_none_or(|xdg| !xdg.starts_with('/')) {
        return None;
    }
    default_cache_directory(environment, home.as_deref())
}

/// The project root, when the CLI's project-state inspection takes the project as the native gate's does, and the
/// engine verification records to keep once the front answers, when the CLI's toolchain inspection (before any local
/// query) passes ([`engines::toolchain`]).
fn project_root(from: &str) -> Option<(String, engines::Records)> {
    let (project, toolchain) = std::thread::scope(|scope| {
        let toolchain = scope.spawn(engines::toolchain);
        (inspect::native_gate_project(from, None), toolchain.join().ok().flatten())
    });
    let records = toolchain?;
    Some((project?.root, records))
}

fn answer(output: CommandOutput) -> Answer {
    Answer {
        stdout: output.stdout.into_bytes(),
        stderr: output.stderr.into_bytes(),
        code: output.exit,
        check_path: None,
    }
}

/// `failLocal`: what the CLI wrote before the failure, then `writeCliFailure`'s lines; None where the catalog decides
/// nothing.
fn failure(failure: &local::Failure) -> Option<Answer> {
    let lines = write_failure(&Failure {
        command: "query",
        json: false,
        code: failure.code,
        message: &failure.message,
        exit_code: failure.exit,
        rendered: &failure.rendered,
        ..Failure::default()
    })?;
    let mut stderr = failure.stderr.clone().into_bytes();
    stderr.extend(lines);
    Some(Answer { stdout: Vec::new(), stderr, code: failure.exit, check_path: None })
}

fn rendered(result: local::Answer) -> Option<Answer> {
    match result {
        local::Answer::Output(output) => Some(answer(output)),
        local::Answer::Failure(failed) => failure(&failed),
    }
}

pub fn run(arguments: &LocalArguments) -> Option<Answer> {
    if reasoner_settings_present() {
        return None;
    }
    let cwd = std::env::current_dir().ok()?.to_str()?.to_owned();
    let from = match &arguments.project {
        Some(project) => paths::resolve(&cwd, project),
        None => cwd.clone(),
    };
    let dataset = QueryOptions {
        regime: arguments.entailed.map(|entailed| if entailed { Regime::Entailed } else { Regime::Asserted }),
        reasoner: ReasonerPin { version: REASONER_VERSION.into(), sha256: REASONER_CALCULUS_SHA256.into() },
        limits: DEFAULT_REASONER_LIMITS,
        cache_directory: cache_directory(),
        locator_alias: None,
    };
    let worker = WorkerCommand::current_exe().ok()?;
    match &arguments.source {
        Source::Questions(selection) => {
            let (root, records) = project_root(&from)?;
            let command = QuestionsOptions {
                selection,
                cwd: &cwd,
                json: arguments.output == Output::Json,
                timeout_seconds: arguments.timeout_seconds,
                allow_incomplete: arguments.allow_incomplete,
            };
            let answered = run_questions(Path::new(&root), &dataset, &command, &worker).ok().map(answer)?;
            // The front answers: only now may the engine verification records be written (src/engines.rs).
            crate::commands::install::common::commit(Some(records));
            Some(answered)
        }
        Source::File(file) => {
            let options = LocalQueryOptions {
                output: match arguments.output {
                    Output::Table => local::Output::Table,
                    Output::Json => local::Output::Json,
                    Output::SparqlJson => local::Output::SparqlJson,
                    Output::Csv => local::Output::Csv,
                    Output::Tsv => local::Output::Tsv,
                },
                timeout_seconds: arguments.timeout_seconds,
                allow_incomplete: arguments.allow_incomplete,
                registry_compatible: arguments.registry_compatible,
            };
            // `runtime.readFile(resolve(cwd, path), MAXIMUM_LOCAL_QUERY_BYTES)`: readCliQueryFile.
            let bytes = match read_regular_file(Path::new(&paths::resolve(&cwd, file)), Some(MAXIMUM_LOCAL_QUERY_BYTES)) {
                Ok(bytes) => bytes,
                Err(_) => {
                    return failure(&local::Failure {
                        stderr: String::new(),
                        code: "CLI_QUERY_FILE_INVALID",
                        message: "Erden query could not complete".into(),
                        rendered: "Erden query could not complete [CLI_QUERY_FILE_INVALID]\n".into(),
                        exit: crate::contracts::exit::OPERATIONAL,
                    });
                }
            };
            let checked = match local::check(&bytes, &options)? {
                Err(refused) => return rendered(refused),
                Ok(checked) => checked,
            };
            let (root, records) = project_root(&from)?;
            let answered = rendered(local::run_query(Path::new(&root), &dataset, &bytes, checked, &options, &worker).ok()?)?;
            crate::commands::install::common::commit(Some(records));
            Some(answered)
        }
    }
}
