//! Where the CLI keeps its state, its caches and its package store, decided from the environment as the Node.js CLI
//! decides it. Each returns None where the CLI has no such directory (a variable unset or not absolute); what a
//! command does then is the command's (most refuse with their own code, which a port leaves to the Node.js CLI until
//! it ports that refusal). Tests set these variables for a child process only: never let a test reach the real
//! `~/.config/erden`, `~/.cache/erden` or `~/.local/share/erden`.
#![allow(dead_code)] // cache_directory and store_root are for the ports.

use std::path::{Path, PathBuf};

fn env(name: &str) -> Option<String> {
    std::env::var(name).ok()
}

/// `stateDirectory` of apps/cli/src/installation.ts: `$XDG_CONFIG_HOME/erden`, else `$HOME/.config/erden`
/// (`%LOCALAPPDATA%\Erden` on Windows). Telemetry, the update check, credentials and the front's engine records.
pub fn state_directory() -> Option<PathBuf> {
    let windows = cfg!(windows);
    let base = if windows {
        env("LOCALAPPDATA")
    } else {
        match env("XDG_CONFIG_HOME") {
            Some(base) => Some(base),
            None => env("HOME").map(|home| format!("{}/.config", home.trim_end_matches('/'))),
        }
    }?;
    if !Path::new(&base).is_absolute() {
        return None;
    }
    Some(Path::new(&base).join(if windows { "Erden" } else { "erden" }))
}

/// The CLI's cache root, as `defaultEntailmentCacheDirectory` (packages/project/src/query/entailment-cache.ts) and
/// the native gate find it: a non-empty absolute `$XDG_CACHE_HOME`, else a non-empty absolute `$HOME` + `.cache`,
/// then `erden` (`%LOCALAPPDATA%\Erden\cache` on Windows).
pub fn cache_directory() -> Option<PathBuf> {
    let absolute = |value: &String| !value.is_empty() && Path::new(value).is_absolute();
    if cfg!(windows) {
        return env("LOCALAPPDATA")
            .filter(absolute)
            .map(|local| Path::new(&local).join("Erden").join("cache"));
    }
    if let Some(xdg) = env("XDG_CACHE_HOME").filter(absolute) {
        return Some(Path::new(&xdg).join("erden"));
    }
    env("HOME")
        .filter(absolute)
        .map(|home| Path::new(&home).join(".cache").join("erden"))
}

/// `resolveDefaultStoreRoot` of packages/project/src/store/filesystem.ts on POSIX: a non-empty absolute
/// `$XDG_DATA_HOME`, else `$HOME/.local/share`, then `erden/store/v1`. Node.js's `homedir()` falls back to the
/// password database when HOME is unset; the front does not, and returns None (hand off). Windows: None for now.
pub fn store_root() -> Option<PathBuf> {
    if cfg!(windows) {
        return None;
    }
    let home = env("HOME").filter(|home| Path::new(home).is_absolute())?;
    let base =
        match env("XDG_DATA_HOME").filter(|xdg| !xdg.is_empty() && Path::new(xdg).is_absolute()) {
            Some(xdg) => PathBuf::from(xdg),
            None => Path::new(&home).join(".local").join("share"),
        };
    Some(base.join("erden").join("store").join("v1"))
}
