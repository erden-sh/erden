//! `erden query`: `runQueryCommand` in apps/cli/src/query.ts. Not ported yet: every invocation is the Node.js CLI's.

use super::{Invocation, Outcome};

pub const NAMES: &[&str] = &["query"];

pub fn run(_invocation: &Invocation) -> Outcome {
    Outcome::HandOff
}
