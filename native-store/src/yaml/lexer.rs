// Ported code: part of the port of yaml 2.9.1 (the `yaml` package, https://github.com/eemeli/yaml),
// Copyright Eemeli Aro, under the ISC License. The license text is in
// native-cli/qualification/ported/yaml@2.9.1/LICENSE (PORTED.json).
//! `Lexer` (parse/lexer.js) for complete input (`atEnd` always true). The source is a UTF-16 buffer, as in
//! JavaScript; three code units past the text stand for the lexer's control tokens.

pub(super) const BOM: u16 = 0xfeff;

/// A lexeme: a slice `[start, end)` of the buffer. The control tokens (document start, flow error end, scalar marker)
/// are one-unit slices of the three units appended after the text.
#[derive(Debug, Clone, Copy)]
pub(super) struct Lexeme {
    pub start: usize,
    pub end: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    Stream,
    BlockStart,
    Doc,
    Flow,
}

fn is_empty(ch: Option<u16>) -> bool {
    matches!(ch, None | Some(0x20 | 0x0a | 0x0d | 0x09))
}

fn is_hex(ch: Option<u16>) -> bool {
    matches!(ch, Some(c) if (c as u8 as u16 == c) && (c as u8).is_ascii_hexdigit())
}

fn is_tag_char(ch: u16) -> bool {
    if ch > 0x7f {
        return false;
    }
    let c = ch as u8;
    c.is_ascii_alphanumeric() || b"-#;/?:@&=+$_.!~*'()".contains(&c)
}

fn is_flow_indicator(ch: Option<u16>) -> bool {
    matches!(ch, Some(0x2c | 0x5b | 0x5d | 0x7b | 0x7d))
}

fn is_not_anchor_char(ch: Option<u16>) -> bool {
    matches!(
        ch,
        None | Some(0x20 | 0x2c | 0x5b | 0x5d | 0x7b | 0x7d | 0x0a | 0x0d | 0x09)
    )
}

const C: fn(char) -> Option<u16> = |c| Some(c as u16);

pub(super) struct Lexer<'a> {
    /// The text only (without the control units).
    buf: &'a [u16],
    /// Index of the control units: document, flow end, scalar.
    control: usize,
    pos: usize,
    block_scalar_indent: i64,
    block_scalar_keep: bool,
    flow_key: bool,
    flow_level: i64,
    indent_next: i64,
    indent_value: i64,
    line_end_pos: Option<isize>,
    pub out: Vec<Lexeme>,
}

impl<'a> Lexer<'a> {
    pub fn new(buf: &'a [u16], control: usize) -> Self {
        Lexer {
            buf,
            control,
            pos: 0,
            block_scalar_indent: -1,
            block_scalar_keep: false,
            flow_key: false,
            flow_level: 0,
            indent_next: 0,
            indent_value: 0,
            line_end_pos: None,
            out: Vec::new(),
        }
    }

    pub fn lex(mut self) -> Vec<Lexeme> {
        let mut next = State::Stream;
        while self.pos < self.buf.len() {
            next = self.parse_next(next);
        }
        self.out
    }

    fn b(&self, i: isize) -> Option<u16> {
        if i < 0 {
            None
        } else {
            self.buf.get(i as usize).copied()
        }
    }

    fn char_at(&self, n: isize) -> Option<u16> {
        self.b(self.pos as isize + n)
    }

    fn index_of(&self, ch: u16, from: usize, limit: usize) -> isize {
        let limit = limit.min(self.buf.len());
        if from >= limit {
            return -1;
        }
        match self.buf[from..limit].iter().position(|&c| c == ch) {
            Some(i) => (from + i) as isize,
            None => -1,
        }
    }

    fn emit_control(&mut self, which: usize) {
        self.out.push(Lexeme {
            start: self.control + which,
            end: self.control + which + 1,
        });
    }

    fn at_line_end(&self) -> bool {
        let mut i = self.pos as isize;
        let mut ch = self.b(i);
        while ch == C(' ') || ch == C('\t') {
            i += 1;
            ch = self.b(i);
        }
        if ch.is_none() || ch == C('#') || ch == C('\n') {
            return true;
        }
        if ch == C('\r') {
            return self.b(i + 1) == C('\n');
        }
        false
    }

    fn continue_scalar(&self, offset: isize) -> isize {
        let mut ch = self.b(offset);
        if self.indent_next > 0 {
            let mut indent: isize = 0;
            while ch == C(' ') {
                indent += 1;
                ch = self.b(indent + offset);
            }
            if ch == C('\r') {
                let next = self.b(indent + offset + 1);
                if next == C('\n') {
                    return offset + indent + 1;
                }
            }
            return if ch == C('\n') || indent as i64 >= self.indent_next {
                offset + indent
            } else {
                -1
            };
        }
        if ch == C('-') || ch == C('.') {
            let dt = self.substr(offset, 3);
            if (dt == [0x2d, 0x2d, 0x2d] || dt == [0x2e, 0x2e, 0x2e])
                && is_empty(self.b(offset + 3))
            {
                return -1;
            }
        }
        offset
    }

    fn substr(&self, start: isize, n: usize) -> &[u16] {
        let start = start.max(0) as usize;
        let start = start.min(self.buf.len());
        let end = (start + n).min(self.buf.len());
        &self.buf[start..end]
    }

    /// `getLine`: the current line as `[pos, end)`.
    fn get_line(&mut self) -> (usize, usize) {
        let mut end = match self.line_end_pos {
            Some(end) if !(end != -1 && end < self.pos as isize) => end,
            _ => {
                let end = self.index_of(0x0a, self.pos, self.buf.len());
                self.line_end_pos = Some(end);
                end
            }
        };
        if end == -1 {
            return (self.pos, self.buf.len());
        }
        if self.b(end - 1) == C('\r') {
            end -= 1;
        }
        let end = (end.max(0) as usize).max(self.pos);
        (self.pos, end)
    }

    fn parse_next(&mut self, next: State) -> State {
        match next {
            State::Stream => self.parse_stream(),
            State::BlockStart => self.parse_block_start(),
            State::Doc => self.parse_document(),
            State::Flow => self.parse_flow_collection(),
        }
    }

    fn parse_stream(&mut self) -> State {
        let (mut ls, le) = self.get_line();
        if ls < le && self.buf[ls] == BOM {
            self.push_count(1);
            ls += 1;
        }
        let len = le - ls;
        let line = |i: isize| -> Option<u16> {
            if i < 0 || i as usize >= len {
                None
            } else {
                Some(self.buf[ls + i as usize])
            }
        };
        if line(0) == C('%') {
            let mut dir_end = len as isize;
            let find = |from: isize| -> isize {
                let from = from.max(0) as usize;
                (from..len)
                    .find(|&i| self.buf[ls + i] == 0x23)
                    .map_or(-1, |i| i as isize)
            };
            let mut cs = find(0);
            while cs != -1 {
                let ch = line(cs - 1);
                if ch == C(' ') || ch == C('\t') {
                    dir_end = cs - 1;
                    break;
                } else {
                    cs = find(cs + 1);
                }
            }
            loop {
                let ch = line(dir_end - 1);
                if ch == C(' ') || ch == C('\t') {
                    dir_end -= 1;
                } else {
                    break;
                }
            }
            let n = self.push_count(dir_end as usize) + self.push_spaces(true);
            self.push_count(len - n);
            // The package calls pushNewline() here without iterating it: the newline is left for the next state.
            return State::Stream;
        }
        if self.at_line_end() {
            let sp = self.push_spaces(true);
            self.push_count(len - sp);
            self.push_newline();
            return State::Stream;
        }
        self.emit_control(0);
        self.parse_line_start()
    }

    fn parse_line_start(&mut self) -> State {
        let ch = self.char_at(0);
        if ch == C('-') || ch == C('.') {
            let s = self.substr(self.pos as isize, 3).to_vec();
            if (s == [0x2d, 0x2d, 0x2d] || s == [0x2e, 0x2e, 0x2e]) && is_empty(self.char_at(3)) {
                self.push_count(3);
                self.indent_value = 0;
                self.indent_next = 0;
                return if s[0] == 0x2d {
                    State::Doc
                } else {
                    State::Stream
                };
            }
        }
        self.indent_value = self.push_spaces(false) as i64;
        if self.indent_next > self.indent_value && !is_empty(self.char_at(1)) {
            self.indent_next = self.indent_value;
        }
        self.parse_block_start()
    }

    fn parse_block_start(&mut self) -> State {
        let ch0 = self.char_at(0);
        let mut ch1 = self.char_at(1);
        // `const [ch0, ch1] = this.peek(2)` destructures by code point: a surrogate pair is one character.
        if let Some(c0) = ch0
            && (0xd800..0xdc00).contains(&c0)
            && matches!(ch1, Some(c1) if (0xdc00..0xe000).contains(&c1))
        {
            ch1 = None;
        }
        if (ch0 == C('-') || ch0 == C('?') || ch0 == C(':')) && is_empty(ch1) {
            let n = self.push_count(1) + self.push_spaces(true);
            self.indent_next = self.indent_value + 1;
            self.indent_value += n as i64;
            return State::BlockStart;
        }
        State::Doc
    }

    fn parse_document(&mut self) -> State {
        self.push_spaces(true);
        let (ls, le) = self.get_line();
        let len = le - ls;
        let mut n = self.push_indicators();
        let at = |i: usize| -> Option<u16> {
            if i < len {
                Some(self.buf[ls + i])
            } else {
                None
            }
        };
        match at(n) {
            Some(0x23) => {
                self.push_count(len - n);
                self.push_newline();
                self.parse_line_start()
            }
            None => {
                self.push_newline();
                self.parse_line_start()
            }
            Some(0x7b | 0x5b) => {
                self.push_count(1);
                self.flow_key = false;
                self.flow_level = 1;
                State::Flow
            }
            Some(0x7d | 0x5d) => {
                self.push_count(1);
                State::Doc
            }
            Some(0x2a) => {
                self.push_until(is_not_anchor_char);
                State::Doc
            }
            Some(0x22 | 0x27) => self.parse_quoted_scalar(),
            Some(0x7c | 0x3e) => {
                n += self.parse_block_scalar_header();
                n += self.push_spaces(true);
                self.push_count(len.saturating_sub(n));
                self.push_newline();
                self.parse_block_scalar()
            }
            _ => self.parse_plain_scalar(),
        }
    }

    fn parse_flow_collection(&mut self) -> State {
        let mut indent: i64 = -1;
        loop {
            let nl = self.push_newline();
            let mut sp;
            if nl > 0 {
                sp = self.push_spaces(false);
                indent = sp as i64;
                self.indent_value = indent;
            } else {
                sp = 0;
            }
            sp += self.push_spaces(true);
            if nl + sp == 0 {
                break;
            }
        }
        let (ls, le) = self.get_line();
        let len = le - ls;
        let line = |i: usize| -> Option<u16> {
            if i < len {
                Some(self.buf[ls + i])
            } else {
                None
            }
        };
        let starts = |m: u16| line(0) == Some(m) && line(1) == Some(m) && line(2) == Some(m);
        if (indent != -1 && indent < self.indent_next && line(0) != C('#'))
            || (indent == 0 && (starts(0x2d) || starts(0x2e)) && is_empty(line(3)))
        {
            let at_flow_end_marker = indent == self.indent_next - 1
                && self.flow_level == 1
                && (line(0) == C(']') || line(0) == C('}'));
            if !at_flow_end_marker {
                self.flow_level = 0;
                self.emit_control(1);
                return self.parse_line_start();
            }
        }
        let mut n = 0;
        while line(n) == C(',') {
            n += self.push_count(1);
            n += self.push_spaces(true);
            self.flow_key = false;
        }
        n += self.push_indicators();
        match line(n) {
            None => State::Flow,
            Some(0x23) => {
                self.push_count(len - n);
                State::Flow
            }
            Some(0x7b | 0x5b) => {
                self.push_count(1);
                self.flow_key = false;
                self.flow_level += 1;
                State::Flow
            }
            Some(0x7d | 0x5d) => {
                self.push_count(1);
                self.flow_key = true;
                self.flow_level -= 1;
                if self.flow_level != 0 {
                    State::Flow
                } else {
                    State::Doc
                }
            }
            Some(0x2a) => {
                self.push_until(is_not_anchor_char);
                State::Flow
            }
            Some(0x22 | 0x27) => {
                self.flow_key = true;
                self.parse_quoted_scalar()
            }
            Some(0x3a) => {
                let next = self.char_at(1);
                if self.flow_key || is_empty(next) || next == C(',') {
                    self.flow_key = false;
                    self.push_count(1);
                    self.push_spaces(true);
                    return State::Flow;
                }
                self.flow_key = false;
                self.parse_plain_scalar()
            }
            _ => {
                self.flow_key = false;
                self.parse_plain_scalar()
            }
        }
    }

    fn parse_quoted_scalar(&mut self) -> State {
        let quote = self.char_at(0).unwrap_or(0x22);
        let total = self.buf.len();
        let mut end = self.index_of(quote, self.pos + 1, total);
        if quote == 0x27 {
            while end != -1 && self.b(end + 1) == Some(0x27) {
                end = self.index_of(0x27, (end + 2) as usize, total);
            }
        } else {
            while end != -1 {
                let mut n: isize = 0;
                while self.b(end - 1 - n) == C('\\') {
                    n += 1;
                }
                if n % 2 == 0 {
                    break;
                }
                end = self.index_of(0x22, (end + 1) as usize, total);
            }
        }
        // `this.buffer.substring(0, end)`: a negative end is 0.
        let qb_len = end.max(0) as usize;
        let mut nl = self.index_of(0x0a, self.pos, qb_len);
        if nl != -1 {
            while nl != -1 {
                let cs = self.continue_scalar(nl + 1);
                if cs == -1 {
                    break;
                }
                nl = self.index_of(0x0a, cs as usize, qb_len);
            }
            if nl != -1 {
                let cr = nl >= 1 && (nl as usize - 1) < qb_len && self.buf[nl as usize - 1] == 0x0d;
                end = nl - if cr { 2 } else { 1 };
            }
        }
        if end == -1 {
            end = total as isize;
        }
        self.push_to_index((end + 1).max(0) as usize, false);
        if self.flow_level > 0 {
            State::Flow
        } else {
            State::Doc
        }
    }

    fn parse_block_scalar_header(&mut self) -> usize {
        self.block_scalar_indent = -1;
        self.block_scalar_keep = false;
        let mut i = self.pos as isize;
        loop {
            i += 1;
            let ch = self.b(i);
            if ch == C('+') {
                self.block_scalar_keep = true;
            } else if let Some(c) = ch
                && c > 0x30
                && c <= 0x39
            {
                self.block_scalar_indent = (c - 0x30) as i64 - 1;
            } else if ch != C('-') {
                break;
            }
        }
        self.push_until(|ch| is_empty(ch) || ch == C('#'))
    }

    fn parse_block_scalar(&mut self) -> State {
        let mut nl: isize = self.pos as isize - 1;
        let mut indent: isize = 0;
        let mut ch;
        let mut i = self.pos as isize;
        loop {
            ch = self.b(i);
            match ch {
                None => break,
                Some(0x20) => indent += 1,
                Some(0x0a) => {
                    nl = i;
                    indent = 0;
                }
                Some(0x0d) => {
                    if self.b(i + 1) != C('\n') {
                        break;
                    }
                }
                _ => break,
            }
            i += 1;
        }
        if indent as i64 >= self.indent_next {
            if self.block_scalar_indent == -1 {
                self.indent_next = indent as i64;
            } else {
                self.indent_next = self.block_scalar_indent
                    + if self.indent_next == 0 {
                        1
                    } else {
                        self.indent_next
                    };
            }
            loop {
                let cs = self.continue_scalar(nl + 1);
                if cs == -1 {
                    break;
                }
                nl = self.index_of(0x0a, cs as usize, self.buf.len());
                if nl == -1 {
                    break;
                }
            }
            if nl == -1 {
                nl = self.buf.len() as isize;
            }
        }
        let mut i = nl + 1;
        let mut ch = self.b(i);
        while ch == C(' ') {
            i += 1;
            ch = self.b(i);
        }
        if ch == C('\t') {
            while ch == C('\t') || ch == C(' ') || ch == C('\r') || ch == C('\n') {
                i += 1;
                ch = self.b(i);
            }
            nl = i - 1;
        } else if !self.block_scalar_keep {
            loop {
                let mut i = nl - 1;
                let mut ch = self.b(i);
                if ch == C('\r') {
                    i -= 1;
                    ch = self.b(i);
                }
                let last_char = i;
                while ch == C(' ') {
                    i -= 1;
                    ch = self.b(i);
                }
                if ch == C('\n') && i >= self.pos as isize && i + 1 + indent > last_char {
                    nl = i;
                } else {
                    break;
                }
            }
        }
        self.emit_control(2);
        self.push_to_index((nl + 1).max(0) as usize, true);
        self.parse_line_start()
    }

    fn parse_plain_scalar(&mut self) -> State {
        let in_flow = self.flow_level > 0;
        let mut end: isize = self.pos as isize - 1;
        let mut i: isize = self.pos as isize - 1;
        loop {
            i += 1;
            let Some(mut ch) = self.b(i) else { break };
            if ch == 0x3a {
                let next = self.b(i + 1);
                if is_empty(next) || (in_flow && is_flow_indicator(next)) {
                    break;
                }
                end = i;
            } else if is_empty(Some(ch)) {
                let mut next = self.b(i + 1);
                if ch == 0x0d {
                    if next == C('\n') {
                        i += 1;
                        ch = 0x0a;
                        next = self.b(i + 1);
                    } else {
                        end = i;
                    }
                }
                if next == C('#') || (in_flow && is_flow_indicator(next)) {
                    break;
                }
                if ch == 0x0a {
                    let cs = self.continue_scalar(i + 1);
                    if cs == -1 {
                        break;
                    }
                    i = i.max(cs - 2);
                }
            } else {
                if in_flow && is_flow_indicator(Some(ch)) {
                    break;
                }
                end = i;
            }
        }
        self.emit_control(2);
        self.push_to_index((end + 1).max(0) as usize, true);
        if in_flow { State::Flow } else { State::Doc }
    }

    fn push_count(&mut self, n: usize) -> usize {
        if n > 0 {
            let start = self.pos.min(self.buf.len());
            let end = (self.pos + n).min(self.buf.len());
            self.out.push(Lexeme { start, end });
            self.pos += n;
            return n;
        }
        0
    }

    fn push_to_index(&mut self, i: usize, allow_empty: bool) -> usize {
        let end = i.min(self.buf.len());
        if end > self.pos {
            self.out.push(Lexeme {
                start: self.pos,
                end,
            });
            let n = end - self.pos;
            self.pos = end;
            n
        } else {
            if allow_empty {
                let at = self.pos.min(self.buf.len());
                self.out.push(Lexeme { start: at, end: at });
            }
            0
        }
    }

    fn push_indicators(&mut self) -> usize {
        let mut n = 0;
        loop {
            match self.char_at(0) {
                Some(0x21) => {
                    n += self.push_tag();
                    n += self.push_spaces(true);
                    continue;
                }
                Some(0x26) => {
                    n += self.push_until(is_not_anchor_char);
                    n += self.push_spaces(true);
                    continue;
                }
                Some(0x2d | 0x3f | 0x3a) => {
                    let in_flow = self.flow_level > 0;
                    let ch1 = self.char_at(1);
                    if is_empty(ch1) || (in_flow && is_flow_indicator(ch1)) {
                        if !in_flow {
                            self.indent_next = self.indent_value + 1;
                        } else if self.flow_key {
                            self.flow_key = false;
                        }
                        n += self.push_count(1);
                        n += self.push_spaces(true);
                        continue;
                    }
                }
                _ => {}
            }
            break;
        }
        n
    }

    fn push_tag(&mut self) -> usize {
        if self.char_at(1) == C('<') {
            let mut i = self.pos as isize + 2;
            let mut ch = self.b(i);
            while !is_empty(ch) && ch != C('>') {
                i += 1;
                ch = self.b(i);
            }
            let to = if ch == C('>') { i + 1 } else { i };
            self.push_to_index(to as usize, false)
        } else {
            let mut i = self.pos as isize + 1;
            let mut ch = self.b(i);
            while let Some(c) = ch {
                if is_tag_char(c) {
                    i += 1;
                    ch = self.b(i);
                } else if c == 0x25 && is_hex(self.b(i + 1)) && is_hex(self.b(i + 2)) {
                    i += 3;
                    ch = self.b(i);
                } else {
                    break;
                }
            }
            self.push_to_index(i as usize, false)
        }
    }

    fn push_newline(&mut self) -> usize {
        let ch = self.b(self.pos as isize);
        if ch == C('\n') {
            self.push_count(1)
        } else if ch == C('\r') && self.char_at(1) == C('\n') {
            self.push_count(2)
        } else {
            0
        }
    }

    fn push_spaces(&mut self, allow_tabs: bool) -> usize {
        let mut i = self.pos;
        while let Some(&ch) = self.buf.get(i) {
            if ch == 0x20 || (allow_tabs && ch == 0x09) {
                i += 1;
            } else {
                break;
            }
        }
        let n = i - self.pos;
        if n > 0 {
            self.out.push(Lexeme {
                start: self.pos,
                end: i,
            });
            self.pos = i;
        }
        n
    }

    fn push_until(&mut self, test: impl Fn(Option<u16>) -> bool) -> usize {
        let mut i = self.pos as isize;
        let mut ch = self.b(i);
        while !test(ch) {
            i += 1;
            ch = self.b(i);
        }
        self.push_to_index(i as usize, false)
    }
}
