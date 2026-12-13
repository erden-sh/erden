//! The differential corpus: native answers against the Node.js CLI's goldens (src/harness.rs, scripts/capture.mjs).

use std::path::Path;

use erden_query::worker::{WORKER_ARGUMENT, WorkerCommand};

#[test]
fn corpus_matches_the_node_cli() {
    let worker = WorkerCommand {
        program: env!("CARGO_BIN_EXE_erden-query-harness").into(),
        args: vec![WORKER_ARGUMENT.into()],
    };
    let goldens = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/goldens");
    let report = erden_query::harness::run(&goldens, &worker);
    print!("{}", report.text);
    assert!(report.passed, "{}", report.text);
    assert!(report.exact > 0);
}
