//! `erden store <path|status|prune>`: `storeCommand` in apps/cli/src/main.ts, over native-store.
//!
//! Usage errors are answered on every platform. `store path`, `store status` and `store prune --dry-run` only read:
//! their reports are answered, and every failure is the Node.js CLI's. `store prune` writes: it is answered only when a
//! read-only status shows a store the prune takes as it is (no transaction, nothing busy, stale or corrupt). It then
//! writes the CLI's warning first, and finishes as the CLI would, with the report or the failure and the errors below
//! it. The bundled engines are verified (and the verification recorded) only when the CLI would inspect the toolchain,
//! a registered project, and only once the command answers. The rest is the Node.js CLI's.

use super::install::common::{mark_once, usage};
use super::{Invocation, Outcome};

pub const NAMES: &[&str] = &["store"];

/// The subcommand and flags `storeCommand` accepts.
#[cfg_attr(
    not(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu")),
    allow(dead_code)
)]
struct StoreArguments {
    command: &'static str,
    json: bool,
    dry_run: bool,
}

fn store_arguments(rest: &[String]) -> Result<StoreArguments, String> {
    let mut seen = Vec::new();
    let mut json = false;
    let mut dry_run = false;
    let mut positional: Vec<&str> = Vec::new();
    for argument in rest {
        if argument == "--json" {
            mark_once(&mut seen, "--json")?;
            json = true;
        } else if argument == "--dry-run" {
            mark_once(&mut seen, "--dry-run")?;
            dry_run = true;
        } else if argument.starts_with('-') {
            return Err(format!("unknown store flag: {argument}"));
        } else {
            positional.push(argument);
        }
    }
    let command = match positional.as_slice() {
        ["path"] => "path",
        ["status"] => "status",
        ["prune"] => "prune",
        _ => return Err("store requires exactly one path, status, or prune subcommand".to_owned()),
    };
    if dry_run && command != "prune" {
        return Err("--dry-run is available only for store prune".to_owned());
    }
    Ok(StoreArguments {
        command,
        json,
        dry_run,
    })
}

pub fn run(invocation: &Invocation) -> Outcome {
    match store_arguments(invocation.rest) {
        Ok(arguments) => native(&arguments).map_or(Outcome::HandOff, Outcome::Answered),
        Err(message) => usage(invocation.name, invocation.rest, &message),
    }
}

#[cfg(not(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu")))]
fn native(_arguments: &StoreArguments) -> Option<super::Answer> {
    None
}

#[cfg(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu"))]
fn native(arguments: &StoreArguments) -> Option<super::Answer> {
    use erden_store::project_dependency_state::NodeStateInspector;
    use erden_store::store::fsops::Ops;
    use erden_store::store_maintenance::{
        StoreMaintenanceRuntime, encode_store_prune_report, encode_store_status_report,
        PruneMode, render_store_maintenance_error, render_store_prune_report,
        render_store_status_report, store_prune, store_status,
    };
    use erden_store::store_path::{encode_store_path_report, render_store_path_report, store_path};

    use super::Answer;
    use super::install::common::{
        causes_of, commit, cwd, default_store_root, failure, now_ms, pinned_toolchain, store_environment, token,
    };
    use crate::contracts::exit;
    use crate::generated::store::STORE_PRUNE_REACQUISITION_WARNING;

    if arguments.command == "path" {
        let report = store_path(&store_environment()?).ok()?;
        return Some(Answer::stdout(if arguments.json {
            encode_store_path_report(&report)
        } else {
            render_store_path_report(&report)
        }));
    }
    let store_root = default_store_root()?;
    let root_fn = move || Some(store_root.clone());
    // `CurrentToolchain.inspect` runs only when a registered project is inspected, before the project is read: the
    // engines are verified then (once), and a failure fails the status as the CLI's does, which hands the run off.
    // `commit` keeps the records at the end of the decide phase, which reads only.
    let verified: std::cell::Cell<Option<bool>> = std::cell::Cell::new(None);
    let records: std::cell::RefCell<Option<crate::engines::Records>> = std::cell::RefCell::new(None);
    let toolchain_fn = || {
        let ok = verified.get().unwrap_or_else(|| {
            let verification = crate::engines::toolchain().map(|toolchain| toolchain.records);
            let ok = verification.is_some();
            *records.borrow_mut() = verification;
            verified.set(Some(ok));
            ok
        });
        ok.then(pinned_toolchain)
    };
    let mut token_fn = token;
    let mut runtime = StoreMaintenanceRuntime {
        default_store_root: &root_fn,
        current_toolchain: &toolchain_fn,
        ops: Ops::default(),
        token: &mut token_fn,
        now_ms: &now_ms,
    };
    let states = NodeStateInspector {
        cwd: cwd()?,
        tools_version: Some(crate::CLI_VERSION.to_owned()),
    };
    let decided = || -> Option<erden_store::commit::Committed> {
        if verified.get() == Some(false) {
            return None;
        }
        Some(commit(records.borrow_mut().take()))
    };
    // Read-only: the status.
    let status = store_status(&states, &runtime).ok()?;
    if arguments.command == "status" {
        decided()?;
        let mut answer = Answer::stdout(if arguments.json {
            encode_store_status_report(&status)
        } else {
            render_store_status_report(&status)
        });
        if status.outcome != "healthy" {
            answer.code = exit::SEMANTIC_FAILURE;
        }
        return Some(answer);
    }
    if arguments.dry_run {
        // Read-only too: the plan, from a status of its own.
        let report = store_prune(&states, &mut runtime, PruneMode::DryRun).ok()?;
        decided()?;
        return Some(Answer::stdout(if arguments.json {
            encode_store_prune_report(&report)
        } else {
            render_store_prune_report(&report)
        }));
    }
    let takes_as_is = status.transaction == "idle"
        && status.stale.is_empty()
        && status.corrupt_registrations.is_empty()
        && status.busy_registrations.is_empty()
        && status.busy_objects.is_empty()
        && status.corrupt_objects.is_empty();
    if !takes_as_is {
        return None;
    }
    let committed = decided()?;
    // From here the prune writes, and finishes as the CLI would: the CLI writes the warning before it starts, then the
    // report or the failure.
    {
        use std::io::Write;
        let mut stderr = std::io::stderr().lock();
        let _ = stderr.write_all(format!("{STORE_PRUNE_REACQUISITION_WARNING}\n").as_bytes());
        let _ = stderr.flush();
    }
    Some(match store_prune(&states, &mut runtime, PruneMode::Prune(&committed)) {
        Ok(report) => Answer::stdout(if arguments.json {
            encode_store_prune_report(&report)
        } else {
            render_store_prune_report(&report)
        }),
        Err(error) => failure(
            "store prune",
            arguments.json,
            error.code.as_str(),
            &error.message,
            &render_store_maintenance_error(&error),
            &causes_of(&error.causes),
        )?,
    })
}
