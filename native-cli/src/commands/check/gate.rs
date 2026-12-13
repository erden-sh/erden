//! The native half of `erden check` (with the `nativeGate` future flag on, its default) and `erden check-native`, with
//! or without `--json`, in process, for the projects the native gate checks: what the Node.js CLI does when it runs the native gate
//! (`checkCommand` and `nativeCheckReport` in apps/cli/src/main.ts), with the gate linked instead of spawned. Every
//! case the CLI would answer otherwise (a setting the gate does not take, the flag off, a project the inspection
//! refuses or finds unsupported, an engine missing or altered, a gate refusal) returns None, and the front runs the
//! Node.js CLI, which then answers exactly as it does today.

use std::path::Path;

use super::{CheckArguments, report, text};
use crate::commands::Answer;
use crate::generated::flags::NATIVE_GATE_DEFAULT;
use crate::{engines, inspect, paths};

/// The future flag that makes `erden check` run the native gate (`readFutureFlagSetting` in
/// packages/project/src/check/native-gate.ts). It is on by default (`NATIVE_GATE_DEFAULT`).
const FUTURE_FLAGS_ENVIRONMENT: &str = "ERDEN_FUTURE_FLAGS";
const NATIVE_GATE_FLAG: &str = "nativeGate";
/// The front answers `check` only from the native gate, so its check events name that path (`checkPath`).
const CHECK_PATH: &str = "native";

/// What the front makes of `ERDEN_FUTURE_FLAGS` for `nativeGate`.
#[derive(Debug, PartialEq, Eq)]
enum EnvironmentFlag {
    /// The variable names the flag: it decides, whatever the manifest says.
    Set(bool),
    /// The variable is unset, blank or names other flags only: the manifest decides, else the default.
    Unset,
    /// A setting the CLI refuses (a value other than true or false), or one this port does not decide (not ASCII).
    Undecided,
}

/// `nativeGate` in `ERDEN_FUTURE_FLAGS`, parsed as `readFutureFlagSetting` parses it.
fn environment_flag(raw: Option<&std::ffi::OsStr>) -> EnvironmentFlag {
    let Some(raw) = raw else {
        return EnvironmentFlag::Unset;
    };
    let Some(text) = raw.to_str().filter(|text| text.is_ascii()) else {
        return EnvironmentFlag::Undecided;
    };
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
            return EnvironmentFlag::Undecided;
        }
        if name == NATIVE_GATE_FLAG {
            found = Some(value == "true");
        }
    }
    found.map_or(EnvironmentFlag::Unset, EnvironmentFlag::Set)
}

/// Whether `erden check` runs the native gate: the environment when it names the flag, else the manifest's
/// `futureFlags.nativeGate`, else the default.
fn native_gate_on(environment: &EnvironmentFlag, manifest: Option<bool>) -> bool {
    match environment {
        EnvironmentFlag::Set(on) => *on,
        _ => manifest.unwrap_or(NATIVE_GATE_DEFAULT),
    }
}

/// The environment variable that names the gate binary the CLI runs (`ERDEN_NATIVE_GATE`).
const NATIVE_GATE_ENVIRONMENT: &str = "ERDEN_NATIVE_GATE";

/// Whether an environment variable is a setting the front leaves to the CLI: one the native gate does not run with,
/// or that changes how the CLI finds its engines or its gate. The reasoner limits (`ERDEN_REASONER_MAX_*`), the SHACL
/// wall time, a source-built reasoner (`ERDEN_REASONER_BIN`), and `ERDEN_NATIVE_GATE`, set to any value: the CLI runs
/// the gate it names, or reports it unavailable, never the gate linked into the front. The CLI decides those, and
/// refuses the invalid ones, itself.
fn left_to_the_cli(name: &std::ffi::OsStr) -> bool {
    let name = name.as_encoded_bytes();
    name.starts_with(b"ERDEN_REASONER_")
        || name.starts_with(b"ERDEN_SHACL_")
        || name == NATIVE_GATE_ENVIRONMENT.as_bytes()
}

fn settings_for_the_cli_present() -> bool {
    std::env::vars_os().any(|(name, _)| left_to_the_cli(&name))
}

/// Whether the gate has a cache directory, as `nativeGateMissingCache` decides: an absolute `XDG_CACHE_HOME`, or when
/// that is unset an absolute `HOME`. Without one the CLI leaves the check to the legacy path.
fn cache_directory_present() -> bool {
    match std::env::var_os("XDG_CACHE_HOME") {
        Some(cache) => Path::new(&cache).is_absolute(),
        None => std::env::var_os("HOME").is_some_and(|home| Path::new(&home).is_absolute()),
    }
}

/// The answer the Node.js CLI would give, or None where the front leaves the command to it.
pub fn run(arguments: &CheckArguments) -> Option<Answer> {
    if settings_for_the_cli_present() || !cache_directory_present() {
        return None;
    }
    let environment = environment_flag(std::env::var_os(FUTURE_FLAGS_ENVIRONMENT).as_deref());
    if arguments.command == "check"
        && matches!(
            environment,
            EnvironmentFlag::Undecided | EnvironmentFlag::Set(false)
        )
    {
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
    let project = root?;
    // The manifest turns the flag off: the Node.js CLI runs the full check, as it does with the flag off.
    if arguments.command == "check" && !native_gate_on(&environment, project.native_gate) {
        return None;
    }
    let root = project.root;
    let records = engines?;
    let answer = gate(arguments, &root)?;
    // The front answers: only now may the engine verification records be written (src/engines.rs).
    crate::commands::install::common::commit(Some(records));
    Some(answer)
}

/// The gate's answer for the project at `root`, or None to hand off.
fn gate(arguments: &CheckArguments, root: &str) -> Option<Answer> {
    erden_gate::gate::one_shot();
    erden_gate::heap::prefer_huge_pages();
    let output = erden_gate::gate::check(Path::new(root)).ok()?;
    // The CLI decodes the gate's report, and refuses one its decoder rejects or whose exit code does not match its
    // outcome (`runNativeGate` in packages/project/src/check/native-gate.ts). The front answers only from a report the
    // decoder accepts, in the bytes the CLI writes for it (src/commands/check/report.rs): for any other, the Node.js
    // CLI runs the gate again, reads the same stored report, and refuses it as it always does.
    let outcome = match output.code {
        0 => "passed",
        1 => "failed",
        _ => return None,
    };
    let report = report::decode(&output.stdout)?;
    if report["outcome"] != outcome {
        return None;
    }
    let stdout = if arguments.json {
        output.stdout
    } else {
        text::render_report(&report)?.into_bytes()
    };
    // What to do about each failure goes to standard error: the stored stderr of a replayed report may come from
    // another build, so it is written here, from the report, with this front's version.
    let stderr = match (output.code, arguments.json) {
        (0, _) => Vec::new(),
        (_, true) => erden_gate::recovery::check_failed(arguments.command, &report)?,
        (_, false) => text::check_failed(arguments.command, &report)?,
    };
    Some(Answer {
        stdout,
        stderr,
        code: output.code,
        check_path: Some(CHECK_PATH),
    })
}

#[cfg(test)]
mod tests {
    use std::ffi::OsStr;

    use super::{EnvironmentFlag, environment_flag, left_to_the_cli, native_gate_on};

    /// The engine overrides and ERDEN_NATIVE_GATE (whatever its value, an empty one included) leave the check to the
    /// CLI before the front reads or writes anything; other ERDEN_ variables do not.
    #[test]
    fn the_cli_decides_engine_and_gate_overrides() {
        for name in [
            "ERDEN_NATIVE_GATE",
            "ERDEN_REASONER_BIN",
            "ERDEN_REASONER_MAX_WALL_TIME_MS",
            "ERDEN_SHACL_MAX_WALL_TIME_MS",
        ] {
            assert!(left_to_the_cli(OsStr::new(name)), "{name}");
        }
        for name in [
            "ERDEN_NATIVE_GATE_X",
            "ERDEN_NATIVE",
            "ERDEN_FUTURE_FLAGS",
            "ERDEN_NODE_CLI",
            "XDG_CACHE_HOME",
        ] {
            assert!(!left_to_the_cli(OsStr::new(name)), "{name}");
        }
    }

    #[test]
    fn reads_the_environment_as_the_cli_does() {
        let read = |text: &str| environment_flag(Some(OsStr::new(text)));
        assert_eq!(environment_flag(None), EnvironmentFlag::Unset);
        for text in ["", "  ", "other", "other=false, laterFlag", ",,"] {
            assert_eq!(read(text), EnvironmentFlag::Unset, "{text}");
        }
        for text in [
            "nativeGate",
            " nativeGate = true ",
            "nativeGate=false,nativeGate",
        ] {
            assert_eq!(read(text), EnvironmentFlag::Set(true), "{text}");
        }
        for text in ["nativeGate=false", "other, nativeGate=false"] {
            assert_eq!(read(text), EnvironmentFlag::Set(false), "{text}");
        }
        for text in ["nativeGate=yes", "other=1", "nativeGate=", "nativeGaté"] {
            assert_eq!(read(text), EnvironmentFlag::Undecided, "{text}");
        }
    }

    #[test]
    fn the_environment_wins_then_the_manifest_then_the_default() {
        const { assert!(super::NATIVE_GATE_DEFAULT) };
        assert!(native_gate_on(&EnvironmentFlag::Unset, None));
        assert!(native_gate_on(&EnvironmentFlag::Unset, Some(true)));
        assert!(!native_gate_on(&EnvironmentFlag::Unset, Some(false)));
        assert!(native_gate_on(&EnvironmentFlag::Set(true), Some(false)));
        assert!(!native_gate_on(&EnvironmentFlag::Set(false), Some(true)));
        assert!(!native_gate_on(&EnvironmentFlag::Set(false), None));
    }

    /// One CLI version: the front's (build.rs) is the gate's (its build.rs), both from apps/cli/package.json.
    #[test]
    fn one_cli_version() {
        assert_eq!(crate::CLI_VERSION, erden_gate::recovery::CLI_VERSION);
    }
}
