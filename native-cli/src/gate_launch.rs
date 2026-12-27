//! The front as the installed CLI's native gate. A release ships no `erden-gate` executable: the Node.js CLI's
//! `erden check-native`, and its `erden check` with the `nativeGate` future flag on, run this front as the gate
//! instead (`bundledNativeGate` in packages/project/src/check/native-gate.ts), with [`GATE_ARGUMENT`] before the
//! gate's own arguments and [`GATE_VARIABLE`] set to `1`. The front then answers exactly as `erden-gate <arguments>`
//! does (native-gate/src/cli.rs), before anything else and with no session, as the gate has none. Without the
//! variable the argument is the Node.js CLI's unknown command, as it is when typed by hand.

use std::ffi::OsString;

/// The first argument of a launch as the gate.
pub const GATE_ARGUMENT: &str = "--erden-internal-gate";

/// The variable the Node.js CLI sets, to `1`, when it launches the front as the gate.
pub const GATE_VARIABLE: &str = "ERDEN_INTERNAL_GATE";

/// The gate's arguments when this process was launched as the gate: [`GATE_ARGUMENT`] first, [`GATE_VARIABLE`] set to
/// `1`, and every argument after it text (the gate takes no other).
pub fn launched_as_gate(arguments: &[OsString]) -> Option<Vec<String>> {
    launched_as_gate_with(arguments, std::env::var_os(GATE_VARIABLE).as_deref())
}

fn launched_as_gate_with(
    arguments: &[OsString],
    variable: Option<&std::ffi::OsStr>,
) -> Option<Vec<String>> {
    let (first, rest) = arguments.split_first()?;
    if first != GATE_ARGUMENT || variable != Some(std::ffi::OsStr::new("1")) {
        return None;
    }
    rest.iter()
        .map(|argument| argument.to_str().map(str::to_owned))
        .collect()
}

/// Runs the gate for those arguments and gives its exit code.
pub fn serve(arguments: &[String]) -> i32 {
    erden_gate::cli::write(&erden_gate::cli::run(arguments))
}

#[cfg(test)]
mod tests {
    use std::ffi::{OsStr, OsString};

    use super::{GATE_ARGUMENT, launched_as_gate_with};

    fn arguments(items: &[&str]) -> Vec<OsString> {
        items.iter().map(OsString::from).collect()
    }

    #[test]
    fn answers_as_the_gate_only_when_launched_so() {
        let launch = arguments(&[GATE_ARGUMENT, "check", "/p", "--offline", "--json"]);
        assert_eq!(
            launched_as_gate_with(&launch, Some(OsStr::new("1"))),
            Some(vec![
                "check".to_owned(),
                "/p".to_owned(),
                "--offline".to_owned(),
                "--json".to_owned()
            ])
        );
        assert_eq!(
            launched_as_gate_with(&arguments(&[GATE_ARGUMENT]), Some(OsStr::new("1"))),
            Some(Vec::new())
        );
        // Typed by hand, without the variable or with another value, it is the Node.js CLI's unknown command.
        assert_eq!(launched_as_gate_with(&launch, None), None);
        assert_eq!(launched_as_gate_with(&launch, Some(OsStr::new("0"))), None);
        assert_eq!(launched_as_gate_with(&launch, Some(OsStr::new(""))), None);
        // Only as the first argument.
        assert_eq!(
            launched_as_gate_with(&arguments(&["check", GATE_ARGUMENT]), Some(OsStr::new("1"))),
            None
        );
        assert_eq!(launched_as_gate_with(&[], Some(OsStr::new("1"))), None);
    }

    #[test]
    fn refuses_an_argument_that_is_not_text() {
        use std::os::unix::ffi::OsStringExt;
        let launch = vec![
            OsString::from(GATE_ARGUMENT),
            OsString::from("check"),
            OsString::from_vec(vec![0xff, 0xfe]),
        ];
        assert_eq!(launched_as_gate_with(&launch, Some(OsStr::new("1"))), None);
    }
}
