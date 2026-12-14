//! POSIX path arithmetic as Node.js `path.posix` does it, on strings: the CLI resolves `[project-dir]` and `--config`
//! with `resolve(cwd, value)`, and the project-state inspection walks parents with `dirname`. Written from Node.js's
//! documented behavior, not ported from its source: no Node.js code is in this file.

/// `path.posix.resolve(cwd, value)` for an absolute `cwd`: `value` when absolute, else `cwd/value`, then normalized
/// (`.` and empty segments dropped, `..` removing the segment before it, no trailing slash).
pub fn resolve(cwd: &str, value: &str) -> String {
    let joined = if value.starts_with('/') {
        value.to_owned()
    } else {
        format!("{cwd}/{value}")
    };
    normalize(&joined)
}

/// An absolute path without `.`, `..` or empty segments.
pub fn normalize(absolute: &str) -> String {
    let mut parts: Vec<&str> = Vec::new();
    for part in absolute.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            other => parts.push(other),
        }
    }
    format!("/{}", parts.join("/"))
}

/// `path.posix.dirname` of a normalized absolute path: `/` stays `/`.
pub fn dirname(path: &str) -> &str {
    match path.rfind('/') {
        Some(0) | None => "/",
        Some(index) => &path[..index],
    }
}

/// `path.posix.basename` of a normalized absolute path.
pub fn basename(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or("")
}

/// `path.posix.join(directory, name)` for a normalized absolute directory and a plain name.
pub fn join(directory: &str, name: &str) -> String {
    if directory == "/" {
        format!("/{name}")
    } else {
        format!("{directory}/{name}")
    }
}

#[cfg(test)]
mod tests {
    use super::{basename, dirname, join, normalize, resolve};

    #[test]
    fn resolves_like_node() {
        assert_eq!(resolve("/a/b", "c"), "/a/b/c");
        assert_eq!(resolve("/a/b", "../c/"), "/a/c");
        assert_eq!(resolve("/a/b", "/x/./y//z/.."), "/x/y");
        assert_eq!(resolve("/a", "../../.."), "/");
        assert_eq!(resolve("/", "."), "/");
        assert_eq!(normalize("//a//b/"), "/a/b");
    }

    #[test]
    fn dirname_and_basename() {
        assert_eq!(dirname("/a/b"), "/a");
        assert_eq!(dirname("/a"), "/");
        assert_eq!(dirname("/"), "/");
        assert_eq!(basename("/a/erden.config.json"), "erden.config.json");
        assert_eq!(join("/", "a"), "/a");
        assert_eq!(join("/a", "b"), "/a/b");
    }
}
