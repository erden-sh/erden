//! The identity rules of packages/contracts/src/manifest/schema.ts and registry-origin.ts that the lock, the store and
//! the resolver share.

pub use erden_package_format::manifest::is_canonical_iri as is_canonical_ontology_iri;

/// `isScopedAlias`: `/^@[a-z0-9][a-z0-9-]*\/[a-z0-9][a-z0-9-]*$/u`.
pub fn is_scoped_alias(value: &str) -> bool {
    fn segment(part: &str) -> bool {
        let bytes = part.as_bytes();
        !bytes.is_empty()
            && matches!(bytes[0], b'a'..=b'z' | b'0'..=b'9')
            && bytes
                .iter()
                .all(|byte| matches!(byte, b'a'..=b'z' | b'0'..=b'9' | b'-'))
    }
    let Some(rest) = value.strip_prefix('@') else {
        return false;
    };
    let Some((scope, name)) = rest.split_once('/') else {
        return false;
    };
    segment(scope) && segment(name)
}

/// `isRegistryOrigin`: an http(s) URL with a host, no credentials, the root path and no query or fragment.
pub fn is_registry_origin(value: &str) -> bool {
    let Ok(url) = url::Url::parse(value) else {
        return false;
    };
    (url.scheme() == "http" || url.scheme() == "https")
        && url.host_str().is_some_and(|host| !host.is_empty())
        && url.username().is_empty()
        && url.password().is_none_or(str::is_empty)
        && url.path() == "/"
        && url.query().is_none_or(str::is_empty)
        && url.fragment().is_none_or(str::is_empty)
}

/// `normalizeRegistryOrigin`: the URL's origin, or None where the TypeScript throws.
pub fn normalize_registry_origin(value: &str) -> Option<String> {
    if !is_registry_origin(value) {
        return None;
    }
    let url = url::Url::parse(value).ok()?;
    Some(url.origin().ascii_serialization())
}

/// `isAbsoluteIri`: `/^[A-Za-z][A-Za-z0-9+.-]*:(?!.*[\s\u0000-\u001f\u007f-\u009f\uD800-\uDFFF])[\s\S]+$/u`.
pub fn is_absolute_iri(value: &str) -> bool {
    let bytes = value.as_bytes();
    if bytes.is_empty() || !bytes[0].is_ascii_alphabetic() {
        return false;
    }
    let Some(colon) = value.find(':') else {
        return false;
    };
    if !value[..colon]
        .bytes()
        .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'+' | b'.' | b'-'))
    {
        return false;
    }
    let rest = &value[colon + 1..];
    if rest.is_empty() {
        return false;
    }
    // The lookahead's `.*` stops at a line terminator, but a line terminator is itself `\s`: so any white space or
    // control character anywhere after the colon refuses the IRI.
    !rest
        .chars()
        .any(|c| crate::js::is_js_space(c) || matches!(c as u32, 0x00..=0x1f | 0x7f..=0x9f))
}

/// `isBoundedLockfileScalar`: well formed (always, for a Rust string) and at most 1024 UTF-8 bytes.
pub fn is_bounded_lockfile_scalar(value: &str) -> bool {
    value.len() <= crate::contracts::lock::limits::MAX_SCALAR_BYTES
}
