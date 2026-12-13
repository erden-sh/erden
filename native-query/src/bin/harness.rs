//! The differential harness of erden-query (not shipped). It is also the worker executable of the tests.
//!
//! - `erden-query-harness --erden-internal-query-worker`: serve one batch (see `erden_query::worker`).
//! - `erden-query-harness [--update] [<golden directory>]`: run the corpus against the goldens the Node.js CLI
//!   produced (scripts/capture.mjs) and print one line per case; exit 1 when a case differs.

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if erden_query::worker::launched_as_worker(&std::env::args_os().skip(1).collect::<Vec<_>>()) {
        std::process::exit(erden_query::worker::serve());
    }
    let directory = args
        .iter()
        .find(|arg| !arg.starts_with("--"))
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/goldens"));
    let worker = erden_query::worker::WorkerCommand::current_exe().expect("the harness executable");
    let report = erden_query::harness::run(&directory, &worker);
    print!("{}", report.text);
    std::process::exit(i32::from(!report.passed));
}
