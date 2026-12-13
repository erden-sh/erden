//! `codec.ts`: the production encoder and the bounded streaming validator, which never materializes the TAR.

use std::collections::{HashMap, HashSet};

use sha2::{Digest, Sha256};

use crate::contract::{
    ARCHIVE_ROOT, GENERATED_MANIFEST_ARCHIVE_PATH, GENERATED_MANIFEST_PATH, PathKind,
    PortablePathConflictTracker, PortablePathRecord, REFERENCE_EXTRACTION_LIMITS, TAR_BLOCK_SIZE,
    assert_no_portable_path_conflicts, compare_portable_paths, normalize_package_path,
};
use crate::error::{CodecError, ErrorCode};
use crate::manifest::{
    ManifestFile, PackageManifest, ResolvedDependency, ToolRequirement,
    decode_canonical_package_manifest, encode_canonical_package_manifest, hex,
};
use crate::reference::{
    FileKind, FixtureFile, GZIP_HEADER, PackageInput, decode_fixed_string,
    encode_reference_package_fixture, header_checksum_is_valid, read_canonical_octal,
    split_ustar_path, update_crc32,
};

pub const MAX_PACKAGE_COMPRESSED_BYTES: u64 = 513 * 1024 * 1024;

/// `PackageCodecLimits`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CodecLimits {
    pub max_entries: u64,
    pub max_entry_bytes: u64,
    pub max_decompressed_bytes: u64,
    pub max_compression_ratio: f64,
    pub max_path_depth: u64,
    pub max_path_bytes: u64,
    pub max_compressed_bytes: u64,
}

pub const PACKAGE_CODEC_LIMITS: CodecLimits = CodecLimits {
    max_entries: REFERENCE_EXTRACTION_LIMITS.max_entries,
    max_entry_bytes: REFERENCE_EXTRACTION_LIMITS.max_entry_bytes,
    max_decompressed_bytes: REFERENCE_EXTRACTION_LIMITS.max_decompressed_bytes,
    max_compression_ratio: REFERENCE_EXTRACTION_LIMITS.max_compression_ratio,
    max_path_depth: REFERENCE_EXTRACTION_LIMITS.max_path_depth,
    max_path_bytes: REFERENCE_EXTRACTION_LIMITS.max_path_bytes,
    max_compressed_bytes: MAX_PACKAGE_COMPRESSED_BYTES,
};

/// `Partial<PackageCodecLimits>`. Integer limits are `f64` so that a caller's non-integer or unsafe value is refused
/// with `invalid-limits` exactly as in JavaScript.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CodecLimitOverrides {
    pub max_entries: Option<f64>,
    pub max_entry_bytes: Option<f64>,
    pub max_decompressed_bytes: Option<f64>,
    pub max_compression_ratio: Option<f64>,
    pub max_path_depth: Option<f64>,
    pub max_path_bytes: Option<f64>,
    pub max_compressed_bytes: Option<f64>,
}

/// `normalizeCodecLimits`.
pub fn normalize_codec_limits(overrides: &CodecLimitOverrides) -> Result<CodecLimits, CodecError> {
    let integer = |value: Option<f64>, default: u64, key: &str| -> Result<u64, CodecError> {
        let value = value.unwrap_or(default as f64);
        if !crate::js::is_safe_integer(value) || value <= 0.0 {
            return Err(CodecError::new(
                ErrorCode::InvalidLimits,
                format!("Package codec limit {key} must be a positive safe integer"),
            ));
        }
        Ok(value as u64)
    };
    let defaults = PACKAGE_CODEC_LIMITS;
    let limits = CodecLimits {
        max_entries: integer(overrides.max_entries, defaults.max_entries, "maxEntries")?,
        max_entry_bytes: integer(
            overrides.max_entry_bytes,
            defaults.max_entry_bytes,
            "maxEntryBytes",
        )?,
        max_decompressed_bytes: integer(
            overrides.max_decompressed_bytes,
            defaults.max_decompressed_bytes,
            "maxDecompressedBytes",
        )?,
        max_path_depth: integer(
            overrides.max_path_depth,
            defaults.max_path_depth,
            "maxPathDepth",
        )?,
        max_path_bytes: integer(
            overrides.max_path_bytes,
            defaults.max_path_bytes,
            "maxPathBytes",
        )?,
        max_compressed_bytes: integer(
            overrides.max_compressed_bytes,
            defaults.max_compressed_bytes,
            "maxCompressedBytes",
        )?,
        max_compression_ratio: overrides
            .max_compression_ratio
            .unwrap_or(defaults.max_compression_ratio),
    };
    if !limits.max_compression_ratio.is_finite() || limits.max_compression_ratio <= 0.0 {
        return Err(CodecError::new(
            ErrorCode::InvalidLimits,
            "Package codec compression ratio must be positive and finite",
        ));
    }
    Ok(limits)
}

/// `PackageLogicalFile`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LogicalFile {
    pub path: String,
    pub bytes: Vec<u8>,
    pub executable: bool,
}

/// `PackageEncodeInput`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EncodeInput {
    pub canonical_iri: String,
    pub version: String,
    pub dependencies: Vec<ResolvedDependency>,
    pub validator: ToolRequirement,
    pub reasoner: ToolRequirement,
    pub files: Vec<LogicalFile>,
}

/// `EncodedPackage`.
#[derive(Clone, Debug)]
pub struct EncodedPackage {
    pub archive_bytes: Vec<u8>,
    pub archive_sha256: String,
    pub manifest: PackageManifest,
    pub manifest_bytes: Vec<u8>,
    pub manifest_sha256: String,
}

/// `ValidatedPackageFile`: a manifest file and its authenticated mode (`0o644` or `0o755`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ValidatedFile {
    pub file: ManifestFile,
    pub mode: u32,
}

/// `ValidatedPackageArchive`.
#[derive(Clone, Debug)]
pub struct ValidatedArchive {
    pub archive_sha256: String,
    pub manifest_sha256: String,
    pub compressed_bytes: u64,
    pub decompressed_bytes: u64,
    pub manifest: PackageManifest,
    pub files: Vec<ValidatedFile>,
}

/// `encodePackage`: the deterministic archive of exact logical files.
pub fn encode_package(input: &EncodeInput) -> Result<EncodedPackage, CodecError> {
    let reference = PackageInput {
        canonical_iri: input.canonical_iri.clone(),
        version: input.version.clone(),
        dependencies: input.dependencies.clone(),
        validator: input.validator.clone(),
        reasoner: input.reasoner.clone(),
        files: input
            .files
            .iter()
            .map(|file| FixtureFile {
                path: file.path.clone(),
                bytes: file.bytes.clone(),
                executable: file.executable,
                kind: FileKind::File,
            })
            .collect(),
    };
    let fixture = encode_reference_package_fixture(&reference)?;
    Ok(EncodedPackage {
        archive_bytes: fixture.archive_bytes,
        archive_sha256: fixture.archive_sha256,
        manifest: fixture.manifest,
        manifest_bytes: fixture.manifest_bytes,
        manifest_sha256: fixture.manifest_sha256,
    })
}

/// `PackageArchiveSink`: callbacks for validated bytes, in archive order. A failure stops validation.
pub trait ArchiveSink {
    fn directory(&mut self, _path: &str) -> Result<(), CodecError> {
        Ok(())
    }
    fn start_file(&mut self, _path: &str, _mode: u32) -> Result<(), CodecError> {
        Ok(())
    }
    /// `archive_offset` is where `bytes` sit in the archive: every piece lies within one stored block.
    fn write_file(
        &mut self,
        _path: &str,
        _bytes: &[u8],
        _archive_offset: u64,
    ) -> Result<(), CodecError> {
        Ok(())
    }
    fn end_file(&mut self, _path: &str, _byte_size: u64, _sha256: &str) -> Result<(), CodecError> {
        Ok(())
    }
}

/// A sink that accepts everything.
pub struct NoSink;

impl ArchiveSink for NoSink {}

/// `PackageArchiveSource`: the archive as chunks. A byte slice is one chunk, as a JavaScript `Uint8Array` source is;
/// chunking decides only which of two failures a malformed oversized archive reports first, as in TypeScript.
pub type SourceChunk = Result<Vec<u8>, String>;

struct BoundedReader<I: Iterator<Item = SourceChunk>> {
    source: I,
    limit: u64,
    hash: Sha256,
    queue: std::collections::VecDeque<Vec<u8>>,
    queue_offset: usize,
    queue_bytes: u64,
    done: bool,
    total: u64,
    tail: Vec<u8>,
}

impl<I: Iterator<Item = SourceChunk>> BoundedReader<I> {
    fn pull(&mut self) -> Result<(), CodecError> {
        while !self.done && self.queue_bytes == 0 {
            match self.source.next() {
                None => {
                    self.done = true;
                    return Ok(());
                }
                Some(Err(cause)) => {
                    return Err(CodecError::with_cause(
                        ErrorCode::SourceRead,
                        "Package archive input could not be read",
                        cause,
                    ));
                }
                Some(Ok(chunk)) => {
                    if chunk.is_empty() {
                        continue;
                    }
                    if self.total + chunk.len() as u64 > self.limit {
                        return Err(CodecError::new(
                            ErrorCode::CompressedLimit,
                            "Package archive exceeds the compressed-byte limit",
                        ));
                    }
                    self.total += chunk.len() as u64;
                    self.hash.update(&chunk);
                    self.tail.extend_from_slice(&chunk);
                    if self.tail.len() > 8 {
                        self.tail.drain(..self.tail.len() - 8);
                    }
                    self.queue_bytes += chunk.len() as u64;
                    self.queue.push_back(chunk);
                }
            }
        }
        Ok(())
    }

    fn read_exact(&mut self, length: usize, label: &str) -> Result<Vec<u8>, CodecError> {
        let mut output = Vec::with_capacity(length);
        while output.len() < length {
            self.pull()?;
            let Some(chunk) = self.queue.front() else {
                return Err(CodecError::new(
                    ErrorCode::GzipProfile,
                    format!("{label} is truncated"),
                ));
            };
            let available = chunk.len() - self.queue_offset;
            let take = available.min(length - output.len());
            output.extend_from_slice(&chunk[self.queue_offset..self.queue_offset + take]);
            self.queue_offset += take;
            self.queue_bytes -= take as u64;
            if self.queue_offset == chunk.len() {
                self.queue.pop_front();
                self.queue_offset = 0;
            }
        }
        Ok(output)
    }

    fn finish(&mut self) -> Result<String, CodecError> {
        self.pull()?;
        if self.queue_bytes != 0 {
            return Err(CodecError::new(
                ErrorCode::GzipProfile,
                "Gzip member has trailing or concatenated data",
            ));
        }
        Ok(hex(&std::mem::take(&mut self.hash).finalize()))
    }

    fn drain_and_tail(&mut self) -> Result<Vec<u8>, CodecError> {
        self.queue.clear();
        self.queue_offset = 0;
        self.queue_bytes = 0;
        while !self.done {
            self.pull()?;
            self.queue.clear();
            self.queue_offset = 0;
            self.queue_bytes = 0;
        }
        Ok(self.tail.clone())
    }
}

struct ParsedEntry {
    path: String,
    directory: bool,
    mode: u32,
    byte_size: u64,
    sha256: String,
    captured: Option<Vec<u8>>,
}

struct ActiveFile {
    path: String,
    mode: u32,
    size: u64,
    hash: Sha256,
    captured: Option<Vec<u8>>,
    remaining: u64,
}

struct StreamingTarParser<'s, S: ArchiveSink + ?Sized> {
    limits: CodecLimits,
    sink: &'s mut S,
    buffer: Vec<u8>,
    entries: Vec<ParsedEntry>,
    paths: PortablePathConflictTracker,
    block_end: u64,
    active: Option<ActiveFile>,
    padding: usize,
    zero_blocks: u32,
    terminated: bool,
    previous_archive_path: Option<String>,
    declared_entry_bytes: u64,
}

fn header(message: &str) -> CodecError {
    CodecError::new(ErrorCode::InvalidHeader, message)
}

fn fixed_string<'a>(bytes: &'a [u8], label: &str) -> Result<&'a str, CodecError> {
    decode_fixed_string(bytes).map_err(|code| match code {
        ErrorCode::InvalidHeader => CodecError::new(
            ErrorCode::InvalidHeader,
            format!("{label} has hidden bytes after its first NUL"),
        ),
        _ => CodecError::new(
            ErrorCode::InvalidUtf8,
            format!("{label} contains invalid UTF-8"),
        ),
    })
}

fn octal(bytes: &[u8], label: &str) -> Result<u64, CodecError> {
    let valid_form = bytes.len() >= 2
        && bytes[bytes.len() - 1] == 0
        && bytes[..bytes.len() - 1]
            .iter()
            .all(|byte| (b'0'..=b'7').contains(byte));
    if !valid_form {
        return Err(CodecError::new(
            ErrorCode::InvalidHeader,
            format!("{label} is not zero-padded canonical octal"),
        ));
    }
    read_canonical_octal(bytes).ok_or_else(|| {
        CodecError::new(
            ErrorCode::InvalidHeader,
            format!("{label} is outside the safe integer range"),
        )
    })
}

fn is_zero(bytes: &[u8]) -> bool {
    bytes.iter().all(|byte| *byte == 0)
}

impl<S: ArchiveSink + ?Sized> StreamingTarParser<'_, S> {
    fn write(&mut self, chunk: &[u8], archive_offset: u64) -> Result<(), CodecError> {
        if chunk.is_empty() {
            return Ok(());
        }
        self.block_end = archive_offset + chunk.len() as u64;
        if self.terminated {
            return Err(header(
                "Tar archive has data after its two-block terminator",
            ));
        }
        self.buffer.extend_from_slice(chunk);
        self.drain()
    }

    fn drain(&mut self) -> Result<(), CodecError> {
        let mut start = 0;
        let result = self.drain_from(&mut start);
        self.buffer.drain(..start);
        result
    }

    fn drain_from(&mut self, start: &mut usize) -> Result<(), CodecError> {
        while *start < self.buffer.len() {
            if let Some(active) = &mut self.active {
                if active.remaining > 0 {
                    let available = self.buffer.len() - *start;
                    let length = (active.remaining.min(available as u64)) as usize;
                    let bytes = &self.buffer[*start..*start + length];
                    active.hash.update(bytes);
                    if let Some(captured) = &mut active.captured {
                        captured.extend_from_slice(bytes);
                    }
                    let archive_offset = self.block_end - available as u64;
                    self.sink.write_file(&active.path, bytes, archive_offset)?;
                    active.remaining -= length as u64;
                    *start += length;
                    if active.remaining > 0 {
                        return Ok(());
                    }
                }
                let active = self.active.take().expect("active file");
                let digest = hex(&active.hash.finalize());
                self.entries.push(ParsedEntry {
                    path: active.path.clone(),
                    directory: false,
                    mode: active.mode,
                    byte_size: active.size,
                    sha256: digest.clone(),
                    captured: active.captured,
                });
                self.sink.end_file(&active.path, active.size, &digest)?;
                self.padding = (TAR_BLOCK_SIZE - (active.size % TAR_BLOCK_SIZE as u64) as usize)
                    % TAR_BLOCK_SIZE;
            }
            if self.padding > 0 {
                if self.buffer.len() - *start < self.padding {
                    return Ok(());
                }
                if !is_zero(&self.buffer[*start..*start + self.padding]) {
                    return Err(header("USTAR file padding is nonzero"));
                }
                *start += self.padding;
                self.padding = 0;
                continue;
            }
            if self.buffer.len() - *start < TAR_BLOCK_SIZE {
                return Ok(());
            }
            let block: [u8; TAR_BLOCK_SIZE] = self.buffer[*start..*start + TAR_BLOCK_SIZE]
                .try_into()
                .expect("block");
            *start += TAR_BLOCK_SIZE;
            if is_zero(&block) {
                self.zero_blocks += 1;
                if self.zero_blocks == 2 {
                    self.terminated = true;
                    if *start != self.buffer.len() {
                        return Err(header(
                            "Tar archive has data after its two-block terminator",
                        ));
                    }
                }
                continue;
            }
            if self.zero_blocks != 0 {
                return Err(header("Tar terminator contains only one zero block"));
            }
            self.start_entry(&block)?;
        }
        Ok(())
    }

    fn start_entry(&mut self, block: &[u8; TAR_BLOCK_SIZE]) -> Result<(), CodecError> {
        if self.entries.len() as u64 >= self.limits.max_entries {
            return Err(CodecError::new(
                ErrorCode::LimitEntries,
                "Archive exceeds the entry limit",
            ));
        }
        match header_checksum_is_valid(block) {
            Err("form") => return Err(header("Checksum is not in canonical V1 form")),
            Err(_) => return Err(header("USTAR header checksum mismatch")),
            Ok(()) => {}
        }
        if block[257..263] != *b"ustar\0" {
            return Err(header("USTAR magic is not in canonical V1 form"));
        }
        if block[263..265] != *b"00" {
            return Err(header("USTAR version is not in canonical V1 form"));
        }
        if !is_zero(&block[500..]) {
            return Err(header("USTAR unused header tail is not zero"));
        }
        let name = fixed_string(&block[0..100], "name")?;
        let prefix = fixed_string(&block[345..500], "prefix")?;
        let archive_path = if prefix.is_empty() {
            name.to_owned()
        } else {
            format!("{prefix}/{name}")
        };
        let type_flag = block[156];
        let size = octal(&block[124..136], "size")?;
        let mode = octal(&block[100..108], "mode")?;
        let metadata = [
            octal(&block[108..116], "uid")?,
            octal(&block[116..124], "gid")?,
            octal(&block[136..148], "mtime")?,
            octal(&block[329..337], "device major")?,
            octal(&block[337..345], "device minor")?,
        ];
        let uname = fixed_string(&block[265..297], "uname")?;
        let gname = fixed_string(&block[297..329], "gname")?;
        let link_target = fixed_string(&block[157..257], "link name")?;
        if metadata.iter().any(|value| *value != 0) || !uname.is_empty() || !gname.is_empty() {
            return Err(header("Archive entry has host-dependent USTAR metadata"));
        }
        if size > self.limits.max_entry_bytes {
            return Err(CodecError::new(
                ErrorCode::LimitEntrySize,
                "Archive entry exceeds the byte limit",
            ));
        }
        self.declared_entry_bytes += size;
        if self.declared_entry_bytes > self.limits.max_decompressed_bytes {
            return Err(CodecError::new(
                ErrorCode::LimitDecompressedTotal,
                "Archive entries exceed the decompressed-byte limit",
            ));
        }
        match type_flag {
            b'1' | b'2' => {
                return Err(CodecError::new(
                    ErrorCode::LinkEntry,
                    "Archive links are forbidden",
                ));
            }
            b'3' | b'4' | b'6' => {
                return Err(CodecError::new(
                    ErrorCode::DeviceEntry,
                    "Archive device and FIFO entries are forbidden",
                ));
            }
            b'0' | b'5' => {}
            _ => {
                return Err(CodecError::new(
                    ErrorCode::UnsupportedEntry,
                    "Archive entry type is forbidden",
                ));
            }
        }
        if !link_target.is_empty() {
            return Err(header("Non-link archive entry has a link target"));
        }
        if archive_path != ARCHIVE_ROOT && !archive_path.starts_with(ARCHIVE_ROOT) {
            return Err(CodecError::new(
                ErrorCode::ArchiveRoot,
                format!("Archive entry is outside {ARCHIVE_ROOT}"),
            ));
        }
        let (split_name, split_prefix) = split_ustar_path(&archive_path).ok_or_else(|| {
            CodecError::new(
                ErrorCode::LimitPathSize,
                "Archive path is not representable by the V1 USTAR profile",
            )
        })?;
        if split_name != name || split_prefix != prefix {
            return Err(header(
                "Archive path does not use its canonical USTAR split",
            ));
        }
        let directory = type_flag == b'5';
        if directory && !archive_path.ends_with('/') {
            return Err(header("Directory entry lacks a trailing slash"));
        }
        if directory && (size != 0 || mode != 0o755) {
            return Err(header("Directory entry is not normalized"));
        }
        if !directory && mode != 0o644 && mode != 0o755 {
            return Err(header("Regular-file mode is not normalized"));
        }
        if let Some(previous) = &self.previous_archive_path
            && compare_portable_paths(previous, &archive_path).is_gt()
        {
            return Err(header("Tar entries are not in lexical order"));
        }
        self.previous_archive_path = Some(archive_path.clone());
        let with_slash = if archive_path == ARCHIVE_ROOT {
            ""
        } else {
            &archive_path[ARCHIVE_ROOT.len()..]
        };
        let relative = if directory {
            with_slash.strip_suffix('/').unwrap_or(with_slash)
        } else {
            with_slash
        };
        if !relative.is_empty() {
            let normalized = normalize_package_path(relative)?;
            if normalized != relative {
                return Err(CodecError::new(
                    ErrorCode::NonNormalizedPath,
                    "Archive path is not in canonical NFC/slash form",
                ));
            }
        }
        if relative
            .split('/')
            .filter(|segment| !segment.is_empty())
            .count() as u64
            > self.limits.max_path_depth
        {
            return Err(CodecError::new(
                ErrorCode::LimitDepth,
                "Archive path exceeds the depth limit",
            ));
        }
        if relative.len() as u64 > self.limits.max_path_bytes {
            return Err(CodecError::new(
                ErrorCode::LimitPathSize,
                "Archive path exceeds the byte limit",
            ));
        }
        let path = if relative.is_empty() {
            ".".to_owned()
        } else {
            relative.to_owned()
        };
        self.paths.add(
            &path,
            if directory {
                PathKind::Directory
            } else {
                PathKind::File
            },
        )?;
        if directory {
            self.entries.push(ParsedEntry {
                path: path.clone(),
                directory: true,
                mode: mode as u32,
                byte_size: 0,
                sha256: hex(&Sha256::digest([])),
                captured: None,
            });
            return self.sink.directory(&path);
        }
        let mode = mode as u32;
        self.sink.start_file(&path, mode)?;
        self.active = Some(ActiveFile {
            captured: (path == GENERATED_MANIFEST_PATH).then(Vec::new),
            path,
            mode,
            size,
            hash: Sha256::new(),
            remaining: size,
        });
        Ok(())
    }

    fn finish(self) -> Result<Vec<ParsedEntry>, CodecError> {
        if self.active.is_some() || self.padding != 0 || !self.terminated || !self.buffer.is_empty()
        {
            return Err(header(
                "Tar archive is truncated or lacks its exact terminator",
            ));
        }
        assert_no_portable_path_conflicts(
            &self
                .entries
                .iter()
                .map(|entry| PortablePathRecord {
                    path: entry.path.clone(),
                    kind: if entry.directory {
                        PathKind::Directory
                    } else {
                        PathKind::File
                    },
                })
                .collect::<Vec<_>>(),
        )?;
        Ok(self.entries)
    }
}

fn collect_expected_directories<'a>(paths: impl Iterator<Item = &'a str>) -> HashSet<String> {
    let mut directories = HashSet::from([".".to_owned()]);
    for path in paths {
        for (index, _) in path.match_indices('/') {
            directories.insert(path[..index].to_owned());
        }
    }
    directories
}

struct Closure {
    manifest: PackageManifest,
    manifest_sha256: String,
    files: Vec<ValidatedFile>,
}

fn integrity(message: &str) -> CodecError {
    CodecError::new(ErrorCode::ManifestIntegrity, message)
}

fn validate_manifest_closure(entries: &[ParsedEntry]) -> Result<Closure, CodecError> {
    let manifest_entry = entries
        .iter()
        .find(|entry| !entry.directory && entry.path == GENERATED_MANIFEST_PATH);
    let Some((manifest_entry, captured)) =
        manifest_entry.and_then(|entry| entry.captured.as_ref().map(|captured| (entry, captured)))
    else {
        return Err(CodecError::new(
            ErrorCode::MissingManifest,
            format!("Archive lacks {GENERATED_MANIFEST_ARCHIVE_PATH}"),
        ));
    };
    let manifest = decode_canonical_package_manifest(captured)?;
    if manifest_entry.mode != 0o644 || *captured != encode_canonical_package_manifest(&manifest) {
        return Err(integrity(
            "Generated manifest bytes or mode are not canonical",
        ));
    }
    let files: HashMap<&str, &ParsedEntry> = entries
        .iter()
        .filter(|entry| !entry.directory)
        .map(|entry| (entry.path.as_str(), entry))
        .collect();
    let mut expected_paths: HashSet<&str> = HashSet::from([GENERATED_MANIFEST_PATH]);
    let mut validated = Vec::with_capacity(manifest.files.len());
    let mut previous: Option<&str> = None;
    for record in &manifest.files {
        if record.unpaired_surrogate_path.is_some() {
            return Err(CodecError::from(crate::error::FixtureError::new(
                ErrorCode::InvalidUtf8,
                "Package path contains an unpaired UTF-16 surrogate",
            )));
        }
        let normalized = normalize_package_path(&record.path)?;
        if normalized != record.path
            || previous
                .is_some_and(|previous| compare_portable_paths(previous, &record.path).is_ge())
        {
            return Err(integrity("Manifest files are not uniquely sorted"));
        }
        let expected_mode = if record.executable { 0o755 } else { 0o644 };
        let matches = files.get(record.path.as_str()).is_some_and(|entry| {
            entry.byte_size == record.byte_size
                && entry.sha256 == record.sha256
                && entry.mode == expected_mode
        });
        if !matches {
            return Err(integrity(
                "Manifest file integrity does not match the archive",
            ));
        }
        expected_paths.insert(&record.path);
        validated.push(ValidatedFile {
            file: record.clone(),
            mode: expected_mode,
        });
        previous = Some(&record.path);
    }
    if files.keys().any(|path| !expected_paths.contains(path)) {
        return Err(integrity("Archive contains an unmanifested file"));
    }
    let expected_directories = collect_expected_directories(expected_paths.iter().copied());
    let actual: Vec<&ParsedEntry> = entries.iter().filter(|entry| entry.directory).collect();
    if actual.len() != expected_directories.len()
        || actual
            .iter()
            .any(|entry| !expected_directories.contains(&entry.path))
    {
        return Err(integrity("Archive directory closure is not canonical"));
    }
    Ok(Closure {
        manifest_sha256: manifest_entry.sha256.clone(),
        manifest,
        files: validated,
    })
}

fn reject_profile_after_bounds<I: Iterator<Item = SourceChunk>>(
    reader: &mut BoundedReader<I>,
    limits: &CodecLimits,
    message: &str,
) -> CodecError {
    let tail = match reader.drain_and_tail() {
        Ok(tail) => tail,
        Err(error) => return error,
    };
    if reader.total >= 18 && tail.len() == 8 {
        let declared = u32::from_le_bytes([tail[4], tail[5], tail[6], tail[7]]);
        if u64::from(declared) > limits.max_decompressed_bytes {
            return CodecError::new(
                ErrorCode::LimitDecompressedTotal,
                "Gzip ISIZE exceeds the decompressed-byte limit",
            );
        }
        if f64::from(declared) / reader.total as f64 > limits.max_compression_ratio {
            return CodecError::new(
                ErrorCode::LimitCompressionRatio,
                "Package archive exceeds the compression-ratio limit",
            );
        }
    }
    CodecError::new(ErrorCode::GzipProfile, message)
}

/// `validatePackageArchiveStream`: validate an archive from chunks, feeding validated bytes to `sink`.
pub fn validate_package_archive_stream<I, S>(
    source: I,
    overrides: &CodecLimitOverrides,
    sink: &mut S,
) -> Result<ValidatedArchive, CodecError>
where
    I: IntoIterator<Item = SourceChunk>,
    S: ArchiveSink + ?Sized,
{
    let limits = normalize_codec_limits(overrides)?;
    let mut reader = BoundedReader {
        source: source.into_iter(),
        limit: limits.max_compressed_bytes,
        hash: Sha256::new(),
        queue: std::collections::VecDeque::new(),
        queue_offset: 0,
        queue_bytes: 0,
        done: false,
        total: 0,
        tail: Vec::new(),
    };
    let mut parser = StreamingTarParser {
        limits,
        sink,
        buffer: Vec::new(),
        entries: Vec::new(),
        paths: PortablePathConflictTracker::new(),
        block_end: 0,
        active: None,
        padding: 0,
        zero_blocks: 0,
        terminated: false,
        previous_archive_path: None,
        declared_entry_bytes: 0,
    };
    let gzip_header = reader.read_exact(GZIP_HEADER.len(), "Gzip header")?;
    if gzip_header != GZIP_HEADER {
        return Err(reject_profile_after_bounds(
            &mut reader,
            &limits,
            "Gzip member does not use the V1 fixed header",
        ));
    }
    let mut decompressed: u64 = 0;
    let mut crc: u32 = 0xffff_ffff;
    let mut last = false;
    let mut archive_offset = GZIP_HEADER.len() as u64;
    while !last {
        let block_header = reader.read_exact(5, "Stored DEFLATE block header")?;
        if block_header[0] > 1 {
            return Err(reject_profile_after_bounds(
                &mut reader,
                &limits,
                "Gzip member does not use byte-aligned stored DEFLATE blocks",
            ));
        }
        last = block_header[0] == 1;
        let length = u16::from_le_bytes([block_header[1], block_header[2]]);
        let complement = u16::from_le_bytes([block_header[3], block_header[4]]);
        if !length != complement {
            return Err(CodecError::new(
                ErrorCode::GzipProfile,
                "Stored DEFLATE length complement is invalid",
            ));
        }
        let bytes = reader.read_exact(usize::from(length), "Stored DEFLATE block")?;
        decompressed += bytes.len() as u64;
        if decompressed > limits.max_decompressed_bytes {
            return Err(CodecError::new(
                ErrorCode::LimitDecompressedTotal,
                "Package archive exceeds the decompressed-byte limit",
            ));
        }
        crc = update_crc32(crc, &bytes);
        parser.write(&bytes, archive_offset + 5)?;
        archive_offset += 5 + bytes.len() as u64;
    }
    let footer = reader.read_exact(8, "Gzip footer")?;
    let archive_sha256 = reader.finish()?;
    let expected_crc = u32::from_le_bytes([footer[0], footer[1], footer[2], footer[3]]);
    let expected_size = u32::from_le_bytes([footer[4], footer[5], footer[6], footer[7]]);
    if u64::from(expected_size) > limits.max_decompressed_bytes {
        return Err(CodecError::new(
            ErrorCode::LimitDecompressedTotal,
            "Gzip ISIZE exceeds the decompressed-byte limit",
        ));
    }
    let total = reader.total as f64;
    if f64::from(expected_size) / total > limits.max_compression_ratio
        || decompressed as f64 / total > limits.max_compression_ratio
    {
        return Err(CodecError::new(
            ErrorCode::LimitCompressionRatio,
            "Package archive exceeds the compression-ratio limit",
        ));
    }
    if crc ^ 0xffff_ffff != expected_crc {
        return Err(CodecError::new(
            ErrorCode::GzipProfile,
            "Gzip CRC-32 does not match decompressed bytes",
        ));
    }
    if decompressed as u32 != expected_size {
        return Err(CodecError::new(
            ErrorCode::GzipProfile,
            "Gzip ISIZE does not match decompressed bytes",
        ));
    }
    let entries = parser.finish()?;
    let closure = validate_manifest_closure(&entries)?;
    Ok(ValidatedArchive {
        archive_sha256,
        manifest_sha256: closure.manifest_sha256,
        compressed_bytes: reader.total,
        decompressed_bytes: decompressed,
        manifest: closure.manifest,
        files: closure.files,
    })
}

/// `validatePackageArchive` of archive bytes (one chunk).
pub fn validate_package_archive(
    archive: &[u8],
    overrides: &CodecLimitOverrides,
) -> Result<ValidatedArchive, CodecError> {
    validate_package_archive_stream(
        std::iter::once(Ok(archive.to_vec())),
        overrides,
        &mut NoSink,
    )
}

/// Chunks of a reader, `chunk_size` bytes at a time (Node's file streams use 64 KiB).
pub fn read_chunks<R: std::io::Read>(
    mut reader: R,
    chunk_size: usize,
) -> impl Iterator<Item = SourceChunk> {
    let mut done = false;
    std::iter::from_fn(move || {
        if done {
            return None;
        }
        let mut buffer = vec![0u8; chunk_size];
        loop {
            match reader.read(&mut buffer) {
                Ok(0) => {
                    done = true;
                    return None;
                }
                Ok(read) => {
                    buffer.truncate(read);
                    return Some(Ok(buffer));
                }
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(error) => {
                    done = true;
                    return Some(Err(error.to_string()));
                }
            }
        }
    })
}
