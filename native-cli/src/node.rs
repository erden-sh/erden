//! Running the Node.js CLI for every command the front does not answer itself: the same arguments, standard input,
//! output and error, environment and exit code. On Unix the front replaces itself with it (`exec`), so signals, the
//! process id and the exit status are the Node.js CLI's own; elsewhere it waits for it and exits with its code.
//!
//! Where the Node.js CLI is, first match:
//! 1. `ERDEN_NODE_CLI`: an absolute path to its entry script (`.js`, `.mjs`, `.cjs`, run with `node` from `PATH`) or
//!    to a single executable;
//! 2. a release: `<root>/lib/erden-node` beside the front's `<root>/bin/erden`, the release single executable renamed
//!    once the front takes `bin/erden`. A release front never looks further (`locate_from`), and
//!    apps/cli/src/installation.ts classifies that single executable as the release install it is part of;
//! 3. a source checkout: `apps/cli/dist/bin.js` in a directory at or above the front's executable, run with `node`.

use std::ffi::{OsStr, OsString};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;

/// The variable that names the Node.js CLI.
pub const NODE_CLI_ENVIRONMENT: &str = "ERDEN_NODE_CLI";

#[derive(Debug, PartialEq, Eq)]
enum NodeCli {
    /// An entry script, run as `node <script> ...`.
    Script(PathBuf),
    /// A single executable, run as `<executable> ...`.
    Executable(PathBuf),
}

fn script(path: PathBuf) -> NodeCli {
    let extension = path.extension().and_then(OsStr::to_str);
    if matches!(extension, Some("js" | "mjs" | "cjs")) {
        NodeCli::Script(path)
    } else {
        NodeCli::Executable(path)
    }
}

fn locate() -> Result<NodeCli, String> {
    if let Some(configured) =
        std::env::var_os(NODE_CLI_ENVIRONMENT).filter(|value| !value.is_empty())
    {
        let path = PathBuf::from(configured);
        if !path.is_absolute() {
            return Err(format!("{NODE_CLI_ENVIRONMENT} is not an absolute path"));
        }
        return Ok(script(path));
    }
    let executable = std::env::current_exe()
        .and_then(std::fs::canonicalize)
        .map_err(|error| format!("the front could not find its own executable ({error})"))?;
    locate_from(&executable).ok_or_else(|| {
        format!(
            "the Node.js CLI was not found; set {NODE_CLI_ENVIRONMENT} to its bin.js or single executable"
        )
    })
}

/// The Node.js CLI of the front at `executable` (its real path). A release front, `<root>/bin/erden` with
/// `<root>/lib/erden-node` beside it, runs that single executable and never looks above its root: a release installed
/// inside a project (an npm dependency under `node_modules`) must not run a checkout's `apps/cli/dist/bin.js` that the
/// project happens to hold. Any other front is a checkout's build and runs the checkout's bin.js.
fn locate_from(executable: &Path) -> Option<NodeCli> {
    if let Some(root) = crate::installation::release_root(
        executable,
        cfg!(windows),
        cfg!(any(windows, target_os = "macos")),
    ) {
        return Some(NodeCli::Executable(crate::installation::release_node(
            root,
            cfg!(windows),
        )));
    }
    let mut directory = executable.parent();
    while let Some(current) = directory {
        let bin = current.join("apps/cli/dist/bin.js");
        if bin.is_file() {
            return Some(NodeCli::Script(bin));
        }
        directory = current.parent();
    }
    None
}

/// Where the Node.js CLI that a hand-off would run is, for a command whose answer depends on the modules it would
/// load (the engine resolvers): a checkout's entry script, or the root of the release whose single executable it is.
#[cfg_attr(
    not(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu")),
    allow(dead_code)
)]
pub enum Located {
    /// `node <script>`.
    Script(PathBuf),
    /// `<root>/lib/erden-node`, beside this front's `<root>/bin/erden`.
    Release(PathBuf),
}

/// The Node.js CLI as [`Located`]; None when it was not found, or when `ERDEN_NODE_CLI` names a single executable other
/// than this front's release's own.
#[cfg_attr(
    not(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu")),
    allow(dead_code)
)]
pub fn located() -> Option<Located> {
    match locate().ok()? {
        NodeCli::Script(script) => Some(Located::Script(script)),
        NodeCli::Executable(path) => {
            let executable = std::fs::canonicalize(std::env::current_exe().ok()?).ok()?;
            let root = crate::installation::release_root(
                &executable,
                cfg!(windows),
                cfg!(any(windows, target_os = "macos")),
            )?;
            (path == crate::installation::release_node(root, cfg!(windows)))
                .then(|| Located::Release(root.to_path_buf()))
        }
    }
}

fn command(cli: &NodeCli, arguments: &[OsString]) -> Command {
    let mut command = match cli {
        NodeCli::Script(path) => {
            let mut command = Command::new("node");
            command.arg(path);
            command
        }
        NodeCli::Executable(path) => Command::new(path),
    };
    command.args(arguments);
    command
}

/// Starts the Node.js CLI's background job (session.ts `spawnNodeBackground`): `<single executable>
/// --erden-background-job <job>`, or `node background.js <job>` with the `background.js` beside a `bin.js`, detached in
/// its own session with no standard streams, in the temporary directory. The front does not wait for it.
pub fn spawn_background(job_argument: &str, encoded: &str) -> Option<()> {
    let mut command = match locate().ok()? {
        NodeCli::Script(script) => {
            let mut command = Command::new("node");
            command
                .arg(script.parent()?.join("background.js"))
                .arg(encoded);
            command
        }
        NodeCli::Executable(path) => {
            let mut command = Command::new(path);
            command.arg(job_argument).arg(encoded);
            command
        }
    };
    command
        .current_dir(std::env::temp_dir())
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // SAFETY: setsid is async-signal-safe and touches no memory of this process.
        unsafe {
            command.pre_exec(|| {
                libc::setsid();
                Ok(())
            });
        }
    }
    command.spawn().ok().map(drop)
}

fn could_not_start(reason: &str) -> i32 {
    let mut stderr = std::io::stderr().lock();
    let _ = writeln!(
        stderr,
        "Erden could not start: {reason} [CLI_OPERATIONAL_FAILURE]"
    );
    3
}

/// Runs the Node.js CLI with `arguments` (the front's own, without its program name). On Unix this returns only when
/// it could not be started, with the exit code for that.
pub fn run(arguments: &[OsString]) -> i32 {
    let cli = match locate() {
        Ok(cli) => cli,
        Err(reason) => return could_not_start(&reason),
    };
    let mut command = command(&cli, arguments);
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        let error = command.exec();
        could_not_start(&format!("the Node.js CLI did not start ({error})"))
    }
    #[cfg(not(unix))]
    {
        match command.status() {
            Ok(status) => status.code().unwrap_or(3),
            Err(error) => could_not_start(&format!("the Node.js CLI did not start ({error})")),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;

    use super::{NodeCli, locate_from};

    fn file(path: &Path) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, b"").unwrap();
    }

    /// A release front inside a checkout-like tree (an npm dependency of a project that has its own
    /// apps/cli/dist/bin.js) runs its own single executable; a front without one beside it is a checkout's build.
    #[test]
    fn a_release_front_runs_its_own_single_executable() {
        let base = std::env::temp_dir().join(format!("erden-front-locate-{}", std::process::id()));
        let checkout = base.join("project");
        file(&checkout.join("apps/cli/dist/bin.js"));
        let root = checkout.join("node_modules/@erden-sh/cli-linux-x64");
        let front = root.join(if cfg!(windows) {
            "bin/erden.exe"
        } else {
            "bin/erden"
        });
        file(&front);
        let node = root.join(if cfg!(windows) {
            "lib/erden-node.exe"
        } else {
            "lib/erden-node"
        });
        file(&node);
        assert_eq!(locate_from(&front), Some(NodeCli::Executable(node.clone())));

        // Without the single executable beside it, the same front is a checkout's build.
        fs::remove_file(&node).unwrap();
        assert_eq!(
            locate_from(&front),
            Some(NodeCli::Script(checkout.join("apps/cli/dist/bin.js")))
        );
        // A checkout's build (native-cli/target/release/erden) runs the checkout's bin.js.
        let built = checkout.join("native-cli/target/release/erden");
        file(&built);
        assert_eq!(
            locate_from(&built),
            Some(NodeCli::Script(checkout.join("apps/cli/dist/bin.js")))
        );
        fs::remove_dir_all(&base).unwrap();
    }
}
