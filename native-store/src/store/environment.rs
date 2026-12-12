//! store/filesystem.ts: where the default store lives (`resolveDefaultStoreRoot`) and the environment it reads.

use super::error::{StoreError, StoreErrorCode};
use crate::node_path::{posix, win32};

/// `StoreEnvironment`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoreEnvironment {
    /// `process.platform`, such as `linux` or `win32`.
    pub platform: String,
    pub local_app_data: Option<String>,
    pub xdg_data_home: Option<String>,
    pub user_home: String,
}

/// `nodeStoreEnvironment`: the platform as Node names it, `LOCALAPPDATA`, `XDG_DATA_HOME` and the home directory as
/// `os.homedir()` finds it (`HOME`, else the password database).
pub fn current_store_environment() -> StoreEnvironment {
    let platform = match std::env::consts::OS {
        "macos" => "darwin",
        "windows" => "win32",
        other => other,
    }
    .to_owned();
    let var = |name: &str| std::env::var_os(name).map(|value| value.to_string_lossy().into_owned());
    StoreEnvironment {
        platform,
        local_app_data: var("LOCALAPPDATA"),
        xdg_data_home: var("XDG_DATA_HOME"),
        user_home: home_directory(),
    }
}

fn home_directory() -> String {
    #[cfg(windows)]
    let variable = "USERPROFILE";
    #[cfg(not(windows))]
    let variable = "HOME";
    if let Some(home) = std::env::var_os(variable).filter(|value| !value.is_empty()) {
        return home.to_string_lossy().into_owned();
    }
    #[allow(deprecated)]
    std::env::home_dir()
        .map(|path| path.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn invalid_home() -> StoreError {
    StoreError::new(
        StoreErrorCode::StoreInvalidInput,
        "The user data home must be an absolute path",
    )
}

/// `resolveDefaultStoreRoot`.
pub fn resolve_default_store_root(environment: &StoreEnvironment) -> Result<String, StoreError> {
    if environment.platform == "win32" {
        if !win32::is_absolute(&environment.user_home) {
            return Err(invalid_home());
        }
        let base = match &environment.local_app_data {
            Some(local) if !local.is_empty() && win32::is_absolute(local) => local.clone(),
            _ => win32::join(&[&environment.user_home, "AppData", "Local"]),
        };
        return Ok(win32::join(&[&base, "Erden", "store", "v1"]));
    }
    if !posix::is_absolute(&environment.user_home) {
        return Err(invalid_home());
    }
    let base = match &environment.xdg_data_home {
        Some(xdg) if !xdg.is_empty() && posix::is_absolute(xdg) => xdg.clone(),
        _ => posix::join(&[&environment.user_home, ".local", "share"]),
    };
    Ok(posix::join(&[&base, "erden", "store", "v1"]))
}
