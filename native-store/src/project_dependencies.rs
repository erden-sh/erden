//! packages/project/src/project-dependencies: `erden add`, `erden remove` and `erden update`. Each edits the authored
//! dependency intent and the exact lock together in one dependency-state transaction, then installs the committed
//! closure.

use std::cmp::Ordering;

use erden_package_format::version_order::{compare_versions, is_supported_range};

use crate::commit::Committed;
use crate::contracts::identity::{is_canonical_ontology_iri, is_scoped_alias};
use crate::contracts::lock::projection::{ProjectionInput, manifest_dependency_projection_sha256};
use crate::contracts::lock::{
    LockCounts, LockToolchain, LockfileV1, decode_lockfile_value, serialize_lockfile_bytes,
};
use crate::contracts::manifest::ManifestV1;
use crate::contracts::manifest::parsers::normalize_manifest_v1;
use crate::contracts::manifest::serializers::manifest_to_js;
use crate::dependencies::errors::{DependencyResolutionError, DependencyResolutionErrorCode};
use crate::dependencies::resolver::{
    DependencyResolverLimitOverrides, DependencySelectionPolicy, ResolveDependenciesInput,
    resolve_with_source,
};
use crate::js::{compare_utf16, terminal_text};
use crate::jsonv::{JsonValue, number, object, string, strings};
use crate::project_dependency_state::write::{
    ManifestWrite, StateWriteResult, WriteStateInput, write_project_dependency_state,
};
use crate::project_dependency_state::{
    InspectStateInput, StateInspection, inspect_project_dependency_state,
    recheck_project_dependency_state,
};
use crate::project_install::{
    InstallOptions, InstallRegistry, InstallReport, InstallRuntime, install_committed, sha256_hex,
};
use crate::project_lock::ProjectLockInspection;
use crate::store::error::Cause;

pub const PROJECT_DEPENDENCIES_REPORT_VERSION: &str = "erden.dependency-change-report/v1";
pub const PROJECT_DEPENDENCY_UPDATE_REPORT_VERSION: &str = "erden.dependency-update-report/v1";

/// `ProjectDependenciesErrorCode`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DependenciesErrorCode {
    InvalidInput,
    StateUnavailable,
    LockRequired,
    RegistryRequired,
    RegistryUnavailable,
    RegistryIntegrity,
    ResolutionFailed,
    UpdateFrozenConflict,
    DuplicateCanonical,
    NotFound,
    AmbiguousIdentifier,
    CommitFailed,
    InstallFailed,
    CommittedNotInstalled,
    ReportInvalid,
}

impl DependenciesErrorCode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::InvalidInput => "PROJECT_DEPENDENCIES_INVALID_INPUT",
            Self::StateUnavailable => "PROJECT_DEPENDENCIES_STATE_UNAVAILABLE",
            Self::LockRequired => "PROJECT_DEPENDENCIES_LOCK_REQUIRED",
            Self::RegistryRequired => "PROJECT_DEPENDENCIES_REGISTRY_REQUIRED",
            Self::RegistryUnavailable => "PROJECT_DEPENDENCIES_REGISTRY_UNAVAILABLE",
            Self::RegistryIntegrity => "PROJECT_DEPENDENCIES_REGISTRY_INTEGRITY",
            Self::ResolutionFailed => "PROJECT_DEPENDENCIES_RESOLUTION_FAILED",
            Self::UpdateFrozenConflict => "PROJECT_DEPENDENCIES_UPDATE_FROZEN_CONFLICT",
            Self::DuplicateCanonical => "PROJECT_DEPENDENCIES_DUPLICATE_CANONICAL",
            Self::NotFound => "PROJECT_DEPENDENCIES_NOT_FOUND",
            Self::AmbiguousIdentifier => "PROJECT_DEPENDENCIES_AMBIGUOUS_IDENTIFIER",
            Self::CommitFailed => "PROJECT_DEPENDENCIES_COMMIT_FAILED",
            Self::InstallFailed => "PROJECT_DEPENDENCIES_INSTALL_FAILED",
            Self::CommittedNotInstalled => "PROJECT_DEPENDENCIES_COMMITTED_NOT_INSTALLED",
            Self::ReportInvalid => "PROJECT_DEPENDENCIES_REPORT_INVALID",
        }
    }
}

/// `ProjectDependenciesError` and its committed and frozen-conflict refinements.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DependenciesError {
    pub code: DependenciesErrorCode,
    pub message: String,
    /// `ProjectDependenciesCommittedError.committed`: the manifest and lock digests.
    pub committed: Option<(String, String)>,
    /// `ProjectDependenciesFrozenConflictError.frozenCanonicalIris`.
    pub frozen_canonical_iris: Option<Vec<String>>,
    /// The errors below it (`cause`), outermost first.
    pub causes: Vec<Cause>,
}

impl DependenciesError {
    /// This error and the errors below it, as the cause chain of an error that wraps it.
    pub fn chain(&self) -> Vec<Cause> {
        let mut chain = vec![Cause::new(self.code.as_str(), self.message.clone())];
        chain.extend(self.causes.iter().cloned());
        chain
    }
}

fn error(code: DependenciesErrorCode, message: impl Into<String>) -> DependenciesError {
    DependenciesError {
        code,
        message: message.into(),
        committed: None,
        frozen_canonical_iris: None,
        causes: Vec::new(),
    }
}

/// `new ProjectDependenciesError(code, message, cause)`, as `mapFailure` builds it.
fn fail_caused<T>(code: DependenciesErrorCode, message: &str, causes: Vec<Cause>) -> Outcome<T> {
    Err(Box::new(DependenciesError {
        causes,
        ..error(code, message)
    }))
}

type Outcome<T> = Result<T, Box<DependenciesError>>;

fn fail<T>(code: DependenciesErrorCode, message: impl Into<String>) -> Outcome<T> {
    Err(Box::new(error(code, message)))
}

/// `new ProjectDependenciesCommittedError(stateDigest(write), cause)`.
fn committed_error(write: &StateWriteResult, causes: Vec<Cause>) -> Box<DependenciesError> {
    Box::new(DependenciesError {
        committed: Some((write.manifest.sha256.clone(), write.lock.sha256.clone())),
        causes,
        ..error(
            DependenciesErrorCode::CommittedNotInstalled,
            "Dependency intent was committed, but its exact installation did not complete; run erden install to retry",
        )
    })
}

/// `parseAddDependencySpec`.
pub fn parse_add_dependency_spec(input: &str) -> Option<(String, String)> {
    let mut end = input.len();
    while let Some(index) = input[..end].rfind('@') {
        if index == 0 {
            break;
        }
        let (identifier, range) = (&input[..index], &input[index + 1..]);
        if (is_scoped_alias(identifier) || is_canonical_ontology_iri(identifier))
            && !range.is_empty()
            && js_trim(range) == range
            && is_supported_range(range)
        {
            return Some((identifier.to_owned(), range.to_owned()));
        }
        end = index;
    }
    None
}

/// `String.prototype.trim`.
fn js_trim(value: &str) -> &str {
    value.trim_matches(|character: char| character.is_whitespace() || character == '\u{feff}')
}

/// The options of add, remove and update (`range` only for add, `identifier` optional only for update).
#[derive(Debug, Clone, Default)]
pub struct DependencyOptions {
    pub identifier: Option<String>,
    pub range: Option<String>,
    pub from: Option<String>,
    pub manifest_path: Option<String>,
    pub store_root: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Operation {
    Add,
    Remove,
    Update,
}

/// `exactOptions` and `exactUpdateOptions`.
fn exact_options(options: &DependencyOptions, operation: Operation) -> Outcome<()> {
    let path_ok = |value: &Option<String>| {
        value
            .as_deref()
            .is_none_or(|value| !value.is_empty() && !value.contains('\0'))
    };
    let identifier_ok = |value: &str| is_scoped_alias(value) || is_canonical_ontology_iri(value);
    let valid = match operation {
        Operation::Update => options.identifier.as_deref().is_none_or(identifier_ok),
        _ => options.identifier.as_deref().is_some_and(identifier_ok),
    } && match operation {
        Operation::Add => options
            .range
            .as_deref()
            .is_some_and(|range| js_trim(range) == range && is_supported_range(range)),
        _ => options.range.is_none(),
    } && path_ok(&options.from)
        && path_ok(&options.manifest_path)
        && path_ok(&options.store_root)
        && !(options.from.is_some() && options.manifest_path.is_some());
    if valid {
        return Ok(());
    }
    fail(
        DependenciesErrorCode::InvalidInput,
        match operation {
            Operation::Add => "The dependency add options are invalid",
            Operation::Remove => "The dependency remove options are invalid",
            Operation::Update => "The dependency update options are invalid",
        },
    )
}

/// `PackageChange`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackageChange {
    pub canonical_iri: String,
    pub before_version: Option<String>,
    pub before_sha256: Option<String>,
    pub after_version: Option<String>,
    pub after_sha256: Option<String>,
}

/// `packageChanges`.
fn package_changes(before: Option<&LockfileV1>, after: &LockfileV1) -> Vec<PackageChange> {
    let previous = before.map(|lock| lock.packages.as_slice()).unwrap_or(&[]);
    let mut iris: Vec<&str> = previous
        .iter()
        .chain(after.packages.iter())
        .map(|node| node.canonical_iri.as_str())
        .collect();
    iris.sort_by(|left, right| compare_utf16(left, right));
    iris.dedup();
    iris.into_iter()
        .filter_map(|canonical_iri| {
            let left = previous
                .iter()
                .find(|node| node.canonical_iri == canonical_iri);
            let right = after
                .packages
                .iter()
                .find(|node| node.canonical_iri == canonical_iri);
            let version = |node: Option<&crate::contracts::lock::LockPackageNode>| {
                node.map(|node| node.version.clone())
            };
            let digest = |node: Option<&crate::contracts::lock::LockPackageNode>| {
                node.map(|node| node.archive_sha256.clone())
            };
            if version(left) == version(right) && digest(left) == digest(right) {
                return None;
            }
            Some(PackageChange {
                canonical_iri: canonical_iri.to_owned(),
                before_version: version(left),
                before_sha256: digest(left),
                after_version: version(right),
                after_sha256: digest(right),
            })
        })
        .collect()
}

/// `changedManifest`: the manifest with new dependencies, normalized again.
fn changed_manifest(
    manifest: &ManifestV1,
    dependencies: Vec<(String, String)>,
    tools_version: Option<&str>,
) -> Option<ManifestV1> {
    let mut next = manifest.clone();
    next.dependencies = dependencies;
    normalize_manifest_v1(&manifest_to_js(&next), tools_version).ok()
}

/// `pruneLock`.
fn prune_lock(
    lock: &LockfileV1,
    manifest: &ManifestV1,
    removed_identifier: &str,
) -> Option<LockfileV1> {
    let direct_dependencies: Vec<_> = lock
        .direct_dependencies
        .iter()
        .filter(|direct| direct.identifier != removed_identifier)
        .cloned()
        .collect();
    let mut reachable: Vec<String> = Vec::new();
    let mut pending: Vec<String> = direct_dependencies
        .iter()
        .map(|direct| direct.canonical_iri.clone())
        .collect();
    pending.sort_by(|left, right| compare_utf16(left, right));
    pending.reverse();
    while let Some(canonical_iri) = pending.pop() {
        if reachable.contains(&canonical_iri) {
            continue;
        }
        let node = lock
            .packages
            .iter()
            .find(|node| node.canonical_iri == canonical_iri)?;
        reachable.push(canonical_iri);
        let mut edges: Vec<String> = node
            .dependencies
            .iter()
            .map(|edge| edge.canonical_iri.clone())
            .collect();
        edges.sort_by(|left, right| compare_utf16(left, right));
        pending.extend(edges.into_iter().rev());
    }
    let packages: Vec<_> = lock
        .packages
        .iter()
        .filter(|node| reachable.contains(&node.canonical_iri))
        .cloned()
        .collect();
    let aliases: Vec<&str> = direct_dependencies
        .iter()
        .filter(|direct| is_scoped_alias(&direct.identifier))
        .map(|direct| direct.identifier.as_str())
        .collect();
    let alias_mappings: Vec<_> = lock
        .alias_mappings
        .iter()
        .filter(|mapping| aliases.contains(&mapping.alias.as_str()))
        .cloned()
        .collect();
    let registry_origin = if direct_dependencies.is_empty() {
        None
    } else {
        manifest.registry.clone()
    };
    let manifest_dependency_sha256 = manifest_dependency_projection_sha256(&ProjectionInput {
        canonical_iri: manifest.canonical_iri.clone(),
        alias: manifest.alias.clone(),
        registry_origin: registry_origin.clone(),
        dependencies: manifest.dependencies.clone(),
    })
    .ok()?;
    let counts = LockCounts {
        direct_dependencies: direct_dependencies.len() as u64,
        alias_mappings: alias_mappings.len() as u64,
        packages: packages.len() as u64,
        edges: packages
            .iter()
            .map(|node| node.dependencies.len() as u64)
            .sum(),
    };
    decode_lockfile_value(LockfileV1 {
        registry_origin,
        manifest_dependency_sha256,
        root: lock.root.clone(),
        direct_dependencies,
        alias_mappings,
        packages,
        toolchain: lock.toolchain.clone(),
        counts,
    })
    .ok()
}

fn lock_sha(lock: &LockfileV1) -> String {
    sha256_hex(&serialize_lockfile_bytes(lock).expect("a decoded lock serializes"))
}

/// `resolutionError`: every refinement has the resolution error below it.
fn resolution_error(cause: &DependencyResolutionError) -> Box<DependenciesError> {
    let mut refined = resolution_refinement(cause);
    refined.causes = cause.chain();
    refined
}

fn resolution_refinement(cause: &DependencyResolutionError) -> Box<DependenciesError> {
    use DependencyResolutionErrorCode as Code;
    Box::new(match cause.code {
        Code::FrozenSharedConflict => DependenciesError {
            frozen_canonical_iris: Some(cause.frozen_canonical_iris.clone().unwrap_or_default()),
            ..error(
                DependenciesErrorCode::UpdateFrozenConflict,
                "A newer target release requires changing packages shared with another authored dependency",
            )
        },
        Code::CatalogIdentityMismatch => error(
            DependenciesErrorCode::RegistryIntegrity,
            "The registry changed the authenticated identity of an existing exact release",
        ),
        _ if cause.caused_by_unavailable_registry() => error(
            DependenciesErrorCode::RegistryUnavailable,
            "No production dependency registry transport is configured",
        ),
        Code::AliasNotFound | Code::MissingVersion => error(
            DependenciesErrorCode::ResolutionFailed,
            format!(
                "The complete dependency graph could not be resolved: {}",
                cause.message
            ),
        ),
        _ => error(
            DependenciesErrorCode::ResolutionFailed,
            "The complete dependency graph could not be resolved",
        ),
    })
}

/// The installation and its committed-not-installed refinement (`installAfterCommit`).
#[allow(clippy::too_many_arguments)]
fn install_after_commit(
    committed: &Committed,
    state: &StateInspection,
    toolchain: &LockToolchain,
    store_root: Option<&String>,
    lock_status: &'static str,
    registry: &InstallRegistry<'_>,
    runtime: &mut InstallRuntime<'_>,
    code: DependenciesErrorCode,
) -> Outcome<InstallReport> {
    install_committed(
        committed,
        state,
        toolchain,
        &InstallOptions {
            store_root: store_root.cloned(),
            ..InstallOptions::default()
        },
        lock_status,
        registry.archives,
        runtime,
    )
    .or_else(|cause| {
        fail_caused(
            code,
            if code == DependenciesErrorCode::CommittedNotInstalled {
                "The committed dependency state could not be installed"
            } else {
                "The existing dependency state could not be installed"
            },
            cause.chain(),
        )
    })
}

/// `recheckBeforeFailure`.
fn recheck_before_failure<T>(result: Outcome<T>, state: &StateInspection) -> Outcome<T> {
    if result.is_err()
        && let Err(cause) = recheck_project_dependency_state(&state.revision)
    {
        return fail_caused(
            DependenciesErrorCode::StateUnavailable,
            "The project dependency state changed before the dependency edit committed",
            cause.chain(),
        );
    }
    result
}

fn recheck_before_healing(state: &StateInspection) -> Outcome<()> {
    recheck_project_dependency_state(&state.revision)
        .map(|_| ())
        .or_else(|cause| {
            fail_caused(
                DependenciesErrorCode::StateUnavailable,
                "The project dependency state changed before install healing",
                cause.chain(),
            )
        })
}

/// `ProjectDependenciesReport`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DependenciesReport {
    /// `add` or `remove`.
    pub operation: &'static str,
    pub project_canonical_iri: String,
    pub project_alias: String,
    pub identifier: String,
    pub previous_range: Option<String>,
    pub next_range: Option<String>,
    pub canonical_iri: String,
    /// `unchanged` or `written`.
    pub state_status: &'static str,
    pub manifest_format: &'static str,
    pub manifest_sha256: String,
    pub lock_sha256: String,
    /// `existing-lock`, `full-graph` or `pruned-exact`.
    pub resolution: &'static str,
    pub changes: Vec<PackageChange>,
    pub installation: InstallReport,
    pub warnings: Vec<&'static str>,
}

/// `ProjectDependencyUpdateReport`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateReport {
    pub project_canonical_iri: String,
    pub project_alias: String,
    /// `full-graph` or `targeted-frozen`.
    pub strategy: &'static str,
    /// The target's identifier and canonical IRI.
    pub target: Option<(String, String)>,
    pub state_status: &'static str,
    pub manifest_format: &'static str,
    pub manifest_sha256: String,
    pub lock_sha256: String,
    pub changes: Vec<PackageChange>,
    pub installation: InstallReport,
    /// `updated`, `healed` or `unchanged`.
    pub outcome: &'static str,
}

fn optional(value: &Option<String>) -> JsonValue {
    value.as_deref().map_or(JsonValue::Null, string)
}

/// The installation in the order `InstallProjectReportSchema` decodes it.
fn installation_value(report: &InstallReport) -> JsonValue {
    let count = |value: usize| number(value as f64);
    object(vec![
        (
            "schema",
            string(crate::project_install::INSTALL_REPORT_VERSION),
        ),
        (
            "project",
            object(vec![
                ("canonicalIri", string(&report.project_canonical_iri)),
                ("alias", string(&report.project_alias)),
            ]),
        ),
        (
            "mode",
            object(vec![
                ("offline", JsonValue::Bool(report.offline)),
                ("frozenLockfile", JsonValue::Bool(report.frozen_lockfile)),
            ]),
        ),
        (
            "lock",
            object(vec![
                ("status", string(report.lock_status)),
                ("cleanup", string(report.lock_cleanup)),
                ("sha256", string(&report.lock_sha256)),
            ]),
        ),
        (
            "packages",
            object(vec![
                ("total", count(report.total)),
                ("reused", strings(&report.reused)),
                ("fetched", strings(&report.fetched)),
                ("repaired", strings(&report.repaired)),
            ]),
        ),
        (
            "materialization",
            object(vec![
                ("status", string(report.materialization_status)),
                ("cleanup", string(report.materialization_cleanup)),
                (
                    "strategies",
                    object(vec![
                        ("clone", count(report.clone)),
                        ("hardlink", count(report.hardlink)),
                        ("copy", count(report.copy)),
                    ]),
                ),
            ]),
        ),
        ("outcome", string("installed")),
    ])
}

fn changes_value(changes: &[PackageChange]) -> JsonValue {
    JsonValue::Array(
        changes
            .iter()
            .map(|change| {
                object(vec![
                    ("canonicalIri", string(&change.canonical_iri)),
                    ("beforeVersion", optional(&change.before_version)),
                    ("beforeSha256", optional(&change.before_sha256)),
                    ("afterVersion", optional(&change.after_version)),
                    ("afterSha256", optional(&change.after_sha256)),
                ])
            })
            .collect(),
    )
}

fn state_value(status: &str, format: &str, manifest_sha256: &str, lock_sha256: &str) -> JsonValue {
    object(vec![
        ("status", string(status)),
        ("manifestFormat", string(format)),
        ("manifestSha256", string(manifest_sha256)),
        ("lockSha256", string(lock_sha256)),
    ])
}

/// `encodeProjectDependenciesReport`.
pub fn encode_dependencies_report(report: &DependenciesReport) -> String {
    let value = object(vec![
        (
            "dependency",
            object(vec![
                ("identifier", string(&report.identifier)),
                ("previousRange", optional(&report.previous_range)),
                ("nextRange", optional(&report.next_range)),
                ("canonicalIri", string(&report.canonical_iri)),
            ]),
        ),
        ("installation", installation_value(&report.installation)),
        ("operation", string(report.operation)),
        ("outcome", string("installed")),
        ("packageChanges", changes_value(&report.changes)),
        (
            "project",
            object(vec![
                ("canonicalIri", string(&report.project_canonical_iri)),
                ("alias", string(&report.project_alias)),
            ]),
        ),
        ("resolution", string(report.resolution)),
        ("schema", string(PROJECT_DEPENDENCIES_REPORT_VERSION)),
        (
            "state",
            state_value(
                report.state_status,
                report.manifest_format,
                &report.manifest_sha256,
                &report.lock_sha256,
            ),
        ),
        ("warnings", strings(&report.warnings)),
    ]);
    format!("{}\n", value.stringify())
}

/// `encodeProjectDependencyUpdateReport`.
pub fn encode_update_report(report: &UpdateReport) -> String {
    let value = object(vec![
        ("installation", installation_value(&report.installation)),
        ("outcome", string(report.outcome)),
        ("packageChanges", changes_value(&report.changes)),
        (
            "project",
            object(vec![
                ("canonicalIri", string(&report.project_canonical_iri)),
                ("alias", string(&report.project_alias)),
            ]),
        ),
        ("schema", string(PROJECT_DEPENDENCY_UPDATE_REPORT_VERSION)),
        (
            "state",
            state_value(
                report.state_status,
                report.manifest_format,
                &report.manifest_sha256,
                &report.lock_sha256,
            ),
        ),
        ("strategy", string(report.strategy)),
        (
            "target",
            report
                .target
                .as_ref()
                .map_or(JsonValue::Null, |(identifier, canonical_iri)| {
                    object(vec![
                        ("identifier", string(identifier)),
                        ("canonicalIri", string(canonical_iri)),
                    ])
                }),
        ),
    ]);
    format!("{}\n", value.stringify())
}

/// `renderProjectDependenciesReport`.
pub fn render_dependencies_report(report: &DependenciesReport) -> String {
    let mut lines = vec![
        format!(
            "{} {}",
            if report.operation == "add" {
                "Added"
            } else {
                "Removed"
            },
            terminal_text(&report.identifier)
        ),
        format!("State: {} ({})", report.state_status, report.lock_sha256),
        format!(
            "Resolution: {}; {} exact package change(s)",
            report.resolution,
            report.changes.len()
        ),
        format!(
            "Installation: {}",
            report.installation.materialization_status
        ),
    ];
    lines.extend(
        report
            .warnings
            .iter()
            .map(|warning| format!("Warning: {}", terminal_text(warning))),
    );
    lines.push(String::new());
    lines.join("\n")
}

/// `renderProjectDependenciesError`.
pub fn render_dependencies_error(failure: &DependenciesError) -> String {
    let mut lines = vec![format!(
        "Erden dependency change failed [{}]: {}",
        terminal_text(failure.code.as_str()),
        terminal_text(&failure.message)
    )];
    if failure.code == DependenciesErrorCode::CommittedNotInstalled {
        lines.push(
            "The manifest and lock are committed; run erden install to retry installation."
                .to_owned(),
        );
    }
    format!("{}\n", lines.join("\n"))
}

/// `renderProjectDependencyUpdateReport`.
pub fn render_update_report(report: &UpdateReport) -> String {
    [
        match &report.target {
            None => "Updated the complete dependency graph".to_owned(),
            Some((identifier, _)) => format!("Updated {}", terminal_text(identifier)),
        },
        format!("State: {} ({})", report.state_status, report.lock_sha256),
        format!(
            "Resolution: {}; {} exact package change(s)",
            report.strategy,
            report.changes.len()
        ),
        format!(
            "Installation: {}",
            report.installation.materialization_status
        ),
        format!("Outcome: {}", report.outcome),
        String::new(),
    ]
    .join("\n")
}

/// `renderProjectDependencyUpdateError`.
pub fn render_update_error(failure: &DependenciesError) -> String {
    let mut lines = vec![format!(
        "Erden dependency update failed [{}]: {}",
        terminal_text(failure.code.as_str()),
        terminal_text(&failure.message)
    )];
    if failure.code == DependenciesErrorCode::CommittedNotInstalled {
        lines.push(
            "The manifest and lock are committed; run erden install to retry installation."
                .to_owned(),
        );
    }
    if failure.code == DependenciesErrorCode::UpdateFrozenConflict {
        for canonical_iri in failure.frozen_canonical_iris.iter().flatten() {
            lines.push(format!(
                "Frozen shared package: {}",
                terminal_text(canonical_iri)
            ));
        }
    }
    format!("{}\n", lines.join("\n"))
}

fn start(
    options: &DependencyOptions,
    operation: Operation,
    runtime: &InstallRuntime<'_>,
) -> Outcome<(LockToolchain, StateInspection)> {
    exact_options(options, operation)?;
    let Some(toolchain) = (runtime.current_toolchain)() else {
        return fail(
            DependenciesErrorCode::StateUnavailable,
            "The current dependency toolchain is unavailable",
        );
    };
    let state = inspect_project_dependency_state(&InspectStateInput {
        from: options.from.clone(),
        explicit_path: options.manifest_path.clone(),
        cwd: runtime.cwd.clone(),
        toolchain: toolchain.clone(),
        tools_version: runtime.tools_version.clone(),
    })
    .or_else(|cause| {
        fail_caused(
            DependenciesErrorCode::StateUnavailable,
            "The project dependency state could not be authenticated",
            cause.chain(),
        )
    })?;
    Ok((toolchain, state))
}

fn dependency<'a>(manifest: &'a ManifestV1, identifier: &str) -> Option<&'a String> {
    manifest
        .dependencies
        .iter()
        .find(|(key, _)| key == identifier)
        .map(|(_, range)| range)
}

fn write_state(
    committed: &Committed,
    state: &StateInspection,
    manifest: ManifestWrite,
    lock: LockfileV1,
    message: &str,
    runtime: &mut InstallRuntime<'_>,
) -> Outcome<StateWriteResult> {
    let written = write_project_dependency_state(
        committed,
        &WriteStateInput {
            revision: &state.revision,
            manifest,
            lock,
        },
        runtime.state_token,
    )
    .or_else(|cause| fail_caused(DependenciesErrorCode::CommitFailed, message, cause.chain()));
    recheck_before_failure(written, state)
}

fn committed_install(
    committed: &Committed,
    write: &StateWriteResult,
    toolchain: &LockToolchain,
    options: &DependencyOptions,
    registry: &InstallRegistry<'_>,
    runtime: &mut InstallRuntime<'_>,
) -> Outcome<InstallReport> {
    install_after_commit(
        committed,
        &write.state,
        toolchain,
        options.store_root.as_ref(),
        "written",
        registry,
        runtime,
        DependenciesErrorCode::CommittedNotInstalled,
    )
    .map_err(|cause| committed_error(write, cause.chain()))
}

fn manifest_format(state: &StateInspection) -> &'static str {
    state.project.format.as_str()
}

/// `ProjectDependenciesService.add`.
pub fn add_project_dependency(
    committed: &Committed,
    options: &DependencyOptions,
    registry: &InstallRegistry<'_>,
    runtime: &mut InstallRuntime<'_>,
) -> Outcome<DependenciesReport> {
    let (toolchain, state) = start(options, Operation::Add, runtime)?;
    let identifier = options.identifier.clone().expect("validated");
    let range = options.range.clone().expect("validated");
    let previous_range = dependency(&state.project.manifest, &identifier).cloned();
    let manifest = &state.project.manifest;
    let report = |state: &StateInspection,
                  state_status: &'static str,
                  manifest_sha256: String,
                  lock_sha256: String,
                  canonical_iri: String,
                  resolution: &'static str,
                  changes: Vec<PackageChange>,
                  installation: InstallReport,
                  warnings: Vec<&'static str>| DependenciesReport {
        operation: "add",
        project_canonical_iri: state.project.manifest.canonical_iri.clone(),
        project_alias: state.project.manifest.alias.clone(),
        identifier: identifier.clone(),
        previous_range: previous_range.clone(),
        next_range: Some(range.clone()),
        canonical_iri,
        state_status,
        manifest_format: manifest_format(state),
        manifest_sha256,
        lock_sha256,
        resolution,
        changes,
        installation,
        warnings,
    };
    if let (Some(previous), ProjectLockInspection::Available { lock, .. }) =
        (&previous_range, &state.lock_inspection)
        && *previous == range
    {
        let found = recheck_before_failure(
            lock.direct_dependencies
                .iter()
                .find(|direct| direct.identifier == identifier)
                .cloned()
                .map_or_else(
                    || {
                        fail(
                            DependenciesErrorCode::LockRequired,
                            "The matching lock does not contain the authored dependency",
                        )
                    },
                    Ok,
                ),
            &state,
        )?;
        recheck_before_healing(&state)?;
        let installation = install_after_commit(
            committed,
            &state,
            &toolchain,
            options.store_root.as_ref(),
            "existing",
            registry,
            runtime,
            DependenciesErrorCode::InstallFailed,
        )?;
        return Ok(report(
            &state,
            "unchanged",
            sha256_hex(&state.manifest_bytes),
            lock_sha(lock),
            found.canonical_iri,
            "existing-lock",
            Vec::new(),
            installation,
            Vec::new(),
        ));
    }
    let before = match &state.lock_inspection {
        ProjectLockInspection::Available { lock, .. }
        | ProjectLockInspection::Stale { lock, .. } => Some(lock.clone()),
        ProjectLockInspection::Missing => None,
    };
    let mut dependencies = manifest.dependencies.clone();
    match dependencies.iter_mut().find(|(key, _)| *key == identifier) {
        Some(entry) => entry.1 = range.clone(),
        None => dependencies.push((identifier.clone(), range.clone())),
    }
    let next = changed_manifest(manifest, dependencies, runtime.tools_version.as_deref())
        .expect("a valid manifest with a validated dependency normalizes");
    let plan = recheck_before_failure(
        (|| {
            if next.registry.is_none() {
                return fail(
                    DependenciesErrorCode::RegistryRequired,
                    "Add a registry origin to the project manifest before adding the first published dependency",
                );
            }
            let resolved = resolve_with_source(
                ResolveDependenciesInput {
                    manifest: &next,
                    toolchain: &toolchain,
                    existing_lock: before.as_ref(),
                    selection: None,
                    limits: DependencyResolverLimitOverrides::default(),
                },
                registry.source,
            )
            .map_err(|cause| resolution_error(&cause))?;
            let Some(added) = resolved
                .lock
                .direct_dependencies
                .iter()
                .find(|direct| direct.identifier == identifier)
                .cloned()
            else {
                return fail(
                    DependenciesErrorCode::ResolutionFailed,
                    "The resolved lock omitted the authored dependency",
                );
            };
            let duplicate = previous_range.is_none()
                && resolved.lock.direct_dependencies.iter().any(|direct| {
                    direct.identifier != identifier
                        && direct.canonical_iri == added.canonical_iri
                        && dependency(manifest, &direct.identifier).is_some()
                });
            if duplicate {
                return fail(
                    DependenciesErrorCode::DuplicateCanonical,
                    "That canonical dependency is already authored under another identifier; remove it before adding a new key",
                );
            }
            Ok((resolved.lock, added))
        })(),
        &state,
    )?;
    let (lock, added) = plan;
    let changes = package_changes(before.as_ref(), &lock);
    let write = write_state(
        committed,
        &state,
        ManifestWrite::Replace(Box::new(next)),
        lock,
        "The dependency manifest and lock could not be committed",
        runtime,
    )?;
    let installation =
        committed_install(committed, &write, &toolchain, options, registry, runtime)?;
    let mut warnings = vec!["full-graph-reresolved"];
    if manifest_format(&state) == "jsonc" {
        warnings.push("jsonc-presentation-lost");
    }
    Ok(report(
        &write.state,
        "written",
        write.manifest.sha256.clone(),
        write.lock.sha256.clone(),
        added.canonical_iri,
        "full-graph",
        changes,
        installation,
        warnings,
    ))
}

/// `ProjectDependenciesService.remove`.
pub fn remove_project_dependency(
    committed: &Committed,
    options: &DependencyOptions,
    registry: &InstallRegistry<'_>,
    runtime: &mut InstallRuntime<'_>,
) -> Outcome<DependenciesReport> {
    let (toolchain, state) = start(options, Operation::Remove, runtime)?;
    let identifier = options.identifier.clone().expect("validated");
    let tools_version = runtime.tools_version.clone();
    let plan = recheck_before_failure(
        (|| {
            let ProjectLockInspection::Available { lock, .. } = &state.lock_inspection else {
                return fail(
                    DependenciesErrorCode::LockRequired,
                    "Remove requires a canonical matching erden.lock; run erden install first",
                );
            };
            let mut direct = lock
                .direct_dependencies
                .iter()
                .find(|direct| direct.identifier == identifier);
            if direct.is_none() && is_canonical_ontology_iri(&identifier) {
                let matches: Vec<_> = lock
                    .direct_dependencies
                    .iter()
                    .filter(|direct| direct.canonical_iri == identifier)
                    .collect();
                if matches.len() > 1 {
                    return fail(
                        DependenciesErrorCode::AmbiguousIdentifier,
                        "The canonical IRI is authored by more than one dependency key; remove an exact key",
                    );
                }
                direct = matches.first().copied();
            }
            let Some(direct) = direct.cloned() else {
                return fail(
                    DependenciesErrorCode::NotFound,
                    "The authored dependency was not found",
                );
            };
            let Some(previous_range) =
                dependency(&state.project.manifest, &direct.identifier).cloned()
            else {
                return fail(
                    DependenciesErrorCode::LockRequired,
                    "The authenticated lock and manifest disagree about the dependency key",
                );
            };
            let dependencies = state
                .project
                .manifest
                .dependencies
                .iter()
                .filter(|(key, _)| *key != direct.identifier)
                .cloned()
                .collect();
            let manifest = changed_manifest(
                &state.project.manifest,
                dependencies,
                tools_version.as_deref(),
            )
            .expect("removing a dependency keeps the manifest valid");
            let Some(pruned) = prune_lock(lock, &manifest, &direct.identifier) else {
                return fail(
                    DependenciesErrorCode::LockRequired,
                    "The authenticated lock graph could not be pruned exactly",
                );
            };
            Ok((lock.clone(), direct, previous_range, manifest, pruned))
        })(),
        &state,
    )?;
    let (lock, direct, previous_range, manifest, pruned) = plan;
    let changes = package_changes(Some(&lock), &pruned);
    let write = write_state(
        committed,
        &state,
        ManifestWrite::Replace(Box::new(manifest)),
        pruned,
        "The dependency manifest and lock could not be committed",
        runtime,
    )?;
    let installation =
        committed_install(committed, &write, &toolchain, options, registry, runtime)?;
    Ok(DependenciesReport {
        operation: "remove",
        project_canonical_iri: write.state.project.manifest.canonical_iri.clone(),
        project_alias: write.state.project.manifest.alias.clone(),
        identifier: direct.identifier,
        previous_range: Some(previous_range),
        next_range: None,
        canonical_iri: direct.canonical_iri,
        state_status: "written",
        manifest_format: manifest_format(&write.state),
        manifest_sha256: write.manifest.sha256.clone(),
        lock_sha256: write.lock.sha256.clone(),
        resolution: "pruned-exact",
        changes,
        installation,
        warnings: if manifest_format(&state) == "jsonc" {
            vec!["jsonc-presentation-lost"]
        } else {
            Vec::new()
        },
    })
}

/// The release-advancement truth `decodeProjectDependencyUpdateReport` demands of a written update.
fn update_report_valid(report: &UpdateReport) -> bool {
    let newer =
        |after: &str, before: &str| compare_versions(after, before) == Some(Ordering::Greater);
    let mut advanced = false;
    for change in &report.changes {
        if let (Some(before), Some(after)) = (&change.before_version, &change.after_version) {
            if !newer(after, before) {
                return false;
            }
            advanced = true;
        }
    }
    if report.state_status != "written" {
        return true;
    }
    match &report.target {
        None => advanced,
        Some((_, canonical_iri)) => report
            .changes
            .iter()
            .find(|change| &change.canonical_iri == canonical_iri)
            .is_some_and(|change| {
                change.before_version.is_some() && change.after_version.is_some()
            }),
    }
}

/// `ProjectDependenciesService.update`.
pub fn update_project_dependencies(
    committed: &Committed,
    options: &DependencyOptions,
    registry: &InstallRegistry<'_>,
    runtime: &mut InstallRuntime<'_>,
) -> Outcome<UpdateReport> {
    let (toolchain, state) = start(options, Operation::Update, runtime)?;
    let plan = recheck_before_failure(
        (|| {
            let ProjectLockInspection::Available { lock: before, .. } = &state.lock_inspection
            else {
                return fail(
                    DependenciesErrorCode::LockRequired,
                    "Update requires a canonical matching erden.lock; run erden install first",
                );
            };
            let direct = options.identifier.as_ref().and_then(|identifier| {
                before
                    .direct_dependencies
                    .iter()
                    .find(|direct| &direct.identifier == identifier)
            });
            if options.identifier.is_some() && direct.is_none() {
                return fail(
                    DependenciesErrorCode::NotFound,
                    "The exact authored dependency target was not found",
                );
            }
            if !before.packages.is_empty() && state.project.manifest.registry.is_none() {
                return fail(
                    DependenciesErrorCode::RegistryRequired,
                    "Configure a registry origin before updating published dependencies",
                );
            }
            let selection = match &options.identifier {
                None => DependencySelectionPolicy::UpdateFullGraph,
                Some(identifier) => DependencySelectionPolicy::UpdateTargetedFrozen {
                    identifier: identifier.clone(),
                },
            };
            let resolved = resolve_with_source(
                ResolveDependenciesInput {
                    manifest: &state.project.manifest,
                    toolchain: &toolchain,
                    existing_lock: Some(before),
                    selection: Some(&selection),
                    limits: DependencyResolverLimitOverrides::default(),
                },
                registry.source,
            )
            .map_err(|cause| resolution_error(&cause))?;
            let changes = package_changes(Some(before), &resolved.lock);
            let before_sha256 = lock_sha(before);
            let after_sha256 = lock_sha(&resolved.lock);
            if changes.is_empty() != (before_sha256 == after_sha256) {
                return fail(
                    DependenciesErrorCode::ResolutionFailed,
                    "The dependency update produced contradictory exact lock changes",
                );
            }
            Ok((
                resolved.lock,
                changes,
                before_sha256,
                direct.map(|direct| (direct.identifier.clone(), direct.canonical_iri.clone())),
            ))
        })(),
        &state,
    )?;
    let (lock, changes, before_sha256, target) = plan;
    let strategy = if options.identifier.is_none() {
        "full-graph"
    } else {
        "targeted-frozen"
    };
    let make = |state: &StateInspection,
                state_status: &'static str,
                manifest_sha256: String,
                lock_sha256: String,
                changes: Vec<PackageChange>,
                installation: InstallReport| {
        let healed = !installation.fetched.is_empty()
            || !installation.repaired.is_empty()
            || installation.materialization_status == "materialized";
        UpdateReport {
            project_canonical_iri: state.project.manifest.canonical_iri.clone(),
            project_alias: state.project.manifest.alias.clone(),
            strategy,
            target: target.clone(),
            state_status,
            manifest_format: manifest_format(state),
            manifest_sha256,
            lock_sha256,
            changes,
            installation,
            outcome: if state_status == "written" {
                "updated"
            } else if healed {
                "healed"
            } else {
                "unchanged"
            },
        }
    };
    let invalid = || {
        error(
            DependenciesErrorCode::ReportInvalid,
            "The dependency-update result could not be authenticated",
        )
    };
    if changes.is_empty() {
        recheck_before_healing(&state)?;
        let installation = install_after_commit(
            committed,
            &state,
            &toolchain,
            options.store_root.as_ref(),
            "existing",
            registry,
            runtime,
            DependenciesErrorCode::InstallFailed,
        )?;
        let report = make(
            &state,
            "unchanged",
            sha256_hex(&state.manifest_bytes),
            before_sha256,
            Vec::new(),
            installation,
        );
        return if update_report_valid(&report) {
            Ok(report)
        } else {
            Err(Box::new(invalid()))
        };
    }
    let write = write_state(
        committed,
        &state,
        ManifestWrite::Preserve,
        lock,
        "The updated lock could not be committed",
        runtime,
    )?;
    let installation =
        committed_install(committed, &write, &toolchain, options, registry, runtime)?;
    let report = make(
        &write.state,
        "written",
        write.manifest.sha256.clone(),
        write.lock.sha256.clone(),
        changes,
        installation,
    );
    if update_report_valid(&report) {
        Ok(report)
    } else {
        // The report check's failure: `mapFailure`'s REPORT_INVALID error over the check's plain error.
        Err(committed_error(
            &write,
            vec![
                Cause::new(
                    DependenciesErrorCode::ReportInvalid.as_str(),
                    "The dependency-update result could not be authenticated",
                ),
                Cause::new("", ""),
            ],
        ))
    }
}
