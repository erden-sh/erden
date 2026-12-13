//! store-path: `erden store path`, the default store root as a report (operation.ts, report.ts, render.ts).

use crate::js::{is_terminal_unsafe, json_string, terminal_text};
use crate::node_path::{posix, win32};
use crate::store::environment::{StoreEnvironment, resolve_default_store_root};

pub const STORE_PATH_REPORT_VERSION: &str = "erden.store-path-report/v1";

/// `StorePathError` (its one code is `STORE_PATH_ENVIRONMENT_UNAVAILABLE`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StorePathError {
    pub code: &'static str,
    pub message: String,
}

/// `StorePathReport` (`schema` and `outcome` are fixed).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StorePathReport {
    pub store_root: String,
}

fn unavailable() -> StorePathError {
    StorePathError {
        code: "STORE_PATH_ENVIRONMENT_UNAVAILABLE",
        message: "The default local package store path is unavailable".to_owned(),
    }
}

/// `decodeStorePathReport`'s rules: a non-empty absolute (POSIX or Windows) path without unsafe characters.
pub fn is_valid_store_path_report(report: &StorePathReport) -> bool {
    !report.store_root.is_empty()
        && !report.store_root.chars().any(is_terminal_unsafe)
        && (posix::is_absolute(&report.store_root) || win32::is_absolute(&report.store_root))
}

/// `storePath()` over an environment port: the environment snapshot must have a non-empty platform and home.
pub fn store_path(environment: &StoreEnvironment) -> Result<StorePathReport, StorePathError> {
    if environment.platform.is_empty() || environment.user_home.is_empty() {
        return Err(unavailable());
    }
    let store_root = resolve_default_store_root(environment).map_err(|_| unavailable())?;
    let report = StorePathReport { store_root };
    if !is_valid_store_path_report(&report) {
        return Err(unavailable());
    }
    Ok(report)
}

/// `renderStorePathReport`.
pub fn render_store_path_report(report: &StorePathReport) -> String {
    format!("{}\n", report.store_root)
}

/// `encodeStorePathReport`.
pub fn encode_store_path_report(report: &StorePathReport) -> String {
    format!(
        "{{\"outcome\":\"resolved\",\"schema\":{},\"storeRoot\":{}}}\n",
        json_string(STORE_PATH_REPORT_VERSION),
        json_string(&report.store_root)
    )
}

/// `renderStorePathError`.
pub fn render_store_path_error(error: &StorePathError) -> String {
    format!(
        "Erden store path failed [{}]: {}\n",
        terminal_text(error.code),
        terminal_text(&error.message)
    )
}
