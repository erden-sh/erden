//! JavaScript built-in behaviors the TypeScript relies on and that Rust does differently.

use std::cmp::Ordering;

pub use erden_package_format::js::{
    is_js_space, is_safe_integer, json_string, number_to_string, push_json_escaped, trim, utf16_len,
};

/// `left < right ? -1 : left > right ? 1 : 0` on JavaScript strings: UTF-16 code unit order, which differs from
/// Rust's code point order when a supplementary character meets U+E000..U+FFFF.
pub fn compare_utf16(left: &str, right: &str) -> Ordering {
    left.encode_utf16().cmp(right.encode_utf16())
}

/// Sorts strings the way `Array.prototype.sort` with `compareCodePoints` does (a stable sort on UTF-16 order).
pub fn sort_utf16<T: AsRef<str>>(values: &mut [T]) {
    values.sort_by(|left, right| compare_utf16(left.as_ref(), right.as_ref()));
}

/// Whether a code point is one of the characters every renderer escapes: C0, DEL, C1, U+061C, U+200E, U+200F,
/// U+2028, U+2029, U+202A..U+202E and U+2066..U+206F.
pub fn is_terminal_unsafe(character: char) -> bool {
    matches!(character as u32,
        0x00..=0x1f | 0x7f..=0x9f | 0x061c | 0x200e | 0x200f | 0x2028 | 0x2029 | 0x202a..=0x202e | 0x2066..=0x206f)
}

/// `terminalText` of the renderers: backslashes doubled, then each unsafe character as `\uXXXX` (lowercase hex).
pub fn terminal_text(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for character in value.chars() {
        if character == '\\' {
            out.push_str("\\\\");
        } else if is_terminal_unsafe(character) {
            out.push_str(&format!("\\u{:04x}", character as u32));
        } else {
            out.push(character);
        }
    }
    out
}

/// Lowercase hexadecimal.
pub fn hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push(DIGITS[(byte >> 4) as usize] as char);
        out.push(DIGITS[(byte & 15) as usize] as char);
    }
    out
}

/// `createHash('sha256').update(bytes).digest('hex')`.
pub fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    hex(&Sha256::digest(bytes))
}

/// `/^[0-9a-f]{64}$/u`.
pub fn is_sha256_hex(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utf16_order_differs_from_code_points() {
        assert_eq!(compare_utf16("\u{10000}", "\u{FFFF}"), Ordering::Less);
        assert_eq!("\u{10000}".cmp("\u{FFFF}"), Ordering::Greater);
    }

    #[test]
    fn terminal_text_escapes() {
        assert_eq!(terminal_text("a\\b\u{1}\u{2028}"), "a\\\\b\\u0001\\u2028");
    }
}
