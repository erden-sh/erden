//! `erden publication <attempt-id>`: `runPublicationCommand` in apps/cli/src/registry.ts. Not ported yet: every invocation is the Node.js CLI's.

use super::{Invocation, Outcome};

pub const NAMES: &[&str] = &["publication"];

pub fn run(_invocation: &Invocation) -> Outcome {
    Outcome::HandOff
}
