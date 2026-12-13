//! `erden completions <shell>`: `completionsCommand` in apps/cli/src/main.ts. The scripts are generated from the CLI's
//! own `completionScript` (src/generated/completions.rs); anything but exactly one known shell is the CLI's usage error.

use super::{Answer, Invocation, Outcome};
use crate::contracts::recovery::usage_failure;
use crate::generated::completions::{COMPLETION_SCRIPTS, COMPLETION_SHELLS};

pub const NAMES: &[&str] = &["completions"];

/// The script for `shell`, with `pwsh` as another name for `powershell`.
fn script(shell: &str) -> Option<&'static str> {
    let shell = if shell == "pwsh" { "powershell" } else { shell };
    COMPLETION_SCRIPTS
        .iter()
        .find(|(name, _)| *name == shell)
        .map(|(_, script)| *script)
}

pub fn run(invocation: &Invocation) -> Outcome {
    if let [shell] = invocation.rest
        && let Some(script) = script(shell)
    {
        return Outcome::Answered(Answer::stdout(script));
    }
    // `runCli` reads `--json` from every argument, the command's included.
    let json = invocation.rest.iter().any(|argument| argument == "--json");
    let message = format!("completions requires one shell: {COMPLETION_SHELLS}");
    match usage_failure("completions", &message, json) {
        Some(answer) => Outcome::Answered(answer),
        None => Outcome::HandOff,
    }
}

#[cfg(test)]
mod tests {
    use super::{Invocation, Outcome, run};

    fn answer(rest: &[&str]) -> (Vec<u8>, i32) {
        let rest: Vec<String> = rest.iter().map(|value| (*value).to_owned()).collect();
        match run(&Invocation {
            name: "completions",
            rest: &rest,
        }) {
            Outcome::Answered(answer) => (answer.stdout, answer.code),
            Outcome::HandOff => panic!("handed off"),
        }
    }

    #[test]
    fn pwsh_is_powershell_and_others_are_usage_errors() {
        assert_eq!(answer(&["pwsh"]), answer(&["powershell"]));
        assert!(answer(&["bash"]).0.starts_with(b"# bash completion"));
        for rest in [&[][..], &["sh"][..], &["bash", "zsh"][..], &["--json"][..]] {
            assert_eq!(answer(rest), (Vec::new(), crate::contracts::exit::USAGE));
        }
    }
}
