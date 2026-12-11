//! The qualified engines a check must find before it runs, as the CLI's engine resolvers find and verify them
//! (`inspectAvailable` in reasoner/distribution/src/index.js and shacl/distribution/src/index.js): the platform
//! package of each engine, its package.json and metadata.json, and its binary, a regular file inside the package,
//! executable, of the pinned size and SHA-256.
//!
//! The gate links both engines and never executes these binaries; checking them keeps the front's answer the CLI's:
//! where the CLI would refuse for a missing or altered engine, the front hands the command to it. The two manifests
//! are held to their committed bytes (src/generated.rs), which implies every field the resolvers check. The binaries
//! are read and hashed once per run, with no cache.
//!
//! The reasoner resolver also runs a known-answer self-test (a spawn of the reasoner) when the CLI inspects the
//! toolchain for the lock. For a pinned binary that answer is itself pinned byte for byte, so once size and digest
//! match it cannot fail except where the binary cannot run at all (a noexec mount, a missing loader). The front does
//! not spawn it.

use std::fs;
use std::io::Read;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

use crate::generated::{EnginePackage, REASONER_PACKAGE, SHACL_PACKAGE};
use crate::hex;

/// Where the engine packages are for this front: a source checkout's `reasoner/linux-x64-gnu` and
/// `shacl/linux-x64-gnu` (the workspace packages the CLI's resolvers find through node_modules), found by walking up
/// from the front's own executable.
///
/// Release seam: a release archive keeps them under `lib/node_modules/@erden/<package>` beside `bin/`
/// (release/lib/bundle.mjs). The front does not ship in an archive yet; when it does, `release_packages` is where it
/// looks.
fn engine_packages() -> Option<[PathBuf; 2]> {
    let executable = fs::canonicalize(std::env::current_exe().ok()?).ok()?;
    let mut directory = executable.parent();
    while let Some(current) = directory {
        let reasoner = current.join("reasoner/linux-x64-gnu");
        let shacl = current.join("shacl/linux-x64-gnu");
        if reasoner.join("package.json").is_file() && shacl.join("package.json").is_file() {
            return Some([reasoner, shacl]);
        }
        directory = current.parent();
    }
    release_packages(&executable)
}

/// `<root>/lib/node_modules/@erden/<package>` of an archive whose front is `<root>/bin/erden`.
fn release_packages(executable: &Path) -> Option<[PathBuf; 2]> {
    let root = executable.parent()?.parent()?;
    let modules = root.join("lib/node_modules");
    let reasoner = modules.join(REASONER_PACKAGE.name);
    let shacl = modules.join(SHACL_PACKAGE.name);
    (reasoner.join("package.json").is_file() && shacl.join("package.json").is_file())
        .then_some([reasoner, shacl])
}

/// A regular file that is not a symbolic link (`assertPlainFile`), read whole.
fn plain_file(path: &Path) -> Option<Vec<u8>> {
    let meta = fs::symlink_metadata(path).ok()?;
    if !meta.file_type().is_file() {
        return None;
    }
    fs::read(path).ok()
}

fn verify_package(directory: &Path, package: &EnginePackage) -> Option<()> {
    let root = fs::canonicalize(directory).ok()?;
    if hex(&Sha256::digest(plain_file(&root.join("package.json"))?)) != package.package_json_sha256
        || hex(&Sha256::digest(plain_file(&root.join("metadata.json"))?))
            != package.metadata_json_sha256
    {
        return None;
    }
    let declared = root.join(package.binary);
    let meta = fs::symlink_metadata(&declared).ok()?;
    if !meta.file_type().is_file()
        || meta.permissions().mode() & 0o111 == 0
        || meta.len() != package.bytes
    {
        return None;
    }
    let binary = fs::canonicalize(&declared).ok()?;
    if !binary.starts_with(&root) {
        return None;
    }
    let mut file = fs::File::open(&binary).ok()?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; 1 << 20];
    let mut total = 0u64;
    loop {
        let read = file.read(&mut buffer).ok()?;
        if read == 0 {
            break;
        }
        total += read as u64;
        hasher.update(&buffer[..read]);
    }
    (total == package.bytes && format!("sha256:{}", hex(&hasher.finalize())) == package.sha256)
        .then_some(())
}

/// Both engines are where the CLI would find them and are the pinned binaries; None when either is not.
pub fn verified() -> Option<()> {
    let [reasoner, shacl] = engine_packages()?;
    // One thread per engine: a digest is one sequential stream, so the two binaries are what can run at once.
    std::thread::scope(|scope| {
        let reasoner = scope.spawn(|| verify_package(&reasoner, &REASONER_PACKAGE));
        let shacl = verify_package(&shacl, &SHACL_PACKAGE);
        reasoner.join().ok().flatten().and(shacl)
    })
}

#[cfg(test)]
mod tests {
    use crate::generated::{REASONER_PACKAGE, SHACL_PACKAGE};

    /// The pins the front checks are the ones the gate's state is keyed by and its report names.
    #[test]
    fn generated_pins_are_the_gate_pins() {
        assert_eq!(REASONER_PACKAGE.sha256, erden_gate::gate::REASONER_PIN);
        assert_eq!(SHACL_PACKAGE.sha256, erden_gate::gate::SHACL_PIN);
        assert_eq!(REASONER_PACKAGE.bytes, erden_gate::gate::REASONER_BYTES);
        assert_eq!(SHACL_PACKAGE.bytes, erden_gate::gate::SHACL_BYTES);
    }
}
