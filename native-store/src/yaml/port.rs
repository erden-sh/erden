//! `parseDocument` (public-api.js): lexer, parser and composer over the text's UTF-16 code units, keeping the
//! first document and flagging a second one.

use super::compose::Composer;
use super::cst::Parser;
use super::lexer::Lexer;
use super::{Document, ToJsError, Value, YamlError};

/// Texts past this many code units are parsed on a thread with a large stack, so deep nesting cannot overflow the
/// caller's.
const BIG_STACK_THRESHOLD: usize = 16 * 1024;
const BIG_STACK_SIZE: usize = 512 * 1024 * 1024;

fn on_big_stack<T: Send>(run: impl FnOnce() -> T + Send) -> T {
    std::thread::scope(|scope| {
        std::thread::Builder::new()
            .stack_size(BIG_STACK_SIZE)
            .spawn_scoped(scope, run)
            .expect("spawn the YAML thread")
            .join()
            .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
    })
}

/// `parseDocument(text, { prettyErrors: false, strict: true, uniqueKeys: true, version: '1.2' })`.
pub fn parse_document(text: &str) -> Document {
    let units: Vec<u16> = text.encode_utf16().collect();
    if units.len() <= BIG_STACK_THRESHOLD {
        parse_units(&units)
    } else {
        on_big_stack(|| parse_units(&units))
    }
}

fn parse_units(text: &[u16]) -> Document {
    let len = text.len();
    // The lexer's control characters (document, flow end, scalar) are addressed past the text.
    let mut buf = Vec::with_capacity(len + 3);
    buf.extend_from_slice(text);
    buf.extend_from_slice(&[0x02, 0x18, 0x1f]);
    let lexemes = Lexer::new(&buf[..len], len).lex();
    let tokens = Parser::new(&buf).parse(&lexemes, len);
    let mut composer = Composer::new(&buf);
    let mut second = None;
    for token in &tokens {
        composer.next(token);
        if composer.yielded.len() >= 2 {
            second = Some(composer.yielded[1].range);
            break;
        }
    }
    if second.is_none() {
        composer.end(len);
        if composer.yielded.len() >= 2 {
            second = Some(composer.yielded[1].range);
        }
    }
    let mut first = composer.yielded.swap_remove(0);
    if let Some(range) = second {
        first.errors.push(YamlError {
            code: "MULTIPLE_DOCS".to_owned(),
            message: "Source contains multiple documents; please use YAML.parseAllDocuments()"
                .to_owned(),
            pos: (range.0, range.1),
        });
    }
    Document {
        contents: first.contents,
        errors: first.errors,
        warnings: first.warnings,
        comment: first.comment,
        comment_before: first.comment_before,
    }
}

/// `document.toJS({ maxAliasCount })`.
pub fn to_js(document: &Document, max_alias_count: i64) -> Result<Value, ToJsError> {
    if document
        .contents
        .as_ref()
        .is_some_and(|node| node.range.2 > BIG_STACK_THRESHOLD)
    {
        on_big_stack(|| super::tojs::to_js(document, max_alias_count))
    } else {
        super::tojs::to_js(document, max_alias_count)
    }
}
