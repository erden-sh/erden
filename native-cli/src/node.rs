//! Running the Node.js CLI for every command the front does not answer itself: the same arguments, standard input,
//! output and error, environment and exit code. On Unix the front replaces itself with it (`exec`), so signals, the
//! process id and the exit status are the Node.js CLI's own; elsewhere it waits for it and exits with its code.
//!
//! Where the Node.js CLI is, first match:
//! 1. `ERDEN_NODE_CLI`: an absolute path to its entry script (`.js`, `.mjs`, `.cjs`, run with `node` from `PATH`) or
//!    to a single executable;
//! 2. a source checkout: `apps/cli/dist/bin.js` in a directory at or above the front's executable, run with `node`;
//! 3. release seam: `<root>/lib/erden-node` beside the front's `<root>/bin/erden`, the release single executable
//!    renamed once the front takes `bin/erden`. No archive has that layout yet (release/ is unchanged). Before it
//!    does, the installation probe of apps/cli/src/installation.ts must move here: it classifies an install from its
//!    own executable path, `<root>/bin/erden`, which would then be this front.

use std::ffi::{OsStr, OsString};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;

/// The variable that names the Node.js CLI.
pub const NODE_CLI_ENVIRONMENT: &str = "ERDEN_NODE_CLI";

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
    let mut directory = executable.parent();
    while let Some(current) = directory {
        let bin = current.join("apps/cli/dist/bin.js");
        if bin.is_file() {
            return Ok(NodeCli::Script(bin));
        }
        directory = current.parent();
    }
    if let Some(release) = release_node_cli(&executable) {
        return Ok(NodeCli::Executable(release));
    }
    Err(format!(
        "the Node.js CLI was not found; set {NODE_CLI_ENVIRONMENT} to its bin.js or single executable"
    ))
}

/// `<root>/lib/erden-node` for a front at `<root>/bin/erden`, when it exists.
fn release_node_cli(executable: &Path) -> Option<PathBuf> {
    let candidate =
        crate::installation::release_node(executable.parent()?.parent()?, cfg!(windows));
    candidate.is_file().then_some(candidate)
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
/// --erden-background-job <job>`, or `node <dist>/background.js <job>` beside a `bin.js`, detached in its own session
/// with no standard streams, in the temporary directory. The front does not wait for it.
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
