//! How this front was installed, as apps/cli/src/installation.ts (`describeInstallation`) decides it for the release
//! single executable, which classifies an install by its own executable, `<root>/bin/erden`. Once the front takes
//! `bin/erden` that path is the front's, so the classification lives here for the commands the front answers.
//!
//! A front counts as a release install only in the release layout it is meant for: `<root>/bin/erden` with the
//! Node.js single executable beside it at `<root>/lib/erden-node` (src/node.rs). Anything else, a source checkout
//! above all, is `source`: no telemetry and no update check, as for the Node.js CLI run from a checkout.

use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Method {
    Script,
    Homebrew,
    Scoop,
    Archive,
    Source,
}

impl Method {
    /// `upgradeHint` of updates.ts.
    pub fn upgrade_hint(self) -> &'static str {
        match self {
            Method::Homebrew => "brew upgrade erden",
            Method::Scoop => "scoop update erden",
            Method::Script => "erden upgrade",
            _ => "see https://github.com/erden-sh/erden/releases",
        }
    }
}

/// What the probe reads: the front's executable, the platform's rules, the environment and the CLI version.
pub struct Probe<'a> {
    pub executable: &'a Path,
    pub windows: bool,
    /// macOS compares paths without letter case, as Windows does.
    pub case_insensitive: bool,
    pub environment: &'a dyn Fn(&str) -> Option<String>,
    pub version: &'a str,
}

fn same(left: &str, right: &str, case_insensitive: bool) -> bool {
    if case_insensitive {
        left.to_lowercase() == right.to_lowercase()
    } else {
        left == right
    }
}

fn text(path: &Path) -> Option<String> {
    path.to_str().map(str::to_owned)
}

/// The release node single executable a front at `<root>/bin/erden` runs, `<root>/lib/erden-node`.
pub fn release_node(root: &Path, windows: bool) -> PathBuf {
    root.join("lib").join(if windows {
        "erden-node.exe"
    } else {
        "erden-node"
    })
}

/// The release root of a front at `<root>/bin/erden` (`erden.exe` on Windows) with the Node.js single executable
/// beside it at `<root>/lib/erden-node`, or None for any other executable (a checkout's build above all).
pub fn release_root(executable: &Path, windows: bool, case_insensitive: bool) -> Option<&Path> {
    let bin = executable.parent()?;
    let root = bin.parent()?;
    let name = executable.file_name()?.to_str()?;
    let bin_name = bin.file_name()?.to_str()?;
    let expected = if windows { "erden.exe" } else { "erden" };
    (same(name, expected, case_insensitive)
        && same(bin_name, "bin", case_insensitive)
        && release_node(root, windows).is_file())
    .then_some(root)
}

pub fn describe(probe: &Probe) -> (Method, Option<PathBuf>) {
    let Some(root) = release_root(probe.executable, probe.windows, probe.case_insensitive) else {
        return (Method::Source, None);
    };
    let Some(root_text) = text(root) else {
        return (Method::Source, None);
    };
    let parts: Vec<String> = root_text
        .split(['/', '\\'])
        .filter(|segment| !segment.is_empty())
        .map(str::to_lowercase)
        .collect();
    if parts
        .iter()
        .any(|part| part == "cellar" || part == "homebrew" || part == ".linuxbrew")
    {
        return (Method::Homebrew, Some(root.to_path_buf()));
    }
    if probe.windows {
        let joined = format!("/{}", parts.join("/"));
        let scoop = (probe.environment)("SCOOP")
            .filter(|scoop| Path::new(scoop).is_absolute())
            .is_some_and(|scoop| {
                root_text.to_lowercase().starts_with(&format!(
                    "{}\\",
                    scoop.trim_end_matches('\\').to_lowercase()
                ))
            });
        if joined.contains("/scoop/apps/") || scoop {
            return (Method::Scoop, Some(root.to_path_buf()));
        }
    }
    let home = (probe.environment)(if probe.windows {
        "LOCALAPPDATA"
    } else {
        "HOME"
    });
    if let Some(home) = home.filter(|home| Path::new(home).is_absolute()) {
        let root_name = root
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("");
        if same(root_name, probe.version, probe.case_insensitive) {
            let parent = if probe.windows {
                Path::new(&home).join("Programs").join("Erden")
            } else {
                Path::new(&home).join(".local").join("share").join("erden")
            };
            let root_parent = root.parent().and_then(text).unwrap_or_default();
            if same(
                &root_parent,
                &text(&parent).unwrap_or_default(),
                probe.case_insensitive,
            ) {
                return (Method::Script, Some(root.to_path_buf()));
            }
        }
    }
    (Method::Archive, Some(root.to_path_buf()))
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;

    use super::{Method, Probe, describe};

    fn tree(root: &Path) -> std::path::PathBuf {
        fs::create_dir_all(root.join("bin")).unwrap();
        fs::create_dir_all(root.join("lib")).unwrap();
        fs::write(root.join("lib/erden-node"), b"").unwrap();
        root.join("bin/erden")
    }

    #[test]
    fn classifies_like_installation_ts() {
        let base = std::env::temp_dir().join(format!("erden-front-install-{}", std::process::id()));
        let home = base.join("home");
        let script = tree(&home.join(".local/share/erden/0.3.0"));
        let archive = tree(&base.join("somewhere/erden-0.3.0"));
        let brew = tree(&base.join("Cellar/erden/0.3.0"));
        let environment = |name: &str| (name == "HOME").then(|| home.to_str().unwrap().to_owned());
        let probe = |executable: &Path| {
            describe(&Probe {
                executable,
                windows: false,
                case_insensitive: false,
                environment: &environment,
                version: "0.3.0",
            })
            .0
        };
        assert_eq!(probe(&script), Method::Script);
        assert_eq!(probe(&archive), Method::Archive);
        assert_eq!(probe(&brew), Method::Homebrew);
        assert_eq!(
            probe(&base.join("checkout/native-cli/target/release/erden")),
            Method::Source
        );
        fs::remove_file(base.join("somewhere/erden-0.3.0/lib/erden-node")).unwrap();
        assert_eq!(probe(&archive), Method::Source);
        fs::remove_dir_all(base).unwrap();
    }
}
