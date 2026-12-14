//! `ManifestV1` (schema.ts): the normalized project manifest. Records are ordered vectors in the key order the
//! TypeScript object has after normalization (JavaScript puts integer-like keys first, ascending, then the others in
//! insertion order).

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutsideProfilePolicy {
    Refuse,
    Report,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LintSeverity {
    Off,
    Warn,
    Error,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManifestSources {
    pub ontology: Vec<String>,
    pub shapes: Vec<String>,
    pub competency_questions: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManifestLint {
    pub rules: Vec<(String, LintSeverity)>,
    pub allowed_imports: Option<Vec<(String, String)>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManifestV1 {
    pub canonical_iri: String,
    pub alias: String,
    pub owned_iri_prefixes: Vec<String>,
    pub title: Option<String>,
    pub description: Option<String>,
    pub registry: Option<String>,
    pub outside_profile: Option<OutsideProfilePolicy>,
    pub provides: Option<Vec<String>>,
    /// `requires.cli`.
    pub requires_cli: Option<String>,
    pub sources: ManifestSources,
    pub citation_roots: Vec<(String, String)>,
    pub dependencies: Vec<(String, String)>,
    pub lint: Option<ManifestLint>,
    pub future_flags: Option<Vec<(String, bool)>>,
}
