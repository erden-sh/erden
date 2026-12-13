//! `erden query --questions` against the Node.js CLI's goldens (scripts/capture.mjs): with the entailment cache the
//! CLI's cold run left, the native command prints the same standard output and error and exits the same way. A case
//! the native slice cannot answer (no cache entry while it needs reasoning) must be refused, never answered.

use std::fs;
use std::path::{Path, PathBuf};

use erden_query::dataset::entailment::{
    DEFAULT_REASONER_LIMITS, QueryOptions, ReasonerPin, Regime,
};
use erden_query::harness::scratch_project;
use erden_query::questions::{QuestionsOptions, run_questions};
use erden_query::worker::{WORKER_ARGUMENT, WorkerCommand};
use serde_json::Value;

fn crate_path(relative: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join(relative)
}

fn read_json(path: &Path) -> Value {
    serde_json::from_str(
        &fs::read_to_string(path).unwrap_or_else(|error| panic!("{}: {error}", path.display())),
    )
    .unwrap()
}

#[test]
fn questions_answer_as_the_node_cli() {
    let worker = WorkerCommand {
        program: env!("CARGO_BIN_EXE_erden-query-harness").into(),
        args: vec![WORKER_ARGUMENT.into()],
    };
    let corpus = read_json(&crate_path("tests/corpus/corpus.json"));
    let toolchain = read_json(&crate_path("tests/goldens/entailment/toolchain.json"));
    let reasoner = ReasonerPin {
        version: toolchain["reasoner"]["version"]
            .as_str()
            .unwrap()
            .to_owned(),
        sha256: toolchain["reasoner"]["sha256"].as_str().unwrap().to_owned(),
    };
    let scratch =
        std::env::temp_dir().join(format!("erden-query-questions-test-{}", std::process::id()));
    let _ = fs::remove_dir_all(&scratch);
    let mut failures = Vec::new();
    let mut answered = 0;
    for case in corpus["questions"].as_array().unwrap() {
        let name = case["name"].as_str().unwrap();
        let golden = read_json(&crate_path(&format!("tests/goldens/questions/{name}.json")));
        let root = scratch_project(
            &crate_path("tests/corpus"),
            case["project"].as_str().unwrap(),
            &scratch.join(name),
        )
        .unwrap();
        let cache = scratch.join(name).join("cache");
        fs::create_dir_all(&cache).unwrap();
        for (file, text) in golden["cacheFiles"].as_object().unwrap() {
            fs::write(cache.join(file), text.as_str().unwrap()).unwrap();
        }
        let args: Vec<&str> = case["args"]
            .as_array()
            .unwrap()
            .iter()
            .map(|arg| arg.as_str().unwrap())
            .collect();
        let regime =
            args.iter()
                .position(|arg| *arg == "--regime")
                .map(|index| match args[index + 1] {
                    "asserted" => Regime::Asserted,
                    _ => Regime::Entailed,
                });
        let selection: Vec<String> = case
            .get("selection")
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .map(|item| item.as_str().unwrap().to_owned())
                    .collect()
            })
            .unwrap_or_default();
        let root_text = root.to_str().unwrap().to_owned();
        let dataset = QueryOptions {
            regime,
            reasoner: reasoner.clone(),
            limits: DEFAULT_REASONER_LIMITS,
            cache_directory: Some(cache),
            locator_alias: Some((
                root_text.clone(),
                golden["root"].as_str().unwrap().to_owned(),
            )),
        };
        let command = QuestionsOptions {
            selection: &selection,
            cwd: &root_text,
            json: args.contains(&"--json"),
            timeout_seconds: args
                .iter()
                .position(|arg| *arg == "--timeout")
                .map_or(60, |index| args[index + 1].parse().unwrap()),
            allow_incomplete: args.contains(&"--allow-incomplete"),
        };
        let warm = &golden["warm"];
        match run_questions(&root, &dataset, &command, &worker) {
            Err(refusal) => failures.push(format!("{name}: refused: {refusal:?}")),
            Ok(output) => {
                let expected = (
                    warm["stdout"].as_str().unwrap_or(""),
                    warm["stderr"].as_str().unwrap_or(""),
                    warm["exit"].as_i64().unwrap_or(-1),
                );
                if (
                    output.stdout.as_str(),
                    output.stderr.as_str(),
                    i64::from(output.exit),
                ) == expected
                {
                    answered += 1;
                } else {
                    failures.push(format!(
                        "{name}:\n--- expected (exit {}) ---\n{}{}\n--- got (exit {}) ---\n{}{}",
                        expected.2,
                        expected.0,
                        expected.1,
                        output.exit,
                        output.stdout,
                        output.stderr
                    ));
                }
            }
        }
    }
    let _ = fs::remove_dir_all(&scratch);
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    assert!(answered > 0);
}

/// Expected results are read as the Node.js CLI's `readCliQueryFile` reads them: through a symbolic link or from a
/// FIFO they cannot be read (and a FIFO is never waited on), whatever they would hold.
#[cfg(unix)]
#[test]
fn expected_results_through_a_link_or_a_fifo_cannot_be_read() {
    let worker = WorkerCommand {
        program: env!("CARGO_BIN_EXE_erden-query-harness").into(),
        args: vec![WORKER_ARGUMENT.into()],
    };
    let toolchain = read_json(&crate_path("tests/goldens/entailment/toolchain.json"));
    let reasoner = ReasonerPin {
        version: toolchain["reasoner"]["version"]
            .as_str()
            .unwrap()
            .to_owned(),
        sha256: toolchain["reasoner"]["sha256"].as_str().unwrap().to_owned(),
    };
    let scratch = std::env::temp_dir().join(format!(
        "erden-query-questions-guarded-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&scratch);
    let expected = "questions/expected/names.srj";
    for kind in ["regular", "link", "fifo"] {
        let root = scratch_project(
            &crate_path("tests/corpus"),
            "questions",
            &scratch.join(kind),
        )
        .unwrap();
        let file = root.join(expected);
        match kind {
            "link" => {
                let target = root.join("names-target.srj");
                fs::rename(&file, &target).unwrap();
                std::os::unix::fs::symlink(&target, &file).unwrap();
            }
            "fifo" => {
                fs::remove_file(&file).unwrap();
                let name = std::ffi::CString::new(file.to_str().unwrap()).unwrap();
                assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
            }
            _ => {}
        }
        let root_text = root.to_str().unwrap().to_owned();
        let selection = vec!["questions/c-results-json.rq".to_owned()];
        let dataset = QueryOptions {
            regime: Some(Regime::Asserted),
            reasoner: reasoner.clone(),
            limits: DEFAULT_REASONER_LIMITS,
            cache_directory: None,
            locator_alias: None,
        };
        let command = QuestionsOptions {
            selection: &selection,
            cwd: &root_text,
            json: false,
            timeout_seconds: 60,
            allow_incomplete: true,
        };
        let output = run_questions(&root, &dataset, &command, &worker).unwrap();
        let unreadable = output
            .stdout
            .contains("expected results file expected/names.srj could not be read");
        assert_eq!(unreadable, kind != "regular", "{kind}: {}", output.stdout);
    }
    let _ = fs::remove_dir_all(&scratch);
}
