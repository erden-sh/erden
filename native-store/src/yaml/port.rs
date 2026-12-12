//! Placeholder until the port lands: every document is refused with one error.

use super::{Document, ToJsError, Value, YamlError};

/// `parseDocument(text, { prettyErrors: false, strict: true, uniqueKeys: true, version: '1.2' })`.
pub fn parse_document(_text: &str) -> Document {
    Document {
        contents: None,
        errors: vec![YamlError {
            code: "UNIMPLEMENTED".to_owned(),
            message: "the YAML port has not landed".to_owned(),
            pos: (0, 0),
        }],
        warnings: Vec::new(),
        comment: None,
        comment_before: None,
    }
}

/// `document.toJS({ maxAliasCount })`.
pub fn to_js(_document: &Document, _max_alias_count: i64) -> Result<Value, ToJsError> {
    Err(ToJsError {
        message: "the YAML port has not landed".to_owned(),
    })
}
