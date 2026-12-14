// Ported code: part of the port of yaml 2.9.1 (the `yaml` package, https://github.com/eemeli/yaml),
// Copyright Eemeli Aro, under the ISC License. The license text is in
// native-cli/qualification/ported/yaml@2.9.1/LICENSE (PORTED.json).
//! The composer (compose/*.js and doc/directives.js): CST tokens to a `Document` with errors and warnings, for the
//! options Erden passes (`strict: true`, `uniqueKeys: true`, version 1.2, core schema with the known tags resolved).

use super::cst::{
    BlockScalarTok, CollTok, FlowScalarTok, FlowTok, Item, SourceToken, Src, TT, Tok,
};
use super::{Node, NodeKind, Pair, ScalarValue, SeqItem, YamlError};

const MAP_TAG: &str = "tag:yaml.org,2002:map";
const SEQ_TAG: &str = "tag:yaml.org,2002:seq";
const STR_TAG: &str = "tag:yaml.org,2002:str";

/// The known YAML 1.1 tags the core schema resolves when written explicitly, with their collection kind.
const KNOWN_TAGS: &[(&str, Option<&str>)] = &[
    ("tag:yaml.org,2002:binary", None),
    ("tag:yaml.org,2002:merge", None),
    ("tag:yaml.org,2002:omap", Some("seq")),
    ("tag:yaml.org,2002:pairs", Some("seq")),
    ("tag:yaml.org,2002:set", Some("map")),
    ("tag:yaml.org,2002:timestamp", None),
];

/// The collection nesting past which the port reports what the package reports when V8's default stack runs out.
/// V8 gets there from about 1000 levels (warmed up) to about 1870 (fresh), depending on the construct and on what
/// the JIT has compiled.
pub(super) const MAX_COLLECTION_DEPTH: usize = 1500;

pub(super) struct Errs {
    pub errors: Vec<YamlError>,
    pub warnings: Vec<YamlError>,
}

impl Errs {
    fn push(&mut self, pos: (usize, usize), code: &str, message: impl Into<String>, warning: bool) {
        let error = YamlError {
            code: code.to_owned(),
            message: message.into(),
            pos,
        };
        if warning {
            self.warnings.push(error);
        } else {
            self.errors.push(error);
        }
    }
}

fn at(n: usize) -> (usize, usize) {
    (n, n + 1)
}

fn st_pos(st: &SourceToken) -> (usize, usize) {
    (st.offset, st.offset + st.src.len())
}

fn tok_pos(tok: &Tok) -> (usize, usize) {
    let offset = tok.offset();
    (offset, offset + tok.source().map_or(1, |src| src.len()))
}

fn range_pos(range: (usize, usize, usize)) -> (usize, usize) {
    (range.0, range.1)
}

/// The directives of one document (`Directives`).
#[derive(Debug, Clone)]
pub(super) struct Directives {
    pub explicit: bool,
    pub version: String,
    pub tags: Vec<(String, String)>,
    pub doc_start: bool,
    at_next_document: bool,
}

impl Directives {
    pub fn new() -> Self {
        Directives {
            explicit: false,
            version: "1.2".to_owned(),
            tags: vec![("!!".to_owned(), "tag:yaml.org,2002:".to_owned())],
            doc_start: false,
            at_next_document: false,
        }
    }

    /// `atDocument()`: the directives for the document that starts now; the stream state moves on.
    pub fn at_document(&mut self) -> Directives {
        let res = Directives {
            explicit: self.explicit,
            version: self.version.clone(),
            tags: self.tags.clone(),
            doc_start: false,
            at_next_document: false,
        };
        match self.version.as_str() {
            "1.1" => self.at_next_document = true,
            "1.2" => {
                self.at_next_document = false;
                self.explicit = false;
                self.version = "1.2".to_owned();
                self.tags = Directives::new().tags;
            }
            _ => {}
        }
        res
    }

    /// `add(line, onError)`; the callback gets a relative offset, the message and whether it is a warning.
    pub fn add(&mut self, line: &str, mut on_error: impl FnMut(usize, String, bool)) -> bool {
        if self.at_next_document {
            self.explicit = false;
            self.version = "1.1".to_owned();
            self.tags = Directives::new().tags;
            self.at_next_document = false;
        }
        let trimmed = erden_package_format::js::trim(line);
        // `split(/[ \t]+/)`: runs of separators count once.
        let mut parts = split_runs(trimmed);
        let name = if parts.is_empty() {
            ""
        } else {
            parts.remove(0)
        };
        match name {
            "%TAG" => {
                if parts.len() != 2 {
                    on_error(
                        0,
                        "%TAG directive should contain exactly two parts".to_owned(),
                        false,
                    );
                    if parts.len() < 2 {
                        return false;
                    }
                }
                let handle = parts[0].to_owned();
                let prefix = parts[1].to_owned();
                if let Some(entry) = self.tags.iter_mut().find(|(h, _)| *h == handle) {
                    entry.1 = prefix;
                } else {
                    self.tags.push((handle, prefix));
                }
                true
            }
            "%YAML" => {
                self.explicit = true;
                if parts.len() != 1 {
                    on_error(
                        0,
                        "%YAML directive should contain exactly one part".to_owned(),
                        false,
                    );
                    return false;
                }
                let version = parts[0];
                if version == "1.1" || version == "1.2" {
                    self.version = version.to_owned();
                    true
                } else {
                    let valid = is_version_shape(version);
                    on_error(6, format!("Unsupported YAML version {version}"), valid);
                    false
                }
            }
            _ => {
                on_error(0, format!("Unknown directive {name}"), true);
                false
            }
        }
    }

    /// `tagName(source, onError)`.
    fn tag_name(&self, source: &str, mut on_error: impl FnMut(String)) -> Option<String> {
        if source == "!" {
            return Some("!".to_owned());
        }
        if !source.starts_with('!') {
            on_error(format!("Not a valid tag: {source}"));
            return None;
        }
        let units: Vec<u16> = source.encode_utf16().collect();
        if units.get(1) == Some(&0x3c) {
            let verbatim = if units.len() >= 3 {
                String::from_utf16_lossy(&units[2..units.len() - 1])
            } else {
                String::new()
            };
            if verbatim == "!" || verbatim == "!!" {
                on_error(format!(
                    "Verbatim tags aren't resolved, so {source} is invalid."
                ));
                return None;
            }
            if !source.ends_with('>') {
                on_error("Verbatim tags must end with a >".to_owned());
            }
            return Some(verbatim);
        }
        let split = source.rfind('!').expect("starts with !") + 1;
        let (handle, suffix) = source.split_at(split);
        if suffix.is_empty() {
            on_error(format!("The {source} tag has no suffix"));
        }
        if let Some((_, prefix)) = self.tags.iter().find(|(h, _)| h == handle)
            && !prefix.is_empty()
        {
            return match decode_uri_component(suffix) {
                Some(decoded) => Some(format!("{prefix}{decoded}")),
                None => {
                    on_error("URIError: URI malformed".to_owned());
                    None
                }
            };
        }
        if handle == "!" {
            return Some(source.to_owned());
        }
        on_error(format!("Could not resolve tag: {source}"));
        None
    }
}

fn split_runs(text: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut start = 0;
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b' ' || bytes[i] == b'\t' {
            parts.push(&text[start..i]);
            while i < bytes.len() && (bytes[i] == b' ' || bytes[i] == b'\t') {
                i += 1;
            }
            start = i;
        } else {
            i += 1;
        }
    }
    parts.push(&text[start..]);
    parts
}

fn is_version_shape(version: &str) -> bool {
    let Some((a, b)) = version.split_once('.') else {
        return false;
    };
    !a.is_empty()
        && !b.is_empty()
        && a.bytes().all(|c| c.is_ascii_digit())
        && b.bytes().all(|c| c.is_ascii_digit())
}

/// `decodeURIComponent`, or None where it throws.
fn decode_uri_component(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0;
    let hex = |b: u8| -> Option<u8> { (b as char).to_digit(16).map(|d| d as u8) };
    while i < bytes.len() {
        if bytes[i] != b'%' {
            out.push(bytes[i]);
            i += 1;
            continue;
        }
        let read = |i: usize| -> Option<u8> {
            Some(hex(*bytes.get(i + 1)?)? * 16 + hex(*bytes.get(i + 2)?)?)
        };
        let first = read(i)?;
        i += 3;
        if first < 0x80 {
            out.push(first);
            continue;
        }
        let n = if first & 0xe0 == 0xc0 {
            2
        } else if first & 0xf0 == 0xe0 {
            3
        } else if first & 0xf8 == 0xf0 {
            4
        } else {
            return None;
        };
        let mut sequence = vec![first];
        for _ in 1..n {
            if bytes.get(i) != Some(&b'%') {
                return None;
            }
            let byte = read(i)?;
            if byte & 0xc0 != 0x80 {
                return None;
            }
            sequence.push(byte);
            i += 3;
        }
        std::str::from_utf8(&sequence).ok()?;
        out.extend(sequence);
    }
    String::from_utf8(out).ok()
}

pub(super) struct Ctx<'a> {
    pub buf: &'a [u16],
    pub at_key: bool,
    pub at_root: bool,
    /// Collections being composed around the current token.
    pub depth: usize,
    pub directives: Directives,
}

impl Ctx<'_> {
    /// Whether the document uses the YAML 1.1 schema (an explicit `%YAML 1.1`).
    fn yaml11(&self) -> bool {
        self.directives.explicit && self.directives.version == "1.1"
    }

    fn text(&self, src: Src) -> String {
        String::from_utf16_lossy(&self.buf[src.start..src.end])
    }

    fn units(&self, src: Src) -> &[u16] {
        &self.buf[src.start..src.end]
    }
}

// ---------------------------------------------------------------------------------------------------------------
// resolve-props / resolve-end

#[derive(Debug, Clone, Copy)]
pub(super) struct NextRef {
    ty: &'static str,
    offset: usize,
    empty_scalar: bool,
}

fn next_of_tok(tok: &Tok) -> NextRef {
    NextRef {
        ty: tok.type_name(),
        offset: tok.offset(),
        empty_scalar: matches!(tok, Tok::FlowScalar(f) if f.ty == TT::Scalar && f.src.len() == 0),
    }
}

fn next_of_st(st: &SourceToken) -> NextRef {
    NextRef {
        ty: st.ty.name(),
        offset: st.offset,
        empty_scalar: st.ty == TT::Scalar && st.src.len() == 0,
    }
}

#[derive(Debug, Clone, Default)]
pub(super) struct Props {
    comma: Option<SourceToken>,
    found: Option<SourceToken>,
    comment: String,
    has_newline: bool,
    anchor: Option<SourceToken>,
    tag: Option<SourceToken>,
    newline_after_prop: Option<SourceToken>,
    end: usize,
    start: usize,
}

struct PropsOpts {
    flow: Option<&'static str>,
    indicator: TT,
    next: Option<NextRef>,
    offset: usize,
    parent_indent: usize,
    start_on_newline: bool,
}

fn resolve_props(ctx: &Ctx, tokens: &[SourceToken], opts: PropsOpts, errs: &mut Errs) -> Props {
    let mut at_newline = opts.start_on_newline;
    let mut has_space = opts.start_on_newline;
    let mut comment = String::new();
    let mut comment_sep = String::new();
    let mut has_newline = false;
    let mut req_space = false;
    let mut tab: Option<SourceToken> = None;
    let mut anchor: Option<SourceToken> = None;
    let mut tag: Option<SourceToken> = None;
    let mut newline_after_prop = None;
    let mut comma: Option<SourceToken> = None;
    let mut found: Option<SourceToken> = None;
    let mut start: Option<usize> = None;
    for token in tokens {
        if req_space {
            if !matches!(token.ty, TT::Space | TT::Newline | TT::Comma) {
                errs.push(
                    at(token.offset),
                    "MISSING_CHAR",
                    "Tags and anchors must be separated from the next token by white space",
                    false,
                );
            }
            req_space = false;
        }
        if let Some(t) = tab.take()
            && at_newline
            && token.ty != TT::Comment
            && token.ty != TT::Newline
        {
            errs.push(
                st_pos(&t),
                "TAB_AS_INDENT",
                "Tabs are not allowed as indentation",
                false,
            );
        }
        match token.ty {
            TT::Space => {
                if opts.flow.is_none()
                    && (opts.indicator != TT::DocStart
                        || opts.next.is_none_or(|n| n.ty != "flow-collection"))
                    && ctx.units(token.src).contains(&0x09)
                {
                    tab = Some(*token);
                }
                has_space = true;
            }
            TT::Comment => {
                if !has_space {
                    errs.push(
                        st_pos(token),
                        "MISSING_CHAR",
                        "Comments must be separated from other tokens by white space characters",
                        false,
                    );
                }
                let text = ctx.text(token.src);
                let cb = if text.len() > 1 {
                    text[1..].to_owned()
                } else {
                    " ".to_owned()
                };
                if comment.is_empty() {
                    comment = cb;
                } else {
                    comment.push_str(&comment_sep);
                    comment.push_str(&cb);
                }
                comment_sep.clear();
                at_newline = false;
            }
            TT::Newline => {
                if at_newline {
                    if !comment.is_empty() {
                        comment.push_str(&ctx.text(token.src));
                    }
                } else {
                    comment_sep.push_str(&ctx.text(token.src));
                }
                at_newline = true;
                has_newline = true;
                if anchor.is_some() || tag.is_some() {
                    newline_after_prop = Some(*token);
                }
                has_space = true;
            }
            TT::Anchor => {
                if anchor.is_some() {
                    errs.push(
                        st_pos(token),
                        "MULTIPLE_ANCHORS",
                        "A node can have at most one anchor",
                        false,
                    );
                }
                if ctx.units(token.src).last() == Some(&0x3a) {
                    errs.push(
                        at(token.offset + token.src.len() - 1),
                        "BAD_ALIAS",
                        "Anchor ending in : is ambiguous",
                        true,
                    );
                }
                anchor = Some(*token);
                start.get_or_insert(token.offset);
                at_newline = false;
                has_space = false;
                req_space = true;
            }
            TT::Tag => {
                if tag.is_some() {
                    errs.push(
                        st_pos(token),
                        "MULTIPLE_TAGS",
                        "A node can have at most one tag",
                        false,
                    );
                }
                tag = Some(*token);
                start.get_or_insert(token.offset);
                at_newline = false;
                has_space = false;
                req_space = true;
            }
            ty if ty == opts.indicator => {
                if anchor.is_some() || tag.is_some() {
                    errs.push(
                        st_pos(token),
                        "BAD_PROP_ORDER",
                        format!(
                            "Anchors and tags must be after the {} indicator",
                            ctx.text(token.src)
                        ),
                        false,
                    );
                }
                if found.is_some() {
                    errs.push(
                        st_pos(token),
                        "UNEXPECTED_TOKEN",
                        format!(
                            "Unexpected {} in {}",
                            ctx.text(token.src),
                            opts.flow.unwrap_or("collection")
                        ),
                        false,
                    );
                }
                found = Some(*token);
                at_newline =
                    opts.indicator == TT::SeqItemInd || opts.indicator == TT::ExplicitKeyInd;
                has_space = false;
            }
            TT::Comma if opts.flow.is_some() => {
                if comma.is_some() {
                    errs.push(
                        st_pos(token),
                        "UNEXPECTED_TOKEN",
                        format!("Unexpected , in {}", opts.flow.unwrap_or("")),
                        false,
                    );
                }
                comma = Some(*token);
                at_newline = false;
                has_space = false;
            }
            _ => {
                errs.push(
                    st_pos(token),
                    "UNEXPECTED_TOKEN",
                    format!("Unexpected {} token", token.ty.name()),
                    false,
                );
                at_newline = false;
                has_space = false;
            }
        }
    }
    let end = match tokens.last() {
        Some(last) => last.offset + last.src.len(),
        None => opts.offset,
    };
    if req_space
        && let Some(next) = opts.next
        && next.ty != "space"
        && next.ty != "newline"
        && next.ty != "comma"
        && (next.ty != "scalar" || !next.empty_scalar)
    {
        errs.push(
            at(next.offset),
            "MISSING_CHAR",
            "Tags and anchors must be separated from the next token by white space",
            false,
        );
    }
    if let Some(t) = tab
        && ((at_newline && t.indent <= opts.parent_indent)
            || opts
                .next
                .is_some_and(|n| n.ty == "block-map" || n.ty == "block-seq"))
    {
        errs.push(
            st_pos(&t),
            "TAB_AS_INDENT",
            "Tabs are not allowed as indentation",
            false,
        );
    }
    Props {
        comma,
        found,
        comment,
        has_newline,
        anchor,
        tag,
        newline_after_prop,
        end,
        start: start.unwrap_or(end),
    }
}

fn resolve_end(
    ctx: &Ctx,
    end: Option<&[SourceToken]>,
    mut offset: usize,
    req_space: bool,
    errs: &mut Errs,
) -> (String, usize) {
    let mut comment = String::new();
    if let Some(end) = end {
        let mut has_space = false;
        let mut sep = String::new();
        for token in end {
            match token.ty {
                TT::Space => has_space = true,
                TT::Comment => {
                    if req_space && !has_space {
                        errs.push(
                            st_pos(token),
                            "MISSING_CHAR",
                            "Comments must be separated from other tokens by white space characters",
                            false,
                        );
                    }
                    let text = ctx.text(token.src);
                    let cb = if text.len() > 1 {
                        text[1..].to_owned()
                    } else {
                        " ".to_owned()
                    };
                    if comment.is_empty() {
                        comment = cb;
                    } else {
                        comment.push_str(&sep);
                        comment.push_str(&cb);
                    }
                    sep.clear();
                }
                TT::Newline => {
                    if !comment.is_empty() {
                        sep.push_str(&ctx.text(token.src));
                    }
                    has_space = true;
                }
                _ => errs.push(
                    st_pos(token),
                    "UNEXPECTED_TOKEN",
                    format!("Unexpected {} at node end", token.ty.name()),
                    false,
                ),
            }
            offset += token.src.len();
        }
    }
    (comment, offset)
}

fn contains_newline(ctx: &Ctx, key: Option<&Tok>) -> bool {
    let Some(key) = key else { return false };
    match key {
        Tok::FlowScalar(f) => {
            if ctx.units(f.src).contains(&0x0a) {
                return true;
            }
            f.end
                .as_ref()
                .is_some_and(|end| end.iter().any(|st| st.ty == TT::Newline))
        }
        Tok::Flow(fc) => fc.items.iter().any(|it| {
            it.start.iter().any(|st| st.ty == TT::Newline)
                || it
                    .sep
                    .as_ref()
                    .is_some_and(|sep| sep.iter().any(|st| st.ty == TT::Newline))
                || contains_newline(ctx, it.key.as_deref())
                || contains_newline(ctx, it.value.as_deref())
        }),
        _ => true,
    }
}

fn empty_scalar_position(
    mut offset: usize,
    before: Option<&[SourceToken]>,
    pos: Option<usize>,
) -> usize {
    if let Some(before) = before {
        let pos = pos.unwrap_or(before.len());
        let mut i = pos as isize - 1;
        while i >= 0 {
            let st = &before[i as usize];
            match st.ty {
                TT::Space | TT::Comment | TT::Newline => {
                    offset -= st.src.len();
                    i -= 1;
                    continue;
                }
                _ => {}
            }
            let mut j = (i + 1) as usize;
            while let Some(st) = before.get(j)
                && st.ty == TT::Space
            {
                offset += st.src.len();
                j += 1;
            }
            break;
        }
    }
    offset
}

// ---------------------------------------------------------------------------------------------------------------
// Nodes

fn new_node(kind: NodeKind, range: (usize, usize, usize)) -> Node {
    Node {
        kind,
        anchor: None,
        tag: None,
        comment: None,
        comment_before: None,
        range,
        flow: false,
    }
}

fn append_comment(slot: &mut Option<String>, comment: &str) {
    match slot {
        Some(existing) if !existing.is_empty() => {
            existing.push('\n');
            existing.push_str(comment);
        }
        _ => *slot = Some(comment.to_owned()),
    }
}

/// `a.value === b.value` for two scalar nodes.
fn same_scalar(a: &Node, b: &Node) -> bool {
    match (&a.kind, &b.kind) {
        (NodeKind::Scalar(x), NodeKind::Scalar(y)) => match (x, y) {
            (ScalarValue::Null, ScalarValue::Null) => true,
            (ScalarValue::Bool(x), ScalarValue::Bool(y)) => x == y,
            (ScalarValue::Number(x), ScalarValue::Number(y)) => x == y,
            (ScalarValue::String(x), ScalarValue::String(y)) => x == y,
            (ScalarValue::IllFormed(x), ScalarValue::IllFormed(y)) => x == y,
            _ => false,
        },
        _ => false,
    }
}

fn map_includes(pairs: &[Pair], key: &Node) -> bool {
    pairs.iter().any(|pair| same_scalar(&pair.key, key))
}

pub(super) fn compose_node(ctx: &mut Ctx, token: &Tok, props: &Props, errs: &mut Errs) -> Node {
    let anchor = props.anchor;
    let tag = props.tag;
    let mut node: Option<Node> = None;
    match token {
        Tok::FlowScalar(f) if f.ty == TT::Alias => {
            node = Some(compose_alias(ctx, f, errs));
            if anchor.is_some() || tag.is_some() {
                errs.push(
                    tok_pos(token),
                    "ALIAS_PROPS",
                    "An alias node must not specify any properties",
                    false,
                );
            }
        }
        Tok::FlowScalar(_) | Tok::BlockScalar(_) => {
            let mut n = compose_scalar(ctx, token, tag, errs);
            if let Some(anchor) = anchor {
                n.anchor = Some(ctx.text(Src {
                    start: anchor.src.start + 1,
                    end: anchor.src.end,
                }));
            }
            node = Some(n);
        }
        Tok::BlockMap(_) | Tok::BlockSeq(_) | Tok::Flow(_) if ctx.depth >= MAX_COLLECTION_DEPTH => {
            // The package recurses here until V8's stack runs out and reports it on the collection it was composing.
            errs.push(
                tok_pos(token),
                "RESOURCE_EXHAUSTION",
                "Maximum call stack size exceeded",
                false,
            );
        }
        Tok::BlockMap(_) | Tok::BlockSeq(_) | Tok::Flow(_) => {
            ctx.depth += 1;
            let mut n = compose_collection(ctx, token, props, errs);
            ctx.depth -= 1;
            if let Some(anchor) = anchor {
                n.anchor = Some(ctx.text(Src {
                    start: anchor.src.start + 1,
                    end: anchor.src.end,
                }));
            }
            node = Some(n);
        }
        _ => {
            let message = match token {
                Tok::Error { message, .. } => message.clone(),
                other => format!("Unsupported token (type: {})", other.type_name()),
            };
            errs.push(tok_pos(token), "UNEXPECTED_TOKEN", message, false);
        }
    }
    let mut node = match node {
        Some(node) => node,
        None => compose_empty_node(ctx, token.offset(), None, None, props, errs),
    };
    if let Some(anchor) = anchor
        && node.anchor.as_deref() == Some("")
    {
        errs.push(
            st_pos(&anchor),
            "BAD_ALIAS",
            "Anchor cannot be an empty string",
            false,
        );
    }
    if !props.comment.is_empty() {
        let empty_plain =
            matches!(token, Tok::FlowScalar(f) if f.ty == TT::Scalar && f.src.len() == 0);
        if empty_plain {
            node.comment = Some(props.comment.clone());
        } else {
            node.comment_before = Some(props.comment.clone());
        }
    }
    node
}

pub(super) fn compose_empty_node(
    ctx: &mut Ctx,
    offset: usize,
    before: Option<&[SourceToken]>,
    pos: Option<usize>,
    props: &Props,
    errs: &mut Errs,
) -> Node {
    let token = Tok::FlowScalar(FlowScalarTok {
        ty: TT::Scalar,
        offset: empty_scalar_position(offset, before, pos),
        indent: 0,
        src: Src { start: 0, end: 0 },
        end: None,
    });
    let mut node = compose_scalar(ctx, &token, props.tag, errs);
    if let Some(anchor) = props.anchor {
        let name = ctx.text(Src {
            start: anchor.src.start + 1,
            end: anchor.src.end,
        });
        if name.is_empty() {
            errs.push(
                st_pos(&anchor),
                "BAD_ALIAS",
                "Anchor cannot be an empty string",
                false,
            );
        }
        node.anchor = Some(name);
    }
    if !props.comment.is_empty() {
        node.comment = Some(props.comment.clone());
        node.range.2 = props.end;
    }
    node
}

fn compose_alias(ctx: &mut Ctx, f: &FlowScalarTok, errs: &mut Errs) -> Node {
    let source = ctx.text(f.src);
    let name = source.get(1..).unwrap_or("").to_owned();
    if name.is_empty() {
        errs.push(
            at(f.offset),
            "BAD_ALIAS",
            "Alias cannot be an empty string",
            false,
        );
    }
    if name.ends_with(':') {
        errs.push(
            at(f.offset + f.src.len() - 1),
            "BAD_ALIAS",
            "Alias ending in : is ambiguous",
            true,
        );
    }
    let value_end = f.offset + f.src.len();
    let (comment, end) = resolve_end(ctx, f.end.as_deref(), value_end, true, errs);
    let mut node = new_node(NodeKind::Alias(name), (f.offset, value_end, end));
    if !comment.is_empty() {
        node.comment = Some(comment);
    }
    node
}

// ---------------------------------------------------------------------------------------------------------------
// Scalars

enum ScalarTag {
    Str,
    Null,
    Bool,
    IntOct,
    Int,
    IntHex,
    FloatNaN,
    FloatExp,
    Float,
    /// A known YAML 1.1 scalar tag: binary, merge or timestamp.
    Known(&'static str),
    // The YAML 1.1 schema's own tags.
    Bool11(bool),
    IntBin11,
    IntOct11,
    Int11,
    IntHex11,
    Float11,
    IntTime,
    FloatTime,
}

/// The `timestamp` tag's test: `yyyy-m-d`, optionally a time `h:m:s(.f)` after `t`, `T` or blanks, and a zone.
fn test_timestamp(v: &[u16]) -> bool {
    let Some(s) = ascii(v) else { return false };
    let b = s.as_bytes();
    let mut i = 0;
    let digits = |i: &mut usize, min: usize, max: usize| -> bool {
        let start = *i;
        while *i < b.len() && *i - start < max && b[*i].is_ascii_digit() {
            *i += 1;
        }
        *i - start >= min
    };
    let lit = |i: &mut usize, c: u8| -> bool {
        if b.get(*i) == Some(&c) {
            *i += 1;
            true
        } else {
            false
        }
    };
    if !(digits(&mut i, 4, 4)
        && lit(&mut i, b'-')
        && digits(&mut i, 1, 2)
        && lit(&mut i, b'-')
        && digits(&mut i, 1, 2))
    {
        return false;
    }
    if i == b.len() {
        return true;
    }
    // A regular expression backtracks over the one- or two-digit day; the time needs a separator after the day
    // anyway, so a third digit fails either way.
    if b[i] == b't' || b[i] == b'T' {
        i += 1;
    } else if b[i] == b' ' || b[i] == b'\t' {
        while i < b.len() && (b[i] == b' ' || b[i] == b'\t') {
            i += 1;
        }
    } else {
        return false;
    }
    if !(digits(&mut i, 1, 2)
        && lit(&mut i, b':')
        && digits(&mut i, 1, 2)
        && lit(&mut i, b':')
        && digits(&mut i, 1, 2))
    {
        return false;
    }
    if lit(&mut i, b'.') && !digits(&mut i, 1, usize::MAX) {
        return false;
    }
    if i == b.len() {
        return true;
    }
    while i < b.len() && (b[i] == b' ' || b[i] == b'\t') {
        i += 1;
    }
    if lit(&mut i, b'Z') {
        return i == b.len();
    }
    if !(lit(&mut i, b'-') || lit(&mut i, b'+')) {
        return false;
    }
    // `[012]?[0-9]`, then optionally `:[0-9]{2}`.
    let rest = &b[i..];
    let zone_ok = |hours: &[u8], tail: &[u8]| -> bool {
        let hours_ok = match hours {
            [h] => h.is_ascii_digit(),
            [a, h] => (b'0'..=b'2').contains(a) && h.is_ascii_digit(),
            _ => false,
        };
        hours_ok
            && (tail.is_empty()
                || (tail.len() == 3
                    && tail[0] == b':'
                    && tail[1].is_ascii_digit()
                    && tail[2].is_ascii_digit()))
    };
    (1..=2.min(rest.len())).any(|n| zone_ok(&rest[..n], &rest[n..]))
}

fn test_null(v: &[u16]) -> bool {
    matches!(v, [] | [0x7e]) || v == utf("null") || v == utf("Null") || v == utf("NULL")
}

fn utf(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

fn ascii(v: &[u16]) -> Option<String> {
    if v.iter().all(|&c| c < 0x80) {
        Some(v.iter().map(|&c| c as u8 as char).collect())
    } else {
        None
    }
}

fn test_bool(v: &[u16]) -> bool {
    matches!(
        ascii(v).as_deref(),
        Some("true" | "True" | "TRUE" | "false" | "False" | "FALSE")
    )
}

fn digits(s: &str, radix: u32) -> bool {
    !s.is_empty() && s.chars().all(|c| c.is_digit(radix))
}

fn test_int_oct(s: &str) -> bool {
    s.strip_prefix("0o").is_some_and(|d| digits(d, 8))
}

fn test_int(s: &str) -> bool {
    digits(s.strip_prefix(['-', '+']).unwrap_or(s), 10)
}

fn test_int_hex(s: &str) -> bool {
    s.strip_prefix("0x").is_some_and(|d| digits(d, 16))
}

fn test_float_nan(s: &str) -> bool {
    let body = s.strip_prefix(['-', '+']).unwrap_or(s);
    matches!(body, ".inf" | ".Inf" | ".INF") || matches!(s, ".nan" | ".NaN" | ".NAN")
}

/// `[-+]?(?:\.[0-9]+|[0-9]+(?:\.[0-9]*)?)` and the rest, returning the remainder after the mantissa.
fn mantissa(s: &str, require_dot: bool) -> Option<&str> {
    let s = s.strip_prefix(['-', '+']).unwrap_or(s);
    let bytes = s.as_bytes();
    if bytes.first() == Some(&b'.') {
        let n = bytes[1..].iter().take_while(|b| b.is_ascii_digit()).count();
        if n == 0 {
            return None;
        }
        return Some(&s[1 + n..]);
    }
    let n = bytes.iter().take_while(|b| b.is_ascii_digit()).count();
    if n == 0 {
        return None;
    }
    if bytes.get(n) == Some(&b'.') {
        let m = bytes[n + 1..]
            .iter()
            .take_while(|b| b.is_ascii_digit())
            .count();
        return Some(&s[n + 1 + m..]);
    }
    if require_dot { None } else { Some(&s[n..]) }
}

fn test_float_exp(s: &str) -> bool {
    let Some(rest) = mantissa(s, false) else {
        return false;
    };
    let Some(rest) = rest.strip_prefix(['e', 'E']) else {
        return false;
    };
    digits(rest.strip_prefix(['-', '+']).unwrap_or(rest), 10)
}

fn test_float(s: &str) -> bool {
    mantissa(s, true).is_some_and(str::is_empty)
}

/// `parseInt(digits, radix)` for a string the tag's test accepted.
fn parse_int(text: &str, radix: u32) -> f64 {
    let (negative, body) = match text.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, text.strip_prefix('+').unwrap_or(text)),
    };
    let value = if radix == 10 {
        body.parse::<f64>().unwrap_or(f64::NAN)
    } else {
        // Exact for power-of-two radices: accumulate the bits, round once.
        let mut value = 0u128;
        let mut overflow = false;
        for c in body.chars() {
            let d = c.to_digit(radix).unwrap_or(0) as u128;
            match value
                .checked_mul(radix as u128)
                .and_then(|v| v.checked_add(d))
            {
                Some(v) => value = v,
                None => {
                    overflow = true;
                    break;
                }
            }
        }
        if overflow {
            big_radix_to_f64(body, radix)
        } else {
            value as f64
        }
    };
    if negative { -value } else { value }
}

fn big_radix_to_f64(body: &str, radix: u32) -> f64 {
    let bits_per = if radix == 16 { 4 } else { 3 };
    let mut bits: Vec<bool> = Vec::new();
    for c in body.chars() {
        let d = c.to_digit(radix).unwrap_or(0);
        for k in (0..bits_per).rev() {
            bits.push((d >> k) & 1 == 1);
        }
    }
    let first = bits.iter().position(|&b| b).unwrap_or(bits.len());
    let bits = &bits[first..];
    if bits.is_empty() {
        return 0.0;
    }
    let exponent = bits.len() as i32 - 1;
    if exponent > 1023 {
        return f64::INFINITY;
    }
    let mut mantissa: u64 = 0;
    for &b in bits.iter().take(53) {
        mantissa = (mantissa << 1) | b as u64;
    }
    let mut shift = bits.len().saturating_sub(53) as i32;
    if bits.len() > 53 {
        let round = bits[53];
        let sticky = bits[54..].iter().any(|&b| b);
        if round && (sticky || mantissa & 1 == 1) {
            mantissa += 1;
            if mantissa == 1 << 53 {
                mantissa >>= 1;
                shift += 1;
            }
        }
    }
    let value = mantissa as f64 * 2f64.powi(shift);
    if exponent > 1023 {
        f64::INFINITY
    } else {
        value
    }
}

fn parse_float(text: &str) -> f64 {
    let t = text.strip_suffix('.').unwrap_or(text);
    let t = t.replace(".e", "e").replace(".E", "E");
    t.parse::<f64>().unwrap_or(f64::NAN)
}

fn resolve_tag(tag: &ScalarTag, value: &[u16]) -> ScalarValue {
    let s = ascii(value).unwrap_or_default();
    match tag {
        ScalarTag::Str => to_scalar_string(value),
        ScalarTag::Null => ScalarValue::Null,
        ScalarTag::Bool => ScalarValue::Bool(matches!(value.first(), Some(0x74 | 0x54))),
        ScalarTag::IntOct => ScalarValue::Number(parse_int(&s[2..], 8)),
        ScalarTag::Int => ScalarValue::Number(parse_int(&s, 10)),
        ScalarTag::IntHex => ScalarValue::Number(parse_int(&s[2..], 16)),
        ScalarTag::FloatNaN => ScalarValue::Number(if s.to_ascii_lowercase().ends_with("nan") {
            f64::NAN
        } else if s.starts_with('-') {
            f64::NEG_INFINITY
        } else {
            f64::INFINITY
        }),
        ScalarTag::FloatExp | ScalarTag::Float => ScalarValue::Number(parse_float(&s)),
        ScalarTag::Bool11(b) => ScalarValue::Bool(*b),
        ScalarTag::IntBin11 => ScalarValue::Number(int_resolve_11(&s, 2, 2)),
        ScalarTag::IntOct11 => ScalarValue::Number(int_resolve_11(&s, 1, 8)),
        ScalarTag::Int11 => ScalarValue::Number(int_resolve_11(&s, 0, 10)),
        ScalarTag::IntHex11 => ScalarValue::Number(int_resolve_11(&s, 2, 16)),
        ScalarTag::Float11 => ScalarValue::Number(js_parse_float(&s.replace('_', ""))),
        ScalarTag::IntTime | ScalarTag::FloatTime => ScalarValue::Number(parse_sexagesimal(&s)),
        // The package builds a Buffer (kept as its bytes), a Symbol or a Date (recorded by class).
        ScalarTag::Known("tag:yaml.org,2002:binary") => ScalarValue::Bytes(node_base64(value)),
        ScalarTag::Known(tag) => ScalarValue::Opaque(
            match *tag {
                "tag:yaml.org,2002:merge" => "Symbol",
                _ => "Date",
            }
            .to_owned(),
        ),
    }
}

/// Node.js `Buffer.from(source, 'base64')`: each unit of the standard or URL-safe alphabet counts, `=` ends the
/// data, every other unit is skipped, and a final group of one unit is dropped.
pub(crate) fn node_base64(source: &[u16]) -> Vec<u8> {
    let mut bits: u32 = 0;
    let mut count = 0u32;
    let mut out = Vec::with_capacity(source.len() * 3 / 4);
    for &unit in source {
        let value = match unit {
            0x41..=0x5a => unit - 0x41,
            0x61..=0x7a => unit - 0x61 + 26,
            0x30..=0x39 => unit - 0x30 + 52,
            0x2b | 0x2d => 62,
            0x2f | 0x5f => 63,
            0x3d => break,
            _ => continue,
        };
        bits = (bits << 6) | u32::from(value);
        count += 1;
        if count == 4 {
            out.extend_from_slice(&[(bits >> 16) as u8, (bits >> 8) as u8, bits as u8]);
            bits = 0;
            count = 0;
        }
    }
    match count {
        2 => out.push((bits >> 4) as u8),
        3 => out.extend_from_slice(&[(bits >> 10) as u8, (bits >> 2) as u8]),
        _ => {}
    }
    out
}

/// A string from UTF-16 units; one with a lone surrogate (only an escape can make one) keeps its units.
fn to_scalar_string(value: &[u16]) -> ScalarValue {
    match String::from_utf16(value) {
        Ok(text) => ScalarValue::String(text),
        Err(_) => ScalarValue::IllFormed(value.to_vec()),
    }
}

/// The default tags of the core schema, in order, whose test the value passes (`findScalarTagByTest`).
fn find_tag_by_test(value: &[u16]) -> ScalarTag {
    if test_null(value) {
        return ScalarTag::Null;
    }
    if test_bool(value) {
        return ScalarTag::Bool;
    }
    let Some(s) = ascii(value) else {
        return ScalarTag::Str;
    };
    if test_int_oct(&s) {
        ScalarTag::IntOct
    } else if test_int(&s) {
        ScalarTag::Int
    } else if test_int_hex(&s) {
        ScalarTag::IntHex
    } else if test_float_nan(&s) {
        ScalarTag::FloatNaN
    } else if test_float_exp(&s) {
        ScalarTag::FloatExp
    } else if test_float(&s) {
        ScalarTag::Float
    } else {
        ScalarTag::Str
    }
}

/// `intResolve` of the YAML 1.1 schema: the digits after the sign and prefix, without underscores.
fn int_resolve_11(s: &str, offset: usize, radix: u32) -> f64 {
    let negative = s.starts_with('-');
    let offset = if s.starts_with(['-', '+']) {
        offset + 1
    } else {
        offset
    };
    let digits = s[offset..].replace('_', "");
    let n = if digits.is_empty() {
        f64::NAN
    } else {
        parse_int(&digits, radix)
    };
    if negative { -n } else { n }
}

/// `parseSexagesimal(str, false)`.
fn parse_sexagesimal(s: &str) -> f64 {
    let negative = s.starts_with('-');
    let parts = s.strip_prefix(['-', '+']).unwrap_or(s).replace('_', "");
    let res = parts
        .split(':')
        .fold(0.0, |res, p| res * 60.0 + js_number(p));
    if negative { -res } else { res }
}

/// `Number(text)` for the digit strings `parseSexagesimal` sees.
fn js_number(text: &str) -> f64 {
    if text.is_empty() {
        return 0.0;
    }
    js_parse_float(text)
}

/// `parseFloat`: the longest prefix that is a decimal literal (or `Infinity`), after leading white space.
fn js_parse_float(text: &str) -> f64 {
    let b = text.trim_start().as_bytes();
    let mut i = 0;
    if i < b.len() && (b[i] == b'+' || b[i] == b'-') {
        i += 1;
    }
    if b[i..].starts_with(b"Infinity") {
        return if b.first() == Some(&b'-') {
            f64::NEG_INFINITY
        } else {
            f64::INFINITY
        };
    }
    let int_start = i;
    while i < b.len() && b[i].is_ascii_digit() {
        i += 1;
    }
    let mut mantissa_digits = i - int_start;
    if i < b.len() && b[i] == b'.' {
        let frac_start = i + 1;
        let mut j = frac_start;
        while j < b.len() && b[j].is_ascii_digit() {
            j += 1;
        }
        if mantissa_digits > 0 || j > frac_start {
            mantissa_digits += j - frac_start;
            i = j;
        }
    }
    if mantissa_digits == 0 {
        return f64::NAN;
    }
    let mut end = i;
    if i < b.len() && (b[i] == b'e' || b[i] == b'E') {
        let mut j = i + 1;
        if j < b.len() && (b[j] == b'+' || b[j] == b'-') {
            j += 1;
        }
        let exp_start = j;
        while j < b.len() && b[j].is_ascii_digit() {
            j += 1;
        }
        if j > exp_start {
            end = j;
        }
    }
    let literal = std::str::from_utf8(&b[..end]).unwrap_or("");
    let literal = literal.strip_suffix('.').unwrap_or(literal);
    literal
        .replace(".e", "e")
        .replace(".E", "E")
        .parse::<f64>()
        .unwrap_or(f64::NAN)
}

fn test_bool_11(s: &str) -> Option<bool> {
    match s {
        "Y" | "y" | "Yes" | "yes" | "YES" | "True" | "true" | "TRUE" | "On" | "on" | "ON" => {
            Some(true)
        }
        "N" | "n" | "No" | "no" | "NO" | "False" | "false" | "FALSE" | "Off" | "off" | "OFF" => {
            Some(false)
        }
        _ => None,
    }
}

/// `[-+]?` then `prefix`, then at least one character of `allowed`.
fn signed_with(s: &str, prefix: &str, allowed: impl Fn(char) -> bool) -> bool {
    let body = s.strip_prefix(['-', '+']).unwrap_or(s);
    body.strip_prefix(prefix)
        .is_some_and(|rest| !rest.is_empty() && rest.chars().all(allowed))
}

fn test_int_11(s: &str) -> bool {
    let body = s.strip_prefix(['-', '+']).unwrap_or(s);
    body.starts_with(|c: char| c.is_ascii_digit())
        && body.chars().all(|c| c.is_ascii_digit() || c == '_')
}

/// `[-+]?(?:[0-9][0-9_]*)?(?:\.[0-9_]*)?[eE][-+]?[0-9]+`
fn test_float_exp_11(s: &str) -> bool {
    let body = s.strip_prefix(['-', '+']).unwrap_or(s);
    let Some(e) = body.find(['e', 'E']) else {
        return false;
    };
    let (mantissa, exponent) = (&body[..e], &body[e + 1..]);
    let exponent = exponent.strip_prefix(['-', '+']).unwrap_or(exponent);
    if exponent.is_empty() || !exponent.chars().all(|c| c.is_ascii_digit()) {
        return false;
    }
    let (int, frac) = match mantissa.find('.') {
        Some(dot) => (&mantissa[..dot], Some(&mantissa[dot + 1..])),
        None => (mantissa, None),
    };
    let int_ok = int.is_empty()
        || (int.starts_with(|c: char| c.is_ascii_digit())
            && int.chars().all(|c| c.is_ascii_digit() || c == '_'));
    int_ok && frac.is_none_or(|f| f.chars().all(|c| c.is_ascii_digit() || c == '_'))
}

/// `[-+]?(?:[0-9][0-9_]*)?\.[0-9_]*`
fn test_float_11(s: &str) -> bool {
    let body = s.strip_prefix(['-', '+']).unwrap_or(s);
    let Some(dot) = body.find('.') else {
        return false;
    };
    let (int, frac) = (&body[..dot], &body[dot + 1..]);
    (int.is_empty()
        || (int.starts_with(|c: char| c.is_ascii_digit())
            && int.chars().all(|c| c.is_ascii_digit() || c == '_')))
        && frac.chars().all(|c| c.is_ascii_digit() || c == '_')
}

/// `[-+]?[0-9][0-9_]*(?::[0-5]?[0-9])+`, with `\.[0-9_]*` after it for the float form.
fn test_time(s: &str, float: bool) -> bool {
    let body = s.strip_prefix(['-', '+']).unwrap_or(s);
    let body = if float {
        let Some(dot) = body.rfind('.') else {
            return false;
        };
        if !body[dot + 1..]
            .chars()
            .all(|c| c.is_ascii_digit() || c == '_')
        {
            return false;
        }
        &body[..dot]
    } else {
        body
    };
    let mut parts = body.split(':');
    let first = parts.next().unwrap_or("");
    if !(first.starts_with(|c: char| c.is_ascii_digit())
        && first.chars().all(|c| c.is_ascii_digit() || c == '_'))
    {
        return false;
    }
    let mut count = 0;
    for part in parts {
        count += 1;
        let ok = match part.as_bytes() {
            [d] => d.is_ascii_digit(),
            [a, d] => (b'0'..=b'5').contains(a) && d.is_ascii_digit(),
            _ => false,
        };
        if !ok {
            return false;
        }
    }
    count > 0
}

/// The default tags of the YAML 1.1 schema, in order, whose test the value passes.
fn find_tag_by_test_11(value: &[u16], at_key: bool) -> ScalarTag {
    if test_null(value) {
        return ScalarTag::Null;
    }
    let Some(s) = ascii(value) else {
        return ScalarTag::Str;
    };
    let hex = |c: char| c.is_ascii_hexdigit() || c == '_';
    if let Some(b) = test_bool_11(&s) {
        ScalarTag::Bool11(b)
    } else if signed_with(&s, "0b", |c| c == '0' || c == '1' || c == '_') {
        ScalarTag::IntBin11
    } else if signed_with(&s, "0", |c| ('0'..='7').contains(&c) || c == '_') {
        ScalarTag::IntOct11
    } else if test_int_11(&s) {
        ScalarTag::Int11
    } else if signed_with(&s, "0x", hex) {
        ScalarTag::IntHex11
    } else if test_float_nan(&s) {
        ScalarTag::FloatNaN
    } else if test_float_exp_11(&s) || test_float_11(&s) {
        ScalarTag::Float11
    } else if at_key && s == "<<" {
        ScalarTag::Known("tag:yaml.org,2002:merge")
    } else if test_time(&s, false) {
        ScalarTag::IntTime
    } else if test_time(&s, true) {
        ScalarTag::FloatTime
    } else if test_timestamp(value) {
        ScalarTag::Known("tag:yaml.org,2002:timestamp")
    } else {
        ScalarTag::Str
    }
}

/// `findScalarTagByName` with the YAML 1.1 schema (which resolves no other known tags).
fn find_tag_by_name_11(
    value: &[u16],
    name: &str,
    tag_token: &SourceToken,
    errs: &mut Errs,
) -> ScalarTag {
    let s = ascii(value).unwrap_or_default();
    let found = match name {
        "!" | STR_TAG => return ScalarTag::Str,
        "tag:yaml.org,2002:binary" => return ScalarTag::Known("tag:yaml.org,2002:binary"),
        "tag:yaml.org,2002:null" => test_null(value).then_some(ScalarTag::Null),
        "tag:yaml.org,2002:bool" => test_bool_11(&s).map(ScalarTag::Bool11),
        "tag:yaml.org,2002:int" => match find_tag_by_test_11(value, false) {
            tag @ (ScalarTag::IntBin11
            | ScalarTag::IntOct11
            | ScalarTag::Int11
            | ScalarTag::IntHex11
            | ScalarTag::IntTime) => Some(tag),
            _ => None,
        },
        "tag:yaml.org,2002:float" => {
            if test_float_nan(&s) {
                Some(ScalarTag::FloatNaN)
            } else if test_float_exp_11(&s) || test_float_11(&s) {
                Some(ScalarTag::Float11)
            } else if test_time(&s, true) {
                Some(ScalarTag::FloatTime)
            } else {
                None
            }
        }
        "tag:yaml.org,2002:merge" => {
            (s == "<<").then_some(ScalarTag::Known("tag:yaml.org,2002:merge"))
        }
        "tag:yaml.org,2002:timestamp" => {
            test_timestamp(value).then_some(ScalarTag::Known("tag:yaml.org,2002:timestamp"))
        }
        _ => None,
    };
    found.unwrap_or_else(|| {
        errs.push(
            st_pos(tag_token),
            "TAG_RESOLVE_FAILED",
            format!("Unresolved tag: {name}"),
            true,
        );
        ScalarTag::Str
    })
}

fn find_tag_by_name(
    value: &[u16],
    name: &str,
    tag_token: &SourceToken,
    errs: &mut Errs,
) -> ScalarTag {
    if name == "!" {
        return ScalarTag::Str;
    }
    let s = ascii(value).unwrap_or_default();
    let candidates: Option<Vec<(ScalarTag, bool)>> = match name {
        STR_TAG => return ScalarTag::Str,
        "tag:yaml.org,2002:null" => Some(vec![(ScalarTag::Null, test_null(value))]),
        "tag:yaml.org,2002:bool" => Some(vec![(ScalarTag::Bool, test_bool(value))]),
        "tag:yaml.org,2002:int" => Some(vec![
            (
                ScalarTag::IntOct,
                test_int_oct(&s) && ascii(value).is_some(),
            ),
            (ScalarTag::Int, test_int(&s) && ascii(value).is_some()),
            (
                ScalarTag::IntHex,
                test_int_hex(&s) && ascii(value).is_some(),
            ),
        ]),
        "tag:yaml.org,2002:float" => Some(vec![
            (
                ScalarTag::FloatNaN,
                test_float_nan(&s) && ascii(value).is_some(),
            ),
            (
                ScalarTag::FloatExp,
                test_float_exp(&s) && ascii(value).is_some(),
            ),
            (ScalarTag::Float, test_float(&s) && ascii(value).is_some()),
        ]),
        _ => None,
    };
    if let Some(candidates) = candidates
        && let Some((tag, _)) = candidates.into_iter().find(|(_, ok)| *ok)
    {
        return tag;
    }
    if let Some((tag, None)) = KNOWN_TAGS.iter().find(|(tag, _)| *tag == name) {
        return ScalarTag::Known(tag);
    }
    errs.push(
        st_pos(tag_token),
        "TAG_RESOLVE_FAILED",
        format!("Unresolved tag: {name}"),
        name != STR_TAG,
    );
    ScalarTag::Str
}

pub(super) fn compose_scalar(
    ctx: &mut Ctx,
    token: &Tok,
    tag_token: Option<SourceToken>,
    errs: &mut Errs,
) -> Node {
    let (value, comment, range) = match token {
        Tok::BlockScalar(bs) => resolve_block_scalar(ctx, bs, errs),
        Tok::FlowScalar(fs) => resolve_flow_scalar(ctx, fs, errs),
        _ => unreachable!("scalar token"),
    };
    let tag_name = match tag_token {
        Some(t) => {
            let source = ctx.text(t.src);
            ctx.directives
                .tag_name(&source, |message| {
                    errs.push(st_pos(&t), "TAG_RESOLVE_FAILED", message, false)
                })
                // An empty name (the verbatim `!<>`) is falsy, as no tag.
                .filter(|name| !name.is_empty())
        }
        None => None,
    };
    let yaml11 = ctx.yaml11();
    let tag = if let (Some(name), Some(t)) = (&tag_name, &tag_token) {
        if yaml11 {
            find_tag_by_name_11(&value, name, t, errs)
        } else {
            find_tag_by_name(&value, name, t, errs)
        }
    } else if matches!(token, Tok::FlowScalar(f) if f.ty == TT::Scalar) {
        if yaml11 {
            find_tag_by_test_11(&value, ctx.at_key)
        } else {
            find_tag_by_test(&value)
        }
    } else {
        ScalarTag::Str
    };
    let mut tag = tag;
    if let ScalarTag::Known("tag:yaml.org,2002:timestamp") = tag
        && !test_timestamp(&value)
    {
        let pos = match &tag_token {
            Some(t) => st_pos(t),
            None => tok_pos(token),
        };
        errs.push(
            pos,
            "TAG_RESOLVE_FAILED",
            "!!timestamp expects a date, starting with yyyy-mm-dd",
            false,
        );
        tag = ScalarTag::Str;
    }
    let mut node = new_node(NodeKind::Scalar(resolve_tag(&tag, &value)), range);
    node.tag = tag_name;
    if !comment.is_empty() {
        node.comment = Some(comment);
    }
    node
}

fn resolve_flow_scalar(
    ctx: &Ctx,
    fs: &FlowScalarTok,
    errs: &mut Errs,
) -> (Vec<u16>, String, (usize, usize, usize)) {
    let source = ctx.units(fs.src);
    let offset = fs.offset;
    let mut on_error =
        |rel: usize, code: &str, message: String| errs.push(at(offset + rel), code, message, false);
    let value = match fs.ty {
        TT::Scalar => plain_value(source, &mut on_error),
        TT::SingleQuotedScalar => single_quoted_value(source, &mut on_error),
        _ => double_quoted_value(source, &mut on_error),
    };
    let value_end = offset + source.len();
    let (comment, end) = resolve_end(ctx, fs.end.as_deref(), value_end, true, errs);
    (value, comment, (offset, value_end, end))
}

fn plain_value(source: &[u16], on_error: &mut impl FnMut(usize, &str, String)) -> Vec<u16> {
    let bad = match source.first() {
        Some(0x09) => Some("a tab character".to_owned()),
        Some(0x2c) => Some("flow indicator character ,".to_owned()),
        Some(0x25) => Some("directive indicator character %".to_owned()),
        Some(&c @ (0x7c | 0x3e)) => Some(format!("block scalar indicator {}", c as u8 as char)),
        Some(&c @ (0x40 | 0x60)) => Some(format!("reserved character {}", c as u8 as char)),
        _ => None,
    };
    if let Some(bad) = bad {
        on_error(
            0,
            "BAD_SCALAR_START",
            format!("Plain value cannot start with {bad}"),
        );
    }
    unfold_lines(source)
}

fn single_quoted_value(source: &[u16], on_error: &mut impl FnMut(usize, &str, String)) -> Vec<u16> {
    if source.last() != Some(&0x27) || source.len() == 1 {
        on_error(
            source.len(),
            "MISSING_CHAR",
            "Missing closing 'quote".to_owned(),
        );
    }
    let inner = if source.len() >= 2 {
        &source[1..source.len() - 1]
    } else {
        &[][..]
    };
    let unfolded = unfold_lines(inner);
    let mut out = Vec::with_capacity(unfolded.len());
    let mut i = 0;
    while i < unfolded.len() {
        if unfolded[i] == 0x27 && unfolded.get(i + 1) == Some(&0x27) {
            out.push(0x27);
            i += 2;
        } else {
            out.push(unfolded[i]);
            i += 1;
        }
    }
    out
}

fn trim_end_ws(s: &[u16]) -> &[u16] {
    let mut end = s.len();
    while end > 0 && matches!(s[end - 1], 0x20 | 0x09) {
        end -= 1;
    }
    &s[..end]
}

fn trim_both_ws(s: &[u16]) -> &[u16] {
    let s = trim_end_ws(s);
    let mut start = 0;
    while start < s.len() && matches!(s[start], 0x20 | 0x09) {
        start += 1;
    }
    &s[start..]
}

fn unfold_lines(source: &[u16]) -> Vec<u16> {
    // `/(.*?)\r?\n/sy`: each line up to a newline, without a \r right before it.
    let next_line = |from: usize| -> Option<(usize, usize, usize)> {
        let nl = source[from..].iter().position(|&c| c == 0x0a)? + from;
        let content_end = if nl > from && source[nl - 1] == 0x0d {
            nl - 1
        } else {
            nl
        };
        Some((from, content_end, nl + 1))
    };
    let Some((s, e, mut pos)) = next_line(0) else {
        return source.to_vec();
    };
    let mut res: Vec<u16> = trim_end_ws(&source[s..e]).to_vec();
    let mut sep: Vec<u16> = vec![0x20];
    while let Some((s, e, next)) = next_line(pos) {
        let lm = trim_both_ws(&source[s..e]);
        if lm.is_empty() {
            if sep == [0x0a] {
                res.extend_from_slice(&sep);
            } else {
                sep = vec![0x0a];
            }
        } else {
            res.extend_from_slice(&sep);
            res.extend_from_slice(lm);
            sep = vec![0x20];
        }
        pos = next;
    }
    let mut rest = pos;
    while rest < source.len() && matches!(source[rest], 0x20 | 0x09) {
        rest += 1;
    }
    res.extend_from_slice(&sep);
    res.extend_from_slice(&source[rest..]);
    res
}

fn double_quoted_value(source: &[u16], on_error: &mut impl FnMut(usize, &str, String)) -> Vec<u16> {
    let mut res: Vec<u16> = Vec::new();
    let get = |i: usize| source.get(i).copied();
    let mut i = 1;
    while i + 1 < source.len() {
        let ch = source[i];
        if ch == 0x0d && get(i + 1) == Some(0x0a) {
            i += 1;
            continue;
        }
        if ch == 0x0a {
            let (fold, offset) = fold_newline(source, i);
            res.extend(fold);
            i = offset;
        } else if ch == 0x5c {
            i += 1;
            let mut next = get(i);
            let code: Option<&[u16]> = match next {
                Some(0x30) => Some(&[0x00]),
                Some(0x61) => Some(&[0x07]),
                Some(0x62) => Some(&[0x08]),
                Some(0x65) => Some(&[0x1b]),
                Some(0x66) => Some(&[0x0c]),
                Some(0x6e) => Some(&[0x0a]),
                Some(0x72) => Some(&[0x0d]),
                Some(0x74) => Some(&[0x09]),
                Some(0x76) => Some(&[0x0b]),
                Some(0x4e) => Some(&[0x85]),
                Some(0x5f) => Some(&[0xa0]),
                Some(0x4c) => Some(&[0x2028]),
                Some(0x50) => Some(&[0x2029]),
                Some(0x20) => Some(&[0x20]),
                Some(0x22) => Some(&[0x22]),
                Some(0x2f) => Some(&[0x2f]),
                Some(0x5c) => Some(&[0x5c]),
                Some(0x09) => Some(&[0x09]),
                _ => None,
            };
            if let Some(code) = code {
                res.extend_from_slice(code);
            } else if next == Some(0x0a) {
                next = get(i + 1);
                while next == Some(0x20) || next == Some(0x09) {
                    i += 1;
                    next = get(i + 1);
                }
            } else if next == Some(0x0d) && get(i + 1) == Some(0x0a) {
                i += 1;
                next = get(i + 1);
                while next == Some(0x20) || next == Some(0x09) {
                    i += 1;
                    next = get(i + 1);
                }
            } else if matches!(next, Some(0x78 | 0x75 | 0x55)) {
                let length = match next {
                    Some(0x78) => 2,
                    Some(0x75) => 4,
                    _ => 8,
                };
                res.extend(parse_char_code(source, i + 1, length, on_error));
                i += length;
            } else {
                let raw_end = (i + 1).min(source.len());
                let raw = &source[i - 1..raw_end];
                on_error(
                    i - 1,
                    "BAD_DQ_ESCAPE",
                    format!("Invalid escape sequence {}", String::from_utf16_lossy(raw)),
                );
                res.extend_from_slice(raw);
            }
        } else if ch == 0x20 || ch == 0x09 {
            let ws_start = i;
            let mut next = get(i + 1);
            while next == Some(0x20) || next == Some(0x09) {
                i += 1;
                next = get(i + 1);
            }
            if next != Some(0x0a) && !(next == Some(0x0d) && get(i + 2) == Some(0x0a)) {
                if i > ws_start {
                    res.extend_from_slice(&source[ws_start..=i]);
                } else {
                    res.push(ch);
                }
            }
        } else {
            res.push(ch);
        }
        i += 1;
    }
    if source.last() != Some(&0x22) || source.len() == 1 {
        on_error(
            source.len(),
            "MISSING_CHAR",
            "Missing closing \"quote".to_owned(),
        );
    }
    res
}

fn fold_newline(source: &[u16], mut offset: usize) -> (Vec<u16>, usize) {
    let mut fold = Vec::new();
    let mut ch = source.get(offset + 1).copied();
    while matches!(ch, Some(0x20 | 0x09 | 0x0a | 0x0d)) {
        if ch == Some(0x0d) && source.get(offset + 2) != Some(&0x0a) {
            break;
        }
        if ch == Some(0x0a) {
            fold.push(0x0a);
        }
        offset += 1;
        ch = source.get(offset + 1).copied();
    }
    if fold.is_empty() {
        fold.push(0x20);
    }
    (fold, offset)
}

fn parse_char_code(
    source: &[u16],
    offset: usize,
    length: usize,
    on_error: &mut impl FnMut(usize, &str, String),
) -> Vec<u16> {
    let end = (offset + length).min(source.len());
    let cc = if offset <= end {
        &source[offset..end]
    } else {
        &[][..]
    };
    let ok = cc.len() == length
        && cc
            .iter()
            .all(|&c| c < 0x80 && (c as u8).is_ascii_hexdigit());
    let code = if ok {
        u32::from_str_radix(&String::from_utf16_lossy(cc), 16).ok()
    } else {
        None
    };
    match code {
        Some(code) if code <= 0x10ffff => {
            if (0xd800..0xe000).contains(&code) {
                vec![code as u16]
            } else {
                let c = char::from_u32(code).expect("scalar value");
                let mut buf = [0u16; 2];
                c.encode_utf16(&mut buf).to_vec()
            }
        }
        _ => {
            let start = offset - 2;
            let raw_end = (offset + length).min(source.len());
            let raw = &source[start..raw_end];
            on_error(
                start,
                "BAD_DQ_ESCAPE",
                format!("Invalid escape sequence {}", String::from_utf16_lossy(raw)),
            );
            raw.to_vec()
        }
    }
}

struct Header {
    mode: u16,
    indent: usize,
    chomp: u16,
    comment: String,
    length: usize,
}

fn parse_block_scalar_header(ctx: &Ctx, bs: &BlockScalarTok, errs: &mut Errs) -> Option<Header> {
    let Some(Tok::Source(first)) = bs
        .props
        .first()
        .filter(|t| matches!(t, Tok::Source(st) if st.ty == TT::BlockScalarHeader))
    else {
        if let Some(first) = bs.props.first() {
            errs.push(
                tok_pos(first),
                "IMPOSSIBLE",
                "Block scalar header not found",
                false,
            );
        }
        return None;
    };
    let source = ctx.units(first.src);
    let mode = source[0];
    let mut indent = 0usize;
    let mut chomp = 0u16;
    let mut error: Option<usize> = None;
    for (i, &ch) in source.iter().enumerate().skip(1) {
        if chomp == 0 && (ch == 0x2d || ch == 0x2b) {
            chomp = ch;
        } else {
            let n = if (0x31..=0x39).contains(&ch) {
                (ch - 0x30) as usize
            } else {
                0
            };
            if indent == 0 && n != 0 {
                indent = n;
            } else if error.is_none() {
                error = Some(bs.offset + i);
            }
        }
    }
    if let Some(error) = error {
        errs.push(
            at(error),
            "UNEXPECTED_TOKEN",
            format!(
                "Block scalar header includes extra characters: {}",
                ctx.text(first.src)
            ),
            false,
        );
    }
    let mut has_space = false;
    let mut comment = String::new();
    let mut length = source.len();
    for token in &bs.props[1..] {
        match token {
            Tok::Source(st) if st.ty == TT::Space || st.ty == TT::Newline => {
                if st.ty == TT::Space {
                    has_space = true;
                }
                length += st.src.len();
            }
            Tok::Source(st) if st.ty == TT::Comment => {
                if !has_space {
                    errs.push(
                        st_pos(st),
                        "MISSING_CHAR",
                        "Comments must be separated from other tokens by white space characters",
                        false,
                    );
                }
                length += st.src.len();
                comment = ctx.text(Src {
                    start: st.src.start + 1,
                    end: st.src.end,
                });
            }
            Tok::Error { message, src, .. } => {
                errs.push(tok_pos(token), "UNEXPECTED_TOKEN", message.clone(), false);
                length += src.len();
            }
            other => {
                errs.push(
                    tok_pos(other),
                    "UNEXPECTED_TOKEN",
                    format!(
                        "Unexpected token in block scalar header: {}",
                        other.type_name()
                    ),
                    false,
                );
                if let Some(src) = other.source()
                    && src.len() > 0
                {
                    length += src.len();
                }
            }
        }
    }
    Some(Header {
        mode,
        indent,
        chomp,
        comment,
        length,
    })
}

fn resolve_block_scalar(
    ctx: &Ctx,
    bs: &BlockScalarTok,
    errs: &mut Errs,
) -> (Vec<u16>, String, (usize, usize, usize)) {
    let start = bs.offset;
    let Some(header) = parse_block_scalar_header(ctx, bs, errs) else {
        return (Vec::new(), String::new(), (start, start, start));
    };
    let literal = header.mode != 0x3e;
    let source = ctx.units(bs.src);
    // splitLines: [indent, content] per line.
    let mut lines: Vec<(&[u16], &[u16])> = Vec::new();
    if !source.is_empty() {
        for part in source.split(|&c| c == 0x0a) {
            let n = part.iter().take_while(|&&c| c == 0x20).count();
            lines.push((&part[..n], &part[n..]));
        }
    }
    let mut chomp_start = lines.len();
    for i in (0..lines.len()).rev() {
        let content = lines[i].1;
        if content.is_empty() || content == [0x0d] {
            chomp_start = i;
        } else {
            break;
        }
    }
    if chomp_start == 0 {
        let value = if header.chomp == 0x2b && !lines.is_empty() {
            vec![0x0a; 1.max(lines.len() - 1)]
        } else {
            Vec::new()
        };
        let mut end = start + header.length;
        end += source.len();
        return (value, header.comment, (start, end, end));
    }
    let mut trim_indent = bs.indent + header.indent;
    let mut offset = bs.offset + header.length;
    let mut content_start = 0;
    for (i, (indent, content)) in lines.iter().enumerate().take(chomp_start) {
        if content.is_empty() || *content == [0x0d] {
            if header.indent == 0 && indent.len() > trim_indent {
                trim_indent = indent.len();
            }
        } else {
            if indent.len() < trim_indent {
                errs.push(
                    at(offset + indent.len()),
                    "MISSING_CHAR",
                    "Block scalars with more-indented leading empty lines must use an explicit indentation indicator",
                    false,
                );
            }
            if header.indent == 0 {
                trim_indent = indent.len();
            }
            content_start = i;
            if trim_indent == 0 && !ctx.at_root {
                errs.push(
                    at(offset),
                    "BAD_INDENT",
                    "Block scalar values in collections must be indented",
                    false,
                );
            }
            break;
        }
        offset += indent.len() + content.len() + 1;
    }
    for i in (chomp_start..lines.len()).rev() {
        if lines[i].0.len() > trim_indent {
            chomp_start = i + 1;
        }
    }
    let slice_from = |s: &[u16], n: usize| -> Vec<u16> {
        if n < s.len() {
            s[n..].to_vec()
        } else {
            Vec::new()
        }
    };
    let mut value: Vec<u16> = Vec::new();
    let mut sep: Vec<u16> = Vec::new();
    let mut prev_more_indented = false;
    for line in lines.iter().take(content_start) {
        value.extend(slice_from(line.0, trim_indent));
        value.push(0x0a);
    }
    for line in lines.iter().take(chomp_start).skip(content_start) {
        let (mut indent, mut content) = *line;
        offset += indent.len() + content.len() + 1;
        let crlf = content.last() == Some(&0x0d);
        if crlf {
            content = &content[..content.len() - 1];
        }
        if !content.is_empty() && indent.len() < trim_indent {
            let src = if header.indent != 0 {
                "explicit indentation indicator"
            } else {
                "first line"
            };
            errs.push(
                at(offset - content.len() - if crlf { 2 } else { 1 }),
                "BAD_INDENT",
                format!("Block scalar lines must not be less indented than their {src}"),
                false,
            );
            indent = &[];
        }
        if literal {
            value.extend_from_slice(&sep);
            value.extend(slice_from(indent, trim_indent));
            value.extend_from_slice(content);
            sep = vec![0x0a];
        } else if indent.len() > trim_indent || content.first() == Some(&0x09) {
            if sep == [0x20] {
                sep = vec![0x0a];
            } else if !prev_more_indented && sep == [0x0a] {
                sep = vec![0x0a, 0x0a];
            }
            value.extend_from_slice(&sep);
            value.extend(slice_from(indent, trim_indent));
            value.extend_from_slice(content);
            sep = vec![0x0a];
            prev_more_indented = true;
        } else if content.is_empty() {
            if sep == [0x0a] {
                value.push(0x0a);
            } else {
                sep = vec![0x0a];
            }
        } else {
            value.extend_from_slice(&sep);
            value.extend_from_slice(content);
            sep = vec![0x20];
            prev_more_indented = false;
        }
    }
    match header.chomp {
        0x2d => {}
        0x2b => {
            for line in lines.iter().skip(chomp_start) {
                value.push(0x0a);
                value.extend(slice_from(line.0, trim_indent));
            }
            if value.last() != Some(&0x0a) {
                value.push(0x0a);
            }
        }
        _ => value.push(0x0a),
    }
    let end = start + header.length + source.len();
    (value, header.comment, (start, end, end))
}

// ---------------------------------------------------------------------------------------------------------------
// Collections

fn compose_collection(ctx: &mut Ctx, token: &Tok, props: &Props, errs: &mut Errs) -> Node {
    let tag_token = props.tag;
    let tag_name: Option<String> = match tag_token {
        Some(t) => {
            let source = ctx.text(t.src);
            ctx.directives
                .tag_name(&source, |message| {
                    errs.push(st_pos(&t), "TAG_RESOLVE_FAILED", message, false)
                })
                // An empty name (the verbatim `!<>`) is falsy, as no tag.
                .filter(|name| !name.is_empty())
        }
        None => None,
    };
    if matches!(token, Tok::BlockSeq(_)) {
        let last_prop = match (props.anchor, tag_token) {
            (Some(a), Some(t)) => Some(if a.offset > t.offset { a } else { t }),
            (a, t) => a.or(t),
        };
        if let Some(last) = last_prop
            && props
                .newline_after_prop
                .is_none_or(|nl| nl.offset < last.offset)
        {
            errs.push(
                st_pos(&last),
                "MISSING_CHAR",
                "Missing newline after block sequence props",
                false,
            );
        }
    }
    let exp_type = match token {
        Tok::BlockMap(_) => "map",
        Tok::BlockSeq(_) => "seq",
        Tok::Flow(fc) if ctx.units(fc.start.src) == [0x7b] => "map",
        _ => "seq",
    };
    let generic = tag_token.is_none()
        || tag_name.is_none()
        || tag_name.as_deref() == Some("!")
        || (tag_name.as_deref() == Some(MAP_TAG) && exp_type == "map")
        || (tag_name.as_deref() == Some(SEQ_TAG) && exp_type == "seq");
    if generic {
        return resolve_collection(ctx, token, tag_name.as_deref(), errs);
    }
    let name = tag_name.clone().expect("tag name");
    let t = tag_token.expect("tag token");
    let known = KNOWN_TAGS.iter().find(|(tag, _)| *tag == name);
    if !known.is_some_and(|(_, kind)| *kind == Some(exp_type)) {
        if let Some((tag, kind)) = known.filter(|_| !ctx.yaml11()) {
            errs.push(
                st_pos(&t),
                "BAD_COLLECTION_TYPE",
                format!(
                    "{tag} used for {exp_type} collection, but expects {}",
                    kind.unwrap_or("scalar")
                ),
                true,
            );
        } else {
            errs.push(
                st_pos(&t),
                "TAG_RESOLVE_FAILED",
                format!("Unresolved tag: {name}"),
                true,
            );
        }
        return resolve_collection(ctx, token, Some(&name), errs);
    }
    // A known collection tag: set (a YAMLSet), omap (a YAMLOMap) or pairs (a sequence of pairs).
    let mut node = resolve_collection(ctx, token, Some(&name), errs);
    let mut on_error =
        |message: String| errs.push(st_pos(&t), "TAG_RESOLVE_FAILED", message, false);
    match (name.as_str(), &mut node.kind) {
        ("tag:yaml.org,2002:set", NodeKind::Map(pairs)) => {
            let all_null = pairs.iter().all(|pair| match &pair.value {
                None => true,
                Some(value) => {
                    matches!(value.kind, NodeKind::Scalar(ScalarValue::Null))
                        && value.comment_before.as_deref().is_none_or(str::is_empty)
                        && value.comment.as_deref().is_none_or(str::is_empty)
                        && value.tag.as_deref().is_none_or(str::is_empty)
                }
            });
            if !all_null {
                on_error("Set items must all have null values".to_owned());
            }
        }
        (tag, NodeKind::Seq(items)) => {
            resolve_pairs(items, &mut on_error);
            if tag == "tag:yaml.org,2002:omap" {
                let mut seen: Vec<&ScalarValue> = Vec::new();
                for item in items.iter() {
                    if let SeqItem::Pair(pair) = item
                        && let NodeKind::Scalar(value) = &pair.key.kind
                    {
                        if seen.iter().any(|v| same_value_zero(v, value)) {
                            on_error(format!(
                                "Ordered maps must not include duplicate keys: {}",
                                template(value)
                            ));
                        } else {
                            seen.push(value);
                        }
                    }
                }
            }
        }
        _ => {}
    }
    node.tag = Some(name);
    node
}

/// `Array.prototype.includes` equality of two scalar values (NaN equals NaN; objects only themselves).
fn same_value_zero(a: &ScalarValue, b: &ScalarValue) -> bool {
    match (a, b) {
        (ScalarValue::Number(x), ScalarValue::Number(y)) => x == y || (x.is_nan() && y.is_nan()),
        (ScalarValue::Opaque(_) | ScalarValue::Bytes(_), _)
        | (_, ScalarValue::Opaque(_) | ScalarValue::Bytes(_)) => false,
        _ => a == b,
    }
}

/// `${value}` of a scalar value.
fn template(value: &ScalarValue) -> String {
    match value {
        ScalarValue::Null => "null".to_owned(),
        ScalarValue::Bool(b) => b.to_string(),
        ScalarValue::Number(n) => erden_package_format::js::number_to_string(*n),
        ScalarValue::String(s) => s.clone(),
        ScalarValue::Opaque(kind) => kind.clone(),
        // `Buffer.prototype.toString()`: UTF-8, invalid sequences replaced.
        ScalarValue::Bytes(bytes) => String::from_utf8_lossy(bytes).into_owned(),
        ScalarValue::IllFormed(units) => String::from_utf16_lossy(units),
    }
}

/// `resolvePairs`: every item of the sequence becomes a pair.
fn resolve_pairs(items: &mut [SeqItem], on_error: &mut impl FnMut(String)) {
    for item in items.iter_mut() {
        let node = match item {
            SeqItem::Pair(_) => continue,
            SeqItem::Node(node) => std::mem::replace(
                node,
                new_node(NodeKind::Scalar(ScalarValue::Null), (0, 0, 0)),
            ),
        };
        let pair = match node.kind {
            NodeKind::Map(pairs) => {
                if pairs.len() > 1 {
                    on_error("Each pair must have its own sequence indicator".to_owned());
                }
                let mut pair = pairs.into_iter().next().unwrap_or_else(|| Pair {
                    // The package's new `Scalar(null)` has no range.
                    key: new_node(NodeKind::Scalar(ScalarValue::Null), (0, 0, 0)),
                    value: None,
                    comment: None,
                    comment_before: None,
                });
                if let Some(cb) = node.comment_before.filter(|cb| !cb.is_empty()) {
                    pair.key.comment_before = Some(
                        match pair.key.comment_before.take().filter(|c| !c.is_empty()) {
                            Some(existing) => format!("{cb}\n{existing}"),
                            None => cb,
                        },
                    );
                }
                if let Some(comment) = node.comment.filter(|c| !c.is_empty()) {
                    let target = match &mut pair.value {
                        Some(value) => value,
                        None => &mut pair.key,
                    };
                    target.comment = Some(match target.comment.take().filter(|c| !c.is_empty()) {
                        Some(existing) => format!("{comment}\n{existing}"),
                        None => comment,
                    });
                }
                pair
            }
            _ => Pair {
                key: node,
                value: None,
                comment: None,
                comment_before: None,
            },
        };
        *item = SeqItem::Pair(pair);
    }
}

fn resolve_collection(ctx: &mut Ctx, token: &Tok, tag_name: Option<&str>, errs: &mut Errs) -> Node {
    let mut coll = match token {
        Tok::BlockMap(bm) => resolve_block_map(ctx, bm, errs),
        Tok::BlockSeq(bs) => resolve_block_seq(ctx, bs, errs),
        Tok::Flow(fc) => resolve_flow_collection(ctx, fc, errs),
        _ => unreachable!("collection token"),
    };
    let class_tag = match coll.kind {
        NodeKind::Map(_) => MAP_TAG,
        _ => SEQ_TAG,
    };
    if tag_name == Some("!") || tag_name == Some(class_tag) {
        coll.tag = Some(class_tag.to_owned());
    } else if let Some(name) = tag_name {
        coll.tag = Some(name.to_owned());
    }
    coll
}

const START_COL_MSG: &str = "All mapping items must start at the same column";

fn resolve_block_map(ctx: &mut Ctx, bm: &CollTok, errs: &mut Errs) -> Node {
    let mut pairs: Vec<Pair> = Vec::new();
    let mut map_comment: Option<String> = None;
    if ctx.at_root {
        ctx.at_root = false;
    }
    let mut offset = bm.offset;
    let mut comment_end: Option<usize> = None;
    for item in &bm.items {
        let Item {
            start,
            key,
            sep,
            value,
            ..
        } = item;
        let key = key.as_deref();
        let value = value.as_deref();
        let next = key
            .map(next_of_tok)
            .or_else(|| sep.as_ref().and_then(|s| s.first()).map(next_of_st));
        let key_props = resolve_props(
            ctx,
            start,
            PropsOpts {
                flow: None,
                indicator: TT::ExplicitKeyInd,
                next,
                offset,
                parent_indent: bm.indent,
                start_on_newline: true,
            },
            errs,
        );
        let implicit_key = key_props.found.is_none();
        if implicit_key {
            if let Some(key) = key {
                if matches!(key, Tok::BlockSeq(_)) {
                    errs.push(
                        at(offset),
                        "BLOCK_AS_IMPLICIT_KEY",
                        "A block sequence may not be used as an implicit map key",
                        false,
                    );
                } else if let Some(indent) = key.indent()
                    && indent != bm.indent
                {
                    errs.push(at(offset), "BAD_INDENT", START_COL_MSG, false);
                }
            }
            if key_props.anchor.is_none() && key_props.tag.is_none() && sep.is_none() {
                comment_end = Some(key_props.end);
                if !key_props.comment.is_empty() {
                    append_comment(&mut map_comment, &key_props.comment);
                }
                continue;
            }
            if key_props.newline_after_prop.is_some() || contains_newline(ctx, key) {
                let pos = match key {
                    Some(key) => tok_pos(key),
                    None => st_pos(start.last().expect("start token")),
                };
                errs.push(
                    pos,
                    "MULTILINE_IMPLICIT_KEY",
                    "Implicit keys need to be on a single line",
                    false,
                );
            }
        } else if key_props.found.map(|f| f.indent) != Some(bm.indent) {
            errs.push(at(offset), "BAD_INDENT", START_COL_MSG, false);
        }
        ctx.at_key = true;
        let key_start = key_props.end;
        let key_node = match key {
            Some(key) => compose_node(ctx, key, &key_props, errs),
            None => compose_empty_node(ctx, key_start, Some(start), None, &key_props, errs),
        };
        ctx.at_key = false;
        if map_includes(&pairs, &key_node) {
            errs.push(
                at(key_start),
                "DUPLICATE_KEY",
                "Map keys must be unique",
                false,
            );
        }
        let empty: Vec<SourceToken> = Vec::new();
        let sep_tokens = sep.as_deref().unwrap_or(&empty);
        let value_props = resolve_props(
            ctx,
            sep_tokens,
            PropsOpts {
                flow: None,
                indicator: TT::MapValueInd,
                next: value.map(next_of_tok),
                offset: key_node.range.2,
                parent_indent: bm.indent,
                start_on_newline: key.is_none() || matches!(key, Some(Tok::BlockScalar(_))),
            },
            errs,
        );
        offset = value_props.end;
        if let Some(found) = value_props.found {
            if implicit_key {
                if matches!(value, Some(Tok::BlockMap(_))) && !value_props.has_newline {
                    errs.push(
                        at(offset),
                        "BLOCK_AS_IMPLICIT_KEY",
                        "Nested mappings are not allowed in compact mappings",
                        false,
                    );
                }
                if (key_props.start as i64) < found.offset as i64 - 1024 {
                    errs.push(
                        range_pos(key_node.range),
                        "KEY_OVER_1024_CHARS",
                        "The : indicator must be at most 1024 chars after the start of an implicit block mapping key",
                        false,
                    );
                }
            }
            let value_node = match value {
                Some(value) => compose_node(ctx, value, &value_props, errs),
                None => compose_empty_node(ctx, offset, Some(sep_tokens), None, &value_props, errs),
            };
            offset = value_node.range.2;
            pairs.push(Pair {
                key: key_node,
                value: Some(value_node),
                comment: None,
                comment_before: None,
            });
        } else {
            if implicit_key {
                errs.push(
                    range_pos(key_node.range),
                    "MISSING_CHAR",
                    "Implicit map keys need to be followed by map values",
                    false,
                );
            }
            let mut key_node = key_node;
            if !value_props.comment.is_empty() {
                append_comment(&mut key_node.comment, &value_props.comment);
            }
            pairs.push(Pair {
                key: key_node,
                value: None,
                comment: None,
                comment_before: None,
            });
        }
    }
    if let Some(ce) = comment_end
        && ce != 0
        && ce < offset
    {
        errs.push(
            at(ce),
            "IMPOSSIBLE",
            "Map comment with trailing content",
            false,
        );
    }
    let mut node = new_node(
        NodeKind::Map(pairs),
        (bm.offset, offset, comment_end.unwrap_or(offset)),
    );
    node.comment = map_comment;
    node
}

fn resolve_block_seq(ctx: &mut Ctx, bs: &CollTok, errs: &mut Errs) -> Node {
    let mut items: Vec<SeqItem> = Vec::new();
    let mut seq_comment: Option<String> = None;
    if ctx.at_root {
        ctx.at_root = false;
    }
    if ctx.at_key {
        ctx.at_key = false;
    }
    let mut offset = bs.offset;
    let mut comment_end: Option<usize> = None;
    for item in &bs.items {
        let value = item.value.as_deref();
        let props = resolve_props(
            ctx,
            &item.start,
            PropsOpts {
                flow: None,
                indicator: TT::SeqItemInd,
                next: value.map(next_of_tok),
                offset,
                parent_indent: bs.indent,
                start_on_newline: true,
            },
            errs,
        );
        if props.found.is_none() {
            if props.anchor.is_some() || props.tag.is_some() || value.is_some() {
                if matches!(value, Some(Tok::BlockSeq(_))) {
                    errs.push(
                        at(props.end),
                        "BAD_INDENT",
                        "All sequence items must start at the same column",
                        false,
                    );
                } else {
                    errs.push(
                        at(offset),
                        "MISSING_CHAR",
                        "Sequence item without - indicator",
                        false,
                    );
                }
            } else {
                comment_end = Some(props.end);
                if !props.comment.is_empty() {
                    seq_comment = Some(props.comment.clone());
                }
                continue;
            }
        }
        let node = match value {
            Some(value) => compose_node(ctx, value, &props, errs),
            None => compose_empty_node(ctx, props.end, Some(&item.start), None, &props, errs),
        };
        offset = node.range.2;
        items.push(SeqItem::Node(node));
    }
    let mut node = new_node(
        NodeKind::Seq(items),
        (bs.offset, offset, comment_end.unwrap_or(offset)),
    );
    node.comment = seq_comment;
    node
}

const BLOCK_MSG: &str = "Block collections are not allowed within flow collections";

fn is_block(token: Option<&Tok>) -> bool {
    matches!(token, Some(Tok::BlockMap(_) | Tok::BlockSeq(_)))
}

/// The comment slot of a composed collection item (`prev.comment` in resolveFlowCollection).
fn last_item_comment(kind: &mut NodeKind) -> Option<&mut Option<String>> {
    match kind {
        NodeKind::Map(pairs) => {
            let pair = pairs.last_mut()?;
            Some(match &mut pair.value {
                Some(value) => &mut value.comment,
                None => &mut pair.key.comment,
            })
        }
        NodeKind::Seq(items) => match items.last_mut()? {
            SeqItem::Node(node) => Some(&mut node.comment),
            SeqItem::Pair(pair) => Some(match &mut pair.value {
                Some(value) => &mut value.comment,
                None => &mut pair.key.comment,
            }),
        },
        _ => None,
    }
}

fn resolve_flow_collection(ctx: &mut Ctx, fc: &FlowTok, errs: &mut Errs) -> Node {
    let is_map = ctx.units(fc.start.src) == [0x7b];
    let fc_name: &'static str = if is_map { "flow map" } else { "flow sequence" };
    let mut kind = if is_map {
        NodeKind::Map(Vec::new())
    } else {
        NodeKind::Seq(Vec::new())
    };
    let mut coll_comment: Option<String> = None;
    let at_root = ctx.at_root;
    if at_root {
        ctx.at_root = false;
    }
    if ctx.at_key {
        ctx.at_key = false;
    }
    let mut offset = fc.offset + fc.start.src.len();
    let n_items = fc.items.len();
    for (i, item) in fc.items.iter().enumerate() {
        let Item {
            start,
            key,
            sep,
            value,
            ..
        } = item;
        let key = key.as_deref();
        let value = value.as_deref();
        let next = key
            .map(next_of_tok)
            .or_else(|| sep.as_ref().and_then(|s| s.first()).map(next_of_st));
        let mut props = resolve_props(
            ctx,
            start,
            PropsOpts {
                flow: Some(fc_name),
                indicator: TT::ExplicitKeyInd,
                next,
                offset,
                parent_indent: fc.indent,
                start_on_newline: false,
            },
            errs,
        );
        if props.found.is_none() {
            if props.anchor.is_none() && props.tag.is_none() && sep.is_none() && value.is_none() {
                if i == 0
                    && let Some(comma) = &props.comma
                {
                    errs.push(
                        st_pos(comma),
                        "UNEXPECTED_TOKEN",
                        format!("Unexpected , in {fc_name}"),
                        false,
                    );
                } else if i + 1 < n_items {
                    errs.push(
                        at(props.start),
                        "UNEXPECTED_TOKEN",
                        format!("Unexpected empty item in {fc_name}"),
                        false,
                    );
                }
                if !props.comment.is_empty() {
                    append_comment(&mut coll_comment, &props.comment);
                }
                offset = props.end;
                continue;
            }
            if !is_map && contains_newline(ctx, key) {
                errs.push(
                    tok_pos(key.expect("key with a newline")),
                    "MULTILINE_IMPLICIT_KEY",
                    "Implicit keys of flow sequence pairs need to be on a single line",
                    false,
                );
            }
        }
        if i == 0 {
            if let Some(comma) = props.comma {
                errs.push(
                    st_pos(&comma),
                    "UNEXPECTED_TOKEN",
                    format!("Unexpected , in {fc_name}"),
                    false,
                );
            }
        } else {
            if props.comma.is_none() {
                errs.push(
                    at(props.start),
                    "MISSING_CHAR",
                    format!("Missing , between {fc_name} items"),
                    false,
                );
            }
            if !props.comment.is_empty() {
                let mut prev_item_comment = String::new();
                for st in start {
                    match st.ty {
                        TT::Comma | TT::Space => {}
                        TT::Comment => {
                            prev_item_comment = ctx.text(Src {
                                start: st.src.start + 1,
                                end: st.src.end,
                            });
                            break;
                        }
                        _ => break,
                    }
                }
                if !prev_item_comment.is_empty() {
                    if let Some(slot) = last_item_comment(&mut kind) {
                        append_comment(slot, &prev_item_comment);
                    }
                    let cut = prev_item_comment.len() + 1;
                    props.comment = props.comment.get(cut..).unwrap_or("").to_owned();
                }
            }
        }
        if !is_map && sep.is_none() && props.found.is_none() {
            let value_node = match value {
                Some(value) => compose_node(ctx, value, &props, errs),
                None => compose_empty_node(ctx, props.end, None, None, &props, errs),
            };
            offset = value_node.range.2;
            if is_block(value) {
                errs.push(
                    range_pos(value_node.range),
                    "BLOCK_IN_FLOW",
                    BLOCK_MSG,
                    false,
                );
            }
            if let NodeKind::Seq(items) = &mut kind {
                items.push(SeqItem::Node(value_node));
            }
        } else {
            ctx.at_key = true;
            let key_start = props.end;
            let key_node = match key {
                Some(key) => compose_node(ctx, key, &props, errs),
                None => compose_empty_node(ctx, key_start, Some(start), None, &props, errs),
            };
            if is_block(key) {
                errs.push(range_pos(key_node.range), "BLOCK_IN_FLOW", BLOCK_MSG, false);
            }
            ctx.at_key = false;
            let empty: Vec<SourceToken> = Vec::new();
            let sep_tokens = sep.as_deref().unwrap_or(&empty);
            let value_props = resolve_props(
                ctx,
                sep_tokens,
                PropsOpts {
                    flow: Some(fc_name),
                    indicator: TT::MapValueInd,
                    next: value.map(next_of_tok),
                    offset: key_node.range.2,
                    parent_indent: fc.indent,
                    start_on_newline: false,
                },
                errs,
            );
            if let Some(found) = value_props.found {
                if !is_map && props.found.is_none() {
                    for st in sep_tokens {
                        if st.offset == found.offset && st.ty == found.ty {
                            break;
                        }
                        if st.ty == TT::Newline {
                            errs.push(
                                st_pos(st),
                                "MULTILINE_IMPLICIT_KEY",
                                "Implicit keys of flow sequence pairs need to be on a single line",
                                false,
                            );
                            break;
                        }
                    }
                    if (props.start as i64) < found.offset as i64 - 1024 {
                        errs.push(
                            st_pos(&found),
                            "KEY_OVER_1024_CHARS",
                            "The : indicator must be at most 1024 chars after the start of an implicit flow sequence key",
                            false,
                        );
                    }
                }
            } else if let Some(value) = value {
                let starts_colon = value
                    .source()
                    .is_some_and(|src| ctx.units(src).first() == Some(&0x3a));
                if starts_colon {
                    errs.push(
                        tok_pos(value),
                        "MISSING_CHAR",
                        format!("Missing space after : in {fc_name}"),
                        false,
                    );
                } else {
                    errs.push(
                        at(value_props.start),
                        "MISSING_CHAR",
                        format!("Missing , or : between {fc_name} items"),
                        false,
                    );
                }
            }
            let value_node = match value {
                Some(value) => Some(compose_node(ctx, value, &value_props, errs)),
                None if value_props.found.is_some() => Some(compose_empty_node(
                    ctx,
                    value_props.end,
                    Some(sep_tokens),
                    None,
                    &value_props,
                    errs,
                )),
                None => None,
            };
            let mut key_node = key_node;
            if let Some(value_node) = &value_node {
                if is_block(value) {
                    errs.push(
                        range_pos(value_node.range),
                        "BLOCK_IN_FLOW",
                        BLOCK_MSG,
                        false,
                    );
                }
            } else if !value_props.comment.is_empty() {
                append_comment(&mut key_node.comment, &value_props.comment);
            }
            let new_offset = match &value_node {
                Some(v) => v.range.2,
                None => value_props.end,
            };
            match &mut kind {
                NodeKind::Map(pairs) => {
                    if map_includes(pairs, &key_node) {
                        errs.push(
                            at(key_start),
                            "DUPLICATE_KEY",
                            "Map keys must be unique",
                            false,
                        );
                    }
                    pairs.push(Pair {
                        key: key_node,
                        value: value_node,
                        comment: None,
                        comment_before: None,
                    });
                }
                NodeKind::Seq(items) => {
                    let end_range = value_node.as_ref().map_or(key_node.range, |v| v.range);
                    let range = (key_node.range.0, end_range.1, end_range.2);
                    let mut map = new_node(
                        NodeKind::Map(vec![Pair {
                            key: key_node,
                            value: value_node,
                            comment: None,
                            comment_before: None,
                        }]),
                        range,
                    );
                    map.flow = true;
                    items.push(SeqItem::Node(map));
                }
                _ => {}
            }
            offset = new_offset;
        }
    }
    let expected_end: u16 = if is_map { 0x7d } else { 0x5d };
    let mut ee: Vec<SourceToken> = fc.end.iter().skip(1).copied().collect();
    let ce = fc.end.first();
    let mut ce_pos = offset;
    if let Some(ce) = ce
        && ctx.units(ce.src) == [expected_end]
    {
        ce_pos = ce.offset + ce.src.len();
    } else {
        let name = if is_map { "Flow map" } else { "Flow sequence" };
        let end_char = expected_end as u8 as char;
        let message = if at_root {
            format!("{name} must end with a {end_char}")
        } else {
            format!(
                "{name} in block collection must be sufficiently indented and end with a {end_char}"
            )
        };
        errs.push(
            at(offset),
            if at_root {
                "MISSING_CHAR"
            } else {
                "BAD_INDENT"
            },
            message,
            false,
        );
        if let Some(ce) = ce
            && ce.src.len() != 1
        {
            ee.insert(0, *ce);
        }
    }
    let range = if !ee.is_empty() {
        let (comment, end) = resolve_end(ctx, Some(&ee), ce_pos, true, errs);
        if !comment.is_empty() {
            append_comment(&mut coll_comment, &comment);
        }
        (fc.offset, ce_pos, end)
    } else {
        (fc.offset, ce_pos, ce_pos)
    };
    let mut node = new_node(kind, range);
    node.flow = true;
    node.comment = coll_comment;
    node
}

// ---------------------------------------------------------------------------------------------------------------
// Documents and the composer

pub(super) struct ComposedDoc {
    pub contents: Option<Node>,
    pub errors: Vec<YamlError>,
    pub warnings: Vec<YamlError>,
    pub comment: Option<String>,
    pub comment_before: Option<String>,
    pub range: (usize, usize, usize),
    pub directives: Directives,
}

fn compose_doc(
    buf: &[u16],
    directives: &mut Directives,
    doc: &super::cst::DocTok,
    errs: &mut Errs,
) -> ComposedDoc {
    let mut ctx = Ctx {
        buf,
        at_key: false,
        at_root: true,
        depth: 0,
        directives: directives.at_document(),
    };
    let value = doc.value.as_deref();
    let next = value
        .map(next_of_tok)
        .or_else(|| doc.end.as_ref().and_then(|e| e.first()).map(next_of_st));
    let props = resolve_props(
        &ctx,
        &doc.start,
        PropsOpts {
            flow: None,
            indicator: TT::DocStart,
            next,
            offset: doc.offset,
            parent_indent: 0,
            start_on_newline: true,
        },
        errs,
    );
    if props.found.is_some() {
        ctx.directives.doc_start = true;
        if matches!(value, Some(Tok::BlockMap(_) | Tok::BlockSeq(_))) && !props.has_newline {
            errs.push(
                at(props.end),
                "MISSING_CHAR",
                "Block collection cannot start on same line with directives-end marker",
                false,
            );
        }
    }
    let contents = match value {
        Some(value) => compose_node(&mut ctx, value, &props, errs),
        None => compose_empty_node(&mut ctx, props.end, Some(&doc.start), None, &props, errs),
    };
    let content_end = contents.range.2;
    let (comment, end) = resolve_end(&ctx, doc.end.as_deref(), content_end, false, errs);
    ComposedDoc {
        contents: Some(contents),
        errors: Vec::new(),
        warnings: Vec::new(),
        comment: if comment.is_empty() {
            None
        } else {
            Some(comment)
        },
        comment_before: None,
        range: (doc.offset, content_end, end),
        directives: ctx.directives,
    }
}

fn parse_prelude(prelude: &[String]) -> (String, bool) {
    let mut comment = String::new();
    let mut at_comment = false;
    let mut after_empty_line = false;
    let mut i = 0;
    while i < prelude.len() {
        let source = &prelude[i];
        match source.chars().next() {
            Some('#') => {
                if !comment.is_empty() {
                    comment.push_str(if after_empty_line { "\n\n" } else { "\n" });
                }
                let rest = &source[1..];
                comment.push_str(if rest.is_empty() { " " } else { rest });
                at_comment = true;
                after_empty_line = false;
            }
            Some('%') => {
                if !prelude.get(i + 1).is_some_and(|next| next.starts_with('#')) {
                    i += 1;
                }
                at_comment = false;
            }
            _ => {
                if !at_comment {
                    after_empty_line = true;
                }
                at_comment = false;
            }
        }
        i += 1;
    }
    (comment, after_empty_line)
}

pub(super) struct Composer<'a> {
    buf: &'a [u16],
    doc: Option<ComposedDoc>,
    at_directives: bool,
    prelude: Vec<String>,
    errs: Errs,
    directives: Directives,
    /// Documents yielded so far.
    pub yielded: Vec<ComposedDoc>,
}

impl<'a> Composer<'a> {
    pub fn new(buf: &'a [u16]) -> Self {
        Composer {
            buf,
            doc: None,
            at_directives: false,
            prelude: Vec::new(),
            errs: Errs {
                errors: Vec::new(),
                warnings: Vec::new(),
            },
            directives: Directives::new(),
            yielded: Vec::new(),
        }
    }

    fn text(&self, src: Src) -> String {
        String::from_utf16_lossy(&self.buf[src.start..src.end])
    }

    fn decorate(&mut self, doc: &mut ComposedDoc, after_doc: bool) {
        let (comment, after_empty_line) = parse_prelude(&self.prelude);
        if !comment.is_empty() {
            if after_doc {
                doc.comment = Some(match &doc.comment {
                    Some(dc) if !dc.is_empty() => format!("{dc}\n{comment}"),
                    _ => comment.clone(),
                });
            } else if after_empty_line || doc.directives.doc_start || doc.contents.is_none() {
                doc.comment_before = Some(comment.clone());
            } else {
                let dc = doc.contents.as_mut().expect("contents");
                let first: Option<&mut Node> = if !dc.flow {
                    match &mut dc.kind {
                        NodeKind::Map(pairs) => pairs.first_mut().map(|p| &mut p.key),
                        NodeKind::Seq(items) => items.first_mut().map(|item| match item {
                            SeqItem::Node(node) => node,
                            SeqItem::Pair(pair) => &mut pair.key,
                        }),
                        _ => None,
                    }
                } else {
                    None
                };
                let target = match first {
                    Some(node) => node,
                    None => dc,
                };
                target.comment_before = Some(match &target.comment_before {
                    Some(cb) if !cb.is_empty() => format!("{comment}\n{cb}"),
                    _ => comment.clone(),
                });
            }
        }
        if after_doc {
            doc.errors.append(&mut self.errs.errors);
            doc.warnings.append(&mut self.errs.warnings);
        } else {
            doc.errors = std::mem::take(&mut self.errs.errors);
            doc.warnings = std::mem::take(&mut self.errs.warnings);
        }
        self.prelude.clear();
    }

    /// `next(token)`. Returns true when a document was yielded.
    pub fn next(&mut self, token: &Tok) -> bool {
        match token {
            Tok::Directive { offset, src } => {
                let source = self.text(*src);
                let pos = (*offset, offset + src.len());
                let mut pending: Vec<(usize, String, bool)> = Vec::new();
                self.directives.add(&source, |rel, message, warning| {
                    pending.push((rel, message, warning))
                });
                for (rel, message, warning) in pending {
                    self.errs
                        .push((pos.0 + rel, pos.1), "BAD_DIRECTIVE", message, warning);
                }
                self.prelude.push(source);
                self.at_directives = true;
                false
            }
            Tok::Document(doc_tok) => {
                let mut doc = compose_doc(self.buf, &mut self.directives, doc_tok, &mut self.errs);
                if self.at_directives && !doc.directives.doc_start {
                    self.errs.push(
                        (doc_tok.offset, doc_tok.offset + 1),
                        "MISSING_CHAR",
                        "Missing directives-end/doc-start indicator line",
                        false,
                    );
                }
                self.decorate(&mut doc, false);
                let yielded = if let Some(previous) = self.doc.take() {
                    self.yielded.push(previous);
                    true
                } else {
                    false
                };
                self.doc = Some(doc);
                self.at_directives = false;
                yielded
            }
            Tok::Source(st) if matches!(st.ty, TT::ByteOrderMark | TT::Space) => false,
            Tok::Source(st) if matches!(st.ty, TT::Comment | TT::Newline) => {
                let source = self.text(st.src);
                self.prelude.push(source);
                false
            }
            Tok::Error {
                offset,
                message,
                src,
            } => {
                let msg = if src.len() > 0 {
                    format!(
                        "{message}: {}",
                        erden_package_format::js::json_string(&self.text(*src))
                    )
                } else {
                    message.clone()
                };
                let error = YamlError {
                    code: "UNEXPECTED_TOKEN".to_owned(),
                    message: msg,
                    pos: (*offset, offset + src.len()),
                };
                match &mut self.doc {
                    Some(doc) if !self.at_directives => doc.errors.push(error),
                    _ => self.errs.errors.push(error),
                }
                false
            }
            Tok::DocEnd(doc_end) => {
                let Some(mut doc) = self.doc.take() else {
                    self.errs.push(
                        (doc_end.offset, doc_end.offset + doc_end.src.len()),
                        "UNEXPECTED_TOKEN",
                        "Unexpected doc-end without preceding document",
                        false,
                    );
                    return false;
                };
                let ctx = Ctx {
                    buf: self.buf,
                    at_key: false,
                    at_root: false,
                    depth: 0,
                    directives: Directives::new(),
                };
                let (comment, end) = resolve_end(
                    &ctx,
                    doc_end.end.as_deref(),
                    doc_end.offset + doc_end.src.len(),
                    true,
                    &mut self.errs,
                );
                self.decorate(&mut doc, true);
                if !comment.is_empty() {
                    doc.comment = Some(match &doc.comment {
                        Some(dc) if !dc.is_empty() => format!("{dc}\n{comment}"),
                        _ => comment,
                    });
                }
                doc.range.2 = end;
                self.doc = Some(doc);
                false
            }
            other => {
                self.errs.push(
                    tok_pos(other),
                    "UNEXPECTED_TOKEN",
                    format!("Unsupported token {}", other.type_name()),
                    false,
                );
                false
            }
        }
    }

    /// `end(true, endOffset)`.
    pub fn end(&mut self, end_offset: usize) {
        if let Some(mut doc) = self.doc.take() {
            self.decorate(&mut doc, true);
            self.yielded.push(doc);
        } else {
            let mut directives = self.directives.at_document();
            directives.doc_start = false;
            let mut doc = ComposedDoc {
                contents: None,
                errors: Vec::new(),
                warnings: Vec::new(),
                comment: None,
                comment_before: None,
                range: (0, end_offset, end_offset),
                directives,
            };
            if self.at_directives {
                self.errs.push(
                    at(end_offset),
                    "MISSING_CHAR",
                    "Missing directives-end indicator line",
                    false,
                );
            }
            self.decorate(&mut doc, false);
            self.yielded.push(doc);
        }
    }
}
