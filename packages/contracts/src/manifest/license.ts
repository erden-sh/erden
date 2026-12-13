import correctSpdx from 'spdx-correct';
import parseSpdx from 'spdx-expression-parse';

/**
 * The manifest's `license`: an SPDX license expression, as npm's and Cargo's `license` hold, such as `CC-BY-4.0`,
 * `Apache-2.0`, `MIT OR Apache-2.0`, `Apache-2.0 WITH LLVM-exception` or `LicenseRef-Acme-Terms`. It is read with
 * `spdx-expression-parse` against the official SPDX license and exception lists (deprecated identifiers included, as
 * npm accepts them), and kept exactly as written.
 */
export const MANIFEST_LICENSE_LIMITS = Object.freeze({
    maxBytes: 256,
});

const encoder = new TextEncoder();

/** Whether `value` parses as an SPDX license expression, with no space around it and at most 256 UTF-8 bytes. */
export function isSpdxLicenseExpression(value: string): boolean {
    if (
        value === '' ||
        value !== value.trim() ||
        !value.isWellFormed() ||
        encoder.encode(value).byteLength > MANIFEST_LICENSE_LIMITS.maxBytes
    ) {
        return false;
    }
    try {
        parseSpdx(value);
        return true;
    } catch {
        // The parser throws its own errors, and a TypeError for some incomplete expressions such as `MIT OR`.
        return false;
    }
}

/** A valid SPDX expression close to `value` (`mit` gives `MIT`, `apache 2` gives `Apache-2.0`), or undefined. */
export function suggestSpdxLicenseExpression(value: string): string | undefined {
    let suggestion: string | null;
    try {
        suggestion = correctSpdx(value.trim(), { upgrade: true });
    } catch {
        return undefined;
    }
    return suggestion !== null && suggestion !== value && isSpdxLicenseExpression(suggestion) ? suggestion : undefined;
}

/** What a manifest validation error says about a `license` value that is not an SPDX expression. */
export function spdxLicenseExpressionMessage(value: unknown): string {
    const usage =
        'Use identifiers from https://spdx.org/licenses/, such as CC-BY-4.0, Apache-2.0 or MIT OR Apache-2.0, ' +
        'or LicenseRef-<name> for a license that is not listed there';
    if (typeof value !== 'string') {
        return `license must be a string holding an SPDX license expression. ${usage}`;
    }
    if (encoder.encode(value).byteLength > MANIFEST_LICENSE_LIMITS.maxBytes) {
        return `license is longer than ${String(MANIFEST_LICENSE_LIMITS.maxBytes)} bytes. ${usage}`;
    }
    if (value !== '' && value !== value.trim()) {
        return `license has a space before or after ${JSON.stringify(value.trim())}; remove it`;
    }
    const suggestion = value.trim() === '' ? undefined : suggestSpdxLicenseExpression(value);
    return (
        `${JSON.stringify(value)} is not an SPDX license expression` +
        (suggestion === undefined ? '.' : `; did you mean ${JSON.stringify(suggestion)}?`) +
        ` ${usage}`
    );
}
