//! The JavaScript string operations the Node.js CLI's question judge (packages/ontology/src/questions.ts) uses,
//! each as JavaScript defines it, so the port calls these and never an approximation of its own. Each is checked
//! against Node.js's answers for the same inputs (tests/goldens/js-strings.json, written by
//! scripts/capture-js-strings.mjs).

/// `\s` of a `u`-flag regular expression, and the set `String.prototype.trim` removes: ECMAScript's WhiteSpace and
/// LineTerminator (tab, line tabulation, form feed, space, no-break space, U+FEFF, the Unicode `Zs` spaces, line
/// feed, carriage return, U+2028, U+2029). U+0085 and U+180E are not in it.
pub fn is_whitespace(character: char) -> bool {
    matches!(
        character,
        '\u{9}'..='\u{d}'
            | ' '
            | '\u{a0}'
            | '\u{1680}'
            | '\u{2000}'..='\u{200a}'
            | '\u{2028}'
            | '\u{2029}'
            | '\u{202f}'
            | '\u{205f}'
            | '\u{3000}'
            | '\u{feff}'
    )
}

/// `text.trim()`.
pub fn trim(text: &str) -> &str {
    text.trim_matches(is_whitespace)
}

/// `text.trimStart()`, and what `/^\s*/u` matches the end of.
pub fn trim_start(text: &str) -> &str {
    text.trim_start_matches(is_whitespace)
}

/// `text.trimEnd()`.
pub fn trim_end(text: &str) -> &str {
    text.trim_end_matches(is_whitespace)
}

/// `text.split(/\r?\n/u)`: a carriage return is removed only where a line feed follows it, so one ending the text
/// (or standing alone in a line) stays.
pub fn split_lines(text: &str) -> Vec<&str> {
    let mut lines: Vec<&str> = text.split('\n').collect();
    let last = lines.len() - 1;
    for line in &mut lines[..last] {
        *line = line.strip_suffix('\r').unwrap_or(line);
    }
    lines
}

/// `posix.extname(path)` of Node.js: from the last `.` of the last path segment (trailing slashes ignored) to its
/// end, or `""` where that segment has no `.`, starts with its only `.`, or is `..`. Ported from lib/path.js of
/// Node.js 26.13.1 (`extname`, its reverse scan and state; MIT, native-cli/qualification/ported/PORTED.json).
pub fn posix_extname(path: &str) -> &str {
    let bytes = path.as_bytes();
    let mut start_dot: Option<usize> = None;
    let mut start_part = 0;
    let mut end: Option<usize> = None;
    let mut matched_slash = true;
    // 0: no non-dot character seen before the dot; 1: the dot starts the segment's last run; -1: other characters.
    let mut pre_dot_state = 0i8;
    for index in (0..bytes.len()).rev() {
        let byte = bytes[index];
        if byte == b'/' {
            if !matched_slash {
                start_part = index + 1;
                break;
            }
            continue;
        }
        if end.is_none() {
            matched_slash = false;
            end = Some(index + 1);
        }
        if byte == b'.' {
            match start_dot {
                None => start_dot = Some(index),
                Some(_) if pre_dot_state != 1 => pre_dot_state = 1,
                Some(_) => {}
            }
        } else if start_dot.is_some() {
            pre_dot_state = -1;
        }
    }
    let (Some(start_dot), Some(end)) = (start_dot, end) else {
        return "";
    };
    if pre_dot_state == 0
        || (pre_dot_state == 1 && start_dot == end - 1 && start_dot == start_part + 1)
    {
        return "";
    }
    &path[start_dot..end]
}

/// `text.toLowerCase()`: Unicode's full lowercase mappings, with the final sigma rule, as Rust's `to_lowercase`.
pub fn to_lower_case(text: &str) -> String {
    text.to_lowercase()
}

/// `/EXPECTED TO FAIL/iu.test(text)`. Under `iu` a character matches a pattern letter when their simple case foldings
/// agree; no character outside ASCII folds to one of these letters or to the space (the Kelvin sign and the long s
/// fold to `k` and `s`, which the phrase does not use), so ASCII case-insensitive search is the same test.
pub fn contains_expected_to_fail(text: &str) -> bool {
    const PHRASE: &[u8] = b"EXPECTED TO FAIL";
    text.as_bytes()
        .windows(PHRASE.len())
        .any(|window| window.eq_ignore_ascii_case(PHRASE))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Node.js's answers for every case in tests/goldens/js-strings.json.
    #[test]
    fn operations_match_node() {
        let golden: serde_json::Value =
            serde_json::from_str(include_str!("../tests/goldens/js-strings.json")).unwrap();
        let cases = golden["strings"].as_array().unwrap();
        assert!(cases.len() > 20);
        for case in cases {
            let input = case["input"].as_str().unwrap();
            let lines: Vec<&str> = case["splitLines"]
                .as_array()
                .unwrap()
                .iter()
                .map(|line| line.as_str().unwrap())
                .collect();
            assert_eq!(split_lines(input), lines, "split {input:?}");
            assert_eq!(trim(input), case["trim"], "trim {input:?}");
            assert_eq!(trim_start(input), case["trimStart"], "trimStart {input:?}");
            assert_eq!(trim_end(input), case["trimEnd"], "trimEnd {input:?}");
            assert_eq!(
                to_lower_case(input),
                case["toLowerCase"],
                "toLowerCase {input:?}"
            );
            assert_eq!(posix_extname(input), case["extname"], "extname {input:?}");
            assert_eq!(
                contains_expected_to_fail(input),
                case["expectedToFail"],
                "expected to fail {input:?}"
            );
        }
        for case in golden["whitespace"].as_array().unwrap() {
            let code = u32::try_from(case[0].as_u64().unwrap()).unwrap();
            let character = char::from_u32(code).unwrap();
            assert_eq!(is_whitespace(character), case[1], "U+{code:04X}");
        }
    }
}
