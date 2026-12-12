//! `erden check --json` and `erden check-native --json` in process, for the projects the native gate checks: what
//! the Node.js CLI does when it runs the native gate (`checkCommand` and `nativeCheckReport` in apps/cli/src/main.ts),
//! with the gate linked instead of spawned. Every case the CLI would answer otherwise (a setting the gate does not
//! take, a project the inspection refuses or finds unsupported, an engine missing or altered, a gate refusal) returns
//! None, and the front runs the Node.js CLI, which then answers exactly as it does today.

use std::path::Path;

use serde_json::Value;

use crate::{CheckArguments, engines, inspect, paths};

/// The future flag that makes `erden check` run the native gate (`readFutureFlag` in
/// packages/project/src/check/native-gate.ts).
const FUTURE_FLAGS_ENVIRONMENT: &str = "ERDEN_FUTURE_FLAGS";
const NATIVE_GATE_FLAG: &str = "nativeGate";

/// What the front prints and the code it exits with.
pub struct Answer {
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    pub code: i32,
}

/// Whether `nativeGate` is on in `ERDEN_FUTURE_FLAGS`, parsed as `readFutureFlag` parses it. None when the setting is
/// one the CLI refuses (a value other than true or false) or one this port does not decide (not ASCII).
fn native_gate_flag() -> Option<bool> {
    let Some(raw) = std::env::var_os(FUTURE_FLAGS_ENVIRONMENT) else {
        return Some(false);
    };
    let text = raw.to_str()?;
    if !text.is_ascii() {
        return None;
    }
    if text.trim().is_empty() {
        return Some(false);
    }
    let mut found = None;
    for raw in text.split(',') {
        let item = raw.trim();
        if item.is_empty() {
            continue;
        }
        let (name, value) = match item.split_once('=') {
            None => (item, "true"),
            Some((name, value)) => (name.trim(), value.trim()),
        };
        if value != "true" && value != "false" {
            return None;
        }
        if name == NATIVE_GATE_FLAG {
            found = Some(value == "true");
        }
    }
    Some(found.unwrap_or(false))
}

/// A setting the native gate does not run with, or that changes how the CLI finds its engines: the reasoner limits
/// (`ERDEN_REASONER_MAX_*`), the SHACL wall time, a source-built reasoner (`ERDEN_REASONER_BIN`). The CLI decides
/// those, and refuses the invalid ones, itself.
fn engine_settings_present() -> bool {
    std::env::vars_os().any(|(name, _)| {
        let name = name.as_encoded_bytes();
        name.starts_with(b"ERDEN_REASONER_") || name.starts_with(b"ERDEN_SHACL_")
    })
}

/// The answer the Node.js CLI would give, or None where the front leaves the command to it.
pub fn run(arguments: &CheckArguments) -> Option<Answer> {
    if engine_settings_present() {
        return None;
    }
    if arguments.command == "check" && !native_gate_flag()? {
        return None;
    }
    let cwd = std::env::current_dir()
        .ok()?
        .into_os_string()
        .into_string()
        .ok()?;
    if !cwd.starts_with('/') {
        return None;
    }
    let from = match &arguments.positional {
        Some(directory) => paths::resolve(&cwd, directory),
        None => paths::normalize(&cwd),
    };
    let explicit = arguments
        .config
        .as_deref()
        .map(|config| paths::resolve(&cwd, config));
    // Hashing the engines is most of a check's time on a CPU without SHA extensions (about 50 ms for both on a laptop
    // from 2017) when no recorded verification matches (src/engines.rs): it runs beside the project inspection, which
    // only reads, and both finish before the gate starts.
    let (root, engines) = std::thread::scope(|scope| {
        let engines = scope.spawn(engines::verified);
        let root = inspect::native_gate_project(&from, explicit.as_deref());
        (root, engines.join().ok().flatten())
    });
    let root = root?;
    engines?;
    erden_gate::gate::one_shot();
    erden_gate::heap::prefer_huge_pages();
    let output = erden_gate::gate::check(Path::new(&root)).ok()?;
    match output.code {
        0 => Some(Answer {
            stdout: output.stdout,
            stderr: Vec::new(),
            code: 0,
        }),
        1 => {
            // The stored stderr of a replayed report may come from another build; the line is written here, from
            // the report, with this front's version.
            let report: Value = serde_json::from_slice(&output.stdout).ok()?;
            if report["outcome"] != "failed" {
                return None;
            }
            let stderr = erden_gate::recovery::check_failed(arguments.command, &report)?;
            Some(Answer {
                stdout: output.stdout,
                stderr,
                code: 1,
            })
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    /// One CLI version: the front's (build.rs) is the gate's (its build.rs), both from apps/cli/package.json.
    #[test]
    fn one_cli_version() {
        assert_eq!(crate::CLI_VERSION, erden_gate::recovery::CLI_VERSION);
    }
}
