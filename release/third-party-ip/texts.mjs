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
// - `residual(text, ids)`: what of it those templates (with what they may start and end with, and each variable part
//   only as one short clause) do not explain, less bare copyright statements, and the SHA-256 of it normalized, which
//   only a reviewed text (policy.reviewedTexts) explains.
import { createHash } from 'node:crypto';
import { readFileSync, readdirSync } from 'node:fs';
import { join } from 'node:path';

import { canonicalExpression, exceptionClass, leaves, licenseClass, parseExpression } from './licenses.mjs';

export const TEMPLATES = join(import.meta.dirname, 'spdx-templates');

/** The PROVENANCE.json of the templates, each checked against its recorded SHA-256 when first read. */
function provenance() {
    return JSON.parse(readFileSync(join(TEMPLATES, 'PROVENANCE.json'), 'utf8'));
}

/** SPDX's equivalent words (a subset of equivalentwords.txt that license files actually vary in), within one word. */
const EQUIVALENT = [
    [/(?<![a-z])licence(s?)(?![a-z])/gu, 'license$1'],
    [/(?<![a-z])acknowledgement/gu, 'acknowledgment'],
    [/(?<![a-z])non-commercial(?![a-z])/gu, 'noncommercial'],
    [/(?<![a-z])sublicence(?![a-z])/gu, 'sublicense'],
    [/(?<![a-z])https:\/\//gu, 'http://'],
];
/** A comment leader at the start of a line (`//`, `#`, ` * `, `;`, `--`), which SPDX ignores. */
const LEADER = /^[ \t]*(?:\/\/+|#+|\*+|;+|--)[ \t]?/u;

/** One word as the matcher compares it. */
function foldWord(word) {
    let folded = word
        .toLowerCase()
        .replaceAll(/[‘’‚‛“”„‟«»‹›"`´]/gu, "'")
        .replaceAll("''", "'")
        .replaceAll(/[‐-―−]/gu, '-')
        .replaceAll(/\(c\)|©/gu, 'copyright')
        // A placeholder's brackets: `{yyyy}` is `[yyyy]`.
        .replaceAll('{', '[')
        .replaceAll('}', ']');
    for (const [pattern, replacement] of EQUIVALENT) {
        folded = folded.replaceAll(pattern, replacement);
    }
    return folded.replaceAll(/[*_]{1,3}/gu, '');
}

/**
 * The words of `text`, each `{ raw, line, norm, start, end }`: as written, its line, as the matcher compares it (see
 * normalize), and the span of `norm` in the normalized text, so what a template match covers maps back to words.
 */
export function textWords(text) {
    const words = [];
    text.normalize('NFKC')
        .split(/\r?\n/u)
        .forEach((line, index) => {
            for (const raw of line.replace(LEADER, '').split(/\s+/u)) {
                if (raw.length > 0) {
                    words.push({ raw, line: index, norm: foldWord(raw) });
                }
            }
        });
    // The equivalents of two words: "per cent" is "percent", "copyright holder" "copyright owner".
    for (let index = 0; index + 1 < words.length; index += 1) {
        if (words[index].norm === 'per' && /^cent\b/u.test(words[index + 1].norm)) {
            words[index].norm = 'percent';
            words[index + 1].norm = words[index + 1].norm.slice(4);
        } else if (words[index].norm.endsWith('copyright') && /^holder/u.test(words[index + 1].norm)) {
            words[index + 1].norm = words[index + 1].norm.replace(/^holder/u, 'owner');
        }
    }
    let offset = 0;
    for (const word of words) {
        word.start = offset;
        offset += word.norm.length;
        word.end = offset;
    }
    return words;
}

/**
 * The text as the matcher compares it: lower case, every quote one `'`, every dash one `-`, `(c)`/`©` as `copyright`,
 * equivalent words folded, and no whitespace, markdown emphasis or comment leaders at all (SPDX ignores whitespace and
 * markup; dropping it, rather than collapsing it, also lets a template's ` ) ` match `)`).
 */
export function normalize(text) {
    return textWords(text)
        .map((word) => word.norm)
        .join('');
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
            const original = /original="((?:[^"\\]|\\.)*)"/u.exec(match[2]);
            result.push({ variable: variable === null ? '.{0,2000}' : variable[1], original: original?.[1] ?? '' });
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
        // irrelevant to whether it matches: drop it, so the search does not try every offset against `.{0,5000}`.
        // What it ends with is kept apart (`tail`), to find how far a match extends (the GNU GPL the LGPL-3.0 text
        // carries after its own terms); what it starts with is not, so text before the terms stays unexplained.
        function lead(list) {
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
        function flip(list) {
            return [...list]
                .reverse()
                .map((token) =>
                    token.beginOptional ? { endOptional: true } : token.endOptional ? { beginOptional: true } : token,
                );
        }
        // Variable parts are numbered across the template (a match's group names are unique in it), each with the
        // words it may take besides names (wordsOfVariable).
        let variables = 0;
        const vocabularies = new Map();
        const afterLead = lead(parts);
        const core = flip(lead(flip(afterLead)));
        const tail = afterLead.slice(core.length);
        // What it starts with, but a variable part it opens with: that would take any text before the terms.
        const head = parts.slice(0, parts.length - afterLead.length);
        while (head[0]?.variable !== undefined) {
            head.shift();
        }
        function build(list, reversed = false) {
            let source = '';
            const required = [];
            let depth = 0;
            for (const token of list) {
                if (token.literal !== undefined) {
                    const literal = reversed
                        ? [...normalize(token.literal)].reverse().join('')
                        : normalize(token.literal);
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
                    // Read backwards (what a template starts with, matched from the terms' start back), a variable
                    // part is any text: its pattern is not reversed, and what it takes is judged as a hole.
                    const variable = reversed ? '.{0,2000}' : variablePattern(token.variable);
                    // Free text between two literals: as little of it as the next literal allows. Captured, so what a
                    // variable part takes is known (a long one does not explain the text it spans).
                    // Named by whether it is free text (`f`) or a pattern of its own (`s`, as BSD-3-Clause's "Neither
                    // the name of ... nor the names of its contributors may").
                    const free = /^\.\{\d*,\d+\}$/u.test(variable);
                    variables += 1;
                    // The words the variable part may take besides names: those of its own example and pattern.
                    vocabularies.set(
                        `v${variables}${free ? 'f' : 's'}`,
                        new Set(
                            `${token.original} ${token.variable.replaceAll(/\\[a-z]/gu, ' ')}`
                                .toLowerCase()
                                .match(/\p{L}+/gu) ?? [],
                        ),
                    );
                    source += `(?<v${variables}${free ? 'f' : 's'}>${variable}${free ? '?' : ''})`;
                }
            }
            return { source, required };
        }
        /**
         * The top-level parts of a token list, each a literal, a variable or an optional part (with its own parts), as
         * sticky expressions; `reversed` for the list read backwards against the reversed text.
         */
        function units(list, reversed) {
            // A literal part sentence by sentence, so a text that has only the first sentences of an optional part (an
            // appendix cut short) is explained as far as it goes.
            const sentences = list.flatMap((token) =>
                token.literal === undefined
                    ? [token]
                    : token.literal
                          .split(/(?<=[.!?:;])\s+/u)
                          .filter((part) => normalize(part) !== '')
                          .map((part) => ({ literal: part })),
            );
            const ordered = reversed ? flip(sentences) : sentences;
            const out = [];
            for (let index = 0; index < ordered.length; index += 1) {
                let inner = [ordered[index]];
                let optional = false;
                if (ordered[index].beginOptional) {
                    let depth = 0;
                    let end = index;
                    for (; end < ordered.length; end += 1) {
                        depth += ordered[end].beginOptional ? 1 : ordered[end].endOptional ? -1 : 0;
                        if (depth === 0) {
                            break;
                        }
                    }
                    inner = ordered.slice(index + 1, end);
                    optional = true;
                    index = end;
                }
                out.push({
                    source: build(inner, reversed).source,
                    optional,
                    variable: ordered[index].variable !== undefined,
                    // An optional part's own parts, in reading order (already reversed when `reversed`).
                    children: optional ? units(reversed ? flip(inner) : inner, reversed) : [],
                });
            }
            // A variable part takes as little as lets the next part follow (or nothing, when none can).
            return out.map((unit, index) => ({
                pattern: new RegExp(
                    unit.variable && index + 1 < out.length
                        ? `${unit.source}(?=${out[index + 1].source.replaceAll(/\(\?<v\d+[fs]>/gu, '(?:')})`
                        : unit.source,
                    'dysu',
                ),
                optional: unit.optional || unit.variable,
                children: unit.children,
            }));
        }
        const { source, required } = build(core);
        compiled.set(id, {
            pattern: new RegExp(source, 'isu'),
            required,
            spans: new RegExp(source, 'dgisu'),
            tail: units(tail, false),
            head: units(head, true),
            vocabularies,
            // Its sentences (licenseSentences): the text with each variable part as its example and every optional
            // part kept, those that end a sentence and have at least SENTENCE_WORDS words, as written and normalized.
            sentences: parts
                .map((token) =>
                    token.literal !== undefined ? token.literal : token.variable !== undefined ? token.original : '',
                )
                .join('')
                .split(/(?<=[.!?;:])\s+/u)
                .map((sentence) => sentence.replaceAll(/\s+/gu, ' ').trim())
                .filter(
                    (sentence) =>
                        /[.!?;:]$/u.test(sentence) && (sentence.match(/\p{L}+/gu) ?? []).length >= SENTENCE_WORDS,
                )
                .map((sentence) => ({ written: sentence, normalized: normalize(sentence) })),
        });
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

/** The longest a variable part may run and still explain what it takes (a holder's name, a year, a URL). */
const VARIABLE_LIMIT = 120;

/** Whether `word` ends a sentence: `;`, `!` or `?`, or a period after more than a single letter (not an initial). */
function endsSentence(word) {
    return /[;!?]["')\]]*$/u.test(word) || (/\.["')\]]*$/u.test(word) && !/^\p{L}\.$/u.test(word));
}

/**
 * Whether words are at most one clause: none ends a sentence (endsSentence) with another starting after it in upper
 * case. "Digital Bazaar, Inc. nor" and "Isaac Z. Schlueter" are one; "Example. Commercial use is prohibited." is two.
 */
function oneClause(words) {
    return !words.some((word, index) => endsSentence(word) && /^\p{Lu}/u.test(words[index + 1] ?? ''));
}

/**
 * The words a holder's name may have besides capitalized ones: what joins names, and the nouns that name a group of
 * people ("The Rust Project Developers", "Example and other contributors").
 */
const CONNECTORS = new Set([
    'and',
    'of',
    'the',
    'by',
    '&',
    'other',
    'contributors',
    'developers',
    'authors',
    'project',
]);

/**
 * Whether words are only what a variable part (or a copyright statement's holder) varies: names (a capitalized word
 * that is not all capitals, an initial), years and numbers, an e-mail address or URL, a copyright mark, the words that
 * join names (CONNECTORS), and the words of the variable part's own example and pattern (`vocabulary`: "the copyright
 * holder" in BSD-3-Clause's "Neither the name of ..."). "Example who prohibits commercial use" is not.
 */
function namesOnly(words, vocabulary = new Set()) {
    return words.every((raw) => {
        const word = raw.replaceAll(/^[("'<[]+|[)"'>\].,]+$/gu, '');
        const letters = word.toLowerCase().match(/\p{L}+/gu) ?? [];
        return (
            word === '' ||
            /^[0-9]/u.test(word) ||
            /@|:\/\/|^www\./u.test(raw) ||
            /^(?:\(c\)|©)$/iu.test(raw) ||
            CONNECTORS.has(word.toLowerCase()) ||
            (letters.length > 0 && letters.every((part) => vocabulary.has(part))) ||
            /^\p{L}$/u.test(word) ||
            /^\p{Ll}{1,3}'\p{Lu}/u.test(word) ||
            (/^\p{Lu}/u.test(word) && /\p{Ll}/u.test(word))
        );
    });
}

/**
 * Whether the copyright lines a variable part takes the holder of name grounded holders (groundedHolders): a template's
 * copyright line ("Copyright (c) <year> <copyright holders>") explains a holder only as a bare statement would.
 */
function holdersGrounded(taken, lines, grounded) {
    const byLine = new Map();
    for (const word of taken) {
        byLine.set(word.line, [...(byLine.get(word.line) ?? []), word.raw]);
    }
    return [...byLine].every(([line, raw]) => {
        const holder = copyrightHolder(lines[line] ?? '');
        // Only a line whose holder the part takes (not its marks or years alone).
        const named = raw
            .join(' ')
            .replace(COPYRIGHT_MARKS, '')
            .replace(/^[0-9\s,–-]*/u, '');
        return holder === undefined || !/[\p{L}]/u.test(named) || grounded.test(holder);
    });
}

/** The spans of a match's variable parts, each `{ span, name }` (its group's name). */
function variableSpans(match) {
    return Object.entries(match.indices.groups ?? {})
        .filter(([, span]) => span !== undefined)
        .map(([name, span]) => ({ span, name }));
}

/**
 * How far what a template may end with extends a match ending at `cursor`, part by part (what it may start with: the
 * same, on the reversed text): each literal or variable part must follow, an optional part may, whole or as far as its
 * own parts follow. Adds the spans of the variable parts taken to `holes`; returns the new end.
 */
function extend(list, normalized, cursor, holes) {
    for (const unit of list) {
        unit.pattern.lastIndex = cursor;
        const match = unit.pattern.exec(normalized);
        if (match !== null && match[0].length > 0) {
            holes.push(...variableSpans(match));
            cursor += match[0].length;
        } else if (match === null && unit.optional) {
            const partial = extend(unit.children, normalized, cursor, holes);
            if (partial !== cursor) {
                return partial;
            }
        } else if (match === null) {
            return cursor;
        }
    }
    return cursor;
}

/**
 * The spans of `normalized` the complete terms of `ids` explain: each match of a template, extended by what the
 * template may start and end with, less what a variable part takes when it is long or normative (a template's
 * variable parts are a holder's name, a year, a project's name: they explain nothing else).
 */
function explainedSpans(words, normalized, ids, lines, grounded) {
    const spans = [];
    let reversed;
    function reversedText() {
        reversed ??= [...normalized].reverse().join('');
        return reversed;
    }
    for (const id of ids) {
        const template = templateRegExp(id);
        if (!matches(template, normalized)) {
            continue;
        }
        for (const match of normalized.matchAll(template.spans)) {
            let start = match.index;
            let end = match.index + match[0].length;
            const holes = variableSpans(match);
            end = extend(template.tail, normalized, end, holes);
            const before = [];
            start = normalized.length - extend(template.head, reversedText(), normalized.length - start, before);
            holes.push(
                ...before.map(({ span, name }) => ({
                    span: [normalized.length - span[1], normalized.length - span[0]],
                    name,
                })),
            );
            let cursor = start;
            for (const [from, to] of holes
                .filter(({ span, name }) => {
                    const taken = words.filter((word) => word.end > span[0] && word.start < span[1]);
                    return (
                        span[1] - span[0] > VARIABLE_LIMIT ||
                        !oneClause(taken.map((word) => word.raw)) ||
                        !namesOnly(
                            taken.map((word) => word.raw),
                            template.vocabularies.get(name),
                        ) ||
                        !holdersGrounded(taken, lines, grounded)
                    );
                })
                .map(({ span }) => span)
                .sort((left, right) => left[0] - right[0])) {
                if (from > cursor) {
                    spans.push([cursor, from]);
                }
                cursor = Math.max(cursor, to);
            }
            if (end > cursor) {
                spans.push([cursor, end]);
            }
        }
    }
    return spans;
}

/** The fewest words a template's sentence needs to mark text as that license's (licenseSentences). */
const SENTENCE_WORDS = 8;

const sentencesMemo = new Map();
/**
 * The licenses whose text a (source) file holds: `complete`, the identifiers whose complete terms it has
 * (completeLicenses), and `partial`, each `{ sentence, ids }`: a sentence of a template (with its variable parts as
 * their examples, of at least SENTENCE_WORDS words) the text has, no complete template there has, and the templates
 * that have it: "Permission to use, copy, modify, and distribute this software is freely granted, provided that this
 * notice is preserved." without the rest of SunPro's terms.
 */
export function licenseSentences(text) {
    const key = createHash('sha256').update(text).digest('hex');
    if (!sentencesMemo.has(key)) {
        const normalized = normalize(text);
        const complete = completeLicenses(text);
        const known = new Set(complete.flatMap((id) => templateRegExp(id).sentences.map((each) => each.normalized)));
        const found = new Map();
        for (const id of templateIdentifiers()) {
            for (const sentence of templateRegExp(id).sentences) {
                if (!known.has(sentence.normalized) && normalized.includes(sentence.normalized)) {
                    if (!found.has(sentence.normalized)) {
                        found.set(sentence.normalized, { sentence: sentence.written, ids: [] });
                    }
                    if (!found.get(sentence.normalized).ids.includes(id)) {
                        found.get(sentence.normalized).ids.push(id);
                    }
                }
            }
        }
        sentencesMemo.set(key, { complete, partial: [...found.values()] });
    }
    return sentencesMemo.get(key);
}

const unexplainedMemo = new Map();
/**
 * The lines of `text` holding words the complete terms of `ids` do not explain, each `{ line, text, words }`: the line
 * as written, and those of its words. A word is explained when every letter and digit of it is inside what a template
 * explains.
 */
export function unexplainedLines(text, ids, grounded = UNGROUNDED) {
    const key = `${grounded.key}\0${ids.join(' ')}\0${text}`;
    if (!unexplainedMemo.has(key)) {
        unexplainedMemo.set(key, findUnexplained(text, ids, grounded));
    }
    return unexplainedMemo.get(key);
}

function findUnexplained(text, ids, grounded) {
    const words = textWords(text);
    const normalized = words.map((word) => word.norm).join('');
    const covered = new Uint8Array(normalized.length);
    const lines = text.normalize('NFKC').split(/\r?\n/u);
    for (const [from, to] of explainedSpans(words, normalized, ids, lines, grounded)) {
        covered.fill(1, from, to);
    }
    const found = new Map();
    for (const word of words) {
        for (let index = word.start; index < word.end; index += 1) {
            if (covered[index] === 0 && /[\p{L}\p{N}]/u.test(normalized[index])) {
                if (!found.has(word.line)) {
                    found.set(word.line, []);
                }
                found.get(word.line).push(word.raw);
                break;
            }
        }
    }
    return [...found]
        .sort(([a], [b]) => a - b)
        .map(([line, unexplained]) => ({ line, text: lines[line], words: unexplained }));
}

/**
 * Whether a line is a bare copyright statement and nothing else, `Copyright (c)? years holder.`: `Copyright`, `(c)` or
 * `©` (any of them), the years, and the holder, its words only names (namesOnly: no words of its own but those that
 * join names) in one clause, ending at most with a period. "Copyright (c) 2015 Kyle E. Mitchell" is one; "Copyright
 * 2026 Example. Commercial use is prohibited.", "Copyright 2026 Example who prohibits commercial use." and "Copyright
 * 2026 Example. All rights reserved." are not.
 */
export function isCopyrightStatement(line, grounded = UNGROUNDED) {
    const match =
        /^\s*(?:(?:Copyright|COPYRIGHT|\([cC]\)|©)\s*)+(?:[0-9]{4}(?:\s*(?:-+|–|,)\s*[0-9]{4})*,?)\s+(?:by\s+)?(\S.*?)\s*$/u.exec(
            asCopyrightLine(line),
        );
    if (match === null) {
        return false;
    }
    const words = match[1].split(/\s+/u);
    return (
        /^[\p{Lu}<"'(]/u.test(match[1]) &&
        oneClause(words) &&
        namesOnly(words) &&
        !/[;:]\s|,(?!\s*[\p{Lu}0-9<])|[;!?:,]$/u.test(match[1]) &&
        grounded.test(copyrightHolder(line) ?? '')
    );
}

/**
 * A line as a copyright statement is read: without its comment leader, and an `SPDX-FileCopyrightText:` line as the
 * copyright statement it is ("SPDX-FileCopyrightText: 2020 Example" is "Copyright 2020 Example").
 */
function asCopyrightLine(line) {
    const text = uncommented(line);
    const spdx = /^\s*SPDX-FileCopyrightText:\s*/u.exec(text);
    if (spdx === null) {
        return text;
    }
    const rest = text.slice(spdx[0].length);
    return COPYRIGHT_MARKS.test(rest) ? rest : `Copyright ${rest}`;
}

/** A line without its comment's leader, opening (`/*`, `/**`, `/*!`) and closing (`*\/`). */
function uncommented(line) {
    return line
        .normalize('NFKC')
        .replace(/^\s*\/\*+!?[ \t]?/u, '')
        .replace(LEADER, '')
        .replace(/\s*\*+\/\s*$/u, '');
}

/** What starts a copyright statement: `Copyright`, `(c)` or `©`, any of them. */
const COPYRIGHT_MARKS = /^\s*(?:(?:Copyright|COPYRIGHT|\([cC]\)|©)\s*)+/u;

/**
 * The holder a copyright line names, or undefined when the line is not one: what follows the marks, the years and
 * "by", without "All rights reserved.", a final e-mail address in angle brackets, or a final period. "Copyright (c) 2016 Example, Inc. All rights reserved." names
 * "Example, Inc".
 */
export function copyrightHolder(line) {
    const text = asCopyrightLine(line);
    const marks = COPYRIGHT_MARKS.exec(text);
    const rest = marks === null ? '' : text.slice(marks[0].length);
    // "COPYRIGHT HOLDERS BE LIABLE" and "copyright holders" are a license's wording: a line without a year or a mark
    // (`(c)`, `©`) is a statement only when a name follows.
    if (
        marks === null ||
        (!/\([cC]\)|©/u.test(marks[0]) && !/^[0-9]{4}/u.test(rest) && !/^(?:[<"']|\p{Lu}\p{Ll})/u.test(rest))
    ) {
        return undefined;
    }
    return rest
        .replace(/^[0-9]{4}(?:\s*(?:-+|–|,)\s*[0-9]{4})*,?\s*/u, '')
        .replace(/^by\s+/u, '')
        .replace(/[.,]?\s*All rights reserved\.?\s*$/iu, '')
        .replace(/\s*<[^<>\s]+@[^<>\s]+>\s*$/u, '')
        .replace(/[\s.]+$/u, '')
        .trim();
}

/** One space for each run of whitespace, none at either end. */
function collapse(text) {
    return text.normalize('NFKC').replaceAll(/\s+/gu, ' ').trim();
}

/** No holder grounded: what reads a text without a package's authors. */
const UNGROUNDED = {
    key: '',
    test() {
        return false;
    },
};

/**
 * The copyright holders a package's own copyright lines may name (`{ key, test(holder) }`): a holder is grounded when
 * it equals or is contained in one of the package's authors (Cargo.toml `authors`; package.json `author`,
 * `contributors` and `maintainers`), or equals a reviewed holder (policy.reviewedHolders) exactly. A copyright line of
 * any other holder is text no template explains: free capitalized words could otherwise state a restriction
 * ("Copyright 2026 Example Noncommercial Use Only.").
 */
export function groundedHolders(authors = [], reviewedHolders = []) {
    const names = authors.map((author) => collapse(String(author))).filter((name) => name.length > 0);
    const exact = new Set(reviewedHolders.map((holder) => collapse(String(holder))));
    return {
        key: JSON.stringify([names, [...exact].sort()]),
        test(holder) {
            const wanted = collapse(holder);
            return wanted.length > 0 && (exact.has(wanted) || names.some((name) => name.includes(wanted)));
        },
    };
}

/**
 * The texts that make a LicenseRef identifier permissive (policy.classes.permissive.pinnedTexts, each the owner's
 * decision): a Map from the SHA-256 of a text's bytes, with LF line endings, to its identifier. Only `LicenseRef-`
 * identifiers can be pinned; any other entry is ignored (entryProblems-style checks are in pinnedTextProblems).
 */
export function pinnedLicenseTexts(policy) {
    return new Map(
        (policy.classes?.permissive?.pinnedTexts ?? [])
            .filter((entry) => pinnedTextProblems(entry).length === 0)
            .map((entry) => [entry.sha256, entry.identifier]),
    );
}

/** Why a pinnedTexts entry is malformed: an identifier that is not a LicenseRef, a digest, a text, an owner basis and a date. */
export function pinnedTextProblems(entry) {
    const problems = [];
    if (typeof entry?.identifier !== 'string' || !/^LicenseRef-[A-Za-z0-9.-]+$/u.test(entry.identifier)) {
        problems.push('identifier must be a LicenseRef- identifier');
    }
    if (typeof entry?.sha256 !== 'string' || !/^[0-9a-f]{64}$/u.test(entry.sha256)) {
        problems.push('sha256 must be the 64 hex digits of the text');
    }
    if (typeof entry?.text !== 'string' || entry.text.trim().length === 0) {
        problems.push('text must say which text it is');
    }
    if (entry?.basis !== 'owner') {
        problems.push('basis must be "owner": only the owner classes a text');
    }
    if (typeof entry?.decided !== 'string' || !/^\d{4}-\d{2}-\d{2}$/u.test(entry.decided)) {
        problems.push('decided must be a date');
    }
    return problems;
}

/** The SHA-256 of `bytes` with CRLF line endings as LF (as git checks text out). */
function lfDigest(bytes) {
    return createHash('sha256')
        .update(Buffer.from(bytes).toString('latin1').replaceAll('\r\n', '\n'), 'latin1')
        .digest('hex');
}

/**
 * The notice of an attributed comment block (licenseFileProblems `attributed`): the block's text as written, comment
 * markers included, with LF line endings and a final newline. The notices generators write it, and the evaluator looks
 * for its SHA-256, so both take it from here.
 */
export function attributedNoticeText(blockText) {
    return `${String(blockText).replaceAll('\r\n', '\n')}\n`;
}

/**
 * Whether a line is an SPDX-License-Identifier line and nothing else: the tag, an expression that parses, and at most
 * the closer of a block comment or an HTML comment. Anything after the expression (`MIT; commercial use is prohibited.`) is text of
 * its own.
 */
function isSpdxLine(line) {
    const match = /^\s*SPDX-License-Identifier:(.*)$/u.exec(uncommented(line));
    if (match === null) {
        return false;
    }
    const expression = match[1].replace(/\s*-->\s*$/u, '').trim();
    return /^[A-Za-z0-9.+:() -]+$/u.test(expression) && parseExpression(expression) !== undefined;
}

/**
 * What of a license or notice file its templates do not explain, as one text: its unexplained lines
 * (unexplainedLines) that are not bare copyright statements, normalized (normalize). Returns `{ lines, sha256 }`
 * (no lines, and sha256 undefined, when nothing is left).
 */
export function residual(text, ids, grounded = UNGROUNDED, { header = false } = {}) {
    const lines = unexplainedLines(text, ids, grounded).filter(
        (line) => !isCopyrightStatement(line.text, grounded) && !(header && isSpdxLine(line.text)),
    );
    if (lines.length === 0) {
        return { lines, sha256: undefined };
    }
    const normalized = normalize(lines.map((line) => line.text).join('\n'));
    const sha256 = createHash('sha256').update(normalized).digest('hex');
    return { lines, sha256 };
}

/** Whether the template of `id` is an exception's (after WITH), not a license's. */
export function isExceptionTemplate(id) {
    return provenance().files[`${id}.template.txt`]?.exception === true;
}

/** Every identifier with a template. */
let identifiers;
export function templateIdentifiers() {
    identifiers ??= readdirSync(TEMPLATES)
        .filter((name) => name.endsWith('.template.txt'))
        .map((name) => name.slice(0, -'.template.txt'.length))
        .sort();
    return identifiers;
}

/** Whether `text` holds the complete terms of `id`, by its SPDX template. */
export function hasCompleteText(id, text) {
    return matches(templateRegExp(id.split(' WITH ')[0].replace(/\+$/u, '')), normalize(text));
}

const completeMemo = new Map();
/** The identifiers whose complete terms `text` holds. */
export function completeLicenses(text) {
    // Keyed by digest: every file of every component is read, and the texts themselves would be kept twice.
    const key = createHash('sha256').update(text).digest('hex');
    if (!completeMemo.has(key)) {
        const normalized = normalize(text);
        completeMemo.set(
            key,
            templateIdentifiers().filter((id) => matches(templateRegExp(id), normalized)),
        );
    }
    return completeMemo.get(key);
}

const titleMemo = new WeakMap();
/**
 * The license families whose title `text` has as a line of its own (policy.licenseTexts.titles), each as its
 * representative identifier, which the policy then classes. A title line is the title alone, with at most a version,
 * "International" and "Public License" after it, so a family named in passing in another license's text (the MPL
 * names the GNU GPL) is not found, and "GNU LESSER GENERAL PUBLIC LICENSE" is not the GNU GPL's title.
 */
export function licenseTitles(text, policy) {
    if (!titleMemo.has(policy.licenseTexts)) {
        titleMemo.set(policy.licenseTexts, new Map());
    }
    const memo = titleMemo.get(policy.licenseTexts);
    if (!memo.has(text)) {
        memo.set(text, findTitles(text, policy));
    }
    return memo.get(text);
}

function findTitles(text, policy) {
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
 * What a policy.reviewedTexts entry lacks: `sha256` (of the normalized text, residual), `locations` (where the text is),
 * `meaning` (what it says), `reviewed` (the date it was reviewed, YYYY-MM-DD) and `expression`: the terms the text
 * states, an SPDX expression, or `none` when it states none (a heading, a copyright line). A text that states anything
 * but exactly the package's declared expression is attributed (licenseFileProblems).
 */
export function reviewedTextProblems(entry) {
    const problems = [];
    if (!/^[0-9a-f]{64}$/u.test(entry?.sha256 ?? '')) {
        problems.push('no sha256 of the normalized text');
    }
    if (!Array.isArray(entry?.locations) || entry.locations.length === 0) {
        problems.push('no locations');
    }
    if (typeof entry?.meaning !== 'string' || entry.meaning.trim().length === 0) {
        problems.push('no meaning');
    }
    if (!/^[0-9]{4}-[0-9]{2}-[0-9]{2}$/u.test(entry?.reviewed ?? '')) {
        problems.push('no reviewed date');
    }
    if (typeof entry?.expression !== 'string') {
        problems.push('no expression (what it states: an SPDX expression, or none)');
    } else if (entry.expression !== 'none' && parseExpression(entry.expression) === undefined) {
        problems.push('an expression that is neither an SPDX expression nor none');
    }
    return problems;
}

/** What a reason quotes of unexplained lines: the first three, each cut at 100 characters, and how many more. */
function quoteLines(lines) {
    return `${lines
        .slice(0, 3)
        .map(({ text: line }) => JSON.stringify(line.length > 100 ? `${line.slice(0, 100)}...` : line.trim()))
        .join(', ')}${lines.length > 3 ? `, and ${lines.length - 3} more lines` : ''}`;
}

/**
 * What a policy.reviewedHolders entry lacks: `holder` (the exact holder, as copyrightHolder reads it), `locations`
 * (where its lines are) and `reviewed` (the date). An incomplete entry grounds nothing.
 */
export function reviewedHolderProblems(entry) {
    const problems = [];
    if (typeof entry?.holder !== 'string' || entry.holder.trim().length === 0) {
        problems.push('no holder');
    }
    if (!Array.isArray(entry?.locations) || entry.locations.length === 0) {
        problems.push('no locations');
    }
    if (!/^[0-9]{4}-[0-9]{2}-[0-9]{2}$/u.test(entry?.reviewed ?? '')) {
        problems.push('no reviewed date');
    }
    return problems;
}

/** Source files whose comments are `//` and `/* ... *\/` (Rust's nest), and those whose comments are `#`. */
const SLASH_COMMENTS = /\.(?:rs|[cm]?[jt]sx?|c|h|cc|cpp|cxx|hh|hpp|hxx|css|scss|less|go|java)$/iu;
const HASH_COMMENTS = /\.(?:py|sh|bash|toml|ttl|ya?ml|rb|pl)$/iu;

/**
 * The comment blocks of a source file, each `{ text, line, doc }` (its 1-based first line): every run of comments of
 * one kind (documentation or other) with only whitespace and no blank line between them, anywhere in the file, as
 * written (comment markers included). Empty for a kind of file
 * SLASH_COMMENTS or HASH_COMMENTS does not name. Strings are skipped (quotes, JavaScript's template literals, Rust's
 * raw strings and character literals, not its lifetimes), so `"http://x"` is not a comment; a regular expression
 * literal is not told apart from code. A `#!` interpreter line (not Rust's `#![`) is not a comment. `doc` for a block
 * of documentation comments (Rust's `//!`, `///`, `/*!` and `/**`; JSDoc's `/**`).
 */
export function commentBlocks(name, text) {
    const slash = SLASH_COMMENTS.test(name);
    const hash = HASH_COMMENTS.test(name);
    if (!slash && !hash) {
        return [];
    }
    const rust = /\.rs$/iu.test(name);
    const blocks = [];
    let block;
    function lineEnd(at) {
        const end = text.indexOf('\n', at);
        return end === -1 ? text.length : end;
    }
    function add(from, to, doc) {
        // A blank line, or a change between documentation and other comments, starts another block.
        if (block !== undefined && (block.doc !== doc || /\n[^\S\n]*\r?\n/u.test(text.slice(block.to, from)))) {
            close();
        }
        if (block === undefined) {
            block = { from, to, doc };
        } else {
            block.to = to;
        }
    }
    let counted = 0;
    let line = 1;
    function close() {
        if (block !== undefined) {
            const body = text.slice(block.from, block.to);
            if (/[\p{L}\p{N}]/u.test(body)) {
                for (let index = text.indexOf('\n', counted); index !== -1 && index < block.from;) {
                    line += 1;
                    index = text.indexOf('\n', index + 1);
                }
                counted = block.from;
                blocks.push({ text: body, line, doc: block.doc });
            }
            block = undefined;
        }
    }
    let at = text.startsWith('﻿') ? 1 : 0;
    if (text.startsWith('#!', at) && !text.startsWith('#![', at)) {
        at = lineEnd(at);
    }
    while (at < text.length) {
        const char = text[at];
        if (/\s/u.test(char)) {
            at += 1;
        } else if (slash && text.startsWith('//', at)) {
            const end = lineEnd(at);
            add(
                at,
                end,
                rust && (text.startsWith('//!', at) || (text.startsWith('///', at) && !text.startsWith('////', at))),
            );
            at = end;
        } else if (slash && text.startsWith('/*', at)) {
            const doc =
                (text.startsWith('/**', at) && !text.startsWith('/**/', at) && !text.startsWith('/***', at)) ||
                (rust && text.startsWith('/*!', at));
            let depth = 0;
            let index = at;
            while (index < text.length) {
                if (text.startsWith('*/', index)) {
                    depth -= 1;
                    index += 2;
                    if (depth === 0) {
                        break;
                    }
                } else if (text.startsWith('/*', index) && (rust || depth === 0)) {
                    depth += 1;
                    index += 2;
                } else {
                    index += 1;
                }
            }
            add(at, index, doc);
            at = index;
        } else if (hash && char === '#' && !(rust && text.startsWith('#[', at))) {
            const end = lineEnd(at);
            add(at, end, false);
            at = end;
        } else {
            close();
            at = skipToken(text, at, rust);
        }
    }
    close();
    return blocks;
}

/** Where the token at `at` (not whitespace or a comment) ends: a string or character literal whole, else one character. */
function skipToken(text, at, rust) {
    const char = text[at];
    if (rust) {
        const raw = /^b?r(#*)"/u.exec(text.slice(at, at + 260));
        if (raw !== null && (at === 0 || !/[\p{L}\p{N}_]/u.test(text[at - 1]))) {
            const end = text.indexOf(`"${raw[1]}`, at + raw[0].length);
            return end === -1 ? text.length : end + 1 + raw[1].length;
        }
        if (char === "'") {
            const literal = /^'(?:\\u\{[0-9a-fA-F]+\}|\\x[0-9a-fA-F]{2}|\\.|[^\\'\n])'/u.exec(text.slice(at, at + 16));
            // A character literal whole; a lifetime ('a) is one character.
            return literal === null ? at + 1 : at + literal[0].length;
        }
    }
    if (char === '"' || char === "'" || (!rust && char === '`')) {
        let index = at + 1;
        while (index < text.length && text[index] !== char) {
            if (char !== '`' && text[index] === '\n') {
                return index;
            }
            index += text[index] === '\\' ? 2 : 1;
        }
        return index + 1;
    }
    return at + 1;
}

/**
 * Whether a comment block holds a notice marker, and so is license text to explain: a copyright line (`copyright` in
 * any case, `©`, or `(c)` before a year or a capitalized word), an `SPDX-` tag, a license title line (licenseTitles), or a
 * sentence of a license template (licenseSentences, complete terms included).
 */
function hasNoticeMarker(body, policy) {
    if (
        /\bcopyright(?:s|ed)?\b|©|SPDX-[A-Za-z]+(?:-[A-Za-z]+)*:/iu.test(body) ||
        /\([cC]\)\s*(?:[0-9]{4}|\p{Lu}\p{Ll})/u.test(body)
    ) {
        return true;
    }
    if (licenseTitles(body, policy).length > 0) {
        return true;
    }
    const { complete, partial } = licenseSentences(body);
    return complete.length > 0 || partial.length > 0;
}

/**
 * The problems of a component's files, each `{ rule, reason }`, and what each license-like file was read as
 * (`identified`). `files` are every file of the component, `{ name, bytes, own, use, licenseLike }`: `own` for its own
 * license files (top level, or directly in licenses/), `use` how the archive uses that file (`incorporated`,
 * `redistributed`, or `unused` for a file it does not ship), `licenseLike` for a LICENSE, COPYING, NOTICE or COPYRIGHT
 * file (or a kept or standard text). `declared` is the effective expression, `selected` its selection;
 * `judgeFile(expression, file)` judges a file's own SPDX expression for that file's use (judgeLicense), and
 * `copyleftException(license)` is the exact exception entry for a conditional license, and `declarationRefused`
 * whether the package's declaration was refused (its files are still read); `authors` the package's own (Cargo.toml
 * `authors`; package.json `author`, `contributors`, `maintainers`), the holders its copyright lines may name
 * (groundedHolders).
 * - Every file: each SPDX-License-Identifier line is that file's license. In a source file it is judged as the
 *   file's own declaration, for the file's use, whatever the package declares (an MPL-2.0-only file is incorporated
 *   MPL-2.0 in an `MIT OR MPL-2.0` package), and what it selects needs its complete terms like the package's own.
 *   Every license title line of a family the policy classes is judged by class: banned (`license-banned`), in no
 *   class (`license-unknown`), conditional in an incorporated file without an exception (`copyleft-incorporated`).
 * - Every license-like file, at any depth, JSON included, must be explained to the word: by the SPDX templates whose
 *   complete terms it holds (each variable part only as one short clause), by bare copyright statements
 *   (isCopyrightStatement), and what is left only by a reviewed text (policy.reviewedTexts, the exact SHA-256 of it
 *   normalized: residual); anything else is refused (`license-unknown`). What is left is also read for license titles,
 *   `LicenseRef-` identifiers and (in a short file, a notice or JSON) the licenses it names; each is judged by class,
 *   and an own file naming only licenses the declaration does not name contradicts it (`license-contradiction`). A
 *   license file that is none of these, and not a reviewed text, is refused (`license-unknown`).
 * - Every selected license, the package's and each file's, must have its complete terms in a license file
 *   (`license-text-missing`), and one of policy.licenseTexts.needsCopyright a copyright line among the license and
 *   notice files (`license-text-missing`).
 * - A comment block whose reviewed text has an `expression` attributes third-party terms: every license of it must be
 *   in `declared` (`license-contradiction`), it is judged for the file's use and selects its licenses as an SPDX line
 *   does, and the file is returned in `attributed`, `{ file, expression, text }`: the notices must carry `text`
 *   (attributedNoticeText, the block's own text), or for a license-like file (no `text`) the whole file.
 */
export function licenseFileProblems({
    declared,
    selected,
    files,
    policy,
    ported,
    judgeFile,
    copyleftException,
    declarationRefused = false,
    authors = [],
}) {
    const problems = [];
    // The holders its copyright lines may name: its authors, and the reviewed holders (policy.reviewedHolders).
    const grounded = groundedHolders(
        authors,
        (policy.reviewedHolders?.entries ?? [])
            .filter((entry) => reviewedHolderProblems(entry).length === 0)
            .map((entry) => entry.holder),
    );
    const identified = [];
    const tree = parseExpression(declared ?? '');
    const declaredLeaves = tree === undefined ? [] : leaves(tree).map((leaf) => leaf.license.replace(/\+$/u, ''));
    const declaredFamilies = new Set(declaredLeaves.map((id) => family(id)));
    const needed = new Map((selected ?? []).map((license) => [license.split(' WITH ')[0], 'the package']));
    // The reviewed texts (policy.reviewedTexts): what of a license or notice file no template explains, by the
    // SHA-256 of its normalized text, each entry complete (entryProblems refuses one that is not).
    const reviewedEntries = new Map(
        (policy.reviewedTexts?.entries ?? [])
            .filter((entry) => reviewedTextProblems(entry).length === 0)
            .map((entry) => [entry.sha256, entry]),
    );
    const reviewed = new Set(reviewedEntries.keys());
    // The LicenseRef identifiers classed permissive for exact texts only (pinnedLicenseTexts): each is permissive in
    // this component when one of its files is one of those texts, and that file is explained by it.
    const pinnedTexts = pinnedLicenseTexts(policy);
    const pinnedFiles = new Map(
        files
            .map((file) => [file.name, pinnedTexts.get(lfDigest(file.bytes))])
            .filter(([, identifier]) => identifier !== undefined),
    );
    const pinnedHere = new Set(pinnedFiles.values());
    function classOf(id) {
        return pinnedHere.has(id) ? 'permissive' : licenseClass(id, policy);
    }
    // The source files whose comment attributes third-party terms (a reviewed text with an `expression`): each such
    // file's notice must ship (principle C), `{ file, expression }`.
    const attributed = [];
    const declaredCanonical = canonicalExpression(declared);
    // A reviewed text that states terms other than exactly the declared expression (one alternative of it, a part of
    // it, or third-party terms): every license of it must be in the declared expression, it is judged for the file's
    // use and selects its licenses as an SPDX line does, and the file is attributed: the notices must carry it.
    function attribute(sha256, file, where, block) {
        const stated = reviewedEntries.get(sha256)?.expression;
        if (
            stated === undefined ||
            stated === 'none' ||
            file.use === 'unused' ||
            canonicalExpression(stated) === declaredCanonical
        ) {
            return;
        }
        const statedLeaves = leaves(parseExpression(stated)).map((leaf) => leaf.license.replace(/\+$/u, ''));
        const missing = statedLeaves.filter((id) => !declaredLeaves.includes(id));
        const verdict = judgeFile(stated, file);
        if (missing.length > 0) {
            problems.push({
                rule: 'license-contradiction',
                reason: `${where} states ${stated} (a reviewed text), and ${String(declared)} does not include ${missing.join(', ')}`,
            });
        } else if (!verdict.ok) {
            problems.push({ rule: verdict.rule, reason: `${where} states ${stated}: ${verdict.reasons.join('; ')}` });
        } else {
            for (const license of verdict.selected) {
                if (!needed.has(license.split(' WITH ')[0])) {
                    needed.set(license.split(' WITH ')[0], file.name);
                }
            }
            // A comment block's notice is its own text (attributedNoticeText); a license-like file's, the whole file.
            const record = {
                file: file.name,
                expression: stated,
                ...(block === undefined ? {} : { text: attributedNoticeText(block.text) }),
            };
            if (!attributed.some((each) => JSON.stringify(each) === JSON.stringify(record))) {
                attributed.push(record);
            }
        }
    }
    function judge(id, where, use) {
        const kind = classOf(id);
        if (kind === 'banned') {
            problems.push({ rule: 'license-banned', reason: `${where} names ${id}, which is banned` });
        } else if (kind === 'unknown') {
            problems.push({
                rule: 'license-unknown',
                reason: `${where} names ${id}, which is in no class of the policy`,
            });
        } else if (kind === 'alternativeOnly' && ported) {
            problems.push({
                rule: 'license-unknown',
                reason: `${where} names ${id}, which ported code takes none of (alternative only)`,
            });
        } else if (kind === 'conditional' && use === 'incorporated' && copyleftException?.(id) === undefined) {
            problems.push({
                rule: 'copyleft-incorporated',
                reason: `${where} names ${id}, weak copyleft or share-alike, and that material is incorporated`,
            });
        }
    }
    // Source files first: what they select is needed before the license files are read.
    for (const file of [...files.filter((each) => !each.licenseLike), ...files.filter((each) => each.licenseLike)]) {
        const text = file.bytes.toString('utf8');
        const base = file.name
            .replace(/^(?:kept|standard) /u, '')
            .split('/')
            .at(-1);
        const notice = NOTICE_LIKE.test(base);
        for (const expression of spdxLines(text)) {
            const parsed = parseExpression(expression);
            if (parsed === undefined) {
                problems.push({
                    rule: 'license-unknown',
                    reason: `${file.name} has the SPDX-License-Identifier ${expression}, which is not an SPDX expression`,
                });
            } else if (
                !file.licenseLike &&
                (expression.replaceAll(/\s+/gu, ' ') === String(declared).replaceAll(/\s+/gu, ' ') ||
                    (declarationRefused &&
                        leaves(parsed).every((leaf) => declaredLeaves.includes(leaf.license.replace(/\+$/u, '')))))
            ) {
                // The package's own expression, or (its declaration refused) licenses only of it: judged with the
                // package.
            } else if (!file.licenseLike) {
                // The file's own declaration governs it.
                const verdict = judgeFile(expression, file);
                if (verdict.ok && file.use !== 'unused') {
                    for (const license of verdict.selected) {
                        if (!needed.has(license.split(' WITH ')[0])) {
                            needed.set(license.split(' WITH ')[0], file.name);
                        }
                    }
                } else if (!verdict.ok) {
                    problems.push({
                        rule: verdict.rule,
                        reason: `${file.name} declares SPDX-License-Identifier ${expression} for itself: ${verdict.reasons.join('; ')}`,
                    });
                }
            } else {
                for (const leaf of leaves(parsed)) {
                    judge(
                        leaf.license.replace(/\+$/u, ''),
                        `the SPDX-License-Identifier line of ${file.name}`,
                        file.use,
                    );
                    if (
                        leaf.exception !== undefined &&
                        ['banned', 'unknown'].includes(exceptionClass(leaf.exception, policy))
                    ) {
                        problems.push({
                            rule:
                                exceptionClass(leaf.exception, policy) === 'banned'
                                    ? 'license-banned'
                                    : 'license-unknown',
                            reason: `${file.name} names the exception ${leaf.exception}, which the policy does not allow`,
                        });
                    }
                }
            }
        }
        if (!file.licenseLike) {
            for (const { identifier } of licenseTitles(text, policy)) {
                judge(identifier, `${file.name} (a ${identifier} title)`, file.use);
            }
            // A license's text in a source file (a notice in a header comment) governs the file: complete terms are
            // judged as the file's SPDX line would be, select what needs its terms in a license file, and, in a file
            // the archive uses, must be covered by the declaration; a sentence of a template without its complete
            // terms is refused there. A file the archive does not use (effect's unbundled modules) is judged by
            // class only.
            const { complete: held, partial } = licenseSentences(text);
            for (const id of held.filter((each) => !isExceptionTemplate(each))) {
                const verdict = judgeFile(id, file);
                // What it selects needs its complete terms in a license file, as an SPDX line's selection does.
                if (verdict.ok && file.use !== 'unused') {
                    for (const license of verdict.selected) {
                        if (!needed.has(license.split(' WITH ')[0])) {
                            needed.set(license.split(' WITH ')[0], file.name);
                        }
                    }
                }
                if (!verdict.ok) {
                    problems.push({
                        rule: verdict.rule,
                        reason: `${file.name} holds the complete ${id} terms: ${verdict.reasons.join('; ')}`,
                    });
                } else if (file.use !== 'unused' && !declaredLeaves.includes(id) && !declaredFamilies.has(family(id))) {
                    problems.push({
                        rule: 'license-contradiction',
                        reason: `${file.name} holds the complete ${id} terms, which ${String(declared)} does not cover`,
                    });
                }
            }
            // Part of a license's text: covered when the declaration has one of the licenses whose template has that
            // sentence; otherwise refused by class when every one is in no class or banned, else a contradiction.
            const parts = new Map();
            for (const { sentence, ids } of partial) {
                if (
                    !ids.some(
                        (id) =>
                            isExceptionTemplate(id) || declaredLeaves.includes(id) || declaredFamilies.has(family(id)),
                    )
                ) {
                    parts.set(ids.join(' or '), { sentence, ids });
                }
            }
            for (const [names, { sentence, ids }] of parts) {
                const quoted = `"${sentence.length > 80 ? `${sentence.slice(0, 80)}...` : sentence}"`;
                if (ids.every((id) => ['banned', 'unknown'].includes(licenseClass(id, policy)))) {
                    for (const id of ids) {
                        judge(
                            id,
                            `${file.name} (a sentence of the ${id} text, ${quoted}, without its complete terms)`,
                            file.use,
                        );
                    }
                } else if (file.use !== 'unused') {
                    problems.push({
                        rule: 'license-contradiction',
                        reason: `${file.name} holds a sentence of the ${names} text (${quoted}) without the complete terms, which ${String(declared)} does not cover`,
                    });
                }
            }
            // A comment block of an incorporated file with a notice marker (hasNoticeMarker) is license text:
            // explained to the word as a license file is, its SPDX-License-Identifier lines judged above.
            for (const block of file.use === 'incorporated' ? commentBlocks(file.name, text) : []) {
                if (!hasNoticeMarker(block.text, policy)) {
                    continue;
                }
                const terms = completeLicenses(block.text);
                const left = residual(block.text, terms, grounded, { header: true });
                attribute(left.sha256, file, `${file.name} has a comment at line ${block.line} that`, block);
                if (left.sha256 !== undefined && !reviewed.has(left.sha256)) {
                    problems.push({
                        rule: 'license-unknown',
                        reason: `${file.name} has a comment with a notice at line ${block.line}${block.doc ? ' (documentation comments)' : ''} no SPDX template${terms.length > 0 ? ` of ${terms.join(', ')}` : ''} explains, and it is not a reviewed text (sha256:${left.sha256} of it normalized): ${quoteLines(left.lines)}`,
                    });
                }
            }
            continue;
        }
        // A license-like file: its templates, then what they leave, which only a reviewed text explains.
        const json = /\.json$/iu.test(base);
        const complete = completeLicenses(text);
        const rest = residual(text, complete, grounded);
        const pinnedId = pinnedFiles.get(file.name);
        const explained = pinnedId !== undefined || rest.sha256 === undefined || reviewed.has(rest.sha256);
        attribute(rest.sha256, file, file.name);
        const leftText = rest.lines.map((line) => line.text).join('\n');
        // What it names, to judge and to compare with the declaration (names only in a short file, a notice or JSON);
        // naming a license explains none of its text.
        const titles = licenseTitles(leftText, policy).map((title) => title.identifier);
        const names =
            leftText.length > 0 && (text.length <= 2000 || notice || json) ? namedLicenses(leftText, policy) : [];
        const references = [...leftText.matchAll(/LicenseRef-[A-Za-z0-9.-]+/gu)].map((match) => match[0]);
        const ids = [
            ...new Set([
                ...complete,
                ...titles,
                ...names,
                ...references,
                ...(pinnedId === undefined ? [] : [pinnedId]),
            ]),
        ].sort();
        identified.push({
            name: file.name,
            as: notice ? 'notice' : complete.length > 0 ? 'template' : ids.length > 0 ? 'named' : 'unclassified',
            licenses: ids,
            ...(rest.sha256 === undefined ? {} : { residual: rest.sha256, reviewed: reviewed.has(rest.sha256) }),
        });
        const where = notice ? `the notice ${file.name}` : file.name;
        // An exception's text (LLVM-exception) is judged as an exception; it is not a license of its own. Its text
        // selects nothing, so an alternative-only exception's is allowed.
        for (const id of ids.filter((each) => isExceptionTemplate(each))) {
            const kind = exceptionClass(id, policy);
            if (kind === 'banned' || kind === 'unknown') {
                problems.push({
                    rule: kind === 'banned' ? 'license-banned' : 'license-unknown',
                    reason: `${where} has the ${id} text, an exception the policy does not allow`,
                });
            }
        }
        const refused = ids.filter((id) => !isExceptionTemplate(id) && ['banned', 'unknown'].includes(classOf(id)));
        for (const id of refused) {
            judge(id, where, file.use);
        }
        if (refused.length > 0) {
            continue;
        }
        if (!notice && !json && ids.length === 0 && !explained) {
            problems.push({
                rule: 'license-unknown',
                reason: `${file.name} is a license file in no class: no SPDX template matches it, it names no license, and its text (sha256:${rest.sha256} normalized) is not a reviewed text`,
            });
            continue;
        }
        // Every license a license-like file holds or names must be one the declaration covers: an own file of
        // licenses it does not name contradicts it; any other file (a NOTICE, an inventory, the text of included
        // material, at any depth) holding a license it does not cover shows the declaration incomplete.
        function covered(id) {
            return isExceptionTemplate(id) || declaredLeaves.includes(id) || declaredFamilies.has(family(id));
        }
        // A refused declaration is the finding for the package's own files: they are not compared with it.
        const uncovered = declarationRefused && file.own ? [] : ids.filter((id) => !covered(id));
        if (
            !declarationRefused &&
            !notice &&
            !json &&
            file.own &&
            ids.length > 0 &&
            !ids.some((id) => !isExceptionTemplate(id) && covered(id))
        ) {
            problems.push({
                rule: 'license-contradiction',
                reason: `${file.name} is ${ids.join(' or ')} text, which ${String(declared)} does not name`,
            });
        } else if (uncovered.length > 0) {
            problems.push({
                rule: 'license-contradiction',
                reason: `${where} ${complete.some((id) => uncovered.includes(id)) ? 'holds' : 'names'} ${uncovered.join(', ')}, which ${String(declared)} does not cover`,
            });
        }
        if (!(!notice && !json && file.own)) {
            for (const id of ids.filter((each) => !isExceptionTemplate(each))) {
                judge(id, where, file.use);
            }
        }
        if (!explained) {
            problems.push({
                rule: 'license-unknown',
                reason: `${where} has text no SPDX template${complete.length > 0 ? ` of ${complete.join(', ')}` : ''} explains, and it is not a reviewed text (sha256:${rest.sha256} of it normalized): ${quoteLines(rest.lines)}`,
            });
        }
    }
    // The files whose complete terms justify each selected license: they must ship (justifying), wherever they are, a
    // source file holding them included (libm's SunPro terms in src/math).
    const texts = files.filter(
        (file) =>
            !file.licenseLike ||
            !NOTICE_LIKE.test(
                file.name
                    .replace(/^(?:kept|standard) /u, '')
                    .split('/')
                    .at(-1),
            ),
    );
    const justifying = new Map();
    for (const [id, by] of needed) {
        const holding = texts.filter((file) =>
            file.licenseLike
                ? hasCompleteText(id, file.bytes.toString('utf8'))
                : licenseSentences(file.bytes.toString('utf8')).complete.includes(id),
        );
        justifying.set(
            id,
            holding.map((file) => file.name),
        );
        if (holding.length === 0) {
            problems.push({
                rule: 'license-text-missing',
                reason: `no file has the complete ${id} terms (its SPDX template, list ${provenance().licenseListVersion})${by === 'the package' ? '' : `, which ${by} selects`}`,
            });
        }
        if (
            policy.licenseTexts.needsCopyright.includes(id) &&
            !files.some((file) => file.licenseLike && hasCopyrightLine(file.bytes.toString('utf8')))
        ) {
            problems.push({
                rule: 'license-text-missing',
                reason: `${id} requires keeping the copyright notice, and no license or notice file has a copyright line`,
            });
        }
    }
    // justifying: per selected license, the files whose complete terms select it (the notices must carry one).
    return { problems, identified, justifying, attributed };
}
// REUSE-IgnoreEnd
