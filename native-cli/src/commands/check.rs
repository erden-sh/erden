//! `erden check` with the `nativeGate` future flag on (its default; `ERDEN_FUTURE_FLAGS` or the manifest's
//! `futureFlags` turn it off), and `erden check-native`, for the projects the native gate checks (linux x64, glibc):
//! the native gate's report, in process (src/commands/check/gate.rs), once the CLI's decoder would accept it
//! (src/commands/check/report.rs), as JSON with `--json` and as text without it (src/commands/check/text.rs). A usage
//! error, every project the gate does not take and every report the decoder would reject are the Node.js CLI's.

use super::{Invocation, Outcome};

#[cfg(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu"))]
mod gate;
#[cfg(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu"))]
mod report;
#[cfg(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu"))]
mod text;

pub const NAMES: &[&str] = &["check", "check-native"];

/// The manifest name `check-native --config` must name.
const NATIVE_GATE_MANIFEST: &str = "erden.config.json";

/// `erden check` or `erden check-native` with arguments the CLI accepts.
#[cfg_attr(
    not(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu")),
    allow(dead_code)
)]
pub struct CheckArguments {
    pub command: &'static str,
    pub positional: Option<String>,
    pub config: Option<String>,
    /// `--json`: the report as JSON; without it, as text.
    pub json: bool,
}

pub fn run(invocation: &Invocation) -> Outcome {
    let command = if invocation.name == "check" {
        "check"
    } else {
        "check-native"
    };
    let Some(arguments) = check_arguments(command, invocation.rest) else {
        return Outcome::HandOff;
    };
    native(&arguments).map_or(Outcome::HandOff, Outcome::Answered)
}

#[cfg(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu"))]
fn native(arguments: &CheckArguments) -> Option<super::Answer> {
    gate::run(arguments)
}

#[cfg(not(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu")))]
fn native(_arguments: &CheckArguments) -> Option<super::Answer> {
    None
}

/// `path.posix.basename` of a value as written: trailing slashes do not count.
fn written_basename(value: &str) -> &str {
    let trimmed = value.trim_end_matches('/');
    trimmed.rsplit('/').next().unwrap_or("")
}

/// The arguments of `checkCommand`, when the CLI accepts them. A usage error is the Node.js CLI's.
fn check_arguments(command: &'static str, rest: &[String]) -> Option<CheckArguments> {
    let mut offline = false;
    let mut json = false;
    let mut config: Option<String> = None;
    let mut positional: Vec<String> = Vec::new();
    let mut index = 0;
    while index < rest.len() {
        let argument = rest[index].as_str();
        match argument {
            "--offline" => {
                if offline {
                    return None;
                }
                offline = true;
            }
            "--json" => {
                if json {
                    return None;
                }
                json = true;
            }
            "--config" => {
                if config.is_some() {
                    return None;
                }
                let value = rest.get(index + 1)?;
                if value.starts_with('-') {
                    return None;
                }
                config = Some(value.clone());
                index += 1;
            }
            other if other.starts_with('-') => return None,
            other => positional.push(other.to_owned()),
        }
        index += 1;
    }
    if positional.len() > 1 || (config.is_some() && !positional.is_empty()) {
        return None;
    }
    if command == "check-native"
        && config
            .as_deref()
            .is_some_and(|config| written_basename(config) != NATIVE_GATE_MANIFEST)
    {
        return None;
    }
    Some(CheckArguments {
        command,
        positional: positional.pop(),
        config,
        json,
    })
}

#[cfg(test)]
mod tests {
    use super::check_arguments;

    fn routed(arguments: &[&str]) -> &'static str {
        let (name, rest) = arguments.split_first().unwrap();
        let command = if *name == "check" {
            "check"
        } else {
            "check-native"
        };
        let rest: Vec<String> = rest.iter().map(|argument| (*argument).to_owned()).collect();
        if check_arguments(command, &rest).is_some() {
            "check"
        } else {
            "node"
        }
    }

    #[test]
    fn takes_the_arguments_run_cli_takes() {
        for (arguments, expected) in [
            (&["check", "--json"][..], "check"),
            (&["check", "dir", "--offline", "--json"][..], "check"),
            (
                &["check", "--config", "erden.config.json", "--json"][..],
                "check",
            ),
            (
                &["check-native", "--config", "a/erden.config.json/", "--json"][..],
                "check",
            ),
            (
                &[
                    "check-native",
                    "--config",
                    "a/erden.config.json/.",
                    "--json",
                ][..],
                "node",
            ),
            (
                &["check-native", "--config", "other.json", "--json"][..],
                "node",
            ),
            (&["check", "--config", "other.json", "--json"][..], "check"),
            (&["check"][..], "check"),
            (&["check", "--offline"][..], "check"),
            (&["check", "dir"][..], "check"),
            (&["check", "--config", "x.json"][..], "check"),
            (&["check-native"][..], "check"),
            (&["check", "--offline", "--offline"][..], "node"),
            (&["check", "a", "b"][..], "node"),
            (&["check", "--fast"][..], "node"),
            (&["check", "--json", "--json"][..], "node"),
            (&["check", "--offline", "--offline", "--json"][..], "node"),
            (&["check", "--config", "--json"][..], "node"),
            (&["check", "--config"][..], "node"),
            (&["check", "a", "b", "--json"][..], "node"),
            (&["check", "a", "--config", "x.json", "--json"][..], "node"),
            (&["check", "--verbose", "--json"][..], "node"),
            (&["check", "-", "--json"][..], "node"),
        ] {
            assert_eq!(routed(arguments), expected, "{arguments:?}");
        }
    }
}
