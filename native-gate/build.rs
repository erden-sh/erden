//! The CLI version the gate prints (`--version`, `cliVersion` in `erden.error/v1`) is the Erden CLI's own: the version
//! of apps/cli/package.json, read when the gate is built. It has no copy here.

use std::path::Path;

fn main() {
    let manifest = Path::new(&std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"))
        .join("../apps/cli/package.json");
    println!("cargo:rerun-if-changed={}", manifest.display());
    let text = std::fs::read_to_string(&manifest)
        .unwrap_or_else(|error| panic!("{} could not be read: {error}", manifest.display()));
    let value: serde_json::Value = serde_json::from_str(&text)
        .unwrap_or_else(|error| panic!("{} is not JSON: {error}", manifest.display()));
    let version = value["version"]
        .as_str()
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
}
