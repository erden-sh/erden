//! The few JavaScript built-in behaviors the TypeScript package relies on, reproduced exactly.

use std::borrow::Cow;

/// The characters JavaScript's `\s` and `String.prototype.trim` treat as white space (WhiteSpace plus
/// LineTerminator). Unlike Rust's `char::is_whitespace`, it includes U+FEFF and excludes U+0085.
pub fn is_js_space(character: char) -> bool {
    matches!(
        character,
        '\t' | '\n' | '\u{0B}' | '\u{0C}' | '\r' | ' ' | '\u{A0}' | '\u{1680}' | '\u{2000}'
            ..='\u{200A}'
                | '\u{2028}'
                | '\u{2029}'
                | '\u{202F}'
                | '\u{205F}'
                | '\u{3000}'
                | '\u{FEFF}'
    )
}

/// JavaScript's `\s` as a Rust regex class body (no brackets).
pub const JS_SPACE_CLASS: &str = r"\t\n\x0B\x0C\r \x{A0}\x{1680}\x{2000}-\x{200A}\x{2028}\x{2029}\x{202F}\x{205F}\x{3000}\x{FEFF}";

/// JavaScript's `.` without the `s` flag: any code point except a line terminator.
pub const JS_DOT: &str = r"[^\n\r\x{2028}\x{2029}]";

/// `String.prototype.trim`.
pub fn trim(value: &str) -> &str {
    value.trim_matches(is_js_space)
}

/// `String.prototype.normalize('NFC')`.
pub fn nfc(value: &str) -> Cow<'_, str> {
    icu_normalizer::ComposingNormalizerBorrowed::new_nfc().normalize(value)
}

/// `value.split(/\s+/)`: like JavaScript, an empty input gives one empty string, and leading or trailing white space
/// gives an empty first or last element.
pub fn split_whitespace(value: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut start = 0;
    let mut chars = value.char_indices().peekable();
    while let Some((index, character)) = chars.next() {
        if is_js_space(character) {
            parts.push(&value[start..index]);
            let mut end = index + character.len_utf8();
            while let Some(&(next_index, next)) = chars.peek() {
                if !is_js_space(next) {
                    break;
                }
                end = next_index + next.len_utf8();
                chars.next();
            }
            start = end;
        }
    }
    parts.push(&value[start..]);
    parts
}

/// The UTF-16 length of a string, which is what JavaScript's `length` counts.
pub fn utf16_len(value: &str) -> usize {
    value.chars().map(char::len_utf16).sum()
}

/// `JSON.stringify` of a string.
pub fn json_string(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('"');
    push_json_escaped(&mut out, value);
    out.push('"');
    out
}

pub fn push_json_escaped(out: &mut String, value: &str) {
    for character in value.chars() {
        match character {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\u{08}' => out.push_str("\\b"),
            '\u{0C}' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            control if (control as u32) < 0x20 => {
                out.push_str(&format!("\\u{:04x}", control as u32));
            }
            other => out.push(other),
        }
    }
}

/// `Number.isSafeInteger`.
pub fn is_safe_integer(value: f64) -> bool {
    value.is_finite() && value.trunc() == value && value.abs() <= 9_007_199_254_740_991.0
}

/// `String(number)` for the numbers this package prints: JavaScript's shortest round-trip form, with an exponent
/// from 1e21 up.
pub fn number_to_string(value: f64) -> String {
    if value.is_nan() {
        return "NaN".to_owned();
    }
    if value.is_infinite() {
        return if value > 0.0 {
            "Infinity".to_owned()
        } else {
            "-Infinity".to_owned()
        };
    }
    if value == 0.0 {
        return "0".to_owned();
    }
    let magnitude = value.abs();
    if (1e-6..1e21).contains(&magnitude) {
        return format!("{value}");
    }
    // Exponent form: JavaScript writes the shortest digits as d[.ddd]e±n.
    let formatted = format!("{value:e}");
    let (mantissa, exponent) = formatted.split_once('e').unwrap_or((&formatted, "0"));
    let sign = if exponent.starts_with('-') { "" } else { "+" };
    format!("{mantissa}e{sign}{exponent}")
}

/// `+digits` for a string of ASCII digits, as JavaScript converts it to a double.
pub fn digits_to_number(digits: &str) -> f64 {
    digits.parse::<f64>().unwrap_or(f64::NAN)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_like_javascript() {
        assert_eq!(split_whitespace(""), vec![""]);
        assert_eq!(split_whitespace(" a  b "), vec!["", "a", "b", ""]);
        assert_eq!(split_whitespace("a\u{FEFF}b"), vec!["a", "b"]);
    }

    #[test]
    fn prints_numbers_like_javascript() {
        assert_eq!(number_to_string(2.0), "2");
        assert_eq!(number_to_string(9007199254740992.0), "9007199254740992");
        assert_eq!(
            number_to_string(1152921504606846976.0),
            "1152921504606847000"
        );
        assert_eq!(number_to_string(1e21), "1e+21");
        assert_eq!(number_to_string(1.5e300), "1.5e+300");
    }
}
