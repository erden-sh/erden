//! packages/project/src/install: `erden install`. It locks the project when its lock is missing or stale (resolving
//! against the registry, or the canonical empty lock), registers the project with the store, acquires every missing
//! or corrupt locked archive and materializes the exact closure into the project's `.erden/`.

use sha2::{Digest, Sha256};

use crate::commit::Committed;
use crate::contracts::lock::consistency::make_empty_lockfile;
use crate::contracts::lock::{LockToolchain, LockfileV1, serialize_lockfile_bytes};
use crate::contracts::manifest::rules::MANIFEST_FILENAMES;
use crate::dependencies::errors::DependencyResolutionErrorCode;
use crate::dependencies::registry::DependencyArchiveReader;
use crate::dependencies::resolver::{
    DependencyResolverLimitOverrides, RegistrySource, ResolveDependenciesInput, resolve_with_source,
};
use crate::js::terminal_text;
use crate::jsonv::{JsonValue, number, object, string, strings};
use crate::node_path::posix;
use crate::project_dependency_state::write::{
    ManifestWrite, RecoverStateInput, WriteStateInput, recover_project_dependency_state,
    write_project_dependency_state,
};
use crate::project_dependency_state::{
    InspectStateInput, StateErrorCode, StateInspection, inspect_project_dependency_state,
    lock_projection, recheck_project_dependency_state,
};
use crate::project_lock::ProjectLockInspection;
use crate::store::error::Cause;
use crate::store::fsops::Ops;
use crate::store::materialize::{MaterializeLockInput, materialize};
use crate::store::prune::Effects;
use crate::store::put::{ArchiveSource, PutPackageInput, put_package, repair_package};
use crate::store::reference::{RefreshProjectReferenceInput, refresh_project_reference};
use crate::store::txn::{LockAvailability, verify_lock_availability};

pub const INSTALL_REPORT_VERSION: &str = "erden.install-report/v1";
const TRANSACTION_RESIDUE_PREFIX: &str = ".erden.dependencies.";
const MAXIMUM_RESIDUE_SEARCH_DEPTH: usize = 64;

/// `InstallProjectErrorCode`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InstallErrorCode {
    InvalidInput,
    ManifestUnavailable,
    ToolchainUnavailable,
    LockInvalid,
    FrozenLockRequired,
    OfflineLockRequired,
    ResolutionFailed,
    RegistryUnavailable,
    PackagesUnavailable,
    StoreFailure,
    TransactionPending,
}

impl InstallErrorCode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::InvalidInput => "INSTALL_PROJECT_INVALID_INPUT",
            Self::ManifestUnavailable => "INSTALL_PROJECT_MANIFEST_UNAVAILABLE",
            Self::ToolchainUnavailable => "INSTALL_PROJECT_TOOLCHAIN_UNAVAILABLE",
            Self::LockInvalid => "INSTALL_PROJECT_LOCK_INVALID",
            Self::FrozenLockRequired => "INSTALL_PROJECT_FROZEN_LOCK_REQUIRED",
            Self::OfflineLockRequired => "INSTALL_PROJECT_OFFLINE_LOCK_REQUIRED",
            Self::ResolutionFailed => "INSTALL_PROJECT_RESOLUTION_FAILED",
            Self::RegistryUnavailable => "INSTALL_PROJECT_REGISTRY_UNAVAILABLE",
            Self::PackagesUnavailable => "INSTALL_PROJECT_PACKAGES_UNAVAILABLE",
            Self::StoreFailure => "INSTALL_PROJECT_STORE_FAILURE",
            Self::TransactionPending => "INSTALL_PROJECT_TRANSACTION_PENDING",
        }
    }
}

/// `InstallProjectError`, with the extra truth of `InstallProjectUnavailableError` and
/// `InstallProjectTransactionPendingError`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstallError {
    pub code: InstallErrorCode,
    pub message: String,
    /// The sorted issue set of an `InstallProjectUnavailableError`.
    pub availability: Option<Box<LockAvailability>>,
    /// The residue basenames of an `InstallProjectTransactionPendingError`.
    pub residue: Option<Vec<String>>,
    /// The errors below it (`cause`), outermost first.
    pub causes: Vec<Cause>,
}

impl InstallError {
    /// The same error, with `causes` below it (`mapFailure`'s third constructor argument).
    fn caused_by(mut self, causes: Vec<Cause>) -> Self {
        self.causes = causes;
        self
    }

    /// This error and the errors below it, as the cause chain of an error that wraps it.
    pub fn chain(&self) -> Vec<Cause> {
        let mut chain = vec![Cause::new(self.code.as_str(), self.message.clone())];
        chain.extend(self.causes.iter().cloned());
        chain
    }
}

fn error(code: InstallErrorCode, message: impl Into<String>) -> InstallError {
    InstallError {
        code,
        message: message.into(),
        availability: None,
        residue: None,
        causes: Vec::new(),
    }
}

/// `new InstallProjectUnavailableError(availability)`.
fn unavailable(availability: &LockAvailability) -> InstallError {
    let mut sorted = availability.clone();
    sorted.missing.sort();
    sorted.corrupt.sort();
    sorted.busy.sort();
    InstallError {
        availability: Some(Box::new(sorted)),
        ..error(
            InstallErrorCode::PackagesUnavailable,
            "The exact locked package closure is not locally available",
        )
    }
}

fn is_residue_name(name: &str) -> bool {
    name.strip_prefix(TRANSACTION_RESIDUE_PREFIX)
        .is_some_and(|rest| {
            (1..=200).contains(&rest.len())
                && rest
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
        })
}

/// `new InstallProjectTransactionPendingError(residue)`.
fn transaction_pending(residue: Vec<String>) -> InstallError {
    let mut names: Vec<String> = residue
        .into_iter()
        .filter(|name| is_residue_name(name))
        .collect();
    names.sort();
    names.dedup();
    InstallError {
        residue: Some(names),
        ..error(
            InstallErrorCode::TransactionPending,
            "An interrupted install left dependency transaction files that could not be recovered safely",
        )
    }
}

/// `InstallProjectOptions`, with the process context the TypeScript reads implicitly.
#[derive(Debug, Clone, Default)]
pub struct InstallOptions {
    pub from: Option<String>,
    pub manifest_path: Option<String>,
    pub store_root: Option<String>,
    pub offline: bool,
    pub frozen_lockfile: bool,
}

/// `transactionResidue(from, manifestPath)`.
pub type ResidueLister = dyn Fn(Option<&str>, Option<&str>) -> Vec<String>;

/// The install runtime: the process context, the store policy and its effects.
pub struct InstallRuntime<'a> {
    /// `process.cwd()`.
    pub cwd: String,
    pub tools_version: Option<String>,
    /// `defaultStoreRoot` (None when the environment names none).
    pub default_store_root: &'a dyn Fn() -> Option<String>,
    /// `CurrentToolchain.inspect` (None when it fails).
    pub current_toolchain: &'a dyn Fn() -> Option<LockToolchain>,
    pub ops: Ops,
    /// The store's transaction-token source.
    pub token: &'a mut dyn FnMut() -> String,
    /// The project state's transaction-token source.
    pub state_token: &'a mut dyn FnMut() -> String,
    pub now_ms: &'a dyn Fn() -> i128,
    /// `transactionResidue` (None when the runtime does not name leftovers).
    pub transaction_residue: Option<&'a ResidueLister>,
}

/// `nodeTransactionResidue`: the `.erden.dependencies.*` basenames in the project directory, best effort.
pub fn node_transaction_residue(
    cwd: &str,
    from: Option<&str>,
    manifest_path: Option<&str>,
) -> Vec<String> {
    let start = posix::resolve(&[cwd, from.unwrap_or(cwd)]).unwrap_or_else(|| cwd.to_owned());
    let mut directory = match manifest_path {
        None => start,
        Some(path) => {
            posix::dirname(&posix::resolve(&[start.as_str(), path]).unwrap_or(start.clone()))
        }
    };
    for _ in 0..MAXIMUM_RESIDUE_SEARCH_DEPTH {
        let Ok(entries) = std::fs::read_dir(&directory) else {
            return Vec::new();
        };
        let mut names = Vec::new();
        for entry in entries {
            let Ok(entry) = entry else {
                return Vec::new();
            };
            names.push(entry.file_name().to_string_lossy().into_owned());
        }
        let mut residue: Vec<String> = names
            .iter()
            .filter(|name| name.starts_with(TRANSACTION_RESIDUE_PREFIX))
            .cloned()
            .collect();
        residue.sort();
        if !residue.is_empty()
            || manifest_path.is_some()
            || names
                .iter()
                .any(|name| MANIFEST_FILENAMES.contains(&name.as_str()))
        {
            return residue;
        }
        let parent = posix::dirname(&directory);
        if parent == directory {
            return Vec::new();
        }
        directory = parent;
    }
    Vec::new()
}

/// `InstallProjectReport`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstallReport {
    pub project_canonical_iri: String,
    pub project_alias: String,
    pub offline: bool,
    pub frozen_lockfile: bool,
    /// `existing` or `written`.
    pub lock_status: &'static str,
    /// `clean` or `cleanup-residue-retained`.
    pub lock_cleanup: &'static str,
    pub lock_sha256: String,
    pub total: usize,
    pub reused: Vec<String>,
    pub fetched: Vec<String>,
    pub repaired: Vec<String>,
    /// `materialized` or `hit`.
    pub materialization_status: &'static str,
    pub materialization_cleanup: &'static str,
    pub clone: usize,
    pub hardlink: usize,
    pub copy: usize,
}

/// `encodeInstallProjectReport`.
pub fn encode_install_report(report: &InstallReport) -> String {
    let count = |value: usize| number(value as f64);
    let value = object(vec![
        (
            "lock",
            object(vec![
                ("cleanup", string(report.lock_cleanup)),
                ("sha256", string(&report.lock_sha256)),
                ("status", string(report.lock_status)),
            ]),
        ),
        (
            "materialization",
            object(vec![
                ("cleanup", string(report.materialization_cleanup)),
                ("status", string(report.materialization_status)),
                (
                    "strategies",
                    object(vec![
                        ("clone", count(report.clone)),
                        ("copy", count(report.copy)),
                        ("hardlink", count(report.hardlink)),
                    ]),
                ),
            ]),
        ),
        (
            "mode",
            object(vec![
                ("frozenLockfile", JsonValue::Bool(report.frozen_lockfile)),
                ("offline", JsonValue::Bool(report.offline)),
            ]),
        ),
        ("outcome", string("installed")),
        (
            "packages",
            object(vec![
                ("fetched", strings(&report.fetched)),
                ("repaired", strings(&report.repaired)),
                ("reused", strings(&report.reused)),
                ("total", count(report.total)),
            ]),
        ),
        (
            "project",
            object(vec![
                ("alias", string(&report.project_alias)),
                ("canonicalIri", string(&report.project_canonical_iri)),
            ]),
        ),
        ("schema", string(INSTALL_REPORT_VERSION)),
    ]);
    format!("{}\n", value.stringify())
}

/// `renderInstallProjectReport`.
pub fn render_install_report(report: &InstallReport) -> String {
    format!(
        "Installed {} ({})\nLock: {} {} ({})\nPackages: {} total, {} reused, {} fetched, {} repaired\nMaterialization: {} ({}; clone {}, hardlink {}, copy {})\n",
        terminal_text(&report.project_alias),
        terminal_text(&report.project_canonical_iri),
        report.lock_status,
        report.lock_sha256,
        report.lock_cleanup,
        report.total,
        report.reused.len(),
        report.fetched.len(),
        report.repaired.len(),
        report.materialization_status,
        report.materialization_cleanup,
        report.clone,
        report.hardlink,
        report.copy,
    )
}

/// `renderInstallProjectError`.
pub fn render_install_error(failure: &InstallError) -> String {
    let mut lines = vec![format!(
        "Erden install failed [{}]: {}",
        terminal_text(failure.code.as_str()),
        terminal_text(&failure.message)
    )];
    if let Some(availability) = &failure.availability {
        lines.extend(
            availability
                .missing
                .iter()
                .map(|digest| format!("- missing {digest}")),
        );
        lines.extend(
            availability
                .corrupt
                .iter()
                .map(|digest| format!("- corrupt {digest}")),
        );
        lines.extend(
            availability
                .busy
                .iter()
                .map(|digest| format!("- busy {digest}")),
        );
        if !availability.busy.is_empty() {
            lines.push("A busy package is being downloaded by another erden, or its download stopped less than 10 minutes ago; erden install clears a stopped one after that, so run it again then.".to_owned());
        }
    }
    if let Some(residue) = &failure.residue {
        lines.extend(
            residue
                .iter()
                .map(|name| format!("- leftover {}", terminal_text(name))),
        );
        lines.push("Check that the project manifest and erden.lock are the versions you want, delete the leftover .erden.dependencies.* files in the project directory, then run erden install again.".to_owned());
    }
    format!("{}\n", lines.join("\n"))
}

fn lock_invalid(message: &str) -> InstallError {
    error(InstallErrorCode::LockInvalid, message)
}

/// `stateInspectFailure`.
fn state_inspect_failure(code: StateErrorCode) -> InstallError {
    if code == StateErrorCode::ManifestUnavailable {
        error(
            InstallErrorCode::ManifestUnavailable,
            "The project manifest could not be located, decoded, or authenticated",
        )
    } else {
        lock_invalid("The project manifest and erden.lock could not be authenticated")
    }
}

/// `rootIdentityChange`.
fn root_identity_change(
    inspection: &ProjectLockInspection,
    canonical_iri: &str,
    alias: &str,
) -> String {
    match inspection {
        ProjectLockInspection::Stale { lock, .. }
            if lock.root.alias != alias || lock.root.canonical_iri != canonical_iri =>
        {
            format!(
                " (erden.lock was written for root {} <{}>, but the manifest now names {alias} <{canonical_iri}>)",
                lock.root.alias, lock.root.canonical_iri
            )
        }
        _ => String::new(),
    }
}

/// `resolutionFailure`: every refinement has the resolution error below it.
fn resolution_failure(
    cause: &crate::dependencies::errors::DependencyResolutionError,
) -> InstallError {
    resolution_refinement(cause).caused_by(cause.chain())
}

fn resolution_refinement(
    cause: &crate::dependencies::errors::DependencyResolutionError,
) -> InstallError {
    use DependencyResolutionErrorCode as Code;
    if cause.caused_by_unavailable_registry() {
        return error(
            InstallErrorCode::RegistryUnavailable,
            "No production dependency registry transport is configured",
        );
    }
    match cause.code {
        Code::ToolchainIncompatible | Code::ExistingLockMismatch => {
            error(InstallErrorCode::ResolutionFailed, cause.message.clone())
        }
        Code::AliasNotFound | Code::MissingVersion => error(
            InstallErrorCode::ResolutionFailed,
            format!(
                "The dependency closure could not be resolved: {}",
                cause.message
            ),
        ),
        _ => error(
            InstallErrorCode::ResolutionFailed,
            "The dependency closure could not be resolved",
        ),
    }
}

/// `ResolverRegistrySource` and the archive reader install acquires locked archives through.
pub struct InstallRegistry<'a> {
    pub source: RegistrySource<'a>,
    pub archives: &'a dyn DependencyArchiveReader,
}

/// `InstallProjectService.install`.
pub fn install_project(
    committed: &Committed,
    options: &InstallOptions,
    registry: &InstallRegistry<'_>,
    runtime: &mut InstallRuntime<'_>,
) -> Result<InstallReport, InstallError> {
    let toolchain = (runtime.current_toolchain)().ok_or_else(|| {
        error(
            InstallErrorCode::ToolchainUnavailable,
            "The current dependency toolchain is unavailable",
        )
    })?;
    let selection = InspectStateInput {
        from: options.from.clone(),
        explicit_path: options.manifest_path.clone(),
        cwd: runtime.cwd.clone(),
        toolchain: toolchain.clone(),
        tools_version: runtime.tools_version.clone(),
    };
    let mut state = match inspect_project_dependency_state(&selection) {
        Ok(state) => state,
        Err(cause) if cause.code == StateErrorCode::TransactionPresent => {
            recover_project_dependency_state(
                committed,
                &RecoverStateInput {
                    from: selection.from.clone(),
                    explicit_path: selection.explicit_path.clone(),
                    project_root: None,
                    cwd: selection.cwd.clone(),
                    toolchain: toolchain.clone(),
                    tools_version: selection.tools_version.clone(),
                },
            )
            .map_err(|recovery_error| {
                let residue = runtime
                    .transaction_residue
                    .map(|residue| {
                        residue(options.from.as_deref(), options.manifest_path.as_deref())
                    })
                    .unwrap_or_default();
                transaction_pending(residue).caused_by(recovery_error.chain())
            })?
        }
        Err(cause) => return Err(state_inspect_failure(cause.code).caused_by(cause.chain())),
    };
    let initial_revision = state.revision.clone();
    let prepared = (|| -> Result<(StateInspection, &'static str), InstallError> {
        if matches!(
            state.lock_inspection,
            ProjectLockInspection::Available { .. }
        ) {
            return Ok((state.clone(), "existing"));
        }
        let manifest = &state.project.manifest;
        let root_change = root_identity_change(
            &state.lock_inspection,
            &manifest.canonical_iri,
            &manifest.alias,
        );
        if options.frozen_lockfile {
            return Err(error(
                InstallErrorCode::FrozenLockRequired,
                if root_change.is_empty() {
                    "A canonical matching erden.lock is required by frozen-lockfile mode".to_owned()
                } else {
                    format!(
                        "A canonical matching erden.lock is required by frozen-lockfile mode{root_change}; run erden install without --frozen-lockfile to re-lock the renamed root, then commit erden.lock"
                    )
                },
            ));
        }
        let lock = if manifest.dependencies.is_empty() {
            make_empty_lockfile(&lock_projection(manifest), &toolchain).map_err(|_| {
                error(
                    InstallErrorCode::ResolutionFailed,
                    "The canonical empty dependency closure could not be resolved",
                )
            })?
        } else {
            if options.offline {
                return Err(error(
                    InstallErrorCode::OfflineLockRequired,
                    if root_change.is_empty() {
                        "Offline install requires a canonical matching erden.lock for nonempty dependencies".to_owned()
                    } else {
                        format!(
                            "Offline install requires a canonical matching erden.lock for nonempty dependencies{root_change}; run erden install without --offline to re-lock the renamed root"
                        )
                    },
                ));
            }
            let existing = match &state.lock_inspection {
                ProjectLockInspection::Stale { lock, .. } => Some(lock),
                _ => None,
            };
            resolve_with_source(
                ResolveDependenciesInput {
                    manifest,
                    toolchain: &toolchain,
                    existing_lock: existing,
                    selection: None,
                    limits: DependencyResolverLimitOverrides::default(),
                },
                registry.source,
            )
            .map_err(|cause| resolution_failure(&cause))?
            .lock
        };
        let written = write_project_dependency_state(
            committed,
            &WriteStateInput {
                revision: &state.revision,
                manifest: ManifestWrite::Preserve,
                lock,
            },
            runtime.state_token,
        )
        .map_err(|cause| {
            lock_invalid("The canonical project dependency state could not be published")
                .caused_by(cause.chain())
        })?;
        Ok((written.state, "written"))
    })();
    let (prepared_state, lock_status) = match prepared {
        Ok(prepared) => prepared,
        Err(failure) => {
            recheck_project_dependency_state(&initial_revision).map_err(|cause| {
                lock_invalid(
                    "The project dependency state changed while install was preparing its lock",
                )
                .caused_by(cause.chain())
            })?;
            return Err(failure);
        }
    };
    state = prepared_state;
    install_committed(
        committed,
        &state,
        &toolchain,
        options,
        lock_status,
        registry.archives,
        runtime,
    )
}

pub(crate) fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// `runInstallCommittedState`.
pub(crate) fn install_committed(
    committed: &Committed,
    state: &StateInspection,
    toolchain: &LockToolchain,
    options: &InstallOptions,
    lock_status: &'static str,
    archives: &dyn DependencyArchiveReader,
    runtime: &mut InstallRuntime<'_>,
) -> Result<InstallReport, InstallError> {
    let ProjectLockInspection::Available { lock, .. } = &state.lock_inspection else {
        return Err(lock_invalid(
            "A canonical matching erden.lock is required before installation",
        ));
    };
    let outcome = install_locked(
        committed,
        state,
        lock,
        toolchain,
        options,
        lock_status,
        archives,
        runtime,
    );
    recheck_project_dependency_state(&state.revision).map_err(|cause| {
        lock_invalid("The project dependency state changed while install was running")
            .caused_by(cause.chain())
    })?;
    outcome
}

#[allow(clippy::too_many_arguments)]
fn install_locked(
    committed: &Committed,
    state: &StateInspection,
    lock: &LockfileV1,
    toolchain: &LockToolchain,
    options: &InstallOptions,
    lock_status: &'static str,
    archives: &dyn DependencyArchiveReader,
    runtime: &mut InstallRuntime<'_>,
) -> Result<InstallReport, InstallError> {
    let store_failure = |message: &str| error(InstallErrorCode::StoreFailure, message);
    let store_root = match &options.store_root {
        Some(root) => root.clone(),
        None => (runtime.default_store_root)().ok_or_else(|| {
            error(
                InstallErrorCode::InvalidInput,
                "The local package store root is unavailable",
            )
        })?,
    };
    let project = &state.project;
    recheck_project_dependency_state(&state.revision).map_err(|cause| {
        lock_invalid("The project dependency state changed before store registration")
            .caused_by(cause.chain())
    })?;
    let ops = runtime.ops;
    refresh_project_reference(
        committed,
        &ops,
        &RefreshProjectReferenceInput {
            store_root: store_root.clone(),
            project_root: project.project_root.clone(),
            manifest_path: project.file_path.clone(),
            manifest_sha256: sha256_hex(&state.manifest_bytes),
            lock: lock.clone(),
        },
        &mut Effects {
            token: runtime.token,
            now_ms: (runtime.now_ms)(),
        },
    )
    .map_err(|cause| {
        store_failure("The project store reference could not be refreshed safely")
            .caused_by(cause.chain())
    })?;
    recheck_project_dependency_state(&state.revision).map_err(|cause| {
        lock_invalid("The project dependency state changed while its store reference was refreshed")
            .caused_by(cause.chain())
    })?;
    let availability =
        verify_lock_availability(committed, &ops, &store_root, lock, (runtime.now_ms)()).map_err(
            |cause| {
                store_failure("The local package store could not be verified")
                    .caused_by(cause.chain())
            },
        )?;
    if !availability.busy.is_empty() || (options.offline && availability.status == "unavailable") {
        return Err(unavailable(&availability));
    }
    let mut fetched: Vec<String> = Vec::new();
    let mut repaired: Vec<String> = Vec::new();
    let mut missing_or_corrupt: Vec<String> = availability
        .missing
        .iter()
        .chain(availability.corrupt.iter())
        .cloned()
        .collect();
    missing_or_corrupt.sort();
    missing_or_corrupt.dedup();
    if !missing_or_corrupt.is_empty() {
        let Some(origin) = &lock.registry_origin else {
            return Err(unavailable(&availability));
        };
        for digest in &missing_or_corrupt {
            let node = lock
                .packages
                .iter()
                .find(|node| &node.archive_sha256 == digest)
                .ok_or_else(|| {
                    store_failure(
                        "Store availability referenced a digest outside the canonical lock",
                    )
                })?
                .clone();
            let repair = availability.corrupt.contains(digest);
            let archive = archives
                .fetch_archive(origin, &node)
                .map_err(|_| {
                    error(
                        InstallErrorCode::RegistryUnavailable,
                        "The dependency registry could not provide a locked archive",
                    )
                })?
                .ok_or_else(|| {
                    error(
                        InstallErrorCode::RegistryUnavailable,
                        "The dependency registry does not contain an exact locked archive",
                    )
                })?;
            let input = PutPackageInput {
                store_root: store_root.clone(),
                expected: node,
                toolchain: toolchain.clone(),
                archive: ArchiveSource::Bytes(archive),
            };
            let mut effects = Effects {
                token: runtime.token,
                now_ms: (runtime.now_ms)(),
            };
            if repair {
                repair_package(committed, &ops, input, &mut effects).map_err(|cause| {
                    store_failure("A corrupt locked package could not be repaired safely")
                        .caused_by(cause.chain())
                })?;
                repaired.push(digest.clone());
            } else {
                put_package(committed, &ops, input, &mut effects).map_err(|cause| {
                    store_failure("A locked package could not be ingested safely")
                        .caused_by(cause.chain())
                })?;
                fetched.push(digest.clone());
            }
        }
        let final_availability =
            verify_lock_availability(committed, &ops, &store_root, lock, (runtime.now_ms)())
                .map_err(|cause| {
                    store_failure("The acquired package closure could not be reverified")
                        .caused_by(cause.chain())
                })?;
        if final_availability.status == "unavailable" {
            return Err(unavailable(&final_availability));
        }
    }
    let materialized = materialize(
        committed,
        &ops,
        &MaterializeLockInput {
            store_root,
            project_root: project.project_root.clone(),
            lock: lock.clone(),
        },
        &mut Effects {
            token: runtime.token,
            now_ms: (runtime.now_ms)(),
        },
    )
    .map_err(|cause| {
        store_failure("The exact locked project closure could not be materialized")
            .caused_by(cause.chain())
    })?;
    let mut reused: Vec<String> = lock
        .packages
        .iter()
        .map(|node| node.archive_sha256.clone())
        .filter(|digest| !fetched.contains(digest) && !repaired.contains(digest))
        .collect();
    reused.sort();
    reused.dedup();
    fetched.sort();
    repaired.sort();
    let lock_sha256 = serialize_lockfile_bytes(lock)
        .map(|bytes| sha256_hex(&bytes))
        .map_err(|_| store_failure("The deterministic install report could not be constructed"))?;
    Ok(InstallReport {
        project_canonical_iri: project.manifest.canonical_iri.clone(),
        project_alias: project.manifest.alias.clone(),
        offline: options.offline,
        frozen_lockfile: options.frozen_lockfile,
        lock_status,
        lock_cleanup: "clean",
        lock_sha256,
        total: lock.packages.len(),
        reused,
        fetched,
        repaired,
        materialization_status: materialized.status,
        materialization_cleanup: materialized.cleanup,
        clone: materialized.strategies.clone,
        hardlink: materialized.strategies.hardlink,
        copy: materialized.strategies.copy,
    })
}
