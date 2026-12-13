//! `erden path <layer>`: `pathCommand` in apps/cli/src/main.ts, over native-store.
//!
//! Usage errors are answered on every platform. The path itself only reads: its report is answered (once the bundled
//! engines verify, as the CLI's toolchain inspection does), and every failure is the Node.js CLI's.

use super::install::common::{json_config_arguments, usage};
use super::{Invocation, Outcome};

pub const NAMES: &[&str] = &["path"];

pub fn run(invocation: &Invocation) -> Outcome {
    let arguments = match json_config_arguments("path", invocation.rest) {
        Ok(arguments) => arguments,
        Err(message) => return usage(invocation.name, invocation.rest, &message),
    };
    let [identifier] = arguments.positional.as_slice() else {
        return usage(
            invocation.name,
            invocation.rest,
            "path requires exactly one layer identifier",
        );
    };
    native(identifier, arguments.config.as_deref(), arguments.json).map_or(Outcome::HandOff, Outcome::Answered)
}

#[cfg(not(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu")))]
fn native(_identifier: &str, _config: Option<&str>, _json: bool) -> Option<super::Answer> {
    None
}

#[cfg(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu"))]
fn native(identifier: &str, config: Option<&str>, json: bool) -> Option<super::Answer> {
    use erden_store::project_path::{
        ProjectPathOptions, encode_project_path_report, project_path, render_project_path_report,
    };
    use erden_store::store::fsops::Ops;

    use super::install::common::{commit, cwd, pinned_toolchain, selection, verify_engines};

    let toolchain = pinned_toolchain();
    let cwd = cwd()?;
    let (from, manifest_path) = selection(&cwd, None, config);
    let options = ProjectPathOptions {
        identifier: identifier.to_owned(),
        from,
        manifest_path,
        cwd,
        tools_version: Some(crate::CLI_VERSION.to_owned()),
    };
    let report = project_path(&options, &move || Some(toolchain.clone()), &Ops::default()).ok()?;
    // The path inspected the toolchain: the CLI verifies the engines then. Nothing hands the command off after it.
    let records = verify_engines()?;
    let _committed = commit(Some(records));
    Some(super::Answer::stdout(if json {
        encode_project_path_report(&report)
    } else {
        render_project_path_report(&report)
    }))
}
