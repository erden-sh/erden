//! packages/project/src/store-maintenance: `erden store status` and `erden store prune` over the store index, with
//! the registered projects' current state supplied by a [`ProjectStateInspector`] (project-dependency-state).

use std::collections::{BTreeSet, HashMap, HashSet};

use crate::commit::Committed;
use crate::contracts::lock::{LockToolchain, LockfileV1, serialize_lockfile_bytes};
use crate::js::{compare_utf16, sha256_hex, terminal_text};
use crate::jsonv::{JsonValue, number, object, string, strings};
use crate::store::error::Cause;
use crate::store::fsops::Ops;
use crate::store::object::{
    StoreIndexInspection, StoreProjectReferenceGeneration, inspect_store_index,
};
use crate::store::prune::{Effects, PruneStoreInput, PruneStoreResult, prune_store};

pub const STORE_STATUS_REPORT_VERSION: &str = "erden.store-status-report/v1";
pub const STORE_PRUNE_REPORT_VERSION: &str = "erden.store-prune-report/v1";
pub const STORE_PRUNE_REACQUISITION_WARNING: &str = "Warning: pruning can make private or revoked packages unavailable offline when they cannot be reacquired.";

/// `StoreMaintenanceErrorCode`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StoreMaintenanceErrorCode {
    InvalidInput,
    EnvironmentUnavailable,
    IndexUnavailable,
    ProjectUnavailable,
    PruneBlocked,
}

impl StoreMaintenanceErrorCode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::InvalidInput => "STORE_MAINTENANCE_INVALID_INPUT",
            Self::EnvironmentUnavailable => "STORE_MAINTENANCE_ENVIRONMENT_UNAVAILABLE",
            Self::IndexUnavailable => "STORE_MAINTENANCE_INDEX_UNAVAILABLE",
            Self::ProjectUnavailable => "STORE_MAINTENANCE_PROJECT_UNAVAILABLE",
            Self::PruneBlocked => "STORE_MAINTENANCE_PRUNE_BLOCKED",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoreMaintenanceError {
    pub code: StoreMaintenanceErrorCode,
    pub message: String,
    /// The errors below it (`cause`), outermost first.
    pub causes: Vec<Cause>,
}

impl StoreMaintenanceError {
    /// The same error, with `causes` below it.
    fn caused_by(mut self, causes: Vec<Cause>) -> Self {
        self.causes = causes;
        self
    }
}

fn fail(code: StoreMaintenanceErrorCode, message: &str) -> StoreMaintenanceError {
    StoreMaintenanceError {
        code,
        message: message.to_owned(),
        causes: Vec::new(),
    }
}

/// `renderStoreMaintenanceError`.
pub fn render_store_maintenance_error(error: &StoreMaintenanceError) -> String {
    format!(
        "Erden store failed [{}]: {}\n",
        terminal_text(error.code.as_str()),
        terminal_text(&error.message)
    )
}

/// What project-dependency-state's `inspect` reports about a registered project.
#[derive(Debug, Clone)]
pub struct InspectedProjectState<Revision> {
    pub project_root: String,
    pub file_path: String,
    pub canonical_iri: String,
    pub alias: String,
    pub manifest_bytes: Vec<u8>,
    /// The lock when `lockInspection.status` is `available`.
    pub lock: Option<LockfileV1>,
    pub revision: Revision,
}

/// A project-dependency-state failure: its error code when it is one of that module's coded errors.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectStateFailure {
    pub code: Option<String>,
    /// The failure and the errors below it, as the cause chain of an error that wraps it.
    pub chain: Vec<Cause>,
}

/// `StoreMaintenanceStateShape` (project-dependency-state's `inspect` and `recheck`).
pub trait ProjectStateInspector {
    type Revision;
    fn inspect(
        &self,
        manifest_path: &str,
        toolchain: &LockToolchain,
    ) -> Result<InspectedProjectState<Self::Revision>, ProjectStateFailure>;
    fn recheck(&self, revision: &Self::Revision) -> Result<(), ProjectStateFailure>;
}

/// The maintenance runtime: the default store root, the current toolchain, the filesystem policy and effects.
pub struct StoreMaintenanceRuntime<'a> {
    pub default_store_root: &'a dyn Fn() -> Option<String>,
    pub current_toolchain: &'a dyn Fn() -> Option<LockToolchain>,
    pub ops: Ops,
    pub token: &'a mut dyn FnMut() -> String,
    pub now_ms: &'a dyn Fn() -> i128,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Registration {
    pub registration_id: String,
    pub generation_sha256: String,
    pub canonical_iri: String,
    pub alias: String,
}

impl Registration {
    fn key(&self) -> String {
        format!("{}.{}", self.registration_id, self.generation_sha256)
    }

    fn of(reference: &StoreProjectReferenceGeneration) -> Self {
        Self {
            registration_id: reference.registration_id.clone(),
            generation_sha256: reference.generation_sha256.clone(),
            canonical_iri: reference.marker.project.canonical_iri.clone(),
            alias: reference.marker.project.alias.clone(),
        }
    }

    fn json(&self, extra: Vec<(&str, JsonValue)>) -> JsonValue {
        let mut fields = vec![
            ("registrationId", string(&self.registration_id)),
            ("generationSha256", string(&self.generation_sha256)),
            (
                "project",
                object(vec![
                    ("canonicalIri", string(&self.canonical_iri)),
                    ("alias", string(&self.alias)),
                ]),
            ),
        ];
        fields.extend(extra);
        object(fields)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoreStatusReport {
    pub store: &'static str,
    pub transaction: &'static str,
    /// With each current registration's lock digest and package count.
    pub current: Vec<(Registration, String, usize)>,
    pub superseded: Vec<Registration>,
    pub orphaned: Vec<Registration>,
    /// With the issue: `unavailable`, `state-mismatch` or `transaction-present`.
    pub stale: Vec<(Registration, &'static str)>,
    pub corrupt_registrations: Vec<String>,
    pub busy_registrations: Vec<String>,
    pub objects_total: usize,
    pub referenced: Vec<String>,
    pub unreferenced: Vec<String>,
    pub missing_referenced: Vec<String>,
    pub busy_objects: Vec<String>,
    pub corrupt_objects: Vec<String>,
    pub logical_bytes: String,
    pub unreferenced_logical_bytes: String,
    pub outcome: &'static str,
}

impl StoreStatusReport {
    pub fn json(&self) -> JsonValue {
        object(vec![
            ("schema", string(STORE_STATUS_REPORT_VERSION)),
            ("store", string(self.store)),
            ("transaction", string(self.transaction)),
            (
                "registrations",
                object(vec![
                    (
                        "total",
                        number(
                            (self.current.len()
                                + self.superseded.len()
                                + self.orphaned.len()
                                + self.stale.len()) as f64,
                        ),
                    ),
                    (
                        "current",
                        JsonValue::Array(
                            self.current
                                .iter()
                                .map(|(item, lock, packages)| {
                                    item.json(vec![
                                        ("lockSha256", string(lock)),
                                        ("packages", number(*packages as f64)),
                                    ])
                                })
                                .collect(),
                        ),
                    ),
                    (
                        "superseded",
                        JsonValue::Array(
                            self.superseded
                                .iter()
                                .map(|item| item.json(vec![]))
                                .collect(),
                        ),
                    ),
                    (
                        "orphaned",
                        JsonValue::Array(
                            self.orphaned.iter().map(|item| item.json(vec![])).collect(),
                        ),
                    ),
                    (
                        "stale",
                        JsonValue::Array(
                            self.stale
                                .iter()
                                .map(|(item, issue)| item.json(vec![("issue", string(issue))]))
                                .collect(),
                        ),
                    ),
                    ("corrupt", strings(&self.corrupt_registrations)),
                    ("busy", strings(&self.busy_registrations)),
                ]),
            ),
            (
                "objects",
                object(vec![
                    ("total", number(self.objects_total as f64)),
                    ("referenced", strings(&self.referenced)),
                    ("unreferenced", strings(&self.unreferenced)),
                    ("missingReferenced", strings(&self.missing_referenced)),
                    ("busy", strings(&self.busy_objects)),
                    ("corrupt", strings(&self.corrupt_objects)),
                    ("logicalBytes", string(&self.logical_bytes)),
                    (
                        "unreferencedLogicalBytes",
                        string(&self.unreferenced_logical_bytes),
                    ),
                ]),
            ),
            ("outcome", string(self.outcome)),
        ])
    }
}

/// `encodeStoreStatusReport`.
pub fn encode_store_status_report(report: &StoreStatusReport) -> String {
    format!("{}\n", report.json().stringify())
}

/// `renderStoreStatusReport`.
pub fn render_store_status_report(report: &StoreStatusReport) -> String {
    format!(
        "Erden store: {}\nRegistrations: {} current, {} superseded, {} orphaned, {} stale\nObjects: {} referenced, {} unreferenced, {} missing referenced, {} corrupt, {} busy\n",
        report.outcome,
        report.current.len(),
        report.superseded.len(),
        report.orphaned.len(),
        report.stale.len(),
        report.referenced.len(),
        report.unreferenced.len(),
        report.missing_referenced.len(),
        report.corrupt_objects.len(),
        report.busy_objects.len(),
    )
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StorePruneReport {
    pub dry_run: bool,
    pub retired: Vec<Registration>,
    pub removed: Vec<String>,
    pub logical_bytes: String,
    /// `nothing-to-prune`, `planned` or `pruned`.
    pub outcome: &'static str,
}

impl StorePruneReport {
    pub fn json(&self) -> JsonValue {
        object(vec![
            ("schema", string(STORE_PRUNE_REPORT_VERSION)),
            ("warning", string(STORE_PRUNE_REACQUISITION_WARNING)),
            ("dryRun", JsonValue::Bool(self.dry_run)),
            (
                "registrations",
                object(vec![
                    ("total", number(self.retired.len() as f64)),
                    (
                        "retired",
                        JsonValue::Array(
                            self.retired.iter().map(|item| item.json(vec![])).collect(),
                        ),
                    ),
                ]),
            ),
            (
                "objects",
                object(vec![
                    ("total", number(self.removed.len() as f64)),
                    ("removed", strings(&self.removed)),
                    ("logicalBytes", string(&self.logical_bytes)),
                ]),
            ),
            ("outcome", string(self.outcome)),
        ])
    }
}

/// `encodeStorePruneReport`.
pub fn encode_store_prune_report(report: &StorePruneReport) -> String {
    format!("{}\n", report.json().stringify())
}

/// `renderStorePruneReport`.
pub fn render_store_prune_report(report: &StorePruneReport) -> String {
    format!(
        "Erden store prune: {}\n{}\nRegistrations: {}\nObjects: {} ({} logical bytes)\n",
        report.outcome,
        STORE_PRUNE_REACQUISITION_WARNING,
        report.retired.len(),
        report.removed.len(),
        report.logical_bytes,
    )
}

fn sort_keys<T>(items: &mut [T], key: impl Fn(&T) -> String) {
    items.sort_by(|left, right| compare_utf16(&key(left), &key(right)));
}

fn sorted(mut values: Vec<String>) -> Vec<String> {
    values.sort_by(|left, right| compare_utf16(left, right));
    values
}

/// `currentStateMatches`.
fn current_state_matches<R>(
    reference: &StoreProjectReferenceGeneration,
    state: &InspectedProjectState<R>,
) -> bool {
    let Some(lock) = &state.lock else {
        return false;
    };
    let archive_sha256s = sorted(
        lock.packages
            .iter()
            .map(|node| node.archive_sha256.clone())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect(),
    );
    let marker = &reference.marker;
    let lock_sha256 = serialize_lockfile_bytes(lock)
        .map(|bytes| sha256_hex(&bytes))
        .ok();
    state.project_root == marker.project_root
        && state.file_path == marker.manifest_path
        && state.canonical_iri == marker.project.canonical_iri
        && state.alias == marker.project.alias
        && sha256_hex(&state.manifest_bytes) == marker.manifest_sha256
        && lock_sha256.as_deref() == Some(marker.lock_sha256.as_str())
        && lock.manifest_dependency_sha256 == marker.manifest_dependency_sha256
        && lock.toolchain == marker.toolchain
        && archive_sha256s == marker.archive_sha256s
}

fn default_store_root(
    runtime: &StoreMaintenanceRuntime<'_>,
) -> Result<String, StoreMaintenanceError> {
    (runtime.default_store_root)().ok_or_else(|| {
        fail(
            StoreMaintenanceErrorCode::EnvironmentUnavailable,
            "The default local package store is unavailable",
        )
    })
}

/// `runStoreStatus`.
fn run_store_status<S: ProjectStateInspector>(
    states: &S,
    runtime: &StoreMaintenanceRuntime<'_>,
    store_root: &str,
) -> Result<StoreStatusReport, StoreMaintenanceError> {
    let index_failure = |message: &str| fail(StoreMaintenanceErrorCode::IndexUnavailable, message);
    let decode_admin =
        |bytes: &[u8]| crate::store::admin::decode_store_admin_marker(bytes).map(|_| ());
    let index: StoreIndexInspection = inspect_store_index(&runtime.ops, store_root, &decode_admin)
        .map_err(|cause| {
            index_failure("The local package store could not be authenticated")
                .caused_by(cause.chain())
        })?;
    let busy_registration_ids = index.busy_registration_ids.clone();
    let busy_set: HashSet<&String> = busy_registration_ids.iter().collect();
    let corrupt_registration_ids: Vec<String> = index
        .corrupt_registration_ids
        .iter()
        .filter(|id| !busy_set.contains(id))
        .cloned()
        .collect();
    let issue_ids: HashSet<&String> = busy_registration_ids
        .iter()
        .chain(corrupt_registration_ids.iter())
        .collect();
    let registrations: Vec<&StoreProjectReferenceGeneration> = index
        .registrations
        .iter()
        .filter(|reference| !issue_ids.contains(&reference.registration_id))
        .collect();
    let toolchain = if registrations.is_empty() {
        None
    } else {
        Some((runtime.current_toolchain)().ok_or_else(|| {
            fail(
                StoreMaintenanceErrorCode::ProjectUnavailable,
                "The current dependency toolchain is unavailable",
            )
        })?)
    };
    let mut roots: Vec<&String> = Vec::new();
    let mut by_root: HashMap<&String, Vec<&StoreProjectReferenceGeneration>> = HashMap::new();
    for reference in &registrations {
        let root = &reference.marker.project_root;
        if !by_root.contains_key(root) {
            roots.push(root);
        }
        by_root.entry(root).or_default().push(reference);
    }
    let key = |reference: &StoreProjectReferenceGeneration| {
        format!(
            "{}.{}",
            reference.registration_id, reference.generation_sha256
        )
    };
    let all_by_key: HashMap<String, &StoreProjectReferenceGeneration> = index
        .registrations
        .iter()
        .map(|reference| (key(reference), reference))
        .collect();
    let mut current = Vec::new();
    let mut superseded = Vec::new();
    let mut orphaned = Vec::new();
    let mut stale = Vec::new();
    let mut referenced_digests: HashSet<String> = HashSet::new();
    for root in roots {
        let values = &by_root[root];
        let by_key: HashMap<String, &StoreProjectReferenceGeneration> =
            values.iter().map(|value| (key(value), *value)).collect();
        let mut predecessor_keys = HashSet::new();
        for value in values {
            if let Some(previous) = &value.marker.previous {
                let previous_key = previous.joined();
                if previous_key == key(value) {
                    return Err(index_failure(
                        "A store registration history contains a self-link",
                    ));
                }
                if let Some(found) = all_by_key.get(&previous_key)
                    && found.marker.project_root != value.marker.project_root
                {
                    return Err(index_failure(
                        "A store registration predecessor belongs to a different project root",
                    ));
                }
                if by_key.contains_key(&previous_key) {
                    predecessor_keys.insert(previous_key);
                }
            }
        }
        for start in values {
            let mut visited = HashSet::new();
            let mut value = Some(*start);
            while let Some(current_value) = value {
                let Some(previous) = &current_value.marker.previous else {
                    break;
                };
                if !visited.insert(key(current_value)) {
                    return Err(index_failure(
                        "A store registration history contains a cycle",
                    ));
                }
                value = by_key.get(&previous.joined()).copied();
            }
        }
        let heads: Vec<&&StoreProjectReferenceGeneration> = values
            .iter()
            .filter(|value| !predecessor_keys.contains(&key(value)))
            .collect();
        if heads.len() != 1 {
            return Err(index_failure("A store registration history is ambiguous"));
        }
        let head = *heads[0];
        if head.root_status == "missing" {
            orphaned.extend(values.iter().map(|value| Registration::of(value)));
            continue;
        }
        superseded.extend(
            values
                .iter()
                .filter(|value| !std::ptr::eq(**value, head))
                .map(|value| Registration::of(value)),
        );
        referenced_digests.extend(head.marker.archive_sha256s.iter().cloned());
        if head.root_status == "unavailable" {
            stale.push((Registration::of(head), "unavailable"));
            continue;
        }
        let Some(toolchain) = &toolchain else {
            return Err(index_failure(
                "A registered project has no authenticated current toolchain",
            ));
        };
        let inspected = match states.inspect(&head.marker.manifest_path, toolchain) {
            Ok(inspected) => inspected,
            Err(failure) => {
                let code = failure.code.as_deref();
                if code.is_none()
                    || code == Some("PROJECT_DEPENDENCY_STATE_IO_FAILURE")
                    || code == Some("PROJECT_DEPENDENCY_STATE_ROLLBACK_UNSAFE")
                {
                    return Err(fail(
                        StoreMaintenanceErrorCode::ProjectUnavailable,
                        "A registered project could not be inspected safely",
                    )
                    .caused_by(failure.chain.clone()));
                }
                let issue = if code == Some("PROJECT_DEPENDENCY_STATE_TRANSACTION_PRESENT") {
                    "transaction-present"
                } else {
                    "unavailable"
                };
                stale.push((Registration::of(head), issue));
                continue;
            }
        };
        if !current_state_matches(head, &inspected) {
            stale.push((Registration::of(head), "state-mismatch"));
            continue;
        }
        states.recheck(&inspected.revision).map_err(|cause| {
            fail(
                StoreMaintenanceErrorCode::ProjectUnavailable,
                "A registered project changed during status inspection",
            )
            .caused_by(cause.chain)
        })?;
        current.push((
            Registration::of(head),
            head.marker.lock_sha256.clone(),
            head.marker.archive_sha256s.len(),
        ));
    }
    let with_status = |status: &str| -> Vec<String> {
        sorted(
            index
                .objects
                .iter()
                .filter(|object| object.status == status)
                .map(|object| object.archive_sha256.clone())
                .collect(),
        )
    };
    let available: HashSet<String> = with_status("available").into_iter().collect();
    let existing: HashSet<&String> = index
        .objects
        .iter()
        .map(|object| &object.archive_sha256)
        .collect();
    let referenced = sorted(
        referenced_digests
            .iter()
            .filter(|digest| available.contains(*digest))
            .cloned()
            .collect(),
    );
    let unreferenced = sorted(
        available
            .iter()
            .filter(|digest| !referenced_digests.contains(*digest))
            .cloned()
            .collect(),
    );
    let missing_referenced = sorted(
        referenced_digests
            .iter()
            .filter(|digest| !existing.contains(digest))
            .cloned()
            .collect(),
    );
    let sum = |only_unreferenced: bool| -> String {
        index
            .objects
            .iter()
            .filter(|object| {
                object.status == "available"
                    && (!only_unreferenced || !referenced_digests.contains(&object.archive_sha256))
            })
            .map(|object| {
                object
                    .logical_byte_size
                    .as_deref()
                    .unwrap_or("0")
                    .parse::<u128>()
                    .unwrap_or(0)
            })
            .sum::<u128>()
            .to_string()
    };
    sort_keys(&mut current, |(item, _, _)| item.key());
    sort_keys(&mut superseded, Registration::key);
    sort_keys(&mut orphaned, Registration::key);
    sort_keys(&mut stale, |(item, _)| item.key());
    let busy_objects = with_status("busy");
    let corrupt_objects = with_status("corrupt");
    let has_issues = index.transaction == "busy"
        || !stale.is_empty()
        || !corrupt_registration_ids.is_empty()
        || !busy_registration_ids.is_empty()
        || !missing_referenced.is_empty()
        || !busy_objects.is_empty()
        || !corrupt_objects.is_empty();
    let report = StoreStatusReport {
        store: index.store,
        transaction: index.transaction,
        current,
        superseded,
        orphaned,
        stale,
        corrupt_registrations: corrupt_registration_ids,
        busy_registrations: busy_registration_ids,
        objects_total: index.objects.len(),
        referenced,
        unreferenced,
        missing_referenced,
        busy_objects,
        corrupt_objects,
        logical_bytes: sum(false),
        unreferenced_logical_bytes: sum(true),
        outcome: if has_issues { "issues" } else { "healthy" },
    };
    if !status_report_is_valid(&report) {
        return Err(index_failure(
            "The deterministic store status report could not be constructed",
        ));
    }
    Ok(report)
}

/// The truth checks of `decodeStoreStatusReport` that a constructed report can fail.
fn status_report_is_valid(report: &StoreStatusReport) -> bool {
    let mut keys: Vec<String> = report
        .current
        .iter()
        .map(|(item, _, _)| item.key())
        .collect();
    keys.extend(report.superseded.iter().map(Registration::key));
    keys.extend(report.orphaned.iter().map(Registration::key));
    keys.extend(report.stale.iter().map(|(item, _)| item.key()));
    let classified: HashSet<&String> = report
        .current
        .iter()
        .map(|(item, _, _)| &item.registration_id)
        .chain(report.superseded.iter().map(|item| &item.registration_id))
        .chain(report.orphaned.iter().map(|item| &item.registration_id))
        .chain(report.stale.iter().map(|(item, _)| &item.registration_id))
        .collect();
    let unique_keys = keys.iter().collect::<HashSet<_>>().len() == keys.len();
    let registrations_ok = unique_keys
        && !report
            .corrupt_registrations
            .iter()
            .any(|id| classified.contains(id) || report.busy_registrations.contains(id))
        && !report
            .busy_registrations
            .iter()
            .any(|id| classified.contains(id));
    let existing: Vec<&String> = report
        .referenced
        .iter()
        .chain(&report.unreferenced)
        .chain(&report.busy_objects)
        .chain(&report.corrupt_objects)
        .collect();
    let all: HashSet<&String> = existing
        .iter()
        .copied()
        .chain(&report.missing_referenced)
        .collect();
    let logical: u128 = report.logical_bytes.parse().unwrap_or(0);
    let unreferenced_logical: u128 = report.unreferenced_logical_bytes.parse().unwrap_or(0);
    let objects_ok = all.len() == existing.len() + report.missing_referenced.len()
        && report.objects_total == existing.len()
        && unreferenced_logical <= logical
        && !(existing.is_empty() && logical != 0)
        && !(report.referenced.len() + report.unreferenced.len() > 0 && logical == 0)
        && !(report.unreferenced.is_empty() && unreferenced_logical != 0)
        && !(!report.unreferenced.is_empty() && unreferenced_logical == 0);
    registrations_ok && objects_ok
}

/// `StoreMaintenanceService.status`.
pub fn store_status<S: ProjectStateInspector>(
    states: &S,
    runtime: &StoreMaintenanceRuntime<'_>,
) -> Result<StoreStatusReport, StoreMaintenanceError> {
    let store_root = default_store_root(runtime)?;
    run_store_status(states, runtime, &store_root)
}

/// `pruneReportFromStatus`.
fn prune_report_from_status(
    status: &StoreStatusReport,
    dry_run: bool,
) -> Result<StorePruneReport, StoreMaintenanceError> {
    let blocked = |message: &str| fail(StoreMaintenanceErrorCode::PruneBlocked, message);
    if !dry_run
        && status.transaction == "idle"
        && !status.busy_objects.is_empty()
        && status.stale.is_empty()
        && status.corrupt_registrations.is_empty()
        && status.busy_registrations.is_empty()
        && status.corrupt_objects.is_empty()
    {
        return Err(blocked(
            "A package is being downloaded into the local store, or its download stopped less than 10 minutes ago; run erden store prune again once it finishes",
        ));
    }
    if status.transaction == "busy"
        || !status.stale.is_empty()
        || !status.corrupt_registrations.is_empty()
        || !status.busy_registrations.is_empty()
        || !status.busy_objects.is_empty()
        || !status.corrupt_objects.is_empty()
    {
        return Err(blocked(
            "The local store contains ambiguous, busy, corrupt, or stale truth and cannot be pruned",
        ));
    }
    let mut retired: Vec<Registration> = status
        .superseded
        .iter()
        .chain(&status.orphaned)
        .cloned()
        .collect();
    sort_keys(&mut retired, Registration::key);
    let empty = retired.is_empty() && status.unreferenced.is_empty();
    Ok(StorePruneReport {
        dry_run,
        retired,
        removed: status.unreferenced.clone(),
        logical_bytes: status.unreferenced_logical_bytes.clone(),
        outcome: if empty {
            "nothing-to-prune"
        } else if dry_run {
            "planned"
        } else {
            "pruned"
        },
    })
}

fn retired_of(result: &PruneStoreResult) -> Vec<Registration> {
    let mut retired: Vec<Registration> = result
        .registration_generations
        .iter()
        .map(|entry| Registration {
            registration_id: entry.registration_id.clone(),
            generation_sha256: entry.generation_sha256.clone(),
            canonical_iri: entry.project.canonical_iri.clone(),
            alias: entry.project.alias.clone(),
        })
        .collect();
    sort_keys(&mut retired, Registration::key);
    retired
}

/// What `store prune` does: plan only (`--dry-run`, which writes nothing), or prune, which takes the commit token.
#[derive(Debug, Clone, Copy)]
pub enum PruneMode<'a> {
    DryRun,
    Prune(&'a Committed),
}

/// `StoreMaintenanceService.prune`.
pub fn store_prune<S: ProjectStateInspector>(
    states: &S,
    runtime: &mut StoreMaintenanceRuntime<'_>,
    mode: PruneMode<'_>,
) -> Result<StorePruneReport, StoreMaintenanceError> {
    // Only a prune holds the token: a dry run cannot reach anything that writes.
    let committed = match mode {
        PruneMode::DryRun => None,
        PruneMode::Prune(committed) => Some(committed),
    };
    let dry_run = committed.is_none();
    let store_root = default_store_root(runtime)?;
    let blocked = |message: &str| fail(StoreMaintenanceErrorCode::PruneBlocked, message);
    let mut status = run_store_status(states, runtime, &store_root)?;
    let empty_input = PruneStoreInput {
        store_root: store_root.clone(),
        registration_generations: Vec::new(),
        archive_sha256s: Vec::new(),
    };
    let ops = runtime.ops;
    if let Some(committed) = committed
        && status.transaction == "idle"
        && !status.busy_objects.is_empty()
    {
        let now_ms = (runtime.now_ms)();
        let mut effects = Effects {
            token: &mut *runtime.token,
            now_ms,
        };
        prune_store(committed, &ops, &empty_input, &mut effects).map_err(|cause| {
            blocked("The abandoned package downloads could not be removed safely")
                .caused_by(cause.chain())
        })?;
        status = run_store_status(states, runtime, &store_root)?;
    }
    if let Some(committed) = committed
        && status.transaction == "busy"
    {
        let now_ms = (runtime.now_ms)();
        let mut effects = Effects {
            token: &mut *runtime.token,
            now_ms,
        };
        let recovered =
            prune_store(committed, &ops, &empty_input, &mut effects).map_err(|cause| {
                blocked(
                "The interrupted store administration transaction could not be recovered safely",
            )
            .caused_by(cause.chain())
            })?;
        let after = run_store_status(states, runtime, &store_root)?;
        if after.transaction != "idle" {
            return Err(blocked(
                "The recovered store administration transaction remains active",
            ));
        }
        return Ok(StorePruneReport {
            dry_run: false,
            retired: retired_of(&recovered),
            removed: recovered.archive_sha256s.clone(),
            logical_bytes: recovered.logical_bytes.clone(),
            outcome: if recovered.registrations == 0 && recovered.objects == 0 {
                "nothing-to-prune"
            } else {
                "pruned"
            },
        });
    }
    let planned = prune_report_from_status(&status, dry_run)?;
    let Some(committed) = committed else {
        return Ok(planned);
    };
    if planned.outcome == "nothing-to-prune" {
        return Ok(planned);
    }
    let input = PruneStoreInput {
        store_root,
        registration_generations: planned
            .retired
            .iter()
            .map(|item| (item.registration_id.clone(), item.generation_sha256.clone()))
            .collect(),
        archive_sha256s: planned.removed.clone(),
    };
    let now_ms = (runtime.now_ms)();
    let mut effects = Effects {
        token: &mut *runtime.token,
        now_ms,
    };
    let result = prune_store(committed, &ops, &input, &mut effects).map_err(|cause| {
        blocked("The authenticated store prune could not complete safely").caused_by(cause.chain())
    })?;
    if result.status != "pruned"
        || result.registrations != planned.retired.len()
        || result.objects != planned.removed.len()
        || result.logical_bytes != planned.logical_bytes
        || retired_of(&result) != planned.retired
        || result.archive_sha256s != planned.removed
    {
        return Err(fail(
            StoreMaintenanceErrorCode::IndexUnavailable,
            "The local store returned inconsistent prune truth",
        ));
    }
    Ok(StorePruneReport {
        dry_run: false,
        outcome: "pruned",
        ..planned
    })
}
