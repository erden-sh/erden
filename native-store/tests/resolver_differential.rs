//! Differential test of the dependency resolver: replays every case of `tests/goldens/resolver.jsonl` (captured from
//! the TypeScript by `scripts/capture-resolver-goldens.mjs`) through the Rust port and compares the lockfile text, or
//! the error code, message, conflict details, frozen IRIs and cause kind, and the registry call trace. All mismatches
//! are reported together.

use std::cell::RefCell;
use std::path::Path;

use erden_package_format::manifest::decode_canonical_package_manifest;
use erden_store::contracts::lock::{
    LockAliasMapping, LockCounts, LockDirectDependency, LockPackageEdge, LockPackageNode, LockRoot,
    LockToolRequirement, LockToolchain, LockfileV1,
};
use erden_store::contracts::manifest::{ManifestSources, ManifestV1};
use erden_store::contracts::registry_release_index::{JsonValue, RegistryReleaseIndexReader};
use erden_store::dependencies::{
    CatalogAliasResolution, DependencyArchiveReader, DependencyCatalog, DependencyConstraintSource,
    DependencyResolutionError, DependencyResolverLimitOverrides, DependencySelectionPolicy,
    FixtureDependencyRegistry, FixtureRegistryCall, FixtureRegistryInput, FixtureRegistryPackage,
    RegistryError, ResolutionCause, ResolveDependenciesInput, UnavailableDependencyRegistry,
    resolve_dependencies, resolve_dependencies_from_release_index,
};

fn s(value: &JsonValue) -> String {
    value.as_str().expect("string").to_owned()
}

fn field<'a>(value: &'a JsonValue, key: &str) -> &'a JsonValue {
    value.get(key).unwrap_or_else(|| panic!("missing {key}"))
}

fn number(value: &JsonValue) -> f64 {
    match value {
        JsonValue::Number(number) => *number,
        other => panic!("not a number: {other:?}"),
    }
}

fn unhex(text: &str) -> Vec<u8> {
    (0..text.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&text[i..i + 2], 16).expect("hex"))
        .collect()
}

fn tool(value: &JsonValue) -> LockToolRequirement {
    LockToolRequirement {
        version: s(field(value, "version")),
        sha256: s(field(value, "sha256")),
    }
}

fn toolchain(value: &JsonValue) -> LockToolchain {
    LockToolchain {
        validator: tool(field(value, "validator")),
        reasoner: tool(field(value, "reasoner")),
    }
}

fn edge(value: &JsonValue) -> LockPackageEdge {
    LockPackageEdge {
        requested: s(field(value, "requested")),
        canonical_iri: s(field(value, "canonicalIri")),
        version: s(field(value, "version")),
        archive_sha256: s(field(value, "archiveSha256")),
    }
}

fn items(value: &JsonValue) -> &[JsonValue] {
    value.as_array().expect("array")
}

fn lock(value: &JsonValue) -> LockfileV1 {
    let counts = field(value, "counts");
    LockfileV1 {
        registry_origin: match field(value, "registryOrigin") {
            JsonValue::Null => None,
            other => Some(s(other)),
        },
        manifest_dependency_sha256: s(field(value, "manifestDependencySha256")),
        root: LockRoot {
            canonical_iri: s(field(field(value, "root"), "canonicalIri")),
            alias: s(field(field(value, "root"), "alias")),
        },
        direct_dependencies: items(field(value, "directDependencies"))
            .iter()
            .map(|item| LockDirectDependency {
                identifier: s(field(item, "identifier")),
                requested: s(field(item, "requested")),
                canonical_iri: s(field(item, "canonicalIri")),
                version: s(field(item, "version")),
                archive_sha256: s(field(item, "archiveSha256")),
            })
            .collect(),
        alias_mappings: items(field(value, "aliasMappings"))
            .iter()
            .map(|item| LockAliasMapping {
                alias: s(field(item, "alias")),
                canonical_iri: s(field(item, "canonicalIri")),
            })
            .collect(),
        packages: items(field(value, "packages"))
            .iter()
            .map(|item| LockPackageNode {
                canonical_iri: s(field(item, "canonicalIri")),
                version: s(field(item, "version")),
                archive_sha256: s(field(item, "archiveSha256")),
                dependencies: items(field(item, "dependencies"))
                    .iter()
                    .map(edge)
                    .collect(),
            })
            .collect(),
        toolchain: toolchain(field(value, "toolchain")),
        counts: LockCounts {
            direct_dependencies: number(field(counts, "directDependencies")) as u64,
            alias_mappings: number(field(counts, "aliasMappings")) as u64,
            packages: number(field(counts, "packages")) as u64,
            edges: number(field(counts, "edges")) as u64,
        },
    }
}

fn manifest(value: &JsonValue) -> ManifestV1 {
    let canonical_iri = s(field(value, "canonicalIri"));
    ManifestV1 {
        owned_iri_prefixes: vec![format!("{canonical_iri}#")],
        canonical_iri,
        alias: s(field(value, "alias")),
        title: None,
        description: None,
        registry: value.get("registry").map(s),
        outside_profile: None,
        provides: None,
        requires_cli: None,
        sources: ManifestSources {
            ontology: vec!["ontology.ttl".to_owned()],
            shapes: Vec::new(),
            competency_questions: Vec::new(),
        },
        citation_roots: Vec::new(),
        dependencies: items(field(value, "dependencies"))
            .iter()
            .map(|pair| (s(&items(pair)[0]), s(&items(pair)[1])))
            .collect(),
        lint: None,
        future_flags: None,
    }
}

fn limits(value: &JsonValue) -> DependencyResolverLimitOverrides {
    let get = |key: &str| value.get(key).map(number);
    DependencyResolverLimitOverrides {
        max_direct_dependencies: get("maxDirectDependencies"),
        max_alias_lookups: get("maxAliasLookups"),
        max_catalog_calls: get("maxCatalogCalls"),
        max_catalog_metadata_bytes: get("maxCatalogMetadataBytes"),
        max_releases_per_package: get("maxReleasesPerPackage"),
        max_packages: get("maxPackages"),
        max_edges: get("maxEdges"),
        max_constraints_per_package: get("maxConstraintsPerPackage"),
        max_conflict_bytes: get("maxConflictBytes"),
        max_search_states: get("maxSearchStates"),
    }
}

fn scripted(answer: Option<&JsonValue>) -> Result<Option<JsonValue>, RegistryError> {
    match answer {
        Some(value) if value.get("$throw") == Some(&JsonValue::Bool(true)) => {
            Err(RegistryError::Failure {
                code: "SCRIPTED_FAILURE".to_owned(),
                message: "scripted registry failure".to_owned(),
            })
        }
        Some(JsonValue::Null) | None => Ok(None),
        Some(value) => Ok(Some(value.clone())),
    }
}

struct Scripted<'a> {
    registry: &'a JsonValue,
    trace: RefCell<Vec<Vec<Option<String>>>>,
}

impl Scripted<'_> {
    fn record(&self, items: &[Option<&str>]) {
        self.trace
            .borrow_mut()
            .push(items.iter().map(|item| item.map(str::to_owned)).collect());
    }
}

impl DependencyCatalog for Scripted<'_> {
    fn resolve_alias(&self, origin: &str, alias: &str) -> Result<Option<JsonValue>, RegistryError> {
        self.record(&[Some("resolve-alias"), Some(origin), Some(alias)]);
        scripted(field(self.registry, "aliases").get(alias))
    }

    fn list_published(
        &self,
        origin: &str,
        canonical_iri: &str,
    ) -> Result<JsonValue, RegistryError> {
        self.record(&[Some("list-published"), Some(origin), Some(canonical_iri)]);
        match field(self.registry, "listings").get(canonical_iri) {
            None | Some(JsonValue::Null) => Ok(JsonValue::Array(Vec::new())),
            answer => scripted(answer).map(|value| value.unwrap_or(JsonValue::Null)),
        }
    }
}

impl RegistryReleaseIndexReader for Scripted<'_> {
    fn resolve_alias(&self, origin: &str, alias: &str) -> Result<Option<JsonValue>, RegistryError> {
        self.record(&[Some("resolve-alias"), Some(origin), Some(alias)]);
        scripted(field(self.registry, "aliases").get(alias))
    }

    fn list_page(
        &self,
        origin: &str,
        canonical_iri: &str,
        cursor: Option<&str>,
    ) -> Result<Option<JsonValue>, RegistryError> {
        self.record(&[Some("list-page"), Some(origin), Some(canonical_iri), cursor]);
        let key = format!("{canonical_iri} {}", cursor.unwrap_or(""));
        scripted(field(self.registry, "pages").get(&key))
    }

    fn get_exact_release(
        &self,
        _: &str,
        _: &str,
        _: &str,
    ) -> Result<Option<JsonValue>, RegistryError> {
        Err(RegistryError::Failure {
            code: "SCRIPTED_FAILURE".to_owned(),
            message: "scripted registry failure".to_owned(),
        })
    }
}

fn fixture(registry: &JsonValue) -> FixtureDependencyRegistry {
    FixtureDependencyRegistry::new(fixture_input(registry)).expect("fixture registry")
}

fn fixture_input(registry: &JsonValue) -> FixtureRegistryInput {
    FixtureRegistryInput {
        registry_origin: s(field(registry, "registryOrigin")),
        aliases: items(field(registry, "aliases"))
            .iter()
            .map(|item| CatalogAliasResolution {
                alias: s(field(item, "alias")),
                canonical_iri: s(field(item, "canonicalIri")),
            })
            .collect(),
        packages: items(field(registry, "packages"))
            .iter()
            .map(|item| FixtureRegistryPackage {
                canonical_iri: s(field(item, "canonicalIri")),
                version: s(field(item, "version")),
                archive_sha256: s(field(item, "archiveSha256")),
                manifest: decode_canonical_package_manifest(
                    format!("{}\n", field(item, "manifest").stringify_pretty(2)).as_bytes(),
                )
                .expect("fixture manifest"),
                archive: unhex(&s(field(item, "archive"))),
            })
            .collect(),
    }
}

fn cause_kind(error: &DependencyResolutionError) -> JsonValue {
    match error.cause.as_deref() {
        None => JsonValue::Null,
        Some(ResolutionCause::Registry(registry)) => {
            JsonValue::string(format!("registry:{}", registry.code()))
        }
        Some(ResolutionCause::Lockfile(lockfile)) => {
            JsonValue::string(format!("lockfile:{}", lockfile.code.as_str()))
        }
        Some(ResolutionCause::ReleaseIndex(index)) => {
            JsonValue::string(format!("release-index:{}", index.code.as_str()))
        }
        Some(ResolutionCause::PackageFormat { code, .. }) => {
            JsonValue::string(format!("package-format:{code}"))
        }
        Some(ResolutionCause::Other(_)) => JsonValue::string("other"),
    }
}

fn error_json(error: &DependencyResolutionError) -> JsonValue {
    let conflict = match &error.conflict {
        None => JsonValue::Null,
        Some(conflict) => JsonValue::object([
            ("canonicalIri", JsonValue::string(&conflict.canonical_iri)),
            ("depth", JsonValue::Number(conflict.depth as f64)),
            (
                "constraints",
                JsonValue::Array(
                    conflict
                        .constraints
                        .iter()
                        .map(|constraint| {
                            let source = match &constraint.source {
                                DependencyConstraintSource::Root { identifier } => {
                                    JsonValue::object([
                                        ("kind", JsonValue::string("root")),
                                        ("identifier", JsonValue::string(identifier)),
                                    ])
                                }
                                DependencyConstraintSource::PackageEdge {
                                    from_canonical_iri,
                                    from_version,
                                } => JsonValue::object([
                                    ("kind", JsonValue::string("package-edge")),
                                    ("fromCanonicalIri", JsonValue::string(from_canonical_iri)),
                                    ("fromVersion", JsonValue::string(from_version)),
                                ]),
                            };
                            let optional = |value: &Option<String>| {
                                value.as_ref().map_or(JsonValue::Null, JsonValue::string)
                            };
                            JsonValue::object([
                                ("source", source),
                                ("requested", JsonValue::string(&constraint.requested)),
                                ("exactVersion", optional(&constraint.exact_version)),
                                ("archiveSha256", optional(&constraint.archive_sha256)),
                            ])
                        })
                        .collect(),
                ),
            ),
        ]),
    };
    JsonValue::object([
        ("code", JsonValue::string(error.code.as_str())),
        ("message", JsonValue::string(&error.message)),
        ("conflict", conflict),
        (
            "frozenCanonicalIris",
            error
                .frozen_canonical_iris
                .as_ref()
                .map_or(JsonValue::Null, |iris| {
                    JsonValue::Array(iris.iter().map(JsonValue::string).collect())
                }),
        ),
        ("cause", cause_kind(error)),
    ])
}

fn trace_json(trace: Vec<Vec<Option<String>>>) -> JsonValue {
    JsonValue::Array(
        trace
            .into_iter()
            .map(|call| {
                JsonValue::Array(
                    call.into_iter()
                        .map(|item| item.map_or(JsonValue::Null, JsonValue::String))
                        .collect(),
                )
            })
            .collect(),
    )
}

fn fixture_trace(calls: Vec<FixtureRegistryCall>) -> Vec<Vec<Option<String>>> {
    calls
        .into_iter()
        .map(|call| match call {
            FixtureRegistryCall::ResolveAlias {
                registry_origin,
                alias,
            } => {
                vec![
                    Some("resolve-alias".to_owned()),
                    Some(registry_origin),
                    Some(alias),
                ]
            }
            FixtureRegistryCall::ListPublished {
                registry_origin,
                canonical_iri,
            } => vec![
                Some("list-published".to_owned()),
                Some(registry_origin),
                Some(canonical_iri),
            ],
            FixtureRegistryCall::FetchArchive {
                registry_origin,
                canonical_iri,
                version,
                archive_sha256,
            } => vec![
                Some("fetch-archive".to_owned()),
                Some(registry_origin),
                Some(canonical_iri),
                Some(version),
                Some(archive_sha256),
            ],
        })
        .collect()
}

#[test]
fn resolver_matches_typescript() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/goldens/resolver.jsonl");
    let text = std::fs::read_to_string(path).expect("golden");
    let mut mismatches = Vec::new();
    let mut count = 0;
    for line in text.lines() {
        count += 1;
        let case = JsonValue::parse(line).expect("golden line");
        let label = s(field(&case, "label"));
        let source = s(field(&case, "source"));
        let registry = field(&case, "registry");
        let manifest = manifest(field(&case, "manifest"));
        let toolchain = toolchain(field(&case, "toolchain"));
        let existing = match field(&case, "existingLock") {
            JsonValue::Null => None,
            other => Some(lock(other)),
        };
        let selection = match field(&case, "selection") {
            JsonValue::Null => None,
            other => Some(match s(field(other, "kind")).as_str() {
                "update-full-graph" => DependencySelectionPolicy::UpdateFullGraph,
                _ => DependencySelectionPolicy::UpdateTargetedFrozen {
                    identifier: s(field(other, "identifier")),
                },
            }),
        };
        let input = ResolveDependenciesInput {
            manifest: &manifest,
            toolchain: &toolchain,
            existing_lock: existing.as_ref(),
            selection: selection.as_ref(),
            limits: limits(field(&case, "limits")),
        };
        let (outcome, trace) = match source.as_str() {
            "unavailable" => (
                resolve_dependencies(&UnavailableDependencyRegistry, input),
                Vec::new(),
            ),
            "fixture" => {
                let registry = fixture(registry);
                let outcome = resolve_dependencies(&registry, input);
                (outcome, fixture_trace(registry.trace()))
            }
            "catalog" => {
                let scripted = Scripted {
                    registry,
                    trace: RefCell::new(Vec::new()),
                };
                let outcome = resolve_dependencies(&scripted, input);
                (outcome, scripted.trace.into_inner())
            }
            _ => {
                let scripted = Scripted {
                    registry,
                    trace: RefCell::new(Vec::new()),
                };
                let outcome = resolve_dependencies_from_release_index(&scripted, input);
                (outcome, scripted.trace.into_inner())
            }
        };
        let actual = match &outcome {
            Ok(resolved) => JsonValue::object([(
                "ok",
                JsonValue::object([("lockfileText", JsonValue::string(&resolved.lockfile_text))]),
            )]),
            Err(error) => JsonValue::object([("error", error_json(error))]),
        };
        let expected = field(&case, "result");
        if actual.stringify() != expected.stringify() {
            mismatches.push(format!(
                "{label}: result\n  expected {}\n  actual   {}",
                expected.stringify(),
                actual.stringify()
            ));
        }
        let actual_trace = trace_json(trace);
        if actual_trace.stringify() != field(&case, "trace").stringify() {
            mismatches.push(format!(
                "{label}: trace\n  expected {}\n  actual   {}",
                field(&case, "trace").stringify(),
                actual_trace.stringify()
            ));
        }
    }
    assert!(count > 200, "corpus too small: {count}");
    assert!(
        mismatches.is_empty(),
        "{} mismatches of {count} cases:\n{}",
        mismatches.len(),
        mismatches.join("\n")
    );
}

fn registry_error_json(error: &RegistryError) -> JsonValue {
    let name = match error {
        RegistryError::Unavailable => "DependencyRegistryUnavailableError",
        RegistryError::Failure { .. } => "LockfileError",
    };
    JsonValue::object([(
        "error",
        JsonValue::object([
            ("name", JsonValue::string(name)),
            ("code", JsonValue::string(error.code())),
            ("message", JsonValue::string(error.message())),
        ]),
    )])
}

fn lock_node(value: &JsonValue) -> LockPackageNode {
    LockPackageNode {
        canonical_iri: s(field(value, "canonicalIri")),
        version: s(field(value, "version")),
        archive_sha256: s(field(value, "archiveSha256")),
        dependencies: items(field(value, "dependencies"))
            .iter()
            .map(edge)
            .collect(),
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn operate<R: DependencyCatalog + DependencyArchiveReader>(
    registry: &R,
    operation: &JsonValue,
) -> JsonValue {
    let origin = s(field(operation, "origin"));
    let ok = |value: JsonValue| JsonValue::object([("ok", value)]);
    match s(field(operation, "op")).as_str() {
        "resolve-alias" => match registry.resolve_alias(&origin, &s(field(operation, "alias"))) {
            Ok(value) => ok(value.unwrap_or(JsonValue::Null)),
            Err(error) => registry_error_json(&error),
        },
        "list-published" => {
            match registry.list_published(&origin, &s(field(operation, "canonicalIri"))) {
                Ok(value) => ok(value),
                Err(error) => registry_error_json(&error),
            }
        }
        _ => match registry.fetch_archive(&origin, &lock_node(field(operation, "node"))) {
            Ok(None) => ok(JsonValue::Null),
            Ok(Some(bytes)) => ok(JsonValue::object([(
                "bytes",
                JsonValue::string(hex(&bytes)),
            )])),
            Err(error) => registry_error_json(&error),
        },
    }
}

fn fixture_calls_json(calls: Vec<FixtureRegistryCall>) -> JsonValue {
    JsonValue::Array(
        calls
            .into_iter()
            .map(|call| match call {
                FixtureRegistryCall::ResolveAlias {
                    registry_origin,
                    alias,
                } => JsonValue::object([
                    ("operation", JsonValue::string("resolve-alias")),
                    ("registryOrigin", JsonValue::String(registry_origin)),
                    ("alias", JsonValue::String(alias)),
                ]),
                FixtureRegistryCall::ListPublished {
                    registry_origin,
                    canonical_iri,
                } => JsonValue::object([
                    ("operation", JsonValue::string("list-published")),
                    ("registryOrigin", JsonValue::String(registry_origin)),
                    ("canonicalIri", JsonValue::String(canonical_iri)),
                ]),
                FixtureRegistryCall::FetchArchive {
                    registry_origin,
                    canonical_iri,
                    version,
                    archive_sha256,
                } => JsonValue::object([
                    ("operation", JsonValue::string("fetch-archive")),
                    ("registryOrigin", JsonValue::String(registry_origin)),
                    ("canonicalIri", JsonValue::String(canonical_iri)),
                    ("version", JsonValue::String(version)),
                    ("archiveSha256", JsonValue::String(archive_sha256)),
                ]),
            })
            .collect(),
    )
}

#[test]
fn registries_match_typescript() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/goldens/registry.jsonl");
    let text = std::fs::read_to_string(path).expect("golden");
    let mut mismatches = Vec::new();
    let mut count = 0;
    for line in text.lines() {
        count += 1;
        let case = JsonValue::parse(line).expect("golden line");
        let label = s(field(&case, "label"));
        let operations = items(field(&case, "operations"));
        let (construction, results, trace) = if s(field(&case, "kind")) == "unavailable" {
            let results = operations
                .iter()
                .map(|operation| operate(&UnavailableDependencyRegistry, operation))
                .collect();
            (
                JsonValue::object([("ok", JsonValue::Null)]),
                results,
                JsonValue::Null,
            )
        } else {
            match FixtureDependencyRegistry::new(fixture_input(field(&case, "input"))) {
                Ok(registry) => {
                    let results = operations
                        .iter()
                        .map(|operation| operate(&registry, operation))
                        .collect();
                    (
                        JsonValue::object([("ok", JsonValue::Null)]),
                        results,
                        fixture_calls_json(registry.trace()),
                    )
                }
                Err(error) => (
                    JsonValue::object([(
                        "error",
                        JsonValue::object([
                            (
                                "name",
                                JsonValue::string(if error.code.is_some() {
                                    "PackageCodecError"
                                } else {
                                    "TypeError"
                                }),
                            ),
                            (
                                "code",
                                error.code.map_or(JsonValue::Null, JsonValue::String),
                            ),
                            ("message", JsonValue::String(error.message)),
                        ]),
                    )]),
                    Vec::new(),
                    JsonValue::Null,
                ),
            }
        };
        let actual = JsonValue::object([
            ("construction", construction),
            ("results", JsonValue::Array(results)),
            ("trace", trace),
        ]);
        let expected = JsonValue::object([
            ("construction", field(&case, "construction").clone()),
            ("results", field(&case, "results").clone()),
            ("trace", field(&case, "trace").clone()),
        ]);
        if actual.stringify() != expected.stringify() {
            mismatches.push(format!(
                "{label}\n  expected {}\n  actual   {}",
                expected.stringify(),
                actual.stringify()
            ));
        }
    }
    assert!(count >= 10, "corpus too small: {count}");
    assert!(
        mismatches.is_empty(),
        "{} mismatches of {count} cases:\n{}",
        mismatches.len(),
        mismatches.join("\n")
    );
}
