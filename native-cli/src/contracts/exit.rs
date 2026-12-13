//! `CLI_EXIT` of apps/cli/src/main.ts: the exit codes of every command.
#![allow(dead_code)] // The ports use them.

pub const SUCCESS: i32 = 0;
/// The command ran and the answer is no: a check that did not pass, lint errors, a failed question.
pub const SEMANTIC_FAILURE: i32 = 1;
/// A usage error (`CLI_USAGE`).
pub const USAGE: i32 = 2;
/// The command could not complete.
pub const OPERATIONAL: i32 = 3;
/// An answer that is labeled partial: some of what it should cover was unavailable (`erden query`).
pub const PARTIAL: i32 = 4;
