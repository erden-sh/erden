//! What the store-backed commands (`path`, `install`, `add`, `remove`, `update`, `store`) share: their usage
//! failures, the current dependency toolchain, the store environment, the effects the store takes (tokens, clock),
//! and the failure a command writes once it has started to write.
//!
//! A store-backed command answers only what it can decide in full before it writes: it inspects the project and the
//! store read-only first, and hands off every outcome but the one it then produces (an error the CLI would report
//! with the coded causes below it, which the store's errors do not carry, is the CLI's). Past its first write it
//! finishes as the CLI would, including the failure it reports.

use super::super::{Answer, Outcome};
use crate::contracts::exit;
use crate::contracts::recovery::{Failure, usage_failure, write_failure};

/// `usageFailure(runtime, message, command, json)` of `runCli`: `json` is whether any argument is `--json`.
pub fn usage(name: &str, rest: &[String], message: &str) -> Outcome {
    let json = rest.iter().any(|argument| argument == "--json");
    usage_failure(name, message, json).map_or(Outcome::HandOff, Outcome::Answered)
}

/// `requireValue`: the argument after a flag, unless there is none or it starts with `-`.
pub fn require_value(rest: &[String], index: usize, flag: &str) -> Result<String, String> {
    match rest.get(index + 1) {
        Some(value) if !value.starts_with('-') => Ok(value.clone()),
        _ => Err(format!("{flag} requires a value")),
    }
}

/// `markOnce`.
pub fn mark_once(seen: &mut Vec<&'static str>, flag: &'static str) -> Result<(), String> {
    if seen.contains(&flag) {
        return Err(format!("{flag} may be specified only once"));
    }
    seen.push(flag);
    Ok(())
}

/// The flags `--json` and `--config <path>` and positional arguments, as `dependencyCommand`, `updateCommand` and
/// `pathCommand` read them: any other argument starting with `-` is `unknown <command> flag: <argument>`.
pub struct JsonConfigArguments {
    pub json: bool,
    pub config: Option<String>,
    pub positional: Vec<String>,
}

pub fn json_config_arguments(command: &str, rest: &[String]) -> Result<JsonConfigArguments, String> {
    let mut seen = Vec::new();
    let mut parsed = JsonConfigArguments {
        json: false,
        config: None,
        positional: Vec::new(),
    };
    let mut index = 0;
    while index < rest.len() {
        let argument = &rest[index];
        if argument == "--json" {
            mark_once(&mut seen, "--json")?;
            parsed.json = true;
        } else if argument == "--config" {
            mark_once(&mut seen, "--config")?;
            parsed.config = Some(require_value(rest, index, "--config")?);
            index += 1;
        } else if argument.starts_with('-') {
            return Err(format!("unknown {command} flag: {argument}"));
        } else {
            parsed.positional.push(argument.clone());
        }
        index += 1;
    }
    Ok(parsed)
}

/// The failure `fail(runtime, { command, json, code, message, rendered })` writes, with the operational exit code: for
/// a command past its first write, which can no longer hand off. None where the catalog cannot render it.
#[cfg_attr(
    not(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu")),
    allow(dead_code)
)]
pub fn failure(command: &str, json: bool, code: &str, message: &str, rendered: &str) -> Option<Answer> {
    let stderr = write_failure(&Failure {
        command,
        json,
        code,
        message,
        exit_code: exit::OPERATIONAL,
        rendered,
        ..Failure::default()
    })?;
    Some(Answer {
        stdout: Vec::new(),
        stderr,
        code: exit::OPERATIONAL,
        check_path: None,
    })
}

#[cfg(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu"))]
pub use native::*;

#[cfg(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu"))]
mod native {
    use erden_store::contracts::lock::{LockToolRequirement, LockToolchain};
    use erden_store::store::{StoreEnvironment, current_store_environment, resolve_default_store_root};

    use crate::generated::store::{REASONER_SHA256, REASONER_VERSION, VALIDATOR_SHA256, VALIDATOR_VERSION};

    /// `CurrentToolchain.inspect` of the CLI: the bundled reasoner must be the pinned one (src/engines.rs), and the
    /// lock's toolchain is then the generated one. None where the engines are not where and what the CLI expects.
    pub fn current_toolchain() -> Option<LockToolchain> {
        crate::engines::verified()?;
        Some(LockToolchain {
            validator: LockToolRequirement {
                version: VALIDATOR_VERSION.to_owned(),
                sha256: VALIDATOR_SHA256.to_owned(),
            },
            reasoner: LockToolRequirement {
                version: REASONER_VERSION.to_owned(),
                sha256: REASONER_SHA256.to_owned(),
            },
        })
    }

    /// `process.cwd()`, when it is UTF-8.
    pub fn cwd() -> Option<String> {
        std::env::current_dir().ok()?.into_os_string().into_string().ok()
    }

    /// `nodeStoreEnvironment()`, when the variables it reads are UTF-8 and `HOME` is set (Node.js's `homedir()` falls
    /// back to the password database without it; the front hands off instead).
    pub fn store_environment() -> Option<StoreEnvironment> {
        for name in ["HOME", "XDG_DATA_HOME", "LOCALAPPDATA"] {
            if let Some(value) = std::env::var_os(name) {
                value.to_str()?;
            }
        }
        std::env::var("HOME").ok().filter(|home| !home.is_empty())?;
        Some(current_store_environment())
    }

    /// `resolveDefaultStoreRoot(nodeStoreEnvironment())`.
    pub fn default_store_root() -> Option<String> {
        resolve_default_store_root(&store_environment()?).ok()
    }

    /// `randomUUID()`, the store's transaction tokens.
    pub fn token() -> String {
        erden_package_format::extract::random_uuid()
    }

    /// `Date.now()`.
    pub fn now_ms() -> i128 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_millis() as i128)
    }

    /// The selection a command passes the store: `{ from }` or `{ manifestPath }`, resolved against `cwd`.
    pub fn selection(cwd: &str, from: Option<&str>, config: Option<&str>) -> (Option<String>, Option<String>) {
        match config {
            Some(config) => (None, Some(crate::paths::resolve(cwd, config))),
            None => (Some(from.map_or_else(|| cwd.to_owned(), |from| crate::paths::resolve(cwd, from))), None),
        }
    }
}
