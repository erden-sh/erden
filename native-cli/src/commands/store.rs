//! `erden store <path|status|prune>`: `storeCommand` in apps/cli/src/main.ts. Not ported yet: every invocation is the Node.js CLI's.

use super::{Invocation, Outcome};

pub const NAMES: &[&str] = &["store"];

pub fn run(_invocation: &Invocation) -> Outcome {
    Outcome::HandOff
}
