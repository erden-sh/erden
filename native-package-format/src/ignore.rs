//! `ignore.ts`: the package ignore policy (`.erdenignore` over `.gitignore`, one file) and git's per-file rules.
//! A port of packages/package-format/src/ignore.ts, Erden's own TypeScript, which implements the rules from git's
//! documentation (gitignore(5)): no code from git is in either.
//!
//! The TypeScript builds JavaScript regular expressions with the `u` flag. Here every literal code point is written
//! as `\x{…}`, JavaScript's `.` keeps its meaning (no line terminators), and bracket expressions are parsed as
//! JavaScript parses a `u`-mode class, so both match the same paths.

use regex::Regex;

use crate::contract::REFERENCE_EXTRACTION_LIMITS;
use crate::error::{ErrorCode, FixtureError};
use crate::js;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IgnoreFilename {
    ErdenIgnore,
    GitIgnore,
}

impl IgnoreFilename {
    pub fn as_str(self) -> &'static str {
        match self {
            IgnoreFilename::ErdenIgnore => ".erdenignore",
            IgnoreFilename::GitIgnore => ".gitignore",
        }
    }
}

struct IgnoreRule {
    negative: bool,
    regex: Regex,
}

fn literal(character: char) -> String {
    format!("\\x{{{:X}}}", character as u32)
}

/// `globToRegexSource` of the package policy.
fn glob_to_regex_source(glob: &str) -> String {
    let chars: Vec<char> = glob.chars().collect();
    let mut source = String::new();
    let mut index = 0;
    while index < chars.len() {
        let character = chars[index];
        if character == '*' {
            if chars.get(index + 1) == Some(&'*') {
                index += 1;
                if chars.get(index + 1) == Some(&'/') {
                    index += 1;
                    source.push_str(&format!("(?:{}*/)?", js::JS_DOT));
                } else {
                    source.push_str(&format!("{}*", js::JS_DOT));
                }
            } else {
                source.push_str("[^/]*");
            }
        } else if character == '?' {
            source.push_str("[^/]");
        } else {
            source.push_str(&literal(character));
        }
        index += 1;
    }
    source
}

/// `decodeIgnoreText`: strict UTF-8, no BOM, at most the V1 entry size.
fn decode_ignore_text(bytes: &[u8]) -> Result<&str, FixtureError> {
    if bytes.len() as u64 > REFERENCE_EXTRACTION_LIMITS.max_entry_bytes {
        return Err(FixtureError::new(
            ErrorCode::LimitEntrySize,
            "Ignore file exceeds the V1 entry-size limit",
        ));
    }
    let text = std::str::from_utf8(bytes)
        .map_err(|_| FixtureError::new(ErrorCode::InvalidUtf8, "Ignore file is not valid UTF-8"))?;
    if text.starts_with('\u{FEFF}') {
        return Err(FixtureError::new(
            ErrorCode::InvalidUtf8,
            "Ignore file must not contain a UTF-8 BOM",
        ));
    }
    Ok(text)
}

/// `rawLine.replace(/(?<!\\) +$/u, '')`: drop the trailing spaces, except one escaped by a backslash.
fn strip_trailing_spaces(line: &str) -> &str {
    let trimmed = line.trim_end_matches(' ');
    let run_start = trimmed.len();
    if run_start == line.len() {
        return line;
    }
    if trimmed.ends_with('\\') {
        // The first space is escaped; the match starts at the second one.
        &line[..run_start + 1]
    } else {
        trimmed
    }
}

fn lines(text: &str) -> impl Iterator<Item = String> + '_ {
    let joined = text.replace("\r\n", "\n");
    joined
        .split('\n')
        .map(str::to_owned)
        .collect::<Vec<_>>()
        .into_iter()
}

fn compile(source: &str) -> Result<Regex, IgnoreRegexError> {
    // JavaScript compiles a pattern of any length; lift the regex crate's default program-size cap.
    regex::RegexBuilder::new(source)
        .size_limit(usize::MAX >> 1)
        .dfa_size_limit(1 << 24)
        .build()
        .map_err(|_| IgnoreRegexError)
}

/// A rule JavaScript's `RegExp` constructor rejects (`SyntaxError`): a reversed range in a `.gitignore` bracket.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IgnoreRegexError;

fn parse_ignore_rules(bytes: &[u8]) -> Result<Vec<IgnoreRule>, FixtureError> {
    let text = decode_ignore_text(bytes)?;
    let mut rules = Vec::new();
    for raw_line in lines(text) {
        let line = strip_trailing_spaces(&raw_line);
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let negative = line.starts_with('!');
        let pattern = if negative { &line[1..] } else { line };
        let pattern = match pattern.strip_prefix('\\') {
            Some(rest) if rest.starts_with('#') || rest.starts_with('!') => rest.to_owned(),
            _ => pattern.to_owned(),
        };
        let mut pattern = pattern.replace("\\ ", " ");
        if pattern.is_empty() {
            continue;
        }
        let rooted = pattern.starts_with('/');
        if rooted {
            pattern.remove(0);
        }
        let directory_only = pattern.ends_with('/');
        if directory_only {
            pattern.pop();
        }
        let has_slash = pattern.contains('/');
        let body = glob_to_regex_source(&js::nfc(&pattern));
        let prefix = if rooted || has_slash { "^" } else { "(?:^|/)" };
        let suffix = if directory_only { "(?:$|/)" } else { "$" };
        let regex = compile(&format!("{prefix}{body}{suffix}"))
            .expect("package ignore rules are always valid");
        rules.push(IgnoreRule { negative, regex });
    }
    Ok(rules)
}

fn canonical_candidate(path: &str) -> String {
    js::nfc(&path.replace('\\', "/")).into_owned()
}

fn directly_ignored(path: &str, rules: &[IgnoreRule]) -> bool {
    let mut ignored = false;
    for rule in rules {
        if rule.regex.is_match(path) {
            ignored = !rule.negative;
        }
    }
    ignored
}

/// `isAlwaysExcludedPackagePath`.
pub fn is_always_excluded_package_path(path: &str) -> bool {
    let candidate = canonical_candidate(path);
    candidate == ".erdenignore"
        || candidate == ".gitignore"
        || candidate == ".git"
        || candidate.starts_with(".git/")
        || candidate == ".erden"
        || candidate.starts_with(".erden/")
}

/// `PackageIgnorePolicy`.
pub struct PackageIgnorePolicy {
    pub selected_ignore_file: Option<IgnoreFilename>,
    rules: Vec<IgnoreRule>,
}

impl PackageIgnorePolicy {
    /// `makePackageIgnorePolicy({ erdenIgnore?, gitIgnore? })`. Both files are checked for size before either is
    /// decoded, and only the selected one is decoded.
    pub fn new(
        erden_ignore: Option<&[u8]>,
        git_ignore: Option<&[u8]>,
    ) -> Result<Self, FixtureError> {
        for bytes in [erden_ignore, git_ignore].into_iter().flatten() {
            if bytes.len() as u64 > REFERENCE_EXTRACTION_LIMITS.max_entry_bytes {
                return Err(FixtureError::new(
                    ErrorCode::LimitEntrySize,
                    "Ignore file exceeds the V1 entry-size limit",
                ));
            }
        }
        let selected_ignore_file = if erden_ignore.is_some() {
            Some(IgnoreFilename::ErdenIgnore)
        } else if git_ignore.is_some() {
            Some(IgnoreFilename::GitIgnore)
        } else {
            None
        };
        let rules = match erden_ignore.or(git_ignore) {
            None => Vec::new(),
            Some(bytes) => parse_ignore_rules(bytes)?,
        };
        Ok(PackageIgnorePolicy {
            selected_ignore_file,
            rules,
        })
    }

    pub fn is_always_excluded(&self, path: &str) -> bool {
        is_always_excluded_package_path(path)
    }

    /// A path is ignored when it or any ancestor is.
    pub fn is_ignored(&self, path: &str) -> bool {
        let candidate = canonical_candidate(path);
        for (index, _) in candidate.match_indices('/') {
            if directly_ignored(&candidate[..index], &self.rules) {
                return true;
            }
        }
        directly_ignored(&candidate, &self.rules)
    }
}

struct GitIgnoreRule {
    negative: bool,
    directory_only: bool,
    regex: Regex,
}

/// One `.gitignore` file's rules (`makeGitIgnoreRules`).
pub struct GitIgnoreRules {
    rules: Vec<GitIgnoreRule>,
}

/// One atom of a bracket body: its code point, and whether it is an unescaped range dash.
type ClassAtom = (char, bool);

/// A JavaScript `u`-mode class (`[...]` or `[^...]`) over literal atoms, as a Rust class, or `None` where
/// JavaScript throws (a range whose start is above its end).
fn class_source(negated: bool, atoms: &[ClassAtom]) -> Option<String> {
    let mut items = String::new();
    let mut index = 0;
    while index < atoms.len() {
        let (start, _) = atoms[index];
        if index + 2 < atoms.len() && atoms[index + 1].1 {
            let (end, _) = atoms[index + 2];
            if start > end {
                return None;
            }
            items.push_str(&format!("{}-{}", literal(start), literal(end)));
            index += 3;
        } else {
            items.push_str(&literal(start));
            index += 1;
        }
    }
    Some(if negated {
        format!("[^{items}]")
    } else {
        format!("[{items}&&[^/]]")
    })
}

/// The result of `gitBracketSource`: a class, a literal `[` (unclosed), or a JavaScript syntax error.
enum Bracket {
    Class { source: String, end: usize },
    Unclosed,
    Invalid,
}

fn git_bracket_source(glob: &[char], start: usize) -> Bracket {
    let mut index = start + 1;
    let mut negated = false;
    if matches!(glob.get(index), Some('!' | '^')) {
        negated = true;
        index += 1;
    }
    let mut atoms: Vec<ClassAtom> = Vec::new();
    let mut first = true;
    while index < glob.len() {
        let mut character = glob[index];
        if character == ']' && !first {
            if atoms.is_empty() {
                return Bracket::Unclosed;
            }
            // `[^/${body}]` puts a literal `/` first.
            let mut all = Vec::with_capacity(atoms.len() + 1);
            if negated {
                all.push(('/', false));
            }
            all.extend_from_slice(&atoms);
            return match class_source(negated, &all) {
                Some(source) => Bracket::Class { source, end: index },
                None => Bracket::Invalid,
            };
        }
        first = false;
        if character == '\\' {
            index += 1;
            match glob.get(index) {
                None => return Bracket::Unclosed,
                Some(next) => character = *next,
            }
        }
        let next = glob.get(index + 1);
        if character == '-' && !atoms.is_empty() && next.is_some() && next != Some(&']') {
            atoms.push(('-', true));
        } else {
            atoms.push((character, false));
        }
        index += 1;
    }
    Bracket::Unclosed
}

/// `gitGlobToRegexSource`: `Ok(None)` for a pattern git treats as never matching (a trailing lone backslash).
fn git_glob_to_regex_source(glob: &str) -> Result<Option<String>, IgnoreRegexError> {
    let chars: Vec<char> = glob.chars().collect();
    let mut source = String::new();
    let mut index = 0;
    while index < chars.len() {
        let character = chars[index];
        if character == '\\' {
            let Some(escaped) = chars.get(index + 1) else {
                return Ok(None);
            };
            source.push_str(&literal(*escaped));
            index += 1;
        } else if character == '*' {
            let mut end = index;
            while chars.get(end) == Some(&'*') {
                end += 1;
            }
            let whole_segment = end - index >= 2
                && (index == 0 || chars[index - 1] == '/')
                && (end == chars.len() || chars[end] == '/');
            if whole_segment && end == chars.len() {
                source.push_str(&format!("{}*", js::JS_DOT));
            } else if whole_segment {
                source.push_str(&format!("(?:{}*/)?", js::JS_DOT));
                end += 1;
            } else {
                source.push_str("[^/]*");
            }
            index = end - 1;
        } else if character == '?' {
            source.push_str("[^/]");
        } else if character == '[' {
            match git_bracket_source(&chars, index) {
                Bracket::Unclosed => source.push_str(&literal('[')),
                Bracket::Invalid => return Err(IgnoreRegexError),
                Bracket::Class { source: class, end } => {
                    source.push_str(&class);
                    index = end;
                }
            }
        } else {
            source.push_str(&literal(character));
        }
        index += 1;
    }
    Ok(Some(source))
}

/// The failure of [`GitIgnoreRules::new`]: a fixture error (bad UTF-8, BOM, size) or a rule JavaScript would refuse
/// to compile.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GitIgnoreError {
    Fixture(FixtureError),
    Regex(IgnoreRegexError),
}

impl GitIgnoreRules {
    /// `makeGitIgnoreRules(bytes)`.
    pub fn new(bytes: &[u8]) -> Result<Self, GitIgnoreError> {
        let text = decode_ignore_text(bytes).map_err(GitIgnoreError::Fixture)?;
        let mut rules = Vec::new();
        for raw_line in lines(text) {
            let line = strip_trailing_spaces(&raw_line);
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let negative = line.starts_with('!');
            let mut pattern = if negative { &line[1..] } else { line };
            let directory_only = pattern.ends_with('/') && !pattern.ends_with("\\/");
            if directory_only {
                pattern = pattern.trim_end_matches('/');
            }
            let rooted = pattern.starts_with('/');
            if rooted {
                pattern = pattern.trim_start_matches('/');
            }
            if pattern.is_empty() {
                continue;
            }
            let Some(body) =
                git_glob_to_regex_source(&js::nfc(pattern)).map_err(GitIgnoreError::Regex)?
            else {
                continue;
            };
            let prefix = if rooted || pattern.contains('/') {
                "^"
            } else {
                "(?:^|/)"
            };
            let regex = compile(&format!("{prefix}{body}$")).map_err(GitIgnoreError::Regex)?;
            rules.push(GitIgnoreRule {
                negative,
                directory_only,
                regex,
            });
        }
        Ok(GitIgnoreRules { rules })
    }

    pub fn is_empty(&self) -> bool {
        self.rules.is_empty()
    }

    /// `Some(true)` when the last matching rule ignores the path, `Some(false)` when it re-includes it, `None` when
    /// no rule matches.
    pub fn matches(&self, path: &str, is_directory: bool) -> Option<bool> {
        let candidate = canonical_candidate(path);
        let mut result = None;
        for rule in &self.rules {
            if (!rule.directory_only || is_directory) && rule.regex.is_match(&candidate) {
                result = Some(!rule.negative);
            }
        }
        result
    }
}
