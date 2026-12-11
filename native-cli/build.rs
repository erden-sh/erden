//! `erden --version` prints the Erden CLI's version: the version of apps/cli/package.json, read when the front is
//! built (the native gate reads the same file). It has no copy here.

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
}
