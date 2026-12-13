// REUSE-IgnoreStart (this module reads SPDX-License-Identifier lines, and names them)
// What a license, notice or source file says, read against the SPDX license list (release/third-party-ip/
// spdx-templates/, the templates of license-list-data at the tag PROVENANCE.json pins, for every identifier the policy
// can select):
// - `completeLicenses(text)`: the identifiers whose complete terms the text holds, by the SPDX matching guidelines
//   (https://spdx.github.io/spdx-spec/v2.3/license-matching-guidelines-and-templates/): case, whitespace, quotes,
//   dashes, `(c)`/`©`, `http`/`https` and a few equivalent spellings are not significant; a template's variable parts
//   (`<<var;...;match=...>>`) match their pattern and its optional parts (`<<beginOptional>>`) may be absent. The
//   template must be found whole within the text, which may hold more (copyright lines, a second license);
// - `licenseTitles(text, policy)`: the license families whose title line the text has (GNU GPL, Business Source
//   License, ...), including those the policy bans, so a banned text is named rather than passed over;
// - `spdxLines(text)`: the expressions of its `SPDX-License-Identifier:` lines;
// - `hasCopyrightLine(text)`: whether it has a copyright or attribution line of its own (not the license's wording).
import { createHash } from 'node:crypto';
import { readFileSync, readdirSync } from 'node:fs';
import { join } from 'node:path';

import { exceptionClass, leaves, licenseClass, parseExpression } from './licenses.mjs';

export const TEMPLATES = join(import.meta.dirname, 'spdx-templates');

/** The PROVENANCE.json of the templates, each checked against its recorded SHA-256 when first read. */
function provenance() {
    return JSON.parse(readFileSync(join(TEMPLATES, 'PROVENANCE.json'), 'utf8'));
}

/** SPDX's equivalent words (a subset of equivalentwords.txt that license files actually vary in). */
const EQUIVALENT = [
    [/\blicence\b/gu, 'license'],
    [/\blicences\b/gu, 'licenses'],
    [/\backnowledgement/gu, 'acknowledgment'],
    [/\bnon-commercial\b/gu, 'noncommercial'],
    [/\bsublicence\b/gu, 'sublicense'],
    [/\bper cent\b/gu, 'percent'],
    [/\bcopyright holder\b/gu, 'copyright owner'],
    [/\bhttps:\/\//gu, 'http://'],
];

/**
 * The text as the matcher compares it: lower case, every quote one `'`, every dash one `-`, `(c)`/`©` as `copyright`,
 * equivalent words folded, and no whitespace, markdown emphasis or comment leaders at all (SPDX ignores whitespace and
 * markup; dropping it, rather than collapsing it, also lets a template's ` ) ` match `)`).
 */
export function normalize(text) {
    let folded = text
        .normalize('NFKC')
        .toLowerCase()
        .replaceAll(/[‘’‚‛“”„‟«»‹›"`´]/gu, "'")
        .replaceAll("''", "'")
        .replaceAll(/[‐-―−]/gu, '-')
        .replaceAll(/\(c\)|©/gu, 'copyright');
    for (const [pattern, replacement] of EQUIVALENT) {
        folded = folded.replaceAll(pattern, replacement);
    }
    return folded.replaceAll(/^[ \t]*(?:\/\/+|#+|\*+|;+|--)[ \t]?/gmu, '').replaceAll(/[*_]{1,3}|\s+/gu, '');
}

/** The template text's tokens: literals, `var` (with its Java pattern) and the optional-part brackets. */
function tokens(template) {
    const result = [];
    const pattern = /<<(?:(beginOptional|endOptional)(?:;[^>]*)?|var;((?:[a-zA-Z]+="(?:[^"\\]|\\.)*";?)+))>>/gu;
    let last = 0;
    for (const match of template.matchAll(pattern)) {
        result.push({ literal: template.slice(last, match.index) });
        if (match[1] !== undefined) {
            result.push({ [match[1]]: true });
        } else {
            const variable = /match="((?:[^"\\]|\\.)*)"/u.exec(match[2]);
            result.push({ variable: variable === null ? '.{0,2000}' : variable[1] });
        }
        last = match.index + match[0].length;
    }
    result.push({ literal: template.slice(last) });
    return result;
}

function escape(text) {
    return text.replaceAll(/[.*+?^${}()|[\]\\]/gu, '\\$&');
}

/** A template's variable pattern for normalized text: whitespace gone, so `\s+` may match nothing. */
function variablePattern(java) {
    const pattern = java
        .replaceAll(/\\s[+*]?/gu, '')
        .replaceAll(/ /gu, '')
        .replaceAll(/\(\?i\)/gu, '');
    // Bound any unbounded repetition, so a template cannot make the search quadratic past a license's length.
    return pattern.replaceAll(/\.\+/gu, '.{1,2000}').replaceAll(/\.\*/gu, '.{0,2000}');
}

const compiled = new Map();

/**
 * The compiled template of `id` ({ pattern, required: the literals it must contain }), or undefined when the list has
 * no template for it.
 */
export function templateRegExp(id) {
    if (!compiled.has(id)) {
        const recorded = provenance().files[`${id}.template.txt`];
        if (recorded === undefined) {
            compiled.set(id, undefined);
            return undefined;
        }
        const bytes = readFileSync(join(TEMPLATES, `${id}.template.txt`));
        const digest = createHash('sha256').update(bytes).digest('hex');
        if (digest !== recorded.sha256) {
            throw new Error(`spdx-templates/${id}.template.txt is not of its recorded SHA-256`);
        }
        const parts = tokens(bytes.toString('utf8')).filter(
            (token) => token.literal === undefined || normalize(token.literal) !== '',
        );
        // A containment search makes what a template may start or end with freely (a variable, an optional part)
        // irrelevant: drop it, so the search does not try every offset against `.{0,5000}`.
        function trim(list) {
            const out = [...list];
            for (;;) {
                if (out[0]?.variable !== undefined) {
                    out.shift();
                } else if (out[0]?.beginOptional) {
                    let depth = 0;
                    let end = 0;
                    for (; end < out.length; end += 1) {
                        depth += out[end].beginOptional ? 1 : out[end].endOptional ? -1 : 0;
                        if (depth === 0) {
                            break;
                        }
                    }
                    out.splice(0, end + 1);
                } else {
                    return out;
                }
            }
        }
        const trimmed = trim(
            trim(parts)
                .reverse()
                .map((token) =>
                    token.beginOptional ? { endOptional: true } : token.endOptional ? { beginOptional: true } : token,
                ),
        )
            .reverse()
            .map((token) =>
                token.beginOptional ? { endOptional: true } : token.endOptional ? { beginOptional: true } : token,
            );
        let source = '';
        const required = [];
        let depth = 0;
        for (const token of trimmed) {
            if (token.literal !== undefined) {
                const literal = normalize(token.literal);
                source += escape(literal);
                if (depth === 0 && literal.length >= 12) {
                    required.push(literal);
                }
            } else if (token.beginOptional) {
                depth += 1;
                source += '(?:';
            } else if (token.endOptional) {
                depth -= 1;
                source += ')?';
            } else {
                const variable = variablePattern(token.variable);
                // Free text between two literals: as little of it as the next literal allows.
                source += `(?:${variable}${/^\.\{\d*,\d+\}$/u.test(variable) ? '?' : ''})`;
            }
        }
        compiled.set(id, { pattern: new RegExp(source, 'isu'), required });
    }
    return compiled.get(id);
}

/** Whether the compiled template matches normalized text: its required literals first, then the expression. */
function matches(template, normalized) {
    return (
        template !== undefined &&
        template.required.every((literal) => normalized.includes(literal)) &&
        template.pattern.test(normalized)
    );
}

/** Every identifier with a template. */
export function templateIdentifiers() {
    return readdirSync(TEMPLATES)
        .filter((name) => name.endsWith('.template.txt'))
        .map((name) => name.slice(0, -'.template.txt'.length))
        .sort();
}

/** Whether `text` holds the complete terms of `id`, by its SPDX template. */
export function hasCompleteText(id, text) {
    return matches(templateRegExp(id.split(' WITH ')[0].replace(/\+$/u, '')), normalize(text));
}

/** The identifiers whose complete terms `text` holds. */
export function completeLicenses(text) {
    const normalized = normalize(text);
    return templateIdentifiers().filter((id) => matches(templateRegExp(id), normalized));
}

/**
 * The license families whose title `text` has as a line of its own (policy.licenseTexts.titles), each as its
 * representative identifier, which the policy then classes. A title line is the title alone, with at most a version,
 * "International" and "Public License" after it, so a family named in passing in another license's text (the MPL
 * names the GNU GPL) is not found, and "GNU LESSER GENERAL PUBLIC LICENSE" is not the GNU GPL's title.
 */
export function licenseTitles(text, policy) {
    const lines = text
        .normalize('NFKC')
        .split(/\r?\n/u)
        .map((line) =>
            line
                .replaceAll(/[#*=_"\u201c\u201d]+/gu, ' ')
                .replaceAll(/\s+/gu, ' ')
                .trim(),
        )
        .filter((line) => line.length > 0 && line.length <= 120);
    const found = [];
    for (const { family, identifier, title } of policy.licenseTexts.titles) {
        const pattern = new RegExp(
            `^(?:the )?${title}(?:,?\\s*(?:version |v\\.? ?)?[0-9][0-9.]*(?:,? .{0,40})?)?(?: international)?(?: public licen[cs]e)?[ .:,]*$`,
            'iu',
        );
        if (lines.some((line) => pattern.test(line))) {
            found.push({ family, identifier });
        }
    }
    return found;
}

/** The pinned SPDX license identifiers (policy.spdxLicenseList), read from the installed package. */
let spdxIdentifiers;
function knownIdentifiers(policy) {
    if (spdxIdentifiers === undefined) {
        const { package: name, version } = policy.spdxLicenseList;
        const root = join(import.meta.dirname, '..', '..');
        spdxIdentifiers = JSON.parse(
            readFileSync(
                join(root, 'node_modules', '.pnpm', `${name}@${version}`, 'node_modules', name, 'index.json'),
                'utf8',
            ),
        );
    }
    return spdxIdentifiers;
}

/**
 * The licenses a short pointer file names ("This project is dual-licensed under the Unlicense and MIT licenses",
 * "MIT OR Apache-2.0"): SPDX identifiers of the pinned list written as such, and the names of policy.licenseTexts.names.
 */
export function namedLicenses(text, policy) {
    const found = new Set();
    for (const id of knownIdentifiers(policy)) {
        const escaped = id.replaceAll(/[.*+?^${}()|[\]\\]/gu, '\\$&');
        if (new RegExp(`(?<![\\w.-])${escaped}(?![\\w-]|\\.[0-9])`, 'u').test(text)) {
            found.add(id);
        }
    }
    for (const { identifier, pattern } of policy.licenseTexts.names) {
        if (new RegExp(pattern, 'iu').test(text)) {
            found.add(identifier);
        }
    }
    // A name that is a prefix of a more specific one found (W3C in "W3C Software and Document License") is that one.
    return [...found].filter((id) => ![...found].some((other) => other.startsWith(`${id}-`))).sort();
}

/** The expressions of the `SPDX-License-Identifier:` lines of `text`. */
export function spdxLines(text) {
    // An expression's characters only: the line may be inside a string or a comment of a source file.
    return [...text.matchAll(/SPDX-License-Identifier:[ \t]*([A-Za-z0-9.+:() -]*)/gu)]
        .map((match) => match[1].replace(/\s*-->?\s*$|\s*-\s*$/u, '').trim())
        .filter((expression) => expression.length > 0);
}

/**
 * Whether `text` has a copyright or attribution line of its own: `Copyright`, `(c)` or `©` followed by a year or a
 * name, which is not the license's own wording ("the above copyright notice", "copyright holders").
 */
export function hasCopyrightLine(text) {
    return text.split(/\r?\n/u).some((line) => {
        const trimmed = line.trim();
        if (
            /copyright (?:notice|holders?|owners?|and permission|law|license|statement)|<year>|\[year\]|\[yyyy\]/iu.test(
                trimmed,
            )
        ) {
            return false;
        }
        return /(?:^|\W)(?:copyright|\(c\)|©)\s*(?:\(c\)|©)?\s*(?:[0-9]{4}|[A-Za-z][\w.-]+)/iu.test(trimmed);
    });
}

/** A license, notice or source file name the policy reads as license-like: LICENSE*, COPYING*, NOTICE*, COPYRIGHT*. */
export const LICENSE_LIKE = /^(?:[0-9]+-)?(?:licen[cs]e|copying|copyright|notice|unlicense)(?:[._-].*)?$/iu;
const NOTICE_LIKE = /^(?:[0-9]+-)?(?:notice|copyright)(?:[._-].*)?$/iu;

/** The family of an identifier, to compare a text with a declaration: LGPL-2.1-only, LGPL-3.0-or-later: LGPL. */
function family(id) {
    return id
        .replace(/\+$/u, '')
        .replace(/-(?:only|or-later)$/u, '')
        .replace(/-?[0-9].*$/u, '');
}

/**
 * The problems of a component's license, notice and source files, each `{ rule, reason }`, and what each license-like
 * file was read as (`identified`). `files` are `{ name, bytes, own, source }`: `own` for the component's own license
 * files (top level, or directly in licenses/), `source` for a file that is not a license or notice file (only its
 * SPDX lines are read). `declared` is the effective expression, `selected` its selection; `incorporated`, `ported` and
 * `copyleftException(license)` judge a conditional license a secondary text or an SPDX line names.
 * - Every file: an SPDX-License-Identifier line, and every license-like file's title, are classed: banned
 *   (`license-banned`), in no class (`license-unknown`), conditional and incorporated without an exception
 *   (`copyleft-incorporated`); for ported code, awaiting a class too (`license-unknown`).
 * - A license-like file that is not a NOTICE or COPYRIGHT file must be identified: by an SPDX template (complete
 *   terms), a title, or, for a short pointer file, the licenses it names. One identified as nothing is refused
 *   (`license-unknown`); an own file identified only as licenses the declaration does not name contradicts it
 *   (`license-contradiction`).
 * - Every selected license must have its complete terms in a file (`license-text-missing`), and one of
 *   policy.licenseTexts.needsCopyright a copyright line among the license and notice files (`license-text-missing`).
 */
export function licenseFileProblems({ declared, selected, files, policy, incorporated, ported, copyleftException }) {
    const problems = [];
    const identified = [];
    const tree = parseExpression(declared ?? '');
    const declaredLeaves = tree === undefined ? [] : leaves(tree).map((leaf) => leaf.license.replace(/\+$/u, ''));
    const declaredFamilies = new Set(declaredLeaves.map((id) => family(id)));
    function judge(id, where) {
        const kind = licenseClass(id, policy);
        if (kind === 'banned') {
            problems.push({ rule: 'license-banned', reason: `${where} names ${id}, which is banned` });
        } else if (kind === 'unknown') {
            problems.push({
                rule: 'license-unknown',
                reason: `${where} names ${id}, which is in no class of the policy`,
            });
        } else if (kind === 'alternativeOnly' && ported) {
            problems.push({ rule: 'license-unknown', reason: `${where} names ${id}, which awaits the owner's class` });
        } else if (
            kind === 'conditional' &&
            incorporated &&
            !declaredLeaves.includes(id) &&
            copyleftException?.(id) === undefined
        ) {
            problems.push({
                rule: 'copyleft-incorporated',
                reason: `${where} names ${id}, weak copyleft or share-alike, and the component is incorporated`,
            });
        }
    }
    for (const file of files) {
        const text = file.bytes.toString('utf8');
        const base = file.name
            .replace(/^(?:kept|standard) /u, '')
            .split('/')
            .at(-1);
        for (const expression of spdxLines(text)) {
            const parsed = parseExpression(expression);
            if (parsed === undefined) {
                problems.push({
                    rule: 'license-unknown',
                    reason: `${file.name} has the SPDX-License-Identifier ${expression}, which is not an SPDX expression`,
                });
                continue;
            }
            for (const leaf of leaves(parsed)) {
                judge(leaf.license.replace(/\+$/u, ''), `the SPDX-License-Identifier line of ${file.name}`);
                if (leaf.exception !== undefined && exceptionClass(leaf.exception, policy) !== 'allowed') {
                    problems.push({
                        rule:
                            exceptionClass(leaf.exception, policy) === 'banned' ? 'license-banned' : 'license-unknown',
                        reason: `${file.name} names the exception ${leaf.exception}, which the policy does not allow`,
                    });
                }
            }
        }
        if (file.source) {
            continue;
        }
        const titles = licenseTitles(text, policy).map((title) => title.identifier);
        const licenseLike = LICENSE_LIKE.test(base) || file.name.startsWith('standard ');
        if (!licenseLike) {
            for (const id of titles) {
                judge(id, `${file.name} (a ${id} text)`);
            }
            continue;
        }
        if (NOTICE_LIKE.test(base)) {
            for (const id of titles) {
                judge(id, `the notice ${file.name}`);
            }
            identified.push({ name: file.name, as: 'notice' });
            continue;
        }
        const complete = completeLicenses(text);
        let ids = [...new Set([...complete, ...titles])];
        let how = complete.length > 0 ? 'template' : 'title';
        if (ids.length === 0 && text.length <= 2000) {
            ids = namedLicenses(text, policy);
            how = 'names';
        }
        identified.push({ name: file.name, as: ids.length === 0 ? 'unclassified' : how, licenses: ids });
        if (ids.length === 0) {
            problems.push({
                rule: 'license-unknown',
                reason: `${file.name} is a license file in no class: no SPDX template, license title or license name matches it`,
            });
            continue;
        }
        // A text in no class or of a banned family is refused as such, own or not; an own text of allowed licenses
        // must be of one the declaration names.
        const refused = ids.filter((id) => ['banned', 'unknown'].includes(licenseClass(id, policy)));
        if (refused.length > 0) {
            for (const id of refused) {
                judge(id, file.name);
            }
        } else if (file.own) {
            if (!ids.some((id) => declaredLeaves.includes(id) || declaredFamilies.has(family(id)))) {
                problems.push({
                    rule: 'license-contradiction',
                    reason: `${file.name} is ${ids.join(' or ')} text, which ${String(declared)} does not name`,
                });
            }
        } else {
            for (const id of ids) {
                judge(id, file.name);
            }
        }
    }
    const texts = files.filter(
        (file) =>
            !file.source &&
            !NOTICE_LIKE.test(
                file.name
                    .replace(/^(?:kept|standard) /u, '')
                    .split('/')
                    .at(-1),
            ),
    );
    for (const license of selected ?? []) {
        const id = license.split(' WITH ')[0];
        if (!texts.some((file) => hasCompleteText(id, file.bytes.toString('utf8')))) {
            problems.push({
                rule: 'license-text-missing',
                reason: `no license file has the complete ${id} terms (its SPDX template, list ${provenance().licenseListVersion})`,
            });
        }
        if (
            policy.licenseTexts.needsCopyright.includes(id) &&
            !files.some((file) => !file.source && hasCopyrightLine(file.bytes.toString('utf8')))
        ) {
            problems.push({
                rule: 'license-text-missing',
                reason: `${id} requires keeping the copyright notice, and no license or notice file has a copyright line`,
            });
        }
    }
    return { problems, identified };
}
// REUSE-IgnoreEnd
