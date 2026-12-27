//! `erden --version` prints the Erden CLI's version: the version of apps/cli/package.json, read when the front is
//! built (the native gate reads the same file). It has no copy here.
//!
//! It also sets `native_check` on the targets whose front runs the native check
//! (scripts/lib/native-check-targets.mjs), and `ERDEN_ENGINE_DIRECTORY` to the engine package directory reasoner/ and
//! shacl/ commit for the target (linux-x64-gnu, ...).

use std::path::Path;

fn main() {
    let manifest = Path::new(&std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"))
        .join("../apps/cli/package.json");
    println!("cargo:rerun-if-changed={}", manifest.display());
    let text = std::fs::read_to_string(&manifest)
        .unwrap_or_else(|error| panic!("{} could not be read: {error}", manifest.display()));
    // The first "version" member of the package manifest, without a JSON dependency on targets that have none.
    let version = text
        .split_once("\"version\"")
        .and_then(|(_, rest)| rest.trim_start().strip_prefix(':'))
        .and_then(|rest| rest.trim_start().strip_prefix('"'))
        .and_then(|rest| rest.split_once('"'))
        .map(|(version, _)| version)
        .unwrap_or_else(|| panic!("{} has no version", manifest.display()));
    assert!(
        !version.is_empty()
            && version
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b".+-".contains(&byte)),
        "{} has a version that is not a plain semantic version: {version}",
        manifest.display()
    );
    println!("cargo:rustc-env=ERDEN_CLI_VERSION={version}");
    println!("cargo::rustc-check-cfg=cfg(native_check)");
    if let Some(directory) = engine_directory() {
        println!("cargo:rustc-cfg=native_check");
        println!("cargo:rustc-env=ERDEN_ENGINE_DIRECTORY={directory}");
    }
}

/// The engine package directory of the target being built, when its front runs the native check.
fn engine_directory() -> Option<&'static str> {
    let variable = |name: &str| std::env::var(name).unwrap_or_default();
    let (os, arch, env) = (
        variable("CARGO_CFG_TARGET_OS"),
        variable("CARGO_CFG_TARGET_ARCH"),
        variable("CARGO_CFG_TARGET_ENV"),
    );
    match (os.as_str(), arch.as_str(), env.as_str()) {
        ("linux", "x86_64", "gnu") => Some("linux-x64-gnu"),
        ("linux", "aarch64", "gnu") => Some("linux-arm64-gnu"),
        ("linux", "x86_64", "musl") => Some("linux-x64-musl"),
        ("linux", "aarch64", "musl") => Some("linux-arm64-musl"),
        ("macos", "aarch64", _) => Some("darwin-arm64"),
        _ => None,
    }
}
