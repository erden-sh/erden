//! The qualified engines a check must find before it runs, as the CLI's engine resolvers find and verify them
//! (`inspectAvailable` in reasoner/distribution/src/index.js and shacl/distribution/src/index.js): the platform
//! package of each engine, its package.json and metadata.json, and its binary, a regular file inside the package,
//! executable, of the pinned size and SHA-256.
//!
//! The gate links both engines and never executes these binaries; checking them keeps the front's answer the CLI's:
//! where the CLI would refuse for a missing or altered engine, the front hands the command to it. The two manifests
//! are held to their committed bytes (src/generated/engines.rs), which implies every field the resolvers check, on every run.
//!
//! A binary's digest is reused while its file is unchanged. After hashing a binary to its pin, the front records the
//! file's identity (device, inode, size, mode, mtime and ctime to the nanosecond, its canonical path) and the pin it
//! matched, in `<state>/engines/` of the CLI's state directory (src/dirs.rs `state_directory`), written to a
//! temporary file and renamed. A later run that finds the same identity and the same pin skips the hash. Any
//! difference, a missing or unreadable record, or one naming another pin, means a hash and a new record. Without a
//! state directory every run hashes. Rewriting a file's bytes changes its ctime, which no user can set back. ctime
//! comes from a clock that ticks every few milliseconds, so a write within the tick of the verification could keep
//! every field; a record is written only when the binary's ctime is earlier than a stamp the same clock (the coarse
//! real-time clock) gives before the hash starts. Records are written only once the command decides to answer
//! (`Records::keep`), never before a hand-off. The erden-gate executable's pin cache (`pins/`) keys on path, size
//! and mtime only and writes in place, so it is not reused here.
//!
//! Every command that needs the engines asks [`toolchain`], the one verification the front has: the CLI's
//! `CurrentToolchain.inspect` (packages/contracts/src/lock/toolchain.ts), which also reads the reasoner resolver's
//! known-answer fixture and runs its self-test (a spawn of the reasoner, src/engines/known_answer.rs). A missing or
//! altered fixture, a wrong answer or a run past the deadline fails it, as it fails the CLI's, and the command hands
//! off.

use std::fs::{self, File};
use std::io::{Read, Write};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

use serde_json::json;
use sha2::{Digest, Sha256};

use crate::generated::engines::{EnginePackage, REASONER_PACKAGE, SHACL_PACKAGE};
use crate::hex;
use crate::session;

pub mod known_answer;

/// The reasoner and SHACL engine package directories the front holds to its pins, as [`verified`] finds them.
pub fn packages() -> Option<[PathBuf; 2]> {
    engine_packages()
}

fn engine_packages() -> Option<[PathBuf; 2]> {
    engine_packages_of(&fs::canonicalize(std::env::current_exe().ok()?).ok()?)
}

/// Where the engine packages are for the front at `executable` (its real path).
///
/// A release front, `<root>/bin/erden` with `<root>/lib/erden-node` beside it (installation.rs `release_root`), uses
/// its release's `<root>/lib/node_modules/@erden/<package>` (release/lib/bundle.mjs) and never looks above its root,
/// as src/node.rs does for the Node.js CLI. Any other front is a checkout's build: it uses the checkout's
/// `reasoner/<target>` and `shacl/<target>` for the target it is built for (`ERDEN_ENGINE_DIRECTORY`, build.rs: the
/// workspace packages the CLI's resolvers find through node_modules), found by walking up from the executable.
fn engine_packages_of(executable: &Path) -> Option<[PathBuf; 2]> {
    if let Some(root) = crate::installation::release_root(executable, false, false) {
        return release_packages(root);
    }
    let mut directory = executable.parent();
    while let Some(current) = directory {
        let reasoner = current.join(concat!("reasoner/", env!("ERDEN_ENGINE_DIRECTORY")));
        let shacl = current.join(concat!("shacl/", env!("ERDEN_ENGINE_DIRECTORY")));
        if reasoner.join("package.json").is_file() && shacl.join("package.json").is_file() {
            return Some([reasoner, shacl]);
        }
        directory = current.parent();
    }
    None
}

/// `<root>/lib/node_modules/@erden/<package>` of a release whose front is `<root>/bin/erden`.
fn release_packages(root: &Path) -> Option<[PathBuf; 2]> {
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

/// How a binary was found to be its pin.
#[derive(Debug, PartialEq, Eq)]
pub enum Verification {
    /// Hashed in this run.
    Hashed,
    /// Its identity matched a record of an earlier hash to the same pin.
    Recorded,
}

/// The record of `binary`, opened as `file` and described by `meta` (its fstat), as verified against `pin`. Only the
/// front writes and reads these records (compared as bytes), so serde_json's sorted keys are their format.
fn record_text(binary: &Path, meta: &fs::Metadata, pin: &str) -> Option<String> {
    Some(
        json!({
            "schema": "erden.engine-verification/v1",
            "path": binary.to_str()?,
            "sha256": pin,
            "device": meta.dev(),
            "inode": meta.ino(),
            "bytes": meta.len(),
            "mode": meta.mode(),
            "mtime": [meta.mtime(), meta.mtime_nsec()],
            "ctime": [meta.ctime(), meta.ctime_nsec()],
        })
        .to_string(),
    )
}

/// The record file's bytes, when it is a regular file of this user (not followed through a link).
fn read_record(path: &Path) -> Option<Vec<u8>> {
    let mut file = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)
        .ok()?;
    let meta = file.metadata().ok()?;
    // SAFETY: geteuid has no preconditions.
    if !meta.is_file() || meta.uid() != unsafe { libc::geteuid() } || meta.len() > 4096 {
        return None;
    }
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes).ok()?;
    Some(bytes)
}

fn same_identity(left: &fs::Metadata, right: &fs::Metadata) -> bool {
    (left.dev(), left.ino(), left.len(), left.mode())
        == (right.dev(), right.ino(), right.len(), right.mode())
        && (left.mtime(), left.mtime_nsec()) == (right.mtime(), right.mtime_nsec())
        && (left.ctime(), left.ctime_nsec()) == (right.ctime(), right.ctime_nsec())
}

/// The SHA-256 of the rest of `file`, `sha256:<hex>`, and the number of bytes read.
fn digest(file: &mut File) -> Option<(String, u64)> {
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
    Some((format!("sha256:{}", hex(&hasher.finalize())), total))
}

/// A record of a verification, written only once the command that verified decides to answer (`Records::keep`):
/// until then the front writes nothing, so a later hand-off leaves this user's state as the CLI would.
#[derive(Debug)]
pub struct Pending {
    path: PathBuf,
    text: String,
}

impl Pending {
    fn keep(self) {
        let Some(parent) = self.path.parent() else {
            return;
        };
        if session::create_private_directory(parent).is_none() {
            return;
        }
        let Some(token) = session::random_uuid() else {
            return;
        };
        let stage = PathBuf::from(format!("{}.{token}.tmp", self.path.display()));
        let staged = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&stage);
        let written = staged.is_ok_and(|mut file| file.write_all(self.text.as_bytes()).is_ok())
            && fs::rename(&stage, &self.path).is_ok();
        if !written {
            let _ = fs::remove_file(&stage);
        }
    }
}

/// The verifications both engines passed, with the records still to write.
#[derive(Debug)]
pub struct Records(Vec<Pending>);

impl Records {
    /// Writes the records, which takes the commit token: only once nothing can hand the command off
    /// (`commands::install::common::commit`).
    pub fn keep(self, _committed: &erden_store::commit::Committed) {
        for pending in self.0 {
            pending.keep();
        }
    }
}

/// Now on the clock file timestamps come from (the coarse real-time clock, which a ctime is never earlier than once
/// taken), as (seconds, nanoseconds). macOS has no such clock that its file timestamps are known to follow, so there
/// it is None: every run hashes the binaries and records nothing.
#[cfg(not(target_os = "linux"))]
fn file_clock() -> Option<(i64, i64)> {
    None
}

/// See the other [`file_clock`].
#[cfg(target_os = "linux")]
fn file_clock() -> Option<(i64, i64)> {
    let mut now = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: `now` is a valid timespec for clock_gettime to fill.
    (unsafe { libc::clock_gettime(libc::CLOCK_REALTIME_COARSE, &mut now) } == 0)
        .then_some((now.tv_sec, now.tv_nsec))
}

/// The package is the pinned one; `records` is where verifications are recorded (None: hash, record nothing). The
/// record is written at once: the tests' form of [`inspect_package`].
#[cfg(test)]
fn verify_package(
    directory: &Path,
    package: &EnginePackage,
    records: Option<&Path>,
) -> Option<Verification> {
    let (verification, pending) = inspect_package(directory, package, records)?;
    if let Some(pending) = pending {
        pending.keep();
    }
    Some(verification)
}

/// The package is the pinned one, and the record to write for it, if any; nothing is written here.
fn inspect_package(
    directory: &Path,
    package: &EnginePackage,
    records: Option<&Path>,
) -> Option<(Verification, Option<Pending>)> {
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
    let mut file = File::open(&binary).ok()?;
    // The identity is the open file's, so the bytes hashed below are the bytes it describes.
    let before = file.metadata().ok()?;
    if !before.is_file() || before.mode() & 0o111 == 0 || before.len() != package.bytes {
        return None;
    }
    let text = record_text(&binary, &before, package.sha256);
    let record = records.zip(text.as_ref()).map(|(records, text)| {
        let key = hex(&Sha256::digest(binary.as_os_str().as_encoded_bytes()));
        (records.join(format!("{key}.json")), text)
    });
    if let Some((path, text)) = &record
        && read_record(path).is_some_and(|saved| saved == text.as_bytes())
    {
        return Some((Verification::Recorded, None));
    }
    // The stamp is taken before the hash, from the clock ctime uses, before any byte is read: a write during the
    // hash gives the binary a ctime no earlier than it.
    let created = file_clock();
    let (digest, total) = digest(&mut file)?;
    if total != package.bytes || digest != package.sha256 {
        return None;
    }
    let unchanged = file
        .metadata()
        .is_ok_and(|after| same_identity(&before, &after));
    let earlier = created.is_some_and(|created| (before.ctime(), before.ctime_nsec()) < created);
    let pending = record
        .filter(|_| unchanged && earlier)
        .map(|(path, text)| Pending {
            path,
            text: text.clone(),
        });
    Some((Verification::Hashed, pending))
}

/// Where this user's verifications are recorded: `<state>/engines`, or None without a state directory.
fn records_directory() -> Option<PathBuf> {
    crate::dirs::state_directory().map(|state| state.join("engines"))
}

/// Both engines are where the CLI would find them and are the pinned binaries; None when either is not. Nothing is
/// written: the records to write are returned, for the caller to keep once it answers.
pub fn verified() -> Option<Records> {
    let [reasoner, shacl] = engine_packages()?;
    let records = records_directory();
    let records = records.as_deref();
    // One thread per engine: a digest is one sequential stream, so the two binaries are what can run at once.
    std::thread::scope(|scope| {
        let reasoner = scope.spawn(|| inspect_package(&reasoner, &REASONER_PACKAGE, records));
        let shacl = inspect_package(&shacl, &SHACL_PACKAGE, records);
        let (_, reasoner) = reasoner.join().ok().flatten()?;
        let (_, shacl) = shacl?;
        Some(Records(reasoner.into_iter().chain(shacl).collect()))
    })
}

/// The CLI's toolchain inspection (`inspectNodeCurrentToolchain`, which `erden init` and `erden query` run first): the
/// reasoner it would resolve, its known-answer fixture, both engines verified as [`verified`] does, and the
/// reasoner's known answer. The records to write are returned, for the caller to keep once it answers.
pub fn toolchain() -> Option<Records> {
    use crate::generated::known_answers::REASONER_KNOWN_ANSWER;
    let resolved = known_answer::resolved()?;
    known_answer::fixture(&resolved.reasoner_distribution, &REASONER_KNOWN_ANSWER)?;
    let records = verified()?;
    known_answer::passes(
        &resolved.reasoner_package,
        REASONER_PACKAGE.binary,
        &REASONER_KNOWN_ANSWER,
    )?;
    Some(records)
}

#[cfg(test)]
mod tests {
    use std::fs::{self, File};
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    use std::path::{Path, PathBuf};
    use std::time::Duration;

    use sha2::{Digest, Sha256};

    use super::{Verification, verify_package};
    use crate::generated::engines::{EnginePackage, REASONER_PACKAGE, SHACL_PACKAGE};
    use crate::hex;

    fn leak(text: String) -> &'static str {
        Box::leak(text.into_boxed_str())
    }

    /// A package like reasoner/linux-x64-gnu with a small binary, and the pins it matches.
    fn package(root: &Path, bytes: &[u8]) -> EnginePackage {
        fs::create_dir_all(root.join("bin")).unwrap();
        fs::write(root.join("package.json"), b"{}\n").unwrap();
        fs::write(root.join("metadata.json"), b"[]\n").unwrap();
        let binary = root.join("bin/engine");
        fs::write(&binary, bytes).unwrap();
        fs::set_permissions(&binary, fs::Permissions::from_mode(0o755)).unwrap();
        EnginePackage {
            name: "@erden/test-engine",
            binary: "bin/engine",
            bytes: bytes.len() as u64,
            sha256: leak(format!("sha256:{}", hex(&Sha256::digest(bytes)))),
            package_json_sha256: leak(hex(&Sha256::digest(b"{}\n"))),
            metadata_json_sha256: leak(hex(&Sha256::digest(b"[]\n"))),
        }
    }

    fn scratch(name: &str) -> PathBuf {
        let path =
            std::env::temp_dir().join(format!("erden-front-engines-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        path
    }

    /// Waits until the clock a record's stamp comes from (`file_clock`) is past `path`'s ctime, so a record of `path`
    /// can be written (see `verify_package`). A new file's ctime is not that clock: with multigrain timestamps
    /// (Linux 6.13 and later) a ctime can be finer, and later, than the coarse clock. Off Linux there is no such clock
    /// and nothing to wait for.
    fn past_ctime(path: &Path) {
        let meta = fs::metadata(path).unwrap();
        let target = (meta.ctime(), meta.ctime_nsec());
        for _ in 0..1000 {
            match super::file_clock() {
                None => return,
                Some(now) if now > target => return,
                Some(_) => std::thread::sleep(Duration::from_millis(1)),
            }
        }
        panic!("the file clock did not advance");
    }

    fn record_files(records: &Path) -> Vec<PathBuf> {
        let mut files: Vec<PathBuf> = fs::read_dir(records)
            .map(|entries| entries.map(|entry| entry.unwrap().path()).collect())
            .unwrap_or_default();
        files.sort();
        files
    }

    /// Cold, warm, touched, altered with its mtime set back, and a pin the record does not name. Linux only: elsewhere
    /// nothing is recorded (`file_clock`).
    #[cfg(target_os = "linux")]
    #[test]
    fn a_recorded_verification_holds_while_the_identity_does() {
        let root = scratch("identity");
        let records = root.join("state/engines");
        let engine = package(&root.join("package"), b"engine bytes, version one");
        let binary = root.join("package/bin/engine");
        past_ctime(&binary);

        assert_eq!(
            verify_package(&root.join("package"), &engine, Some(&records)),
            Some(Verification::Hashed)
        );
        let files = record_files(&records);
        assert_eq!(
            files.len(),
            1,
            "one record, no stage left behind: {files:?}"
        );
        assert_eq!(fs::metadata(&files[0]).unwrap().mode() & 0o777, 0o600);
        assert_eq!(fs::metadata(&records).unwrap().mode() & 0o777, 0o700);
        assert_eq!(
            verify_package(&root.join("package"), &engine, Some(&records)),
            Some(Verification::Recorded)
        );
        assert_eq!(
            verify_package(&root.join("package"), &engine, Some(&records)),
            Some(Verification::Recorded)
        );

        // Touched: a new mtime (and ctime) means a hash, and a new record.
        let original = fs::metadata(&binary).unwrap().modified().unwrap();
        File::options()
            .write(true)
            .open(&binary)
            .unwrap()
            .set_modified(original - Duration::from_secs(60))
            .unwrap();
        past_ctime(&binary);
        assert_eq!(
            verify_package(&root.join("package"), &engine, Some(&records)),
            Some(Verification::Hashed)
        );
        assert_eq!(
            verify_package(&root.join("package"), &engine, Some(&records)),
            Some(Verification::Recorded)
        );

        // Altered bytes of the same size, the mtime set back: the ctime still differs, so it is hashed and refused.
        let recorded = fs::read(&record_files(&records)[0]).unwrap();
        let mtime = fs::metadata(&binary).unwrap().modified().unwrap();
        fs::write(&binary, b"engine bytes, version two").unwrap();
        File::options()
            .write(true)
            .open(&binary)
            .unwrap()
            .set_modified(mtime)
            .unwrap();
        assert_eq!(fs::metadata(&binary).unwrap().modified().unwrap(), mtime);
        assert_eq!(
            verify_package(&root.join("package"), &engine, Some(&records)),
            None
        );
        assert_eq!(
            verify_package(&root.join("package"), &engine, Some(&records)),
            None
        );
        assert_eq!(
            record_files(&records).len(),
            1,
            "a refusal stages nothing it keeps"
        );
        assert_eq!(
            fs::read(&record_files(&records)[0]).unwrap(),
            recorded,
            "a refusal writes no record"
        );

        // A record of another pin is not this pin's: an altered binary recorded under its own digest stays refused.
        let altered = package(&root.join("package"), b"engine bytes, version two");
        past_ctime(&binary);
        assert_eq!(
            verify_package(&root.join("package"), &altered, Some(&records)),
            Some(Verification::Hashed)
        );
        assert_eq!(
            verify_package(&root.join("package"), &altered, Some(&records)),
            Some(Verification::Recorded)
        );
        assert_eq!(
            verify_package(&root.join("package"), &engine, Some(&records)),
            None
        );

        fs::remove_dir_all(&root).unwrap();
    }

    /// A corrupt, empty or foreign record means a hash and a rewritten record. Linux only, as records are.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_corrupt_record_is_hashed_again_and_rewritten() {
        let root = scratch("corrupt");
        let records = root.join("state/engines");
        let engine = package(&root.join("package"), b"engine bytes");
        past_ctime(&root.join("package/bin/engine"));
        assert_eq!(
            verify_package(&root.join("package"), &engine, Some(&records)),
            Some(Verification::Hashed)
        );
        let record = record_files(&records).remove(0);
        let good = fs::read(&record).unwrap();
        let text = String::from_utf8(good.clone()).unwrap();
        for corrupt in [
            b"{not json".to_vec(),
            Vec::new(),
            text.replace(engine.sha256, &format!("sha256:{}", "0".repeat(64)))
                .into_bytes(),
            text.replace("\"ctime\":[", "\"ctime\":[1").into_bytes(),
        ] {
            fs::write(&record, &corrupt).unwrap();
            assert_eq!(
                verify_package(&root.join("package"), &engine, Some(&records)),
                Some(Verification::Hashed)
            );
            assert_eq!(fs::read(&record).unwrap(), good, "the record is rewritten");
            assert_eq!(
                verify_package(&root.join("package"), &engine, Some(&records)),
                Some(Verification::Recorded)
            );
        }
        // A link in place of the record is not followed.
        fs::remove_file(&record).unwrap();
        let elsewhere = root.join("elsewhere.json");
        fs::write(&elsewhere, &good).unwrap();
        std::os::unix::fs::symlink(&elsewhere, &record).unwrap();
        assert_eq!(
            verify_package(&root.join("package"), &engine, Some(&records)),
            Some(Verification::Hashed)
        );
        assert_eq!(fs::read(&record).unwrap(), good);
        assert!(
            !fs::symlink_metadata(&record)
                .unwrap()
                .file_type()
                .is_symlink()
        );
        fs::remove_dir_all(&root).unwrap();
    }

    /// Without a state directory, or with one that cannot be written, every run hashes.
    #[test]
    fn without_a_record_store_every_run_hashes() {
        let root = scratch("stateless");
        let engine = package(&root.join("package"), b"engine bytes");
        past_ctime(&root.join("package/bin/engine"));
        for _ in 0..2 {
            assert_eq!(
                verify_package(&root.join("package"), &engine, None),
                Some(Verification::Hashed)
            );
        }
        // A state path below a regular file cannot be created.
        fs::write(root.join("file"), b"").unwrap();
        let records = root.join("file/engines");
        for _ in 0..2 {
            assert_eq!(
                verify_package(&root.join("package"), &engine, Some(&records)),
                Some(Verification::Hashed)
            );
        }
        fs::remove_dir_all(&root).unwrap();
    }

    /// Off Linux there is no file clock to trust a record by: every run hashes, and no record is written.
    #[cfg(not(target_os = "linux"))]
    #[test]
    fn off_linux_every_run_hashes_and_nothing_is_recorded() {
        let root = scratch("unrecorded");
        let records = root.join("state/engines");
        let engine = package(&root.join("package"), b"engine bytes");
        for _ in 0..3 {
            assert_eq!(
                verify_package(&root.join("package"), &engine, Some(&records)),
                Some(Verification::Hashed)
            );
        }
        assert!(record_files(&records).is_empty());
        fs::remove_dir_all(&root).unwrap();
    }

    /// The pins the front checks are the ones the gate's state is keyed by and its report names.
    #[test]
    fn generated_pins_are_the_gate_pins() {
        assert_eq!(REASONER_PACKAGE.sha256, erden_gate::gate::REASONER_PIN);
        assert_eq!(SHACL_PACKAGE.sha256, erden_gate::gate::SHACL_PIN);
        assert_eq!(REASONER_PACKAGE.bytes, erden_gate::gate::REASONER_BYTES);
        assert_eq!(SHACL_PACKAGE.bytes, erden_gate::gate::SHACL_BYTES);
    }

    /// A release front inside a checkout-like tree uses its release's engine packages and never the checkout's; a front
    /// without the single executable beside it is a checkout's build and uses the checkout's.
    #[test]
    fn a_release_front_uses_its_release_packages() {
        use super::engine_packages_of;

        let base = std::env::temp_dir().join(format!("erden-front-engines-{}", std::process::id()));
        let checkout = base.join("project");
        let (reasoner, shacl) = (
            format!("reasoner/{}", env!("ERDEN_ENGINE_DIRECTORY")),
            format!("shacl/{}", env!("ERDEN_ENGINE_DIRECTORY")),
        );
        for package in [&reasoner, &shacl] {
            fs::create_dir_all(checkout.join(package)).unwrap();
            fs::write(checkout.join(package).join("package.json"), b"{}\n").unwrap();
        }
        let root = checkout.join("node_modules/@erden-sh/cli-platform");
        let modules = root.join("lib/node_modules");
        for name in [REASONER_PACKAGE.name, SHACL_PACKAGE.name] {
            fs::create_dir_all(modules.join(name)).unwrap();
            fs::write(modules.join(name).join("package.json"), b"{}\n").unwrap();
        }
        fs::create_dir_all(root.join("bin")).unwrap();
        fs::write(root.join("bin/erden"), b"").unwrap();
        fs::write(root.join("lib/erden-node"), b"").unwrap();
        let front = root.join("bin/erden");
        assert_eq!(
            engine_packages_of(&front),
            Some([
                modules.join(REASONER_PACKAGE.name),
                modules.join(SHACL_PACKAGE.name)
            ])
        );
        // A release without its packages has none: it does not fall back to the checkout's.
        fs::remove_dir_all(modules.join(SHACL_PACKAGE.name)).unwrap();
        assert_eq!(engine_packages_of(&front), None);
        // Without the single executable beside it, the same front is a checkout's build.
        fs::remove_file(root.join("lib/erden-node")).unwrap();
        assert_eq!(
            engine_packages_of(&front),
            Some([checkout.join(&reasoner), checkout.join(&shacl)])
        );
        fs::remove_dir_all(&base).unwrap();
    }
}
