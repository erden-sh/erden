mod binstate;
mod canonical;
mod closure;
mod codec;
mod daemon;
mod gate;
mod prov;
mod rdfxml;
mod store;
mod tier;
mod turtle;
mod watch;

use std::io::{self, Write};

use gate::{Args, Output, Refusal, parse_args, pins_ok, repo_root};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("daemon") => std::process::exit(daemon::serve(&args[1..])),
        Some("bench-codec") => std::process::exit(daemon::bench_codec(&args[1..])),
        Some("bench-seed") => std::process::exit(daemon::bench_seed(&args[1..])),
        _ => {}
    }
    let outcome = match parse_args(&args) {
        Ok(Args::Version) => gate::version(),
        Ok(Args::Proto(dir)) => match gate::proto_bench(&dir) {
            Ok(output) => output,
            Err(error) => refuse(error),
        },
        Ok(Args::Check(dir)) => match run_check(&dir) {
            Ok(output) => output,
            Err(error) => refuse(error),
        },
        Err(error) => refuse(error),
    };
    let mut stdout = io::stdout().lock();
    let _ = stdout.write_all(&outcome.stdout);
    let _ = stdout.flush();
    let mut stderr = io::stderr().lock();
    let _ = stderr.write_all(&outcome.stderr);
    let _ = stderr.flush();
    std::process::exit(outcome.code);
}

fn refuse(error: Refusal) -> Output {
    Output {
        stdout: Vec::new(),
        stderr: format!("{}\n", error.message).into_bytes(),
        code: error.code,
    }
}

fn run_check(dir: &std::path::Path) -> Result<Output, Refusal> {
    let root = repo_root()?;
    pins_ok(&root)?;
    gate::check(dir)
}
