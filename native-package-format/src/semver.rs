// Ported code: a port of node-semver 7.8.5 (the `semver` package, https://github.com/npm/node-semver),
// Copyright (c) Isaac Z. Schlueter and Contributors, under the ISC License. The license text is in
// native-cli/qualification/ported/semver@7.8.5/LICENSE (PORTED.json).
//! The parts of node-semver 7.8.5 (ISC) that Erden calls with `loose: false` and no `includePrerelease`: `valid`,
//! `parse`, `compare`, `validRange` and `satisfies`. The regular expressions are built from the same token sources
//! and "safe" bounded quantifiers as `internal/re.js`, translated to Rust syntax (`\s` is JavaScript's white space,
//! `\d` is ASCII), and every string step of `classes/range.js` is kept, including JavaScript number formatting.

use std::cmp::Ordering;
use std::collections::HashMap;
use std::sync::LazyLock;

use regex::{Captures, Regex, RegexBuilder};

use crate::js;

const MAX_LENGTH: usize = 256;
const MAX_SAFE_INTEGER: f64 = 9_007_199_254_740_991.0;
const MAX_SAFE_BUILD_LENGTH: usize = MAX_LENGTH - 6;
const LETTERDASHNUMBER: &str = "[a-zA-Z0-9-]";

struct Sources {
    src: HashMap<&'static str, String>,
}

impl Sources {
    fn get(&self, name: &str) -> &str {
        &self.src[name]
    }
}

/// `makeSafeRegex`.
fn make_safe(value: &str) -> String {
    let mut value = value.to_owned();
    for (token, max) in [
        (r"\s", 1),
        (r"\d", MAX_LENGTH),
        (LETTERDASHNUMBER, MAX_SAFE_BUILD_LENGTH),
    ] {
        value = value
            .split(&format!("{token}*"))
            .collect::<Vec<_>>()
            .join(&format!("{token}{{0,{max}}}"))
            .split(&format!("{token}+"))
            .collect::<Vec<_>>()
            .join(&format!("{token}{{1,{max}}}"));
    }
    value
}

/// JavaScript regex source to Rust regex source: `\s` and `\d` keep their JavaScript meaning.
fn to_rust(source: &str) -> String {
    source
        .replace(r"\s", &format!("[{}]", js::JS_SPACE_CLASS))
        .replace(r"\d", "[0-9]")
}

fn build(source: &str) -> Regex {
    RegexBuilder::new(&to_rust(source))
        .size_limit(1 << 28)
        .dfa_size_limit(1 << 26)
        .build()
        .expect("node-semver token regex")
}

static SOURCES: LazyLock<Sources> = LazyLock::new(|| {
    let mut s = Sources {
        src: HashMap::new(),
    };
    let mut put = |name: &'static str, value: String| {
        s.src.insert(name, value);
    };
    put("NUMERICIDENTIFIER", r"0|[1-9]\d*".to_owned());
    put(
        "NONNUMERICIDENTIFIER",
        format!(r"\d*[a-zA-Z-]{LETTERDASHNUMBER}*"),
    );
    let s1 = s.src.clone();
    let numeric = &s1["NUMERICIDENTIFIER"];
    let nonnumeric = &s1["NONNUMERICIDENTIFIER"];
    let mut put = |name: &'static str, value: String| {
        s.src.insert(name, value);
    };
    put(
        "MAINVERSION",
        format!(r"({numeric})\.({numeric})\.({numeric})"),
    );
    let prerelease_identifier = format!("(?:{nonnumeric}|{numeric})");
    put("PRERELEASEIDENTIFIER", prerelease_identifier.clone());
    let prerelease = format!(r"(?:-({prerelease_identifier}(?:\.{prerelease_identifier})*))");
    put("PRERELEASE", prerelease.clone());
    let build_identifier = format!("{LETTERDASHNUMBER}+");
    let build = format!(r"(?:\+({build_identifier}(?:\.{build_identifier})*))");
    put("BUILD", build.clone());
    let mainversion = format!(r"({numeric})\.({numeric})\.({numeric})");
    let fullplain = format!("v?{mainversion}{prerelease}?{build}?");
    put("FULLPLAIN", fullplain.clone());
    put("FULL", format!("^{fullplain}$"));
    // LOOSEPLAIN is part of COMPARATORTRIM even in strict mode.
    let numeric_loose = r"\d+".to_owned();
    let mainversion_loose = format!(r"({numeric_loose})\.({numeric_loose})\.({numeric_loose})");
    let prerelease_identifier_loose = format!("(?:{nonnumeric}|{numeric_loose})");
    let prerelease_loose =
        format!(r"(?:-?({prerelease_identifier_loose}(?:\.{prerelease_identifier_loose})*))");
    let looseplain = format!(r"[v=\s]*{mainversion_loose}{prerelease_loose}?{build}?");
    put("LOOSEPLAIN", looseplain.clone());
    let gtlt = "((?:<|>)?=?)".to_owned();
    put("GTLT", gtlt.clone());
    let xrange_identifier = format!(r"{numeric}|x|X|\*");
    let xrangeplain = format!(
        r"[v=\s]*({xrange_identifier})(?:\.({xrange_identifier})(?:\.({xrange_identifier})(?:{prerelease})?{build}?)?)?"
    );
    put("XRANGEPLAIN", xrangeplain.clone());
    put("XRANGE", format!(r"^{gtlt}\s*{xrangeplain}$"));
    let lonetilde = "(?:~>?)".to_owned();
    put("TILDETRIM", format!(r"(\s*){lonetilde}\s+"));
    put("TILDE", format!("^{lonetilde}{xrangeplain}$"));
    let lonecaret = r"(?:\^)".to_owned();
    put("CARETTRIM", format!(r"(\s*){lonecaret}\s+"));
    put("CARET", format!("^{lonecaret}{xrangeplain}$"));
    put("COMPARATOR", format!(r"^{gtlt}\s*({fullplain})$|^$"));
    put(
        "COMPARATORTRIM",
        format!(r"(\s*){gtlt}\s*({looseplain}|{xrangeplain})"),
    );
    put(
        "HYPHENRANGE",
        format!(r"^\s*({xrangeplain})\s+-\s+({xrangeplain})\s*$"),
    );
    put("STAR", r"(<|>)?=?\s*\*".to_owned());
    put("GTE0", r"^\s*>=\s*0\.0\.0\s*$".to_owned());
    s
});

struct Res {
    full: Regex,
    xrange: Regex,
    tildetrim: Regex,
    tilde: Regex,
    carettrim: Regex,
    caret: Regex,
    comparator: Regex,
    comparatortrim: Regex,
    hyphenrange: Regex,
    star: Regex,
    gte0: Regex,
    /// `BUILDSTRIPRE`: the unbounded `src[t.BUILD]`, global.
    buildstrip: Regex,
    /// `re[t.BUILD]` (safe), first match only.
    build_safe: Regex,
}

static RE: LazyLock<Res> = LazyLock::new(|| {
    let safe = |name: &str| build(&make_safe(SOURCES.get(name)));
    Res {
        full: safe("FULL"),
        xrange: safe("XRANGE"),
        tildetrim: safe("TILDETRIM"),
        tilde: safe("TILDE"),
        carettrim: safe("CARETTRIM"),
        caret: safe("CARET"),
        comparator: safe("COMPARATOR"),
        comparatortrim: safe("COMPARATORTRIM"),
        hyphenrange: safe("HYPHENRANGE"),
        star: safe("STAR"),
        gte0: safe("GTE0"),
        buildstrip: build(SOURCES.get("BUILD")),
        build_safe: safe("BUILD"),
    }
});

static NUMERIC: LazyLock<Regex> = LazyLock::new(|| Regex::new("^[0-9]+$").expect("numeric"));

/// A prerelease identifier: node-semver keeps numeric ones below `MAX_SAFE_INTEGER` as numbers.
#[derive(Clone, Debug)]
enum Identifier {
    Number(f64),
    Text(String),
}

impl Identifier {
    fn text(&self) -> String {
        match self {
            Identifier::Number(value) => js::number_to_string(*value),
            Identifier::Text(value) => value.clone(),
        }
    }

    fn strict_eq(&self, other: &Identifier) -> bool {
        match (self, other) {
            (Identifier::Number(a), Identifier::Number(b)) => a == b,
            (Identifier::Text(a), Identifier::Text(b)) => a == b,
            _ => false,
        }
    }
}

/// `compareIdentifiers`.
fn compare_identifiers(a: &Identifier, b: &Identifier) -> Ordering {
    if let (Identifier::Number(x), Identifier::Number(y)) = (a, b) {
        return x.partial_cmp(y).unwrap_or(Ordering::Greater);
    }
    let (a_text, b_text) = (a.text(), b.text());
    let anum = NUMERIC.is_match(&a_text);
    let bnum = NUMERIC.is_match(&b_text);
    if anum && bnum {
        let (x, y) = (js::digits_to_number(&a_text), js::digits_to_number(&b_text));
        return if x == y {
            Ordering::Equal
        } else if x < y {
            Ordering::Less
        } else {
            Ordering::Greater
        };
    }
    if a_text == b_text {
        Ordering::Equal
    } else if anum && !bnum {
        Ordering::Less
    } else if bnum && !anum {
        Ordering::Greater
    } else if utf16_less(&a_text, &b_text) {
        Ordering::Less
    } else {
        Ordering::Greater
    }
}

fn utf16_less(a: &str, b: &str) -> bool {
    a.encode_utf16().lt(b.encode_utf16())
}

/// A parsed `SemVer` (strict).
#[derive(Clone, Debug)]
pub struct SemVer {
    major: f64,
    minor: f64,
    patch: f64,
    prerelease: Vec<Identifier>,
    version: String,
}

impl SemVer {
    /// `new SemVer(version)`; `None` where node-semver throws.
    pub fn parse(version: &str) -> Option<SemVer> {
        if js::utf16_len(version) > MAX_LENGTH {
            return None;
        }
        let captures = RE.full.captures(js::trim(version))?;
        let component =
            |index: usize| js::digits_to_number(captures.get(index).map_or("", |m| m.as_str()));
        let (major, minor, patch) = (component(1), component(2), component(3));
        for value in [major, minor, patch] {
            if value > MAX_SAFE_INTEGER || value < 0.0 {
                return None;
            }
        }
        let prerelease = match captures.get(4).map(|m| m.as_str()) {
            None | Some("") => Vec::new(),
            Some(text) => text
                .split('.')
                .map(|id| {
                    if NUMERIC.is_match(id) {
                        let number = js::digits_to_number(id);
                        if (0.0..MAX_SAFE_INTEGER).contains(&number) {
                            return Identifier::Number(number);
                        }
                    }
                    Identifier::Text(id.to_owned())
                })
                .collect(),
        };
        let mut version = format!(
            "{}.{}.{}",
            js::number_to_string(major),
            js::number_to_string(minor),
            js::number_to_string(patch)
        );
        if !prerelease.is_empty() {
            version.push('-');
            version.push_str(
                &prerelease
                    .iter()
                    .map(Identifier::text)
                    .collect::<Vec<_>>()
                    .join("."),
            );
        }
        Some(SemVer {
            major,
            minor,
            patch,
            prerelease,
            version,
        })
    }

    pub fn version(&self) -> &str {
        &self.version
    }

    fn compare_main(&self, other: &SemVer) -> Ordering {
        for (a, b) in [
            (self.major, other.major),
            (self.minor, other.minor),
            (self.patch, other.patch),
        ] {
            if a < b {
                return Ordering::Less;
            }
            if a > b {
                return Ordering::Greater;
            }
        }
        Ordering::Equal
    }

    fn compare_pre(&self, other: &SemVer) -> Ordering {
        match (self.prerelease.is_empty(), other.prerelease.is_empty()) {
            (false, true) => return Ordering::Less,
            (true, false) => return Ordering::Greater,
            (true, true) => return Ordering::Equal,
            (false, false) => {}
        }
        let mut index = 0;
        loop {
            match (self.prerelease.get(index), other.prerelease.get(index)) {
                (None, None) => return Ordering::Equal,
                (Some(_), None) => return Ordering::Greater,
                (None, Some(_)) => return Ordering::Less,
                (Some(a), Some(b)) => {
                    if !a.strict_eq(b) {
                        return compare_identifiers(a, b);
                    }
                }
            }
            index += 1;
        }
    }

    /// `SemVer.prototype.compare`.
    pub fn compare(&self, other: &SemVer) -> Ordering {
        if other.version == self.version {
            return Ordering::Equal;
        }
        match self.compare_main(other) {
            Ordering::Equal => self.compare_pre(other),
            order => order,
        }
    }
}

/// `semver.valid(version)`.
pub fn valid(version: &str) -> Option<String> {
    SemVer::parse(version).map(|v| v.version)
}

/// `semver.compare(a, b)`; `None` where node-semver throws.
pub fn compare(a: &str, b: &str) -> Option<Ordering> {
    Some(SemVer::parse(a)?.compare(&SemVer::parse(b)?))
}

#[derive(Clone, Debug)]
struct Comparator {
    operator: String,
    /// `None` is `Comparator.ANY`.
    semver: Option<SemVer>,
    value: String,
}

impl Comparator {
    fn parse(comp: &str) -> Option<Comparator> {
        let comp = js::split_whitespace(js::trim(comp)).join(" ");
        let captures = RE.comparator.captures(&comp)?;
        let mut operator = captures.get(1).map_or("", |m| m.as_str()).to_owned();
        if operator == "=" {
            operator.clear();
        }
        let semver = match captures.get(2).map(|m| m.as_str()) {
            None | Some("") => None,
            Some(text) => Some(SemVer::parse(text)?),
        };
        let value = match &semver {
            None => String::new(),
            Some(v) => format!("{operator}{}", v.version),
        };
        Some(Comparator {
            operator,
            semver,
            value,
        })
    }

    fn test(&self, version: &SemVer) -> bool {
        let Some(semver) = &self.semver else {
            return true;
        };
        let order = version.compare(semver);
        match self.operator.as_str() {
            "" => order == Ordering::Equal,
            ">" => order == Ordering::Greater,
            ">=" => order != Ordering::Less,
            "<" => order == Ordering::Less,
            "<=" => order != Ordering::Greater,
            _ => false,
        }
    }

    fn is_null_set(&self) -> bool {
        self.value == "<0.0.0-0"
    }

    fn is_any(&self) -> bool {
        self.value.is_empty()
    }
}

/// A parsed `Range`.
#[derive(Clone, Debug)]
pub struct Range {
    set: Vec<Vec<Comparator>>,
}

fn group<'a>(captures: &'a Captures<'_>, index: usize) -> Option<&'a str> {
    captures.get(index).map(|m| m.as_str())
}

/// `isX`.
fn is_x(id: Option<&str>) -> bool {
    match id {
        None | Some("") => true,
        Some(id) => id.to_lowercase() == "x" || id == "*",
    }
}

fn plus_one(digits: &str) -> String {
    js::number_to_string(js::digits_to_number(digits) + 1.0)
}

/// `String.prototype.replace` with a non-global regex: the first match only.
fn replace_first(
    haystack: &str,
    regex: &Regex,
    replace: impl FnOnce(&Captures<'_>) -> String,
) -> String {
    match regex.captures(haystack) {
        None => haystack.to_owned(),
        Some(captures) => {
            let whole = captures.get(0).expect("match");
            format!(
                "{}{}{}",
                &haystack[..whole.start()],
                replace(&captures),
                &haystack[whole.end()..]
            )
        }
    }
}

fn replace_caret(comp: &str) -> String {
    replace_first(comp, &RE.caret, |c| {
        let (major, minor, patch, pr) = (group(c, 1), group(c, 2), group(c, 3), group(c, 4));
        let m_ = major.unwrap_or("");
        let mi = minor.unwrap_or("");
        let p_ = patch.unwrap_or("");
        if is_x(major) {
            String::new()
        } else if is_x(minor) {
            format!(">={m_}.0.0 <{}.0.0-0", plus_one(m_))
        } else if is_x(patch) {
            if m_ == "0" {
                format!(">={m_}.{mi}.0 <{m_}.{}.0-0", plus_one(mi))
            } else {
                format!(">={m_}.{mi}.0 <{}.0.0-0", plus_one(m_))
            }
        } else if let Some(pr) = pr.filter(|pr| !pr.is_empty()) {
            if m_ == "0" {
                if mi == "0" {
                    format!(">={m_}.{mi}.{p_}-{pr} <{m_}.{mi}.{}-0", plus_one(p_))
                } else {
                    format!(">={m_}.{mi}.{p_}-{pr} <{m_}.{}.0-0", plus_one(mi))
                }
            } else {
                format!(">={m_}.{mi}.{p_}-{pr} <{}.0.0-0", plus_one(m_))
            }
        } else if m_ == "0" {
            if mi == "0" {
                format!(">={m_}.{mi}.{p_} <{m_}.{mi}.{}-0", plus_one(p_))
            } else {
                format!(">={m_}.{mi}.{p_} <{m_}.{}.0-0", plus_one(mi))
            }
        } else {
            format!(">={m_}.{mi}.{p_} <{}.0.0-0", plus_one(m_))
        }
    })
}

fn replace_tilde(comp: &str) -> String {
    replace_first(comp, &RE.tilde, |c| {
        let (major, minor, patch, pr) = (group(c, 1), group(c, 2), group(c, 3), group(c, 4));
        let m_ = major.unwrap_or("");
        let mi = minor.unwrap_or("");
        let p_ = patch.unwrap_or("");
        if is_x(major) {
            String::new()
        } else if is_x(minor) {
            format!(">={m_}.0.0 <{}.0.0-0", plus_one(m_))
        } else if is_x(patch) {
            format!(">={m_}.{mi}.0 <{m_}.{}.0-0", plus_one(mi))
        } else if let Some(pr) = pr.filter(|pr| !pr.is_empty()) {
            format!(">={m_}.{mi}.{p_}-{pr} <{m_}.{}.0-0", plus_one(mi))
        } else {
            format!(">={m_}.{mi}.{p_} <{m_}.{}.0-0", plus_one(mi))
        }
    })
}

fn replace_xrange(comp: &str) -> String {
    let comp = js::trim(comp);
    replace_first(comp, &RE.xrange, |c| {
        let whole = c.get(0).expect("match").as_str().to_owned();
        let mut gtlt = group(c, 1).unwrap_or("").to_owned();
        let (major, minor, patch) = (group(c, 2), group(c, 3), group(c, 4));
        if (is_x(major) && !is_x(minor))
            || (is_x(minor) && patch.is_some_and(|p| !p.is_empty()) && !is_x(patch))
        {
            return comp.to_owned();
        }
        let x_major = is_x(major);
        let x_minor = x_major || is_x(minor);
        let x_patch = x_minor || is_x(patch);
        let any_x = x_patch;
        if gtlt == "=" && any_x {
            gtlt.clear();
        }
        let mut pr = "";
        if x_major {
            if gtlt == ">" || gtlt == "<" {
                "<0.0.0-0".to_owned()
            } else {
                "*".to_owned()
            }
        } else if !gtlt.is_empty() && any_x {
            let mut m_ = major.unwrap_or("").to_owned();
            let mut mi = if x_minor {
                "0".to_owned()
            } else {
                minor.unwrap_or("").to_owned()
            };
            let mut p_ = "0".to_owned();
            if gtlt == ">" {
                gtlt = ">=".to_owned();
                if x_minor {
                    m_ = plus_one(&m_);
                    mi = "0".to_owned();
                    p_ = "0".to_owned();
                } else {
                    mi = plus_one(&mi);
                    p_ = "0".to_owned();
                }
            } else if gtlt == "<=" {
                gtlt = "<".to_owned();
                if x_minor {
                    m_ = plus_one(&m_);
                } else {
                    mi = plus_one(&mi);
                }
            }
            if gtlt == "<" {
                pr = "-0";
            }
            format!("{gtlt}{m_}.{mi}.{p_}{pr}")
        } else if x_minor {
            let m_ = major.unwrap_or("");
            format!(">={m_}.0.0{pr} <{}.0.0-0", plus_one(m_))
        } else if x_patch {
            let (m_, mi) = (major.unwrap_or(""), minor.unwrap_or(""));
            format!(">={m_}.{mi}.0{pr} <{m_}.{}.0-0", plus_one(mi))
        } else {
            whole
        }
    })
}

fn map_words(comp: &str, trim_first: bool, each: impl Fn(&str) -> String) -> String {
    let source = if trim_first { js::trim(comp) } else { comp };
    js::split_whitespace(source)
        .into_iter()
        .map(each)
        .collect::<Vec<_>>()
        .join(" ")
}

/// `parseComparator`.
fn parse_comparator(comp: &str) -> String {
    let comp = replace_first(comp, &RE.build_safe, |_| String::new());
    let comp = map_words(&comp, true, replace_caret);
    let comp = map_words(&comp, true, replace_tilde);
    let comp = map_words(&comp, false, replace_xrange);
    replace_first(js::trim(&comp), &RE.star, |_| String::new())
}

/// `hyphenReplace(false)`.
fn hyphen_replace(c: &Captures<'_>) -> String {
    let from_whole = group(c, 1).unwrap_or("");
    let (f_major, f_minor, f_patch) = (group(c, 2), group(c, 3), group(c, 4));
    let to_whole = group(c, 7).unwrap_or("");
    let (t_major, t_minor, t_patch, t_pr) = (group(c, 8), group(c, 9), group(c, 10), group(c, 11));
    let from = if is_x(f_major) {
        String::new()
    } else if is_x(f_minor) {
        format!(">={}.0.0", f_major.unwrap_or(""))
    } else if is_x(f_patch) {
        format!(">={}.{}.0", f_major.unwrap_or(""), f_minor.unwrap_or(""))
    } else {
        // With or without a prerelease, `>=${from}` (includePrerelease is off).
        format!(">={from_whole}")
    };
    let to = if is_x(t_major) {
        String::new()
    } else if is_x(t_minor) {
        format!("<{}.0.0-0", plus_one(t_major.unwrap_or("")))
    } else if is_x(t_patch) {
        format!(
            "<{}.{}.0-0",
            t_major.unwrap_or(""),
            plus_one(t_minor.unwrap_or(""))
        )
    } else if let Some(pr) = t_pr.filter(|p| !p.is_empty()) {
        format!(
            "<={}.{}.{}-{pr}",
            t_major.unwrap_or(""),
            t_minor.unwrap_or(""),
            t_patch.unwrap_or("")
        )
    } else {
        format!("<={to_whole}")
    };
    js::trim(&format!("{from} {to}")).to_owned()
}

/// `Range.prototype.parseRange`; `None` where a comparator throws.
fn parse_range(range: &str) -> Option<Vec<Comparator>> {
    let range = RE.buildstrip.replace_all(range, "").into_owned();
    let range = replace_first(&range, &RE.hyphenrange, hyphen_replace);
    let range = RE.comparatortrim.replace_all(&range, "$1$2$3").into_owned();
    let range = RE.tildetrim.replace_all(&range, "${1}~").into_owned();
    let range = RE.carettrim.replace_all(&range, "${1}^").into_owned();
    let joined = range
        .split(' ')
        .map(parse_comparator)
        .collect::<Vec<_>>()
        .join(" ");
    let range_list: Vec<String> = js::split_whitespace(&joined)
        .into_iter()
        .map(|comp| replace_first(js::trim(comp), &RE.gte0, |_| String::new()))
        .collect();
    let mut comparators = Vec::new();
    for comp in &range_list {
        comparators.push(Comparator::parse(comp)?);
    }
    // `rangeMap`: insertion order of first keys, last value wins.
    let mut order: Vec<String> = Vec::new();
    let mut map: HashMap<String, Comparator> = HashMap::new();
    for comp in comparators {
        if comp.is_null_set() {
            return Some(vec![comp]);
        }
        if !map.contains_key(&comp.value) {
            order.push(comp.value.clone());
        }
        map.insert(comp.value.clone(), comp);
    }
    if map.len() > 1 && map.contains_key("") {
        map.remove("");
        order.retain(|value| !value.is_empty());
    }
    Some(
        order
            .into_iter()
            .map(|value| map.remove(&value).expect("range map"))
            .collect(),
    )
}

impl Range {
    /// `new Range(range)`; `None` where node-semver throws.
    pub fn parse(range: &str) -> Option<Range> {
        let raw = js::split_whitespace(js::trim(range)).join(" ");
        let mut set = Vec::new();
        for part in raw.split("||") {
            let comparators = parse_range(js::trim(part))?;
            if !comparators.is_empty() {
                set.push(comparators);
            }
        }
        if set.is_empty() {
            return None;
        }
        if set.len() > 1 {
            let first = set[0].clone();
            set.retain(|c| !c[0].is_null_set());
            if set.is_empty() {
                set = vec![first];
            } else if set.len() > 1
                && let Some(any) = set.iter().find(|c| c.len() == 1 && c[0].is_any()).cloned()
            {
                set = vec![any];
            }
        }
        Some(Range { set })
    }

    /// `Range.prototype.test`.
    pub fn test(&self, version: &str) -> bool {
        if version.is_empty() {
            return false;
        }
        let Some(version) = SemVer::parse(version) else {
            return false;
        };
        self.set.iter().any(|set| test_set(set, &version))
    }
}

fn test_set(set: &[Comparator], version: &SemVer) -> bool {
    if !set.iter().all(|comparator| comparator.test(version)) {
        return false;
    }
    if !version.prerelease.is_empty() {
        for comparator in set {
            let Some(allowed) = &comparator.semver else {
                continue;
            };
            if !allowed.prerelease.is_empty()
                && allowed.major == version.major
                && allowed.minor == version.minor
                && allowed.patch == version.patch
            {
                return true;
            }
        }
        return false;
    }
    true
}

/// `semver.validRange(range) !== null`.
pub fn valid_range(range: &str) -> bool {
    Range::parse(range).is_some()
}

/// `semver.satisfies(version, range)`.
pub fn satisfies(version: &str, range: &str) -> bool {
    Range::parse(range).is_some_and(|range| range.test(version))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn basics() {
        assert_eq!(valid("1.2.3").as_deref(), Some("1.2.3"));
        assert_eq!(valid(" v1.2.3-beta.01 "), None);
        assert!(satisfies("1.2.3", "^1.0.0"));
        assert!(!satisfies("2.0.0", "^1.0.0"));
        assert!(!satisfies("1.2.3-beta", "*"));
        assert!(satisfies("1.2.3-beta.2", ">=1.2.3-beta.1 <2"));
        assert!(satisfies("1.5.0", "1.2 - 1.6"));
        assert!(valid_range(">= 1.2.3 || ~1.4"));
        assert!(!valid_range("not a range"));
    }
}
