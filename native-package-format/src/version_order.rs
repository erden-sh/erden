//! `version-order.ts`: Erden's reading of SemVer build metadata (`+erden.N` revisions).

use std::cmp::Ordering;
use std::sync::LazyLock;

use regex::Regex;

use crate::semver;

static ERDEN_BUILD: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^erden\.([1-9][0-9]{0,8})$").expect("regex"));
static EXACT_WITH_BUILD: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"^(?:0|[1-9][0-9]*)\.(?:0|[1-9][0-9]*)\.(?:0|[1-9][0-9]*)(?:-[0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*)?\+[0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*$",
    )
    .expect("regex")
});

fn build_metadata(version: &str) -> Option<&str> {
    version.find('+').map(|index| &version[index + 1..])
}

/// The version without its build metadata, which is what a range is matched against.
pub fn strip_build_metadata(version: &str) -> &str {
    version.find('+').map_or(version, |index| &version[..index])
}

/// The N of an `erden.N` build metadata.
pub fn erden_revision(version: &str) -> Option<u64> {
    let build = build_metadata(version)?;
    ERDEN_BUILD.captures(build)?.get(1)?.as_str().parse().ok()
}

/// Whether a new release may carry this version: exact SemVer, with no build metadata or exactly `erden.N`.
pub fn is_publishable_version(version: &str) -> bool {
    if semver::valid(version).is_none()
        || crate::js::trim(version) != version
        || version.starts_with('v')
    {
        return false;
    }
    build_metadata(version).is_none() || erden_revision(version).is_some()
}

fn rank(version: &str) -> u8 {
    match build_metadata(version) {
        None => 0,
        Some(_) if erden_revision(version).is_some() => 1,
        Some(_) => 2,
    }
}

/// Ascending order of two exact versions; `None` where node-semver's `compare` throws (an invalid version).
pub fn compare_versions(left: &str, right: &str) -> Option<Ordering> {
    let precedence = semver::compare(left, right)?;
    if precedence != Ordering::Equal {
        return Some(precedence);
    }
    let (left_rank, right_rank) = (rank(left), rank(right));
    if left_rank != right_rank {
        return Some(left_rank.cmp(&right_rank));
    }
    Some(match left_rank {
        1 => erden_revision(left)
            .unwrap_or(0)
            .cmp(&erden_revision(right).unwrap_or(0)),
        2 => {
            let a = build_metadata(left).unwrap_or("");
            let b = build_metadata(right).unwrap_or("");
            a.encode_utf16().cmp(b.encode_utf16())
        }
        _ => Ordering::Equal,
    })
}

/// Descending order (newest first).
pub fn rcompare_versions(left: &str, right: &str) -> Option<Ordering> {
    compare_versions(right, left)
}

/// Whether a range is one Erden resolves: any SemVer range without build metadata, or one exact version with it.
pub fn is_supported_range(range: &str) -> bool {
    if !semver::valid_range(range) {
        return false;
    }
    !range.contains('+') || EXACT_WITH_BUILD.is_match(range)
}

/// Whether an exact version satisfies a range under the rules above.
pub fn satisfies_range(version: &str, range: &str) -> bool {
    if range.contains('+') {
        return EXACT_WITH_BUILD.is_match(range) && version == range;
    }
    semver::satisfies(strip_build_metadata(version), range)
}
