//! The store administration marker (`.erden.store-admin.transaction.json`, store/marker.ts `StoreAdminMarker`): a
//! registration write in progress, or a prune with its whole authenticated plan.

use erden_package_format::contract::{
    PathKind, PortablePathRecord, assert_no_portable_path_conflicts, normalize_package_path,
};

use super::error::{StoreError, StoreErrorCode};
use super::marker::{
    StoreObjectMarker, StoreProjectReferenceMarker, decode_store_object_marker,
    decode_store_project_reference_marker, decode_utf8_json, encode_store_object_marker,
    encode_store_project_reference_marker, limits, object_marker_json, raw_canonical_bytes,
    reference_marker_json, store_project_reference_generation_sha256,
};
use crate::js::{compare_utf16, is_sha256_hex, sha256_hex};
use crate::jsonv::{JsonValue, object, string};

pub const ADMIN_FORMAT: &str = "erden.store-admin-transaction/v1";

/// `StorePruneDirectoryIdentity`: decimal strings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DirectoryIdentity {
    pub dev: String,
    pub ino: String,
    pub mode: String,
}

/// `StorePruneFileIdentity`: decimal strings (the times may be negative).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileIdentity {
    pub dev: String,
    pub ino: String,
    pub mode: String,
    pub size: String,
    pub mtime_ns: String,
    pub ctime_ns: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StoredIdentity {
    Directory(DirectoryIdentity),
    File(FileIdentity),
}

/// `StorePruneClosureEntry`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClosureEntry {
    pub path: String,
    pub identity: StoredIdentity,
    pub sha256: Option<String>,
}

/// `StorePruneRegistrationPlanEntry`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegistrationPlanEntry {
    pub registration_id: String,
    pub generation_sha256: String,
    /// `superseded` or `orphaned`.
    pub reason: String,
    pub current_head: (String, String, String),
    pub source_name: String,
    pub quarantine_name: String,
    pub identity: FileIdentity,
    pub sha256: String,
    pub record: StoreProjectReferenceMarker,
}

/// `StorePruneObjectPlanEntry`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ObjectPlanEntry {
    pub archive_sha256: String,
    pub source_name: String,
    pub quarantine_name: String,
    pub identity: DirectoryIdentity,
    pub marker: StoreObjectMarker,
    pub closure: Vec<ClosureEntry>,
    pub logical_byte_size: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PruneBasis {
    pub store: DirectoryIdentity,
    pub objects: DirectoryIdentity,
    pub registrations: DirectoryIdentity,
    pub store_entries_sha256: String,
    pub objects_entries_sha256: String,
    pub registrations_entries_sha256: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StoreAdminMarker {
    Registration {
        token: String,
        stage_name: String,
        final_name: String,
        registration_id: String,
        generation_sha256: String,
        stage_identity: FileIdentity,
    },
    Prune {
        token: String,
        basis: PruneBasis,
        registrations: Vec<RegistrationPlanEntry>,
        objects: Vec<ObjectPlanEntry>,
    },
}

impl StoreAdminMarker {
    pub fn token(&self) -> &str {
        match self {
            Self::Registration { token, .. } | Self::Prune { token, .. } => token,
        }
    }

    pub fn kind(&self) -> &'static str {
        match self {
            Self::Registration { .. } => "registration",
            Self::Prune { .. } => "prune",
        }
    }
}

// ---------------------------------------------------------------------------------------------------------------
// JSON

pub fn directory_identity_json(identity: &DirectoryIdentity) -> JsonValue {
    object(vec![
        ("dev", string(&identity.dev)),
        ("ino", string(&identity.ino)),
        ("mode", string(&identity.mode)),
        ("kind", string("directory")),
    ])
}

pub fn file_identity_json(identity: &FileIdentity) -> JsonValue {
    object(vec![
        ("dev", string(&identity.dev)),
        ("ino", string(&identity.ino)),
        ("mode", string(&identity.mode)),
        ("size", string(&identity.size)),
        ("mtimeNs", string(&identity.mtime_ns)),
        ("ctimeNs", string(&identity.ctime_ns)),
        ("kind", string("file")),
    ])
}

pub fn admin_marker_json(marker: &StoreAdminMarker) -> JsonValue {
    match marker {
        StoreAdminMarker::Registration {
            token,
            stage_name,
            final_name,
            registration_id,
            generation_sha256,
            stage_identity,
        } => object(vec![
            ("format", string(ADMIN_FORMAT)),
            ("kind", string("registration")),
            ("token", string(token)),
            ("stageName", string(stage_name)),
            ("finalName", string(final_name)),
            ("registrationId", string(registration_id)),
            ("generationSha256", string(generation_sha256)),
            ("stageIdentity", file_identity_json(stage_identity)),
        ]),
        StoreAdminMarker::Prune {
            token,
            basis,
            registrations,
            objects,
        } => object(vec![
            ("format", string(ADMIN_FORMAT)),
            ("kind", string("prune")),
            ("token", string(token)),
            (
                "basis",
                object(vec![
                    ("store", directory_identity_json(&basis.store)),
                    ("objects", directory_identity_json(&basis.objects)),
                    (
                        "registrations",
                        directory_identity_json(&basis.registrations),
                    ),
                    ("storeEntriesSha256", string(&basis.store_entries_sha256)),
                    (
                        "objectsEntriesSha256",
                        string(&basis.objects_entries_sha256),
                    ),
                    (
                        "registrationsEntriesSha256",
                        string(&basis.registrations_entries_sha256),
                    ),
                ]),
            ),
            (
                "plan",
                object(vec![
                    (
                        "registrations",
                        JsonValue::Array(
                            registrations
                                .iter()
                                .map(|entry| {
                                    object(vec![
                                        ("registrationId", string(&entry.registration_id)),
                                        ("generationSha256", string(&entry.generation_sha256)),
                                        ("reason", string(&entry.reason)),
                                        (
                                            "currentHead",
                                            object(vec![
                                                ("registrationId", string(&entry.current_head.0)),
                                                ("generationSha256", string(&entry.current_head.1)),
                                                ("sha256", string(&entry.current_head.2)),
                                            ]),
                                        ),
                                        ("sourceName", string(&entry.source_name)),
                                        ("quarantineName", string(&entry.quarantine_name)),
                                        ("identity", file_identity_json(&entry.identity)),
                                        ("sha256", string(&entry.sha256)),
                                        ("record", reference_marker_json(&entry.record)),
                                    ])
                                })
                                .collect(),
                        ),
                    ),
                    (
                        "objects",
                        JsonValue::Array(
                            objects
                                .iter()
                                .map(|entry| {
                                    object(vec![
                                        ("archiveSha256", string(&entry.archive_sha256)),
                                        ("sourceName", string(&entry.source_name)),
                                        ("quarantineName", string(&entry.quarantine_name)),
                                        ("identity", directory_identity_json(&entry.identity)),
                                        ("marker", object_marker_json(&entry.marker)),
                                        (
                                            "closure",
                                            JsonValue::Array(
                                                entry
                                                    .closure
                                                    .iter()
                                                    .map(|item| {
                                                        object(vec![
                                                            ("path", string(&item.path)),
                                                            (
                                                                "identity",
                                                                match &item.identity {
                                                                    StoredIdentity::Directory(
                                                                        identity,
                                                                    ) => directory_identity_json(
                                                                        identity,
                                                                    ),
                                                                    StoredIdentity::File(
                                                                        identity,
                                                                    ) => {
                                                                        file_identity_json(identity)
                                                                    }
                                                                },
                                                            ),
                                                            (
                                                                "sha256",
                                                                item.sha256.as_deref().map_or(
                                                                    JsonValue::Null,
                                                                    string,
                                                                ),
                                                            ),
                                                        ])
                                                    })
                                                    .collect(),
                                            ),
                                        ),
                                        ("logicalByteSize", string(&entry.logical_byte_size)),
                                    ])
                                })
                                .collect(),
                        ),
                    ),
                ]),
            ),
        ]),
    }
}

// ---------------------------------------------------------------------------------------------------------------
// Decoding

enum Failure {
    Plain,
    Store(StoreError),
}

impl From<StoreError> for Failure {
    fn from(error: StoreError) -> Self {
        Failure::Store(error)
    }
}

type Check<T> = Result<T, Failure>;

fn ensure(condition: bool) -> Check<()> {
    if condition {
        Ok(())
    } else {
        Err(Failure::Plain)
    }
}

fn text(value: Option<&JsonValue>) -> Check<String> {
    value.and_then(JsonValue::as_str).ok_or(Failure::Plain)
}

fn decimal(value: &str, signed: bool) -> bool {
    let digits = if signed {
        value
            .strip_prefix('-')
            .filter(|rest| *rest != "0")
            .unwrap_or(value)
    } else {
        value
    };
    !digits.is_empty()
        && digits.bytes().all(|b| b.is_ascii_digit())
        && (digits == "0" || !digits.starts_with('0'))
        && !(signed && value == "-0")
}

fn is_token(value: &str) -> bool {
    (16..=128).contains(&value.len())
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

fn directory_identity(value: Option<&JsonValue>) -> Check<DirectoryIdentity> {
    let value = value.ok_or(Failure::Plain)?;
    ensure(value.has_exact_keys(&["dev", "ino", "mode", "kind"]))?;
    ensure(text(value.get("kind"))? == "directory")?;
    let field = |key: &str| -> Check<String> {
        let item = text(value.get(key))?;
        ensure(decimal(&item, false))?;
        Ok(item)
    };
    Ok(DirectoryIdentity {
        dev: field("dev")?,
        ino: field("ino")?,
        mode: field("mode")?,
    })
}

fn file_identity(value: Option<&JsonValue>) -> Check<FileIdentity> {
    let value = value.ok_or(Failure::Plain)?;
    ensure(value.has_exact_keys(&["dev", "ino", "mode", "size", "mtimeNs", "ctimeNs", "kind"]))?;
    ensure(text(value.get("kind"))? == "file")?;
    let field = |key: &str, signed: bool| -> Check<String> {
        let item = text(value.get(key))?;
        ensure(decimal(&item, signed))?;
        Ok(item)
    };
    Ok(FileIdentity {
        dev: field("dev", false)?,
        ino: field("ino", false)?,
        mode: field("mode", false)?,
        size: field("size", false)?,
        mtime_ns: field("mtimeNs", true)?,
        ctime_ns: field("ctimeNs", true)?,
    })
}

fn array(value: Option<&JsonValue>, maximum: usize) -> Check<&[JsonValue]> {
    let items = value.and_then(JsonValue::as_array).ok_or(Failure::Plain)?;
    ensure(items.len() <= maximum)?;
    Ok(items)
}

fn prune_closure(
    value: Option<&JsonValue>,
    marker: &StoreObjectMarker,
) -> Check<Vec<ClosureEntry>> {
    let items = array(value, limits::MAX_PRUNE_CLOSURE_ENTRIES)?;
    let mut entries = Vec::with_capacity(items.len());
    for item in items {
        ensure(item.has_exact_keys(&["path", "identity", "sha256"]))?;
        let raw_path = text(item.get("path"))?;
        let path = normalize_package_path(&raw_path).map_err(|_| Failure::Plain)?;
        ensure(path == raw_path)?;
        let raw_identity = item.get("identity");
        let is_directory = raw_identity.is_some_and(|identity| {
            identity.has_exact_keys(&["dev", "ino", "mode", "kind"])
                && identity.get("kind").and_then(JsonValue::as_str).as_deref() == Some("directory")
        });
        let identity = if is_directory {
            StoredIdentity::Directory(directory_identity(raw_identity)?)
        } else {
            StoredIdentity::File(file_identity(raw_identity)?)
        };
        let sha256 = match (&identity, item.get("sha256")) {
            (StoredIdentity::Directory(_), Some(JsonValue::Null)) => None,
            (StoredIdentity::File(_), Some(value)) => {
                let digest = value.as_str().ok_or(Failure::Plain)?;
                ensure(is_sha256_hex(&digest))?;
                Some(digest)
            }
            _ => return Err(Failure::Plain),
        };
        entries.push(ClosureEntry {
            path,
            identity,
            sha256,
        });
    }
    for pair in entries.windows(2) {
        ensure(compare_utf16(&pair[0].path, &pair[1].path).is_lt())?;
    }
    let records: Vec<PortablePathRecord> = entries
        .iter()
        .map(|entry| PortablePathRecord {
            path: entry.path.clone(),
            kind: match entry.identity {
                StoredIdentity::Directory(_) => PathKind::Directory,
                StoredIdentity::File(_) => PathKind::File,
            },
        })
        .collect();
    assert_no_portable_path_conflicts(&records).map_err(|_| Failure::Plain)?;
    let find = |path: &str| entries.iter().find(|entry| entry.path == path);
    let marker_sha256 = sha256_hex(&encode_store_object_marker(marker)?);
    let marker_entry = find("object.json");
    let archive_entry = find("archive.erdenpkg");
    ensure(
        marker_entry.is_some_and(|entry| {
            matches!(entry.identity, StoredIdentity::File(_))
                && entry.sha256.as_deref() == Some(&marker_sha256)
        }) && archive_entry.is_some_and(|entry| {
            matches!(entry.identity, StoredIdentity::File(_))
                && entry.sha256.as_deref() == Some(marker.archive_sha256.as_str())
        }),
    )?;
    let mut expected: Vec<(String, bool, Option<String>)> = vec![
        (
            "archive.erdenpkg".to_owned(),
            false,
            Some(marker.archive_sha256.clone()),
        ),
        ("object.json".to_owned(), false, Some(marker_sha256)),
        ("package".to_owned(), true, None),
        ("package/.erden".to_owned(), true, None),
        (
            "package/.erden/package-manifest.json".to_owned(),
            false,
            Some(marker.manifest_sha256.clone()),
        ),
    ];
    let mut set = |path: String, directory: bool, sha256: Option<String>| {
        if let Some(slot) = expected
            .iter_mut()
            .find(|(existing, _, _)| *existing == path)
        {
            *slot = (path, directory, sha256);
        } else {
            expected.push((path, directory, sha256));
        }
    };
    for file in &marker.files {
        set(
            format!("package/{}", file.path),
            false,
            Some(file.sha256.clone()),
        );
        let parts: Vec<&str> = file.path.split('/').collect();
        for index in 1..parts.len() {
            set(format!("package/{}", parts[..index].join("/")), true, None);
        }
    }
    ensure(
        expected.len() == entries.len()
            && expected.iter().all(|(path, directory, sha256)| {
                find(path).is_some_and(|entry| {
                    matches!(entry.identity, StoredIdentity::Directory(_)) == *directory
                        && entry.sha256 == *sha256
                })
            }),
    )?;
    Ok(entries)
}

fn decode_prune(value: &JsonValue) -> Check<StoreAdminMarker> {
    let token = value.get("token").and_then(JsonValue::as_str);
    let basis = value.get("basis");
    let plan = value.get("plan");
    ensure(
        value.has_exact_keys(&["format", "kind", "token", "basis", "plan"])
            && value.get("format").and_then(JsonValue::as_str).as_deref() == Some(ADMIN_FORMAT)
            && value.get("kind").and_then(JsonValue::as_str).as_deref() == Some("prune")
            && token.as_deref().is_some_and(is_token)
            && basis.is_some_and(|basis| {
                basis.has_exact_keys(&[
                    "store",
                    "objects",
                    "registrations",
                    "storeEntriesSha256",
                    "objectsEntriesSha256",
                    "registrationsEntriesSha256",
                ]) && [
                    "storeEntriesSha256",
                    "objectsEntriesSha256",
                    "registrationsEntriesSha256",
                ]
                .iter()
                .all(|key| {
                    basis
                        .get(key)
                        .and_then(JsonValue::as_str)
                        .is_some_and(|v| is_sha256_hex(&v))
                })
            })
            && plan.is_some_and(|plan| {
                plan.has_exact_keys(&["registrations", "objects"])
                    && plan
                        .get("registrations")
                        .and_then(JsonValue::as_array)
                        .is_some_and(|items| items.len() <= 16384)
                    && plan
                        .get("objects")
                        .and_then(JsonValue::as_array)
                        .is_some_and(|items| items.len() <= 100000)
            }),
    )?;
    let token = token.expect("checked");
    let basis = basis.expect("checked");
    let plan = plan.expect("checked");
    let mut registrations = Vec::new();
    for item in plan
        .get("registrations")
        .and_then(JsonValue::as_array)
        .expect("checked")
    {
        let registration_id = item.get("registrationId").and_then(JsonValue::as_str);
        let generation_sha256 = item.get("generationSha256").and_then(JsonValue::as_str);
        let head = item.get("currentHead");
        let shape = item.has_exact_keys(&[
            "registrationId",
            "generationSha256",
            "reason",
            "currentHead",
            "sourceName",
            "quarantineName",
            "identity",
            "sha256",
            "record",
        ]) && registration_id.as_deref().is_some_and(is_sha256_hex)
            && generation_sha256.as_deref().is_some_and(is_sha256_hex)
            && matches!(
                item.get("reason").and_then(JsonValue::as_str).as_deref(),
                Some("superseded" | "orphaned")
            )
            && head.is_some_and(|head| {
                head.has_exact_keys(&["registrationId", "generationSha256", "sha256"])
                    && ["registrationId", "generationSha256", "sha256"]
                        .iter()
                        .all(|key| {
                            head.get(key)
                                .and_then(JsonValue::as_str)
                                .is_some_and(|v| is_sha256_hex(&v))
                        })
            });
        ensure(shape)?;
        let registration_id = registration_id.expect("checked");
        let generation_sha256 = generation_sha256.expect("checked");
        ensure(
            item.get("sourceName").and_then(JsonValue::as_str)
                == Some(format!("{registration_id}.{generation_sha256}.json"))
                && item.get("quarantineName").and_then(JsonValue::as_str)
                    == Some(format!(
                        ".{registration_id}.{generation_sha256}.prune-{token}.json"
                    ))
                && item
                    .get("sha256")
                    .and_then(JsonValue::as_str)
                    .is_some_and(|v| is_sha256_hex(&v)),
        )?;
        let record_json = item.get("record").ok_or(Failure::Plain)?;
        let record = decode_store_project_reference_marker(&raw_canonical_bytes(record_json))?;
        let sha256 = text(item.get("sha256"))?;
        ensure(
            record.registration_id == registration_id
                && store_project_reference_generation_sha256(&record)? == generation_sha256
                && sha256_hex(&encode_store_project_reference_marker(&record)?) == sha256,
        )?;
        let head = head.expect("checked");
        registrations.push(RegistrationPlanEntry {
            registration_id: registration_id.clone(),
            generation_sha256: generation_sha256.clone(),
            reason: text(item.get("reason"))?,
            current_head: (
                text(head.get("registrationId"))?,
                text(head.get("generationSha256"))?,
                text(head.get("sha256"))?,
            ),
            source_name: format!("{registration_id}.{generation_sha256}.json"),
            quarantine_name: format!(".{registration_id}.{generation_sha256}.prune-{token}.json"),
            identity: file_identity(item.get("identity"))?,
            sha256,
            record,
        });
    }
    let mut objects = Vec::new();
    for item in plan
        .get("objects")
        .and_then(JsonValue::as_array)
        .expect("checked")
    {
        let archive_sha256 = item.get("archiveSha256").and_then(JsonValue::as_str);
        ensure(
            item.has_exact_keys(&[
                "archiveSha256",
                "sourceName",
                "quarantineName",
                "identity",
                "marker",
                "closure",
                "logicalByteSize",
            ]) && archive_sha256.as_deref().is_some_and(is_sha256_hex),
        )?;
        let archive_sha256 = archive_sha256.expect("checked");
        ensure(
            item.get("sourceName")
                .and_then(JsonValue::as_str)
                .as_deref()
                == Some(archive_sha256.as_str())
                && item.get("quarantineName").and_then(JsonValue::as_str)
                    == Some(format!(".{archive_sha256}.prune-{token}"))
                && item
                    .get("logicalByteSize")
                    .and_then(JsonValue::as_str)
                    .is_some_and(|v| decimal(&v, false)),
        )?;
        let marker = decode_store_object_marker(&raw_canonical_bytes(
            item.get("marker").ok_or(Failure::Plain)?,
        ))?;
        ensure(marker.archive_sha256 == archive_sha256)?;
        let identity = directory_identity(item.get("identity"))?;
        let closure = prune_closure(item.get("closure"), &marker)?;
        objects.push(ObjectPlanEntry {
            source_name: archive_sha256.clone(),
            quarantine_name: format!(".{archive_sha256}.prune-{token}"),
            archive_sha256,
            identity,
            marker,
            closure,
            logical_byte_size: text(item.get("logicalByteSize"))?,
        });
    }
    for pair in registrations.windows(2) {
        ensure(compare_utf16(&pair[0].source_name, &pair[1].source_name).is_lt())?;
    }
    for pair in objects.windows(2) {
        ensure(pair[0].archive_sha256 < pair[1].archive_sha256)?;
    }
    ensure(
        objects
            .iter()
            .map(|object| object.closure.len())
            .sum::<usize>()
            <= limits::MAX_PRUNE_CLOSURE_ENTRIES,
    )?;
    Ok(StoreAdminMarker::Prune {
        token,
        basis: PruneBasis {
            store: directory_identity(basis.get("store"))?,
            objects: directory_identity(basis.get("objects"))?,
            registrations: directory_identity(basis.get("registrations"))?,
            store_entries_sha256: text(basis.get("storeEntriesSha256"))?,
            objects_entries_sha256: text(basis.get("objectsEntriesSha256"))?,
            registrations_entries_sha256: text(basis.get("registrationsEntriesSha256"))?,
        },
        registrations,
        objects,
    })
}

/// `decodeStoreAdminMarker`.
pub fn decode_store_admin_marker(bytes: &[u8]) -> Result<StoreAdminMarker, StoreError> {
    let value = decode_utf8_json(
        bytes,
        "The store administration marker",
        limits::MAX_ADMIN_MARKER_BYTES,
        StoreErrorCode::StoreRepairRequired,
    )?;
    let decoded = (|| -> Check<StoreAdminMarker> {
        let registration =
            value.get("kind").and_then(JsonValue::as_str).as_deref() == Some("registration");
        let keys: &[&str] = if registration {
            &[
                "format",
                "kind",
                "token",
                "stageName",
                "finalName",
                "registrationId",
                "generationSha256",
                "stageIdentity",
            ]
        } else {
            &["format", "kind", "token", "basis", "plan"]
        };
        ensure(value.has_exact_keys(keys))?;
        if value.get("kind").and_then(JsonValue::as_str).as_deref() == Some("prune") {
            return decode_prune(&value);
        }
        let token = text(value.get("token"))?;
        let registration_id = text(value.get("registrationId"))?;
        let generation_sha256 = text(value.get("generationSha256"))?;
        ensure(
            value.get("format").and_then(JsonValue::as_str).as_deref() == Some(ADMIN_FORMAT)
                && registration
                && is_token(&token)
                && is_sha256_hex(&registration_id)
                && is_sha256_hex(&generation_sha256)
                && value.get("stageName").and_then(JsonValue::as_str)
                    == Some(format!(
                        ".{registration_id}.{generation_sha256}.stage-{token}.json"
                    ))
                && value.get("finalName").and_then(JsonValue::as_str)
                    == Some(format!("{registration_id}.{generation_sha256}.json")),
        )?;
        Ok(StoreAdminMarker::Registration {
            stage_name: format!(".{registration_id}.{generation_sha256}.stage-{token}.json"),
            final_name: format!("{registration_id}.{generation_sha256}.json"),
            stage_identity: file_identity(value.get("stageIdentity"))?,
            token,
            registration_id,
            generation_sha256,
        })
    })();
    decoded.map_err(|failure| match failure {
        Failure::Store(error) => error,
        Failure::Plain => StoreError::new(
            StoreErrorCode::StoreRepairRequired,
            "The store administration marker violates the closed v1 contract",
        ),
    })
}

/// `encodeStoreAdminMarker`.
pub fn encode_store_admin_marker(marker: &StoreAdminMarker) -> Result<Vec<u8>, StoreError> {
    let unsafe_encode = || {
        StoreError::new(
            StoreErrorCode::StoreInvalidInput,
            "The store administration marker could not be encoded safely",
        )
    };
    let bytes = raw_canonical_bytes(&admin_marker_json(marker));
    if bytes.len() > limits::MAX_ADMIN_MARKER_BYTES {
        return Err(unsafe_encode());
    }
    let checked = decode_store_admin_marker(&bytes).map_err(|_| unsafe_encode())?;
    if raw_canonical_bytes(&admin_marker_json(&checked)) != bytes {
        return Err(unsafe_encode());
    }
    Ok(bytes)
}
