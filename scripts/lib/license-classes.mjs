// The license classes of third-party-ip-spec section 3, and the check every SPDX expression for incorporated code
// passes before a branch of it is selected: every identifier and exception in it, wherever it stands, must be
// classified, and none banned. Used for ported code (native-cli/qualification/ported.mjs) and for the reviewed
// expressions of the files crates compile (scripts/lib/path-licenses.mjs); the selection itself is the license
// policy's (reasoner/qualification/license-policy.mjs).
import { parseLicenseExpression } from '../../reasoner/qualification/license-policy.mjs';

/**
 * The permissive class of third-party-ip-spec section 3 (the owner-approved framework of 2026-12-13): licenses that
 * ask for attribution only. Ported code is incorporated, so every license selected for it must be one of these.
 * CC-BY-* is permissive too, but not a software license: on code it needs the owner's approval, so it is not here.
 * A license policy may classify more (its `permissiveAttributionOnly` licenses, each an owner decision).
 */
export const PERMISSIVE = Object.freeze([
    '0BSD',
    'Apache-2.0',
    'BSD-2-Clause',
    'BSD-3-Clause',
    'BSL-1.0',
    'CC0-1.0',
    'CDLA-Permissive-2.0',
    'ISC',
    'MIT',
    'MIT-0',
    'Unicode-3.0',
    'Unlicense',
    'Zlib',
]);

/**
 * Licenses code may carry only as an alternative that is not selected, as a closed list of SPDX identifiers (an
 * identifier merely shaped like one, `MPL-999.0`, is unclassified and refused):
 * - weak or file-level copyleft and share-alike content (LGPL, MPL, CDDL, CC-BY-SA): the copyleft exceptions the spec
 *   allows for crates never apply to ported code;
 * - CC-BY, which is permissive but needs the owner's approval for code, so it is never selected for ported code.
 */
export const ALTERNATIVE_ONLY = Object.freeze([
    'CC-BY-1.0',
    'CC-BY-2.0',
    'CC-BY-2.5',
    'CC-BY-3.0',
    'CC-BY-4.0',
    'CC-BY-SA-1.0',
    'CC-BY-SA-2.0',
    'CC-BY-SA-2.5',
    'CC-BY-SA-3.0',
    'CC-BY-SA-4.0',
    'CDDL-1.0',
    'CDDL-1.1',
    'LGPL-2.0-only',
    'LGPL-2.0-or-later',
    'LGPL-2.1-only',
    'LGPL-2.1-or-later',
    'LGPL-3.0-only',
    'LGPL-3.0-or-later',
    'MPL-1.0',
    'MPL-1.1',
    'MPL-2.0',
    'MPL-2.0-no-copyleft-exception',
]);

/**
 * The banned class: strong, network or infectious copyleft and source-available licenses, refused in any position of
 * an expression, an alternative that is not selected included. Any identifier in neither list above is refused anyway
 * as unclassified; this list only names the reason.
 */
const BANNED = Object.freeze([
    /^GPL-/u,
    /^AGPL-/u,
    /^SSPL-/u,
    /^EPL-/u,
    /^EUPL-/u,
    /^OSL-/u,
    /^CPAL-/u,
    /^RPL-/u,
    /^FSL-/u,
    /^SUL-/u,
    /^BUSL-/u,
    /^Elastic-/u,
    /^Commons-Clause$/u,
    /(?:^|-)NC(?:-|$)/u,
    /(?:^|-)ND(?:-|$)/u,
    /noncommercial/iu,
]);

/** The `{ license, exception? }` leaves of a parsed SPDX expression. */
export function expressionLeaves(node) {
    if (node.and !== undefined || node.or !== undefined) {
        return (node.and ?? node.or).flatMap((child) => expressionLeaves(child));
    }
    return [node];
}

/**
 * The parsed `expression` of `component`, after every identifier and exception in it is checked wherever it stands,
 * an alternative that is not selected included:
 * - no identifier of the banned class may appear;
 * - every license must be classified: `permissive`, or `alternativeOnly` (allowed only as an alternative the caller
 *   then must not select); an unknown identifier and a `LicenseRef-*` are refused;
 * - every exception must be one of `exceptions` (none by default).
 * `subject` names the code in the messages. Throws when any of these refuses it.
 */
export function classifiedExpression(
    expression,
    component,
    { permissive = PERMISSIVE, alternativeOnly = ALTERNATIVE_ONLY, exceptions = [], subject = 'this code' } = {},
) {
    const tree = typeof expression === 'string' ? parseLicenseExpression(expression) : undefined;
    if (tree === undefined) {
        throw new Error(`not an SPDX license expression: ${component}`);
    }
    for (const leaf of expressionLeaves(tree)) {
        const identifiers = leaf.exception === undefined ? [leaf.license] : [leaf.license, leaf.exception];
        const banned = identifiers.find((identifier) => BANNED.some((pattern) => pattern.test(identifier)));
        if (banned !== undefined) {
            throw new Error(`${banned} is banned, in any position of an expression: ${component}`);
        }
        if (leaf.exception !== undefined && !exceptions.includes(leaf.exception)) {
            throw new Error(
                exceptions.length === 0
                    ? `${subject} takes no license exception, not ${leaf.license} WITH ${leaf.exception}: ${component}`
                    : `${leaf.exception} is not a classified license exception for ${subject}: ${component}`,
            );
        }
        if (!permissive.includes(leaf.license) && !alternativeOnly.includes(leaf.license)) {
            throw new Error(`${leaf.license} is not a classified license for ${subject}: ${component}`);
        }
    }
    return tree;
}
