// Ported code: part of the port of yaml 2.9.1 (the `yaml` package, https://github.com/eemeli/yaml),
// Copyright Eemeli Aro, under the ISC License. The license text is in
// native-cli/qualification/ported/yaml@2.9.1/LICENSE (PORTED.json).
//! `Parser` (parse/parser.js): lexemes to CST tokens. The package's tokens are mutable objects shared by reference;
//! here they are owned values on the parser stack, moved into their parent when popped.

use super::lexer::Lexeme;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum TT {
    ByteOrderMark,
    DocMode,
    FlowErrorEnd,
    Scalar,
    DocStart,
    DocEnd,
    Newline,
    SeqItemInd,
    ExplicitKeyInd,
    MapValueInd,
    FlowMapStart,
    FlowMapEnd,
    FlowSeqStart,
    FlowSeqEnd,
    Comma,
    Space,
    Comment,
    DirectiveLine,
    Alias,
    Anchor,
    Tag,
    SingleQuotedScalar,
    DoubleQuotedScalar,
    BlockScalarHeader,
}

impl TT {
    pub fn name(self) -> &'static str {
        match self {
            TT::ByteOrderMark => "byte-order-mark",
            TT::DocMode => "doc-mode",
            TT::FlowErrorEnd => "flow-error-end",
            TT::Scalar => "scalar",
            TT::DocStart => "doc-start",
            TT::DocEnd => "doc-end",
            TT::Newline => "newline",
            TT::SeqItemInd => "seq-item-ind",
            TT::ExplicitKeyInd => "explicit-key-ind",
            TT::MapValueInd => "map-value-ind",
            TT::FlowMapStart => "flow-map-start",
            TT::FlowMapEnd => "flow-map-end",
            TT::FlowSeqStart => "flow-seq-start",
            TT::FlowSeqEnd => "flow-seq-end",
            TT::Comma => "comma",
            TT::Space => "space",
            TT::Comment => "comment",
            TT::DirectiveLine => "directive-line",
            TT::Alias => "alias",
            TT::Anchor => "anchor",
            TT::Tag => "tag",
            TT::SingleQuotedScalar => "single-quoted-scalar",
            TT::DoubleQuotedScalar => "double-quoted-scalar",
            TT::BlockScalarHeader => "block-scalar-header",
        }
    }
}

/// A slice `[start, end)` of the extended buffer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Src {
    pub start: usize,
    pub end: usize,
}

impl Src {
    pub fn len(self) -> usize {
        self.end - self.start
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct SourceToken {
    pub ty: TT,
    pub offset: usize,
    pub indent: usize,
    pub src: Src,
}

#[derive(Debug, Clone, Default)]
pub(super) struct Item {
    pub start: Vec<SourceToken>,
    pub explicit_key: bool,
    pub key: Option<Box<Tok>>,
    pub sep: Option<Vec<SourceToken>>,
    pub value: Option<Box<Tok>>,
}

#[derive(Debug, Clone)]
pub(super) struct FlowScalarTok {
    pub ty: TT,
    pub offset: usize,
    pub indent: usize,
    pub src: Src,
    pub end: Option<Vec<SourceToken>>,
}

#[derive(Debug, Clone)]
pub(super) struct BlockScalarTok {
    pub offset: usize,
    pub indent: usize,
    pub props: Vec<Tok>,
    pub src: Src,
}

#[derive(Debug, Clone)]
pub(super) struct CollTok {
    pub offset: usize,
    pub indent: usize,
    pub items: Vec<Item>,
}

#[derive(Debug, Clone)]
pub(super) struct FlowTok {
    pub offset: usize,
    pub indent: usize,
    pub start: SourceToken,
    pub items: Vec<Item>,
    pub end: Vec<SourceToken>,
}

#[derive(Debug, Clone)]
pub(super) struct DocTok {
    pub offset: usize,
    pub start: Vec<SourceToken>,
    pub value: Option<Box<Tok>>,
    pub end: Option<Vec<SourceToken>>,
}

#[derive(Debug, Clone)]
pub(super) struct DocEndTok {
    pub offset: usize,
    pub src: Src,
    pub end: Option<Vec<SourceToken>>,
}

#[derive(Debug, Clone)]
pub(super) enum Tok {
    Source(SourceToken),
    Directive {
        offset: usize,
        src: Src,
    },
    Error {
        offset: usize,
        message: String,
        src: Src,
    },
    Document(DocTok),
    DocEnd(DocEndTok),
    FlowScalar(FlowScalarTok),
    BlockScalar(BlockScalarTok),
    BlockMap(CollTok),
    BlockSeq(CollTok),
    Flow(FlowTok),
}

impl Tok {
    pub fn type_name(&self) -> &'static str {
        match self {
            Tok::Source(st) => st.ty.name(),
            Tok::Directive { .. } => "directive",
            Tok::Error { .. } => "error",
            Tok::Document(_) => "document",
            Tok::DocEnd(_) => "doc-end",
            Tok::FlowScalar(fs) => fs.ty.name(),
            Tok::BlockScalar(_) => "block-scalar",
            Tok::BlockMap(_) => "block-map",
            Tok::BlockSeq(_) => "block-seq",
            Tok::Flow(_) => "flow-collection",
        }
    }

    pub fn offset(&self) -> usize {
        match self {
            Tok::Source(st) => st.offset,
            Tok::Directive { offset, .. } | Tok::Error { offset, .. } => *offset,
            Tok::Document(d) => d.offset,
            Tok::DocEnd(d) => d.offset,
            Tok::FlowScalar(f) => f.offset,
            Tok::BlockScalar(b) => b.offset,
            Tok::BlockMap(c) | Tok::BlockSeq(c) => c.offset,
            Tok::Flow(f) => f.offset,
        }
    }

    /// `token.source` when it is a string.
    pub fn source(&self) -> Option<Src> {
        match self {
            Tok::Source(st) => Some(st.src),
            Tok::Directive { src, .. } | Tok::Error { src, .. } => Some(*src),
            Tok::DocEnd(d) => Some(d.src),
            Tok::FlowScalar(f) => Some(f.src),
            Tok::BlockScalar(b) => Some(b.src),
            _ => None,
        }
    }

    /// `'indent' in token ? token.indent : undefined`.
    pub fn indent(&self) -> Option<usize> {
        match self {
            Tok::Source(st) => Some(st.indent),
            Tok::FlowScalar(f) => Some(f.indent),
            Tok::BlockScalar(b) => Some(b.indent),
            Tok::BlockMap(c) | Tok::BlockSeq(c) => Some(c.indent),
            Tok::Flow(f) => Some(f.indent),
            _ => None,
        }
    }

    fn set_indent(&mut self, indent: usize) {
        match self {
            Tok::BlockScalar(b) => b.indent = indent,
            Tok::Flow(f) => f.indent = indent,
            _ => {}
        }
    }

    fn is_flow_token(&self) -> bool {
        match self {
            Tok::FlowScalar(f) => matches!(
                f.ty,
                TT::Alias | TT::Scalar | TT::SingleQuotedScalar | TT::DoubleQuotedScalar
            ),
            Tok::Flow(_) => true,
            _ => false,
        }
    }

    /// The `end` array of a token that has one.
    fn end_mut(&mut self) -> Option<&mut Vec<SourceToken>> {
        match self {
            Tok::FlowScalar(f) => f.end.as_mut(),
            Tok::Flow(f) => Some(&mut f.end),
            Tok::Document(d) => d.end.as_mut(),
            Tok::DocEnd(d) => d.end.as_mut(),
            _ => None,
        }
    }
}

fn includes_token(list: &[SourceToken], ty: TT) -> bool {
    list.iter().any(|t| t.ty == ty)
}

fn find_non_empty_index(list: &[SourceToken]) -> isize {
    list.iter()
        .position(|t| !matches!(t.ty, TT::Space | TT::Comment | TT::Newline))
        .map_or(-1, |i| i as isize)
}

fn get_first_key_start_props(prev: &mut Vec<SourceToken>) -> Vec<SourceToken> {
    if prev.is_empty() {
        return Vec::new();
    }
    let mut i = prev.len() as isize;
    loop {
        i -= 1;
        if i < 0 {
            break;
        }
        match prev[i as usize].ty {
            TT::DocStart | TT::ExplicitKeyInd | TT::MapValueInd | TT::SeqItemInd | TT::Newline => {
                break;
            }
            _ => {}
        }
    }
    loop {
        i += 1;
        if (i as usize) < prev.len() && prev[i as usize].ty == TT::Space {
            continue;
        }
        break;
    }
    let at = (i.max(0) as usize).min(prev.len());
    prev.split_off(at)
}

fn fix_flow_seq_items(fc: &mut FlowTok) {
    if fc.start.ty != TT::FlowSeqStart {
        return;
    }
    for it in &mut fc.items {
        if let Some(sep) = &it.sep
            && it.value.is_none()
            && !includes_token(&it.start, TT::ExplicitKeyInd)
            && !includes_token(sep, TT::MapValueInd)
        {
            let sep = it.sep.take().unwrap_or_default();
            if let Some(key) = it.key.take() {
                it.value = Some(key);
            }
            match &mut it.value {
                Some(value) if value.is_flow_token() => {
                    if let Some(end) = value.end_mut() {
                        end.extend(sep);
                    } else if let Tok::FlowScalar(f) = &mut **value {
                        f.end = Some(sep);
                    }
                }
                _ => it.start.extend(sep),
            }
        }
    }
}

pub(super) struct Parser<'a> {
    buf: &'a [u16],
    at_new_line: bool,
    at_scalar: bool,
    indent: usize,
    offset: usize,
    on_key_line: bool,
    stack: Vec<Tok>,
    source: Src,
    ty: TT,
    /// Set by a handler whose package code ends in `yield* this.step()`.
    again: bool,
    pub out: Vec<Tok>,
}

pub(super) fn token_type(buf: &[u16], src: Src, control: usize) -> Option<TT> {
    let s = &buf[src.start..src.end];
    if src.len() == 1 {
        if src.start == control {
            return Some(TT::DocMode);
        }
        if src.start == control + 1 {
            return Some(TT::FlowErrorEnd);
        }
        if src.start == control + 2 {
            return Some(TT::Scalar);
        }
    }
    match s {
        [0xfeff] => return Some(TT::ByteOrderMark),
        [0x2d, 0x2d, 0x2d] => return Some(TT::DocStart),
        [0x2e, 0x2e, 0x2e] => return Some(TT::DocEnd),
        [] | [0x0a] | [0x0d, 0x0a] => return Some(TT::Newline),
        [0x2d] => return Some(TT::SeqItemInd),
        [0x3f] => return Some(TT::ExplicitKeyInd),
        [0x3a] => return Some(TT::MapValueInd),
        [0x7b] => return Some(TT::FlowMapStart),
        [0x7d] => return Some(TT::FlowMapEnd),
        [0x5b] => return Some(TT::FlowSeqStart),
        [0x5d] => return Some(TT::FlowSeqEnd),
        [0x2c] => return Some(TT::Comma),
        _ => {}
    }
    match s.first() {
        Some(0x20 | 0x09) => Some(TT::Space),
        Some(0x23) => Some(TT::Comment),
        Some(0x25) => Some(TT::DirectiveLine),
        Some(0x2a) => Some(TT::Alias),
        Some(0x26) => Some(TT::Anchor),
        Some(0x21) => Some(TT::Tag),
        Some(0x27) => Some(TT::SingleQuotedScalar),
        Some(0x22) => Some(TT::DoubleQuotedScalar),
        Some(0x7c | 0x3e) => Some(TT::BlockScalarHeader),
        _ => None,
    }
}

impl<'a> Parser<'a> {
    pub fn new(buf: &'a [u16]) -> Self {
        Parser {
            buf,
            at_new_line: true,
            at_scalar: false,
            indent: 0,
            offset: 0,
            on_key_line: false,
            stack: Vec::new(),
            source: Src { start: 0, end: 0 },
            ty: TT::Newline,
            again: false,
            out: Vec::new(),
        }
    }

    /// `parse(source)`: every lexeme, then `end()`.
    pub fn parse(mut self, lexemes: &[Lexeme], control: usize) -> Vec<Tok> {
        for lexeme in lexemes {
            self.next(
                Src {
                    start: lexeme.start,
                    end: lexeme.end,
                },
                control,
            );
        }
        while !self.stack.is_empty() {
            self.pop(None);
        }
        self.out
    }

    fn next(&mut self, source: Src, control: usize) {
        self.source = source;
        if self.at_scalar {
            self.at_scalar = false;
            self.step();
            self.offset += source.len();
            return;
        }
        let Some(ty) = token_type(self.buf, source, control) else {
            let message = format!(
                "Not a YAML token: {}",
                String::from_utf16_lossy(&self.buf[source.start..source.end])
            );
            let error = Tok::Error {
                offset: self.offset,
                message,
                src: source,
            };
            self.pop(Some(error));
            self.offset += source.len();
            return;
        };
        if ty == TT::Scalar {
            self.at_new_line = false;
            self.at_scalar = true;
            self.ty = TT::Scalar;
            return;
        }
        self.ty = ty;
        self.step();
        match ty {
            TT::Newline => {
                self.at_new_line = true;
                self.indent = 0;
            }
            TT::Space => {
                if self.at_new_line && self.buf[source.start] == 0x20 {
                    self.indent += source.len();
                }
            }
            TT::ExplicitKeyInd | TT::MapValueInd | TT::SeqItemInd => {
                if self.at_new_line {
                    self.indent += source.len();
                }
            }
            TT::DocMode | TT::FlowErrorEnd => return,
            _ => self.at_new_line = false,
        }
        self.offset += source.len();
    }

    fn source_token(&self) -> SourceToken {
        SourceToken {
            ty: self.ty,
            offset: self.offset,
            indent: self.indent,
            src: self.source,
        }
    }

    fn emit(&mut self, tok: Tok) {
        self.out.push(tok);
    }

    /// `*step()`. The package recurses once per level that a token closes; the port loops instead.
    fn step(&mut self) {
        loop {
            self.again = false;
            self.step_once();
            if !self.again {
                break;
            }
        }
    }

    fn step_once(&mut self) {
        let top_is_doc_end = matches!(self.stack.last(), Some(Tok::DocEnd(_)));
        if self.ty == TT::DocEnd && !top_is_doc_end {
            while !self.stack.is_empty() {
                self.pop(None);
            }
            self.stack.push(Tok::DocEnd(DocEndTok {
                offset: self.offset,
                src: self.source,
                end: None,
            }));
            return;
        }
        let Some(top) = self.stack.last() else {
            return self.stream();
        };
        match top {
            Tok::Document(_) => self.document(),
            Tok::FlowScalar(_) => self.scalar(),
            Tok::BlockScalar(_) => self.block_scalar(),
            Tok::BlockMap(_) => self.block_map(),
            Tok::BlockSeq(_) => self.block_sequence(),
            Tok::Flow(_) => self.flow_collection(),
            Tok::DocEnd(_) => self.document_end(),
            _ => self.pop(None),
        }
    }

    fn pop(&mut self, error: Option<Tok>) {
        let mut token = match error {
            Some(error) => error,
            None => match self.stack.pop() {
                Some(token) => token,
                None => {
                    let error = Tok::Error {
                        offset: self.offset,
                        message: "Tried to pop an empty stack".to_owned(),
                        src: Src { start: 0, end: 0 },
                    };
                    self.emit(error);
                    return;
                }
            },
        };
        let Some(top) = self.stack.last_mut() else {
            self.emit(token);
            return;
        };
        if matches!(token, Tok::BlockScalar(_)) {
            token.set_indent(top.indent().unwrap_or(0));
        } else if matches!(token, Tok::Flow(_)) && matches!(top, Tok::Document(_)) {
            token.set_indent(0);
        }
        if let Tok::Flow(fc) = &mut token {
            fix_flow_seq_items(fc);
        }
        let top_is_container =
            matches!(top, Tok::Document(_) | Tok::BlockMap(_) | Tok::BlockSeq(_));
        // The trailing empty item of a popped block collection moves to its parent, after the assignment below.
        let mut moved: Option<Vec<SourceToken>> = None;
        let mut take_trailing = |token: &mut Tok| {
            if !top_is_container {
                return;
            }
            if let Tok::BlockMap(c) | Tok::BlockSeq(c) = token {
                let indent = c.indent;
                if let Some(last) = c.items.last()
                    && last.sep.is_none()
                    && last.value.is_none()
                    && !last.start.is_empty()
                    && find_non_empty_index(&last.start) == -1
                    && (indent == 0
                        || last
                            .start
                            .iter()
                            .all(|st| st.ty != TT::Comment || st.indent < indent))
                {
                    moved = c.items.pop().map(|item| item.start);
                }
            }
        };
        match top {
            Tok::Document(doc) => {
                take_trailing(&mut token);
                doc.value = Some(Box::new(token));
                if let Some(start) = moved {
                    doc.end = Some(start);
                }
            }
            Tok::BlockScalar(bs) => {
                bs.props.push(token);
            }
            Tok::BlockMap(map) => {
                let it = map.items.last_mut().expect("block map item");
                if it.value.is_some() {
                    map.items.push(Item {
                        key: Some(Box::new(token)),
                        sep: Some(Vec::new()),
                        ..Item::default()
                    });
                    self.on_key_line = true;
                } else if it.sep.is_some() {
                    take_trailing(&mut token);
                    it.value = Some(Box::new(token));
                    if let Some(start) = moved {
                        map.items.push(Item {
                            start,
                            ..Item::default()
                        });
                    }
                } else {
                    it.key = Some(Box::new(token));
                    it.sep = Some(Vec::new());
                    self.on_key_line = !it.explicit_key;
                }
            }
            Tok::BlockSeq(seq) => {
                take_trailing(&mut token);
                let it = seq.items.last_mut().expect("block seq item");
                if it.value.is_some() {
                    seq.items.push(Item {
                        value: Some(Box::new(token)),
                        ..Item::default()
                    });
                } else {
                    it.value = Some(Box::new(token));
                }
                if let Some(start) = moved {
                    seq.items.push(Item {
                        start,
                        ..Item::default()
                    });
                }
            }
            Tok::Flow(fc) => match fc.items.last_mut() {
                Some(it) if it.value.is_none() => {
                    if it.sep.is_some() {
                        it.value = Some(Box::new(token));
                    } else {
                        it.key = Some(Box::new(token));
                        it.sep = Some(Vec::new());
                    }
                }
                _ => fc.items.push(Item {
                    key: Some(Box::new(token)),
                    sep: Some(Vec::new()),
                    ..Item::default()
                }),
            },
            _ => {
                self.pop(None);
                self.pop(Some(token));
            }
        }
    }

    fn stream(&mut self) {
        match self.ty {
            TT::DirectiveLine => {
                let tok = Tok::Directive {
                    offset: self.offset,
                    src: self.source,
                };
                self.emit(tok);
                return;
            }
            TT::ByteOrderMark | TT::Space | TT::Comment | TT::Newline => {
                let st = self.source_token();
                self.emit(Tok::Source(st));
                return;
            }
            TT::DocMode | TT::DocStart => {
                let mut doc = DocTok {
                    offset: self.offset,
                    start: Vec::new(),
                    value: None,
                    end: None,
                };
                if self.ty == TT::DocStart {
                    doc.start.push(self.source_token());
                }
                self.stack.push(Tok::Document(doc));
                return;
            }
            _ => {}
        }
        let error = Tok::Error {
            offset: self.offset,
            message: format!("Unexpected {} token in YAML stream", self.ty.name()),
            src: self.source,
        };
        self.emit(error);
    }

    fn top_doc(&mut self) -> &mut DocTok {
        match self.stack.last_mut() {
            Some(Tok::Document(doc)) => doc,
            _ => unreachable!("document on top"),
        }
    }

    fn document(&mut self) {
        if self.top_doc().value.is_some() {
            return self.line_end();
        }
        let st = self.source_token();
        match self.ty {
            TT::DocStart => {
                let doc = self.top_doc();
                if find_non_empty_index(&doc.start) != -1 {
                    self.pop(None);
                    // `yield* this.pop(); yield* this.step()`: `step` runs again in its loop.
                    self.again = true;
                } else {
                    doc.start.push(st);
                }
                return;
            }
            TT::Anchor | TT::Tag | TT::Space | TT::Comment | TT::Newline => {
                self.top_doc().start.push(st);
                return;
            }
            _ => {}
        }
        let depth = self.stack.len() - 1;
        if let Some(bv) = self.start_block_value(depth) {
            self.stack.push(bv);
        } else {
            let error = Tok::Error {
                offset: self.offset,
                message: format!("Unexpected {} token in YAML document", self.ty.name()),
                src: self.source,
            };
            self.emit(error);
        }
    }

    /// `getPrevProps(parent)` for the stack entry at `index`.
    fn prev_props(&mut self, index: usize) -> Option<&mut Vec<SourceToken>> {
        match self.stack.get_mut(index)? {
            Tok::Document(doc) => Some(&mut doc.start),
            Tok::BlockMap(map) => {
                let it = map.items.last_mut()?;
                if it.sep.is_some() {
                    it.sep.as_mut()
                } else {
                    Some(&mut it.start)
                }
            }
            Tok::BlockSeq(seq) => seq.items.last_mut().map(|it| &mut it.start),
            _ => None,
        }
    }

    fn first_key_start_props_of(&mut self, index: Option<usize>) -> Vec<SourceToken> {
        match index.and_then(|index| self.prev_props(index)) {
            Some(prev) => get_first_key_start_props(prev),
            None => Vec::new(),
        }
    }

    fn scalar(&mut self) {
        if self.ty == TT::MapValueInd {
            let parent = self.stack.len().checked_sub(2);
            let start = self.first_key_start_props_of(parent);
            let st = self.source_token();
            let Some(Tok::FlowScalar(mut scalar)) = self.stack.pop() else {
                unreachable!("scalar on top")
            };
            let sep = match scalar.end.take() {
                Some(mut end) => {
                    end.push(st);
                    end
                }
                None => vec![st],
            };
            let map = CollTok {
                offset: scalar.offset,
                indent: scalar.indent,
                items: vec![Item {
                    start,
                    key: Some(Box::new(Tok::FlowScalar(scalar))),
                    sep: Some(sep),
                    ..Item::default()
                }],
            };
            self.on_key_line = true;
            self.stack.push(Tok::BlockMap(map));
        } else {
            self.line_end();
        }
    }

    fn block_scalar(&mut self) {
        let st = self.source_token();
        match self.ty {
            TT::Space | TT::Comment | TT::Newline => {
                if let Some(Tok::BlockScalar(bs)) = self.stack.last_mut() {
                    bs.props.push(Tok::Source(st));
                }
            }
            TT::Scalar => {
                let source = self.source;
                if let Some(Tok::BlockScalar(bs)) = self.stack.last_mut() {
                    bs.src = source;
                }
                self.at_new_line = true;
                self.indent = 0;
                self.pop(None);
            }
            _ => {
                self.pop(None);
                // `yield* this.pop(); yield* this.step()`: `step` runs again in its loop.
                self.again = true;
            }
        }
    }

    fn block_map(&mut self) {
        let st = self.source_token();
        let top = self.stack.len() - 1;
        let ty = self.ty;
        {
            let Tok::BlockMap(map) = &mut self.stack[top] else {
                unreachable!()
            };
            match ty {
                TT::Newline => {
                    self.on_key_line = false;
                    let it = map.items.last_mut().expect("item");
                    if let Some(value) = &mut it.value {
                        let ends_in_comment = match value.end_mut() {
                            Some(end) => end.last().is_some_and(|t| t.ty == TT::Comment),
                            None => false,
                        };
                        if ends_in_comment {
                            value.end_mut().expect("end").push(st);
                        } else {
                            map.items.push(Item {
                                start: vec![st],
                                ..Item::default()
                            });
                        }
                    } else if let Some(sep) = &mut it.sep {
                        sep.push(st);
                    } else {
                        it.start.push(st);
                    }
                    return;
                }
                TT::Space | TT::Comment => {
                    let map_indent = map.indent;
                    let it = map.items.last_mut().expect("item");
                    if it.value.is_some() {
                        map.items.push(Item {
                            start: vec![st],
                            ..Item::default()
                        });
                    } else if let Some(sep) = &mut it.sep {
                        sep.push(st);
                    } else {
                        if self.ty == TT::Comment
                            && self.indent > map_indent
                            && it
                                .start
                                .iter()
                                .all(|t| matches!(t.ty, TT::Newline | TT::Space))
                        {
                            let n = map.items.len();
                            if n >= 2 {
                                let (before, last) = map.items.split_at_mut(n - 1);
                                let prev = &mut before[n - 2];
                                if let Some(value) = &mut prev.value
                                    && let Some(end) = match &mut **value {
                                        Tok::FlowScalar(f) => f.end.as_mut(),
                                        Tok::Flow(f) => Some(&mut f.end),
                                        _ => None,
                                    }
                                {
                                    end.append(&mut last[0].start);
                                    end.push(st);
                                    map.items.pop();
                                    return;
                                }
                            }
                        }
                        let it = map.items.last_mut().expect("item");
                        it.start.push(st);
                    }
                    return;
                }
                _ => {}
            }
        }
        let (map_indent, it_value, it_sep_some, it_explicit) = {
            let Tok::BlockMap(map) = &self.stack[top] else {
                unreachable!()
            };
            let it = map.items.last().expect("item");
            (
                map.indent,
                it.value.is_some(),
                it.sep.is_some(),
                it.explicit_key,
            )
        };
        if self.indent >= map_indent {
            let at_map_indent = !self.on_key_line && self.indent == map_indent;
            let at_next_item =
                at_map_indent && (it_sep_some || it_explicit) && self.ty != TT::SeqItemInd;
            let mut start: Vec<SourceToken> = Vec::new();
            if at_next_item && it_sep_some && !it_value {
                let Tok::BlockMap(map) = &mut self.stack[top] else {
                    unreachable!()
                };
                let it = map.items.last_mut().expect("item");
                let sep = it.sep.as_mut().expect("sep");
                let mut nl: Vec<usize> = Vec::new();
                for (i, t) in sep.iter().enumerate() {
                    match t.ty {
                        TT::Newline => nl.push(i),
                        TT::Space => {}
                        TT::Comment => {
                            if t.indent > map_indent {
                                nl.clear();
                            }
                        }
                        _ => nl.clear(),
                    }
                }
                if nl.len() >= 2 {
                    start = sep.split_off(nl[1]);
                }
            }
            match self.ty {
                TT::Anchor | TT::Tag => {
                    let Tok::BlockMap(map) = &mut self.stack[top] else {
                        unreachable!()
                    };
                    if at_next_item || it_value {
                        start.push(st);
                        map.items.push(Item {
                            start,
                            ..Item::default()
                        });
                        self.on_key_line = true;
                    } else {
                        let it = map.items.last_mut().expect("item");
                        if let Some(sep) = &mut it.sep {
                            sep.push(st);
                        } else {
                            it.start.push(st);
                        }
                    }
                    return;
                }
                TT::ExplicitKeyInd => {
                    let Tok::BlockMap(map) = &mut self.stack[top] else {
                        unreachable!()
                    };
                    let it = map.items.last_mut().expect("item");
                    if !it_sep_some && !it_explicit {
                        it.start.push(st);
                        it.explicit_key = true;
                    } else if at_next_item || it_value {
                        start.push(st);
                        map.items.push(Item {
                            start,
                            explicit_key: true,
                            ..Item::default()
                        });
                    } else {
                        self.stack.push(Tok::BlockMap(CollTok {
                            offset: self.offset,
                            indent: self.indent,
                            items: vec![Item {
                                start: vec![st],
                                explicit_key: true,
                                ..Item::default()
                            }],
                        }));
                    }
                    self.on_key_line = true;
                    return;
                }
                TT::MapValueInd => {
                    let offset = self.offset;
                    let indent = self.indent;
                    let Tok::BlockMap(map) = &mut self.stack[top] else {
                        unreachable!()
                    };
                    let n = map.items.len();
                    let it = &mut map.items[n - 1];
                    let mut push: Option<Tok> = None;
                    if it.explicit_key {
                        if it.sep.is_none() {
                            if includes_token(&it.start, TT::Newline) {
                                it.key = None;
                                it.sep = Some(vec![st]);
                            } else {
                                let start = get_first_key_start_props(&mut it.start);
                                push = Some(Tok::BlockMap(CollTok {
                                    offset,
                                    indent,
                                    items: vec![Item {
                                        start,
                                        key: None,
                                        sep: Some(vec![st]),
                                        ..Item::default()
                                    }],
                                }));
                            }
                        } else if it.value.is_some() {
                            map.items.push(Item {
                                key: None,
                                sep: Some(vec![st]),
                                ..Item::default()
                            });
                        } else if includes_token(it.sep.as_ref().expect("sep"), TT::MapValueInd) {
                            push = Some(Tok::BlockMap(CollTok {
                                offset,
                                indent,
                                items: vec![Item {
                                    start,
                                    key: None,
                                    sep: Some(vec![st]),
                                    ..Item::default()
                                }],
                            }));
                        } else if it.key.as_ref().is_some_and(|k| k.is_flow_token())
                            && !includes_token(it.sep.as_ref().expect("sep"), TT::Newline)
                        {
                            let start = get_first_key_start_props(&mut it.start);
                            let key = it.key.take();
                            let mut sep = it.sep.take().expect("sep");
                            sep.push(st);
                            push = Some(Tok::BlockMap(CollTok {
                                offset,
                                indent,
                                items: vec![Item {
                                    start,
                                    key,
                                    sep: Some(sep),
                                    ..Item::default()
                                }],
                            }));
                        } else if !start.is_empty() {
                            let sep = it.sep.as_mut().expect("sep");
                            sep.extend(start);
                            sep.push(st);
                        } else {
                            it.sep.as_mut().expect("sep").push(st);
                        }
                    } else if it.sep.is_none() {
                        it.key = None;
                        it.sep = Some(vec![st]);
                    } else if it.value.is_some() || at_next_item {
                        map.items.push(Item {
                            start,
                            key: None,
                            sep: Some(vec![st]),
                            ..Item::default()
                        });
                    } else if includes_token(it.sep.as_ref().expect("sep"), TT::MapValueInd) {
                        push = Some(Tok::BlockMap(CollTok {
                            offset,
                            indent,
                            items: vec![Item {
                                key: None,
                                sep: Some(vec![st]),
                                ..Item::default()
                            }],
                        }));
                    } else {
                        it.sep.as_mut().expect("sep").push(st);
                    }
                    if let Some(tok) = push {
                        self.stack.push(tok);
                    }
                    self.on_key_line = true;
                    return;
                }
                TT::Alias | TT::Scalar | TT::SingleQuotedScalar | TT::DoubleQuotedScalar => {
                    let fs = self.flow_scalar(self.ty);
                    let Tok::BlockMap(map) = &mut self.stack[top] else {
                        unreachable!()
                    };
                    if at_next_item || it_value {
                        map.items.push(Item {
                            start,
                            key: Some(Box::new(fs)),
                            sep: Some(Vec::new()),
                            ..Item::default()
                        });
                        self.on_key_line = true;
                    } else if it_sep_some {
                        self.stack.push(fs);
                    } else {
                        let it = map.items.last_mut().expect("item");
                        it.key = Some(Box::new(fs));
                        it.sep = Some(Vec::new());
                        self.on_key_line = true;
                    }
                    return;
                }
                _ => {
                    if let Some(bv) = self.start_block_value(top) {
                        if matches!(bv, Tok::BlockSeq(_)) {
                            let Tok::BlockMap(map) = &self.stack[top] else {
                                unreachable!()
                            };
                            let it = map.items.last().expect("item");
                            if !it.explicit_key
                                && it
                                    .sep
                                    .as_ref()
                                    .is_some_and(|sep| !includes_token(sep, TT::Newline))
                            {
                                let error = Tok::Error {
                                    offset: self.offset,
                                    message: "Unexpected block-seq-ind on same line with key"
                                        .to_owned(),
                                    src: self.source,
                                };
                                self.pop(Some(error));
                                return;
                            }
                        } else if at_map_indent {
                            let Tok::BlockMap(map) = &mut self.stack[top] else {
                                unreachable!()
                            };
                            map.items.push(Item {
                                start,
                                ..Item::default()
                            });
                        }
                        self.stack.push(bv);
                        return;
                    }
                }
            }
        }
        self.pop(None);
        // `yield* this.pop(); yield* this.step()`: `step` runs again in its loop.
        self.again = true;
    }

    fn block_sequence(&mut self) {
        let st = self.source_token();
        let top = self.stack.len() - 1;
        {
            let Tok::BlockSeq(seq) = &mut self.stack[top] else {
                unreachable!()
            };
            let seq_indent = seq.indent;
            match self.ty {
                TT::Newline => {
                    let it = seq.items.last_mut().expect("item");
                    if let Some(value) = &mut it.value {
                        let ends_in_comment = match value.end_mut() {
                            Some(end) => end.last().is_some_and(|t| t.ty == TT::Comment),
                            None => false,
                        };
                        if ends_in_comment {
                            value.end_mut().expect("end").push(st);
                        } else {
                            seq.items.push(Item {
                                start: vec![st],
                                ..Item::default()
                            });
                        }
                    } else {
                        it.start.push(st);
                    }
                    return;
                }
                TT::Space | TT::Comment => {
                    let it = seq.items.last_mut().expect("item");
                    if it.value.is_some() {
                        seq.items.push(Item {
                            start: vec![st],
                            ..Item::default()
                        });
                    } else {
                        if self.ty == TT::Comment
                            && self.indent > seq_indent
                            && it
                                .start
                                .iter()
                                .all(|t| matches!(t.ty, TT::Newline | TT::Space))
                        {
                            let n = seq.items.len();
                            if n >= 2 {
                                let (before, last) = seq.items.split_at_mut(n - 1);
                                let prev = &mut before[n - 2];
                                if let Some(value) = &mut prev.value
                                    && let Some(end) = match &mut **value {
                                        Tok::FlowScalar(f) => f.end.as_mut(),
                                        Tok::Flow(f) => Some(&mut f.end),
                                        _ => None,
                                    }
                                {
                                    end.append(&mut last[0].start);
                                    end.push(st);
                                    seq.items.pop();
                                    return;
                                }
                            }
                        }
                        let it = seq.items.last_mut().expect("item");
                        it.start.push(st);
                    }
                    return;
                }
                TT::Anchor | TT::Tag => {
                    let it = seq.items.last_mut().expect("item");
                    if !(it.value.is_some() || self.indent <= seq_indent) {
                        it.start.push(st);
                        return;
                    }
                }
                TT::SeqItemInd if self.indent == seq_indent => {
                    let it = seq.items.last_mut().expect("item");
                    if it.value.is_some() || includes_token(&it.start, TT::SeqItemInd) {
                        seq.items.push(Item {
                            start: vec![st],
                            ..Item::default()
                        });
                    } else {
                        it.start.push(st);
                    }
                    return;
                }
                _ => {}
            }
            if self.indent > seq_indent
                && let Some(bv) = self.start_block_value(top)
            {
                self.stack.push(bv);
                return;
            }
        }
        self.pop(None);
        // `yield* this.pop(); yield* this.step()`: `step` runs again in its loop.
        self.again = true;
    }

    fn flow_collection(&mut self) {
        let st = self.source_token();
        let top = self.stack.len() - 1;
        if self.ty == TT::FlowErrorEnd {
            loop {
                self.pop(None);
                if !matches!(self.stack.last(), Some(Tok::Flow(_))) {
                    break;
                }
            }
            return;
        }
        let end_empty = matches!(&self.stack[top], Tok::Flow(fc) if fc.end.is_empty());
        if end_empty {
            let Tok::Flow(fc) = &mut self.stack[top] else {
                unreachable!()
            };
            match self.ty {
                TT::Comma | TT::ExplicitKeyInd => {
                    match fc.items.last_mut() {
                        Some(it) if it.sep.is_none() => it.start.push(st),
                        _ => fc.items.push(Item {
                            start: vec![st],
                            ..Item::default()
                        }),
                    }
                    return;
                }
                TT::MapValueInd => {
                    match fc.items.last_mut() {
                        Some(it) if it.value.is_none() => {
                            if let Some(sep) = &mut it.sep {
                                sep.push(st);
                            } else {
                                it.key = None;
                                it.sep = Some(vec![st]);
                            }
                        }
                        _ => fc.items.push(Item {
                            key: None,
                            sep: Some(vec![st]),
                            ..Item::default()
                        }),
                    }
                    return;
                }
                TT::Space | TT::Comment | TT::Newline | TT::Anchor | TT::Tag => {
                    match fc.items.last_mut() {
                        Some(it) if it.value.is_none() => {
                            if let Some(sep) = &mut it.sep {
                                sep.push(st);
                            } else {
                                it.start.push(st);
                            }
                        }
                        _ => fc.items.push(Item {
                            start: vec![st],
                            ..Item::default()
                        }),
                    }
                    return;
                }
                TT::Alias | TT::Scalar | TT::SingleQuotedScalar | TT::DoubleQuotedScalar => {
                    let fs = self.flow_scalar(self.ty);
                    let Tok::Flow(fc) = &mut self.stack[top] else {
                        unreachable!()
                    };
                    match fc.items.last_mut() {
                        Some(it) if it.value.is_none() => {
                            if it.sep.is_some() {
                                self.stack.push(fs);
                            } else {
                                it.key = Some(Box::new(fs));
                                it.sep = Some(Vec::new());
                            }
                        }
                        _ => fc.items.push(Item {
                            key: Some(Box::new(fs)),
                            sep: Some(Vec::new()),
                            ..Item::default()
                        }),
                    }
                    return;
                }
                TT::FlowMapEnd | TT::FlowSeqEnd => {
                    fc.end.push(st);
                    return;
                }
                _ => {}
            }
            if let Some(bv) = self.start_block_value(top) {
                self.stack.push(bv);
            } else {
                self.pop(None);
                // `yield* this.pop(); yield* this.step()`: `step` runs again in its loop.
                self.again = true;
            }
        } else {
            let parent_index = self.stack.len().checked_sub(2);
            let (parent_is_block_map, parent_indent, parent_last_sep_none, parent_is_flow) =
                match parent_index.map(|i| &self.stack[i]) {
                    Some(Tok::BlockMap(map)) => (
                        true,
                        map.indent,
                        map.items.last().is_some_and(|it| it.sep.is_none()),
                        false,
                    ),
                    Some(Tok::Flow(_)) => (false, 0, false, true),
                    _ => (false, 0, false, false),
                };
            let fc_indent = match &self.stack[top] {
                Tok::Flow(fc) => fc.indent,
                _ => 0,
            };
            if parent_is_block_map
                && ((self.ty == TT::MapValueInd && parent_indent == fc_indent)
                    || (self.ty == TT::Newline && parent_last_sep_none))
            {
                self.pop(None);
                // `yield* this.pop(); yield* this.step()`: `step` runs again in its loop.
                self.again = true;
            } else if self.ty == TT::MapValueInd && !parent_is_flow {
                let start = self.first_key_start_props_of(parent_index);
                let Some(Tok::Flow(mut fc)) = self.stack.pop() else {
                    unreachable!()
                };
                fix_flow_seq_items(&mut fc);
                let mut sep = fc.end.split_off(1.min(fc.end.len()));
                sep.push(st);
                let map = CollTok {
                    offset: fc.offset,
                    indent: fc.indent,
                    items: vec![Item {
                        start,
                        key: Some(Box::new(Tok::Flow(fc))),
                        sep: Some(sep),
                        ..Item::default()
                    }],
                };
                self.on_key_line = true;
                self.stack.push(Tok::BlockMap(map));
            } else {
                self.line_end();
            }
        }
    }

    fn flow_scalar(&self, ty: TT) -> Tok {
        Tok::FlowScalar(FlowScalarTok {
            ty,
            offset: self.offset,
            indent: self.indent,
            src: self.source,
            end: None,
        })
    }

    fn start_block_value(&mut self, parent: usize) -> Option<Tok> {
        match self.ty {
            TT::Alias | TT::Scalar | TT::SingleQuotedScalar | TT::DoubleQuotedScalar => {
                Some(self.flow_scalar(self.ty))
            }
            TT::BlockScalarHeader => Some(Tok::BlockScalar(BlockScalarTok {
                offset: self.offset,
                indent: self.indent,
                props: vec![Tok::Source(self.source_token())],
                src: Src { start: 0, end: 0 },
            })),
            TT::FlowMapStart | TT::FlowSeqStart => Some(Tok::Flow(FlowTok {
                offset: self.offset,
                indent: self.indent,
                start: self.source_token(),
                items: Vec::new(),
                end: Vec::new(),
            })),
            TT::SeqItemInd => Some(Tok::BlockSeq(CollTok {
                offset: self.offset,
                indent: self.indent,
                items: vec![Item {
                    start: vec![self.source_token()],
                    ..Item::default()
                }],
            })),
            TT::ExplicitKeyInd => {
                self.on_key_line = true;
                let mut start = self.first_key_start_props_of(Some(parent));
                start.push(self.source_token());
                Some(Tok::BlockMap(CollTok {
                    offset: self.offset,
                    indent: self.indent,
                    items: vec![Item {
                        start,
                        explicit_key: true,
                        ..Item::default()
                    }],
                }))
            }
            TT::MapValueInd => {
                self.on_key_line = true;
                let start = self.first_key_start_props_of(Some(parent));
                Some(Tok::BlockMap(CollTok {
                    offset: self.offset,
                    indent: self.indent,
                    items: vec![Item {
                        start,
                        key: None,
                        sep: Some(vec![self.source_token()]),
                        ..Item::default()
                    }],
                }))
            }
            _ => None,
        }
    }

    fn document_end(&mut self) {
        if self.ty != TT::DocMode {
            let st = self.source_token();
            if let Some(Tok::DocEnd(doc_end)) = self.stack.last_mut() {
                doc_end.end.get_or_insert_with(Vec::new).push(st);
            }
            if self.ty == TT::Newline {
                self.pop(None);
            }
        }
    }

    fn line_end(&mut self) {
        match self.ty {
            TT::Comma
            | TT::DocStart
            | TT::DocEnd
            | TT::FlowSeqEnd
            | TT::FlowMapEnd
            | TT::MapValueInd => {
                self.pop(None);
                // `yield* this.pop(); yield* this.step()`: `step` runs again in its loop.
                self.again = true;
            }
            _ => {
                if self.ty == TT::Newline {
                    self.on_key_line = false;
                }
                let st = self.source_token();
                match self.stack.last_mut() {
                    Some(Tok::FlowScalar(f)) => f.end.get_or_insert_with(Vec::new).push(st),
                    Some(Tok::Flow(f)) => f.end.push(st),
                    Some(Tok::Document(d)) => d.end.get_or_insert_with(Vec::new).push(st),
                    _ => {}
                }
                if self.ty == TT::Newline {
                    self.pop(None);
                }
            }
        }
    }
}
