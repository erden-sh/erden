//! `erden`, the native front of the Erden CLI. It answers what it has ported, byte for byte as the Node.js CLI
//! (apps/cli) answers it, and runs the Node.js CLI for everything else (src/node.rs):
//!
//! - `--version`, `-V`, `version`: the CLI version;
//! - `help`, `--help`, `-h`, or no arguments: the CLI help;
//! - `check --json` with the `nativeGate` future flag on (its default; `ERDEN_FUTURE_FLAGS` or the manifest's
//!   `futureFlags` turn it off), and `check-native --json`, for the projects the native gate checks (linux x64,
//!   glibc): the native gate's report, in process (src/check.rs).
//!
//! Around the commands it answers it runs the CLI's telemetry and update-notice session (src/session.rs), as the
//! Node.js CLI does around every command.

#[cfg(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu"))]
mod check;
#[cfg(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu"))]
mod engines;
#[cfg_attr(
    not(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu")),
    allow(dead_code)
)]
#[rustfmt::skip]
mod generated;
#[cfg(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu"))]
mod inspect;
mod installation;
#[cfg(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu"))]
mod manifest;
mod node;
#[cfg_attr(
    not(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu")),
    allow(dead_code)
)]
mod paths;
mod session;

use std::ffi::OsString;
use std::io::Write;

/// The Erden CLI's version: apps/cli/package.json's, read when the front is built (build.rs).
pub const CLI_VERSION: &str = env!("ERDEN_CLI_VERSION");

/// The manifest name `check-native --config` must name.
const NATIVE_GATE_MANIFEST: &str = "erden.config.json";

/// `erden check` or `erden check-native` with arguments the CLI accepts and `--json`.
#[cfg_attr(
    not(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu")),
    allow(dead_code)
)]
pub struct CheckArguments {
    pub command: &'static str,
    pub positional: Option<String>,
    pub config: Option<String>,
}

enum Route {
    Version,
    Help,
    Check(CheckArguments),
    Node,
}

/// `path.posix.basename` of a value as written: trailing slashes do not count.
fn written_basename(value: &str) -> &str {
    let trimmed = value.trim_end_matches('/');
    trimmed.rsplit('/').next().unwrap_or("")
}

/// The arguments of `checkCommand`, when the CLI accepts them and asks for JSON. A usage error, and the text report
/// (not ported yet), are the Node.js CLI's.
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
    if !json {
        return None;
    }
    Some(CheckArguments {
        command,
        positional: positional.pop(),
        config,
    })
}

fn route(arguments: &[OsString]) -> Route {
    let Some(arguments) = arguments
        .iter()
        .map(|argument| argument.to_str().map(str::to_owned))
        .collect::<Option<Vec<String>>>()
    else {
        return Route::Node;
    };
    match arguments.first().map(String::as_str) {
        Some("--version" | "-V" | "version") => Route::Version,
        None => Route::Help,
        Some("help" | "--help" | "-h") if arguments.len() == 1 => Route::Help,
        Some("check") => {
            check_arguments("check", &arguments[1..]).map_or(Route::Node, Route::Check)
        }
        Some("check-native") => {
            check_arguments("check-native", &arguments[1..]).map_or(Route::Node, Route::Check)
        }
        _ => Route::Node,
    }
}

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

fn answer(stdout: &[u8], stderr: &[u8], code: i32) -> i32 {
    if !stdout.is_empty() {
        let mut out = std::io::stdout().lock();
        let _ = out.write_all(stdout);
        let _ = out.flush();
    }
    if !stderr.is_empty() {
        let mut err = std::io::stderr().lock();
        let _ = err.write_all(stderr);
        let _ = err.flush();
    }
    code
}

/// What the front prints for a command it answers, and its exit code.
struct Answer {
    stdout: Vec<u8>,
    stderr: Vec<u8>,
    code: i32,
}

#[cfg(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu"))]
fn native_check(arguments: &CheckArguments) -> Option<Answer> {
    check::run(arguments).map(|answer| Answer {
        stdout: answer.stdout,
        stderr: answer.stderr,
        code: answer.code,
    })
}

#[cfg(not(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu")))]
fn native_check(_arguments: &CheckArguments) -> Option<Answer> {
    None
}

fn main() {
    let started = std::time::Instant::now();
    let arguments: Vec<OsString> = std::env::args_os().skip(1).collect();
    // The front answers `check` only from the native gate, so its check events name that path.
    let mut check_path = None;
    let answered = match route(&arguments) {
        Route::Version => Some(Answer {
            stdout: format!("{CLI_VERSION}\n").into_bytes(),
            stderr: Vec::new(),
            code: 0,
        }),
        Route::Help => Some(Answer {
            stdout: generated::CLI_HELP.as_bytes().to_vec(),
            stderr: Vec::new(),
            code: 0,
        }),
        Route::Check(check) => {
            check_path = Some("native");
            native_check(&check)
        }
        Route::Node => None,
    };
    let Some(answered) = answered else {
        std::process::exit(node::run(&arguments));
    };
    // The command is the front's: the session starts before its output, as the CLI's starts before the command, and
    // ends after it. The arguments are UTF-8 here (route sends any other to the Node.js CLI).
    let texts: Vec<String> = arguments
        .iter()
        .map(|argument| argument.to_string_lossy().into_owned())
        .collect();
    let session = session::begin(&texts, CLI_VERSION);
    let code = answer(&answered.stdout, &answered.stderr, answered.code);
    session.finish(code, started.elapsed().as_secs_f64() * 1000.0, check_path);
    std::process::exit(code);
}

#[cfg(test)]
mod tests {
    use std::ffi::OsString;

    use super::{Route, route};

    fn routed(arguments: &[&str]) -> &'static str {
        let arguments: Vec<OsString> = arguments.iter().map(OsString::from).collect();
        match route(&arguments) {
            Route::Version => "version",
            Route::Help => "help",
            Route::Check(_) => "check",
            Route::Node => "node",
        }
    }

    #[test]
    fn routes_like_run_cli() {
        for (arguments, expected) in [
            (&[][..], "help"),
            (&["help"][..], "help"),
            (&["--help"][..], "help"),
            (&["-h"][..], "help"),
            (&["help", "check"][..], "node"),
            (&["--help", "--json"][..], "node"),
            (&["--version"][..], "version"),
            (&["-V", "anything"][..], "version"),
            (&["version", "--json"][..], "version"),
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
            (&["check"][..], "node"),
            (&["check", "--offline"][..], "node"),
            (&["check", "--json", "--json"][..], "node"),
            (&["check", "--offline", "--offline", "--json"][..], "node"),
            (&["check", "--config", "--json"][..], "node"),
            (&["check", "--config"][..], "node"),
            (&["check", "a", "b", "--json"][..], "node"),
            (&["check", "a", "--config", "x.json", "--json"][..], "node"),
            (&["check", "--verbose", "--json"][..], "node"),
            (&["check", "-", "--json"][..], "node"),
            (&["lint"][..], "node"),
            (&["Check", "--json"][..], "node"),
        ] {
            assert_eq!(routed(arguments), expected, "{arguments:?}");
        }
    }
}
