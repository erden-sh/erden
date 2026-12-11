import { compare, parse, satisfies, validRange } from 'semver';

/**
 * Erden's reading of SemVer build metadata.
 *
 * SemVer 2.0 ignores build metadata for precedence, so `3.0.1` and `3.0.1+erden.1` tie. A mirror keeps the upstream
 * version and marks each Erden revision of it as `+erden.N`, so Erden closes the tie itself:
 *
 * - Precedence is plain SemVer first, so `3.0.1+erden.9` is below `3.0.2`.
 * - On a tie, no build metadata sorts lowest, then `erden.N` ascending by N as a number (`erden.2` below `erden.10`),
 *   then any other build metadata by code point. Only `erden.N` is accepted at publish, so the last rank exists to keep
 *   the order total for older data.
 * - A range never carries build metadata, with one exception: an exact version with build metadata pins that one
 *   revision. Every other range is matched against the version without its build metadata, so `3.0.1` and `^3.0.1`
 *   accept `3.0.1+erden.2`, and the newest revision wins by the order above.
 */

const ERDEN_BUILD = /^erden\.([1-9]\d{0,8})$/u;
const EXACT_WITH_BUILD =
    /^(?:0|[1-9]\d*)\.(?:0|[1-9]\d*)\.(?:0|[1-9]\d*)(?:-[0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*)?\+[0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*$/u;

function buildMetadata(version: string): string | undefined {
    const index = version.indexOf('+');
    return index === -1 ? undefined : version.slice(index + 1);
}

/** The version without its build metadata, which is what a range is matched against. */
export function stripBuildMetadata(version: string): string {
    const index = version.indexOf('+');
    return index === -1 ? version : version.slice(0, index);
}

/** The N of an `erden.N` build metadata, or `null` when the version has none or has another kind. */
export function erdenRevision(version: string): number | null {
    const build = buildMetadata(version);
    const match = build === undefined ? null : ERDEN_BUILD.exec(build);
    return match === null || match[1] === undefined ? null : Number(match[1]);
}

/** Whether a new release may carry this version: exact SemVer, with no build metadata or exactly `erden.N`. */
export function isPublishableVersion(version: string): boolean {
    if (parse(version, { loose: false }) === null || version.trim() !== version || version.startsWith('v')) {
        return false;
    }
    return buildMetadata(version) === undefined || erdenRevision(version) !== null;
}

function rank(version: string): number {
    const build = buildMetadata(version);
    return build === undefined ? 0 : erdenRevision(version) === null ? 2 : 1;
}

/** Ascending order of two exact versions: negative when `left` is older. */
export function compareVersions(left: string, right: string): number {
    const precedence = compare(left, right, { loose: false });
    if (precedence !== 0) {
        return precedence;
    }
    const leftRank = rank(left);
    const rightRank = rank(right);
    if (leftRank !== rightRank) {
        return leftRank < rightRank ? -1 : 1;
    }
    if (leftRank === 1) {
        return (erdenRevision(left) ?? 0) - (erdenRevision(right) ?? 0);
    }
    if (leftRank === 2) {
        const a = buildMetadata(left) ?? '';
        const b = buildMetadata(right) ?? '';
        return a < b ? -1 : a > b ? 1 : 0;
    }
    return 0;
}

/** Descending order (newest first), the order the registry lists releases in. */
export function rcompareVersions(left: string, right: string): number {
    return compareVersions(right, left);
}

/** Whether a range is one Erden resolves: any SemVer range without build metadata, or one exact version with it. */
export function isSupportedRange(range: string): boolean {
    if (validRange(range, { loose: false }) === null) {
        return false;
    }
    return !range.includes('+') || EXACT_WITH_BUILD.test(range);
}

/** Whether an exact version satisfies a range under the rules above. */
export function satisfiesRange(version: string, range: string): boolean {
    if (range.includes('+')) {
        return EXACT_WITH_BUILD.test(range) && version === range;
    }
    return satisfies(stripBuildMetadata(version), range, { loose: false });
}
