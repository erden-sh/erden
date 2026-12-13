// Ported code. The TOML parser below is a port of @iarna/toml 2.2.5 (https://github.com/iarna/iarna-toml,
// lib/parser.js and lib/toml-parser.js), Copyright (c) 2016 Rebecca Turner, under the ISC License. The
// license text is in native-cli/qualification/ported/@iarna/toml@2.2.5/LICENSE (PORTED.json).
//! The TOML manifest syntax: parsers.ts `tomlSyntax`, `tomlLocations`, `tomlDuplicateKeyLocation` and
//! `removeTomlMetadata`, over a port of @iarna/toml 2.2.5 (ISC): `lib/parser.js`, `lib/toml-parser.js`,
//! `parse-string.js` and `parse-pretty-error.js`.
//!
//! The parser is ported as the state machine it is, one state function per variant of [`F`], because its error
//! positions come from exactly when each state reads, consumes or hands back a character. Its quirks are kept: it
//! reads code points but steps one UTF-16 unit at a time (so an astral character is seen twice, the second time as
//! its low surrogate), `pos` is one past the offset, `col` is 1-based on the first line and 0-based after it, and a
//! state that loops over characters advances one extra position when the text ends inside its loop.
//!
//! The JavaScript keeps tables in plain objects, so a key named after an `Object.prototype` member reads the
//! inherited function when the parser does `target[key] || Table()`. That function becomes the "table", and later
//! keys are set on it as own properties. [`Builtin`] models these functions (their own keys, and the
//! `arguments`/`caller` accessors that throw), and `hasOwnProperty.call` breaking once a document assigns over it.

use std::collections::HashMap;

use super::diagnostics::{
    DiagnosticCode, ManifestDiagnostic, ManifestParseError, ManifestPath, PathSegment,
    SourceLocation, location_at_offset,
};
use super::parsers::{Locations, ManifestTextError, ParsedSyntax};
use super::value::{JsObject, JsStr, JsValue, js, lossy};

/// `Parser.END`.
const END: u32 = 0x11_0000;
/// `this.char` before the first character and past the last one (`-1`, `undefined`).
const NONE: u32 = u32::MAX;

const TAB: u32 = 0x09;
const LF: u32 = 0x0A;
const CR: u32 = 0x0D;
const SP: u32 = 0x20;
const DEL: u32 = 0x7F;

/// The message of the TypeError that V8 throws for `fn.caller` and `fn.arguments` on a strict function.
const STRICT_ACCESSOR: &str = "'caller', 'callee', and 'arguments' properties may not be accessed on strict mode functions or the arguments objects for calls to them";

const fn ch(byte: u8) -> u32 {
    byte as u32
}

fn is_digit(cp: u32) -> bool {
    (ch(b'0')..=ch(b'9')).contains(&cp)
}

fn is_hexit(cp: u32) -> bool {
    (ch(b'A')..=ch(b'F')).contains(&cp) || (ch(b'a')..=ch(b'f')).contains(&cp) || is_digit(cp)
}

fn is_bit(cp: u32) -> bool {
    cp == ch(b'0') || cp == ch(b'1')
}

fn is_octit(cp: u32) -> bool {
    (ch(b'0')..=ch(b'7')).contains(&cp)
}

fn is_alpha_num_hyphen(cp: u32) -> bool {
    (ch(b'A')..=ch(b'Z')).contains(&cp)
        || (ch(b'a')..=ch(b'z')).contains(&cp)
        || is_digit(cp)
        || cp == ch(b'_')
        || cp == ch(b'-')
}

fn is_alpha_num_quote_hyphen(cp: u32) -> bool {
    is_alpha_num_hyphen(cp) || cp == ch(b'\'') || cp == ch(b'"')
}

/// `escapes[this.char]`.
fn escape(cp: u32) -> Option<u16> {
    Some(match u8::try_from(cp).ok()? {
        b'b' => 0x08,
        b't' => 0x09,
        b'n' => 0x0A,
        b'f' => 0x0C,
        b'r' => 0x0D,
        b'"' => 0x22,
        b'\\' => 0x5C,
        _ => return None,
    })
}

/// Every state function of `TOMLParser`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum F {
    Start,
    WhitespaceToEol,
    AssignStatement,
    RecordAssignStatement,
    Assign,
    RecordAssignKeyword,
    AssignKeywordPreDot,
    AssignKeywordPostDot,
    AssignEqual,
    AssignPreValue,
    RecordAssignValue,
    Comment,
    TableOrList,
    Table,
    TableNext,
    TableMore,
    List,
    ListNext,
    ListMore,
    ListEnd,
    Value,
    RecordValue,
    Inf,
    Inf2,
    Nan,
    Nan2,
    Keyword,
    BareKey,
    SingleString,
    LiteralString,
    LiteralMultiStringMaybe,
    LiteralMultiString,
    LiteralMultiStringContent,
    LiteralMultiEnd,
    LiteralMultiEnd2,
    DoubleString,
    BasicString,
    RecordEscapeReplacement,
    MultiStringMaybe,
    MultiString,
    MultiStringContent,
    RecordMultiEscapeReplacement,
    MultiEnd,
    MultiEnd2,
    MultiEscape,
    PreMultiTrim,
    MultiTrim,
    Escape,
    UnicodeReturn,
    SmallUnicode,
    LargeUnicode,
    NumberSign,
    MaybeSignedInfOrNan,
    NumberIntegerStart,
    NumberIntegerExponentOrDecimal,
    NumberInteger,
    NoUnder,
    NoUnderHexOctBinLiteral,
    NumberFloat,
    NumberExponentSign,
    NumberExponent,
    NumberOrDateTime,
    NumberOrDateTimeOnly,
    DateTimeOnly,
    NumberBaseOrDateTime,
    IntegerHex,
    IntegerOct,
    IntegerBin,
    DateTime,
    DateMonth,
    DateDay,
    StartTimeHour,
    TimeHour,
    TimeMin,
    TimeSec,
    OnlyTimeHour,
    OnlyTimeMin,
    OnlyTimeSec,
    OnlyTimeFractionMaybe,
    OnlyTimeFraction,
    TimeZoneOrFraction,
    DateTimeFraction,
    TimeZoneHour,
    TimeZoneSep,
    TimeZoneMin,
    Boolean,
    TrueR,
    TrueU,
    TrueE,
    FalseA,
    FalseL,
    FalseS,
    FalseE,
    InlineList,
    RecordInlineListValue,
    InlineListNext,
    InlineTable,
    RecordInlineTableValue,
    InlineTableNext,
}

/// The kinds of `Date` the parser builds; `removeTomlMetadata` keeps their own enumerable properties.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DateKind {
    /// `create-date.js`: `isDate = true`.
    Date,
    /// `create-datetime.js`: a plain `Date`.
    DateTime,
    /// `create-datetime-float.js`: `isFloating = true`.
    Floating,
    /// `create-time.js`: `isTime = true`.
    Time,
}

/// `Integer(value)`.
#[derive(Debug, Clone, Copy, PartialEq)]
enum IntVal {
    /// A safe integer, boxed in a `Number`.
    Number(f64),
    /// A `BoxedBigInt` of `BigInt.asIntN(64, value)`.
    Big(i64),
    /// A `BoxedBigInt` whose conversion failed (`isNaN()`).
    Nan,
}

/// What a state hands back to its caller (`state.returned`).
#[derive(Debug, Clone, PartialEq)]
enum Ret {
    Undefined,
    Str(JsStr),
    Integer(IntVal),
    Float(f64),
    /// A raw number: `inf` and `nan`.
    Number(f64),
    Bool(bool),
    Date(DateKind),
    /// An inline list or inline table.
    Node(usize),
    /// `{ key, value }` from `parseAssign`.
    Kv(Vec<JsStr>, Box<Ret>),
}

/// A stored value, numbers unboxed.
#[derive(Debug, Clone, PartialEq)]
enum Val {
    Null,
    Str(JsStr),
    Number(f64),
    Big(i64),
    Bool(bool),
    Date(DateKind),
    Node(usize),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ObjectKind {
    Table { declared: bool },
    InlineTable,
}

/// A built-in function reached through an inherited property.
#[derive(Debug)]
struct Builtin {
    /// Own string keys: the function's own (value `None`), then those a document assigned.
    own: Vec<(JsStr, Option<Val>)>,
}

#[derive(Debug)]
enum Node {
    Object {
        kind: ObjectKind,
        entries: Vec<(JsStr, Val)>,
        index: HashMap<JsStr, usize>,
    },
    /// `List()`: an array of tables.
    List(Vec<usize>),
    /// `InlineList(type)`.
    InlineList {
        content_type: &'static str,
        items: Vec<Val>,
    },
    Builtin(Builtin),
}

/// The own property names of the built-in functions a document can reach (Node.js 26).
const OBJECT_OWN: &[&str] = &[
    "length",
    "name",
    "prototype",
    "assign",
    "getOwnPropertyDescriptor",
    "getOwnPropertyDescriptors",
    "getOwnPropertyNames",
    "getOwnPropertySymbols",
    "hasOwn",
    "is",
    "preventExtensions",
    "seal",
    "create",
    "defineProperties",
    "defineProperty",
    "freeze",
    "getPrototypeOf",
    "setPrototypeOf",
    "isExtensible",
    "isFrozen",
    "isSealed",
    "keys",
    "entries",
    "fromEntries",
    "values",
    "groupBy",
];
const FUNCTION_OWN: &[&str] = &["length", "name", "prototype"];
const METHOD_OWN: &[&str] = &["length", "name"];
const OBJECT_PROTOTYPE_METHODS: &[&str] = &[
    "__defineGetter__",
    "__defineSetter__",
    "hasOwnProperty",
    "__lookupGetter__",
    "__lookupSetter__",
    "isPrototypeOf",
    "propertyIsEnumerable",
    "toString",
    "valueOf",
    "toLocaleString",
];
const FUNCTION_PROTOTYPE_METHODS: &[&str] = &["apply", "bind", "call", "toString"];

/// The identity of the built-in a key inherits on a plain object.
fn object_prototype_member(key: &str) -> Option<String> {
    if key == "constructor" {
        Some("Object".to_owned())
    } else if OBJECT_PROTOTYPE_METHODS.contains(&key) {
        Some(format!("Object.prototype.{key}"))
    } else {
        None
    }
}

/// A thrown error: a `TomlError` or `ParserError` with a position, or another error without one.
#[derive(Debug)]
enum Fail {
    Positioned {
        message: JsStr,
        line: i64,
        col: i64,
        pos: i64,
    },
    Bare(String),
}

struct State {
    parser: F,
    buf: JsStr,
    returned: Ret,
    result: JsStr,
    /// `resultTable` in `parseAssign`: the dotted key's parts.
    keys: Option<Vec<JsStr>>,
    /// `resultTable` in `parseInlineTable`.
    table: Option<usize>,
    /// `resultArr`.
    arr: Option<usize>,
}

impl State {
    fn new(parser: F) -> Self {
        Self {
            parser,
            buf: Vec::new(),
            returned: Ret::Undefined,
            result: Vec::new(),
            keys: None,
            table: None,
            arr: None,
        }
    }
}

/// A state function's outcome: whether it ended inside its own `do { … } while (this.nextChar())` loop.
type Step = Result<bool, Fail>;

struct Parser<'a> {
    text: &'a [u16],
    pos: i64,
    col: i64,
    line: i64,
    ii: i64,
    ch: u32,
    nodes: Vec<Node>,
    obj: usize,
    ctx: usize,
    stack: Vec<State>,
    state: State,
    builtins: HashMap<String, usize>,
}

impl<'a> Parser<'a> {
    fn new(text: &'a [u16]) -> Self {
        let mut parser = Self {
            text,
            pos: 0,
            col: 0,
            line: 0,
            ii: 0,
            ch: NONE,
            nodes: Vec::new(),
            obj: 0,
            ctx: 0,
            stack: Vec::new(),
            state: State::new(F::Start),
            builtins: HashMap::new(),
        };
        let root = parser.new_table();
        parser.obj = root;
        parser.ctx = root;
        parser
    }

    // --- values -------------------------------------------------------------------------------------------------

    fn add(&mut self, node: Node) -> usize {
        self.nodes.push(node);
        self.nodes.len() - 1
    }

    fn new_object(&mut self, kind: ObjectKind) -> usize {
        self.add(Node::Object {
            kind,
            entries: Vec::new(),
            index: HashMap::new(),
        })
    }

    fn new_table(&mut self) -> usize {
        self.new_object(ObjectKind::Table { declared: false })
    }

    fn builtin(&mut self, name: String) -> usize {
        if let Some(id) = self.builtins.get(&name) {
            return *id;
        }
        let own_names = match name.as_str() {
            "Object" => OBJECT_OWN,
            "Function" => FUNCTION_OWN,
            _ => METHOD_OWN,
        };
        let id = self.add(Node::Builtin(Builtin {
            own: own_names.iter().map(|name| (js(name), None)).collect(),
        }));
        self.builtins.insert(name, id);
        id
    }

    fn kind_of(&self, value: &Val) -> Option<&Node> {
        match value {
            Val::Node(id) => Some(&self.nodes[*id]),
            _ => None,
        }
    }

    fn is_table(&self, value: &Val) -> bool {
        matches!(
            self.kind_of(value),
            Some(Node::Object {
                kind: ObjectKind::Table { .. },
                ..
            })
        )
    }

    fn is_declared_table(&self, value: &Val) -> bool {
        matches!(
            self.kind_of(value),
            Some(Node::Object {
                kind: ObjectKind::Table { declared: true },
                ..
            })
        )
    }

    fn is_list(&self, value: &Val) -> bool {
        matches!(self.kind_of(value), Some(Node::List(_)))
    }

    fn is_inline_list(&self, value: &Val) -> bool {
        matches!(self.kind_of(value), Some(Node::InlineList { .. }))
    }

    fn is_inline_table(&self, value: &Val) -> bool {
        matches!(
            self.kind_of(value),
            Some(Node::Object {
                kind: ObjectKind::InlineTable,
                ..
            })
        )
    }

    /// The own value of `target[key]`, if `key` is an own property.
    fn own(&self, target: usize, key: &[u16]) -> Option<Val> {
        match &self.nodes[target] {
            Node::Object { entries, index, .. } => index.get(key).map(|at| entries[*at].1.clone()),
            Node::Builtin(builtin) => builtin
                .own
                .iter()
                .find(|(name, _)| name == key)
                // An original own property is never a table.
                .map(|(_, value)| value.clone().unwrap_or(Val::Null)),
            Node::List(_) | Node::InlineList { .. } => None,
        }
    }

    /// `hasKey(obj, key)`: `hasOwnProperty.call(obj, key)`. A missing `__proto__` becomes an own property holding
    /// undefined there; every caller sets it right after, so it is left to them.
    fn has_key(&self, target: usize, key: &[u16]) -> Result<bool, Fail> {
        if let Some(id) = self.builtins.get("Object.prototype.hasOwnProperty")
            && let Node::Builtin(builtin) = &self.nodes[*id]
            && let Some((_, Some(call))) = builtin.own.iter().find(|(name, _)| *name == js("call"))
            && !matches!(self.kind_of(call), Some(Node::Builtin(_)))
        {
            return Err(Fail::Bare(
                "hasOwnProperty.call is not a function".to_owned(),
            ));
        }
        Ok(self.own(target, key).is_some())
    }

    /// `target[key]` for a key that is not own: the inherited value, `None` for undefined.
    fn inherited(&mut self, target: usize, key: &[u16]) -> Result<Option<Val>, Fail> {
        let key = lossy(key);
        if key == "__proto__" {
            return Ok(None);
        }
        let name = match &self.nodes[target] {
            Node::Builtin(_) => match key.as_str() {
                "constructor" => Some("Function".to_owned()),
                "arguments" | "caller" => return Err(Fail::Bare(STRICT_ACCESSOR.to_owned())),
                _ if FUNCTION_PROTOTYPE_METHODS.contains(&key.as_str()) => {
                    Some(format!("Function.prototype.{key}"))
                }
                _ => object_prototype_member(&key),
            },
            _ => object_prototype_member(&key),
        };
        Ok(name.map(|name| Val::Node(self.builtin(name))))
    }

    /// `target[key] = value`.
    fn set(&mut self, target: usize, key: JsStr, value: Val) -> Result<(), Fail> {
        match &mut self.nodes[target] {
            Node::Object { entries, index, .. } => {
                if let Some(at) = index.get(&key) {
                    entries[*at].1 = value;
                } else {
                    index.insert(key.clone(), entries.len());
                    entries.push((key, value));
                }
            }
            Node::Builtin(builtin) => {
                if let Some(entry) = builtin.own.iter_mut().find(|(name, _)| *name == key) {
                    entry.1 = Some(value);
                } else if key == js("arguments") || key == js("caller") {
                    return Err(Fail::Bare(STRICT_ACCESSOR.to_owned()));
                } else {
                    builtin.own.push((key, Some(value)));
                }
            }
            Node::List(_) | Node::InlineList { .. } => {}
        }
        Ok(())
    }

    /// `target[key] = target[key] || Table()`.
    fn get_or_create_table(&mut self, target: usize, key: &[u16]) -> Result<Val, Fail> {
        let value = match self.own(target, key) {
            Some(value) => value,
            None => match self.inherited(target, key)? {
                Some(value) => value,
                None => Val::Node(self.new_table()),
            },
        };
        self.set(target, key.to_vec(), value.clone())?;
        Ok(value)
    }

    /// `recordAssignStatement` / `recordInlineTableValue` once the target is known.
    fn assign(&mut self, mut target: usize, kv: Ret) -> Result<(), Fail> {
        let Ret::Kv(mut keys, value) = kv else {
            return Ok(());
        };
        let final_key = keys.pop().unwrap_or_default();
        for kw in keys {
            if self.has_key(target, &kw)? {
                let own = self.own(target, &kw).unwrap_or(Val::Null);
                if !self.is_table(&own) || self.is_declared_table(&own) {
                    return Err(self.error("Can't redefine existing key"));
                }
            }
            match self.get_or_create_table(target, &kw)? {
                Val::Node(id) => target = id,
                // Unreachable: a key whose value is not a table was refused above.
                _ => return Ok(()),
            }
        }
        if self.has_key(target, &final_key)? {
            return Err(self.error("Can't redefine existing key"));
        }
        let value = unbox(*value);
        self.set(target, final_key, value)
    }

    /// `tomlType(value)`.
    fn toml_type(&self, value: &Ret) -> &'static str {
        match value {
            Ret::Str(_) => "string",
            Ret::Bool(_) => "boolean",
            Ret::Number(_) => "number",
            Ret::Integer(_) => "integer",
            Ret::Float(_) => "float",
            Ret::Date(_) => "datetime",
            Ret::Node(id) => match self.nodes[*id] {
                Node::InlineList { .. } => "inline-list",
                Node::Object {
                    kind: ObjectKind::InlineTable,
                    ..
                } => "inline-table",
                Node::Object { .. } => "table",
                Node::List(_) => "list",
                Node::Builtin(_) => "function",
            },
            Ret::Undefined => "undefined",
            Ret::Kv(..) => "object",
        }
    }

    // --- the base parser ----------------------------------------------------------------------------------------

    /// `this._buf.codePointAt(index)`.
    fn code_point_at(&self, index: i64) -> u32 {
        let Ok(at) = usize::try_from(index) else {
            return NONE;
        };
        let Some(unit) = self.text.get(at) else {
            return NONE;
        };
        if (0xD800..0xDC00).contains(unit)
            && let Some(low) = self.text.get(at + 1)
            && (0xDC00..0xE000).contains(low)
        {
            return 0x10000 + ((u32::from(*unit) - 0xD800) << 10) + (u32::from(*low) - 0xDC00);
        }
        u32::from(*unit)
    }

    fn next_char(&mut self) -> bool {
        if self.ch == LF {
            self.line += 1;
            self.col = -1;
        }
        self.ii += 1;
        self.ch = self.code_point_at(self.ii);
        self.pos += 1;
        self.col += 1;
        self.ii < self.text.len() as i64
    }

    fn parse(&mut self) -> Result<(), Fail> {
        if self.text.is_empty() {
            return Ok(());
        }
        self.ii = -1;
        self.ch = NONE;
        let mut looped = false;
        loop {
            if !self.next_char() {
                if looped {
                    // The state's own `while (this.nextChar())` saw the end, then `parse` steps once more.
                    self.next_char();
                }
                return Ok(());
            }
            looped = self.run_one()?;
        }
    }

    fn finish(&mut self) -> Result<(), Fail> {
        self.ch = END;
        loop {
            let last = self.state.parser;
            self.run_one()?;
            if self.state.parser == last {
                return Ok(());
            }
        }
    }

    fn error(&self, message: &str) -> Fail {
        Fail::Positioned {
            message: js(message),
            line: self.line,
            col: self.col,
            pos: self.pos,
        }
    }

    fn next(&mut self, parser: F) {
        self.state.parser = parser;
    }

    fn goto(&mut self, parser: F) -> Step {
        self.next(parser);
        self.run_one()
    }

    fn call(&mut self, parser: F, return_with: Option<F>) {
        if let Some(return_with) = return_with {
            self.next(return_with);
        }
        let state = std::mem::replace(&mut self.state, State::new(parser));
        self.stack.push(state);
    }

    fn call_now(&mut self, parser: F, return_with: Option<F>) -> Step {
        self.call(parser, return_with);
        self.run_one()
    }

    fn ret(&mut self, value: Ret) -> Result<(), Fail> {
        let Some(previous) = self.stack.pop() else {
            return Err(self.error("[ParserError] Stack underflow"));
        };
        let value = match value {
            Ret::Undefined => Ret::Str(std::mem::take(&mut self.state.buf)),
            value => value,
        };
        self.state = previous;
        self.state.returned = value;
        Ok(())
    }

    fn return_now(&mut self, value: Ret) -> Step {
        self.ret(value)?;
        self.run_one()
    }

    fn consume(&mut self) -> Result<(), Fail> {
        if self.ch == END {
            return Err(self.error("[ParserError] Unexpected end-of-buffer"));
        }
        let unit = self.text[usize::try_from(self.ii).unwrap_or_default()];
        self.state.buf.push(unit);
        Ok(())
    }

    fn returned(&self) -> Ret {
        self.state.returned.clone()
    }

    fn is(&self, byte: u8) -> bool {
        self.ch == ch(byte)
    }

    fn at_end_of_line(&self) -> bool {
        self.ch == END || self.ch == LF || self.ch == CR
    }

    fn at_end_of_word(&self) -> bool {
        self.is(b'#') || self.ch == TAB || self.ch == SP || self.at_end_of_line()
    }

    fn is_space_or_tab(&self) -> bool {
        self.ch == SP || self.ch == TAB
    }

    fn buf_len(&self) -> usize {
        self.state.buf.len()
    }

    fn push_buf(&mut self, text: &str) {
        self.state.buf.extend(js(text));
    }

    fn control_char_error(&self) -> Fail {
        let mut display = String::from("\\u00");
        if self.ch < 16 {
            display.push('0');
        }
        display.push_str(&format!("{:x}", self.ch));
        self.error(&format!(
            "Control characters (codes < 0x1f and 0x7f) are not allowed in strings, use {display} instead"
        ))
    }

    /// `Integer(this.state.buf)`.
    fn integer(&self) -> IntVal {
        integer(&lossy(&self.state.buf))
    }

    /// `Float(this.state.buf)`: `Number` of a decimal literal.
    fn float(&self) -> f64 {
        lossy(&self.state.buf).parse::<f64>().unwrap_or(f64::NAN)
    }

    fn checked_integer(&mut self) -> Step {
        let result = self.integer();
        if result == IntVal::Nan {
            return Err(self.error("Invalid number"));
        }
        self.return_now(Ret::Integer(result))
    }

    /// `this.state.result += separator + this.state.buf; this.state.buf = ''`.
    fn append_result(&mut self, separator: &str) {
        self.state.result.extend(js(separator));
        let buf = std::mem::take(&mut self.state.buf);
        self.state.result.extend(buf);
    }

    fn result_with(&self, separator: &str) -> JsStr {
        let mut text = self.state.result.clone();
        text.extend(js(separator));
        text.extend(self.state.buf.iter());
        text
    }

    // --- the state functions ------------------------------------------------------------------------------------

    fn run_one(&mut self) -> Step {
        match self.state.parser {
            F::Start => {
                if self.ch == END {
                    Ok(false)
                } else if self.is(b'[') {
                    self.call(F::TableOrList, None);
                    Ok(false)
                } else if self.is(b'#') {
                    self.call(F::Comment, None);
                    Ok(false)
                } else if self.ch == LF || self.ch == SP || self.ch == TAB || self.ch == CR {
                    Ok(false)
                } else if is_alpha_num_quote_hyphen(self.ch) {
                    self.call_now(F::AssignStatement, None)
                } else {
                    Err(self.error(&format!("Unknown character \"{}\"", self.ch)))
                }
            }
            F::WhitespaceToEol => {
                if self.ch == SP || self.ch == TAB || self.ch == CR {
                    Ok(false)
                } else if self.is(b'#') {
                    self.goto(F::Comment)
                } else if self.ch == END || self.ch == LF {
                    self.ret(Ret::Undefined)?;
                    Ok(false)
                } else {
                    Err(self.error(
                        "Unexpected character, expected only whitespace or comments till end of line",
                    ))
                }
            }
            F::AssignStatement => self.call_now(F::Assign, Some(F::RecordAssignStatement)),
            F::RecordAssignStatement => {
                let kv = self.returned();
                self.assign(self.ctx, kv)?;
                self.goto(F::WhitespaceToEol)
            }
            F::Assign => self.call_now(F::Keyword, Some(F::RecordAssignKeyword)),
            F::RecordAssignKeyword => {
                let key = match self.returned() {
                    Ret::Str(key) => key,
                    _ => Vec::new(),
                };
                self.state.keys.get_or_insert_with(Vec::new).push(key);
                self.goto(F::AssignKeywordPreDot)
            }
            F::AssignKeywordPreDot => {
                if self.is(b'.') {
                    self.next(F::AssignKeywordPostDot);
                    Ok(false)
                } else if !self.is_space_or_tab() {
                    self.goto(F::AssignEqual)
                } else {
                    Ok(false)
                }
            }
            F::AssignKeywordPostDot => {
                if self.is_space_or_tab() {
                    Ok(false)
                } else {
                    self.call_now(F::Keyword, Some(F::RecordAssignKeyword))
                }
            }
            F::AssignEqual => {
                if self.is(b'=') {
                    self.next(F::AssignPreValue);
                    Ok(false)
                } else {
                    Err(self.error("Invalid character, expected \"=\""))
                }
            }
            F::AssignPreValue => {
                if self.is_space_or_tab() {
                    Ok(false)
                } else {
                    self.call_now(F::Value, Some(F::RecordAssignValue))
                }
            }
            F::RecordAssignValue => {
                let value = self.returned();
                let keys = self.state.keys.take().unwrap_or_default();
                self.return_now(Ret::Kv(keys, Box::new(value)))
            }
            F::Comment => {
                if self.ch == END || self.ch == LF {
                    self.ret(Ret::Undefined)?;
                    Ok(false)
                } else {
                    Ok(true)
                }
            }
            F::TableOrList => {
                if self.is(b'[') {
                    self.next(F::List);
                    Ok(false)
                } else {
                    self.goto(F::Table)
                }
            }
            F::Table => {
                self.ctx = self.obj;
                self.goto(F::TableNext)
            }
            F::TableNext => {
                if self.is_space_or_tab() {
                    Ok(false)
                } else {
                    self.call_now(F::Keyword, Some(F::TableMore))
                }
            }
            F::TableMore => self.table_more(),
            F::List => {
                self.ctx = self.obj;
                self.goto(F::ListNext)
            }
            F::ListNext => {
                if self.is_space_or_tab() {
                    Ok(false)
                } else {
                    self.call_now(F::Keyword, Some(F::ListMore))
                }
            }
            F::ListMore => self.list_more(),
            F::ListEnd => {
                if self.is(b']') {
                    self.next(F::WhitespaceToEol);
                    Ok(false)
                } else {
                    Err(self.error("Unexpected character, expected whitespace, . or ]"))
                }
            }
            F::Value => self.value(),
            F::RecordValue => {
                let value = self.returned();
                self.return_now(value)
            }
            F::Inf | F::Inf2 => {
                let message = "Unexpected character, expected \"inf\", \"+inf\" or \"-inf\"";
                if self.state.parser == F::Inf && self.is(b'n') {
                    self.next(F::Inf2);
                    Ok(false)
                } else if self.state.parser == F::Inf2 && self.is(b'f') {
                    let value = if self.state.buf == js("-") {
                        f64::NEG_INFINITY
                    } else {
                        f64::INFINITY
                    };
                    self.ret(Ret::Number(value))?;
                    Ok(false)
                } else {
                    Err(self.error(message))
                }
            }
            F::Nan | F::Nan2 => {
                if self.state.parser == F::Nan && self.is(b'a') {
                    self.next(F::Nan2);
                    Ok(false)
                } else if self.state.parser == F::Nan2 && self.is(b'n') {
                    self.ret(Ret::Number(f64::NAN))?;
                    Ok(false)
                } else {
                    Err(self.error("Unexpected character, expected \"nan\""))
                }
            }
            F::Keyword => {
                if self.is(b'"') {
                    self.next(F::BasicString);
                    Ok(false)
                } else if self.is(b'\'') {
                    self.next(F::LiteralString);
                    Ok(false)
                } else {
                    self.goto(F::BareKey)
                }
            }
            F::BareKey => {
                if self.ch == END {
                    Err(self.error("Key ended without value"))
                } else if is_alpha_num_hyphen(self.ch) {
                    self.consume()?;
                    Ok(true)
                } else if self.buf_len() == 0 {
                    Err(self.error("Empty bare keys are not allowed"))
                } else {
                    self.return_now(Ret::Undefined)
                }
            }
            F::SingleString => {
                if self.is(b'\'') {
                    self.next(F::LiteralMultiStringMaybe);
                    Ok(false)
                } else {
                    self.goto(F::LiteralString)
                }
            }
            F::LiteralString => {
                if self.is(b'\'') {
                    self.ret(Ret::Undefined)?;
                    Ok(false)
                } else if self.at_end_of_line() {
                    Err(self.error("Unterminated string"))
                } else if self.ch == DEL || (self.ch <= 0x1F && self.ch != TAB) {
                    Err(self.control_char_error())
                } else {
                    self.consume()?;
                    Ok(true)
                }
            }
            F::LiteralMultiStringMaybe => {
                if self.is(b'\'') {
                    self.next(F::LiteralMultiString);
                    Ok(false)
                } else {
                    self.return_now(Ret::Undefined)
                }
            }
            F::LiteralMultiString => {
                if self.ch == CR {
                    Ok(false)
                } else if self.ch == LF {
                    self.next(F::LiteralMultiStringContent);
                    Ok(false)
                } else {
                    self.goto(F::LiteralMultiStringContent)
                }
            }
            F::LiteralMultiStringContent => {
                if self.is(b'\'') {
                    self.next(F::LiteralMultiEnd);
                    Ok(false)
                } else if self.ch == END {
                    Err(self.error("Unterminated multi-line string"))
                } else if self.ch == DEL
                    || (self.ch <= 0x1F && self.ch != TAB && self.ch != LF && self.ch != CR)
                {
                    Err(self.control_char_error())
                } else {
                    self.consume()?;
                    Ok(true)
                }
            }
            F::LiteralMultiEnd => {
                if self.is(b'\'') {
                    self.next(F::LiteralMultiEnd2);
                    Ok(false)
                } else {
                    self.push_buf("'");
                    self.goto(F::LiteralMultiStringContent)
                }
            }
            F::LiteralMultiEnd2 => {
                if self.is(b'\'') {
                    self.ret(Ret::Undefined)?;
                    Ok(false)
                } else {
                    self.push_buf("''");
                    self.goto(F::LiteralMultiStringContent)
                }
            }
            F::DoubleString => {
                if self.is(b'"') {
                    self.next(F::MultiStringMaybe);
                    Ok(false)
                } else {
                    self.goto(F::BasicString)
                }
            }
            F::BasicString => {
                if self.is(b'\\') {
                    self.call(F::Escape, Some(F::RecordEscapeReplacement));
                    Ok(false)
                } else if self.is(b'"') {
                    self.ret(Ret::Undefined)?;
                    Ok(false)
                } else if self.at_end_of_line() {
                    Err(self.error("Unterminated string"))
                } else if self.ch == DEL || (self.ch <= 0x1F && self.ch != TAB) {
                    Err(self.control_char_error())
                } else {
                    self.consume()?;
                    Ok(true)
                }
            }
            F::RecordEscapeReplacement | F::RecordMultiEscapeReplacement => {
                if let Ret::Str(replacement) = self.returned() {
                    self.state.buf.extend(replacement);
                }
                self.goto(if self.state.parser == F::RecordEscapeReplacement {
                    F::BasicString
                } else {
                    F::MultiStringContent
                })
            }
            F::MultiStringMaybe => {
                if self.is(b'"') {
                    self.next(F::MultiString);
                    Ok(false)
                } else {
                    self.return_now(Ret::Undefined)
                }
            }
            F::MultiString => {
                if self.ch == CR {
                    Ok(false)
                } else if self.ch == LF {
                    self.next(F::MultiStringContent);
                    Ok(false)
                } else {
                    self.goto(F::MultiStringContent)
                }
            }
            F::MultiStringContent => {
                if self.is(b'\\') {
                    self.call(F::MultiEscape, Some(F::RecordMultiEscapeReplacement));
                    Ok(false)
                } else if self.is(b'"') {
                    self.next(F::MultiEnd);
                    Ok(false)
                } else if self.ch == END {
                    Err(self.error("Unterminated multi-line string"))
                } else if self.ch == DEL
                    || (self.ch <= 0x1F && self.ch != TAB && self.ch != LF && self.ch != CR)
                {
                    Err(self.control_char_error())
                } else {
                    self.consume()?;
                    Ok(true)
                }
            }
            F::MultiEnd => {
                if self.is(b'"') {
                    self.next(F::MultiEnd2);
                    Ok(false)
                } else {
                    self.push_buf("\"");
                    self.goto(F::MultiStringContent)
                }
            }
            F::MultiEnd2 => {
                if self.is(b'"') {
                    self.ret(Ret::Undefined)?;
                    Ok(false)
                } else {
                    self.push_buf("\"\"");
                    self.goto(F::MultiStringContent)
                }
            }
            F::MultiEscape => {
                if self.ch == CR || self.ch == LF {
                    self.next(F::MultiTrim);
                    Ok(false)
                } else if self.is_space_or_tab() {
                    self.next(F::PreMultiTrim);
                    Ok(false)
                } else {
                    self.goto(F::Escape)
                }
            }
            F::PreMultiTrim => {
                if self.is_space_or_tab() {
                    Ok(false)
                } else if self.ch == CR || self.ch == LF {
                    self.next(F::MultiTrim);
                    Ok(false)
                } else {
                    Err(self.error("Can't escape whitespace"))
                }
            }
            F::MultiTrim => {
                if self.ch == LF || self.ch == SP || self.ch == TAB || self.ch == CR {
                    Ok(false)
                } else {
                    self.return_now(Ret::Undefined)
                }
            }
            F::Escape => {
                if let Some(replacement) = escape(self.ch) {
                    self.ret(Ret::Str(vec![replacement]))?;
                    Ok(false)
                } else if self.is(b'u') {
                    self.call(F::SmallUnicode, Some(F::UnicodeReturn));
                    Ok(false)
                } else if self.is(b'U') {
                    self.call(F::LargeUnicode, Some(F::UnicodeReturn));
                    Ok(false)
                } else {
                    Err(self.error(&format!("Unknown escape character: {}", self.ch)))
                }
            }
            F::UnicodeReturn => {
                let digits = match self.returned() {
                    Ret::Str(digits) => lossy(&digits),
                    _ => String::new(),
                };
                let code_point = u64::from_str_radix(&digits, 16).unwrap_or_default();
                if (0xD800..=0xDFFF).contains(&code_point) {
                    return Err(self
                        .error("Invalid unicode, character in range 0xD800 - 0xDFFF is reserved"));
                }
                let Some(character) = u32::try_from(code_point).ok().and_then(char::from_u32)
                else {
                    // `String.fromCodePoint` throws a RangeError, which `TomlError.wrap` rethrows.
                    return Err(self.error(&format!("Invalid code point {code_point}")));
                };
                let mut units = [0u16; 2];
                let units = character.encode_utf16(&mut units).to_vec();
                self.return_now(Ret::Str(units))
            }
            F::SmallUnicode | F::LargeUnicode => {
                if !is_hexit(self.ch) {
                    return Err(self.error("Invalid character in unicode sequence, expected hex"));
                }
                self.consume()?;
                let length = if self.state.parser == F::SmallUnicode {
                    4
                } else {
                    8
                };
                if self.buf_len() >= length {
                    self.ret(Ret::Undefined)?;
                }
                Ok(false)
            }
            _ => self.run_number_or_date(),
        }
    }

    fn value(&mut self) -> Step {
        if self.ch == END {
            Err(self.error("Key without value"))
        } else if self.is(b'"') {
            self.next(F::DoubleString);
            Ok(false)
        } else if self.is(b'\'') {
            self.next(F::SingleString);
            Ok(false)
        } else if self.is(b'-') || self.is(b'+') {
            self.goto(F::NumberSign)
        } else if self.is(b'i') {
            self.next(F::Inf);
            Ok(false)
        } else if self.is(b'n') {
            self.next(F::Nan);
            Ok(false)
        } else if is_digit(self.ch) {
            self.goto(F::NumberOrDateTime)
        } else if self.is(b't') || self.is(b'f') {
            self.goto(F::Boolean)
        } else if self.is(b'[') {
            self.call(F::InlineList, Some(F::RecordValue));
            Ok(false)
        } else if self.is(b'{') {
            self.call(F::InlineTable, Some(F::RecordValue));
            Ok(false)
        } else {
            Err(self.error("Unexpected character, expecting string, number, datetime, boolean, inline array or inline table"))
        }
    }

    fn run_number_or_date(&mut self) -> Step {
        match self.state.parser {
            F::NumberSign => {
                self.consume()?;
                self.next(F::MaybeSignedInfOrNan);
                Ok(false)
            }
            F::MaybeSignedInfOrNan => {
                if self.is(b'i') {
                    self.next(F::Inf);
                    Ok(false)
                } else if self.is(b'n') {
                    self.next(F::Nan);
                    Ok(false)
                } else {
                    self.call_now(F::NoUnder, Some(F::NumberIntegerStart))
                }
            }
            F::NumberIntegerStart => {
                if self.is(b'0') {
                    self.consume()?;
                    self.next(F::NumberIntegerExponentOrDecimal);
                    Ok(false)
                } else {
                    self.goto(F::NumberInteger)
                }
            }
            F::NumberIntegerExponentOrDecimal => {
                if self.is(b'.') {
                    self.consume()?;
                    self.call(F::NoUnder, Some(F::NumberFloat));
                    Ok(false)
                } else if self.is(b'E') || self.is(b'e') {
                    self.consume()?;
                    self.next(F::NumberExponentSign);
                    Ok(false)
                } else {
                    let value = self.integer();
                    self.return_now(Ret::Integer(value))
                }
            }
            F::NumberInteger => {
                if is_digit(self.ch) {
                    self.consume()?;
                    Ok(false)
                } else if self.is(b'_') {
                    self.call(F::NoUnder, None);
                    Ok(false)
                } else if self.is(b'E') || self.is(b'e') {
                    self.consume()?;
                    self.next(F::NumberExponentSign);
                    Ok(false)
                } else if self.is(b'.') {
                    self.consume()?;
                    self.call(F::NoUnder, Some(F::NumberFloat));
                    Ok(false)
                } else {
                    self.checked_integer()
                }
            }
            F::NoUnder | F::NoUnderHexOctBinLiteral => {
                let exponent = self.state.parser == F::NoUnder && (self.is(b'E') || self.is(b'e'));
                if self.is(b'_') || self.is(b'.') || exponent {
                    Err(self.error("Unexpected character, expected digit"))
                } else if self.at_end_of_word() {
                    Err(self.error("Incomplete number"))
                } else {
                    self.return_now(Ret::Undefined)
                }
            }
            F::NumberFloat => {
                if self.is(b'_') {
                    self.call(F::NoUnder, Some(F::NumberFloat));
                    Ok(false)
                } else if is_digit(self.ch) {
                    self.consume()?;
                    Ok(false)
                } else if self.is(b'E') || self.is(b'e') {
                    self.consume()?;
                    self.next(F::NumberExponentSign);
                    Ok(false)
                } else {
                    let value = self.float();
                    self.return_now(Ret::Float(value))
                }
            }
            F::NumberExponentSign => {
                if is_digit(self.ch) {
                    self.goto(F::NumberExponent)
                } else if self.is(b'-') || self.is(b'+') {
                    self.consume()?;
                    self.call(F::NoUnder, Some(F::NumberExponent));
                    Ok(false)
                } else {
                    Err(self.error("Unexpected character, expected -, + or digit"))
                }
            }
            F::NumberExponent => {
                if is_digit(self.ch) {
                    self.consume()?;
                    Ok(false)
                } else if self.is(b'_') {
                    self.call(F::NoUnder, None);
                    Ok(false)
                } else {
                    let value = self.float();
                    self.return_now(Ret::Float(value))
                }
            }
            F::NumberOrDateTime => {
                if self.is(b'0') {
                    self.consume()?;
                    self.next(F::NumberBaseOrDateTime);
                    Ok(false)
                } else {
                    self.goto(F::NumberOrDateTimeOnly)
                }
            }
            F::NumberOrDateTimeOnly => {
                if self.is(b'_') {
                    self.call(F::NoUnder, Some(F::NumberInteger));
                    Ok(false)
                } else if is_digit(self.ch) {
                    self.consume()?;
                    if self.buf_len() > 4 {
                        self.next(F::NumberInteger);
                    }
                    Ok(false)
                } else if self.is(b'E') || self.is(b'e') {
                    self.consume()?;
                    self.next(F::NumberExponentSign);
                    Ok(false)
                } else if self.is(b'.') {
                    self.consume()?;
                    self.call(F::NoUnder, Some(F::NumberFloat));
                    Ok(false)
                } else if self.is(b'-') {
                    self.goto(F::DateTime)
                } else if self.is(b':') {
                    self.goto(F::OnlyTimeHour)
                } else {
                    let value = self.integer();
                    self.return_now(Ret::Integer(value))
                }
            }
            F::DateTimeOnly => {
                if self.buf_len() < 4 {
                    if is_digit(self.ch) {
                        self.consume()?;
                        Ok(false)
                    } else if self.is(b':') {
                        self.goto(F::OnlyTimeHour)
                    } else {
                        Err(self.error("Expected digit while parsing year part of a date"))
                    }
                } else if self.is(b'-') {
                    self.goto(F::DateTime)
                } else {
                    Err(self.error("Expected hyphen (-) while parsing year part of date"))
                }
            }
            F::NumberBaseOrDateTime => {
                let base = if self.is(b'b') {
                    Some(F::IntegerBin)
                } else if self.is(b'o') {
                    Some(F::IntegerOct)
                } else if self.is(b'x') {
                    Some(F::IntegerHex)
                } else {
                    None
                };
                if let Some(base) = base {
                    self.consume()?;
                    self.call(F::NoUnderHexOctBinLiteral, Some(base));
                    Ok(false)
                } else if self.is(b'.') {
                    self.goto(F::NumberInteger)
                } else if is_digit(self.ch) {
                    self.goto(F::DateTimeOnly)
                } else {
                    let value = self.integer();
                    self.return_now(Ret::Integer(value))
                }
            }
            F::IntegerHex | F::IntegerOct | F::IntegerBin => {
                let digit = match self.state.parser {
                    F::IntegerHex => is_hexit(self.ch),
                    F::IntegerOct => is_octit(self.ch),
                    _ => is_bit(self.ch),
                };
                if digit {
                    self.consume()?;
                    Ok(false)
                } else if self.is(b'_') {
                    self.call(F::NoUnderHexOctBinLiteral, None);
                    Ok(false)
                } else {
                    self.checked_integer()
                }
            }
            F::DateTime => {
                if self.buf_len() < 4 {
                    return Err(
                        self.error("Years less than 1000 must be zero padded to four characters")
                    );
                }
                self.state.result = std::mem::take(&mut self.state.buf);
                self.next(F::DateMonth);
                Ok(false)
            }
            F::DateMonth => {
                if self.is(b'-') {
                    if self.buf_len() < 2 {
                        return Err(
                            self.error("Months less than 10 must be zero padded to two characters")
                        );
                    }
                    self.append_result("-");
                    self.next(F::DateDay);
                    Ok(false)
                } else if is_digit(self.ch) {
                    self.consume()?;
                    Ok(false)
                } else {
                    Err(self.error("Incomplete datetime"))
                }
            }
            F::DateDay => {
                if self.is(b'T') || self.ch == SP {
                    if self.buf_len() < 2 {
                        return Err(
                            self.error("Days less than 10 must be zero padded to two characters")
                        );
                    }
                    self.append_result("-");
                    self.next(F::StartTimeHour);
                    Ok(false)
                } else if self.at_end_of_word() {
                    let date = create(&self.result_with("-"), DateKind::Date)?;
                    self.return_now(date)
                } else if is_digit(self.ch) {
                    self.consume()?;
                    Ok(false)
                } else {
                    Err(self.error("Incomplete datetime"))
                }
            }
            F::StartTimeHour => {
                if self.at_end_of_word() {
                    let date = create(&self.state.result, DateKind::Date)?;
                    self.return_now(date)
                } else {
                    self.goto(F::TimeHour)
                }
            }
            F::TimeHour => {
                if self.is(b':') {
                    if self.buf_len() < 2 {
                        return Err(
                            self.error("Hours less than 10 must be zero padded to two characters")
                        );
                    }
                    self.append_result("T");
                    self.next(F::TimeMin);
                    Ok(false)
                } else if is_digit(self.ch) {
                    self.consume()?;
                    Ok(false)
                } else {
                    Err(self.error("Incomplete datetime"))
                }
            }
            F::TimeMin | F::OnlyTimeMin => {
                let only = self.state.parser == F::OnlyTimeMin;
                if self.buf_len() < 2 && is_digit(self.ch) {
                    self.consume()?;
                    Ok(false)
                } else if self.buf_len() == 2 && self.is(b':') {
                    self.append_result(":");
                    self.next(if only { F::OnlyTimeSec } else { F::TimeSec });
                    Ok(false)
                } else {
                    Err(self.error(if only {
                        "Incomplete time"
                    } else {
                        "Incomplete datetime"
                    }))
                }
            }
            F::TimeSec => {
                if is_digit(self.ch) {
                    self.consume()?;
                    if self.buf_len() == 2 {
                        self.append_result(":");
                        self.next(F::TimeZoneOrFraction);
                    }
                    Ok(false)
                } else {
                    Err(self.error("Incomplete datetime"))
                }
            }
            F::OnlyTimeHour => {
                if self.is(b':') {
                    if self.buf_len() < 2 {
                        return Err(
                            self.error("Hours less than 10 must be zero padded to two characters")
                        );
                    }
                    self.state.result = std::mem::take(&mut self.state.buf);
                    self.next(F::OnlyTimeMin);
                    Ok(false)
                } else {
                    Err(self.error("Incomplete time"))
                }
            }
            F::OnlyTimeSec => {
                if is_digit(self.ch) {
                    self.consume()?;
                    if self.buf_len() == 2 {
                        self.next(F::OnlyTimeFractionMaybe);
                    }
                    Ok(false)
                } else {
                    Err(self.error("Incomplete time"))
                }
            }
            F::OnlyTimeFractionMaybe => {
                self.state.result = self.result_with(":");
                if self.is(b'.') {
                    self.state.buf.clear();
                    self.next(F::OnlyTimeFraction);
                } else {
                    let time = create(&self.state.result, DateKind::Time)?;
                    self.ret(time)?;
                }
                Ok(false)
            }
            F::OnlyTimeFraction => {
                if is_digit(self.ch) {
                    self.consume()?;
                    Ok(false)
                } else if self.at_end_of_word() {
                    if self.buf_len() == 0 {
                        return Err(self.error("Expected digit in milliseconds"));
                    }
                    let time = create(&self.result_with("."), DateKind::Time)?;
                    self.return_now(time)
                } else {
                    Err(self.error("Unexpected character in datetime, expected period (.), minus (-), plus (+) or Z"))
                }
            }
            F::TimeZoneOrFraction | F::DateTimeFraction => {
                let fraction = self.state.parser == F::DateTimeFraction;
                if !fraction && self.is(b'.') {
                    self.consume()?;
                    self.next(F::DateTimeFraction);
                    Ok(false)
                } else if fraction && is_digit(self.ch) {
                    self.consume()?;
                    Ok(false)
                } else if fraction && self.buf_len() == 1 {
                    Err(self.error("Expected digit in milliseconds"))
                } else if self.is(b'-') || self.is(b'+') {
                    self.consume()?;
                    self.next(F::TimeZoneHour);
                    Ok(false)
                } else if self.is(b'Z') {
                    self.consume()?;
                    let date = create(&self.result_with(""), DateKind::DateTime)?;
                    self.ret(date)?;
                    Ok(false)
                } else if self.at_end_of_word() {
                    let date = create(&self.result_with(""), DateKind::Floating)?;
                    self.return_now(date)
                } else {
                    Err(self.error("Unexpected character in datetime, expected period (.), minus (-), plus (+) or Z"))
                }
            }
            F::TimeZoneHour | F::TimeZoneMin => {
                if is_digit(self.ch) {
                    self.consume()?;
                    if ends_with_two_digits(&self.state.buf) {
                        if self.state.parser == F::TimeZoneHour {
                            self.next(F::TimeZoneSep);
                        } else {
                            let date = create(&self.result_with(""), DateKind::DateTime)?;
                            self.ret(date)?;
                        }
                    }
                    Ok(false)
                } else {
                    Err(self.error("Unexpected character in datetime, expected digit"))
                }
            }
            F::TimeZoneSep => {
                if self.is(b':') {
                    self.consume()?;
                    self.next(F::TimeZoneMin);
                    Ok(false)
                } else {
                    Err(self.error("Unexpected character in datetime, expected colon"))
                }
            }
            F::Boolean => {
                if self.is(b't') {
                    self.consume()?;
                    self.next(F::TrueR);
                } else if self.is(b'f') {
                    self.consume()?;
                    self.next(F::FalseA);
                }
                Ok(false)
            }
            F::TrueR | F::TrueU | F::FalseA | F::FalseL | F::FalseS => {
                let (expected, then) = match self.state.parser {
                    F::TrueR => (b'r', F::TrueU),
                    F::TrueU => (b'u', F::TrueE),
                    F::FalseA => (b'a', F::FalseL),
                    F::FalseL => (b'l', F::FalseS),
                    _ => (b's', F::FalseE),
                };
                if self.is(expected) {
                    self.consume()?;
                    self.next(then);
                    Ok(false)
                } else {
                    Err(self.error("Invalid boolean, expected true or false"))
                }
            }
            F::TrueE | F::FalseE => {
                if self.is(b'e') {
                    self.ret(Ret::Bool(self.state.parser == F::TrueE))?;
                    Ok(false)
                } else {
                    Err(self.error("Invalid boolean, expected true or false"))
                }
            }
            _ => self.run_inline(),
        }
    }

    fn run_inline(&mut self) -> Step {
        match self.state.parser {
            F::InlineList => {
                if self.ch == SP || self.ch == TAB || self.ch == CR || self.ch == LF {
                    Ok(false)
                } else if self.ch == END {
                    Err(self.error("Unterminated inline array"))
                } else if self.is(b'#') {
                    self.call(F::Comment, None);
                    Ok(false)
                } else if self.is(b']') {
                    let list = match self.state.arr {
                        Some(list) => list,
                        None => self.add(Node::InlineList {
                            content_type: "undefined",
                            items: Vec::new(),
                        }),
                    };
                    self.ret(Ret::Node(list))?;
                    Ok(false)
                } else {
                    self.call_now(F::Value, Some(F::RecordInlineListValue))
                }
            }
            F::RecordInlineListValue => {
                let value = self.returned();
                let value_type = self.toml_type(&value);
                let list = match self.state.arr {
                    Some(list) => {
                        if let Node::InlineList { content_type, .. } = &self.nodes[list]
                            && *content_type != value_type
                        {
                            return Err(self.error(&format!(
                                "Inline lists must be a single type, not a mix of {content_type} and {value_type}"
                            )));
                        }
                        list
                    }
                    None => {
                        let list = self.add(Node::InlineList {
                            content_type: value_type,
                            items: Vec::new(),
                        });
                        self.state.arr = Some(list);
                        list
                    }
                };
                if let Node::InlineList { items, .. } = &mut self.nodes[list] {
                    items.push(unbox(value));
                }
                self.goto(F::InlineListNext)
            }
            F::InlineListNext => {
                if self.ch == SP || self.ch == TAB || self.ch == CR || self.ch == LF {
                    Ok(false)
                } else if self.is(b'#') {
                    self.call(F::Comment, None);
                    Ok(false)
                } else if self.is(b',') {
                    self.next(F::InlineList);
                    Ok(false)
                } else if self.is(b']') {
                    self.goto(F::InlineList)
                } else {
                    Err(self.error(
                        "Invalid character, expected whitespace, comma (,) or close bracket (])",
                    ))
                }
            }
            F::InlineTable => {
                if self.is_space_or_tab() {
                    Ok(false)
                } else if self.ch == END || self.is(b'#') || self.ch == LF || self.ch == CR {
                    Err(self.error("Unterminated inline array"))
                } else if self.is(b'}') {
                    let table = match self.state.table {
                        Some(table) => table,
                        None => self.new_object(ObjectKind::InlineTable),
                    };
                    self.ret(Ret::Node(table))?;
                    Ok(false)
                } else {
                    if self.state.table.is_none() {
                        self.state.table = Some(self.new_object(ObjectKind::InlineTable));
                    }
                    self.call_now(F::Assign, Some(F::RecordInlineTableValue))
                }
            }
            F::RecordInlineTableValue => {
                let kv = self.returned();
                let target = self.state.table.unwrap_or(self.obj);
                self.assign(target, kv)?;
                self.goto(F::InlineTableNext)
            }
            F::InlineTableNext => {
                if self.is_space_or_tab() {
                    Ok(false)
                } else if self.ch == END || self.is(b'#') || self.ch == LF || self.ch == CR {
                    Err(self.error("Unterminated inline array"))
                } else if self.is(b',') {
                    self.next(F::InlineTable);
                    Ok(false)
                } else if self.is(b'}') {
                    self.goto(F::InlineTable)
                } else {
                    Err(self.error(
                        "Invalid character, expected whitespace, comma (,) or close bracket (])",
                    ))
                }
            }
            // Every other state is handled by `run_one` and `run_number_or_date`.
            _ => Ok(false),
        }
    }

    fn table_more(&mut self) -> Step {
        let keyword = match self.returned() {
            Ret::Str(keyword) => keyword,
            _ => Vec::new(),
        };
        if self.is_space_or_tab() {
            Ok(false)
        } else if self.is(b']') {
            if self.has_key(self.ctx, &keyword)? {
                let own = self.own(self.ctx, &keyword).unwrap_or(Val::Null);
                if !self.is_table(&own) || self.is_declared_table(&own) {
                    return Err(self.error("Can't redefine existing key"));
                }
            }
            if let Val::Node(id) = self.get_or_create_table(self.ctx, &keyword)? {
                self.ctx = id;
                if let Node::Object {
                    kind: ObjectKind::Table { declared },
                    ..
                } = &mut self.nodes[id]
                {
                    *declared = true;
                }
            }
            self.next(F::WhitespaceToEol);
            Ok(false)
        } else if self.is(b'.') {
            if !self.has_key(self.ctx, &keyword)? {
                let table = self.new_table();
                self.set(self.ctx, keyword, Val::Node(table))?;
                self.ctx = table;
            } else {
                let own = self.own(self.ctx, &keyword).unwrap_or(Val::Null);
                match own {
                    Val::Node(id) if self.is_table(&own) => self.ctx = id,
                    Val::Node(id) if self.is_list(&own) => self.ctx = self.last_table(id),
                    _ => return Err(self.error("Can't redefine existing key")),
                }
            }
            self.next(F::TableNext);
            Ok(false)
        } else {
            Err(self.error("Unexpected character, expected whitespace, . or ]"))
        }
    }

    fn list_more(&mut self) -> Step {
        let keyword = match self.returned() {
            Ret::Str(keyword) => keyword,
            _ => Vec::new(),
        };
        if self.is_space_or_tab() {
            Ok(false)
        } else if self.is(b']') {
            if !self.has_key(self.ctx, &keyword)? {
                let list = self.add(Node::List(Vec::new()));
                self.set(self.ctx, keyword.clone(), Val::Node(list))?;
            }
            let own = self.own(self.ctx, &keyword).unwrap_or(Val::Null);
            if self.is_inline_list(&own) {
                return Err(self.error("Can't extend an inline array"));
            }
            let (true, Val::Node(list)) = (self.is_list(&own), own) else {
                return Err(self.error("Can't redefine an existing key"));
            };
            let table = self.new_table();
            if let Node::List(tables) = &mut self.nodes[list] {
                tables.push(table);
            }
            self.ctx = table;
            self.next(F::ListEnd);
            Ok(false)
        } else if self.is(b'.') {
            if !self.has_key(self.ctx, &keyword)? {
                let table = self.new_table();
                self.set(self.ctx, keyword, Val::Node(table))?;
                self.ctx = table;
            } else {
                let own = self.own(self.ctx, &keyword).unwrap_or(Val::Null);
                if self.is_inline_list(&own) {
                    return Err(self.error("Can't extend an inline array"));
                } else if self.is_inline_table(&own) {
                    return Err(self.error("Can't extend an inline table"));
                }
                match own {
                    Val::Node(id) if self.is_list(&own) => self.ctx = self.last_table(id),
                    Val::Node(id) if self.is_table(&own) => self.ctx = id,
                    _ => return Err(self.error("Can't redefine an existing key")),
                }
            }
            self.next(F::ListNext);
            Ok(false)
        } else {
            Err(self.error("Unexpected character, expected whitespace, . or ]"))
        }
    }

    fn last_table(&self, list: usize) -> usize {
        match &self.nodes[list] {
            Node::List(tables) => tables.last().copied().unwrap_or(self.obj),
            _ => self.obj,
        }
    }

    // --- removeTomlMetadata -------------------------------------------------------------------------------------

    /// The deepest nesting of arrays and objects, weighted as JavaScript's recursion costs them.
    fn stack_cost(&self) -> usize {
        let mut worst = 0;
        let mut pending: Vec<(usize, usize)> = vec![(self.obj, 0)];
        while let Some((id, cost)) = pending.pop() {
            let (cost, children): (usize, Vec<usize>) = match &self.nodes[id] {
                Node::Object { entries, .. } => (
                    cost + OBJECT_FRAME,
                    entries
                        .iter()
                        .filter_map(|(_, value)| node_id(value))
                        .collect(),
                ),
                Node::List(tables) => (cost + ARRAY_FRAME, tables.clone()),
                Node::InlineList { items, .. } => (
                    cost + ARRAY_FRAME,
                    items.iter().filter_map(node_id).collect(),
                ),
                Node::Builtin(_) => (cost, Vec::new()),
            };
            worst = worst.max(cost);
            pending.extend(children.into_iter().map(|child| (child, cost)));
        }
        worst
    }

    fn to_js(&self, value: &Val) -> JsValue {
        match value {
            Val::Null => JsValue::Null,
            Val::Str(text) => JsValue::String(text.clone()),
            Val::Number(number) => JsValue::Number(*number),
            Val::Big(big) => JsValue::BigInt(big.to_string()),
            Val::Bool(value) => JsValue::Bool(*value),
            Val::Date(kind) => {
                let mut object = JsObject::new();
                let flag = match kind {
                    DateKind::Date => Some("isDate"),
                    DateKind::DateTime => None,
                    DateKind::Floating => Some("isFloating"),
                    DateKind::Time => Some("isTime"),
                };
                if let Some(flag) = flag {
                    object.set(js(flag), JsValue::Bool(true));
                }
                JsValue::Object(object)
            }
            Val::Node(id) => match &self.nodes[*id] {
                Node::Object { entries, .. } => {
                    let mut object = JsObject::new();
                    for (key, value) in entries {
                        object.set(key.clone(), self.to_js(value));
                    }
                    JsValue::Object(object)
                }
                Node::List(tables) => JsValue::Array(
                    tables
                        .iter()
                        .map(|table| self.to_js(&Val::Node(*table)))
                        .collect(),
                ),
                Node::InlineList { items, .. } => {
                    JsValue::Array(items.iter().map(|value| self.to_js(value)).collect())
                }
                // A built-in function. Where one can appear (under a key named after an `Object.prototype` member)
                // every rule that reads it treats it like any value that is not a string, boolean, array or
                // object, and it never reaches a parsed manifest, so a non-finite number stands in for it.
                Node::Builtin(_) => JsValue::Number(f64::NAN),
            },
        }
    }
}

fn node_id(value: &Val) -> Option<usize> {
    match value {
        Val::Node(id) => Some(*id),
        _ => None,
    }
}

fn unbox(value: Ret) -> Val {
    match value {
        Ret::Undefined | Ret::Kv(..) | Ret::Integer(IntVal::Nan) => Val::Null,
        Ret::Str(text) => Val::Str(text),
        Ret::Integer(IntVal::Number(number)) | Ret::Float(number) | Ret::Number(number) => {
            Val::Number(number)
        }
        Ret::Integer(IntVal::Big(big)) => Val::Big(big),
        Ret::Bool(value) => Val::Bool(value),
        Ret::Date(kind) => Val::Date(kind),
        Ret::Node(id) => Val::Node(id),
    }
}

/// The JavaScript stack `removeTomlMetadata` has, as a budget in the units of [`ARRAY_FRAME`] and
/// [`OBJECT_FRAME`]. On Node.js 26's default stack a fresh process parses a manifest with 3138 nested arrays or 1960
/// nested inline tables (under the root table) and runs out of stack one level deeper; a warm process may differ a
/// little, so documents near these depths may differ (see the report's divergences).
const STACK_BUDGET: usize = 31_397_000;
const ARRAY_FRAME: usize = 10_000;
const OBJECT_FRAME: usize = 16_003;

fn ends_with_two_digits(buf: &[u16]) -> bool {
    buf.len() >= 2
        && buf[buf.len() - 2..]
            .iter()
            .all(|unit| (u16::from(b'0')..=u16::from(b'9')).contains(unit))
}

/// `Integer(value)` over the text a number state collected: a sign and decimal digits, or a `0x`, `0o` or `0b`
/// prefix and digits. `Number(value)` when that is a safe integer, else `BigInt.asIntN(64, value)`.
fn integer(text: &str) -> IntVal {
    let (negative, unsigned, signed) = match text.as_bytes().first() {
        Some(b'-') => (true, &text[1..], true),
        Some(b'+') => (false, &text[1..], true),
        _ => (false, text, false),
    };
    let (radix, digits) = match unsigned.get(..2) {
        Some("0x") if !signed => (16, &unsigned[2..]),
        Some("0o") if !signed => (8, &unsigned[2..]),
        Some("0b") if !signed => (2, &unsigned[2..]),
        _ => (10, unsigned),
    };
    if digits.is_empty() {
        // `Number` gives NaN and `BigInt` throws.
        return IntVal::Nan;
    }
    const MAX_SAFE: u128 = (1 << 53) - 1;
    let mut exact: u128 = 0;
    let mut overflow = false;
    let mut wrapped: u64 = 0;
    for digit in digits.chars() {
        let Some(value) = digit.to_digit(radix) else {
            return IntVal::Nan;
        };
        wrapped = wrapped
            .wrapping_mul(u64::from(radix))
            .wrapping_add(u64::from(value));
        match exact
            .checked_mul(u128::from(radix))
            .and_then(|product| product.checked_add(u128::from(value)))
        {
            Some(next) => exact = next,
            None => overflow = true,
        }
    }
    if !overflow && exact <= MAX_SAFE {
        // `-0` is a float thing, not an int thing.
        let magnitude = exact as f64;
        return IntVal::Number(if negative && exact != 0 {
            -magnitude
        } else {
            magnitude
        });
    }
    let bits = if negative {
        wrapped.wrapping_neg()
    } else {
        wrapped
    };
    IntVal::Big(bits as i64)
}

/// `createDate`, `createDateTime`, `createDateTimeFloat` and `createTime` over the text the parser built.
fn create(text: &[u16], kind: DateKind) -> Result<Ret, Fail> {
    let text = lossy(text);
    let full = match kind {
        DateKind::Date | DateKind::DateTime => text,
        DateKind::Floating => format!("{text}Z"),
        DateKind::Time => format!("0000-01-01T{text}Z"),
    };
    if date_is_valid(&full) {
        Ok(Ret::Date(kind))
    } else {
        Err(Fail::Bare("Invalid Datetime".to_owned()))
    }
}

/// `!isNaN(new Date(text))` in V8, for the shapes the TOML parser builds: `YYYY-M+-D+` (V8's legacy parser takes
/// any number of digits there and checks only the ranges) and `YYYY-MM-DDTHH+:MM:SS[.F+](Z|±HH:MM)` (only the ISO
/// parser accepts these, with two-digit fields and hour 24 only at midnight).
pub fn date_is_valid(text: &str) -> bool {
    fn number(digits: &str) -> Option<u64> {
        if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
            return None;
        }
        let significant = digits.trim_start_matches('0');
        Some(if significant.is_empty() {
            0
        } else {
            significant.parse::<u64>().unwrap_or(u64::MAX)
        })
    }
    let (date, time) = match text.split_once('T') {
        Some((date, time)) => (date, Some(time)),
        None => (text, None),
    };
    let mut parts = date.split('-');
    let (Some(year), Some(month), Some(day), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return false;
    };
    let (Some(year_value), Some(month_value), Some(day_value)) =
        (number(year), number(month), number(day))
    else {
        return false;
    };
    if year.len() != 4 {
        return false;
    }
    let in_range = (1..=12).contains(&month_value) && (1..=31).contains(&day_value);
    let Some(time) = time else {
        if month.len() == 2 && day.len() == 2 && in_range {
            return true;
        }
        // V8's legacy parser: a first number that can be a month reads as `M-D-Y`, one that can only be a day
        // fails, and any other as `Y-M-D`. Dates past the end of ECMAScript's time range (13 September 275760)
        // fail; in that last year the bound depends on the time zone and is taken as UTC here.
        return match year_value {
            1..=12 => {
                (1..=31).contains(&month_value)
                    && (day_value < 275_760
                        || (day_value == 275_760 && (year_value, month_value) < (9, 13)))
            }
            13..=31 => false,
            _ => in_range,
        };
    };
    if !in_range {
        return false;
    }
    if month.len() != 2 || day.len() != 2 {
        return false;
    }
    let clock = if let Some(clock) = time.strip_suffix('Z') {
        clock
    } else if time.len() > 6 && time.is_char_boundary(time.len() - 6) {
        let (clock, zone) = time.split_at(time.len() - 6);
        let (sign, rest) = zone.split_at(1);
        let Some((hours, minutes)) = rest.split_once(':') else {
            return false;
        };
        let zone_ok = (sign == "+" || sign == "-")
            && hours.len() == 2
            && minutes.len() == 2
            && number(hours).is_some_and(|hours| hours <= 23)
            && number(minutes).is_some_and(|minutes| minutes <= 59);
        if !zone_ok {
            return false;
        }
        clock
    } else {
        return false;
    };
    let (hms, fraction) = match clock.split_once('.') {
        Some((hms, fraction)) => (hms, Some(fraction)),
        None => (clock, None),
    };
    let mut fields = hms.split(':');
    let (Some(hours), Some(minutes), Some(seconds), None) =
        (fields.next(), fields.next(), fields.next(), fields.next())
    else {
        return false;
    };
    if hours.len() != 2 || minutes.len() != 2 || seconds.len() != 2 {
        return false;
    }
    let (Some(hours), Some(minutes), Some(seconds)) =
        (number(hours), number(minutes), number(seconds))
    else {
        return false;
    };
    let fraction_zero = match fraction {
        Some(fraction) => {
            if number(fraction).is_none() {
                return false;
            }
            fraction.bytes().all(|byte| byte == b'0')
        }
        None => true,
    };
    minutes <= 59
        && seconds <= 59
        && (hours <= 23 || (hours == 24 && minutes == 0 && seconds == 0 && fraction_zero))
}

/// `TOML.parse(text)` and `removeTomlMetadata`; `Ok(None)` when the JavaScript would run out of stack.
fn parse_toml(text: &[u16]) -> Result<Option<JsValue>, Fail> {
    let mut parser = Parser::new(text);
    parser.parse()?;
    parser.finish()?;
    if parser.stack_cost() > STACK_BUDGET {
        return Ok(None);
    }
    Ok(Some(parser.to_js(&Val::Node(parser.obj))))
}

/// `prettyError(err, buf)`.
fn pretty_message(message: &[u16], line: i64, col: i64, pos: i64, text: &[u16]) -> JsStr {
    let mut out = message.to_vec();
    out.extend(js(&format!(
        " at row {}, col {}, pos {pos}:\n",
        line + 1,
        col + 1
    )));
    if !text.is_empty() {
        let lines: Vec<&[u16]> = text.split(|unit| *unit == 10).collect();
        let count = lines.len() as i64;
        let width = count.min(line + 3).to_string().len();
        let padding = " ".repeat(width.max(1));
        for ii in (line - 1).max(0)..count.min(line + 2) {
            let mut number = (ii + 1).to_string();
            if number.len() < width {
                number.insert(0, ' ');
            }
            let source = lines[usize::try_from(ii).unwrap_or_default()];
            if ii == line {
                out.extend(js(&format!("{number}> ")));
                out.extend_from_slice(source);
                out.extend(js("\n"));
                out.extend(js(&padding));
                out.extend(js("  "));
                out.extend(std::iter::repeat_n(
                    u16::from(b' '),
                    usize::try_from(col).unwrap_or_default(),
                ));
                out.extend(js("^\n"));
            } else {
                out.extend(js(&format!("{number}: ")));
                out.extend_from_slice(source);
                out.extend(js("\n"));
            }
        }
    }
    out.extend(js("\n"));
    out
}

/// `/duplicate|redefine|already (?:defined|exists)/iu.test(message)`.
fn mentions_duplicate(message: &[u16]) -> bool {
    // Under `/iu`, U+017F (long s) is the only non-ASCII character that folds onto a letter of these words.
    let folded: Vec<u16> = message
        .iter()
        .map(|unit| match *unit {
            0x017F => u16::from(b's'),
            unit => u8::try_from(unit).map_or(unit, |byte| u16::from(byte.to_ascii_lowercase())),
        })
        .collect();
    ["duplicate", "redefine", "already defined", "already exists"]
        .iter()
        .any(|needle| {
            let needle = js(needle);
            folded.windows(needle.len()).any(|window| window == needle)
        })
}

fn is_space(unit: u16) -> bool {
    char::from_u32(u32::from(unit)).is_some_and(erden_package_format::js::is_js_space)
}

/// `line.search(/\S/u)`.
fn first_non_space(line: &[u16]) -> Option<usize> {
    line.iter().position(|unit| !is_space(*unit))
}

/// `line.trim()`.
fn trim(line: &[u16]) -> &[u16] {
    let Some(start) = first_non_space(line) else {
        return &[];
    };
    let end = line
        .iter()
        .rposition(|unit| !is_space(*unit))
        .unwrap_or(start);
    &line[start..=end]
}

fn starts_with(text: &[u16], prefix: &str) -> bool {
    text.starts_with(&js(prefix))
}

/// `findUnquotedEquals(line)`.
fn find_unquoted_equals(line: &[u16]) -> Option<usize> {
    let double = u16::from(b'"');
    let mut quote: Option<u16> = None;
    let mut escaped = false;
    for (index, unit) in line.iter().enumerate() {
        if quote == Some(double) && escaped {
            escaped = false;
            continue;
        }
        if quote == Some(double) && *unit == u16::from(b'\\') {
            escaped = true;
            continue;
        }
        if let Some(open) = quote {
            if *unit == open {
                quote = None;
            }
            continue;
        }
        if *unit == double || *unit == u16::from(b'\'') {
            quote = Some(*unit);
        } else if *unit == u16::from(b'=') {
            return Some(index);
        } else if *unit == u16::from(b'#') {
            return None;
        }
    }
    None
}

/// `parseTomlDottedKey(input)`.
fn parse_dotted_key(input: &[u16]) -> Option<Vec<JsStr>> {
    let is_blank = |unit: Option<&u16>| matches!(unit, Some(0x20 | 0x09));
    let double = u16::from(b'"');
    let mut segments = Vec::new();
    let mut index = 0;
    while index < input.len() {
        while is_blank(input.get(index)) {
            index += 1;
        }
        let Some(character) = input.get(index).copied() else {
            break;
        };
        let mut segment = Vec::new();
        if character == double || character == u16::from(b'\'') {
            let quote = character;
            index += 1;
            let mut escaped = false;
            while index < input.len() {
                let next = input[index];
                if quote == double && escaped {
                    segment.push(next);
                    escaped = false;
                } else if quote == double && next == u16::from(b'\\') {
                    escaped = true;
                } else if next == quote {
                    index += 1;
                    break;
                } else {
                    segment.push(next);
                }
                index += 1;
            }
        } else {
            let length = input[index..]
                .iter()
                .take_while(|unit| {
                    u8::try_from(**unit).is_ok_and(|byte| {
                        byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-'
                    })
                })
                .count();
            if length == 0 {
                return None;
            }
            segment = input[index..index + length].to_vec();
            index += length;
        }
        segments.push(segment);
        while is_blank(input.get(index)) {
            index += 1;
        }
        if index >= input.len() {
            break;
        }
        if input[index] != u16::from(b'.') {
            return None;
        }
        index += 1;
    }
    (!segments.is_empty()).then_some(segments)
}

fn key_path(segments: &[JsStr]) -> ManifestPath {
    segments
        .iter()
        .map(|segment| PathSegment::Key(segment.clone()))
        .collect()
}

/// `tomlLocations(filePath, text)`.
fn toml_locations(file_path: &str, text: &[u16]) -> Locations {
    let mut locations = Locations::new();
    locations.insert(Vec::new(), location_at_offset(file_path, text, 0));
    let mut table_path: Vec<JsStr> = Vec::new();
    let mut offset = 0;
    let pieces: Vec<&[u16]> = text.split(|unit| *unit == 10).collect();
    let last = pieces.len() - 1;
    for (number, piece) in pieces.into_iter().enumerate() {
        // `split(/\r?\n/u)`: a CR right before an LF belongs to the separator.
        let line = match piece.split_last() {
            Some((13, rest)) if number < last => rest,
            _ => piece,
        };
        if let Some(first) = first_non_space(line) {
            let trimmed = trim(line);
            if starts_with(trimmed, "[") && !starts_with(trimmed, "[[") {
                let close = trimmed.iter().position(|unit| *unit == u16::from(b']'));
                let parsed = match close {
                    Some(close) if close > 1 => parse_dotted_key(&trimmed[1..close]),
                    _ => None,
                };
                if let Some(parsed) = parsed {
                    table_path = parsed;
                    locations.insert(
                        key_path(&table_path),
                        location_at_offset(file_path, text, offset + first + 1),
                    );
                }
            } else if !starts_with(trimmed, "#")
                && let Some(equals) = find_unquoted_equals(line)
                && let Some(parsed) = parse_dotted_key(trim(&line[..equals]))
            {
                let mut path = table_path.clone();
                path.extend(parsed);
                locations.insert(
                    key_path(&path),
                    location_at_offset(file_path, text, offset + first),
                );
            }
        }
        offset += line.len() + 1;
    }
    locations
}

/// `tomlDuplicateKeyLocation(filePath, text, zeroBasedLine)`.
fn duplicate_key_location(file_path: &str, text: &[u16], line: i64) -> Option<SourceLocation> {
    let line = usize::try_from(line).ok()?;
    let mut line_start = 0;
    for _ in 0..line {
        let newline = text[line_start..].iter().position(|unit| *unit == 10)?;
        line_start += newline + 1;
    }
    let end = text[line_start..]
        .iter()
        .position(|unit| *unit == 10)
        .map_or(text.len(), |newline| line_start + newline);
    let mut line_text = &text[line_start..end];
    if let Some((13, rest)) = line_text.split_last() {
        line_text = rest;
    }
    let first = first_non_space(line_text)?;
    let trimmed = &line_text[first..];
    let key_offset = if starts_with(trimmed, "[[") {
        first + 2
    } else if starts_with(trimmed, "[") {
        first + 1
    } else {
        first
    };
    Some(location_at_offset(file_path, text, line_start + key_offset))
}

/// parsers.ts `tomlSyntax(filePath, text)`.
pub fn toml_syntax(file_path: &str, text: &[u16]) -> Result<ParsedSyntax, ManifestTextError> {
    let locations = toml_locations(file_path, text);
    let failure = match parse_toml(text) {
        Ok(Some(value)) => return Ok(ParsedSyntax { value, locations }),
        // The RangeError is thrown inside `tomlSyntax`'s `try`, so it becomes a syntax diagnostic.
        Ok(None) => Fail::Bare("Maximum call stack size exceeded".to_owned()),
        Err(failure) => failure,
    };
    let (message, position) = match failure {
        Fail::Positioned {
            message,
            line,
            col,
            pos,
        } => (
            pretty_message(&message, line, col, pos, text),
            Some((line, col, pos)),
        ),
        Fail::Bare(message) => (js(&message), None),
    };
    let duplicate = mentions_duplicate(&message);
    let offset = position.map_or(0, |(_, _, pos)| usize::try_from(pos).unwrap_or_default());
    let parsed_location = location_at_offset(file_path, text, offset);
    let parser_location = match position {
        Some((line, col, _)) => SourceLocation {
            line: usize::try_from(line + 1).unwrap_or_default(),
            column: usize::try_from(col + 1).unwrap_or_default(),
            ..parsed_location
        },
        None => parsed_location,
    };
    let location = match position {
        Some((line, _, _)) if duplicate => {
            duplicate_key_location(file_path, text, line).unwrap_or(parser_location)
        }
        _ => parser_location,
    };
    Err(ManifestParseError::new(vec![ManifestDiagnostic::new(
        if duplicate {
            DiagnosticCode::DuplicateKey
        } else {
            DiagnosticCode::Syntax
        },
        lossy(&message),
        Vec::new(),
        location,
    )])
    .into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn integers_follow_number_and_bigint() {
        assert_eq!(integer("12"), IntVal::Number(12.0));
        assert_eq!(integer("-0"), IntVal::Number(0.0));
        assert_eq!(integer("0x1F"), IntVal::Number(31.0));
        assert_eq!(
            integer("+99999999999999999999"),
            IntVal::Big(7_766_279_631_452_241_919)
        );
        assert_eq!(integer("0x1FFFFFFFFFFFFFFFF"), IntVal::Big(-1));
        assert_eq!(
            integer("9007199254740992"),
            IntVal::Big(9_007_199_254_740_992)
        );
        assert_eq!(integer("+"), IntVal::Nan);
        assert_eq!(integer("0b"), IntVal::Nan);
    }
}
