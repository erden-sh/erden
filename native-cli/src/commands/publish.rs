//! `erden publish <version>`: `runPublishCommand` in apps/cli/src/registry.ts. Not ported yet: every invocation is the Node.js CLI's.

use super::{Invocation, Outcome};

pub const NAMES: &[&str] = &["publish"];

pub fn run(_invocation: &Invocation) -> Outcome {
    Outcome::HandOff
}
