//! `erden doctor`: `doctorCommand` in apps/cli/src/main.ts. Its usage errors are answered on every platform. The report
//! is answered only where it is the healthy one, on linux-x64-gnu with a checkout's Node.js CLI (`node <bin.js>`,
//! src/node.rs), when:
//!
//! - the `node` a hand-off would run is Node.js `REQUIRED_NODE_VERSION` (`node --version`), an x86-64 executable whose
//!   ELF interpreter is glibc's, so that its runtime is `linux/x64/glibc`;
//! - the engine resolvers and packages that bin.js would load are the ones the front verifies to their pins, both
//!   verified, and both known-answer tests pass (src/engines/known_answer.rs).
//!
//! The report is then `HEALTHY_TEXT` or `HEALTHY_JSON` (src/generated/doctor.rs, from the CLI's own renderers).
//! Anything else (another Node.js, a release's single executable, whose Node.js the front cannot ask, a missing or
//! altered engine, a failed known answer) goes to the Node.js CLI, which reports it.

use super::{Invocation, Outcome};
use crate::contracts::recovery::usage_failure;

pub const NAMES: &[&str] = &["doctor"];

pub fn run(invocation: &Invocation) -> Outcome {
    let mut json = false;
    for argument in invocation.rest {
        let message = if argument == "--json" {
            if !json {
                json = true;
                continue;
            }
            "--json may be specified only once".to_owned()
        } else if argument.starts_with('-') {
            format!("unknown doctor flag: {argument}")
        } else {
            "doctor does not accept positional arguments".to_owned()
        };
        // `runCli` reads `--json` from every argument.
        let json = invocation.rest.iter().any(|argument| argument == "--json");
        return match usage_failure("doctor", &message, json) {
            Some(answer) => Outcome::Answered(answer),
            None => Outcome::HandOff,
        };
    }
    report(json)
}

#[cfg(not(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu")))]
fn report(_json: bool) -> Outcome {
    Outcome::HandOff
}

#[cfg(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu"))]
fn report(json: bool) -> Outcome {
    use crate::generated::doctor::{HEALTHY_JSON, HEALTHY_TEXT};
    match healthy::healthy() {
        Some(()) => Outcome::Answered(super::Answer::stdout(if json {
            HEALTHY_JSON
        } else {
            HEALTHY_TEXT
        })),
        None => Outcome::HandOff,
    }
}

#[cfg(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu"))]
mod healthy {
    use std::fs;
    use std::io::Read;
    use std::os::unix::fs::PermissionsExt;
    use std::path::PathBuf;
    use std::process::Command;
    use std::time::Duration;

    use crate::engines::known_answer::{self, Resolved};
    use crate::generated::doctor::REQUIRED_NODE_VERSION;
    use crate::generated::engines::{REASONER_PACKAGE, SHACL_PACKAGE};
    use crate::generated::known_answers::{REASONER_KNOWN_ANSWER, SHACL_KNOWN_ANSWER};
    use crate::node::Located;

    /// The doctor report would be the healthy one; None when anything is not as it says.
    pub fn healthy() -> Option<()> {
        // A release's single executable has its own Node.js, which the front cannot ask without running it.
        let Located::Script(_) = crate::node::located()? else {
            return None;
        };
        let Resolved {
            reasoner_distribution,
            shacl_distribution,
            reasoner_package,
            shacl_package,
        } = known_answer::resolved()?;
        known_answer::fixture(&reasoner_distribution, &REASONER_KNOWN_ANSWER)?;
        known_answer::fixture(&shacl_distribution, &SHACL_KNOWN_ANSWER)?;
        let records = std::thread::scope(|scope| {
            let node = scope.spawn(node_is_required);
            let engines = crate::engines::verified().and_then(|records| {
                let reasoner = scope.spawn(|| {
                    known_answer::passes(
                        &reasoner_package,
                        REASONER_PACKAGE.binary,
                        &REASONER_KNOWN_ANSWER,
                    )
                });
                let shacl =
                    known_answer::passes(&shacl_package, SHACL_PACKAGE.binary, &SHACL_KNOWN_ANSWER);
                reasoner.join().ok().flatten().and(shacl).map(|()| records)
            });
            node.join().ok().flatten().and(engines)
        })?;
        // Every check passed: the front answers, so the verification records may be written.
        crate::commands::install::common::commit(Some(records));
        Some(())
    }

    /// The `node` a hand-off would run (`Command::new("node")`, an `execvp` over `PATH`); None when `PATH` is unset or
    /// has an empty entry (the working directory), which the front does not reason about.
    fn node_on_path() -> Option<PathBuf> {
        let path = std::env::var_os("PATH")?;
        let directories: Vec<PathBuf> = std::env::split_paths(&path).collect();
        if directories
            .iter()
            .any(|directory| directory.as_os_str().is_empty())
        {
            return None;
        }
        directories
            .into_iter()
            .map(|directory| directory.join("node"))
            .find(|candidate| {
                fs::metadata(candidate)
                    .is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
            })
    }

    /// That `node` is `REQUIRED_NODE_VERSION`, for glibc on x86-64, so that the report's `node.runtimeVersion` and
    /// `runtime` are the healthy report's.
    fn node_is_required() -> Option<()> {
        let node = node_on_path()?;
        let mut header = Vec::new();
        fs::File::open(&node)
            .ok()?
            .take(1 << 16)
            .read_to_end(&mut header)
            .ok()?;
        if !glibc_x86_64(&header)? {
            return None;
        }
        let mut command = Command::new(&node);
        command.arg("--version");
        // Bounded like the known answers: a node that does not answer promptly is the CLI's to report.
        let output = known_answer::run_bounded(command, b"", Duration::from_secs(5))?;
        (output.status.success()
            && output.stdout == format!("v{REQUIRED_NODE_VERSION}\n").as_bytes())
        .then_some(())
    }

    fn field<const N: usize>(bytes: &[u8], at: usize) -> Option<[u8; N]> {
        bytes.get(at..at.checked_add(N)?)?.try_into().ok()
    }

    fn offset(bytes: &[u8], at: usize) -> Option<usize> {
        usize::try_from(u64::from_le_bytes(field(bytes, at)?)).ok()
    }

    /// Whether `header` (the start of a file) is a 64-bit little-endian x86-64 ELF file whose program interpreter is
    /// glibc's x86-64 loader. None when its program headers are not within `header`.
    pub fn glibc_x86_64(header: &[u8]) -> Option<bool> {
        const PT_INTERP: u32 = 3;
        const EM_X86_64: u16 = 62;
        if !header.starts_with(b"\x7fELF\x02\x01") {
            return Some(false);
        }
        if u16::from_le_bytes(field(header, 18)?) != EM_X86_64 {
            return Some(false);
        }
        let table = offset(header, 32)?;
        let entry = usize::from(u16::from_le_bytes(field(header, 54)?));
        let count = usize::from(u16::from_le_bytes(field(header, 56)?));
        for index in 0..count {
            let at = table.checked_add(index.checked_mul(entry)?)?;
            if u32::from_le_bytes(field(header, at)?) != PT_INTERP {
                continue;
            }
            let start = offset(header, at.checked_add(8)?)?;
            let size = offset(header, at.checked_add(32)?)?;
            let interpreter = header.get(start..start.checked_add(size)?)?;
            let name = interpreter.strip_suffix(b"\0").unwrap_or(interpreter);
            return Some(name.ends_with(b"/ld-linux-x86-64.so.2"));
        }
        Some(false)
    }

    #[cfg(test)]
    mod tests {
        use super::glibc_x86_64;

        #[test]
        fn reads_the_elf_interpreter() {
            let own = std::fs::read("/proc/self/exe").unwrap();
            assert_eq!(glibc_x86_64(&own[..own.len().min(1 << 16)]), Some(true));
            assert_eq!(glibc_x86_64(b"#!/bin/sh\n"), Some(false));
            assert_eq!(glibc_x86_64(b"\x7fELF\x02\x01"), None);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Invocation, Outcome, run};

    #[test]
    fn usage_errors_are_answered() {
        for (rest, message, json) in [
            (&["--json", "--json"][..], "--json may be specified only once", true),
            (&["--verbose"][..], "unknown doctor flag: --verbose", false),
            (&["now"][..], "doctor does not accept positional arguments", false),
            (&["x", "--json"][..], "doctor does not accept positional arguments", true),
        ] {
            let rest: Vec<String> = rest.iter().map(|value| (*value).to_owned()).collect();
            let Outcome::Answered(answer) = run(&Invocation {
                name: "doctor",
                rest: &rest,
            }) else {
                panic!("handed off {rest:?}");
            };
            assert!(answer.stdout.is_empty());
            assert_eq!(answer.code, crate::contracts::exit::USAGE);
            let stderr = String::from_utf8(answer.stderr).unwrap();
            let expected = if json {
                crate::output::json_string(message)
            } else {
                message.to_owned()
            };
            assert!(stderr.contains(&expected), "{rest:?}: {stderr}");
            assert_eq!(stderr.starts_with('{'), json, "{rest:?}");
        }
    }
}
