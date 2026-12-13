// The license rules of Erden's third-party IP policy (release/third-party-ip/policy.json, docs/third-party-ip.md),
// shared by every check of what Erden ships: the CLI archive's npm notices (release/lib/notices.mjs), the native
// front's notices (native-cli/qualification/generate-notices.mjs), ported code (PORTED.json) and the evaluator of a
// built archive (evaluate.mjs). It never applies to the licenses users choose for the packages and layers they publish.
//
// A license is judged by what it requires of us, under one of two uses:
// - incorporated: linked, bundled, embedded or ported into what we ship, or modified or derived from in any way;
// - redistributed: shipped byte for byte as published, as separate files, with its notice.
// Banned identifiers, identifiers in no class and LicenseRef-* are refused anywhere in an expression, even in an
// alternative that would not be selected. Permissive licenses are allowed in both uses (CC-BY on code only with a
// ccByOnCode entry). Conditional licenses (weak copyleft, share-alike) are allowed redistributed, and incorporated only
// as an unselected alternative or through a copyleftExceptions entry, never for ported code. alternativeOnly
// identifiers may only be unselected alternatives.
import { readFileSync } from 'node:fs';
import { join } from 'node:path';

import { parseLicenseExpression } from '../../reasoner/qualification/license-policy.mjs';

export const POLICY_PATH = join(import.meta.dirname, 'policy.json');

/**
 * The object keys `text` (JSON) repeats within one object, as `path: key` strings: JSON.parse keeps the last of
 * duplicates silently, so a policy with one would lose an entry without a word. Walks the text's tokens, strings with
 * their escapes included; `text` must otherwise be valid JSON (JSON.parse checks that).
 */
export function duplicateKeys(text) {
    const duplicates = [];
    const stack = [];
    let index = 0;
    let expectKey = false;
    function readString() {
        let end = index + 1;
        while (text[end] !== '"') {
            end += text[end] === '\\' ? 2 : 1;
            if (end >= text.length) {
                throw new Error('Unterminated string in JSON');
            }
        }
        const value = JSON.parse(text.slice(index, end + 1));
        index = end + 1;
        return value;
    }
    while (index < text.length) {
        const character = text[index];
        if (character === '{') {
            stack.push({ keys: new Set(), path: stack.length === 0 ? '' : stack.at(-1).pending });
            expectKey = true;
            index += 1;
        } else if (character === '[') {
            const path = stack.length === 0 ? '' : stack.at(-1).pending;
            stack.push({ keys: undefined, path, pending: path });
            expectKey = false;
            index += 1;
        } else if (character === '}' || character === ']') {
            stack.pop();
            expectKey = false;
            index += 1;
        } else if (character === ',') {
            expectKey = stack.at(-1)?.keys !== undefined;
            index += 1;
        } else if (character === '"') {
            const value = readString();
            const top = stack.at(-1);
            if (expectKey && top?.keys !== undefined) {
                if (top.keys.has(value)) {
                    duplicates.push(`${top.path === '' ? '' : `${top.path}.`}${value}`);
                }
                top.keys.add(value);
                top.pending = `${top.path === '' ? '' : `${top.path}.`}${value}`;
                expectKey = false;
            }
        } else {
            index += 1;
        }
    }
    return duplicates;
}

/** JSON.parse of `text` that refuses an object key given twice (`what` names the file in the error). */
export function parseStrictJson(text, what) {
    const value = JSON.parse(text);
    const duplicates = duplicateKeys(text);
    if (duplicates.length > 0) {
        throw new Error(`${what} repeats the key ${duplicates.join(', ')}: JSON keeps only the last`);
    }
    return value;
}

/** The shared policy, read strictly (no duplicate key) from release/third-party-ip/policy.json (or `path`). */
export function loadPolicy(path = POLICY_PATH) {
    return parseStrictJson(readFileSync(path, 'utf8'), path);
}

export const USES = Object.freeze(['incorporated', 'redistributed']);

/** The rules a license judgment can break, in the order a refusal reports them. */
export const LICENSE_RULES = Object.freeze([
    'license-undeclared',
    'license-unparseable',
    'license-banned',
    'license-unknown',
    'entry-stale',
    'copyleft-incorporated',
    'cc-by-on-code',
]);

function matches(identifier, { identifiers = [], patterns = [], ccBy = [], ccBySa = [] } = {}, flags = 'u') {
    const folded = flags.includes('i') ? identifier.toLowerCase() : identifier;
    // ccBy and ccBySa: the Creative Commons identifiers of the pinned SPDX license list (policy.spdxLicenseList).
    return (
        [...identifiers, ...ccBy, ...ccBySa].some(
            (item) => (flags.includes('i') ? item.toLowerCase() : item) === folded,
        ) || patterns.some((pattern) => new RegExp(pattern, flags).test(identifier))
    );
}

/**
 * The class of an SPDX license identifier: `banned`, `permissive`, `conditional`, `alternativeOnly` or `unknown` (in
 * no class: refused). A trailing `+` (or later) is ignored. Banned is checked first, without regard to case, so no
 * pattern of another class can admit a banned license.
 */
export function licenseClass(identifier, policy) {
    const id = identifier.replace(/\+$/u, '');
    const { classes } = policy;
    if (matches(id, classes.banned, 'iu')) {
        return 'banned';
    }
    for (const name of ['permissive', 'conditional', 'alternativeOnly']) {
        if (matches(id, classes[name])) {
            return name;
        }
    }
    return 'unknown';
}

/** The class of an SPDX exception (the right side of WITH): `banned`, `allowed` or `unknown`. */
export function exceptionClass(identifier, policy) {
    if (matches(identifier, policy.classes.banned, 'iu')) {
        return 'banned';
    }
    if (policy.allowedExceptions.identifiers.includes(identifier)) {
        return 'allowed';
    }
    return 'unknown';
}

/** Whether `identifier` is a CC-BY license (attribution only, meant for data), not CC-BY-SA. */
export function isCcBy(identifier) {
    return /^CC-BY-[0-9]/u.test(identifier);
}

/**
 * The parse of an expression, reading Cargo's legacy `/` separator as OR (`MIT/Apache-2.0`), or undefined. The `/`
 * form is read only when the expression has no other operator, as Cargo documents it.
 */
export function parseExpression(expression) {
    const parsed = parseLicenseExpression(expression);
    if (parsed !== undefined || !expression.includes('/') || /[()]|\b(?:AND|OR|WITH)\b/u.test(expression)) {
        return parsed;
    }
    return parseLicenseExpression(
        expression
            .split('/')
            .map((part) => part.trim())
            .join(' OR '),
    );
}

/** The license leaves of a parsed expression (`{ license, exception }`), left to right. */
export function leaves(node) {
    if (node.or !== undefined) {
        return node.or.flatMap(leaves);
    }
    if (node.and !== undefined) {
        return node.and.flatMap(leaves);
    }
    return [node];
}

function compareStrings(a, b) {
    if (a === b) {
        return 0;
    }
    return a < b ? -1 : 1;
}

/** The first of `rules` in LICENSE_RULES order. */
function firstRule(rules) {
    return LICENSE_RULES.find((rule) => rules.includes(rule));
}

/**
 * Orders two choices: one whose every license has its text among the component's files first (when `hasText` is
 * given), then no conditional license, then fewer licenses, then the policy's preference.
 */
function compareChoices(left, right, policy, hasText) {
    const preferred = policy.preferred;
    function rank(license) {
        const index = preferred.indexOf(license.split(' WITH ')[0]);
        return index === -1 ? preferred.length : index;
    }
    function key(choice) {
        return [
            hasText === undefined || choice.licenses.every((license) => hasText(license)) ? 0 : 1,
            choice.conditional ? 1 : 0,
            choice.licenses.length,
            ...[...choice.licenses]
                .sort((a, b) => rank(a) - rank(b) || compareStrings(a, b))
                .flatMap((license) => [rank(license), license]),
        ];
    }
    const [a, b] = [key(left), key(right)];
    for (let index = 0; index < Math.max(a.length, b.length); index += 1) {
        if (a[index] !== b[index]) {
            return a[index] < b[index] ? -1 : 1;
        }
    }
    return 0;
}

/**
 * Judges a declared license expression for one component under one use. `options`:
 * - `use`: `incorporated` (the default) or `redistributed`;
 * - `ported`: the component is ported code (incorporated, and no exception applies);
 * - `data`: the component contributes only data (CC-BY then needs no ccByOnCode entry), and `codeReasons`, why it is
 *   not, for the refusal's message;
 * - `copyleftException(license)`: the copyleftExceptions entry pinned to exactly this component for `license`;
 * - `staleException(license)`: an entry for this component's name and `license` pinned to another version or checksum
 *   (reported as `entry-stale`: an approval never carries over);
 * - `ccByOnCode(license)`: the ccByOnCode entry pinned to exactly this component for `license`;
 * - `hasText(license)`: whether the component's license files hold that license's complete text, so that a choice
 *   whose texts ship is preferred (`Apache-2.0/MIT` with only an Apache text selects Apache-2.0).
 * Returns `{ ok: true, selected, via }` (the selected licenses, and the entries that allowed them) or
 * `{ ok: false, rule, reasons }`, where `rule` is the first broken rule in LICENSE_RULES order.
 */
export function judgeLicense(expression, policy, options = {}) {
    const use = options.use ?? 'incorporated';
    if (!USES.includes(use)) {
        throw new Error(`Unknown use ${String(use)}`);
    }
    const incorporated = use === 'incorporated' || options.ported === true;
    if (typeof expression !== 'string' || expression.trim().length === 0) {
        return { ok: false, rule: 'license-undeclared', reasons: ['no license is declared'] };
    }
    const tree = parseExpression(expression);
    if (tree === undefined) {
        return { ok: false, rule: 'license-unparseable', reasons: [`${expression} is not an SPDX expression`] };
    }
    const reasons = [];
    const rules = [];
    // Anywhere in the expression, selected or not.
    for (const leaf of leaves(tree)) {
        const license = leaf.license.replace(/\+$/u, '');
        const kind = licenseClass(license, policy);
        if (kind === 'banned') {
            rules.push('license-banned');
            reasons.push(`${license} is banned anywhere in an expression`);
        } else if (kind === 'unknown') {
            rules.push('license-unknown');
            reasons.push(`${license} is in no class of the policy`);
        } else if (kind === 'alternativeOnly' && options.ported === true) {
            // Ported code takes nothing that awaits the owner's class, not even as an unselected alternative.
            rules.push('license-unknown');
            reasons.push(`${license} awaits the owner's class, and ported code takes no unclassified license`);
        }
        if (leaf.exception !== undefined && options.ported === true) {
            rules.push('license-unknown');
            reasons.push(`ported code takes no license exception, not ${leaf.license} WITH ${leaf.exception}`);
        } else if (leaf.exception !== undefined) {
            const exceptionKind = exceptionClass(leaf.exception, policy);
            if (exceptionKind === 'banned') {
                rules.push('license-banned');
                reasons.push(`the exception ${leaf.exception} is banned anywhere in an expression`);
            } else if (exceptionKind === 'unknown') {
                rules.push('license-unknown');
                reasons.push(`the exception ${leaf.exception} is in no class of the policy`);
            }
        }
    }
    if (rules.length > 0) {
        return { ok: false, rule: firstRule(rules), reasons: [...new Set(reasons)] };
    }
    /** Every allowed way to satisfy `node`: the licenses it selects, whether one is conditional, and the entries used. */
    function choices(node) {
        if (node.or !== undefined) {
            return node.or.flatMap(choices);
        }
        if (node.and !== undefined) {
            let combined = [{ licenses: [], conditional: false, via: [] }];
            for (const item of node.and) {
                const right = choices(item);
                combined = combined.flatMap((left) =>
                    right.map((option) => ({
                        licenses: [...new Set([...left.licenses, ...option.licenses])].sort(compareStrings),
                        conditional: left.conditional || option.conditional,
                        via: [...left.via, ...option.via],
                    })),
                );
            }
            return combined;
        }
        const license = node.license.replace(/\+$/u, '');
        const selected = node.exception === undefined ? license : `${license} WITH ${node.exception}`;
        const kind = licenseClass(license, policy);
        if (kind === 'alternativeOnly') {
            rules.push('license-unknown');
            reasons.push(`${license} may only be an alternative that is not selected (it awaits the owner's class)`);
            return [];
        }
        if (kind === 'permissive') {
            if (isCcBy(license) && options.data !== true) {
                // Code should carry a software license, so CC-BY is never selected for code; a ccByOnCode entry (the
                // owner's approval) is the only exception, and ported code never takes one.
                const entry = options.ported === true ? undefined : options.ccByOnCode?.(license);
                if (entry === undefined) {
                    rules.push('cc-by-on-code');
                    const why = (options.codeReasons ?? []).length > 0 ? `: ${options.codeReasons.join('; ')}` : '';
                    reasons.push(
                        `${license} is not selected for code${why}: code should carry a software license, so CC-BY is never selected for code`,
                    );
                    return [];
                }
                return [{ licenses: [selected], conditional: false, via: [`ccByOnCode ${entry.component}`] }];
            }
            return [{ licenses: [selected], conditional: false, via: [] }];
        }
        // Conditional: weak copyleft or share-alike.
        if (!incorporated) {
            return [{ licenses: [selected], conditional: true, via: [] }];
        }
        if (options.ported === true) {
            rules.push('copyleft-incorporated');
            reasons.push(`${license} is weak copyleft or share-alike, and ported code can have no exception`);
            return [];
        }
        const entry = options.copyleftException?.(license);
        if (entry !== undefined) {
            return [{ licenses: [selected], conditional: true, via: [`copyleftException ${entry.component}`] }];
        }
        const stale = options.staleException?.(license);
        if (stale !== undefined) {
            rules.push('entry-stale');
            reasons.push(
                `${license} is incorporated under the copyleftExceptions entry ${stale.component}, which is pinned to another version or checksum`,
            );
            return [];
        }
        rules.push('copyleft-incorporated');
        reasons.push(`${license} is weak copyleft or share-alike, incorporated, with no copyleftExceptions entry`);
        return [];
    }
    const allowed = choices(tree).sort((a, b) => compareChoices(a, b, policy, options.hasText));
    if (allowed.length === 0) {
        return { ok: false, rule: firstRule(rules), reasons: [...new Set(reasons)] };
    }
    return { ok: true, selected: allowed[0].licenses, via: allowed[0].via };
}

/**
 * The selected licenses of a component, or an Error naming the component and the broken rule: judgeLicense for
 * callers that stop at the first refusal (the notices generators).
 */
export function selectLicenses(expression, policy, component, options = {}) {
    const verdict = judgeLicense(expression, policy, options);
    if (!verdict.ok) {
        const error = new Error(
            `${component}: ${verdict.rule}: ${verdict.reasons.join('; ')} (declared ${String(expression)})`,
        );
        error.rule = verdict.rule;
        throw error;
    }
    return verdict.selected;
}

const DATE = /^[0-9]{4}-(?:0[1-9]|1[0-2])-(?:0[1-9]|[12][0-9]|3[01])$/u;
const ENTRY_SCHEMAS = Object.freeze({
    copyleftExceptions: 'copyleftExceptionSchema',
    resolutions: 'resolutionSchema',
    ccByOnCode: 'ccByOnCodeSchema',
});
export const ENTRY_LISTS = Object.freeze(Object.keys(ENTRY_SCHEMAS));

/**
 * Why a copyleftExceptions, resolutions or ccByOnCode entry is incomplete or malformed (`kind` names the list), or
 * nothing when it is complete. Every field of the list's schema is required and must be a non-empty string; no other
 * field is allowed; `component` is `name@version`, `ecosystem` npm or cargo, and `approved` a YYYY-MM-DD date.
 */
export function entryProblems(kind, entry, policy) {
    const schema = ENTRY_SCHEMAS[kind];
    if (schema === undefined) {
        throw new Error(`Unknown entry list ${kind}`);
    }
    if (entry === null || typeof entry !== 'object' || Array.isArray(entry)) {
        return [`${kind} entry is not an object`];
    }
    const fields = Object.keys(policy[schema].fields);
    const name = String(entry.component);
    const problems = [];
    for (const field of fields) {
        if (typeof entry[field] !== 'string' || entry[field].trim().length === 0) {
            problems.push(`${kind} entry ${name} has no ${field}`);
        }
    }
    for (const field of Object.keys(entry)) {
        if (!fields.includes(field)) {
            problems.push(`${kind} entry ${name} has an unknown field ${field}`);
        }
    }
    if (typeof entry.component === 'string' && !/^(?:@[^/@]+\/)?[^/@]+@[^@]+$/u.test(entry.component)) {
        problems.push(`${kind} entry ${name} does not name name@version`);
    }
    if (typeof entry.ecosystem === 'string' && !['npm', 'cargo'].includes(entry.ecosystem)) {
        problems.push(`${kind} entry ${name} has ecosystem ${entry.ecosystem}, not npm or cargo`);
    }
    if (typeof entry.approved === 'string' && !DATE.test(entry.approved)) {
        problems.push(`${kind} entry ${name} has approval date ${entry.approved}, not YYYY-MM-DD`);
    }
    if (
        kind === 'copyleftExceptions' &&
        typeof entry.license === 'string' &&
        licenseClass(entry.license, policy) !== 'conditional'
    ) {
        problems.push(`copyleftExceptions entry ${name} names ${entry.license}, which is not a conditional license`);
    }
    if (kind === 'ccByOnCode' && typeof entry.license === 'string' && !isCcBy(entry.license)) {
        problems.push(`ccByOnCode entry ${name} names ${entry.license}, which is not CC-BY`);
    }
    if (
        kind === 'resolutions' &&
        typeof entry.problem === 'string' &&
        !['license-undeclared', 'license-contradiction'].includes(entry.problem)
    ) {
        problems.push(`resolutions entry ${name} has problem ${entry.problem}`);
    }
    return problems;
}

function entryName(entry) {
    const component = String(entry.component);
    return component.slice(0, component.lastIndexOf('@'));
}

/**
 * The entry of list `kind` pinned to exactly a component (`ecosystem`, `name`, `version`, `checksum`) and, when given,
 * `license`: only an exact match of all of them applies.
 */
export function entryFor(policy, kind, component, license) {
    return policy[kind].find(
        (entry) =>
            entry.ecosystem === component.ecosystem &&
            entry.component === `${component.name}@${component.version}` &&
            entry.checksum === component.checksum &&
            (license === undefined || entry.license === license),
    );
}

/** An entry of list `kind` for the component's name (and `license`) that is pinned to another version or checksum. */
export function staleEntryFor(policy, kind, component, license) {
    return policy[kind].find(
        (entry) =>
            entry.ecosystem === component.ecosystem &&
            entryName(entry) === component.name &&
            (entry.component !== `${component.name}@${component.version}` || entry.checksum !== component.checksum) &&
            (license === undefined || entry.license === license),
    );
}

/** The licenses whose text markers all appear in `text`, whitespace collapsed (a family such as CC-BY stands for each version). */
export function detectLicenses(text, policy) {
    const normalized = text.replace(/\s+/gu, ' ');
    return Object.entries(policy.licenseTexts.markers)
        .filter(([, markers]) => markers.every((marker) => normalized.includes(marker)))
        .map(([id]) => id)
        .sort(compareStrings);
}

/** The marker key of a declared identifier: itself, or its family (CC-BY-4.0 is CC-BY). */
export function markerKey(identifier, policy) {
    const id = identifier.split(' WITH ')[0].replace(/\+$/u, '');
    if (Object.hasOwn(policy.licenseTexts.markers, id)) {
        return id;
    }
    const family = Object.entries(policy.licenseTexts.families).find(
        ([name, pattern]) => name !== 'description' && new RegExp(pattern, 'u').test(id),
    );
    return family?.[0];
}

/**
 * Why a component's license files contradict its declared expression, or nothing. `texts` are `[name, text]` pairs of
 * its license files (not NOTICE files). A file detected as some license that the expression does not name contradicts
 * it; and every selected license must have a file with its complete text.
 */
export function contradictionProblems(expression, selected, texts, policy) {
    const tree = parseExpression(expression);
    const declared = new Set(tree === undefined ? [] : leaves(tree).map((leaf) => markerKey(leaf.license, policy)));
    const problems = [];
    for (const [name, text] of texts) {
        const detected = detectLicenses(text, policy);
        if (detected.length > 0 && !detected.some((id) => declared.has(id))) {
            problems.push(`${name} is ${detected.join(' or ')} text, which ${expression} does not name`);
        }
    }
    for (const license of selected) {
        const key = markerKey(license, policy);
        if (key === undefined || !texts.some(([, text]) => detectLicenses(text, policy).includes(key))) {
            problems.push(`no license file has the complete ${license} text`);
        }
    }
    return problems;
}
