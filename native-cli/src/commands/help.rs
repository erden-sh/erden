//! `erden help`, `--help`, `-h` and no arguments: the CLI help. With more arguments the CLI refuses with a usage
//! error, which is the Node.js CLI's for now.

use super::{Answer, Invocation, Outcome};
use crate::generated::help::CLI_HELP;

pub const NAMES: &[&str] = &["--help", "-h", "help"];

pub fn run(invocation: &Invocation) -> Outcome {
    if !invocation.rest.is_empty() {
        return Outcome::HandOff;
    }
    Outcome::Answered(Answer::stdout(CLI_HELP))
}
