//! What the store-backed commands (`path`, `install`, `add`, `remove`, `update`, `store`) share: their usage
//! failures, the current dependency toolchain, the store environment, the effects the store takes (tokens, clock),
//! and the failure a command writes once it has started to write.
//!
//! A store-backed command answers only what it can decide in full before it writes: it inspects the project and the
//! store read-only first (with the generated toolchain, which reads nothing), and hands off every outcome but the one
//! it then produces. Only then does it verify the bundled engines, which records the verification as the CLI does,
//! and past its first write it finishes as the CLI would, including the failure it reports and the coded errors below
//! it (`Caused by:`), which native-store's errors carry.

use super::super::{Answer, Outcome};
use crate::contracts::exit;
use crate::contracts::recovery::{Cause, Failure, usage_failure, write_failure};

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

/// The failure `fail(runtime, { command, json, code, message, rendered, cause })` writes, with the operational exit
/// code: for a command past its first write, which can no longer hand off. `causes` are the errors below it, outermost
/// first. None where the catalog cannot render it (every code these commands report is in it).
#[cfg_attr(
    not(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu")),
    allow(dead_code)
)]
pub fn failure(
    command: &str,
    json: bool,
    code: &str,
    message: &str,
    rendered: &str,
    causes: &[Cause],
) -> Option<Answer> {
    let stderr = write_failure(&Failure {
        command,
        json,
        code,
        message,
        exit_code: exit::OPERATIONAL,
        rendered,
        causes,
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

    /// The lock toolchain `CurrentToolchain.inspect` gives when the bundled engines are the pinned ones: the generated
    /// one. It reads nothing, so the read-only checks that decide between answering and handing off can use it; the
    /// engines themselves are verified by [`verify_engines`], once the command has committed to answering.
    pub fn pinned_toolchain() -> LockToolchain {
        LockToolchain {
            validator: LockToolRequirement {
                version: VALIDATOR_VERSION.to_owned(),
                sha256: VALIDATOR_SHA256.to_owned(),
            },
            reasoner: LockToolRequirement {
                version: REASONER_VERSION.to_owned(),
                sha256: REASONER_SHA256.to_owned(),
            },
        }
    }

    /// The rest of `CurrentToolchain.inspect`: the bundled engines are where and what the CLI expects (src/engines.rs).
    /// It writes nothing, so it belongs to a command's decide phase: the command hands off if it fails (the Node.js CLI
    /// then fails the same way), and passes the records to [`commit`] once it has decided to answer.
    pub fn verify_engines() -> Option<crate::engines::Records> {
        crate::engines::verified()
    }

    /// The end of a command's decide phase, which only reads and may still hand the run off: from here the command
    /// answers. It writes the engine verification records, and gives the token every native-store API that writes,
    /// chmods, renames or deletes takes. This is the only place the token is made (clippy.toml).
    #[allow(clippy::disallowed_methods)]
    pub fn commit(records: Option<crate::engines::Records>) -> erden_store::commit::Committed {
        let committed = erden_store::commit::commit();
        if let Some(records) = records {
            records.keep(&committed);
        }
        committed
    }

    /// The errors below a native-store failure, as `causesBelow` visits them: at most `MAXIMUM_CAUSE_DEPTH` (8) links,
    /// coded or not.
    pub fn causes_of(chain: &[erden_store::store::error::Cause]) -> Vec<super::Cause> {
        chain
            .iter()
            .take(8)
            .map(|cause| super::Cause {
                code: cause.code.clone(),
                message: cause.message.clone(),
            })
            .collect()
    }

    /// Whether the materialization an install runs after its first write starts from what it can take, as far as a
    /// read-only look tells (`materializeLock`'s checks before it writes): no interrupted materialization stage or
    /// backup and no other spelling of `.erden` beside it, and either no `.erden` or one that authenticates as an
    /// install (of `lock`, or of an earlier lock it replaces) that is neither busy nor in need of repair. Anything else
    /// fails or recovers in ways the command leaves to the CLI.
    pub fn installed_closure_takes(project_root: &str, lock: &erden_store::contracts::lock::LockfileV1) -> bool {
        use erden_store::store::fsops::Ops;
        use erden_store::store::install::{inspect_install_detailed, verify_install_at};
        let Ok(entries) = std::fs::read_dir(project_root) else {
            return false;
        };
        let mut install_present = false;
        for entry in entries {
            let Ok(name) = entry.map(|entry| entry.file_name()) else {
                return false;
            };
            let Some(name) = name.to_str() else {
                continue;
            };
            let folded = name.to_lowercase();
            if folded.starts_with(".erden.stage-") || folded.starts_with(".erden.backup-") {
                return false;
            }
            if folded == ".erden" {
                if name != ".erden" {
                    return false;
                }
                install_present = true;
            }
        }
        if !install_present {
            return true;
        }
        let ops = Ops::default();
        let install_root = format!("{}/.erden", project_root.trim_end_matches('/'));
        verify_install_at(&ops, &install_root, None).is_ok()
            && inspect_install_detailed(&ops, project_root, lock)
                .is_ok_and(|(inspection, _)| inspection.status != "busy" && inspection.status != "repair-required")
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
