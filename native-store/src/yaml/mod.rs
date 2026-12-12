//! A port of the `yaml` npm package (eemeli/yaml 2.9.1, ISC) as Erden calls it: `parseDocument(text, { prettyErrors:
//! false, strict: true, uniqueKeys: true, version: '1.2' })` with the core schema, then `document.toJS({ maxAliasCount
//! })`. The lock codec and the YAML manifest parser both rest on it, so the errors, warnings, node decorations
//! (anchors, tags, comments) and ranges must be the package's own.
//!
//! Offsets are JavaScript string indices (UTF-16 code units into the text), as the package reports them.

/// A parse error or warning: `YAMLError.code` (such as `DUPLICATE_KEY`), its `message` (as with `prettyErrors:
/// false`) and `pos`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct YamlError {
    pub code: String,
    pub message: String,
    pub pos: (usize, usize),
}

/// A resolved scalar value under the YAML 1.2 core schema.
#[derive(Debug, Clone, PartialEq)]
pub enum ScalarValue {
    Null,
    Bool(bool),
    /// Integers and floats are JavaScript numbers (`intAsBigInt` is false).
    Number(f64),
    String(String),
}

/// `Pair`: a mapping entry. `value` is None where the package has `pair.value === null`.
#[derive(Debug, Clone, PartialEq)]
pub struct Pair {
    pub key: Node,
    pub value: Option<Node>,
    pub comment: Option<String>,
    pub comment_before: Option<String>,
}

/// An item of a `YAMLSeq`: a node, or a pair (a single-pair flow mapping such as `[a: b]`).
#[derive(Debug, Clone, PartialEq)]
pub enum SeqItem {
    Node(Node),
    Pair(Pair),
}

#[derive(Debug, Clone, PartialEq)]
pub enum NodeKind {
    Scalar(ScalarValue),
    Map(Vec<Pair>),
    Seq(Vec<SeqItem>),
    /// `Alias` with its source anchor name.
    Alias(String),
}

/// A node with the decorations the package keeps on it.
#[derive(Debug, Clone, PartialEq)]
pub struct Node {
    pub kind: NodeKind,
    pub anchor: Option<String>,
    pub tag: Option<String>,
    pub comment: Option<String>,
    pub comment_before: Option<String>,
    /// `node.range`: start, value end, node end.
    pub range: (usize, usize, usize),
}

/// `Document` after composition.
#[derive(Debug, Clone, PartialEq)]
pub struct Document {
    pub contents: Option<Node>,
    pub errors: Vec<YamlError>,
    pub warnings: Vec<YamlError>,
    pub comment: Option<String>,
    pub comment_before: Option<String>,
}

/// The value `document.toJS()` builds. Mappings keep the package's insertion order (the caller applies JavaScript's
/// integer-key ordering where it matters); a key is the string JavaScript would use as the property name.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Null,
    Bool(bool),
    Number(f64),
    String(String),
    Seq(Vec<Value>),
    Map(Vec<(String, Value)>),
}

/// The error `toJS` throws (for example an alias count past `maxAliasCount`): its message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToJsError {
    pub message: String,
}

mod port;

pub use port::{parse_document, to_js};
