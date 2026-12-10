mod axiom;
mod binstate;
mod canonical;
mod closure;
mod gate;
mod heap;
mod prov;
mod rdfxml;
mod slice;
mod tier;
mod turtle;

use std::io::{self, Write};

use gate::{Args, Output, Refusal, parse_args, pins_ok, repo_root};

fn main() {
    gate::ph("main");
    let args: Vec<String> = std::env::args().skip(1).collect();
    let outcome = match parse_args(&args) {
        Ok(Args::Version) => gate::version(),
        Ok(Args::Proto(dir)) => match gate::proto_bench(&dir) {
            Ok(output) => output,
            Err(error) => refuse(error),
        },
        Ok(Args::Check(dir)) => {
            gate::one_shot();
            heap::prefer_huge_pages();
            match run_check(&dir) {
                Ok(output) => output,
                Err(error) => refuse(error),
            }
        }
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
