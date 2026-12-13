//! `erden --version`, `-V` and `version`: the CLI version, whatever follows (as `runCli` does).

use super::{Answer, Invocation, Outcome};

pub const NAMES: &[&str] = &["--version", "-V", "version"];

pub fn run(_invocation: &Invocation) -> Outcome {
    Outcome::Answered(Answer::stdout(format!("{}\n", crate::CLI_VERSION)))
}
