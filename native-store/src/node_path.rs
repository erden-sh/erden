//! Node.js `path.posix` and `path.win32` (lib/path.js of Node 26, MIT), for the functions the store uses. Node works
//! on UTF-16 code units; every index it takes lands on an ASCII separator or colon, so these work on `char`s.

const WINDOWS_RESERVED_NAMES: [&str; 28] = [
    "CON",
    "PRN",
    "AUX",
    "NUL",
    "COM1",
    "COM2",
    "COM3",
    "COM4",
    "COM5",
    "COM6",
    "COM7",
    "COM8",
    "COM9",
    "LPT1",
    "LPT2",
    "LPT3",
    "LPT4",
    "LPT5",
    "LPT6",
    "LPT7",
    "LPT8",
    "LPT9",
    "COM\u{b9}",
    "COM\u{b2}",
    "COM\u{b3}",
    "LPT\u{b9}",
    "LPT\u{b2}",
    "LPT\u{b3}",
];

fn is_sep(c: char) -> bool {
    c == '/' || c == '\\'
}

fn is_posix_sep(c: char) -> bool {
    c == '/'
}

fn is_device_root(c: char) -> bool {
    c.is_ascii_alphabetic()
}

/// `isWindowsReservedName(path, colonIndex)`; a colon index of -1 (None) slices to all but the last character.
fn is_reserved_name(path: &[char], colon: Option<usize>) -> bool {
    let end = match colon {
        Some(index) => index.min(path.len()),
        None => path.len().saturating_sub(1),
    };
    let device: String = path[..end].iter().collect::<String>().to_uppercase();
    WINDOWS_RESERVED_NAMES.contains(&device.as_str())
}

fn index_of(path: &[char], needle: char, from: usize) -> Option<usize> {
    path.iter()
        .skip(from)
        .position(|&c| c == needle)
        .map(|i| i + from)
}

fn last_index_of(path: &[char], needle: char) -> Option<usize> {
    path.iter().rposition(|&c| c == needle)
}

/// `normalizeString`.
fn normalize_string(
    path: &[char],
    allow_above_root: bool,
    separator: char,
    is_separator: fn(char) -> bool,
) -> Vec<char> {
    let mut res: Vec<char> = Vec::new();
    let mut last_segment_length: usize = 0;
    let mut last_slash: isize = -1;
    let mut dots: i32 = 0;
    let mut code = '\0';
    let mut i: usize = 0;
    while i <= path.len() {
        if i < path.len() {
            code = path[i];
        } else if is_separator(code) {
            break;
        } else {
            code = '/';
        }
        if is_separator(code) {
            if last_slash == i as isize - 1 || dots == 1 {
                // NOOP
            } else if dots == 2 {
                let n = res.len();
                if n < 2 || last_segment_length != 2 || res[n - 1] != '.' || res[n - 2] != '.' {
                    if n > 2 {
                        let last_slash_index = n as isize - last_segment_length as isize - 1;
                        if last_slash_index == -1 {
                            res.clear();
                            last_segment_length = 0;
                        } else {
                            res.truncate(last_slash_index as usize);
                            let last = last_index_of(&res, separator).map_or(-1, |v| v as isize);
                            last_segment_length = (res.len() as isize - 1 - last) as usize;
                        }
                        last_slash = i as isize;
                        dots = 0;
                        i += 1;
                        continue;
                    } else if n != 0 {
                        res.clear();
                        last_segment_length = 0;
                        last_slash = i as isize;
                        dots = 0;
                        i += 1;
                        continue;
                    }
                }
                if allow_above_root {
                    if !res.is_empty() {
                        res.push(separator);
                    }
                    res.extend(['.', '.']);
                    last_segment_length = 2;
                }
            } else {
                let segment = &path[(last_slash + 1) as usize..i];
                if !res.is_empty() {
                    res.push(separator);
                }
                res.extend_from_slice(segment);
                last_segment_length = (i as isize - last_slash - 1) as usize;
            }
            last_slash = i as isize;
            dots = 0;
        } else if code == '.' && dots != -1 {
            dots += 1;
        } else {
            dots = -1;
        }
        i += 1;
    }
    res
}

pub mod posix {
    use super::*;

    /// `path.posix.isAbsolute`.
    pub fn is_absolute(path: &str) -> bool {
        path.starts_with('/')
    }

    /// `path.posix.normalize`.
    pub fn normalize(path: &str) -> String {
        if path.is_empty() {
            return ".".to_owned();
        }
        let absolute = path.starts_with('/');
        let trailing = path.ends_with('/');
        let chars: Vec<char> = path.chars().collect();
        let mut out: String = normalize_string(&chars, !absolute, '/', is_posix_sep)
            .into_iter()
            .collect();
        if out.is_empty() {
            if absolute {
                return "/".to_owned();
            }
            return if trailing { "./" } else { "." }.to_owned();
        }
        if trailing {
            out.push('/');
        }
        if absolute { format!("/{out}") } else { out }
    }

    /// `path.posix.join`.
    pub fn join(parts: &[&str]) -> String {
        let kept: Vec<&str> = parts.iter().copied().filter(|p| !p.is_empty()).collect();
        if kept.is_empty() {
            return ".".to_owned();
        }
        normalize(&kept.join("/"))
    }

    /// `path.posix.resolve` for arguments of which at least one is absolute (the store never resolves against the
    /// working directory); None when none is.
    pub fn resolve(parts: &[&str]) -> Option<String> {
        let mut resolved = String::new();
        let mut absolute = false;
        for part in parts.iter().rev() {
            if part.is_empty() {
                continue;
            }
            resolved = format!("{part}/{resolved}");
            absolute = part.starts_with('/');
            if absolute {
                break;
            }
        }
        if !absolute {
            return None;
        }
        let chars: Vec<char> = resolved.chars().collect();
        let normalized: String = normalize_string(&chars, false, '/', is_posix_sep)
            .into_iter()
            .collect();
        Some(format!("/{normalized}"))
    }

    /// `path.posix.dirname`.
    pub fn dirname(path: &str) -> String {
        if path.is_empty() {
            return ".".to_owned();
        }
        let chars: Vec<char> = path.chars().collect();
        let has_root = chars[0] == '/';
        let mut end: isize = -1;
        let mut matched_slash = true;
        let mut i = chars.len() - 1;
        while i >= 1 {
            if chars[i] == '/' {
                if !matched_slash {
                    end = i as isize;
                    break;
                }
            } else {
                matched_slash = false;
            }
            i -= 1;
        }
        if end == -1 {
            return if has_root { "/" } else { "." }.to_owned();
        }
        if has_root && end == 1 {
            return "//".to_owned();
        }
        chars[..end as usize].iter().collect()
    }

    /// `path.posix.basename` (without the suffix argument).
    pub fn basename(path: &str) -> String {
        let chars: Vec<char> = path.chars().collect();
        let mut start = 0usize;
        let mut end: isize = -1;
        let mut matched_slash = true;
        let mut i = chars.len() as isize - 1;
        while i >= 0 {
            if chars[i as usize] == '/' {
                if !matched_slash {
                    start = i as usize + 1;
                    break;
                }
            } else if end == -1 {
                matched_slash = false;
                end = i + 1;
            }
            i -= 1;
        }
        if end == -1 {
            return String::new();
        }
        chars[start..end as usize].iter().collect()
    }
}

pub mod win32 {
    use super::*;

    /// `path.win32.isAbsolute`.
    pub fn is_absolute(path: &str) -> bool {
        let chars: Vec<char> = path.chars().collect();
        if chars.is_empty() {
            return false;
        }
        is_sep(chars[0])
            || (chars.len() > 2 && is_device_root(chars[0]) && chars[1] == ':' && is_sep(chars[2]))
    }

    /// `path.win32.normalize`.
    pub fn normalize(path: &str) -> String {
        let p: Vec<char> = path.chars().collect();
        let len = p.len();
        if len == 0 {
            return ".".to_owned();
        }
        let mut root_end = 0usize;
        let mut device: Option<String> = None;
        let mut absolute = false;
        let code = p[0];
        if len == 1 {
            return if is_posix_sep(code) {
                "\\".to_owned()
            } else {
                path.to_owned()
            };
        }
        let collect = |range: std::ops::Range<usize>| -> String { p[range].iter().collect() };
        if is_sep(code) {
            absolute = true;
            if is_sep(p[1]) {
                let mut j = 2;
                let mut last = j;
                while j < len && !is_sep(p[j]) {
                    j += 1;
                }
                if j < len && j != last {
                    let first_part = collect(last..j);
                    last = j;
                    while j < len && is_sep(p[j]) {
                        j += 1;
                    }
                    if j < len && j != last {
                        last = j;
                        while j < len && !is_sep(p[j]) {
                            j += 1;
                        }
                        if j == len || j != last {
                            if first_part == "." || first_part == "?" {
                                device = Some(format!("\\\\{first_part}"));
                                root_end = 4;
                                let colon = index_of(&p, ':', 0);
                                let colon_end = colon.map_or(0, |c| c + 1);
                                let possible: Vec<char> = if colon_end > 4 {
                                    p[4..colon_end].to_vec()
                                } else {
                                    Vec::new()
                                };
                                if is_reserved_name(&possible, possible.len().checked_sub(1)) {
                                    let text: String = possible.iter().collect();
                                    device = Some(format!("\\\\?\\{text}"));
                                    root_end = 4 + possible.len();
                                }
                            } else if j == len {
                                return format!("\\\\{first_part}\\{}\\", collect(last..len));
                            } else {
                                device = Some(format!("\\\\{first_part}\\{}", collect(last..j)));
                                root_end = j;
                            }
                        }
                    }
                }
            } else {
                root_end = 1;
            }
        } else if let Some(colon) = index_of(&p, ':', 0)
            && colon > 0
        {
            if is_device_root(code) && colon == 1 {
                device = Some(collect(0..2));
                root_end = 2;
                if len > 2 && is_sep(p[2]) {
                    absolute = true;
                    root_end = 3;
                }
            } else if is_reserved_name(&p, Some(colon)) {
                device = Some(collect(0..colon + 1));
                root_end = colon + 1;
            }
        }
        let mut tail: String = if root_end < len {
            normalize_string(&p[root_end..], !absolute, '\\', is_sep)
                .into_iter()
                .collect()
        } else {
            String::new()
        };
        if tail.is_empty() && !absolute {
            tail = ".".to_owned();
        }
        if !tail.is_empty() && is_sep(p[len - 1]) {
            tail.push('\\');
        }
        if !absolute && device.is_none() && p.contains(&':') {
            let t: Vec<char> = tail.chars().collect();
            if t.len() >= 2 && is_device_root(t[0]) && t[1] == ':' {
                return format!(".\\{tail}");
            }
            let mut index = index_of(&p, ':', 0);
            while let Some(i) = index {
                if i == len - 1 || is_sep(p[i + 1]) {
                    return format!(".\\{tail}");
                }
                index = index_of(&p, ':', i + 1);
            }
        }
        let colon = index_of(&p, ':', 0);
        if is_reserved_name(&p, colon) {
            return format!(".\\{}{tail}", device.as_deref().unwrap_or(""));
        }
        match device {
            None => {
                if absolute {
                    format!("\\{tail}")
                } else {
                    tail
                }
            }
            Some(device) => {
                if absolute {
                    format!("{device}\\{tail}")
                } else {
                    format!("{device}{tail}")
                }
            }
        }
    }

    /// `path.win32.join`.
    pub fn join(parts: &[&str]) -> String {
        let kept: Vec<&str> = parts.iter().copied().filter(|p| !p.is_empty()).collect();
        if kept.is_empty() {
            return ".".to_owned();
        }
        let first: Vec<char> = kept[0].chars().collect();
        let mut joined: Vec<char> = kept.join("\\").chars().collect();
        let mut needs_replace = true;
        let mut slash_count = 0usize;
        if is_sep(first[0]) {
            slash_count += 1;
            if first.len() > 1 && is_sep(first[1]) {
                slash_count += 1;
                if first.len() > 2 {
                    if is_sep(first[2]) {
                        slash_count += 1;
                    } else {
                        needs_replace = false;
                    }
                }
            }
        }
        if needs_replace {
            while slash_count < joined.len() && is_sep(joined[slash_count]) {
                slash_count += 1;
            }
            if slash_count >= 2 {
                let mut replaced = vec!['\\'];
                replaced.extend_from_slice(&joined[slash_count..]);
                joined = replaced;
            }
        }
        let mut parts: Vec<Vec<char>> = Vec::new();
        let mut part: Vec<char> = Vec::new();
        let mut i = 0;
        while i < joined.len() {
            if joined[i] == '\\' {
                if !part.is_empty() {
                    parts.push(std::mem::take(&mut part));
                }
                while i + 1 < joined.len() && joined[i + 1] == '\\' {
                    i += 1;
                }
            } else {
                part.push(joined[i]);
            }
            i += 1;
        }
        if !part.is_empty() {
            parts.push(part);
        }
        if parts
            .iter()
            .any(|p| index_of(p, ':', 0).is_some_and(|colon| is_reserved_name(p, Some(colon))))
        {
            return joined
                .iter()
                .map(|&c| if c == '/' { '\\' } else { c })
                .collect();
        }
        normalize(&joined.iter().collect::<String>())
    }
}
