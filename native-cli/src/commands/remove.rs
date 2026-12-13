//! `erden remove <identifier>`: `dependencyCommand` in apps/cli/src/main.ts, over native-store.
//!
//! Usage errors are answered on every platform. A removal is answered when a read-only look at the project and the
//! store shows it succeeds without the network: the identifier is an alias or canonical IRI, the project's dependency
//! state inspects cleanly (no transaction left behind) with a canonical current lock, exactly one direct dependency is
//! the one named and the manifest authors it, every package of the lock is in the store, verified and not busy (the
//! install after the commit then needs nothing else), and the project's `.erden` is absent or an authenticated install
//! the materialization takes. Only then are the bundled engines verified; past the first write the removal finishes as
//! the CLI would, including the failure it reports and the errors below it. The rest is the Node.js CLI's.

use super::install::common::{json_config_arguments, usage};
use super::{Invocation, Outcome};

pub const NAMES: &[&str] = &["remove"];

pub fn run(invocation: &Invocation) -> Outcome {
    let arguments = match json_config_arguments("remove", invocation.rest) {
        Ok(arguments) => arguments,
        Err(message) => return usage(invocation.name, invocation.rest, &message),
    };
    let [identifier] = arguments.positional.as_slice() else {
        return usage(
            invocation.name,
            invocation.rest,
            "remove requires exactly one dependency identifier",
        );
    };
    native(identifier, arguments.config.as_deref(), arguments.json).map_or(Outcome::HandOff, Outcome::Answered)
}

#[cfg(not(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu")))]
fn native(_identifier: &str, _config: Option<&str>, _json: bool) -> Option<super::Answer> {
    None
}

#[cfg(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu"))]
fn native(identifier: &str, config: Option<&str>, json: bool) -> Option<super::Answer> {
    use erden_store::contracts::identity::{is_canonical_ontology_iri, is_scoped_alias};
    use erden_store::dependencies::registry::UnavailableDependencyRegistry;
    use erden_store::dependencies::resolver::RegistrySource;
    use erden_store::project_dependencies::{
        DependencyOptions, encode_dependencies_report, remove_project_dependency, render_dependencies_error,
        render_dependencies_report,
    };
    use erden_store::project_dependency_state::{InspectStateInput, inspect_project_dependency_state};
    use erden_store::project_install::{InstallRegistry, InstallRuntime, node_transaction_residue};
    use erden_store::project_lock::ProjectLockInspection;
    use erden_store::store::fsops::Ops;
    use erden_store::store::txn::inspect_lock_availability;

    use super::install::common::{
        causes_of, commit, cwd, default_store_root, failure, installed_closure_takes, now_ms, pinned_toolchain,
        selection, token, verify_engines,
    };

    if !(is_scoped_alias(identifier) || is_canonical_ontology_iri(identifier)) {
        return None;
    }
    let toolchain = pinned_toolchain();
    let cwd = cwd()?;
    let store_root = default_store_root()?;
    let (from, manifest_path) = selection(&cwd, None, config);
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
    let ProjectLockInspection::Available { lock, .. } = &state.lock_inspection else {
        return None;
    };
    let exact: Vec<_> = lock
        .direct_dependencies
        .iter()
        .filter(|direct| direct.identifier == identifier)
        .collect();
    let named = if exact.is_empty() && is_canonical_ontology_iri(identifier) {
        lock.direct_dependencies
            .iter()
            .filter(|direct| direct.canonical_iri == identifier)
            .collect()
    } else {
        exact
    };
    let [direct] = named.as_slice() else {
        return None;
    };
    if !state
        .project
        .manifest
        .dependencies
        .iter()
        .any(|(key, _)| *key == direct.identifier)
    {
        return None;
    }
    // The engines must be the pinned ones, as the CLI verifies them (`CurrentToolchain.inspect`).
    let records = verify_engines()?;
    // Without reclaiming: the removal's install reclaims a stale download stage, as the CLI does, once committed.
    let availability = inspect_lock_availability(&Ops::default(), &store_root, lock).ok()?;
    if availability.status != "available" || !availability.busy.is_empty() {
        return None;
    }
    if !installed_closure_takes(&state.project.project_root, lock) {
        return None;
    }
    let committed = commit(Some(records));

    // From here the removal writes, and finishes as the CLI would. The registry is never asked: every package of the
    // pruned lock is in the store.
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
    let options = DependencyOptions {
        identifier: Some(identifier.to_owned()),
        range: None,
        from,
        manifest_path,
        store_root: None,
    };
    Some(match remove_project_dependency(&committed, &options, &registry, &mut runtime) {
        Ok(report) => super::Answer::stdout(if json {
            encode_dependencies_report(&report)
        } else {
            render_dependencies_report(&report)
        }),
        Err(error) => failure(
            "remove",
            json,
            error.code.as_str(),
            &error.message,
            &render_dependencies_error(&error),
            &causes_of(&error.causes),
        )?,
    })
}
