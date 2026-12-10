mod canonical;
mod gate;
mod turtle;

use std::fs;
use std::io::{self, Write};
use std::path::PathBuf;

use gate::{Args, Output, Refusal, parse_args, pins_ok, project_key, repo_root};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let outcome = match parse_args(&args) {
        Ok(Args::Version) => gate::version(),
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
    let key = project_key(dir)?;
    if let Some(cached) = read_cache(&key) {
        return Ok(cached);
    }
    let output = gate::check(dir)?;
    if output.code == 0 || output.code == 1 {
        write_cache(&key, &output);
    }
    Ok(output)
}

fn cache_root() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".cache")))?;
    if base.as_os_str().is_empty() {
        return None;
    }
    Some(base.join("erden-native-gate/v1"))
}

fn read_cache(key: &str) -> Option<Output> {
    let dir = cache_root()?;
    let stdout = fs::read(dir.join(format!("{key}.stdout"))).ok()?;
    let stderr = fs::read(dir.join(format!("{key}.stderr"))).ok()?;
    let code = fs::read_to_string(dir.join(format!("{key}.code")))
        .ok()?
        .trim()
        .parse()
        .ok()?;
    Some(Output {
        stdout,
        stderr,
        code,
    })
}

fn write_cache(key: &str, output: &Output) {
    let Some(dir) = cache_root() else {
        return;
    };
    if fs::create_dir_all(&dir).is_err() {
        return;
    }
    let _ = fs::write(dir.join(format!("{key}.stdout")), &output.stdout);
    let _ = fs::write(dir.join(format!("{key}.stderr")), &output.stderr);
    let _ = fs::write(dir.join(format!("{key}.code")), output.code.to_string());
}
