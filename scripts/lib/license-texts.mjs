// Whether a license or notice text holds a license's complete terms, read against the SPDX license list
// (scripts/lib/spdx-templates/, the templates of license-list-data at the tag PROVENANCE.json pins), by the SPDX matching
// guidelines (https://spdx.github.io/spdx-spec/v2.3/license-matching-guidelines-and-templates/): case, whitespace,
// quotes, dashes, `(c)`/`©`, `http`/`https` and a few equivalent spellings are not significant; a template's variable
// parts match their pattern and its optional parts may be absent; everything else must be there, in order. The matcher
// is the third-party IP evaluator's (release/third-party-ip/texts.mjs on its branch).
import { createHash } from 'node:crypto';
import { readFileSync } from 'node:fs';
import { join } from 'node:path';

export const TEMPLATES = join(import.meta.dirname, 'spdx-templates');

let recorded;
function provenance() {
    recorded ??= JSON.parse(readFileSync(join(TEMPLATES, 'PROVENANCE.json'), 'utf8'));
    return recorded;
}

/** The SPDX license list version the templates are of. */
export function licenseListVersion() {
    return provenance().licenseListVersion;
}

/** SPDX's equivalent words (a subset of equivalentwords.txt that license files actually vary in). */
const EQUIVALENT = [
    [/\blicence\b/gu, 'license'],
    [/\blicences\b/gu, 'licenses'],
    [/\backnowledgement/gu, 'acknowledgment'],
    [/\bsublicence\b/gu, 'sublicense'],
    [/\bcopyright holder\b/gu, 'copyright owner'],
    [/\bhttps:\/\//gu, 'http://'],
];

/**
 * The text as the matcher compares it: lower case, every quote one `'`, every dash one `-`, `(c)`/`©` as `copyright`,
 * equivalent words folded, and no whitespace, markdown emphasis or comment leaders at all.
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

/** The template's tokens: literals, `variable` (with its pattern) and the optional-part brackets. */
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

/** A template's variable pattern for normalized text: whitespace gone, unbounded repetition bounded. */
function variablePattern(java) {
    return java
        .replaceAll(/\\s[+*]?/gu, '')
        .replaceAll(/ /gu, '')
        .replaceAll(/\(\?i\)/gu, '')
        .replaceAll(/\.\+/gu, '.{1,2000}')
        .replaceAll(/\.\*/gu, '.{0,2000}');
}

/** Drops what a template may start with freely (a variable, an optional part): a containment search ignores it. */
function trimStart(list) {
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

function reversed(list) {
    return [...list]
        .reverse()
        .map((token) =>
            token.beginOptional ? { endOptional: true } : token.endOptional ? { beginOptional: true } : token,
        );
}

const compiled = new Map();

/** The compiled template of `id` ({ pattern, required literals }), or undefined when there is none. */
function templateOf(id) {
    if (!compiled.has(id)) {
        const entry = provenance().files[`${id}.template.txt`];
        if (entry === undefined) {
            compiled.set(id, undefined);
            return undefined;
        }
        const bytes = readFileSync(join(TEMPLATES, `${id}.template.txt`));
        if (createHash('sha256').update(bytes).digest('hex') !== entry.sha256) {
            throw new Error(`scripts/lib/spdx-templates/${id}.template.txt is not of its recorded SHA-256`);
        }
        const parts = tokens(bytes.toString('utf8')).filter(
            (token) => token.literal === undefined || normalize(token.literal) !== '',
        );
        const trimmed = reversed(trimStart(reversed(trimStart(parts))));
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
                source += `(?:${variable}${/^\.\{\d*,\d+\}$/u.test(variable) ? '?' : ''})`;
            }
        }
        compiled.set(id, { pattern: new RegExp(source, 'isu'), required });
    }
    return compiled.get(id);
}

function matches(template, normalized) {
    return (
        template !== undefined &&
        template.required.every((literal) => normalized.includes(literal)) &&
        template.pattern.test(normalized)
    );
}

/** Whether `text` holds the complete terms of `id`, by its SPDX template; false when the list has no template for it. */
export function hasCompleteText(id, text) {
    return matches(templateOf(id.split(' WITH ')[0].replace(/\+$/u, '')), normalize(text));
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
