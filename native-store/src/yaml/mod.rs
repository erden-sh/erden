// Ported code: part of the port of yaml 2.9.1 (the `yaml` package, https://github.com/eemeli/yaml),
// Copyright Eemeli Aro, under the ISC License. The license text is in
// native-cli/qualification/ported/yaml@2.9.1/LICENSE (PORTED.json).
//! A port of the `yaml` npm package (eemeli/yaml 2.9.1, ISC) as Erden calls it: `parseDocument(text, { prettyErrors:
//! false, strict: true, uniqueKeys: true, version: '1.2' })` with the core schema, then `document.toJS({ maxAliasCount
//! })`. The lock codec and the YAML manifest parser both rest on it, so the errors, warnings, node decorations
//! (anchors, tags, comments) and ranges must be the package's own.
//!
//! Offsets are JavaScript string indices (UTF-16 code units into the text), as the package reports them.
//!
//! The port is structural: `lexer` (parse/lexer.js), `cst` (parse/parser.js) and `compose` (compose/*.js) run over
//! the text's UTF-16 code units, and `tojs` follows nodes/toJS.js. An explicit `%YAML 1.1` selects the package's
//! YAML 1.1 schema, as it does there. `tests/yaml_differential.rs` replays a captured
//! corpus against the package. Known divergences, none of which Erden's callers reach (both refuse documents with
//! errors, tags or non-string keys before `toJS`):
//! - `toJS` of a map key that is a collection or an alias: the package stringifies the key node as flow YAML (with
//!   its quoting, tags and anchors); the port writes a plain approximation.
//! - `toJS` of an alias inside its own anchored collection: the package builds a cyclic value; the port fails with
//!   a "Cyclic alias references" error.
//! - Nesting deep enough to overflow V8's stack makes the package report `RESOURCE_EXHAUSTION` at a depth that
//!   depends on the engine and its JIT state (seen from about 1000 nested collections in a warmed-up process to
//!   about 1870 in a fresh one); the port reports it, with the same code and message, past 1500 nested
//!   collections, so documents nested between about 1000 and 1870 levels can differ either way. Deep documents
//!   are composed on a large-stack thread and the parser loops where the package recurses, so no depth overflows
//!   the caller's stack.
//! - The values of `!!timestamp`, `!!merge`, `!!set` and `!!omap` are reported as [`ScalarValue::Opaque`] /
//!   [`Value::Opaque`] with their JavaScript class, not built; `!!merge` keys do merge. A `!!binary` value is the
//!   bytes of the `Buffer` the package builds ([`ScalarValue::Bytes`] / [`Value::Bytes`]).
//! - A string with a lone surrogate (only a `\u` escape makes one) is [`ScalarValue::IllFormed`] /
//!   [`Value::IllFormed`], its UTF-16 code units; a map key is a [`Key`], UTF-16 as JavaScript holds it.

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
    /// A value of a known YAML 1.1 tag that the package builds as an object, named by its class: `Date`
    /// (`!!timestamp`) or `Symbol` (`!!merge`).
    Opaque(String),
    /// A `!!binary` value: the bytes of `Buffer.from(source, 'base64')`.
    Bytes(Vec<u8>),
    /// A string that is not well formed (it holds a lone surrogate): its UTF-16 code units.
    IllFormed(Vec<u16>),
}

/// A JavaScript property name: UTF-16 code units, which may hold a lone surrogate.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Key(pub Vec<u16>);

impl Key {
    pub fn new(text: &str) -> Self {
        Key(text.encode_utf16().collect())
    }

    /// The name with each lone surrogate as U+FFFD.
    pub fn lossy(&self) -> String {
        String::from_utf16_lossy(&self.0)
    }
}

impl PartialEq<str> for Key {
    fn eq(&self, other: &str) -> bool {
        self.0.iter().copied().eq(other.encode_utf16())
    }
}

impl PartialEq<&str> for Key {
    fn eq(&self, other: &&str) -> bool {
        *self == **other
    }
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
#[allow(clippy::large_enum_variant)]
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
    /// `node.flow`: a flow collection (`{…}`, `[…]`, or the single-pair map of `[a: b]`).
    pub flow: bool,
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
    Map(Vec<(Key, Value)>),
    /// A value that is not plain data, named by its class: `Date`, `Symbol`, `Set` (`!!set`) or `Map` (`!!omap`).
    Opaque(String),
    /// A `Buffer` (`!!binary`), with its bytes: an object whose own enumerable properties are its indexes.
    Bytes(Vec<u8>),
    /// A string with a lone surrogate: its UTF-16 code units.
    IllFormed(Vec<u16>),
}

/// The error `toJS` throws (for example an alias count past `maxAliasCount`): its message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToJsError {
    pub message: String,
}

mod compose;
mod cst;
mod lexer;
mod port;
mod tojs;

pub use port::{parse_document, to_js};
