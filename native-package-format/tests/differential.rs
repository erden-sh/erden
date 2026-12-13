//! Differential test: replays every input of `tests/goldens/*.json` (captured from the TypeScript package by
//! `scripts/capture-goldens.mjs`) through the Rust port and compares bytes, error codes and messages. Each test
//! collects every mismatch before failing, so one run shows the whole divergence.

use std::path::{Path, PathBuf};

use erden_package_format::codec::{
    ArchiveSink, CodecLimitOverrides, EncodeInput, LogicalFile, ValidatedArchive, encode_package,
    validate_package_archive_stream,
};
use erden_package_format::contract::{
    PathKind, PortablePathConflictTracker, PortablePathRecord, REFERENCE_EXTRACTION_LIMITS,
    ReferenceExtractionLimits, assert_no_portable_path_conflicts, normalize_package_path,
    portable_path_collision_key,
};
use erden_package_format::error::CodecError;
use erden_package_format::extract::{
    ExtractOptions, ExtractionOps, NodeOps, Stat, extract_package_archive_with,
};
use erden_package_format::ignore::{GitIgnoreError, GitIgnoreRules, PackageIgnorePolicy};
use erden_package_format::location::{FileLocationBuilder, package_file_span};
use erden_package_format::manifest::{
    ResolvedDependency, ToolRequirement, encode_canonical_package_manifest,
};
use erden_package_format::reference::{
    FileKind, FixtureFile, PackageInput, encode_reference_package_fixture,
    validate_reference_archive_fixture,
};
use erden_package_format::version_order::{
    compare_versions, is_publishable_version, is_supported_range, satisfies_range,
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

fn goldens(name: &str) -> Value {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/goldens")
        .join(name);
    serde_json::from_str(&std::fs::read_to_string(&path).expect("golden file"))
        .expect("golden JSON")
}

fn unhex(text: &str) -> Vec<u8> {
    (0..text.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&text[i..i + 2], 16).expect("hex"))
        .collect()
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn sha(bytes: &[u8]) -> String {
    hex(&Sha256::digest(bytes))
}

fn s(value: &Value) -> &str {
    value.as_str().expect("string")
}

struct Mismatches {
    area: &'static str,
    items: Vec<String>,
}

impl Mismatches {
    fn new(area: &'static str) -> Self {
        Mismatches {
            area,
            items: Vec::new(),
        }
    }

    fn eq(&mut self, label: impl Into<String>, actual: &Value, expected: &Value) {
        if actual != expected {
            self.items.push(format!(
                "{}\n    expected: {}\n    actual:   {}",
                label.into(),
                clip(expected),
                clip(actual)
            ));
        }
    }

    fn finish(self) {
        if !self.items.is_empty() {
            panic!(
                "{} mismatches in {}:\n  {}",
                self.items.len(),
                self.area,
                self.items.join("\n  ")
            );
        }
    }
}

fn clip(value: &Value) -> String {
    let text = value.to_string();
    if text.len() > 600 {
        format!(
            "{}…",
            &text[..text.char_indices().nth(600).map_or(text.len(), |(i, _)| i)]
        )
    } else {
        text
    }
}

fn error_value(code: &str, message: &str) -> Value {
    json!({ "error": { "code": code, "message": message } })
}

fn codec_error(error: &CodecError) -> Value {
    error_value(error.code.as_str(), &error.message)
}

#[test]
fn paths_and_collisions() {
    let golden = goldens("paths.json");
    let mut m = Mismatches::new("paths");
    for case in golden["normalize"].as_array().expect("normalize") {
        let input = s(&case["input"]);
        let actual = match normalize_package_path(input) {
            Ok(path) => json!({ "ok": path }),
            Err(error) => error_value(error.code.as_str(), &error.message),
        };
        m.eq(format!("normalize {input:?}"), &actual, &case["result"]);
    }
    for case in golden["collisionKeys"].as_array().expect("keys") {
        let input = s(&case["input"]);
        m.eq(
            format!("collision key {input:?}"),
            &json!(portable_path_collision_key(input)),
            &case["key"],
        );
    }
    for case in golden["conflicts"].as_array().expect("conflicts") {
        let records: Vec<PortablePathRecord> = case["records"]
            .as_array()
            .expect("records")
            .iter()
            .map(|record| PortablePathRecord {
                path: s(&record["path"]).to_owned(),
                kind: if s(&record["kind"]) == "file" {
                    PathKind::File
                } else {
                    PathKind::Directory
                },
            })
            .collect();
        let batch = match assert_no_portable_path_conflicts(&records) {
            Ok(()) => json!({ "ok": true }),
            Err(error) => error_value(error.code.as_str(), &error.message),
        };
        m.eq(
            format!("conflicts batch {}", case["records"]),
            &batch,
            &case["batch"],
        );
        let mut tracker = PortablePathConflictTracker::new();
        let tracked = records
            .iter()
            .try_for_each(|record| tracker.add(&record.path, record.kind))
            .map_or_else(
                |error| error_value(error.code.as_str(), &error.message),
                |()| json!({ "ok": true }),
            );
        m.eq(
            format!("conflicts tracker {}", case["records"]),
            &tracked,
            &case["tracker"],
        );
    }
    m.finish();
}

#[test]
fn ignore_rules() {
    let golden = goldens("ignore.json");
    let mut m = Mismatches::new("ignore");
    for case in golden["package"].as_array().expect("package") {
        let erden = case["erdenIgnoreHex"].as_str().map(unhex);
        let git = case["gitIgnoreHex"].as_str().map(unhex);
        let paths: Vec<&str> = case["paths"]
            .as_array()
            .expect("paths")
            .iter()
            .map(s)
            .collect();
        let actual = match PackageIgnorePolicy::new(erden.as_deref(), git.as_deref()) {
            Ok(policy) => json!({ "ok": {
                "selected": policy.selected_ignore_file.map(|file| file.as_str()),
                "paths": paths.iter().map(|path| json!([policy.is_always_excluded(path), policy.is_ignored(path)])).collect::<Vec<_>>(),
            }}),
            Err(error) => error_value(error.code.as_str(), &error.message),
        };
        m.eq(
            format!("package ignore {}", s(&case["name"])),
            &actual,
            &case["result"],
        );
    }
    for case in golden["git"].as_array().expect("git") {
        let queries: Vec<(&str, bool)> = case["queries"]
            .as_array()
            .expect("queries")
            .iter()
            .map(|query| (s(&query[0]), query[1].as_bool().expect("bool")))
            .collect();
        let actual = match GitIgnoreRules::new(&unhex(s(&case["hex"]))) {
            Ok(rules) => json!({ "ok": {
                "isEmpty": rules.is_empty(),
                "matches": queries.iter().map(|(path, directory)| json!(rules.matches(path, *directory))).collect::<Vec<_>>(),
            }}),
            Err(GitIgnoreError::Fixture(error)) => error_value(error.code.as_str(), &error.message),
            Err(GitIgnoreError::Regex(_)) => error_value("exception", "SyntaxError"),
        };
        m.eq(
            format!("git ignore {}", s(&case["name"])),
            &actual,
            &case["result"],
        );
    }
    m.finish();
}

#[test]
fn semantic_versions() {
    let golden = goldens("semver.json");
    let mut m = Mismatches::new("semver");
    let versions: Vec<&str> = golden["versions"]
        .as_array()
        .expect("versions")
        .iter()
        .map(s)
        .collect();
    let ranges: Vec<&str> = golden["ranges"]
        .as_array()
        .expect("ranges")
        .iter()
        .map(s)
        .collect();
    for (index, version) in versions.iter().enumerate() {
        m.eq(
            format!("publishable {version:?}"),
            &json!(is_publishable_version(version)),
            &golden["publishable"][index],
        );
    }
    for (r, range) in ranges.iter().enumerate() {
        m.eq(
            format!("supported {range:?}"),
            &json!(is_supported_range(range)),
            &golden["supportedRanges"][r],
        );
        for (v, version) in versions.iter().enumerate() {
            m.eq(
                format!("satisfies {version:?} {range:?}"),
                &json!(satisfies_range(version, range)),
                &golden["satisfies"][r][v],
            );
        }
    }
    for case in golden["compare"].as_array().expect("compare") {
        let actual = match compare_versions(s(&case["left"]), s(&case["right"])) {
            Some(order) => json!({ "ok": order as i8 }),
            None => json!({ "error": { "code": "exception", "message": "TypeError" } }),
        };
        m.eq(
            format!("compare {} {}", case["left"], case["right"]),
            &actual,
            &case["result"],
        );
    }
    m.finish();
}

fn generated(length: usize, seed: u32) -> Vec<u8> {
    let mut value = seed;
    (0..length)
        .map(|_| {
            value = value.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            (value >> 24) as u8
        })
        .collect()
}

fn file_bytes(file: &Value) -> Vec<u8> {
    match file.get("generator") {
        Some(generator) => generated(
            generator["length"].as_u64().expect("length") as usize,
            generator["seed"].as_u64().expect("seed") as u32,
        ),
        None => unhex(s(&file["bytesHex"])),
    }
}

fn tool(value: &Value) -> ToolRequirement {
    ToolRequirement {
        version: s(&value["version"]).to_owned(),
        sha256: s(&value["sha256"]).to_owned(),
    }
}

fn reference_input(input: &Value) -> PackageInput {
    PackageInput {
        canonical_iri: s(&input["canonicalIri"]).to_owned(),
        version: s(&input["version"]).to_owned(),
        dependencies: input["dependencies"]
            .as_array()
            .expect("dependencies")
            .iter()
            .map(|dependency| ResolvedDependency {
                requested: s(&dependency["requested"]).to_owned(),
                canonical_iri: s(&dependency["canonicalIri"]).to_owned(),
                version: s(&dependency["version"]).to_owned(),
                archive_sha256: s(&dependency["archiveSha256"]).to_owned(),
            })
            .collect(),
        validator: tool(&input["validator"]),
        reasoner: tool(&input["reasoner"]),
        files: input["files"]
            .as_array()
            .expect("files")
            .iter()
            .map(|file| FixtureFile {
                path: s(&file["path"]).to_owned(),
                bytes: file_bytes(file),
                executable: file["executable"].as_bool().expect("executable"),
                kind: match s(&file["kind"]) {
                    "symlink" => FileKind::Symlink,
                    "hardlink" => FileKind::Hardlink,
                    "device" => FileKind::Device,
                    _ => FileKind::File,
                },
            })
            .collect(),
    }
}

fn codec_input(input: &Value) -> EncodeInput {
    let reference = reference_input(input);
    EncodeInput {
        canonical_iri: reference.canonical_iri,
        version: reference.version,
        dependencies: reference.dependencies,
        validator: reference.validator,
        reasoner: reference.reasoner,
        files: reference
            .files
            .into_iter()
            .map(|file| LogicalFile {
                path: file.path,
                bytes: file.bytes,
                executable: file.executable,
            })
            .collect(),
    }
}

fn encoded_summary(
    expected: &Value,
    archive: &[u8],
    archive_sha: &str,
    manifest: &[u8],
    manifest_sha: &str,
) -> Value {
    let has_hex = expected
        .pointer("/ok/archiveHex")
        .is_some_and(|value| !value.is_null());
    json!({ "ok": {
        "archiveHex": if has_hex { Value::from(hex(archive)) } else { Value::Null },
        "archiveLength": archive.len(),
        "archiveSha256": archive_sha,
        "manifestHex": hex(manifest),
        "manifestSha256": manifest_sha,
    }})
}

#[test]
fn encoding() {
    let golden = goldens("encode.json");
    let mut m = Mismatches::new("encode");
    for case in golden.as_array().expect("cases") {
        let name = s(&case["name"]);
        if !case["result"].is_null() {
            let actual = match encode_package(&codec_input(&case["input"])) {
                Ok(encoded) => {
                    assert_eq!(sha(&encoded.archive_bytes), encoded.archive_sha256);
                    encoded_summary(
                        &case["result"],
                        &encoded.archive_bytes,
                        &encoded.archive_sha256,
                        &encoded.manifest_bytes,
                        &encoded.manifest_sha256,
                    )
                }
                Err(error) => codec_error(&error),
            };
            m.eq(format!("encodePackage {name}"), &actual, &case["result"]);
        }
        let actual = match encode_reference_package_fixture(&reference_input(&case["input"])) {
            Ok(fixture) => {
                let mut summary = encoded_summary(
                    &case["reference"],
                    &fixture.archive_bytes,
                    &fixture.archive_sha256,
                    &fixture.manifest_bytes,
                    &fixture.manifest_sha256,
                );
                summary["ok"]["selectedIgnoreFile"] =
                    json!(fixture.selected_ignore_file.map(|file| file.as_str()));
                summary
            }
            Err(error) => error_value(error.code.as_str(), &error.message),
        };
        m.eq(
            format!("encodeReferencePackageFixture {name}"),
            &actual,
            &case["reference"],
        );
    }
    m.finish();
}

#[derive(Default)]
struct Trace(Vec<Value>);

impl ArchiveSink for Trace {
    fn directory(&mut self, path: &str) -> Result<(), CodecError> {
        self.0.push(json!(["d", path]));
        Ok(())
    }
    fn start_file(&mut self, path: &str, mode: u32) -> Result<(), CodecError> {
        self.0.push(json!(["s", path, mode]));
        Ok(())
    }
    fn write_file(&mut self, path: &str, bytes: &[u8], offset: u64) -> Result<(), CodecError> {
        self.0.push(json!(["w", path, bytes.len(), offset]));
        Ok(())
    }
    fn end_file(&mut self, path: &str, size: u64, digest: &str) -> Result<(), CodecError> {
        self.0.push(json!(["e", path, size, digest]));
        Ok(())
    }
}

fn summarize(validated: &ValidatedArchive) -> Value {
    json!({ "ok": {
        "archiveSha256": validated.archive_sha256,
        "manifestSha256": validated.manifest_sha256,
        "compressedBytes": validated.compressed_bytes,
        "decompressedBytes": validated.decompressed_bytes,
        "manifestHex": hex(&encode_canonical_package_manifest(&validated.manifest)),
        "files": validated.files.iter().map(|file| json!([
            file.file.path, file.file.byte_size, file.file.sha256, file.file.executable, file.mode
        ])).collect::<Vec<_>>(),
    }})
}

fn overrides(limits: &Value) -> CodecLimitOverrides {
    let get = |key: &str| limits.get(key).and_then(Value::as_f64);
    CodecLimitOverrides {
        max_entries: get("maxEntries"),
        max_entry_bytes: get("maxEntryBytes"),
        max_decompressed_bytes: get("maxDecompressedBytes"),
        max_compression_ratio: get("maxCompressionRatio"),
        max_path_depth: get("maxPathDepth"),
        max_path_bytes: get("maxPathBytes"),
        max_compressed_bytes: get("maxCompressedBytes"),
    }
}

fn reference_limits(limits: &Value) -> ReferenceExtractionLimits {
    let get = |key: &str, default: u64| limits.get(key).and_then(Value::as_u64).unwrap_or(default);
    let base = REFERENCE_EXTRACTION_LIMITS;
    ReferenceExtractionLimits {
        max_entries: get("maxEntries", base.max_entries),
        max_entry_bytes: get("maxEntryBytes", base.max_entry_bytes),
        max_decompressed_bytes: get("maxDecompressedBytes", base.max_decompressed_bytes),
        max_compression_ratio: limits
            .get("maxCompressionRatio")
            .and_then(Value::as_f64)
            .unwrap_or(base.max_compression_ratio),
        max_path_depth: get("maxPathDepth", base.max_path_depth),
        max_path_bytes: get("maxPathBytes", base.max_path_bytes),
    }
}

fn validate_traced(chunks: Vec<Vec<u8>>, limits: &CodecLimitOverrides) -> (Value, Vec<Value>) {
    let mut trace = Trace::default();
    let result = validate_package_archive_stream(chunks.into_iter().map(Ok), limits, &mut trace);
    (
        result.map_or_else(
            |error| codec_error(&error),
            |validated| summarize(&validated),
        ),
        trace.0,
    )
}

fn archive_bytes(case: &Value) -> Vec<u8> {
    let bytes = match case["archiveHex"].as_str() {
        Some(text) => unhex(text),
        None => {
            encode_package(&codec_input(&case["recipe"]))
                .expect("recipe encodes")
                .archive_bytes
        }
    };
    assert_eq!(
        sha(&bytes),
        s(&case["archiveSha256"]),
        "archive bytes of {}",
        case["name"]
    );
    bytes
}

#[test]
fn validation() {
    let golden = goldens("validate.json");
    let mut m = Mismatches::new("validate");
    for case in golden.as_array().expect("cases") {
        let name = s(&case["name"]);
        let bytes = archive_bytes(case);
        let (result, trace) = validate_traced(vec![bytes.clone()], &CodecLimitOverrides::default());
        m.eq(format!("validate {name}"), &result, &case["result"]);
        if !case["trace"].is_null() {
            m.eq(
                format!("validate trace {name}"),
                &json!(trace),
                &case["trace"],
            );
        }
        let reference = match validate_reference_archive_fixture(
            &bytes,
            &REFERENCE_EXTRACTION_LIMITS,
        ) {
            Ok(validated) => {
                json!({ "ok": { "archiveSha256": validated.archive_sha256, "files": validated.files.len() } })
            }
            Err(error) => error_value(error.code.as_str(), &error.message),
        };
        m.eq(
            format!("reference oracle {name}"),
            &reference,
            &case["reference"],
        );
        for chunking in case["chunkings"].as_array().expect("chunkings") {
            let size = chunking["size"].as_u64().expect("size") as usize;
            let chunks: Vec<Vec<u8>> = bytes.chunks(size).map(<[u8]>::to_vec).collect();
            let (result, trace) = validate_traced(chunks, &CodecLimitOverrides::default());
            m.eq(
                format!("validate {name} in {size}-byte chunks"),
                &result,
                &chunking["result"],
            );
            if !chunking["trace"].is_null() {
                m.eq(
                    format!("validate trace {name} in {size}-byte chunks"),
                    &json!(trace),
                    &chunking["trace"],
                );
            }
        }
    }
    m.finish();
}

#[test]
fn limits() {
    let validate = goldens("validate.json");
    let archive = |name: &str| {
        archive_bytes(
            validate
                .as_array()
                .expect("cases")
                .iter()
                .find(|case| case["name"] == name)
                .expect("archive"),
        )
    };
    let golden = goldens("limits.json");
    let mut m = Mismatches::new("limits");
    for case in golden.as_array().expect("cases") {
        let label = format!("{} on {}", s(&case["name"]), s(&case["archive"]));
        let bytes = archive(s(&case["archive"]));
        let (result, _) = validate_traced(vec![bytes.clone()], &overrides(&case["limits"]));
        m.eq(format!("validate {label}"), &result, &case["result"]);
        if !case["reference"].is_null() {
            let reference = match validate_reference_archive_fixture(
                &bytes,
                &reference_limits(&case["limits"]),
            ) {
                Ok(_) => json!({ "ok": true }),
                Err(error) => error_value(error.code.as_str(), &error.message),
            };
            m.eq(format!("reference {label}"), &reference, &case["reference"]);
        }
    }
    m.finish();
}

/// The real filesystem, resolving relative destinations against a fixed directory instead of the process's.
struct InDirectory(String);

impl ExtractionOps for InDirectory {
    fn lstat(&self, path: &str) -> std::io::Result<Stat> {
        NodeOps.lstat(path)
    }
    fn mkdir(&self, path: &str, mode: u32) -> std::io::Result<()> {
        NodeOps.mkdir(path, mode)
    }
    fn open_read(&self, path: &str) -> std::io::Result<std::fs::File> {
        NodeOps.open_read(path)
    }
    fn open_exclusive(&self, path: &str, mode: u32) -> std::io::Result<std::fs::File> {
        NodeOps.open_exclusive(path, mode)
    }
    fn fstat(&self, file: &std::fs::File) -> std::io::Result<Stat> {
        NodeOps.fstat(file)
    }
    fn read_at(
        &self,
        file: &std::fs::File,
        buffer: &mut [u8],
        position: u64,
    ) -> std::io::Result<usize> {
        NodeOps.read_at(file, buffer, position)
    }
    fn write(&self, file: &mut std::fs::File, bytes: &[u8]) -> std::io::Result<usize> {
        NodeOps.write(file, bytes)
    }
    fn sync(&self, file: &std::fs::File) -> std::io::Result<()> {
        NodeOps.sync(file)
    }
    fn readdir(&self, path: &str) -> std::io::Result<Vec<String>> {
        NodeOps.readdir(path)
    }
    fn realpath(&self, path: &str) -> std::io::Result<String> {
        NodeOps.realpath(path)
    }
    fn rename(&self, from: &str, to: &str) -> std::io::Result<()> {
        NodeOps.rename(from, to)
    }
    fn rm(&self, path: &str) -> std::io::Result<()> {
        NodeOps.rm(path)
    }
    fn rmdir(&self, path: &str) -> std::io::Result<()> {
        NodeOps.rmdir(path)
    }
    fn open_directory(&self, path: &str) -> std::io::Result<(std::fs::File, Stat)> {
        NodeOps.open_directory(path)
    }
    fn fchmod(&self, file: &std::fs::File, mode: u32) -> std::io::Result<()> {
        NodeOps.fchmod(file, mode)
    }
    fn token(&self) -> String {
        NodeOps.token()
    }
    fn cwd(&self) -> std::io::Result<String> {
        Ok(self.0.clone())
    }
}

fn utf16_sorted(mut names: Vec<String>) -> Vec<String> {
    names.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
    names
}

fn list_tree(root: &Path) -> Vec<Value> {
    use std::os::unix::fs::PermissionsExt;
    let mut entries = Vec::new();
    fn walk(directory: &Path, prefix: &str, entries: &mut Vec<Value>) {
        let names = utf16_sorted(
            std::fs::read_dir(directory)
                .expect("read_dir")
                .map(|entry| {
                    entry
                        .expect("entry")
                        .file_name()
                        .to_string_lossy()
                        .into_owned()
                })
                .collect(),
        );
        for name in names {
            let path = directory.join(&name);
            let logical = if prefix.is_empty() {
                name.clone()
            } else {
                format!("{prefix}/{name}")
            };
            let metadata = std::fs::symlink_metadata(&path).expect("lstat");
            let mode = metadata.permissions().mode() & 0o7777;
            if metadata.is_dir() {
                entries.push(json!([logical, "directory", mode, null]));
                walk(&path, &logical, entries);
            } else if metadata.is_file() {
                entries.push(json!([
                    logical,
                    "file",
                    mode,
                    sha(&std::fs::read(&path).expect("read"))
                ]));
            } else {
                entries.push(json!([logical, "other", mode, null]));
            }
        }
    }
    walk(root, "", &mut entries);
    entries
}

fn mask_token(path: &str) -> String {
    // A UUID (8-4-4-4-12 lowercase hex), as the TypeScript capture masks it.
    let bytes = path.as_bytes();
    let shape = [8, 4, 4, 4, 12];
    for start in 0..bytes.len() {
        let mut index = start;
        let mut ok = true;
        for (group, length) in shape.iter().enumerate() {
            if group > 0 {
                if bytes.get(index) != Some(&b'-') {
                    ok = false;
                    break;
                }
                index += 1;
            }
            for _ in 0..*length {
                if !bytes
                    .get(index)
                    .is_some_and(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(b))
                {
                    ok = false;
                    break;
                }
                index += 1;
            }
            if !ok {
                break;
            }
        }
        if ok {
            return format!("{}<token>{}", &path[..start], &path[index..]);
        }
    }
    path.to_owned()
}

#[test]
fn extraction() {
    let validate = goldens("validate.json");
    let golden = goldens("extract.json");
    let base = PathBuf::from(std::env::var("TMPDIR").unwrap_or_else(|_| "/tmp".to_owned()))
        .join(format!("pf-differential-{}", std::process::id()));
    std::fs::create_dir_all(&base).expect("base");
    let mut m = Mismatches::new("extract");
    for (index, case) in golden.as_array().expect("cases").iter().enumerate() {
        let archive_name = s(&case["archive"]);
        let setup = &case["setup"];
        let label = format!("{archive_name} into {}", s(&setup["name"]));
        let bytes = archive_bytes(
            validate
                .as_array()
                .expect("archives")
                .iter()
                .find(|a| a["name"] == archive_name)
                .expect("archive"),
        );
        let parent = base.join(index.to_string());
        std::fs::create_dir(&parent).expect("parent");
        for step in setup
            .get("before")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let target = parent.join(s(&step[1]));
            match s(&step[0]) {
                "dir" => std::fs::create_dir(&target).expect("dir"),
                "file" => std::fs::write(&target, "x").expect("file"),
                _ => std::os::unix::fs::symlink(s(&step[2]), &target).expect("symlink"),
            }
        }
        let victim = parent.join("victim");
        if !case["victimMode"].is_null() {
            use std::os::unix::fs::PermissionsExt;
            std::fs::write(&victim, "victim").expect("victim");
            std::fs::set_permissions(&victim, std::fs::Permissions::from_mode(0o640))
                .expect("victim mode");
        }
        let directory = parent.to_string_lossy().into_owned();
        let plain = InDirectory(directory.clone());
        let faulty = FaultOps {
            directory,
            scenario: case["scenario"].clone(),
            counts: Default::default(),
            pending: Default::default(),
            swapped: Default::default(),
        };
        let ops: &dyn ExtractionOps = if case["scenario"].is_null() {
            &plain
        } else {
            &faulty
        };
        let label = match case["scenario"].get("name") {
            Some(name) => format!("{label} with {}", s(name)),
            None => label,
        };
        let options = ExtractOptions {
            destination: s(&setup["destination"]).to_owned(),
            ..Default::default()
        };
        let result = extract_package_archive_with(std::iter::once(Ok(bytes)), &options, ops);
        let actual = result.as_ref().map_or_else(codec_error, summarize);
        m.eq(format!("extract {label}"), &actual, &case["result"]);
        if result.is_ok() {
            let destination = parent.join(s(&setup["destination"]));
            m.eq(
                format!("extracted tree {label}"),
                &json!(list_tree(&destination)),
                &case["tree"],
            );
        }
        let after: Vec<String> = list_tree(&parent)
            .iter()
            .map(|entry| mask_token(s(&entry[0])))
            .collect();
        m.eq(
            format!("parent after {label}"),
            &json!(after),
            &case["parentAfter"],
        );
        if !case["victimMode"].is_null() {
            // Both implementations set modes only through verified handles, so the victim keeps 0640.
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::symlink_metadata(&victim)
                .expect("victim")
                .permissions()
                .mode()
                & 0o7777;
            m.eq(
                format!("victim mode {label}"),
                &json!(mode),
                &case["victimMode"],
            );
        }
    }
    let _ = std::fs::remove_dir_all(&base);
    m.finish();
}

#[test]
fn locations() {
    let golden = goldens("location.json");
    let mut m = Mismatches::new("location");
    for case in golden.as_array().expect("cases") {
        let mut builder = FileLocationBuilder::new();
        let mut result = Ok(());
        for piece in case["pieces"].as_array().expect("pieces") {
            result = result.and_then(|()| {
                builder.add(
                    piece[0].as_u64().expect("offset"),
                    piece[1].as_u64().expect("length"),
                )
            });
        }
        let actual = match result.and_then(|()| builder.finish()) {
            Ok(location) => {
                let span = package_file_span(&location);
                json!({ "ok": {
                    "offset": location.offset,
                    "runs": location.runs.iter().map(|(bytes, count)| json!([bytes, count])).collect::<Vec<_>>(),
                    "span": { "offset": span.offset, "length": span.length },
                }})
            }
            Err(error) => codec_error(&error),
        };
        m.eq(
            format!("location {}", case["pieces"]),
            &actual,
            &case["result"],
        );
    }
    m.finish();
}

/// Injected faults, counted per operation name in call order exactly as `scripts/capture-goldens.mjs` counts them.
struct FaultOps {
    directory: String,
    scenario: Value,
    counts: std::cell::RefCell<std::collections::HashMap<&'static str, u64>>,
    /// The path whose mode is set next (a directory being opened, or the file opened exclusively last).
    pending: std::cell::RefCell<Option<String>>,
    /// The chmod call whose swap already happened.
    swapped: std::cell::Cell<u64>,
}

/// The capture script's `swap`: the path becomes a symlink to the parent's `victim` file.
fn swap_for_symlink(path: &str, directory: &str) {
    std::fs::rename(path, format!("{path}.moved")).expect("swap rename");
    std::os::unix::fs::symlink(Path::new(directory).join("victim"), path).expect("swap symlink");
}

enum Injected {
    None,
    Throw,
    Zero,
    Swap,
    After,
}

impl FaultOps {
    /// Performs the swap due at the next chmod call, once, on `path`.
    fn swap_before_chmod(&self, path: &str) {
        let next = self.counts.borrow().get("chmod").copied().unwrap_or(0) + 1;
        let due = self.scenario["faults"]
            .as_array()
            .expect("faults")
            .iter()
            .any(|fault| {
                fault["op"] == "chmod"
                    && fault["action"] == "swap"
                    && fault["call"].as_u64() == Some(next)
            });
        if due && self.swapped.get() != next {
            self.swapped.set(next);
            swap_for_symlink(path, &self.directory);
        }
    }

    fn hit(&self, name: &'static str) -> Injected {
        let mut counts = self.counts.borrow_mut();
        if name == "lstat" && !counts.contains_key("realpath") {
            return Injected::None;
        }
        let call = {
            let entry = counts.entry(name).or_insert(0);
            *entry += 1;
            *entry
        };
        let fault = self.scenario["faults"]
            .as_array()
            .expect("faults")
            .iter()
            .find(|fault| {
                fault["op"] == name
                    && (fault["call"] == "all" || fault["call"].as_u64() == Some(call))
            });
        match fault.map(|fault| s(&fault["action"])) {
            None => Injected::None,
            Some("throw") => Injected::Throw,
            Some("zero") => Injected::Zero,
            Some("swap") => Injected::Swap,
            Some(_) => Injected::After,
        }
    }

    fn run<T>(
        &self,
        name: &'static str,
        operation: impl FnOnce() -> std::io::Result<T>,
    ) -> std::io::Result<T> {
        match self.hit(name) {
            Injected::None | Injected::Zero | Injected::Swap => operation(),
            Injected::Throw => Err(std::io::Error::other(format!("injected {name} failure"))),
            Injected::After => {
                operation()?;
                Err(std::io::Error::new(
                    std::io::ErrorKind::AlreadyExists,
                    format!("injected {name} race"),
                ))
            }
        }
    }
}

impl ExtractionOps for FaultOps {
    fn lstat(&self, path: &str) -> std::io::Result<Stat> {
        self.run("lstat", || NodeOps.lstat(path))
    }
    fn mkdir(&self, path: &str, mode: u32) -> std::io::Result<()> {
        self.run("mkdir", || NodeOps.mkdir(path, mode))
    }
    fn open_read(&self, path: &str) -> std::io::Result<std::fs::File> {
        self.run("open", || NodeOps.open_read(path))
    }
    fn open_exclusive(&self, path: &str, mode: u32) -> std::io::Result<std::fs::File> {
        *self.pending.borrow_mut() = Some(path.to_owned());
        self.run("open", || NodeOps.open_exclusive(path, mode))
    }
    fn fstat(&self, file: &std::fs::File) -> std::io::Result<Stat> {
        self.run("stat", || NodeOps.fstat(file))
    }
    fn read_at(
        &self,
        file: &std::fs::File,
        buffer: &mut [u8],
        position: u64,
    ) -> std::io::Result<usize> {
        self.run("read", || NodeOps.read_at(file, buffer, position))
    }
    fn write(&self, file: &mut std::fs::File, bytes: &[u8]) -> std::io::Result<usize> {
        match self.hit("write") {
            Injected::Zero => Ok(0),
            Injected::Throw => Err(std::io::Error::other("injected write failure")),
            _ => NodeOps.write(file, bytes),
        }
    }
    fn sync(&self, file: &std::fs::File) -> std::io::Result<()> {
        self.run("sync", || NodeOps.sync(file))
    }
    fn readdir(&self, path: &str) -> std::io::Result<Vec<String>> {
        self.run("readdir", || NodeOps.readdir(path))
    }
    fn realpath(&self, path: &str) -> std::io::Result<String> {
        self.run("realpath", || NodeOps.realpath(path))
    }
    fn rename(&self, from: &str, to: &str) -> std::io::Result<()> {
        self.run("rename", || NodeOps.rename(from, to))
    }
    fn rm(&self, path: &str) -> std::io::Result<()> {
        self.run("rm", || NodeOps.rm(path))
    }
    fn rmdir(&self, path: &str) -> std::io::Result<()> {
        self.run("rmdir", || NodeOps.rmdir(path))
    }
    fn open_directory(&self, path: &str) -> std::io::Result<(std::fs::File, Stat)> {
        // The TypeScript opens the directory and stats the handle: counted as an `open` and a `stat`, in that order. A
        // swap due at the next chmod happens before the open.
        self.swap_before_chmod(path);
        *self.pending.borrow_mut() = Some(path.to_owned());
        self.run("open", || Ok(()))?;
        self.run("stat", || Ok(()))?;
        NodeOps.open_directory(path)
    }
    fn fchmod(&self, file: &std::fs::File, mode: u32) -> std::io::Result<()> {
        if let Some(path) = self.pending.borrow_mut().take() {
            self.swap_before_chmod(&path);
        }
        self.run("chmod", || NodeOps.fchmod(file, mode))
    }
    fn enforce_posix_modes(&self) -> bool {
        self.scenario["enforcePosixModes"].as_bool().unwrap_or(true)
    }
    fn token(&self) -> String {
        let token = self.scenario["faults"]
            .as_array()
            .expect("faults")
            .iter()
            .find(|fault| fault["op"] == "token");
        token.map_or_else(|| NodeOps.token(), |fault| s(&fault["value"]).to_owned())
    }
    fn cwd(&self) -> std::io::Result<String> {
        Ok(self.directory.clone())
    }
}

fn block_hash(lines: &[String]) -> String {
    sha(lines.join("\n").as_bytes())
}

#[test]
fn unicode_sweep() {
    let golden = goldens("sweeps.json");
    let mut m = Mismatches::new("code point sweep");
    for block in golden["codePoints"].as_array().expect("blocks") {
        let start = block["start"].as_u64().expect("start") as u32;
        let (mut keys, mut nfc, mut paths) = (Vec::new(), Vec::new(), Vec::new());
        for cp in start..start + 0x1000 {
            let Some(character) = char::from_u32(cp) else {
                continue;
            };
            keys.push(portable_path_collision_key(&character.to_string()));
            nfc.push(erden_package_format::js::nfc(&format!("{character}\u{301}")).into_owned());
            paths.push(
                match normalize_package_path(&format!("a{character}b/{character}")) {
                    Ok(path) => path,
                    Err(error) => error.code.as_str().to_owned(),
                },
            );
        }
        let label = format!("block U+{start:04X}");
        m.eq(
            format!("{label} collision keys"),
            &json!(block_hash(&keys)),
            &block["collision"],
        );
        m.eq(
            format!("{label} NFC"),
            &json!(block_hash(&nfc)),
            &block["nfc"],
        );
        m.eq(
            format!("{label} normalizePackagePath"),
            &json!(block_hash(&paths)),
            &block["paths"],
        );
    }
    m.finish();
}

/// `randomStrings` of the capture script: the same LCG, drawn as `(value >>> 8) % limit`.
fn random_strings(sweep: &Value) -> Vec<String> {
    let alphabet: Vec<&str> = sweep["alphabet"]
        .as_array()
        .expect("alphabet")
        .iter()
        .map(s)
        .collect();
    let mut value = sweep["seed"].as_u64().expect("seed") as u32;
    let mut next = |limit: usize| {
        value = value.wrapping_mul(1_103_515_245).wrapping_add(12_345);
        (value >> 8) as usize % limit
    };
    let max_tokens = sweep["maxTokens"].as_u64().expect("maxTokens") as usize;
    (0..sweep["count"].as_u64().expect("count"))
        .map(|_| {
            let length = 1 + next(max_tokens);
            (0..length)
                .map(|_| alphabet[next(alphabet.len())])
                .collect()
        })
        .collect()
}

#[test]
fn random_globs_and_ranges() {
    let golden = goldens("sweeps.json");
    let mut m = Mismatches::new("random sweep");
    let globs = random_strings(&golden["globSweep"]);
    let ranges = random_strings(&golden["rangeSweep"]);
    let queries: Vec<&str> = golden["globQueries"]
        .as_array()
        .expect("queries")
        .iter()
        .map(s)
        .collect();
    for (glob, case) in globs.iter().zip(golden["globs"].as_array().expect("globs")) {
        let glob = glob.as_str();
        let git = match GitIgnoreRules::new(glob.as_bytes()) {
            Ok(rules) => queries
                .iter()
                .flat_map(|path| [rules.matches(path, false), rules.matches(path, true)])
                .map(|value| match value {
                    None => 'n',
                    Some(true) => '1',
                    Some(false) => '0',
                })
                .collect::<String>(),
            Err(GitIgnoreError::Fixture(error)) => format!("error:{}", error.code.as_str()),
            Err(GitIgnoreError::Regex(_)) => "error:SyntaxError".to_owned(),
        };
        m.eq(format!("git glob {glob:?}"), &json!(git), &case["git"]);
        let package = match PackageIgnorePolicy::new(Some(glob.as_bytes()), None) {
            Ok(policy) => queries
                .iter()
                .map(|path| if policy.is_ignored(path) { '1' } else { '0' })
                .collect::<String>(),
            Err(error) => format!("error:{}", error.code.as_str()),
        };
        m.eq(
            format!("package glob {glob:?}"),
            &json!(package),
            &case["package"],
        );
    }
    let versions: Vec<&str> = golden["rangeVersions"]
        .as_array()
        .expect("versions")
        .iter()
        .map(s)
        .collect();
    for (range, case) in ranges
        .iter()
        .zip(golden["ranges"].as_array().expect("ranges"))
    {
        let range = range.as_str();
        m.eq(
            format!("supported {range:?}"),
            &json!(is_supported_range(range)),
            &case["supported"],
        );
        let satisfies: String = versions
            .iter()
            .map(|version| {
                if satisfies_range(version, range) {
                    '1'
                } else {
                    '0'
                }
            })
            .collect();
        m.eq(
            format!("satisfies {range:?}"),
            &json!(satisfies),
            &case["satisfies"],
        );
    }
    m.finish();
}
