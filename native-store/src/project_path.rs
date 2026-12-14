//! packages/project/src/project-path: `erden path <identifier>`, the authenticated physical directory of one
//! installed dependency layer.

use crate::contracts::identity::{is_canonical_ontology_iri, is_scoped_alias};
use crate::contracts::lock::{LockToolchain, decode_lock_toolchain};
use crate::js::terminal_text;
use crate::jsonv::{object, string};
use crate::project_dependency_state::{
    InspectStateInput, StateErrorCode, inspect_project_dependency_state,
    recheck_project_dependency_state,
};
use crate::project_lock::ProjectLockInspection;
use crate::store::fsops::Ops;
use crate::store::install::{ResolvedLayerPath, path_for_layer};
use crate::store::{StoreError, StoreErrorCode};

pub const PROJECT_PATH_REPORT_VERSION: &str = "erden.path-report/v1";

/// `ProjectPathErrorCode`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProjectPathErrorCode {
    InvalidInput,
    ManifestUnavailable,
    ToolchainUnavailable,
    LockInvalid,
    LockRequired,
    LockStale,
    InstallUnavailable,
    LayerNotFound,
    StoreFailure,
}

impl ProjectPathErrorCode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::InvalidInput => "PROJECT_PATH_INVALID_INPUT",
            Self::ManifestUnavailable => "PROJECT_PATH_MANIFEST_UNAVAILABLE",
            Self::ToolchainUnavailable => "PROJECT_PATH_TOOLCHAIN_UNAVAILABLE",
            Self::LockInvalid => "PROJECT_PATH_LOCK_INVALID",
            Self::LockRequired => "PROJECT_PATH_LOCK_REQUIRED",
            Self::LockStale => "PROJECT_PATH_LOCK_STALE",
            Self::InstallUnavailable => "PROJECT_PATH_INSTALL_UNAVAILABLE",
            Self::LayerNotFound => "PROJECT_PATH_LAYER_NOT_FOUND",
            Self::StoreFailure => "PROJECT_PATH_STORE_FAILURE",
        }
    }
}

/// `ProjectPathError`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectPathError {
    pub code: ProjectPathErrorCode,
    pub message: String,
}

fn error(code: ProjectPathErrorCode, message: &str) -> ProjectPathError {
    ProjectPathError {
        code,
        message: message.to_owned(),
    }
}

/// `ProjectPathOptions`, with the process context the TypeScript reads implicitly.
#[derive(Debug, Clone)]
pub struct ProjectPathOptions {
    pub identifier: String,
    pub from: Option<String>,
    pub manifest_path: Option<String>,
    /// `process.cwd()`.
    pub cwd: String,
    pub tools_version: Option<String>,
}

/// `ProjectPathReport`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectPathReport {
    pub project_canonical_iri: String,
    pub project_alias: String,
    pub layer: ResolvedLayerPath,
}

fn unsafe_path_character(character: char) -> bool {
    matches!(character as u32,
        0x0000..=0x001f
            | 0x007f..=0x009f
            | 0x061c
            | 0x200e
            | 0x200f
            | 0x2028
            | 0x2029
            | 0x202a..=0x202e
            | 0x2066..=0x206f)
}

/// The physical-path half of `decodeProjectPathReport`; the identities come from an authenticated lock.
fn safe_report_path(path: &str) -> bool {
    !path.is_empty() && !path.chars().any(unsafe_path_character) && path.starts_with('/')
}

/// `storeFailure`.
fn store_failure(cause: &StoreError) -> ProjectPathError {
    match cause.code {
        StoreErrorCode::LayerNotFound => error(
            ProjectPathErrorCode::LayerNotFound,
            "The requested layer is not present in the authenticated installation",
        ),
        StoreErrorCode::InstallMissing
        | StoreErrorCode::InstallBusy
        | StoreErrorCode::InstallRepairRequired => error(
            ProjectPathErrorCode::InstallUnavailable,
            "Run erden install to create the authenticated project dependency closure",
        ),
        _ => error(
            ProjectPathErrorCode::StoreFailure,
            "The authenticated project layer could not be resolved",
        ),
    }
}

/// `ProjectPathService.path`; `current_toolchain` is `CurrentToolchain.inspect` (None when it fails).
pub fn project_path(
    options: &ProjectPathOptions,
    current_toolchain: &dyn Fn() -> Option<LockToolchain>,
    ops: &Ops,
) -> Result<ProjectPathReport, ProjectPathError> {
    let invalid_path_option = |value: &Option<String>| {
        value
            .as_ref()
            .is_some_and(|v| v.is_empty() || v.contains('\0'))
    };
    if !(is_canonical_ontology_iri(&options.identifier) || is_scoped_alias(&options.identifier))
        || invalid_path_option(&options.from)
        || invalid_path_option(&options.manifest_path)
        || (options.from.is_some() && options.manifest_path.is_some())
    {
        return Err(error(
            ProjectPathErrorCode::InvalidInput,
            "The path options are invalid",
        ));
    }
    let toolchain_unavailable = || {
        error(
            ProjectPathErrorCode::ToolchainUnavailable,
            "The current dependency toolchain is unavailable",
        )
    };
    let toolchain = current_toolchain().ok_or_else(toolchain_unavailable)?;
    decode_lock_toolchain(&toolchain).map_err(|_| toolchain_unavailable())?;
    let state = inspect_project_dependency_state(&InspectStateInput {
        from: options.from.clone(),
        explicit_path: options.manifest_path.clone(),
        cwd: options.cwd.clone(),
        toolchain,
        tools_version: options.tools_version.clone(),
    })
    .map_err(|cause| {
        if cause.code == StateErrorCode::ManifestUnavailable {
            error(
                ProjectPathErrorCode::ManifestUnavailable,
                "The project manifest could not be located, decoded, or authenticated",
            )
        } else {
            error(
                ProjectPathErrorCode::LockInvalid,
                "The project dependency state could not be authenticated",
            )
        }
    })?;
    let body = || -> Result<ProjectPathReport, ProjectPathError> {
        let lock = match &state.lock_inspection {
            ProjectLockInspection::Missing => {
                return Err(error(
                    ProjectPathErrorCode::LockRequired,
                    "Run erden install to create the canonical project lock",
                ));
            }
            ProjectLockInspection::Stale { .. } => {
                return Err(error(
                    ProjectPathErrorCode::LockStale,
                    "Run erden install to update the stale project lock",
                ));
            }
            ProjectLockInspection::Available { lock, .. } => lock,
        };
        let layer = path_for_layer(ops, &state.project.project_root, lock, &options.identifier)
            .map_err(|cause| store_failure(&cause))?;
        if !safe_report_path(&layer.path) {
            return Err(error(
                ProjectPathErrorCode::StoreFailure,
                "The deterministic path report could not be constructed",
            ));
        }
        Ok(ProjectPathReport {
            project_canonical_iri: state.project.manifest.canonical_iri.clone(),
            project_alias: state.project.manifest.alias.clone(),
            layer,
        })
    };
    let outcome = body();
    recheck_project_dependency_state(&state.revision).map_err(|_| {
        error(
            ProjectPathErrorCode::LockInvalid,
            "The project dependency state changed while resolving the layer path",
        )
    })?;
    outcome
}

/// `renderProjectPathReport`.
pub fn render_project_path_report(report: &ProjectPathReport) -> String {
    format!("{}\n", report.layer.path)
}

/// `renderProjectPathError`.
pub fn render_project_path_error(failure: &ProjectPathError) -> String {
    format!(
        "Erden path failed [{}]: {}\n",
        terminal_text(failure.code.as_str()),
        terminal_text(&failure.message)
    )
}

/// `encodeProjectPathReport`.
pub fn encode_project_path_report(report: &ProjectPathReport) -> String {
    let layer = &report.layer;
    format!(
        "{}\n",
        object(vec![
            (
                "layer",
                object(vec![
                    ("archiveSha256", string(&layer.archive_sha256)),
                    ("canonicalIri", string(&layer.canonical_iri)),
                    ("identifier", string(&layer.identifier)),
                    ("path", string(&layer.path)),
                    ("version", string(&layer.version)),
                ]),
            ),
            ("outcome", string("resolved")),
            (
                "project",
                object(vec![
                    ("alias", string(&report.project_alias)),
                    ("canonicalIri", string(&report.project_canonical_iri)),
                ]),
            ),
            ("schema", string(PROJECT_PATH_REPORT_VERSION)),
        ])
        .stringify()
    )
}
