//! The transactional half of packages/project/src/project-dependency-state: `write` replaces the manifest and
//! `erden.lock` together under an active transaction marker, and `recover` finishes or rolls back a transaction a
//! crash left behind.

use crate::commit::Committed;
use crate::store::error::Descriptor;
use sha2::{Digest, Sha256};

use super::*;
use crate::contracts::lock::{LockfileV1, decode_lockfile_value};
use crate::contracts::manifest::serialize_manifest_v1;
use crate::jsonv::{JsonValue, number, object, string};

const MARKER_SCHEMA: &str = "erden.project-dependency-transaction/v1";
const MAX_MARKER_BYTES: u64 = 64 * 1024;

fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn rollback_unsafe(message: &str) -> StateFail {
    fail(StateErrorCode::RollbackUnsafe, message)
}

/// `Binding`: a file's identity as decimal strings, its size and digest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Binding {
    pub dev: String,
    pub ino: String,
    pub mode: String,
    pub size: u64,
    pub mtime_ns: String,
    pub sha256: String,
}

/// `bindingFor`.
fn binding_for(file: &StateFile) -> Binding {
    Binding {
        dev: file.identity.dev.to_string(),
        ino: file.identity.ino.to_string(),
        mode: file.identity.mode.to_string(),
        size: file.bytes.len() as u64,
        mtime_ns: file.identity.mtime_ns.to_string(),
        sha256: sha256_hex(&file.bytes),
    }
}

/// `matchesBinding`.
fn matches_binding(file: &StateFile, binding: &Binding) -> bool {
    file.identity.dev.to_string() == binding.dev
        && file.identity.ino.to_string() == binding.ino
        && file.identity.mode.to_string() == binding.mode
        && file.identity.mtime_ns.to_string() == binding.mtime_ns
        && file.bytes.len() as u64 == binding.size
        && sha256_hex(&file.bytes) == binding.sha256
}

/// `TransactionMarker`.
#[derive(Debug, Clone, PartialEq, Eq)]
struct TransactionMarker {
    token: String,
    manifest_name: String,
    manifest_format: ManifestSerializationFormat,
    old_manifest: Binding,
    old_lock: Option<Binding>,
    stage_manifest: Binding,
    stage_lock: Binding,
    next_manifest: Binding,
    next_lock: Binding,
    next_manifest_dependency_sha256: String,
    next_toolchain: LockToolchain,
}

fn format_name(format: ManifestSerializationFormat) -> &'static str {
    match format {
        ManifestSerializationFormat::Json => "json",
        ManifestSerializationFormat::Jsonc => "jsonc",
        ManifestSerializationFormat::Yml => "yml",
        ManifestSerializationFormat::Yaml => "yaml",
        ManifestSerializationFormat::Toml => "toml",
    }
}

fn binding_json(binding: &Binding) -> JsonValue {
    object(vec![
        ("dev", string(binding.dev.as_str())),
        ("ino", string(binding.ino.as_str())),
        ("mode", string(binding.mode.as_str())),
        ("size", number(binding.size as f64)),
        ("mtimeNs", string(binding.mtime_ns.as_str())),
        ("sha256", string(binding.sha256.as_str())),
    ])
}

fn toolchain_json(toolchain: &LockToolchain) -> JsonValue {
    let tool = |version: &str, sha256: &str| {
        object(vec![
            ("version", string(version)),
            ("sha256", string(sha256)),
        ])
    };
    object(vec![
        (
            "validator",
            tool(&toolchain.validator.version, &toolchain.validator.sha256),
        ),
        (
            "reasoner",
            tool(&toolchain.reasoner.version, &toolchain.reasoner.sha256),
        ),
    ])
}

/// `encodeMarker`.
fn encode_marker(marker: &TransactionMarker) -> StateOutcome<Vec<u8>> {
    let value = object(vec![
        ("schema", string(MARKER_SCHEMA)),
        ("token", string(marker.token.as_str())),
        ("manifestName", string(marker.manifest_name.as_str())),
        (
            "manifestFormat",
            string(format_name(marker.manifest_format)),
        ),
        (
            "old",
            object(vec![
                ("manifest", binding_json(&marker.old_manifest)),
                (
                    "lock",
                    marker
                        .old_lock
                        .as_ref()
                        .map_or(JsonValue::Null, binding_json),
                ),
            ]),
        ),
        (
            "stages",
            object(vec![
                ("manifest", binding_json(&marker.stage_manifest)),
                ("lock", binding_json(&marker.stage_lock)),
            ]),
        ),
        (
            "next",
            object(vec![
                ("manifest", binding_json(&marker.next_manifest)),
                ("lock", binding_json(&marker.next_lock)),
                (
                    "manifestDependencySha256",
                    string(marker.next_manifest_dependency_sha256.as_str()),
                ),
                ("toolchain", toolchain_json(&marker.next_toolchain)),
            ]),
        ),
    ]);
    let bytes = format!("{}\n", value.stringify()).into_bytes();
    if bytes.len() as u64 > MAX_MARKER_BYTES {
        return Err(fail(
            StateErrorCode::InvalidInput,
            "The dependency transaction marker exceeds its closed byte bound",
        ));
    }
    Ok(bytes)
}

fn is_decimal(value: &str) -> bool {
    value == "0"
        || (!value.is_empty()
            && !value.starts_with('0')
            && value.bytes().all(|b| b.is_ascii_digit()))
}

fn is_digest(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn decode_binding(value: &JsonValue) -> Option<Binding> {
    if !value.has_exact_keys(&["dev", "ino", "mode", "size", "mtimeNs", "sha256"]) {
        return None;
    }
    let text = |key: &str| value.get(key).and_then(JsonValue::as_str);
    let (dev, ino, mode, mtime_ns, sha256) = (
        text("dev")?,
        text("ino")?,
        text("mode")?,
        text("mtimeNs")?,
        text("sha256")?,
    );
    let size = value.get("size").and_then(JsonValue::as_f64)?;
    if ![&dev, &ino, &mode, &mtime_ns].iter().all(|v| is_decimal(v))
        || !is_digest(&sha256)
        || size.fract() != 0.0
        || !(0.0..=9_007_199_254_740_991.0).contains(&size)
        || (size == 0.0 && size.is_sign_negative())
    {
        return None;
    }
    Some(Binding {
        dev,
        ino,
        mode,
        size: size as u64,
        mtime_ns,
        sha256,
    })
}

/// `decodeMarker`.
fn decode_marker(bytes: &[u8]) -> StateOutcome<TransactionMarker> {
    let invalid = || rollback_unsafe("The dependency transaction marker is invalid");
    let text = std::str::from_utf8(bytes).map_err(|_| invalid())?;
    let value = JsonValue::parse(text).ok_or_else(invalid)?;
    let decoded = (|| -> Option<TransactionMarker> {
        if !value.has_exact_keys(&[
            "schema",
            "token",
            "manifestName",
            "manifestFormat",
            "old",
            "stages",
            "next",
        ]) || value.get("schema")?.as_str()? != MARKER_SCHEMA
        {
            return None;
        }
        let token = value.get("token")?.as_str()?;
        let manifest_name = value.get("manifestName")?.as_str()?;
        if !is_token(&token)
            || manifest_name.is_empty()
            || posix::basename(&manifest_name) != manifest_name
            || manifest_name.contains('\0')
            || manifest_format_for_explicit_filename(&manifest_name).is_none()
        {
            return None;
        }
        let format = serialization_format(&manifest_name).ok()?;
        if value.get("manifestFormat")?.as_str()? != format_name(format) {
            return None;
        }
        let old = value.get("old")?;
        let stages = value.get("stages")?;
        let next = value.get("next")?;
        if !old.has_exact_keys(&["manifest", "lock"])
            || !stages.has_exact_keys(&["manifest", "lock"])
            || !next.has_exact_keys(&["manifest", "lock", "manifestDependencySha256", "toolchain"])
        {
            return None;
        }
        let manifest_dependency_sha256 = next.get("manifestDependencySha256")?.as_str()?;
        if !is_digest(&manifest_dependency_sha256) {
            return None;
        }
        let old_lock = match old.get("lock")? {
            JsonValue::Null => None,
            other => Some(decode_binding(other)?),
        };
        let toolchain_value = next.get("toolchain")?;
        if !toolchain_value.has_exact_keys(&["validator", "reasoner"]) {
            return None;
        }
        let tool = |key: &str| -> Option<crate::contracts::lock::LockToolRequirement> {
            let entry = toolchain_value.get(key)?;
            if !entry.has_exact_keys(&["version", "sha256"]) {
                return None;
            }
            Some(crate::contracts::lock::LockToolRequirement {
                version: entry.get("version")?.as_str()?,
                sha256: entry.get("sha256")?.as_str()?,
            })
        };
        let toolchain = LockToolchain {
            validator: tool("validator")?,
            reasoner: tool("reasoner")?,
        };
        decode_lock_toolchain(&toolchain).ok()?;
        Some(TransactionMarker {
            token,
            manifest_name,
            manifest_format: format,
            old_manifest: decode_binding(old.get("manifest")?)?,
            old_lock,
            stage_manifest: decode_binding(stages.get("manifest")?)?,
            stage_lock: decode_binding(stages.get("lock")?)?,
            next_manifest: decode_binding(next.get("manifest")?)?,
            next_lock: decode_binding(next.get("lock")?)?,
            next_manifest_dependency_sha256: manifest_dependency_sha256,
            next_toolchain: toolchain,
        })
    })()
    .ok_or_else(invalid)?;
    match encode_marker(&decoded) {
        Ok(encoded) if encoded == bytes => Ok(decoded),
        Ok(_) => Err(invalid()),
        Err(error) => Err(error),
    }
}

/// `TransactionNames`.
#[derive(Debug, Clone)]
struct TransactionNames {
    marker_stage: String,
    manifest_stage: String,
    lock_stage: String,
    manifest_backup: String,
    lock_backup: String,
}

/// `namesFor`.
fn names_for(token: &str) -> TransactionNames {
    TransactionNames {
        marker_stage: format!(".erden.dependencies.marker.stage-{token}"),
        manifest_stage: format!(".erden.dependencies.manifest.stage-{token}"),
        lock_stage: format!(".erden.dependencies.lock.stage-{token}"),
        manifest_backup: format!(".erden.dependencies.manifest.backup-{token}"),
        lock_backup: format!(".erden.dependencies.lock.backup-{token}"),
    }
}

fn join(root: &str, name: &str) -> String {
    posix::join(&[root, name])
}

/// `removeOwnedFile`.
fn remove_owned_file(
    committed: &Committed,
    path: &str,
    expected: &StateFile,
    maximum: u64,
    kind: DocumentKind,
) -> bool {
    (|| -> StateOutcome<bool> {
        let captured = read_file(path, maximum, kind)?;
        if !same_owned_snapshot(&expected.identity, &captured.identity)
            || expected.bytes != captured.bytes
        {
            return Ok(false);
        }
        if captured.identity != identity(&lstat(path)?)? {
            return Ok(false);
        }
        committed.remove_file(path)?;
        Ok(true)
    })()
    .unwrap_or(false)
}

/// `proveAbsent`.
fn prove_absent(root: &str, snapshot: &StateRootSnapshot, name: &str) -> bool {
    (|| -> StateOutcome<bool> {
        recheck_root(snapshot)?;
        let absent = !assert_canonical_entry(root, name, false)?;
        recheck_root(snapshot)?;
        Ok(absent)
    })()
    .unwrap_or(false)
}

/// The location of one transaction file.
struct Place<'a> {
    root: &'a str,
    snapshot: &'a StateRootSnapshot,
}

impl Place<'_> {
    /// `removeCreatedPrefix`.
    fn remove_created_prefix(
        &self,
        committed: &Committed,
        name: &str,
        created: &LockIdentity,
        prefix: &[u8],
        maximum: u64,
        kind: DocumentKind,
    ) -> bool {
        let path = join(self.root, name);
        (|| -> StateOutcome<bool> {
            recheck_root(self.snapshot)?;
            assert_canonical_entry(self.root, name, true)?;
            let current = lstat(&path)?;
            if !same_node(created, &current) || current.size() != prefix.len() as u64 {
                return Ok(false);
            }
            let captured = read_file(&path, maximum, kind)?;
            if captured.identity.dev != created.dev
                || captured.identity.ino != created.ino
                || captured.bytes != prefix
            {
                return Ok(false);
            }
            if captured.identity != identity(&lstat(&path)?)? {
                return Ok(false);
            }
            recheck_root(self.snapshot)?;
            committed.remove_file(&path)?;
            recheck_root(self.snapshot)?;
            Ok(!assert_canonical_entry(self.root, name, false)?)
        })()
        .unwrap_or(false)
    }

    /// `writeStage`.
    fn write_stage(
        &self,
        committed: &Committed,
        name: &str,
        bytes: &[u8],
        final_mode: u32,
        maximum: u64,
        kind: DocumentKind,
    ) -> StateOutcome<StateFile> {
        let path = join(self.root, name);
        recheck_root(self.snapshot)?;
        if assert_canonical_entry(self.root, name, false)? {
            return Err(fail(
                StateErrorCode::TransactionPresent,
                "A dependency transaction reservation already exists",
            ));
        }
        let file = match committed.create_new(&path, 0o600) {
            Ok(file) => file,
            Err(error) => {
                let error = StateFail::from(error);
                if !prove_absent(self.root, self.snapshot, name) {
                    return Err(rollback_unsafe(
                        "A dependency transaction stage may have been created without authenticated ownership",
                    )
                    .caused_by(&error));
                }
                return Err(error);
            }
        };
        let mut created: Option<LockIdentity> = None;
        let mut written_bytes = 0usize;
        let result = (|| -> StateOutcome<StateFile> {
            let opened = file.fstat()?;
            if !opened.is_file() {
                return Err(StateFail::Other(None));
            }
            let created_identity = identity(&opened)?;
            created = Some(created_identity);
            let mut offset = 0;
            while offset < bytes.len() {
                let wrote = file.write_some(committed, &bytes[offset..])?;
                if wrote == 0 {
                    return Err(StateFail::Other(None));
                }
                offset += wrote;
                written_bytes = offset;
            }
            file.fsync()?;
            #[cfg(test)]
            tests::after_stage_sync(&path);
            recheck_root(self.snapshot)?;
            // Through the handle: a path-based chmod would follow a symlink swapped in for the stage.
            file.fchmod(committed, final_mode)?;
            recheck_root(self.snapshot)?;
            let written = read_file(&path, maximum, kind)?;
            if written.identity.dev != created_identity.dev
                || written.identity.ino != created_identity.ino
                || written.bytes != bytes
                || written.identity.mode & 0o7777 != final_mode
            {
                return Err(StateFail::Other(None));
            }
            assert_canonical_entry(self.root, name, true)?;
            recheck_root(self.snapshot)?;
            Ok(written)
        })();
        drop(file);
        match result {
            Ok(written) => Ok(written),
            Err(cause) => {
                let cleaned = created.is_some_and(|created| {
                    self.remove_created_prefix(
                        committed,
                        name,
                        &created,
                        &bytes[..written_bytes],
                        maximum,
                        kind,
                    )
                });
                if !cleaned {
                    return Err(rollback_unsafe(
                        "A dependency transaction stage could not be cleaned with authenticated ownership",
                    )
                    .caused_by(&cause));
                }
                Err(cause)
            }
        }
    }

    /// `linkOwned`.
    fn link_owned(
        &self,
        committed: &Committed,
        source_name: &str,
        destination_name: &str,
        expected: &StateFile,
        maximum: u64,
        kind: DocumentKind,
    ) -> StateOutcome<StateFile> {
        let source = join(self.root, source_name);
        let destination = join(self.root, destination_name);
        recheck_root(self.snapshot)?;
        assert_canonical_entry(self.root, source_name, true)?;
        if assert_canonical_entry(self.root, destination_name, false)? {
            return Err(rollback_unsafe(
                "A dependency transaction destination appeared before exclusive publication",
            ));
        }
        if !matches_owned_file(&source, expected, maximum, kind) {
            return Err(rollback_unsafe(
                "A dependency transaction source changed before publication",
            ));
        }
        if let Err(error) = committed.hard_link(&source, &destination)
            && !matches_owned_file(&destination, expected, maximum, kind)
        {
            let error = StateFail::from(error);
            if prove_absent(self.root, self.snapshot, destination_name) {
                return Err(error);
            }
            return Err(rollback_unsafe(
                "A dependency transaction publication could not be reconciled safely",
            )
            .caused_by(&error));
        }
        assert_canonical_entry(self.root, destination_name, true)?;
        recheck_root(self.snapshot)?;
        let published = read_file(&destination, maximum, kind)?;
        if !same_owned_snapshot(&expected.identity, &published.identity)
            || expected.bytes != published.bytes
        {
            return Err(rollback_unsafe(
                "A dependency transaction publication has the wrong identity or bytes",
            ));
        }
        Ok(published)
    }

    /// `unlinkOwned`.
    fn unlink_owned(
        &self,
        committed: &Committed,
        name: &str,
        expected: &StateFile,
        maximum: u64,
        kind: DocumentKind,
    ) -> StateOutcome<()> {
        recheck_root(self.snapshot)?;
        assert_canonical_entry(self.root, name, true)?;
        if !remove_owned_file(committed, &join(self.root, name), expected, maximum, kind) {
            return Err(rollback_unsafe(
                "An authenticated dependency transaction file could not be removed safely",
            ));
        }
        recheck_root(self.snapshot)?;
        if assert_canonical_entry(self.root, name, false)? {
            return Err(rollback_unsafe(
                "A dependency transaction file reappeared after authenticated removal",
            ));
        }
        Ok(())
    }

    /// `readIfPresent`.
    fn read_if_present(
        &self,
        name: &str,
        maximum: u64,
        kind: DocumentKind,
    ) -> StateOutcome<Option<StateFile>> {
        if assert_canonical_entry(self.root, name, false)? {
            Ok(Some(read_file(&join(self.root, name), maximum, kind)?))
        } else {
            Ok(None)
        }
    }

    /// `activeMarker`.
    fn active_marker(&self) -> StateOutcome<Option<(StateFile, TransactionMarker)>> {
        if scan_residues(self.root)?.active_marker.is_none() {
            return Ok(None);
        }
        let file = read_file(
            &join(self.root, ACTIVE_MARKER_NAME),
            MAX_MARKER_BYTES,
            DocumentKind::Marker,
        )?;
        if file.identity.mode & 0o7777 != 0o600 {
            return Err(rollback_unsafe(
                "The active dependency transaction marker has the wrong physical mode",
            ));
        }
        let marker = decode_marker(&file.bytes)?;
        Ok(Some((file, marker)))
    }

    /// `assertActiveMarker`.
    fn assert_active_marker(&self, expected: &StateFile, token: &str) -> StateOutcome<()> {
        recheck_root(self.snapshot)?;
        assert_canonical_entry(self.root, ACTIVE_MARKER_NAME, true)?;
        let matches = self.active_marker()?.is_some_and(|(file, marker)| {
            marker.token == token
                && same_owned_snapshot(&expected.identity, &file.identity)
                && expected.bytes == file.bytes
        });
        if !matches {
            return Err(rollback_unsafe(
                "The active dependency transaction marker changed during the operation",
            ));
        }
        recheck_root(self.snapshot)
    }

    /// `restoreOldPair`.
    fn restore_old_pair(
        &self,
        committed: &Committed,
        marker: &TransactionMarker,
        marker_file: &StateFile,
        names: &TransactionNames,
    ) -> StateOutcome<()> {
        let guard = || self.assert_active_marker(marker_file, &marker.token);
        guard()?;
        let next_manifest = self.read_if_present(
            &marker.manifest_name,
            MAX_MANIFEST_BYTES,
            DocumentKind::Manifest,
        )?;
        if let Some(current) = &next_manifest {
            if matches_binding(current, &marker.old_manifest) {
                // The previous manifest remains in place.
            } else if matches_binding(current, &marker.next_manifest) {
                guard()?;
                self.unlink_owned(
                    committed,
                    &marker.manifest_name,
                    current,
                    MAX_MANIFEST_BYTES,
                    DocumentKind::Manifest,
                )?;
                guard()?;
            } else {
                return Err(rollback_unsafe(
                    "The canonical manifest cannot be identified as old or new transaction content",
                ));
            }
        }
        let current_lock = self.read_if_present(LOCK_NAME, MAX_LOCK_BYTES, DocumentKind::Lock)?;
        if let Some(current) = &current_lock {
            if marker
                .old_lock
                .as_ref()
                .is_some_and(|old| matches_binding(current, old))
            {
                // The previous lock remains in place.
            } else if matches_binding(current, &marker.next_lock) {
                guard()?;
                self.unlink_owned(
                    committed,
                    LOCK_NAME,
                    current,
                    MAX_LOCK_BYTES,
                    DocumentKind::Lock,
                )?;
                guard()?;
            } else {
                return Err(rollback_unsafe(
                    "The canonical lock cannot be identified as old or new transaction content",
                ));
            }
        }
        if !assert_canonical_entry(self.root, &marker.manifest_name, false)? {
            let backup = self.read_if_present(
                &names.manifest_backup,
                MAX_MANIFEST_BYTES,
                DocumentKind::Manifest,
            )?;
            let Some(backup) =
                backup.filter(|backup| matches_binding(backup, &marker.old_manifest))
            else {
                return Err(rollback_unsafe(
                    "The previous manifest backup is unavailable for authenticated restoration",
                ));
            };
            guard()?;
            self.link_owned(
                committed,
                &names.manifest_backup,
                &marker.manifest_name,
                &backup,
                MAX_MANIFEST_BYTES,
                DocumentKind::Manifest,
            )?;
            guard()?;
        }
        if let Some(old_lock) = &marker.old_lock
            && !assert_canonical_entry(self.root, LOCK_NAME, false)?
        {
            let backup =
                self.read_if_present(&names.lock_backup, MAX_LOCK_BYTES, DocumentKind::Lock)?;
            let Some(backup) = backup.filter(|backup| matches_binding(backup, old_lock)) else {
                return Err(rollback_unsafe(
                    "The previous lock backup is unavailable for authenticated restoration",
                ));
            };
            guard()?;
            self.link_owned(
                committed,
                &names.lock_backup,
                LOCK_NAME,
                &backup,
                MAX_LOCK_BYTES,
                DocumentKind::Lock,
            )?;
            guard()?;
        }
        if marker.old_lock.is_none() && assert_canonical_entry(self.root, LOCK_NAME, false)? {
            return Err(rollback_unsafe(
                "A lock remains even though the previous dependency state had no lock",
            ));
        }
        guard()?;
        let restored_manifest = read_file(
            &join(self.root, &marker.manifest_name),
            MAX_MANIFEST_BYTES,
            DocumentKind::Manifest,
        )?;
        if !matches_binding(&restored_manifest, &marker.old_manifest) {
            return Err(rollback_unsafe(
                "The previous manifest was not restored exactly",
            ));
        }
        if let Some(old_lock) = &marker.old_lock {
            let restored = read_file(
                &join(self.root, LOCK_NAME),
                MAX_LOCK_BYTES,
                DocumentKind::Lock,
            )?;
            if !matches_binding(&restored, old_lock) {
                return Err(rollback_unsafe(
                    "The previous lock was not restored exactly",
                ));
            }
        }
        Ok(())
    }

    /// `verifyOldPairBeforeMarkerRemoval`.
    fn verify_old_pair_before_marker_removal(
        &self,
        marker: &TransactionMarker,
        marker_file: &StateFile,
    ) -> StateOutcome<()> {
        self.assert_active_marker(marker_file, &marker.token)?;
        let manifest = read_file(
            &join(self.root, &marker.manifest_name),
            MAX_MANIFEST_BYTES,
            DocumentKind::Manifest,
        )?;
        if !matches_binding(&manifest, &marker.old_manifest) {
            return Err(rollback_unsafe(
                "The restored manifest changed before the transaction marker could be removed",
            ));
        }
        match &marker.old_lock {
            None => {
                if assert_canonical_entry(self.root, LOCK_NAME, false)? {
                    return Err(rollback_unsafe(
                        "A lock appeared before the lock-free transaction state could be exposed",
                    ));
                }
            }
            Some(old_lock) => {
                let lock = read_file(
                    &join(self.root, LOCK_NAME),
                    MAX_LOCK_BYTES,
                    DocumentKind::Lock,
                )?;
                if !matches_binding(&lock, old_lock) {
                    return Err(rollback_unsafe(
                        "The restored lock changed before the transaction marker could be removed",
                    ));
                }
            }
        }
        recheck_root(self.snapshot)
    }

    /// `cleanupTransactionFiles`.
    fn cleanup_transaction_files(
        &self,
        committed: &Committed,
        marker_file: &StateFile,
        marker: &TransactionMarker,
        names: &TransactionNames,
    ) -> StateOutcome<()> {
        let guard = || self.assert_active_marker(marker_file, &marker.token);
        guard()?;
        let mut candidates = vec![
            (
                &names.manifest_stage,
                &marker.stage_manifest,
                MAX_MANIFEST_BYTES,
                DocumentKind::Manifest,
            ),
            (
                &names.lock_stage,
                &marker.stage_lock,
                MAX_LOCK_BYTES,
                DocumentKind::Lock,
            ),
            (
                &names.manifest_backup,
                &marker.old_manifest,
                MAX_MANIFEST_BYTES,
                DocumentKind::Manifest,
            ),
        ];
        if let Some(old_lock) = &marker.old_lock {
            candidates.push((
                &names.lock_backup,
                old_lock,
                MAX_LOCK_BYTES,
                DocumentKind::Lock,
            ));
        }
        for (name, binding, maximum, kind) in candidates {
            let Some(file) = self.read_if_present(name, maximum, kind)? else {
                continue;
            };
            if !matches_binding(&file, binding) {
                return Err(rollback_unsafe(
                    "A dependency transaction residue changed before authenticated cleanup",
                ));
            }
            guard()?;
            self.unlink_owned(committed, name, &file, maximum, kind)?;
            guard()?;
        }
        if let Some(stage) =
            self.read_if_present(&names.marker_stage, MAX_MARKER_BYTES, DocumentKind::Marker)?
        {
            if !same_owned_snapshot(&marker_file.identity, &stage.identity)
                || marker_file.bytes != stage.bytes
            {
                return Err(rollback_unsafe(
                    "The dependency marker stage changed before authenticated cleanup",
                ));
            }
            guard()?;
            self.unlink_owned(
                committed,
                &names.marker_stage,
                &stage,
                MAX_MARKER_BYTES,
                DocumentKind::Marker,
            )?;
            guard()?;
        }
        Ok(())
    }
}

/// `ProjectDependencyManifestWrite`.
#[derive(Debug, Clone)]
pub enum ManifestWrite {
    Preserve,
    Replace(Box<ManifestV1>),
}

/// `WriteProjectDependencyStateInput`.
#[derive(Debug, Clone)]
pub struct WriteStateInput<'a> {
    pub revision: &'a StateRevision,
    pub manifest: ManifestWrite,
    pub lock: LockfileV1,
}

/// One file of `ProjectDependencyStateWriteResult`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WrittenFile {
    /// `preserved`, `written` or `hit`.
    pub status: &'static str,
    pub byte_size: usize,
    pub sha256: String,
}

/// `ProjectDependencyStateWriteResult` (its `cleanup` is always `clean`).
#[derive(Debug, Clone)]
pub struct StateWriteResult {
    /// `written` or `hit`.
    pub status: &'static str,
    pub manifest: WrittenFile,
    pub lock: WrittenFile,
    pub state: StateInspection,
}

/// `NextState`.
struct NextState<'a> {
    revision: &'a StateRevision,
    preserve: bool,
    manifest_bytes: Vec<u8>,
    lock: LockfileV1,
    lock_bytes: Vec<u8>,
}

/// `nextState`.
fn next_state<'a>(input: &WriteStateInput<'a>) -> StateOutcome<NextState<'a>> {
    let revision = input.revision;
    let invalid = |message: &str| fail(StateErrorCode::InvalidInput, message);
    let manifest_bytes = match &input.manifest {
        ManifestWrite::Preserve => revision.manifest.bytes.clone(),
        ManifestWrite::Replace(manifest) => {
            serialize_manifest_v1(manifest, revision.serialization_format)
                .map_err(|_| invalid("The replacement project manifest is invalid"))?
                .into_bytes()
        }
    };
    if manifest_bytes.len() as u64 > MAX_MANIFEST_BYTES {
        return Err(invalid(
            "The replacement project manifest exceeds its closed byte bound",
        ));
    }
    let project = decode_manifest_bytes(
        &join(&revision.root, &revision.manifest_name),
        &manifest_bytes,
        &revision.cwd,
        revision.tools_version.as_deref(),
    )?;
    if project.manifest.canonical_iri != revision.project.manifest.canonical_iri
        || project.manifest.alias != revision.project.manifest.alias
    {
        return Err(invalid(
            "A dependency state write cannot retarget the root project identity",
        ));
    }
    let lock = decode_lockfile_value(input.lock.clone())
        .map_err(|_| invalid("The replacement project lock is invalid"))?;
    let lock_bytes = serialize_lockfile(&lock)
        .map_err(|_| invalid("The replacement project lock is invalid"))?
        .into_bytes();
    let reasons = check_lock_consistency(
        &lock_projection(&project.manifest),
        &revision.toolchain,
        &lock,
    )
    .map_err(|_| StateFail::Other(None))?;
    if !reasons.is_empty() {
        return Err(invalid(
            "The replacement manifest and lock are not one consistent dependency state",
        ));
    }
    Ok(NextState {
        revision,
        preserve: matches!(input.manifest, ManifestWrite::Preserve),
        manifest_bytes,
        lock,
        lock_bytes,
    })
}

/// `resultFor`.
fn result_for(next: &NextState<'_>, state: StateInspection, written: bool) -> StateWriteResult {
    let manifest_changed = next.revision.manifest.bytes != next.manifest_bytes;
    let lock_changed = next
        .revision
        .lock
        .as_ref()
        .is_none_or(|lock| lock.bytes != next.lock_bytes);
    StateWriteResult {
        status: if written { "written" } else { "hit" },
        manifest: WrittenFile {
            status: if next.preserve {
                "preserved"
            } else if manifest_changed {
                "written"
            } else {
                "hit"
            },
            byte_size: next.manifest_bytes.len(),
            sha256: sha256_hex(&next.manifest_bytes),
        },
        lock: WrittenFile {
            status: if lock_changed { "written" } else { "hit" },
            byte_size: next.lock_bytes.len(),
            sha256: sha256_hex(&next.lock_bytes),
        },
        state,
    }
}

/// `finalStateFor`.
fn final_state_for(next: &NextState<'_>) -> StateOutcome<StateInspection> {
    let revision = next.revision;
    inspect_at_location(
        &DiscoveredLocation {
            file_path: join(&revision.root, &revision.manifest_name),
            project_root: revision.root.clone(),
            manifest_name: revision.manifest_name.clone(),
            serialization_format: revision.serialization_format,
        },
        &revision.toolchain,
        &revision.cwd,
        revision.tools_version.as_deref(),
    )
}

/// `verifyRestoredRevision`.
fn verify_restored_revision(revision: &StateRevision) -> StateOutcome<()> {
    recheck_root(&revision.root_snapshot)?;
    assert_no_residues(&revision.root)?;
    assert_canonical_entry(&revision.root, &revision.manifest_name, true)?;
    assert_canonical_entry(&revision.root, LOCK_NAME, revision.lock.is_some())?;
    if !matches_owned_file(
        &join(&revision.root, &revision.manifest_name),
        &revision.manifest,
        MAX_MANIFEST_BYTES,
        DocumentKind::Manifest,
    ) || revision.lock.as_ref().is_some_and(|lock| {
        !matches_owned_file(
            &join(&revision.root, LOCK_NAME),
            lock,
            MAX_LOCK_BYTES,
            DocumentKind::Lock,
        )
    }) {
        return Err(rollback_unsafe(
            "The previous project dependency state was not restored exactly",
        ));
    }
    if revision.lock.is_none() && assert_canonical_entry(&revision.root, LOCK_NAME, false)? {
        return Err(rollback_unsafe(
            "A lock remained after restoring a lock-free dependency state",
        ));
    }
    recheck_root(&revision.root_snapshot)
}

/// `ProjectDependencyStateService.write`; `token` is the filesystem port's transaction-token source.
pub fn write_project_dependency_state(
    committed: &Committed,
    input: &WriteStateInput<'_>,
    token: &mut dyn FnMut() -> String,
) -> Result<StateWriteResult, StateError> {
    write(committed, input, token).map_err(StateFail::into_error)
}

/// What the transaction has done so far, for its rollback.
#[derive(Default)]
struct WriteProgress {
    manifest_stage: Option<StateFile>,
    lock_stage: Option<StateFile>,
    marker_stage: Option<StateFile>,
    marker: Option<TransactionMarker>,
    marker_file: Option<StateFile>,
    active_published: bool,
    committed: bool,
}

fn write(
    committed: &Committed,
    input: &WriteStateInput<'_>,
    token: &mut dyn FnMut() -> String,
) -> StateOutcome<StateWriteResult> {
    let next = next_state(input)?;
    let revision = next.revision;
    recheck_internal(revision, None)?;
    let manifest_changed = revision.manifest.bytes != next.manifest_bytes;
    let lock_changed = revision
        .lock
        .as_ref()
        .is_none_or(|lock| lock.bytes != next.lock_bytes);
    if !manifest_changed && !lock_changed {
        let state = final_state_for(&next)?;
        return Ok(result_for(&next, state, false));
    }
    let token = token();
    if !is_token(&token) {
        return Err(fail(
            StateErrorCode::IoFailure,
            "The filesystem did not provide a safe dependency transaction token",
        ));
    }
    let names = names_for(&token);
    let place = Place {
        root: &revision.root,
        snapshot: &revision.root_snapshot,
    };
    let mut progress = WriteProgress::default();
    let outcome = write_transaction(
        committed,
        &next,
        &place,
        &token,
        &names,
        manifest_changed,
        &mut progress,
    );
    let cause = match outcome {
        Ok(state) => return Ok(result_for(&next, state, true)),
        Err(cause) => cause,
    };
    if progress.committed {
        return match final_state_for(&next) {
            Ok(state) => Ok(result_for(&next, state, true)),
            Err(reconcile_cause) => Err(rollback_unsafe(
                "The committed dependency state could not be reconciled safely",
            )
            .caused_by(&reconcile_cause)),
        };
    }
    let mut unsafe_state = cause.code() == Some(StateErrorCode::RollbackUnsafe);
    let rollback = (|| -> StateOutcome<bool> {
        if progress.active_published
            && let (Some(marker), Some(marker_file)) = (&progress.marker, &progress.marker_file)
        {
            let active = place.active_marker()?;
            let Some((active_file, active_marker)) = active.filter(|(file, active_marker)| {
                active_marker.token == token
                    && same_owned_snapshot(&marker_file.identity, &file.identity)
                    && marker_file.bytes == file.bytes
            }) else {
                return Ok(true);
            };
            let _ = active_marker;
            place.restore_old_pair(committed, marker, &active_file, &names)?;
            place.cleanup_transaction_files(committed, &active_file, marker, &names)?;
            place.verify_old_pair_before_marker_removal(marker, &active_file)?;
            place.unlink_owned(
                committed,
                ACTIVE_MARKER_NAME,
                &active_file,
                MAX_MARKER_BYTES,
                DocumentKind::Marker,
            )?;
            verify_restored_revision(revision)?;
        } else {
            let clean = |name: &str, file: &Option<StateFile>, maximum: u64, kind: DocumentKind| {
                let Some(file) = file else {
                    return Ok(());
                };
                if assert_canonical_entry(&revision.root, name, false)? {
                    place.unlink_owned(committed, name, file, maximum, kind)?;
                }
                Ok::<(), StateFail>(())
            };
            clean(
                &names.marker_stage,
                &progress.marker_stage,
                MAX_MARKER_BYTES,
                DocumentKind::Marker,
            )?;
            clean(
                &names.lock_stage,
                &progress.lock_stage,
                MAX_LOCK_BYTES,
                DocumentKind::Lock,
            )?;
            clean(
                &names.manifest_stage,
                &progress.manifest_stage,
                MAX_MANIFEST_BYTES,
                DocumentKind::Manifest,
            )?;
            recheck_internal(revision, None)?;
        }
        Ok(false)
    })();
    match rollback {
        Ok(true) | Err(_) => unsafe_state = true,
        Ok(false) => {}
    }
    if unsafe_state {
        return Err(rollback_unsafe(
            "The dependency transaction retained inert evidence because rollback could not be authenticated",
        )
        .caused_by(&cause));
    }
    Err(cause)
}

/// The guarded part of `writePromise` (its `try` block).
fn write_transaction(
    committed: &Committed,
    next: &NextState<'_>,
    place: &Place<'_>,
    token: &str,
    names: &TransactionNames,
    manifest_changed: bool,
    progress: &mut WriteProgress,
) -> StateOutcome<StateInspection> {
    let revision = next.revision;
    assert_no_residues(&revision.root)?;
    let manifest_stage = place.write_stage(
        committed,
        &names.manifest_stage,
        &next.manifest_bytes,
        0o644,
        MAX_MANIFEST_BYTES,
        DocumentKind::Manifest,
    )?;
    progress.manifest_stage = Some(manifest_stage.clone());
    let lock_stage = place.write_stage(
        committed,
        &names.lock_stage,
        &next.lock_bytes,
        0o644,
        MAX_LOCK_BYTES,
        DocumentKind::Lock,
    )?;
    progress.lock_stage = Some(lock_stage.clone());
    recheck_internal(revision, Some(token))?;
    let marker = TransactionMarker {
        token: token.to_owned(),
        manifest_name: revision.manifest_name.clone(),
        manifest_format: revision.serialization_format,
        old_manifest: binding_for(&revision.manifest),
        old_lock: revision.lock.as_ref().map(binding_for),
        stage_manifest: binding_for(&manifest_stage),
        stage_lock: binding_for(&lock_stage),
        next_manifest: if manifest_changed {
            binding_for(&manifest_stage)
        } else {
            binding_for(&revision.manifest)
        },
        next_lock: binding_for(&lock_stage),
        next_manifest_dependency_sha256: next.lock.manifest_dependency_sha256.clone(),
        next_toolchain: revision.toolchain.clone(),
    };
    progress.marker = Some(marker.clone());
    let marker_bytes = encode_marker(&marker)?;
    let marker_stage = place.write_stage(
        committed,
        &names.marker_stage,
        &marker_bytes,
        0o600,
        MAX_MARKER_BYTES,
        DocumentKind::Marker,
    )?;
    progress.marker_stage = Some(marker_stage.clone());
    recheck_internal(revision, Some(token))?;
    let marker_file = place.link_owned(
        committed,
        &names.marker_stage,
        ACTIVE_MARKER_NAME,
        &marker_stage,
        MAX_MARKER_BYTES,
        DocumentKind::Marker,
    )?;
    progress.marker_file = Some(marker_file.clone());
    progress.active_published = true;
    let authenticated = place.active_marker()?.is_some_and(|(file, active)| {
        active.token == token
            && same_owned_snapshot(&marker_file.identity, &file.identity)
            && marker_file.bytes == file.bytes
    });
    if !authenticated {
        return Err(rollback_unsafe(
            "The active dependency transaction marker could not be authenticated",
        ));
    }
    let guard = || place.assert_active_marker(&marker_file, token);
    recheck_internal(revision, Some(token))?;
    guard()?;
    guard()?;
    place.link_owned(
        committed,
        &revision.manifest_name,
        &names.manifest_backup,
        &revision.manifest,
        MAX_MANIFEST_BYTES,
        DocumentKind::Manifest,
    )?;
    guard()?;
    if let Some(lock) = &revision.lock {
        guard()?;
        place.link_owned(
            committed,
            LOCK_NAME,
            &names.lock_backup,
            lock,
            MAX_LOCK_BYTES,
            DocumentKind::Lock,
        )?;
        guard()?;
    }
    recheck_internal(revision, Some(token))?;
    guard()?;
    if let Some(lock) = &revision.lock {
        guard()?;
        place.unlink_owned(
            committed,
            LOCK_NAME,
            lock,
            MAX_LOCK_BYTES,
            DocumentKind::Lock,
        )?;
        guard()?;
    }
    guard()?;
    place.link_owned(
        committed,
        &names.lock_stage,
        LOCK_NAME,
        &lock_stage,
        MAX_LOCK_BYTES,
        DocumentKind::Lock,
    )?;
    guard()?;
    if manifest_changed {
        guard()?;
        place.unlink_owned(
            committed,
            &revision.manifest_name,
            &revision.manifest,
            MAX_MANIFEST_BYTES,
            DocumentKind::Manifest,
        )?;
        guard()?;
        place.link_owned(
            committed,
            &names.manifest_stage,
            &revision.manifest_name,
            &manifest_stage,
            MAX_MANIFEST_BYTES,
            DocumentKind::Manifest,
        )?;
        guard()?;
    }
    let manifest_path = join(&revision.root, &revision.manifest_name);
    let lock_path = join(&revision.root, LOCK_NAME);
    let final_manifest = read_file(&manifest_path, MAX_MANIFEST_BYTES, DocumentKind::Manifest)?;
    let final_lock = read_file(&lock_path, MAX_LOCK_BYTES, DocumentKind::Lock)?;
    if !matches_binding(&final_manifest, &marker.next_manifest)
        || !matches_binding(&final_lock, &marker.next_lock)
    {
        return Err(rollback_unsafe(
            "The published dependency state does not match its authenticated stages",
        ));
    }
    recheck_root(&revision.root_snapshot)?;
    guard()?;
    place.cleanup_transaction_files(committed, &marker_file, &marker, names)?;
    let before_manifest = read_file(&manifest_path, MAX_MANIFEST_BYTES, DocumentKind::Manifest)?;
    let before_lock = read_file(&lock_path, MAX_LOCK_BYTES, DocumentKind::Lock)?;
    if !matches_binding(&before_manifest, &marker.next_manifest)
        || !matches_binding(&before_lock, &marker.next_lock)
    {
        return Err(rollback_unsafe(
            "The dependency state changed at the marker commit boundary",
        ));
    }
    recheck_root(&revision.root_snapshot)?;
    if let Err(commit_cause) = place.unlink_owned(
        committed,
        ACTIVE_MARKER_NAME,
        &marker_file,
        MAX_MARKER_BYTES,
        DocumentKind::Marker,
    ) {
        let scan = scan_residues(&revision.root).ok();
        let manifest = place
            .read_if_present(
                &revision.manifest_name,
                MAX_MANIFEST_BYTES,
                DocumentKind::Manifest,
            )
            .ok()
            .flatten();
        let lock = place
            .read_if_present(LOCK_NAME, MAX_LOCK_BYTES, DocumentKind::Lock)
            .ok()
            .flatten();
        let reconciled = scan
            .is_some_and(|scan| scan.active_marker.is_none() && scan.entries.is_empty())
            && manifest.is_some_and(|file| matches_binding(&file, &marker.next_manifest))
            && lock.is_some_and(|file| matches_binding(&file, &marker.next_lock));
        if !reconciled {
            return Err(commit_cause);
        }
        recheck_root(&revision.root_snapshot)?;
    }
    progress.committed = true;
    final_state_for(next)
}

/// `RecoverProjectDependencyStateInput`.
#[derive(Debug, Clone)]
pub struct RecoverStateInput {
    pub from: Option<String>,
    pub explicit_path: Option<String>,
    pub project_root: Option<String>,
    pub cwd: String,
    pub toolchain: LockToolchain,
    pub tools_version: Option<String>,
}

/// `locateRecoveryRoot`.
fn locate_recovery_root(
    from: &str,
    explicit_path: Option<&str>,
    project_root: Option<&str>,
) -> StateOutcome<String> {
    if let Some(root) = project_root {
        return Ok(root.to_owned());
    }
    if let Some(explicit) = explicit_path {
        return Ok(posix::dirname(&resolve_against(from, &[explicit])));
    }
    let mut directory = initial_directory(from)?;
    loop {
        let scan = scan_residues(&directory)?;
        if scan.active_marker.is_some()
            || !scan.entries.is_empty()
            || !recognized_candidates(&read_directory(&directory)?)?.is_empty()
        {
            return Ok(directory);
        }
        let parent = posix::dirname(&directory);
        if parent == directory {
            return Err(fail(
                StateErrorCode::ManifestUnavailable,
                "No project dependency state or recoverable transaction was found",
            ));
        }
        directory = parent;
    }
}

/// `ProjectDependencyStateService.recover`.
pub fn recover_project_dependency_state(
    committed: &Committed,
    input: &RecoverStateInput,
) -> Result<StateInspection, StateError> {
    recover(committed, input).map_err(StateFail::into_error)
}

fn recover(committed: &Committed, input: &RecoverStateInput) -> StateOutcome<StateInspection> {
    let invalid = || {
        fail(
            StateErrorCode::InvalidInput,
            "The dependency transaction recovery options are invalid",
        )
    };
    let bad = |value: &Option<String>| {
        value
            .as_ref()
            .is_some_and(|v| v.is_empty() || v.contains('\0'))
    };
    let from = input.from.as_deref().unwrap_or(&input.cwd);
    if from.is_empty()
        || from.contains('\0')
        || bad(&input.explicit_path)
        || bad(&input.project_root)
    {
        return Err(invalid());
    }
    let from = resolve_against(&input.cwd, &[from]);
    let project_root = input
        .project_root
        .as_deref()
        .map(|root| resolve_against(&input.cwd, &[root]));
    decode_lock_toolchain(&input.toolchain).map_err(|_| invalid())?;
    let tools_version = input.tools_version.as_deref();
    let root_value = locate_recovery_root(
        &from,
        input.explicit_path.as_deref(),
        project_root.as_deref(),
    )?;
    let (root, snapshot) = snapshot_root(&root_value)?;
    let scan = scan_residues(&root)?;
    if scan.active_marker.is_none() && scan.entries.is_empty() {
        let location = discover_location(&from, input.explicit_path.as_deref())?;
        return inspect_at_location(&location, &input.toolchain, &input.cwd, tools_version);
    }
    if scan.active_marker.is_none() {
        return Err(rollback_unsafe(
            "Unmarked dependency transaction evidence cannot be attributed safely",
        ));
    }
    let place = Place {
        root: &root,
        snapshot: &snapshot,
    };
    let Some((active_file, marker)) = place.active_marker()? else {
        return Err(rollback_unsafe(
            "The active dependency transaction marker disappeared during recovery",
        ));
    };
    if marker.next_toolchain != input.toolchain {
        return Err(rollback_unsafe(
            "The dependency transaction marker belongs to a different toolchain",
        ));
    }
    if let Some(explicit) = input.explicit_path.as_deref()
        && posix::basename(&resolve_against(&from, &[explicit])) != marker.manifest_name
    {
        return Err(rollback_unsafe(
            "The dependency transaction marker belongs to a different manifest selection",
        ));
    }
    let names = names_for(&marker.token);
    let allowed = [
        &names.marker_stage,
        &names.manifest_stage,
        &names.lock_stage,
        &names.manifest_backup,
        &names.lock_backup,
    ];
    if scan
        .entries
        .iter()
        .any(|entry| entry.token != marker.token || !allowed.contains(&&entry.name))
    {
        return Err(rollback_unsafe(
            "Dependency transaction residues do not match the active marker token",
        ));
    }
    let current_manifest = place.read_if_present(
        &marker.manifest_name,
        MAX_MANIFEST_BYTES,
        DocumentKind::Manifest,
    )?;
    let current_lock = place.read_if_present(LOCK_NAME, MAX_LOCK_BYTES, DocumentKind::Lock)?;
    let complete_new = current_manifest
        .as_ref()
        .is_some_and(|file| matches_binding(file, &marker.next_manifest))
        && current_lock
            .as_ref()
            .is_some_and(|file| matches_binding(file, &marker.next_lock));
    if !complete_new {
        place.restore_old_pair(committed, &marker, &active_file, &names)?;
    }
    place.cleanup_transaction_files(committed, &active_file, &marker, &names)?;
    let manifest_path = join(&root, &marker.manifest_name);
    let lock_path = join(&root, LOCK_NAME);
    if complete_new {
        let final_manifest = read_file(&manifest_path, MAX_MANIFEST_BYTES, DocumentKind::Manifest)?;
        let final_lock = read_file(&lock_path, MAX_LOCK_BYTES, DocumentKind::Lock)?;
        if !matches_binding(&final_manifest, &marker.next_manifest)
            || !matches_binding(&final_lock, &marker.next_lock)
        {
            return Err(rollback_unsafe(
                "The completed dependency transaction changed during recovery cleanup",
            ));
        }
        recheck_root(&snapshot)?;
        place.assert_active_marker(&active_file, &marker.token)?;
    } else {
        place.verify_old_pair_before_marker_removal(&marker, &active_file)?;
    }
    if let Err(cause) = place.unlink_owned(
        committed,
        ACTIVE_MARKER_NAME,
        &active_file,
        MAX_MARKER_BYTES,
        DocumentKind::Marker,
    ) {
        let after = scan_residues(&root).ok();
        let manifest_after = place
            .read_if_present(
                &marker.manifest_name,
                MAX_MANIFEST_BYTES,
                DocumentKind::Manifest,
            )
            .ok()
            .flatten();
        let lock_after = place
            .read_if_present(LOCK_NAME, MAX_LOCK_BYTES, DocumentKind::Lock)
            .ok()
            .flatten();
        let expected_manifest = if complete_new {
            &marker.next_manifest
        } else {
            &marker.old_manifest
        };
        let lock_matches = if complete_new {
            lock_after
                .as_ref()
                .is_some_and(|file| matches_binding(file, &marker.next_lock))
        } else {
            match &marker.old_lock {
                None => lock_after.is_none(),
                Some(old) => lock_after
                    .as_ref()
                    .is_some_and(|file| matches_binding(file, old)),
            }
        };
        let reconciled = after
            .is_some_and(|after| after.active_marker.is_none() && after.entries.is_empty())
            && manifest_after.is_some_and(|file| matches_binding(&file, expected_manifest))
            && lock_matches;
        if !reconciled {
            return Err(cause);
        }
        recheck_root(&snapshot)?;
    }
    let location = DiscoveredLocation {
        file_path: manifest_path,
        project_root: root.clone(),
        manifest_name: marker.manifest_name.clone(),
        serialization_format: marker.manifest_format,
    };
    inspect_at_location(&location, &input.toolchain, &input.cwd, tools_version)
}

#[cfg(test)]
#[allow(clippy::disallowed_methods)]
pub(crate) mod tests {
    /// The tests write fixtures with the standard library, and pass this token to the APIs that take one.
    const COMMITTED: crate::commit::Committed = crate::commit::commit();

    use std::os::unix::fs::PermissionsExt;

    use super::{ManifestWrite, WriteStateInput, write_project_dependency_state};
    use crate::contracts::lock::consistency::make_empty_lockfile;
    use crate::project_dependency_state::{
        InspectStateInput, inspect_project_dependency_state, lock_projection,
    };
    use crate::project_lock::tests::{scratch, set_after_stage_sync, toolchain};

    pub(crate) fn after_stage_sync(path: &str) {
        crate::project_lock::tests::after_stage_sync(path);
    }

    /// A symlink swapped in for a dependency transaction stage after its bytes are written must not have its
    /// target's mode changed, and the transaction must not commit.
    #[test]
    fn stage_swap_leaves_the_symlink_target_alone() {
        let directory = scratch("state-swap");
        let project = directory.join("project");
        std::fs::create_dir(&project).expect("project");
        let manifest = "{\n  \"schemaVersion\": 1,\n  \"canonicalIri\": \"https://example.test/root\",\n  \"alias\": \"@example/root\",\n  \"ownedIriPrefixes\": [\"https://example.test/root#\"],\n  \"sources\": { \"ontology\": [\"ontology.ttl\"] }\n}\n";
        std::fs::write(project.join("erden.config.json"), manifest).expect("manifest");
        std::fs::set_permissions(
            project.join("erden.config.json"),
            std::fs::Permissions::from_mode(0o644),
        )
        .expect("mode");
        let outside = directory.join("outside");
        std::fs::write(&outside, "private\n").expect("outside");
        std::fs::set_permissions(&outside, std::fs::Permissions::from_mode(0o600)).expect("mode");
        let state = inspect_project_dependency_state(&InspectStateInput {
            from: Some(project.to_string_lossy().into_owned()),
            explicit_path: None,
            cwd: directory.to_string_lossy().into_owned(),
            toolchain: toolchain(),
            tools_version: None,
        })
        .expect("inspect");
        let lock = make_empty_lockfile(&lock_projection(&state.project.manifest), &toolchain())
            .expect("lock");
        let target = outside.to_string_lossy().into_owned();
        set_after_stage_sync(Some(Box::new(move |path: &str| {
            std::fs::remove_file(path).expect("unlink stage");
            std::os::unix::fs::symlink(&target, path).expect("symlink");
        })));
        let result = write_project_dependency_state(
            &COMMITTED,
            &WriteStateInput {
                revision: &state.revision,
                manifest: ManifestWrite::Preserve,
                lock,
            },
            &mut || "tttttttttttttttt".to_owned(),
        );
        set_after_stage_sync(None);
        assert!(result.is_err(), "a swapped stage must not commit");
        let mode = std::fs::metadata(&outside)
            .expect("outside")
            .permissions()
            .mode()
            & 0o7777;
        assert_eq!(mode, 0o600, "the symlink target's mode changed");
        assert!(!project.join("erden.lock").exists());
        let _ = std::fs::remove_dir_all(&directory);
    }
}
