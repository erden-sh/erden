//! The engines' known-answer tests as the CLI's resolvers run them (`knownAnswer` in
//! reasoner/distribution/src/index.js and shacl/distribution/src/index.js), for the commands whose answer includes one:
//! `doctor` (both engines) and `init` (the reasoner, through the toolchain inspection of the lock).
//!
//! Where the CLI's resolvers and the packages they resolve are depends on the Node.js CLI a hand-off would run
//! (src/node.rs): a checkout's `bin.js` imports them through each package's `node_modules`, and a release's single
//! executable reads them under `<root>/lib/node_modules` (release/lib/bundle.mjs). The front answers only when those
//! are the very engine packages it verifies to their pins (`super::verified`); the pinned binary's answer is then
//! itself pinned byte for byte, and the front spawns it and holds it to that.

use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use sha2::{Digest, Sha256};

use crate::generated::engines::{REASONER_PACKAGE, SHACL_PACKAGE};
use crate::generated::known_answers::KnownAnswer;
use crate::hex;
use crate::node::Located;

/// The resolver packages of the two engines and the platform packages they resolve, each by its real path.
#[derive(Debug, PartialEq, Eq)]
pub struct Resolved {
    pub reasoner_distribution: PathBuf,
    pub shacl_distribution: PathBuf,
    pub reasoner_package: PathBuf,
    pub shacl_package: PathBuf,
}

/// The package directory `name` resolves to from a module in `directory`, as Node.js finds it: the first
/// `node_modules/<name>` with a package.json, from `directory` up (skipping node_modules directories); its real path.
fn resolve_package(directory: &Path, name: &str) -> Option<PathBuf> {
    let mut current = Some(directory);
    while let Some(at) = current {
        // Node.js does not look for node_modules inside a node_modules directory.
        let candidate = at.join("node_modules").join(name);
        if at.file_name().is_none_or(|own| own != "node_modules")
            && candidate.join("package.json").is_file()
        {
            return fs::canonicalize(candidate).ok();
        }
        current = at.parent();
    }
    None
}

/// The platform packages each resolver resolves from its `src/index.js`.
fn with_platform_packages(
    reasoner_distribution: PathBuf,
    shacl_distribution: PathBuf,
) -> Option<Resolved> {
    let reasoner_package =
        resolve_package(&reasoner_distribution.join("src"), REASONER_PACKAGE.name)?;
    let shacl_package = resolve_package(&shacl_distribution.join("src"), SHACL_PACKAGE.name)?;
    Some(Resolved {
        reasoner_distribution,
        shacl_distribution,
        reasoner_package,
        shacl_package,
    })
}

/// From a checkout's `apps/cli/dist/bin.js` (its real path): the modules that import the resolvers are found as
/// Node.js finds them, apps/cli/dist → @erden/project → @erden/ontology → @erden/{reasoner,shacl}-distribution.
pub fn resolved_from_script(script: &Path) -> Option<Resolved> {
    if script.file_name()? != "bin.js" {
        return None;
    }
    let project = resolve_package(script.parent()?, "@erden/project")?;
    let ontology = resolve_package(&project.join("dist"), "@erden/ontology")?;
    let ontology = ontology.join("dist");
    let reasoner_distribution =
        resolve_package(&ontology.join("reasoner"), "@erden/reasoner-distribution")?;
    let shacl_distribution =
        resolve_package(&ontology.join("shacl-engine"), "@erden/shacl-distribution")?;
    with_platform_packages(reasoner_distribution, shacl_distribution)
}

/// From a release root: the bundled resolvers read themselves as `<root>/lib/node_modules/@erden/<resolver>/src`.
pub fn resolved_from_release(root: &Path) -> Option<Resolved> {
    let modules = root.join("lib/node_modules/@erden");
    let reasoner_distribution = fs::canonicalize(modules.join("reasoner-distribution")).ok()?;
    let shacl_distribution = fs::canonicalize(modules.join("shacl-distribution")).ok()?;
    with_platform_packages(reasoner_distribution, shacl_distribution)
}

/// The resolvers and engine packages the Node.js CLI would use, when they are the engine packages the front verifies
/// (`super::packages`); None otherwise.
pub fn resolved() -> Option<Resolved> {
    let resolved = match crate::node::located()? {
        Located::Script(script) => resolved_from_script(&fs::canonicalize(script).ok()?)?,
        Located::Release(root) => resolved_from_release(&root)?,
    };
    let [reasoner, shacl] = super::packages()?;
    (fs::canonicalize(reasoner).ok()? == resolved.reasoner_package
        && fs::canonicalize(shacl).ok()? == resolved.shacl_package)
        .then_some(resolved)
}

/// The resolver's known-answer fixture is a regular file (not a link) with its pinned digest.
pub fn fixture(distribution: &Path, answer: &KnownAnswer) -> Option<()> {
    let path = distribution.join("fixtures/known-answer.request.json");
    if !fs::symlink_metadata(&path).ok()?.file_type().is_file() {
        return None;
    }
    let bytes = fs::read(&path).ok()?;
    (format!("sha256:{}", hex(&Sha256::digest(&bytes))) == answer.fixture_sha256).then_some(())
}

/// What a bounded run of a child gave: its exit status and everything it wrote.
pub struct Ran {
    pub status: std::process::ExitStatus,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

/// The most a child may write to either output pipe: the resolvers' `maxBuffer` (16 MiB, reasoner/distribution and
/// shacl/distribution src/index.js), past which Node.js kills the engine and fails its self-test.
pub const OUTPUT_LIMIT: u64 = 16 * 1024 * 1024;

/// Runs `command` with `input` on its standard input and waits at most `limit` for it to exit with both output pipes
/// closed. Past the deadline the child is killed and reaped and the run is None, as is any failure to spawn, write
/// or read, and output past [`OUTPUT_LIMIT`] on either pipe, which ends the run at once (the caller hands off, and the
/// CLI's own test then fails as Node.js fails it, with the engine killed). Each pipe is drained by a thread of its own, so a child that fills one pipe while the front reads the
/// other cannot stall the run, and a thread left blocked by a grandchild holding a pipe open is not waited for.
pub fn run_bounded(mut command: Command, input: &[u8], limit: Duration) -> Option<Ran> {
    let deadline = Instant::now() + limit;
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .ok()?;
    let (stdin, stdout, stderr) = (child.stdin.take(), child.stdout.take(), child.stderr.take());
    let (sender, receiver) = mpsc::channel::<(u8, Option<Vec<u8>>)>();
    let input = input.to_vec();
    let written = sender.clone();
    std::thread::spawn(move || {
        let ok = stdin.and_then(|mut pipe| pipe.write_all(&input).ok());
        let _ = written.send((0, ok.map(|()| Vec::new())));
    });
    for (index, pipe) in [
        (1u8, stdout.map(|p| Box::new(p) as Box<dyn Read + Send>)),
        (2u8, stderr.map(|p| Box::new(p) as Box<dyn Read + Send>)),
    ] {
        let sender = sender.clone();
        std::thread::spawn(move || {
            // One byte past the limit is enough to know it was passed; the pipe is not read further.
            let bytes = pipe.and_then(|pipe| {
                let mut bytes = Vec::new();
                pipe.take(OUTPUT_LIMIT + 1).read_to_end(&mut bytes).ok()?;
                (bytes.len() as u64 <= OUTPUT_LIMIT).then_some(bytes)
            });
            let _ = sender.send((index, bytes));
        });
    }
    drop(sender);
    let mut parts: [Option<Option<Vec<u8>>>; 3] = [None, None, None];
    let mut finished = || -> Option<()> {
        while parts.iter().any(Option::is_none) {
            let remaining = deadline.checked_duration_since(Instant::now())?;
            let (index, bytes) = receiver.recv_timeout(remaining).ok()?;
            // A failed write or read, or output past the limit, ends the run now: the child is killed below.
            parts[usize::from(index)] = Some(Some(bytes?));
        }
        Some(())
    };
    let drained = finished();
    let status = drained.and_then(|()| {
        loop {
            match child.try_wait() {
                Ok(Some(status)) => break Some(status),
                Ok(None) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(2));
                }
                _ => break None,
            }
        }
    });
    let Some(status) = status else {
        let _ = child.kill();
        let _ = child.wait();
        return None;
    };
    let [written, stdout, stderr] = parts;
    written??;
    Some(Ran {
        status,
        stdout: stdout??,
        stderr: stderr??,
    })
}

/// Spawns `binary` (the platform package's, by its real path) with the request on standard input: it answers the
/// pinned bytes, with nothing on standard error and exit status 0, within half the resolver's timeout (10 s for the
/// reasoner, 30 s for SHACL). Past that the engine is killed and the command handed off, so the CLI runs its own test
/// to its own limit and reports what it finds; the front never reports a failed or slow engine itself.
pub fn passes(package: &Path, binary: &str, answer: &KnownAnswer) -> Option<()> {
    let binary = fs::canonicalize(package.join(binary)).ok()?;
    let ran = run_bounded(
        Command::new(&binary),
        answer.request.as_bytes(),
        Duration::from_millis(answer.timeout_milliseconds / 2),
    )?;
    (ran.status.success()
        && ran.stderr.is_empty()
        && ran.stdout.len() == answer.response_bytes
        && format!("sha256:{}", hex(&Sha256::digest(&ran.stdout))) == answer.response_sha256)
        .then_some(())
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;

    use std::process::Command;
    use std::sync::mpsc;
    use std::time::{Duration, Instant};

    use super::{OUTPUT_LIMIT, Resolved, resolved_from_release, resolved_from_script, run_bounded};
    use crate::generated::engines::{REASONER_PACKAGE, SHACL_PACKAGE};

    /// An engine that writes without stopping, on either pipe, is killed once it passes the output limit, well before
    /// the deadline, and reaped; output up to the limit is kept.
    #[test]
    fn enforces_the_output_limit() {
        let base = std::env::temp_dir().join(format!("erden-front-output-{}", std::process::id()));
        fs::create_dir_all(&base).unwrap();
        let pid_file = base.join("pid");
        for script in [
            "echo $$ > \"$0\"; exec cat /dev/zero",
            "echo $$ > \"$0\"; exec cat /dev/zero >&2",
        ] {
            let _ = fs::remove_file(&pid_file);
            let mut command = Command::new("/bin/sh");
            command.args(["-c", script]).arg(&pid_file);
            let started = Instant::now();
            assert!(
                run_bounded(command, b"", Duration::from_secs(60)).is_none(),
                "{script}"
            );
            assert!(
                started.elapsed() < Duration::from_secs(30),
                "{script}: {:?}",
                started.elapsed()
            );
            let pid: libc::pid_t = fs::read_to_string(&pid_file)
                .unwrap()
                .trim()
                .parse()
                .unwrap();
            // SAFETY: signal 0 only checks whether the process exists; a reaped child does not.
            assert_eq!(
                unsafe { libc::kill(pid, 0) },
                -1,
                "{script}: still running or not reaped"
            );
        }
        fs::remove_dir_all(base).unwrap();
        let mut command = Command::new("/bin/sh");
        command.args(["-c", &format!("head -c {OUTPUT_LIMIT} /dev/zero")]);
        let ran = run_bounded(command, b"", Duration::from_secs(60)).unwrap();
        assert_eq!(ran.stdout.len() as u64, OUTPUT_LIMIT);
    }

    /// An engine that stalls with its pipes open is killed at the deadline, and so is one that closes its pipes and
    /// keeps running; a prompt one answers.
    #[test]
    fn enforces_the_deadline() {
        let limit = Duration::from_millis(300);
        let base =
            std::env::temp_dir().join(format!("erden-front-deadline-{}", std::process::id()));
        fs::create_dir_all(&base).unwrap();
        let pid_file = base.join("pid");
        // Each child blocks until it is killed: one ignoring its input, one with its output closed, one after reading
        // all its input. It writes its process id first, so the test can see it was killed and reaped.
        for script in [
            "echo $$ > \"$0\"; exec sleep 2147483647",
            "echo $$ > \"$0\"; exec >&- 2>&-; exec sleep 2147483647",
            "echo $$ > \"$0\"; cat >/dev/null; exec sleep 2147483647",
        ] {
            let _ = fs::remove_file(&pid_file);
            let mut command = Command::new("/bin/sh");
            command.args(["-c", script]).arg(&pid_file);
            let (sender, receiver) = mpsc::channel();
            let started = Instant::now();
            std::thread::spawn(move || {
                let _ = sender.send(run_bounded(command, b"request", limit).is_none());
            });
            // A deadline checked only after the child exits would never return: give up well before that.
            let timed_out = receiver
                .recv_timeout(limit + Duration::from_secs(5))
                .unwrap_or_else(|_| panic!("{script}: not stopped at the deadline"));
            let elapsed = started.elapsed();
            assert!(timed_out, "{script}");
            assert!(
                elapsed >= limit && elapsed < limit + Duration::from_secs(2),
                "{script}: stopped after {elapsed:?}"
            );
            let pid: libc::pid_t = fs::read_to_string(&pid_file)
                .unwrap()
                .trim()
                .parse()
                .unwrap();
            // SAFETY: signal 0 only checks whether the process exists; a reaped child does not.
            assert_eq!(
                unsafe { libc::kill(pid, 0) },
                -1,
                "{script}: still running or not reaped"
            );
        }
        fs::remove_dir_all(base).unwrap();
        let mut command = Command::new("/bin/sh");
        command.args(["-c", "cat; printf err >&2"]);
        let ran = run_bounded(command, b"request", Duration::from_secs(10)).unwrap();
        assert!(ran.status.success());
        assert_eq!(
            (ran.stdout.as_slice(), ran.stderr.as_slice()),
            (&b"request"[..], &b"err"[..])
        );
    }

    fn package(path: &Path) {
        fs::create_dir_all(path).unwrap();
        fs::write(path.join("package.json"), b"{}").unwrap();
    }

    /// A checkout resolves through each package's node_modules (pnpm's links), a release under lib/node_modules.
    #[test]
    fn resolves_as_node_does() {
        let base =
            std::env::temp_dir().join(format!("erden-front-known-answer-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let checkout = base.join("checkout");
        for path in [
            "packages/project",
            "packages/ontology",
            "reasoner/distribution",
            "shacl/distribution",
        ] {
            package(&checkout.join(path));
        }
        // The compiled target's engine packages, where a checkout has them and under the names its resolvers import.
        let reasoner = format!("reasoner/{}", env!("ERDEN_ENGINE_DIRECTORY"));
        let shacl = format!("shacl/{}", env!("ERDEN_ENGINE_DIRECTORY"));
        package(&checkout.join(&reasoner));
        package(&checkout.join(&shacl));
        let link = |from: &str, name: &str, to: &str| {
            let at = checkout.join(from).join("node_modules").join(name);
            fs::create_dir_all(at.parent().unwrap()).unwrap();
            std::os::unix::fs::symlink(checkout.join(to), at).unwrap();
        };
        link("apps/cli", "@erden/project", "packages/project");
        link("packages/project", "@erden/ontology", "packages/ontology");
        link(
            "packages/ontology",
            "@erden/reasoner-distribution",
            "reasoner/distribution",
        );
        link(
            "packages/ontology",
            "@erden/shacl-distribution",
            "shacl/distribution",
        );
        link("reasoner/distribution", REASONER_PACKAGE.name, &reasoner);
        link("shacl/distribution", SHACL_PACKAGE.name, &shacl);
        fs::create_dir_all(checkout.join("apps/cli/dist")).unwrap();
        let checkout = fs::canonicalize(&checkout).unwrap();
        let expected = Resolved {
            reasoner_distribution: checkout.join("reasoner/distribution"),
            shacl_distribution: checkout.join("shacl/distribution"),
            reasoner_package: checkout.join(&reasoner),
            shacl_package: checkout.join(&shacl),
        };
        assert_eq!(
            resolved_from_script(&checkout.join("apps/cli/dist/bin.js")),
            Some(expected)
        );
        assert_eq!(
            resolved_from_script(&checkout.join("apps/cli/dist/main.js")),
            None
        );

        let root = base.join("release");
        let modules = root.join("lib/node_modules/@erden");
        let unscoped = |name: &'static str| name.strip_prefix("@erden/").unwrap();
        let (reasoner, shacl) = (
            unscoped(REASONER_PACKAGE.name),
            unscoped(SHACL_PACKAGE.name),
        );
        for name in [
            "reasoner-distribution",
            "shacl-distribution",
            reasoner,
            shacl,
        ] {
            package(&modules.join(name));
        }
        let modules = fs::canonicalize(&modules).unwrap();
        assert_eq!(
            resolved_from_release(&root),
            Some(Resolved {
                reasoner_distribution: modules.join("reasoner-distribution"),
                shacl_distribution: modules.join("shacl-distribution"),
                reasoner_package: modules.join(reasoner),
                shacl_package: modules.join(shacl),
            })
        );
        fs::remove_dir_all(&base).unwrap();
    }
}
