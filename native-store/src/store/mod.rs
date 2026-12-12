//! packages/project/src/store: the local package store (Unix only, like the package-format extractor).

#[cfg(unix)]
pub mod admin;
pub mod environment;
pub mod error;
#[cfg(unix)]
pub mod fsops;
#[cfg(unix)]
pub mod install;
pub mod marker;
#[cfg(unix)]
pub mod object;
#[cfg(unix)]
pub mod prune;

pub use environment::{StoreEnvironment, current_store_environment, resolve_default_store_root};
pub use error::{StoreError, StoreErrorCode};
