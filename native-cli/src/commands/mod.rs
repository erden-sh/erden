//! The commands the front knows, one module per command of apps/cli/src/main.ts `runCli`, and the dispatch between
//! them. native-cli/PORTING.md says how to port one.
//!
//! The contract every command keeps: `run` either answers the command natively, byte for byte as the Node.js CLI
//! answers it (`Outcome::Answered`, which the front writes after the session starts), or returns `Outcome::HandOff`,
//! and the front runs the Node.js CLI with the same arguments (src/node.rs). A command decides which before it does
//! anything the Node.js CLI would see: it writes no output (it returns it), no file, reads no standard input, sends
//! nothing over the network and changes no environment or working directory. A command that is not ported yet hands
//! every invocation off.

use std::ffi::OsString;

/// One invocation, as the front was started: UTF-8 arguments only (any other goes to the Node.js CLI first).
pub struct Invocation<'a> {
    /// The name it was invoked as: the first argument, or `help` when there is none. One of the module's `NAMES`.
    pub name: &'a str,
    /// The arguments after the name.
    pub rest: &'a [String],
}

/// What the front prints for a command it answers, and its exit code (src/contracts/exit.rs).
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Answer {
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    pub code: i32,
    /// For `check` only: the path that answered it, sent as the telemetry event's `checkPath` (`native` for the
    /// front's own answers, apps/cli/src/session.ts).
    pub check_path: Option<&'static str>,
}

impl Answer {
    /// Success, with `stdout` and nothing on standard error.
    pub fn stdout(stdout: impl Into<Vec<u8>>) -> Self {
        Answer {
            stdout: stdout.into(),
            stderr: Vec::new(),
            code: crate::contracts::exit::SUCCESS,
            check_path: None,
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    /// The front answers: it starts the session, writes this, ends the session and exits with the code.
    Answered(Answer),
    /// The Node.js CLI answers, with the same arguments. Nothing has been written or changed.
    HandOff,
}

/// A command module: the names it answers to and what it does.
pub struct Command {
    pub names: &'static [&'static str],
    pub run: fn(&Invocation) -> Outcome,
}

/// Declares each command module and the registry of them. One line per module, sorted, so that a new command is one
/// line here and its own file.
macro_rules! commands {
    ($($module:ident,)*) => {
        $(pub mod $module;)*

        /// Every command module, in the order of the lines below.
        pub static COMMANDS: &[Command] = &[$(Command { names: $module::NAMES, run: $module::run },)*];
    };
}

commands! {
    add,
    check,
    completions,
    doctor,
    help,
    init,
    install,
    lint,
    login,
    logout,
    pack,
    path,
    publication,
    publish,
    query,
    remove,
    store,
    telemetry,
    update,
    upgrade,
    version,
}

/// The command module invoked as `name`, if any.
fn find(name: &str) -> Option<&'static Command> {
    COMMANDS
        .iter()
        .find(|command| command.names.contains(&name))
}

/// What the front does with `arguments` (its own, without the program name). Arguments that are not all UTF-8, and a
/// name no module has (an unknown command, the background job's argument), go to the Node.js CLI.
pub fn dispatch(arguments: &[OsString]) -> Outcome {
    let Some(arguments) = arguments
        .iter()
        .map(|argument| argument.to_str().map(str::to_owned))
        .collect::<Option<Vec<String>>>()
    else {
        return Outcome::HandOff;
    };
    // `runCli` treats no arguments as `help`.
    let (name, rest) = match arguments.split_first() {
        Some((name, rest)) => (name.as_str(), rest),
        None => ("help", &[][..]),
    };
    match find(name) {
        Some(command) => (command.run)(&Invocation { name, rest }),
        None => Outcome::HandOff,
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::ffi::OsString;

    use super::{COMMANDS, Outcome, dispatch, find};
    use crate::generated::telemetry::TELEMETRY_COMMANDS;

    /// The names `runCli` dispatches on, apps/cli/src/main.ts.
    const RUN_CLI_NAMES: &[&str] = &[
        "--help",
        "--version",
        "-V",
        "-h",
        "add",
        "check",
        "check-native",
        "completions",
        "doctor",
        "help",
        "init",
        "install",
        "lint",
        "login",
        "logout",
        "pack",
        "path",
        "publication",
        "publish",
        "query",
        "remove",
        "store",
        "telemetry",
        "update",
        "upgrade",
        "version",
    ];

    #[test]
    fn the_registry_has_every_command_once() {
        let names: Vec<&str> = COMMANDS
            .iter()
            .flat_map(|command| command.names.iter().copied())
            .collect();
        let unique: BTreeSet<&str> = names.iter().copied().collect();
        assert_eq!(names.len(), unique.len(), "a name is in two modules");
        assert_eq!(unique, RUN_CLI_NAMES.iter().copied().collect());
        for name in TELEMETRY_COMMANDS {
            let first = name.split(' ').next().unwrap();
            assert!(
                *name == "unknown" || find(first).is_some(),
                "{name} has no module"
            );
        }
    }

    #[test]
    fn the_registry_lines_are_sorted() {
        let source = include_str!("mod.rs");
        let block = source
            .split_once("commands! {\n")
            .unwrap()
            .1
            .split_once("\n}")
            .unwrap()
            .0;
        let lines: Vec<&str> = block.lines().map(str::trim).collect();
        let mut sorted = lines.clone();
        sorted.sort_unstable();
        assert_eq!(lines, sorted);
    }

    fn routed(arguments: &[&str]) -> &'static str {
        let arguments: Vec<OsString> = arguments.iter().map(OsString::from).collect();
        match dispatch(&arguments) {
            Outcome::Answered(_) => "native",
            Outcome::HandOff => "node",
        }
    }

    #[test]
    fn hands_off_what_no_module_answers() {
        for arguments in [
            &["nope"][..],
            &["Check", "--json"][..],
            &["--erden-background-job", "x"][..],
            &["lint"][..],
            &["help", "check"][..],
            &["--help", "--json"][..],
        ] {
            assert_eq!(routed(arguments), "node", "{arguments:?}");
        }
        for arguments in [&[][..], &["help"][..], &["-V", "anything"][..]] {
            assert_eq!(routed(arguments), "native", "{arguments:?}");
        }
        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStringExt;
            let arguments = [OsString::from("--version"), OsString::from_vec(vec![0xff])];
            assert_eq!(dispatch(&arguments), Outcome::HandOff);
        }
    }
}
