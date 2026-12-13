//! `reference-fixture.ts`: the deterministic V1 encoder (strict USTAR inside one gzip member of stored DEFLATE
//! blocks, both written by hand as the TypeScript does, with no compression library), the in-memory oracle validator,
//! and the builder of intentionally invalid archives for tests.

use std::collections::{BTreeSet, HashMap, HashSet};

use crate::contract::{
    ARCHIVE_ROOT, GENERATED_MANIFEST_ARCHIVE_PATH, GENERATED_MANIFEST_PATH, PathKind,
    PortablePathRecord, REFERENCE_EXTRACTION_LIMITS, ReferenceExtractionLimits, TAR_BLOCK_SIZE,
    assert_no_portable_path_conflicts, compare_portable_paths, normalize_package_path,
};
use crate::error::{ErrorCode, FixtureError};
use crate::ignore::{IgnoreFilename, PackageIgnorePolicy};
use crate::manifest::{
    ManifestFile, PackageManifest, ResolvedDependency, ToolRequirement, Toolchain,
    assert_manifest_semantics, compare_dependencies, decode_canonical_package_manifest,
    encode_canonical_package_manifest, is_sha256_hex, sha256_hex,
};

/// `ReferenceFileKind`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum FileKind {
    #[default]
    File,
    Symlink,
    Hardlink,
    Device,
}

/// `ReferenceFixtureFile`.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct FixtureFile {
    pub path: String,
    pub bytes: Vec<u8>,
    pub executable: bool,
    pub kind: FileKind,
}

/// `ReferencePackageInput`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PackageInput {
    pub canonical_iri: String,
    pub version: String,
    pub dependencies: Vec<ResolvedDependency>,
    pub validator: ToolRequirement,
    pub reasoner: ToolRequirement,
    pub files: Vec<FixtureFile>,
}

/// `ReferencePackageFixture`.
#[derive(Clone, Debug)]
pub struct ReferencePackage {
    pub archive_bytes: Vec<u8>,
    pub archive_sha256: String,
    pub manifest: PackageManifest,
    pub manifest_bytes: Vec<u8>,
    pub manifest_sha256: String,
    pub selected_ignore_file: Option<IgnoreFilename>,
}

/// `ValidatedReferenceArchive`.
#[derive(Clone, Debug)]
pub struct ValidatedReferenceArchive {
    pub archive_sha256: String,
    pub manifest: PackageManifest,
    pub files: Vec<ManifestFile>,
}

struct NormalizedFile {
    path: String,
    bytes: Vec<u8>,
    executable: bool,
}

fn record(path: &str, kind: PathKind) -> PortablePathRecord {
    PortablePathRecord {
        path: path.to_owned(),
        kind,
    }
}

fn normalize_fixture_files(
    files: &[FixtureFile],
) -> Result<(Vec<NormalizedFile>, Option<IgnoreFilename>), FixtureError> {
    assert_no_portable_path_conflicts(
        &files
            .iter()
            .map(|file| record(&file.path.replace('\\', "/"), PathKind::File))
            .collect::<Vec<_>>(),
    )?;
    let mut normalized = Vec::with_capacity(files.len());
    for file in files {
        normalized.push((file, normalize_package_path(&file.path)?));
    }
    assert_no_portable_path_conflicts(
        &normalized
            .iter()
            .map(|(_, path)| record(path, PathKind::File))
            .collect::<Vec<_>>(),
    )?;
    let by_path: HashMap<&str, &FixtureFile> = normalized
        .iter()
        .map(|(file, path)| (path.as_str(), *file))
        .collect();
    let policy = PackageIgnorePolicy::new(
        by_path
            .get(".erdenignore")
            .map(|file| file.bytes.as_slice()),
        by_path.get(".gitignore").map(|file| file.bytes.as_slice()),
    )?;
    let mut selected = Vec::new();
    for (file, path) in &normalized {
        if file.kind != FileKind::File {
            let code = if file.kind == FileKind::Device {
                ErrorCode::DeviceEntry
            } else {
                ErrorCode::LinkEntry
            };
            return Err(FixtureError::new(
                code,
                format!("V1 packages contain regular files only: {path}"),
            ));
        }
        if path == GENERATED_MANIFEST_PATH {
            return Err(FixtureError::new(
                ErrorCode::GeneratedPath,
                format!(
                    "{GENERATED_MANIFEST_PATH} is generated and cannot be supplied by a project"
                ),
            ));
        }
        if policy.is_always_excluded(path) || policy.is_ignored(path) {
            continue;
        }
        selected.push(NormalizedFile {
            path: path.clone(),
            bytes: file.bytes.clone(),
            executable: file.executable,
        });
    }
    selected.sort_by(|left, right| compare_portable_paths(&left.path, &right.path));
    Ok((selected, policy.selected_ignore_file))
}

/// `collectDirectories`: `package/` and every parent of an archive path, each with a trailing slash, sorted.
fn collect_directories<'a>(file_paths: impl Iterator<Item = &'a str>) -> Vec<String> {
    let mut directories: BTreeSet<Vec<u8>> = BTreeSet::new();
    directories.insert(ARCHIVE_ROOT.as_bytes().to_vec());
    for archive_path in file_paths {
        for (index, _) in archive_path.match_indices('/') {
            directories.insert(format!("{}/", &archive_path[..index]).into_bytes());
        }
    }
    directories
        .into_iter()
        .map(|bytes| String::from_utf8(bytes).expect("UTF-8"))
        .collect()
}

fn write_bytes(
    target: &mut [u8],
    offset: usize,
    width: usize,
    value: &[u8],
    label: &str,
) -> Result<(), FixtureError> {
    if value.len() > width {
        return Err(FixtureError::new(
            ErrorCode::InvalidHeader,
            format!("{label} does not fit its USTAR field"),
        ));
    }
    target[offset..offset + value.len()].copy_from_slice(value);
    Ok(())
}

fn write_octal(
    target: &mut [u8],
    offset: usize,
    width: usize,
    value: u64,
    label: &str,
) -> Result<(), FixtureError> {
    if value > 9_007_199_254_740_991 {
        return Err(FixtureError::new(
            ErrorCode::InvalidHeader,
            format!("{label} must be a non-negative safe integer"),
        ));
    }
    let digits = format!("{value:0>width$o}", width = width - 1);
    if digits.len() != width - 1 {
        return Err(FixtureError::new(
            ErrorCode::InvalidHeader,
            format!("{label} does not fit its USTAR field"),
        ));
    }
    write_bytes(target, offset, width - 1, digits.as_bytes(), label)?;
    target[offset + width - 1] = 0;
    Ok(())
}

/// `splitUstarPath`: the one canonical name/prefix split, or `None` when the path has none.
pub(crate) fn split_ustar_path(path: &str) -> Option<(String, String)> {
    if path.len() <= 100 {
        return Some((path.to_owned(), String::new()));
    }
    let trailing = if path.ends_with('/') { "/" } else { "" };
    let body = if trailing.is_empty() {
        path
    } else {
        &path[..path.len() - 1]
    };
    let mut search_end = body.len();
    while let Some(index) = body[..search_end].rfind('/') {
        if index == 0 {
            break;
        }
        let prefix = &body[..index];
        let name = format!("{}{trailing}", &body[index + 1..]);
        if prefix.len() <= 155 && name.len() <= 100 {
            return Some((name, prefix.to_owned()));
        }
        search_end = index;
    }
    None
}

/// `encodeTarHeader`.
pub fn encode_tar_header(
    path: &str,
    type_flag: &str,
    size: u64,
    mode: u64,
    link_target: &str,
) -> Result<[u8; TAR_BLOCK_SIZE], FixtureError> {
    let mut header = [0u8; TAR_BLOCK_SIZE];
    let (name, prefix) = split_ustar_path(path).ok_or_else(|| {
        FixtureError::new(
            ErrorCode::LimitPathSize,
            format!("Path is not representable by the V1 USTAR profile: {path}"),
        )
    })?;
    write_bytes(&mut header, 0, 100, name.as_bytes(), "name")?;
    write_octal(&mut header, 100, 8, mode, "mode")?;
    write_octal(&mut header, 108, 8, 0, "uid")?;
    write_octal(&mut header, 116, 8, 0, "gid")?;
    write_octal(&mut header, 124, 12, size, "size")?;
    write_octal(&mut header, 136, 12, 0, "mtime")?;
    header[148..156].fill(0x20);
    write_bytes(&mut header, 156, 1, type_flag.as_bytes(), "type flag")?;
    write_bytes(&mut header, 157, 100, link_target.as_bytes(), "link target")?;
    write_bytes(&mut header, 257, 6, b"ustar\0", "magic")?;
    write_bytes(&mut header, 263, 2, b"00", "version")?;
    write_octal(&mut header, 329, 8, 0, "device major")?;
    write_octal(&mut header, 337, 8, 0, "device minor")?;
    write_bytes(&mut header, 345, 155, prefix.as_bytes(), "prefix")?;
    let checksum: u64 = header.iter().map(|byte| u64::from(*byte)).sum();
    write_bytes(
        &mut header,
        148,
        6,
        format!("{checksum:0>6o}").as_bytes(),
        "checksum",
    )?;
    header[154] = 0;
    header[155] = 0x20;
    Ok(header)
}

pub(crate) fn padding_for(size: usize) -> usize {
    (TAR_BLOCK_SIZE - (size % TAR_BLOCK_SIZE)) % TAR_BLOCK_SIZE
}

struct TarEntry<'a> {
    path: String,
    directory: bool,
    bytes: &'a [u8],
    mode: u64,
}

fn encode_tar(entries: &[TarEntry<'_>]) -> Result<Vec<u8>, FixtureError> {
    let mut out = Vec::new();
    for entry in entries {
        let type_flag = if entry.directory { "5" } else { "0" };
        out.extend_from_slice(&encode_tar_header(
            &entry.path,
            type_flag,
            entry.bytes.len() as u64,
            entry.mode,
            "",
        )?);
        if !entry.directory {
            out.extend_from_slice(entry.bytes);
            out.resize(out.len() + padding_for(entry.bytes.len()), 0);
        }
    }
    out.resize(out.len() + 2 * TAR_BLOCK_SIZE, 0);
    Ok(out)
}

const CRC32_TABLE: [u32; 256] = {
    let mut table = [0u32; 256];
    let mut index = 0;
    while index < 256 {
        let mut value = index as u32;
        let mut bit = 0;
        while bit < 8 {
            value = if value & 1 == 1 {
                0xedb8_8320 ^ (value >> 1)
            } else {
                value >> 1
            };
            bit += 1;
        }
        table[index] = value;
        index += 1;
    }
    table
};

/// The running CRC-32 register (start at `0xffff_ffff`, finish with `^ 0xffff_ffff`).
pub(crate) fn update_crc32(mut value: u32, bytes: &[u8]) -> u32 {
    for byte in bytes {
        value = CRC32_TABLE[((value ^ u32::from(*byte)) & 0xff) as usize] ^ (value >> 8);
    }
    value
}

pub fn crc32(bytes: &[u8]) -> u32 {
    update_crc32(0xffff_ffff, bytes) ^ 0xffff_ffff
}

pub(crate) const GZIP_HEADER: [u8; 10] = [0x1f, 0x8b, 0x08, 0x00, 0, 0, 0, 0, 0x00, 0xff];

/// `gzipReferenceBytes`: an RFC 1952 member with the fixed header and RFC 1951 stored blocks of at most 65535 bytes.
pub fn gzip_reference_bytes(bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(bytes.len() + bytes.len() / 65535 * 5 + 23);
    out.extend_from_slice(&GZIP_HEADER);
    if bytes.is_empty() {
        out.extend_from_slice(&[1, 0, 0, 0xff, 0xff]);
    }
    let mut offset = 0;
    while offset < bytes.len() {
        let length = (bytes.len() - offset).min(65535);
        let last = u8::from(offset + length == bytes.len());
        let complement = !(length as u16);
        out.push(last);
        out.extend_from_slice(&(length as u16).to_le_bytes());
        out.extend_from_slice(&complement.to_le_bytes());
        out.extend_from_slice(&bytes[offset..offset + length]);
        offset += length;
    }
    out.extend_from_slice(&crc32(bytes).to_le_bytes());
    out.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
    out
}

fn build_manifest(input: &PackageInput, files: &[NormalizedFile]) -> PackageManifest {
    let mut dependencies = input.dependencies.clone();
    dependencies.sort_by(compare_dependencies);
    PackageManifest {
        canonical_iri: input.canonical_iri.clone(),
        version: input.version.clone(),
        dependencies,
        toolchain: Toolchain {
            validator: input.validator.clone(),
            reasoner: input.reasoner.clone(),
        },
        files: files
            .iter()
            .map(|file| ManifestFile {
                path: file.path.clone(),
                byte_size: file.bytes.len() as u64,
                sha256: sha256_hex(&file.bytes),
                executable: file.executable,
                unpaired_surrogate_path: None,
            })
            .collect(),
    }
}

/// `encodeReferencePackageFixture`: the deterministic V1 archive of logical files.
pub fn encode_reference_package_fixture(
    input: &PackageInput,
) -> Result<ReferencePackage, FixtureError> {
    let (files, selected_ignore_file) = normalize_fixture_files(&input.files)?;
    let manifest = build_manifest(input, &files);
    assert_manifest_semantics(&manifest)?;
    let manifest_bytes = encode_canonical_package_manifest(&manifest);
    let mut file_entries: Vec<TarEntry<'_>> = files
        .iter()
        .map(|file| TarEntry {
            path: format!("{ARCHIVE_ROOT}{}", file.path),
            directory: false,
            bytes: &file.bytes,
            mode: if file.executable { 0o755 } else { 0o644 },
        })
        .collect();
    file_entries.push(TarEntry {
        path: GENERATED_MANIFEST_ARCHIVE_PATH.to_owned(),
        directory: false,
        bytes: &manifest_bytes,
        mode: 0o644,
    });
    let directories = collect_directories(file_entries.iter().map(|entry| entry.path.as_str()));
    let oversized = file_entries
        .iter()
        .find(|entry| entry.bytes.len() as u64 > REFERENCE_EXTRACTION_LIMITS.max_entry_bytes)
        .map(|entry| entry.path.clone());
    let mut entries: Vec<TarEntry<'_>> = directories
        .into_iter()
        .map(|path| TarEntry {
            path,
            directory: true,
            bytes: &[],
            mode: 0o755,
        })
        .collect();
    entries.extend(file_entries);
    entries.sort_by(|left, right| compare_portable_paths(&left.path, &right.path));
    assert_no_portable_path_conflicts(
        &entries
            .iter()
            .map(|entry| {
                let path = entry.path.strip_suffix('/').unwrap_or(&entry.path);
                record(
                    path,
                    if entry.directory {
                        PathKind::Directory
                    } else {
                        PathKind::File
                    },
                )
            })
            .collect::<Vec<_>>(),
    )?;
    if entries.len() as u64 > REFERENCE_EXTRACTION_LIMITS.max_entries {
        return Err(FixtureError::new(
            ErrorCode::LimitEntries,
            "Reference package exceeds the V1 entry limit",
        ));
    }
    if let Some(path) = oversized {
        return Err(FixtureError::new(
            ErrorCode::LimitEntrySize,
            format!("{path} exceeds the V1 entry-size limit"),
        ));
    }
    let tar_bytes = encode_tar(&entries)?;
    if tar_bytes.len() as u64 > REFERENCE_EXTRACTION_LIMITS.max_decompressed_bytes {
        return Err(FixtureError::new(
            ErrorCode::LimitDecompressedTotal,
            "Reference package exceeds the V1 decompressed-total limit",
        ));
    }
    let archive_bytes = gzip_reference_bytes(&tar_bytes);
    validate_reference_archive_fixture(&archive_bytes, &REFERENCE_EXTRACTION_LIMITS)?;
    Ok(ReferencePackage {
        archive_sha256: sha256_hex(&archive_bytes),
        archive_bytes,
        manifest,
        manifest_sha256: sha256_hex(&manifest_bytes),
        manifest_bytes,
        selected_ignore_file,
    })
}

fn is_zero(bytes: &[u8]) -> bool {
    bytes.iter().all(|byte| *byte == 0)
}

/// `decodeFixedString`: text up to the first NUL, with only NULs after it, as strict UTF-8.
pub(crate) fn decode_fixed_string(bytes: &[u8]) -> Result<&str, ErrorCode> {
    let end = bytes.iter().position(|byte| *byte == 0);
    if let Some(end) = end
        && !is_zero(&bytes[end..])
    {
        return Err(ErrorCode::InvalidHeader);
    }
    std::str::from_utf8(&bytes[..end.unwrap_or(bytes.len())]).map_err(|_| ErrorCode::InvalidUtf8)
}

/// `readCanonicalOctal`: zero-padded octal digits ending in one NUL.
pub(crate) fn read_canonical_octal(bytes: &[u8]) -> Option<u64> {
    let (last, digits) = bytes.split_last()?;
    if bytes.len() < 2 || *last != 0 || !digits.iter().all(|byte| (b'0'..=b'7').contains(byte)) {
        return None;
    }
    let mut value: u64 = 0;
    for digit in digits {
        value = value.checked_mul(8)?.checked_add(u64::from(digit - b'0'))?;
    }
    (value <= 9_007_199_254_740_991).then_some(value)
}

/// `assertHeaderChecksum`.
pub(crate) fn header_checksum_is_valid(header: &[u8]) -> Result<(), &'static str> {
    let field = &header[148..156];
    if field[6] != 0
        || field[7] != 0x20
        || !field[..6].iter().all(|byte| (b'0'..=b'7').contains(byte))
    {
        return Err("form");
    }
    let expected = field[..6]
        .iter()
        .fold(0u64, |value, digit| value * 8 + u64::from(digit - b'0'));
    let actual: u64 = header
        .iter()
        .enumerate()
        .map(|(index, byte)| {
            if (148..156).contains(&index) {
                0x20
            } else {
                u64::from(*byte)
            }
        })
        .sum();
    if actual != expected {
        return Err("mismatch");
    }
    Ok(())
}

struct ParsedTarFile {
    path: String,
    directory: bool,
    bytes: Vec<u8>,
    mode: u64,
}

fn header_error(message: impl Into<String>) -> FixtureError {
    FixtureError::new(ErrorCode::InvalidHeader, message)
}

fn fixed_string<'a>(bytes: &'a [u8], label: &str) -> Result<&'a str, FixtureError> {
    decode_fixed_string(bytes).map_err(|code| match code {
        ErrorCode::InvalidHeader => {
            header_error(format!("{label} has hidden bytes after its first NUL"))
        }
        _ => FixtureError::new(
            ErrorCode::InvalidUtf8,
            format!("{label} contains invalid UTF-8"),
        ),
    })
}

fn octal(bytes: &[u8], label: &str) -> Result<u64, FixtureError> {
    let valid_form = bytes.len() >= 2
        && bytes[bytes.len() - 1] == 0
        && bytes[..bytes.len() - 1]
            .iter()
            .all(|byte| (b'0'..=b'7').contains(byte));
    if !valid_form {
        return Err(header_error(format!(
            "{label} is not zero-padded canonical octal"
        )));
    }
    read_canonical_octal(bytes)
        .ok_or_else(|| header_error(format!("{label} is outside the safe integer range")))
}

fn parse_tar(
    tar: &[u8],
    limits: &ReferenceExtractionLimits,
) -> Result<Vec<ParsedTarFile>, FixtureError> {
    let mut entries: Vec<ParsedTarFile> = Vec::new();
    let mut offset = 0;
    let mut total: u64 = 0;
    let mut saw_end = false;
    let mut previous: Option<String> = None;
    while offset + TAR_BLOCK_SIZE <= tar.len() {
        let header = &tar[offset..offset + TAR_BLOCK_SIZE];
        if is_zero(header) {
            let second =
                &tar[offset + TAR_BLOCK_SIZE..(offset + 2 * TAR_BLOCK_SIZE).min(tar.len())];
            if second.len() != TAR_BLOCK_SIZE || !is_zero(second) {
                return Err(header_error("Tar terminator must contain two zero blocks"));
            }
            if offset + 2 * TAR_BLOCK_SIZE != tar.len() {
                return Err(header_error(
                    "Tar archive has data after its two-block terminator",
                ));
            }
            saw_end = true;
            break;
        }
        if entries.len() as u64 >= limits.max_entries {
            return Err(FixtureError::new(
                ErrorCode::LimitEntries,
                format!("Archive exceeds {} entries", limits.max_entries),
            ));
        }
        match header_checksum_is_valid(header) {
            Err("form") => {
                return Err(header_error(
                    "Checksum is not six octal digits followed by NUL and space",
                ));
            }
            Err(_) => return Err(header_error("USTAR header checksum mismatch")),
            Ok(()) => {}
        }
        if header[257..263] != *b"ustar\0" {
            return Err(header_error(
                "USTAR magic is not in the canonical V1 USTAR form",
            ));
        }
        if header[263..265] != *b"00" {
            return Err(header_error(
                "USTAR version is not in the canonical V1 USTAR form",
            ));
        }
        if !is_zero(&header[500..]) {
            return Err(header_error("USTAR unused header tail is not zero"));
        }
        let name = fixed_string(&header[0..100], "name")?;
        let prefix = fixed_string(&header[345..500], "prefix")?;
        let archive_path = if prefix.is_empty() {
            name.to_owned()
        } else {
            format!("{prefix}/{name}")
        };
        let type_flag = header[156];
        let size = octal(&header[124..136], "size")?;
        let mode = octal(&header[100..108], "mode")?;
        let uid = octal(&header[108..116], "uid")?;
        let gid = octal(&header[116..124], "gid")?;
        let mtime = octal(&header[136..148], "mtime")?;
        let major = octal(&header[329..337], "device major")?;
        let minor = octal(&header[337..345], "device minor")?;
        let uname = fixed_string(&header[265..297], "uname")?;
        let gname = fixed_string(&header[297..329], "gname")?;
        let link_target = fixed_string(&header[157..257], "link name")?;
        if uid != 0
            || gid != 0
            || mtime != 0
            || major != 0
            || minor != 0
            || !uname.is_empty()
            || !gname.is_empty()
        {
            return Err(header_error(format!(
                "Archive entry has host-dependent USTAR metadata: {archive_path}"
            )));
        }
        if size > limits.max_entry_bytes {
            return Err(FixtureError::new(
                ErrorCode::LimitEntrySize,
                format!("{archive_path} exceeds the per-entry byte limit"),
            ));
        }
        total += size;
        if total > limits.max_decompressed_bytes {
            return Err(FixtureError::new(
                ErrorCode::LimitDecompressedTotal,
                "Archive entries exceed the decompressed-total limit",
            ));
        }
        match type_flag {
            b'1' | b'2' => {
                return Err(FixtureError::new(
                    ErrorCode::LinkEntry,
                    format!("Archive links are forbidden: {archive_path}"),
                ));
            }
            b'3' | b'4' | b'6' => {
                return Err(FixtureError::new(
                    ErrorCode::DeviceEntry,
                    format!("Archive device/FIFO entries are forbidden: {archive_path}"),
                ));
            }
            b'0' | b'5' => {}
            other => {
                return Err(FixtureError::new(
                    ErrorCode::UnsupportedEntry,
                    format!(
                        "Archive entry type {} is forbidden",
                        crate::js::json_string(&char::from(other).to_string())
                    ),
                ));
            }
        }
        if !link_target.is_empty() {
            return Err(header_error(format!(
                "Non-link archive entry has a link target: {archive_path}"
            )));
        }
        if archive_path != ARCHIVE_ROOT && !archive_path.starts_with(ARCHIVE_ROOT) {
            return Err(FixtureError::new(
                ErrorCode::ArchiveRoot,
                format!("Archive entry is outside {ARCHIVE_ROOT}: {archive_path}"),
            ));
        }
        let canonical = split_ustar_path(&archive_path).ok_or_else(|| {
            FixtureError::new(
                ErrorCode::LimitPathSize,
                format!("Path is not representable by the V1 USTAR profile: {archive_path}"),
            )
        })?;
        if canonical.0 != name || canonical.1 != prefix {
            return Err(header_error(format!(
                "Archive path does not use its canonical USTAR name/prefix split: {archive_path}"
            )));
        }
        let directory = type_flag == b'5';
        if directory && !archive_path.ends_with('/') {
            return Err(header_error(format!(
                "Directory entry lacks a trailing slash: {archive_path}"
            )));
        }
        if directory && (size != 0 || mode != 0o755) {
            return Err(header_error(format!(
                "Directory entry is not normalized: {archive_path}"
            )));
        }
        if !directory && mode != 0o644 && mode != 0o755 {
            return Err(header_error(format!(
                "Regular-file mode is not normalized: {archive_path}"
            )));
        }
        if let Some(previous) = &previous
            && compare_portable_paths(previous, &archive_path).is_gt()
        {
            return Err(header_error(format!(
                "Tar entries are not in lexical order: {archive_path}"
            )));
        }
        previous = Some(archive_path.clone());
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
                return Err(FixtureError::new(
                    ErrorCode::NonNormalizedPath,
                    format!("Archive path is not in canonical NFC/slash form: {relative}"),
                ));
            }
        }
        let depth = if relative.is_empty() {
            0
        } else {
            relative.split('/').count() as u64
        };
        if depth > limits.max_path_depth {
            return Err(FixtureError::new(
                ErrorCode::LimitDepth,
                format!("{relative} exceeds the path-depth limit"),
            ));
        }
        if relative.len() as u64 > limits.max_path_bytes {
            return Err(FixtureError::new(
                ErrorCode::LimitPathSize,
                format!("{relative} exceeds the path-byte limit"),
            ));
        }
        let data_offset = offset + TAR_BLOCK_SIZE;
        let data_end = data_offset as u64 + size;
        if data_end > tar.len() as u64 {
            return Err(header_error(format!(
                "{archive_path} extends beyond the tar body"
            )));
        }
        let data_end = data_end as usize;
        let padded_end = data_end + padding_for(size as usize);
        if padded_end > tar.len() || !is_zero(&tar[data_end..padded_end]) {
            return Err(header_error(format!(
                "{archive_path} has nonzero or truncated USTAR padding"
            )));
        }
        entries.push(ParsedTarFile {
            path: if relative.is_empty() {
                ".".to_owned()
            } else {
                relative.to_owned()
            },
            directory,
            bytes: tar[data_offset..data_end].to_vec(),
            mode,
        });
        offset = padded_end;
    }
    if !saw_end {
        return Err(header_error("Tar archive has no two-block terminator"));
    }
    assert_no_portable_path_conflicts(
        &entries
            .iter()
            .map(|entry| {
                record(
                    &entry.path,
                    if entry.directory {
                        PathKind::Directory
                    } else {
                        PathKind::File
                    },
                )
            })
            .collect::<Vec<_>>(),
    )?;
    Ok(entries)
}

fn le32(bytes: &[u8]) -> u32 {
    u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])
}

fn assert_gzip_bounds_and_profile(
    bytes: &[u8],
    limits: &ReferenceExtractionLimits,
) -> Result<u32, FixtureError> {
    let profile = |message: &str| FixtureError::new(ErrorCode::GzipProfile, message);
    if bytes.len() < 18 {
        return Err(profile("Gzip member is truncated"));
    }
    let declared = le32(&bytes[bytes.len() - 4..]);
    if u64::from(declared) > limits.max_decompressed_bytes {
        return Err(FixtureError::new(
            ErrorCode::LimitDecompressedTotal,
            "Gzip ISIZE exceeds the decompressed-total limit",
        ));
    }
    if f64::from(declared) / bytes.len() as f64 > limits.max_compression_ratio {
        return Err(FixtureError::new(
            ErrorCode::LimitCompressionRatio,
            "Gzip member exceeds the allowed expansion ratio",
        ));
    }
    if bytes[..10] != GZIP_HEADER {
        return Err(profile("Gzip member does not use the V1 fixed header"));
    }
    let mut offset = 10;
    let deflate_end = bytes.len() - 8;
    let mut last = false;
    while offset < deflate_end && !last {
        let block_header = bytes[offset];
        if block_header & 0xfe != 0 {
            return Err(profile(
                "Gzip member does not use byte-aligned stored DEFLATE blocks",
            ));
        }
        last = block_header & 1 == 1;
        if offset + 5 > deflate_end {
            return Err(profile("Stored DEFLATE block header is truncated"));
        }
        let length = u16::from_le_bytes([bytes[offset + 1], bytes[offset + 2]]);
        let complement = u16::from_le_bytes([bytes[offset + 3], bytes[offset + 4]]);
        if !length != complement {
            return Err(profile("Stored DEFLATE block length complement is invalid"));
        }
        offset += 5 + usize::from(length);
        if offset > deflate_end {
            return Err(profile(
                "Stored DEFLATE block extends beyond the gzip member",
            ));
        }
    }
    if !last || offset != deflate_end {
        return Err(profile(
            "Gzip member has trailing or incomplete DEFLATE data",
        ));
    }
    Ok(declared)
}

/// What `gunzipSync(bytes, { maxOutputLength })` yields for a member that passed the profile check: the stored
/// payloads, or `None` where zlib fails (output over the cap, CRC-32 or ISIZE mismatch).
fn inflate_stored(bytes: &[u8], max_output: u64) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let mut offset = 10;
    loop {
        let last = bytes[offset] & 1 == 1;
        let length = usize::from(u16::from_le_bytes([bytes[offset + 1], bytes[offset + 2]]));
        out.extend_from_slice(&bytes[offset + 5..offset + 5 + length]);
        if out.len() as u64 > max_output {
            return None;
        }
        offset += 5 + length;
        if last {
            break;
        }
    }
    let footer = &bytes[offset..];
    if crc32(&out) != le32(&footer[..4]) || (out.len() as u32) != le32(&footer[4..8]) {
        return None;
    }
    Some(out)
}

fn assert_manifest_integrity(
    entries: &[ParsedTarFile],
    manifest: &PackageManifest,
) -> Result<(), FixtureError> {
    let archive_files: HashMap<&str, &ParsedTarFile> = entries
        .iter()
        .filter(|entry| !entry.directory)
        .map(|entry| (entry.path.as_str(), entry))
        .collect();
    let mut expected_paths: Vec<String> = vec![GENERATED_MANIFEST_PATH.to_owned()];
    let mut expected_set: HashSet<String> = HashSet::from([GENERATED_MANIFEST_PATH.to_owned()]);
    let mut previous: Option<&str> = None;
    for file in &manifest.files {
        if let Some(units) = &file.unpaired_surrogate_path {
            let mut shown = String::new();
            crate::json::push_json_utf16(&mut shown, units);
            return Err(FixtureError::new(
                ErrorCode::InvalidUtf8,
                format!("Package path contains an unpaired UTF-16 surrogate: {shown}"),
            ));
        }
        let normalized = normalize_package_path(&file.path)?;
        if normalized != file.path
            || previous.is_some_and(|previous| compare_portable_paths(previous, &file.path).is_ge())
        {
            return Err(FixtureError::new(
                ErrorCode::ManifestIntegrity,
                "Manifest file paths are not uniquely sorted in canonical order",
            ));
        }
        if !is_sha256_hex(&file.sha256) {
            return Err(FixtureError::new(
                ErrorCode::ManifestIntegrity,
                format!("Manifest digest is invalid for {}", file.path),
            ));
        }
        let entry = archive_files.get(file.path.as_str());
        let Some(entry) = entry.filter(|entry| {
            entry.bytes.len() as u64 == file.byte_size && sha256_hex(&entry.bytes) == file.sha256
        }) else {
            return Err(FixtureError::new(
                ErrorCode::ManifestIntegrity,
                format!("Manifest integrity check failed for {}", file.path),
            ));
        };
        if entry.mode != if file.executable { 0o755 } else { 0o644 } {
            return Err(FixtureError::new(
                ErrorCode::ManifestIntegrity,
                format!("Manifest executable mode disagrees for {}", file.path),
            ));
        }
        if expected_set.insert(file.path.clone()) {
            expected_paths.push(file.path.clone());
        }
        previous = Some(&file.path);
    }
    for entry in entries.iter().filter(|entry| !entry.directory) {
        if !expected_set.contains(&entry.path) {
            return Err(FixtureError::new(
                ErrorCode::ManifestIntegrity,
                format!("Unmanifested regular file: {}", entry.path),
            ));
        }
    }
    let expected_directories: HashSet<String> = collect_directories(
        expected_paths
            .iter()
            .map(|path| format!("{ARCHIVE_ROOT}{path}"))
            .collect::<Vec<_>>()
            .iter()
            .map(String::as_str),
    )
    .into_iter()
    .map(|archive_path| {
        if archive_path == ARCHIVE_ROOT {
            ".".to_owned()
        } else {
            archive_path[ARCHIVE_ROOT.len()..archive_path.len() - 1].to_owned()
        }
    })
    .collect();
    for entry in entries.iter().filter(|entry| entry.directory) {
        if !expected_directories.contains(&entry.path) {
            return Err(FixtureError::new(
                ErrorCode::ManifestIntegrity,
                format!("Unexpected archive directory: {}", entry.path),
            ));
        }
    }
    let actual = entries.iter().filter(|entry| entry.directory).count();
    if actual != expected_directories.len() {
        return Err(FixtureError::new(
            ErrorCode::ManifestIntegrity,
            "Archive does not contain the exact canonical parent-directory set",
        ));
    }
    Ok(())
}

/// `validateReferenceArchiveFixture`: the bounded in-memory oracle.
pub fn validate_reference_archive_fixture(
    archive: &[u8],
    limits: &ReferenceExtractionLimits,
) -> Result<ValidatedReferenceArchive, FixtureError> {
    let declared = assert_gzip_bounds_and_profile(archive, limits)?;
    let tar = inflate_stored(archive, limits.max_decompressed_bytes).ok_or_else(|| {
        FixtureError::new(
            ErrorCode::LimitDecompressedTotal,
            "Gzip member could not be decompressed within the configured limit",
        )
    })?;
    if tar.len() as u64 != u64::from(declared) {
        return Err(FixtureError::new(
            ErrorCode::GzipProfile,
            "Gzip ISIZE does not match the decompressed tar",
        ));
    }
    let entries = parse_tar(&tar, limits)?;
    let manifest_entry = entries
        .iter()
        .find(|entry| !entry.directory && entry.path == GENERATED_MANIFEST_PATH)
        .ok_or_else(|| {
            FixtureError::new(
                ErrorCode::MissingManifest,
                format!("Archive lacks {GENERATED_MANIFEST_ARCHIVE_PATH}"),
            )
        })?;
    let manifest = decode_canonical_package_manifest(&manifest_entry.bytes)?;
    if manifest_entry.mode != 0o644
        || manifest_entry.bytes != encode_canonical_package_manifest(&manifest)
    {
        return Err(FixtureError::new(
            ErrorCode::ManifestIntegrity,
            "Generated manifest mode or canonical JSON bytes do not match format V1",
        ));
    }
    assert_manifest_integrity(&entries, &manifest)?;
    Ok(ValidatedReferenceArchive {
        archive_sha256: sha256_hex(archive),
        files: manifest.files.clone(),
        manifest,
    })
}

/// `UnsafeTarFixtureEntry`.
#[derive(Clone, Debug, Default)]
pub struct UnsafeTarEntry {
    pub path: String,
    pub type_flag: Option<String>,
    pub bytes: Vec<u8>,
    pub link_target: Option<String>,
    pub declared_size: Option<u64>,
    pub mode: Option<u64>,
}

/// `encodeUnsafeTarGzipFixture`: intentionally invalid archive bytes, without path or entry-type policy.
pub fn encode_unsafe_tar_gzip_fixture(entries: &[UnsafeTarEntry]) -> Result<Vec<u8>, FixtureError> {
    let mut tar = Vec::new();
    for entry in entries {
        let declared = entry.declared_size.unwrap_or(entry.bytes.len() as u64);
        tar.extend_from_slice(&encode_tar_header(
            &entry.path,
            entry.type_flag.as_deref().unwrap_or("0"),
            declared,
            entry.mode.unwrap_or(0o644),
            entry.link_target.as_deref().unwrap_or(""),
        )?);
        tar.extend_from_slice(&entry.bytes);
        tar.resize(tar.len() + padding_for(entry.bytes.len()), 0);
    }
    tar.resize(tar.len() + 2 * TAR_BLOCK_SIZE, 0);
    Ok(gzip_reference_bytes(&tar))
}
