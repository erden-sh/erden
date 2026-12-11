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

use gate::{Args, Engines, Output, Refusal, engines_beside_exe, parse_args, pins_ok};

fn main() {
    gate::ph("main");
    let args: Vec<String> = std::env::args().skip(1).collect();
    let outcome = match parse_args(&args) {
        Ok(Args::Version) => gate::version(),
        Ok(Args::Proto(dir)) => match gate::proto_bench(&dir) {
            Ok(output) => output,
            Err(error) => refuse(error),
        },
        Ok(Args::Check(dir, engines)) => {
            gate::one_shot();
            heap::prefer_huge_pages();
            match run_check(&dir, engines) {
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
        // The tag says whether a caller with another checker may use it (unsupported) or must not (integrity).
        stderr: format!("{} [{}]\n", error.message, error.kind.tag()).into_bytes(),
        code: error.code,
    }
}

fn run_check(dir: &std::path::Path, engines: Option<Engines>) -> Result<Output, Refusal> {
    let engines = match engines {
        Some(engines) => engines,
        None => engines_beside_exe()?,
    };
    pins_ok(&engines)?;
    gate::check(dir)
}
