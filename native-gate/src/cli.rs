//! The `erden-gate` command line, as a library: `erden-gate` (src/main.rs) runs it, and so does the native CLI front
//! (native-cli/) when the Node.js CLI starts it as its gate, so one executable can serve both.

use std::io::{self, Write};
use std::path::Path;

use crate::gate::{self, Args, Engines, Output, Refusal, engines_beside_exe, parse_args, pins_ok};

/// What `erden-gate <arguments>` answers: its standard output and error and its exit code.
pub fn run(arguments: &[String]) -> Output {
    match parse_args(arguments) {
        Ok(Args::Version) => gate::version(),
        Ok(Args::Proto(dir)) => gate::proto_bench(&dir).unwrap_or_else(refuse),
        Ok(Args::Check(dir, engines)) => {
            gate::one_shot();
            crate::heap::prefer_huge_pages();
            check(&dir, engines).unwrap_or_else(refuse)
        }
        Err(error) => refuse(error),
    }
}

/// Writes an answer from [`run`] and gives its exit code.
pub fn write(output: &Output) -> i32 {
    let mut stdout = io::stdout().lock();
    let _ = stdout.write_all(&output.stdout);
    let _ = stdout.flush();
    let mut stderr = io::stderr().lock();
    let _ = stderr.write_all(&output.stderr);
    let _ = stderr.flush();
    output.code
}

fn refuse(error: Refusal) -> Output {
    Output {
        stdout: Vec::new(),
        // The tag says whether a caller with another checker may use it (unsupported) or must not (integrity).
        stderr: format!("{} [{}]\n", error.message, error.kind.tag()).into_bytes(),
        code: error.code,
    }
}

fn check(dir: &Path, engines: Option<Engines>) -> Result<Output, Refusal> {
    let engines = match engines {
        Some(engines) => engines,
        None => engines_beside_exe()?,
    };
    pins_ok(&engines)?;
    gate::check(dir)
}
