//! `erden`, the native front of the Erden CLI. It answers what it has ported, byte for byte as the Node.js CLI
//! (apps/cli) answers it, and runs the Node.js CLI for everything else (src/node.rs). Each command is a module of
//! src/commands/, which either answers or hands the command off before it does anything; native-cli/PORTING.md says
//! how to port one. Ported so far:
//!
//! - `--version`, `-V`, `version`: the CLI version;
//! - `help`, `--help`, `-h`, or no arguments: the CLI help;
//! - `check --json` with the `nativeGate` future flag on (its default), and `check-native --json`, for the projects the
//!   native gate checks (linux x64, glibc): the native gate's report, in process.
//! - `query [project-dir] --file <path>` and `query [project-dir] --questions`, for the projects native-query reads
//!   (linux x64, glibc): the answer, from the asserted dataset or the entailment cache, run by the front's own
//!   executable as the query worker.
//!
//! Around the commands it answers it runs the CLI's telemetry and update-notice session (src/session.rs), as the
//! Node.js CLI does around every command.
//!
//! Shared by every command: src/contracts/ (exit codes, manifest, lock, the `erden.error/v1` line and recovery lines),
//! src/output.rs (terminal text, JSON), src/paths.rs and src/dirs.rs (paths, state and cache directories), src/node.rs
//! (the hand-off) and src/generated/ (what the generator takes from the TypeScript CLI).

mod commands;
mod contracts;
mod dirs;
#[cfg(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu"))]
mod engines;
#[rustfmt::skip]
mod generated;
#[cfg(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu"))]
mod inspect;
mod installation;
mod node;
mod output;
#[cfg_attr(
    not(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu")),
    allow(dead_code)
)]
mod paths;
mod session;

use std::ffi::OsString;
use std::io::Write;

use commands::{Answer, Outcome};

/// The Erden CLI's version: apps/cli/package.json's, read when the front is built (build.rs).
pub const CLI_VERSION: &str = env!("ERDEN_CLI_VERSION");

/// Lower-case hexadecimal.
pub fn hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push(DIGITS[usize::from(byte >> 4)] as char);
        out.push(DIGITS[usize::from(byte & 15)] as char);
    }
    out
}

fn write(answer: &Answer) -> i32 {
    if !answer.stdout.is_empty() {
        let mut out = std::io::stdout().lock();
        let _ = out.write_all(&answer.stdout);
        let _ = out.flush();
    }
    if !answer.stderr.is_empty() {
        let mut err = std::io::stderr().lock();
        let _ = err.write_all(&answer.stderr);
        let _ = err.flush();
    }
    answer.code
}

fn main() {
    let started = std::time::Instant::now();
    let arguments: Vec<OsString> = std::env::args_os().skip(1).collect();
    // The front started as `erden query`'s worker (src/commands/query/local.rs runs its own executable so): it serves
    // one batch of queries on its standard input and output, before anything else, with no session. Only a launch
    // with the worker's token counts; the argument typed by hand is the Node.js CLI's unknown command.
    #[cfg(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu"))]
    if erden_query::worker::launched_as_worker(&arguments) {
        std::process::exit(erden_query::worker::serve());
    }
    let Outcome::Answered(answer) = commands::dispatch(&arguments) else {
        std::process::exit(node::run(&arguments));
    };
    // The command is the front's: the session starts before its output, as the CLI's starts before the command, and
    // ends after it. The arguments are UTF-8 here (dispatch hands any other to the Node.js CLI).
    let texts: Vec<String> = arguments
        .iter()
        .map(|argument| argument.to_string_lossy().into_owned())
        .collect();
    let session = session::begin(&texts, CLI_VERSION);
    let code = write(&answer);
    session.finish(
        code,
        started.elapsed().as_secs_f64() * 1000.0,
        answer.check_path,
    );
    std::process::exit(code);
}
