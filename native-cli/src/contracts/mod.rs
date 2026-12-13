//! What the CLI's contracts (packages/contracts, apps/cli/src/recovery.ts) fix and every command shares: the exit
//! codes, the manifest and lock the front takes, and the `erden.error/v1` line and recovery lines of a failure.

pub mod exit;
// Only the native check uses the manifest and lock so far; elsewhere they wait for the ports.
#[cfg_attr(
    not(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu")),
    allow(dead_code)
)]
pub mod lock;
#[cfg_attr(
    not(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu")),
    allow(dead_code)
)]
pub mod manifest;
pub mod recovery;
