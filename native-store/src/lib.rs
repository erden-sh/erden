//! A port of packages/project, Erden's local package store and project dependency logic (store, store-maintenance,
//! store-path, project-lock, project-dependencies, project-dependency-state, install, dependencies, project-path), and
//! of the lock and manifest contracts they rest on (packages/contracts: lock, manifest).
//!
//! Parity bar: the same bytes, codes and messages as the TypeScript. `tests/` replays goldens captured from the
//! TypeScript by `scripts/capture-goldens.mjs`; `scripts/differential-fs.mjs` drives both implementations on the same
//! fixture stores and projects.

pub mod commit;
pub mod contracts;
pub mod dependencies;
pub mod js;
pub mod jsonv;
pub mod node_path;
#[cfg(unix)]
pub mod project_dependencies;
#[cfg(unix)]
pub mod project_dependency_state;
#[cfg(unix)]
pub mod project_install;
#[cfg(unix)]
pub mod project_lock;
#[cfg(unix)]
pub mod project_path;
pub mod store;
#[cfg(unix)]
pub mod store_maintenance;
pub mod store_path;
pub mod yaml;
