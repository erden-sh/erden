// Ported code: part of the port of yaml 2.9.1 (the `yaml` package, https://github.com/eemeli/yaml),
// Copyright Eemeli Aro, under the ISC License. The license text is in
// native-cli/qualification/ported/yaml@2.9.1/LICENSE (PORTED.json).
//! `parseDocument` (public-api.js): lexer, parser and composer over the text's UTF-16 code units, keeping the
//! first document and flagging a second one.

use super::compose::Composer;
use super::cst::{Parser, Tok};
use super::lexer::Lexer;
use super::{Document, ToJsError, Value, YamlError};

/// Token trees deeper than this are composed on a thread with a large stack, so deep nesting cannot overflow the
/// caller's.
const BIG_STACK_DEPTH: usize = 64;
const BIG_STACK_SIZE: usize = 256 * 1024 * 1024;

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

/// The nesting depth of a token tree, counted without recursion.
fn token_depth(tokens: &[Tok]) -> usize {
    let mut pending: Vec<(&Tok, usize)> = tokens.iter().map(|token| (token, 1)).collect();
    let mut max = 0;
    while let Some((token, depth)) = pending.pop() {
        max = max.max(depth);
        let children: Vec<&Option<Box<Tok>>> = match token {
            Tok::Document(doc) => vec![&doc.value],
            Tok::BlockMap(coll) | Tok::BlockSeq(coll) => coll
                .items
                .iter()
                .flat_map(|item| [&item.key, &item.value])
                .collect(),
            Tok::Flow(flow) => flow
                .items
                .iter()
                .flat_map(|item| [&item.key, &item.value])
                .collect(),
            _ => Vec::new(),
        };
        pending.extend(
            children
                .into_iter()
                .flatten()
                .map(|child| (&**child, depth + 1)),
        );
    }
    max
}

/// The nesting depth of a node, counted without recursion.
fn node_depth(node: &super::Node) -> usize {
    use super::{NodeKind, SeqItem};
    let mut pending = vec![(node, 1)];
    let mut max = 0;
    while let Some((node, depth)) = pending.pop() {
        max = max.max(depth);
        match &node.kind {
            NodeKind::Map(pairs) => pairs.iter().for_each(|pair| {
                pending.push((&pair.key, depth + 1));
                if let Some(value) = &pair.value {
                    pending.push((value, depth + 1));
                }
            }),
            NodeKind::Seq(items) => items.iter().for_each(|item| match item {
                SeqItem::Node(node) => pending.push((node, depth + 1)),
                SeqItem::Pair(pair) => {
                    pending.push((&pair.key, depth + 1));
                    if let Some(value) = &pair.value {
                        pending.push((value, depth + 1));
                    }
                }
            }),
            _ => {}
        }
    }
    max
}

/// `parseDocument(text, { prettyErrors: false, strict: true, uniqueKeys: true, version: '1.2' })`.
pub fn parse_document(text: &str) -> Document {
    let units: Vec<u16> = text.encode_utf16().collect();
    let len = units.len();
    // The lexer's control characters (document, flow end, scalar) are addressed past the text.
    let mut buf = units;
    buf.extend_from_slice(&[0x02, 0x18, 0x1f]);
    let lexemes = Lexer::new(&buf[..len], len).lex();
    let tokens = Parser::new(&buf).parse(&lexemes, len);
    if token_depth(&tokens) > BIG_STACK_DEPTH {
        on_big_stack(|| compose(&buf, len, tokens))
    } else {
        compose(&buf, len, tokens)
    }
}

fn compose(buf: &[u16], len: usize, tokens: Vec<Tok>) -> Document {
    let mut composer = Composer::new(buf);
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
        .is_some_and(|node| node_depth(node) > BIG_STACK_DEPTH)
    {
        on_big_stack(|| super::tojs::to_js(document, max_alias_count))
    } else {
        super::tojs::to_js(document, max_alias_count)
    }
}
