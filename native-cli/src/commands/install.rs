//! `erden install [<project>]`: `installCommand` in apps/cli/src/main.ts, over native-store.
//!
//! Usage errors are answered on every platform. An install is answered when a read-only look at the project and the
//! store shows it needs nothing from the network: the project's dependency state inspects cleanly (no transaction left
//! behind), its lock is canonical and current (or the manifest has no dependencies and frozen lockfile mode is off),
//! every package the lock names is in the store, verified and not busy, and the project's `.erden` is absent or an
//! authenticated install the materialization takes (no interrupted stage or backup). A networked install of a manifest
//! that names a registry is the Node.js CLI's too (`refuseWebsiteRegistry`). Only then are the bundled engines
//! verified; past the first write the install finishes as the CLI would, including the failure it reports and the
//! errors below it. The rest is the Node.js CLI's.

pub mod common;

use self::common::{mark_once, require_value, usage};
use super::{Invocation, Outcome};

pub const NAMES: &[&str] = &["install"];

/// The flags and project directory `installCommand` accepts.
#[cfg_attr(
    not(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu")),
    allow(dead_code)
)]
struct InstallArguments {
    offline: bool,
    frozen_lockfile: bool,
    json: bool,
    config: Option<String>,
    project: Option<String>,
}

fn install_arguments(rest: &[String]) -> Result<InstallArguments, String> {
    let mut seen = Vec::new();
    let mut parsed = InstallArguments {
        offline: false,
        frozen_lockfile: false,
        json: false,
        config: None,
        project: None,
    };
    let mut positional: Vec<String> = Vec::new();
    let mut index = 0;
    while index < rest.len() {
        let argument = &rest[index];
        if argument == "--offline" {
            mark_once(&mut seen, "--offline")?;
            parsed.offline = true;
        } else if argument == "--frozen-lockfile" {
            mark_once(&mut seen, "--frozen-lockfile")?;
            parsed.frozen_lockfile = true;
        } else if argument == "--json" {
            mark_once(&mut seen, "--json")?;
            parsed.json = true;
        } else if argument == "--config" {
            mark_once(&mut seen, "--config")?;
            parsed.config = Some(require_value(rest, index, "--config")?);
            index += 1;
        } else if argument.starts_with('-') {
            return Err(format!("unknown install flag: {argument}"));
        } else {
            positional.push(argument.clone());
        }
        index += 1;
    }
    if positional.len() > 1 {
        return Err("install accepts at most one project directory".to_owned());
    }
    if parsed.config.is_some() && !positional.is_empty() {
        return Err("install cannot combine a project directory with --config".to_owned());
    }
    parsed.project = positional.pop();
    Ok(parsed)
}

pub fn run(invocation: &Invocation) -> Outcome {
    match install_arguments(invocation.rest) {
        Ok(arguments) => native(&arguments).map_or(Outcome::HandOff, Outcome::Answered),
        Err(message) => usage(invocation.name, invocation.rest, &message),
    }
}

#[cfg(not(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu")))]
fn native(_arguments: &InstallArguments) -> Option<super::Answer> {
    None
}

#[cfg(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu"))]
fn native(arguments: &InstallArguments) -> Option<super::Answer> {
    use erden_store::contracts::lock::consistency::make_empty_lockfile;
    use erden_store::dependencies::registry::UnavailableDependencyRegistry;
    use erden_store::dependencies::resolver::RegistrySource;
    use erden_store::project_dependency_state::{InspectStateInput, inspect_project_dependency_state, lock_projection};
    use erden_store::project_install::{
        InstallOptions, InstallRegistry, InstallRuntime, encode_install_report, install_project,
        node_transaction_residue, render_install_error, render_install_report,
    };
    use erden_store::project_lock::ProjectLockInspection;
    use erden_store::store::fsops::Ops;
    use erden_store::store::txn::inspect_lock_availability;

    use self::common::{
        causes_of, commit, cwd, default_store_root, failure, installed_closure_takes, now_ms, pinned_toolchain,
        selection, token, verify_engines,
    };

    let toolchain = pinned_toolchain();
    let cwd = cwd()?;
    let store_root = default_store_root()?;
    let (from, manifest_path) = selection(&cwd, arguments.project.as_deref(), arguments.config.as_deref());
    let tools_version = Some(crate::CLI_VERSION.to_owned());

    // The decide phase reads only: every check that can hand the run off comes before `commit`. The CLI verifies the
    // engines first; the project and store checks here only read, so their place relative to it changes nothing.
    let state = inspect_project_dependency_state(&InspectStateInput {
        from: from.clone(),
        explicit_path: manifest_path.clone(),
        cwd: cwd.clone(),
        toolchain: toolchain.clone(),
        tools_version: tools_version.clone(),
    })
    .ok()?;
    let manifest = &state.project.manifest;
    if !arguments.offline && manifest.registry.is_some() {
        return None;
    }
    let lock = match &state.lock_inspection {
        ProjectLockInspection::Available { lock, .. } => lock.clone(),
        _ if arguments.frozen_lockfile || !manifest.dependencies.is_empty() => return None,
        _ => make_empty_lockfile(&lock_projection(manifest), &toolchain).ok()?,
    };
    // The engines must be the pinned ones, as the CLI verifies them (`CurrentToolchain.inspect`).
    let records = verify_engines()?;
    // Without reclaiming: the install itself reclaims a stale download stage, as the CLI does, once committed.
    let availability = inspect_lock_availability(&Ops::default(), &store_root, &lock).ok()?;
    if availability.status != "available" || !availability.busy.is_empty() {
        return None;
    }
    if !installed_closure_takes(&state.project.project_root, &lock) {
        return None;
    }
    let committed = commit(Some(records));

    // From here the install writes, and finishes as the CLI would. The registry is never asked: every package is in
    // the store.
    let unavailable = UnavailableDependencyRegistry;
    let registry = InstallRegistry {
        source: RegistrySource::LegacyCatalog(&unavailable),
        archives: &unavailable,
    };
    let root_fn = move || Some(store_root.clone());
    let toolchain_fn = move || Some(toolchain.clone());
    let residue_cwd = cwd.clone();
    let residue_fn = move |from: Option<&str>, manifest_path: Option<&str>| {
        node_transaction_residue(&residue_cwd, from, manifest_path)
    };
    let mut token_fn = token;
    let mut state_token_fn = token;
    let mut runtime = InstallRuntime {
        cwd,
        tools_version,
        default_store_root: &root_fn,
        current_toolchain: &toolchain_fn,
        ops: Ops::default(),
        token: &mut token_fn,
        state_token: &mut state_token_fn,
        now_ms: &now_ms,
        transaction_residue: Some(&residue_fn),
    };
    let options = InstallOptions {
        from,
        manifest_path,
        store_root: None,
        offline: arguments.offline,
        frozen_lockfile: arguments.frozen_lockfile,
    };
    Some(match install_project(&committed, &options, &registry, &mut runtime) {
        Ok(report) => super::Answer::stdout(if arguments.json {
            encode_install_report(&report)
        } else {
            render_install_report(&report)
        }),
        Err(error) => failure(
            "install",
            arguments.json,
            error.code.as_str(),
            &error.message,
            &render_install_error(&error),
            &causes_of(&error.causes),
        )?,
    })
}
