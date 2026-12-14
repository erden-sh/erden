// Third-party code ported into Erden's Rust crates (ported/PORTED.json, whose `comment` gives the format), checked
// against the tree: generate-notices.mjs puts each entry in the notices of the fronts that link its files, and
// scripts/test/front.test.mjs fails on every problem `portedProblems` finds.
//
// The comments of every Rust file under a native-* crate's src/ are read with string and character literals skipped,
// so a generated fixture's text never counts. A file is a problem when its comments
// - name an entry's upstream (its package name or one of its `aliases`, as `mentionsName` matches) and the entry neither lists it in `files` nor
//   explains it in `references`;
// - say code was ported, translated, adapted, derived, copied or taken from, or is a port of, a source that is neither
//   Erden's own (an `@erden/` package, or a path that exists in this repository, as `ownSource` decides) nor named by
//   an entry ("not ported from" is a denial, not a source);
// - give a third-party npm package of the lockfile with an exact version (`<name> 1.2.3` or `<name>@1.2.3`) that no
//   entry names, unless PORTED.json's `mentions` lists the file for that package with why no code came from it;
// - cite a source file by path (`citedSourcePaths`: any word with a `/` that names a source file, relative, `./`,
//   absolute or a URL, as `lib/path.js`, `/deps/uv/src/uv-common.c` or `https://github.com/nodejs/node/blob/main/lib/path.js`)
//   that is not Erden's own, as `ownSourcePath` decides, while no entry lists the file in `files` or `references`
//   and `mentions` does not explain it. A file that says where its code came from is inventoried whatever its
//   wording: no port wording, upstream name or version is needed for the citation to count.
// A port whose comments cite nothing, name no upstream and use no port wording is not found: no deterministic test
// tells code written from a specification or from behavior from code translated from an upstream's source. Such a
// port is found only by review, and PORTED.json's `comment` says so.
// An entry is a problem when a listed file is missing, a license file is missing, unlisted or not of its recorded
// SHA-256, its license is refused by the native front's license policy (as code: no content-only license), a listed
// file is outside the native-* crates, or it is not pinned to a full commit.
import { execFileSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { existsSync, readFileSync, readdirSync, statSync } from 'node:fs';
import { dirname, isAbsolute, join, posix, relative, resolve, sep } from 'node:path';

import { parseLicenseExpression, selectLicenses } from '../../reasoner/qualification/license-policy.mjs';

const qualification = import.meta.dirname;
const repository = resolve(qualification, '..', '..');

/**
 * The permissive class of third-party-ip-spec section 3 (the owner-approved framework of 2026-12-13): licenses that
 * ask for attribution only. Ported code is incorporated, so every license selected for it must be one of these.
 * CC-BY-* is permissive too, but not a software license: on code it needs the owner's approval, so it is not here.
 */
export const PORTED_PERMISSIVE = Object.freeze([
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
 * Licenses ported code may carry only as an alternative that is not selected, as a closed list of SPDX identifiers (an
 * identifier merely shaped like one, `MPL-999.0`, is unclassified and refused):
 * - weak or file-level copyleft and share-alike content (LGPL, MPL, CDDL, CC-BY-SA): the copyleft exceptions the spec
 *   allows for crates never apply to ported code;
 * - CC-BY, which is permissive but needs the owner's approval for code, so it is never selected for ported code.
 */
const PORTED_ALTERNATIVE_ONLY = Object.freeze([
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
const PORTED_BANNED = Object.freeze([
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
function expressionLeaves(node) {
    if (node.and !== undefined || node.or !== undefined) {
        return (node.and ?? node.or).flatMap((child) => expressionLeaves(child));
    }
    return [node];
}

/**
 * The licenses `entry.license` selects for ported code. Ported code is incorporated, so (third-party-ip-spec
 * section 3):
 * - no identifier of the banned class may appear anywhere in the expression, not even as an unselected alternative;
 * - every other identifier must be classified: permissive (`PORTED_PERMISSIVE`) or weak copyleft, the latter only as
 *   an alternative that is not selected (`PORTED_ALTERNATIVE_ONLY`, CC-BY included); an unknown identifier, a
 *   `LicenseRef-*` and a `WITH` exception are refused;
 * - the selection is the native front's license policy's (license-policy.json, read with
 *   reasoner/qualification/license-policy.mjs, as code, so no content-only license), and every selected license must
 *   be permissive, whatever that policy or an exception in it allows for crates.
 * Throws when any of these refuses it.
 */
export function portedLicenseSelection(key, entry, root = repository) {
    const component = `ported ${key}`;
    const tree = typeof entry.license === 'string' ? parseLicenseExpression(entry.license) : undefined;
    if (tree === undefined) {
        throw new Error(`not an SPDX license expression: ${component}`);
    }
    for (const leaf of expressionLeaves(tree)) {
        const identifiers = leaf.exception === undefined ? [leaf.license] : [leaf.license, leaf.exception];
        const banned = identifiers.find((identifier) => PORTED_BANNED.some((pattern) => pattern.test(identifier)));
        if (banned !== undefined) {
            throw new Error(`${banned} is banned, in any position of an expression: ${component}`);
        }
        if (leaf.exception !== undefined) {
            throw new Error(
                `ported code takes no license exception, not ${leaf.license} WITH ${leaf.exception}: ${component}`,
            );
        }
        const classified = PORTED_PERMISSIVE.includes(leaf.license) || PORTED_ALTERNATIVE_ONLY.includes(leaf.license);
        if (!classified) {
            throw new Error(`${leaf.license} is not a classified license for ported code: ${component}`);
        }
    }
    const policy = JSON.parse(readFileSync(join(root, 'native-cli', 'qualification', 'license-policy.json'), 'utf8'));
    const selected = selectLicenses(entry.license, policy, component, { codeIn: () => ['it is ported code'] });
    const refused = selected.filter((license) => !PORTED_PERMISSIVE.includes(license));
    if (refused.length > 0) {
        throw new Error(`ported code takes only a permissive license, not ${refused.join(' and ')}: ${component}`);
    }
    return selected;
}

/** Port wording, and the words after it that say where the code came from. */
const PORT_WORDING =
    /\b(?:ported|translated|transliterated|adapted|derived|copied|taken|lifted|port)\s+(?:of|from)\s+((?:\S+\s*){1,6})/giu;

/**
 * Whether the words after port wording name Erden's own source: a package of the `@erden/` scope, or a path that
 * exists in the repository at `sourceRoot` (`packages/project/src/check.ts`, `packages/package-format`). Anything else,
 * `js-yaml/lib/loader.js` included, is a third-party source.
 */
export function ownSource(source, sourceRoot = repository) {
    for (const word of source.split(/\s+/u)) {
        const token = word.replace(/^[`'"(\[]+/u, '').replace(/[`'")\],;:.!?]+$/u, '');
        if (token.startsWith('@erden/')) {
            return true;
        }
        if (!token.includes('/') || token.startsWith('/') || token.split('/').includes('..')) {
            continue;
        }
        const path = resolve(sourceRoot, token);
        // Inside the repository by path components, with the platform's separator: on Windows `resolve` gives
        // backslashes, so a `/` prefix test would place every path outside it.
        const inside = relative(resolve(sourceRoot), path);
        if (
            inside !== '' &&
            inside !== '..' &&
            !inside.startsWith(`..${sep}`) &&
            !isAbsolute(inside) &&
            existsSync(path)
        ) {
            return true;
        }
    }
    return false;
}

/** The extensions of source files a comment may cite. */
const SOURCE_EXTENSION = /\.(?:js|mjs|cjs|ts|mts|cts|jsx|tsx|c|h|cc|cpp|hpp|py|go|java|rs)$/iu;

/**
 * The source files `text` cites by path. The text is split at whitespace and at the delimiters of Markdown and
 * quoting (`[ ] ( ) < > { }`, backticks and quotes), so a Markdown link's text and its target are each a word, and each
 * word loses the punctuation and emphasis after it, a `#fragment`, a `?query` and a `:line[:column]`. A word that then
 * holds a `/` and ends with a source extension is cited. Relative (`lib/path.js`, `./lib/path.js`,
 * `../lib/path.js`), absolute (`/lib/path.js`) and URL (`https://host/lib/path.js`) forms all count. A word without a
 * `/` does not: product names end the same way (`Node.js`, `N3.js`).
 */
export function citedSourcePaths(text) {
    const cited = [];
    for (const word of text.split(/[\s[\]()<>{}`"'\u2018\u2019\u201c\u201d]+/u)) {
        let token = word;
        for (;;) {
            const trimmed = token
                .replace(/^[*_]+/u, '')
                .replace(/[,;!?*_]+$/u, '')
                .replace(/[.:]+$/u, '')
                .replace(/[#?].*$/u, '')
                .replace(/:\d+(?::\d+)?$/u, '');
            if (trimmed === token) {
                break;
            }
            token = trimmed;
        }
        if (token.includes('/') && SOURCE_EXTENSION.test(token)) {
            cited.push(token);
        }
    }
    return cited;
}

/**
 * Erden's own files at `sourceRoot`, repository-relative with `/`: git's index when `sourceRoot` is a checkout, else
 * every file but dependencies and build output. Third-party code kept in the tree (the ported license texts, and the
 * crates license-policy.json `vendored` lists) is not Erden's own.
 */
export function ownFiles(sourceRoot = repository) {
    let files;
    try {
        files = execFileSync('git', ['ls-files', '-z'], {
            cwd: sourceRoot,
            encoding: 'utf8',
            stdio: ['ignore', 'pipe', 'ignore'],
            maxBuffer: 256 * 1024 * 1024,
        })
            .split('\0')
            .filter((file) => file !== '');
    } catch {
        files = readdirSync(sourceRoot, { recursive: true, withFileTypes: true })
            .filter((entry) => entry.isFile())
            .map((entry) => relative(sourceRoot, join(entry.parentPath, entry.name)).split(sep).join('/'))
            .filter(
                (file) => !file.split('/').some((part) => ['.git', 'node_modules', 'target', 'dist'].includes(part)),
            );
    }
    const policyPath = join(sourceRoot, 'native-cli', 'qualification', 'license-policy.json');
    const vendored = existsSync(policyPath)
        ? Object.values(JSON.parse(readFileSync(policyPath, 'utf8')).vendored ?? {}).map(({ path }) => `${path}/`)
        : [];
    return files.filter(
        (file) =>
            !file.startsWith('native-cli/qualification/ported/') &&
            !vendored.some((directory) => file.startsWith(directory)),
    );
}

/** Erden's own repository, as a URL may name it. */
const OWN_REPOSITORY_URL = /^https?:\/\/(?:github\.com|raw\.githubusercontent\.com)\/erden-sh\/erden\//iu;

/**
 * Whether a cited source path (`citedSourcePaths`) is Erden's own. A URL is when it is of Erden's repository, and is
 * not otherwise. Any other path is first normalized (`.` and `..` resolved, and the leading `/`, `./` and `../` that a
 * path relative to some other file starts with dropped); it is Erden's when a file of `files` (`ownFiles`) is that path
 * or ends with it (a path relative to a package's or crate's root, `store/operation.ts`), or when it lies in a
 * directory two levels deep that holds Erden's files (build output such as `apps/cli/dist/bin.js`). Anything else,
 * `lib/path.js` of Node.js among them, is an upstream source.
 */
export function ownSourcePath(cited, files) {
    if (/^[a-z][a-z0-9+.-]*:\/\//iu.test(cited)) {
        return OWN_REPOSITORY_URL.test(cited);
    }
    const path = posix
        .normalize(cited)
        .replace(/^\/+/u, '')
        .replace(/^(?:\.\.?\/)+/u, '');
    if (path === '' || path === '.' || path === '..') {
        return false;
    }
    const parts = path.split('/');
    const directory = parts.length > 2 ? `${parts[0]}/${parts[1]}/` : undefined;
    return files.some(
        (file) => file === path || file.endsWith(`/${path}`) || (directory !== undefined && file.startsWith(directory)),
    );
}

function sha256(bytes) {
    return createHash('sha256').update(bytes).digest('hex');
}

function escapeRegExp(text) {
    return text.replaceAll(/[.*+?^${}()|[\]\\]/gu, '\\$&');
}

/**
 * Whether `text` mentions `name`, ASCII case ignored, because prose capitalizes names (`N3.js`, `YAML`). Letters,
 * digits, `.`, `_` and `-` make up npm names, so none may come right before the name, and none but `.` right after it:
 * `yaml` is not found in `js-yaml`, `pnpm-lock.yaml` or `yaml-language`. Every other neighbor is a boundary (`//n3`,
 * `/n3`, `n3@latest`, `n3/lib`, `(n3)`, `` `n3` ``), and a `.` after the name always ends it (`n3.`, `n3.js`,
 * `yaml.v3`), because a missed mention costs a license notice while a false one costs a review. An unscoped name
 * right after `@<scope>/` is part of a scoped package (`toml` in `@iarna/toml`), which matches only as its own whole
 * `@scope/name`.
 */
export function mentionsName(text, name) {
    return new RegExp(`${nameStart(name)}(?![a-z0-9_-])`, 'u').test(asciiLower(text));
}

// `text` with ASCII A-Z lowered and every other character kept. Case-insensitive regular expressions also fold Unicode
// (the Kelvin sign to `k`, long s to `s`), which would let a non-ASCII neighbor count as a name character.
export function asciiLower(text) {
    let lowered = '';
    for (const character of text) {
        const code = character.codePointAt(0);
        lowered += code >= 65 && code <= 90 ? String.fromCodePoint(code + 32) : character;
    }
    return lowered;
}

// `name`, ASCII-lowered, where a mention may start: mentionsName's left boundary and scope exception.
function nameStart(name) {
    const scope = name.startsWith('@') ? '' : '(?<!@[a-z0-9._-]+/)';
    return `(?<![a-z0-9._-])${scope}${escapeRegExp(asciiLower(name))}`;
}

/** The comments of Rust source `text`, each with its line, string, raw string and character literals skipped. */
export function rustComments(text) {
    const comments = [];
    let line = 1;
    let index = 0;
    function advance(to) {
        for (let at = index; at < to; at += 1) {
            if (text[at] === '\n') {
                line += 1;
            }
        }
        index = to;
    }
    while (index < text.length) {
        const rest = text.slice(index, index + 3);
        const previous = index === 0 ? '' : text[index - 1];
        if (rest.startsWith('//')) {
            const end = text.indexOf('\n', index);
            const stop = end === -1 ? text.length : end;
            comments.push({ line, text: text.slice(index, stop) });
            advance(stop);
        } else if (rest.startsWith('/*')) {
            const start = line;
            let depth = 0;
            let at = index;
            while (at < text.length) {
                if (text.startsWith('/*', at)) {
                    depth += 1;
                    at += 2;
                } else if (text.startsWith('*/', at)) {
                    depth -= 1;
                    at += 2;
                    if (depth === 0) {
                        break;
                    }
                } else {
                    at += 1;
                }
            }
            comments.push({ line: start, text: text.slice(index, at) });
            advance(at);
        } else if (
            /[rb]/u.test(text[index]) &&
            !/[A-Za-z0-9_]/u.test(previous) &&
            /^(?:br|r)#*"/u.test(text.slice(index, index + 260))
        ) {
            const opening = /^(?:br|r)(#*)"/u.exec(text.slice(index, index + 260));
            const closing = `"${opening[1]}`;
            const end = text.indexOf(closing, index + opening[0].length);
            advance(end === -1 ? text.length : end + closing.length);
        } else if (text[index] === '"') {
            let at = index + 1;
            while (at < text.length && text[at] !== '"') {
                at += text[at] === '\\' ? 2 : 1;
            }
            advance(at + 1);
        } else if (text[index] === "'") {
            const literal = /^'(?:\\(?:u\{[0-9A-Fa-f]+\}|x[0-9A-Fa-f]{2}|.)|[^\\'\n])'/u.exec(
                text.slice(index, index + 16),
            );
            advance(index + (literal === null ? 1 : literal[0].length));
        } else {
            advance(index + 1);
        }
    }
    return comments;
}

/** Every Rust file under a native-* crate's src/, relative to `root`, with `/` separators. */
export function nativeRustFiles(root = repository) {
    const files = [];
    for (const crate of readdirSync(root)
        .filter((name) => name.startsWith('native-'))
        .sort()) {
        const source = join(root, crate, 'src');
        if (!existsSync(source)) {
            continue;
        }
        for (const entry of readdirSync(source, { recursive: true, withFileTypes: true })) {
            if (entry.isFile() && entry.name.endsWith('.rs')) {
                files.push(relative(root, join(entry.parentPath, entry.name)).split('\\').join('/'));
            }
        }
    }
    return files.sort();
}

/** The Cargo package name of the crate that holds `file` (relative to `root`): the nearest Cargo.toml above it. */
export function crateOf(file, root = repository) {
    let directory = dirname(join(root, file));
    while (directory.startsWith(root)) {
        const manifest = join(directory, 'Cargo.toml');
        if (existsSync(manifest)) {
            const name = /^\[package\][^[]*?^name\s*=\s*"([^"]+)"/mu.exec(readFileSync(manifest, 'utf8'))?.[1];
            if (name !== undefined) {
                return name;
            }
        }
        directory = dirname(directory);
    }
    throw new Error(`${file} is in no crate`);
}

/** PORTED.json under `root`. */
export function readPorted(root = repository) {
    return JSON.parse(readFileSync(join(root, 'native-cli', 'qualification', 'ported', 'PORTED.json'), 'utf8'));
}

/** The third-party npm packages of the lockfile under `root` (no workspace or `@erden/` package). */
function lockedNpmPackages(root) {
    const path = join(root, 'pnpm-lock.yaml');
    if (!existsSync(path)) {
        return [];
    }
    const names = new Set();
    for (const match of readFileSync(path, 'utf8').matchAll(/^ {2}'?((?:@[a-z0-9._-]+\/)?[a-z0-9._-]+)@\d/gmu)) {
        if (!match[1].startsWith('@erden/')) {
            names.add(match[1]);
        }
    }
    return [...names].sort();
}

/** Every problem of PORTED.json and the Rust comments under `root`, as messages. */
export function portedProblems(root = repository, { sourceRoot = root } = {}) {
    const problems = [];
    const directory = join(root, 'native-cli', 'qualification', 'ported');
    const ported = readPorted(root);
    const entries = Object.entries(ported.entries ?? {});
    // A scoped npm package's entry (`@scope/name@1.2.3`) keeps its texts in `@scope/name@1.2.3/`.
    const keptDirectories = readdirSync(directory).flatMap((name) =>
        name.startsWith('@') && statSync(join(directory, name)).isDirectory()
            ? readdirSync(join(directory, name)).map((inner) => `${name}/${inner}`)
            : [name],
    );
    for (const name of keptDirectories) {
        if (name !== 'PORTED.json' && !Object.hasOwn(ported.entries ?? {}, name)) {
            problems.push(`ported/${name} is not an entry of ported/PORTED.json`);
        }
    }
    for (const [key, entry] of entries) {
        try {
            portedLicenseSelection(key, entry, root);
        } catch (error) {
            problems.push(`${key}: the license policy refuses ${String(entry.license)} (${error.message})`);
        }
        if (typeof entry.commit !== 'string' || !/^[0-9a-f]{40}$/u.test(entry.commit)) {
            problems.push(`${key}: no full upstream commit`);
        }
        if (typeof entry.repository !== 'string' || !entry.repository.startsWith('https://')) {
            problems.push(`${key}: no upstream repository URL`);
        }
        for (const field of ['project', 'tag', 'copyright', 'description']) {
            if (typeof entry[field] !== 'string' || entry[field] === '') {
                problems.push(`${key}: no ${field}`);
            }
        }
        if (
            entry.aliases !== undefined &&
            (!Array.isArray(entry.aliases) ||
                entry.aliases.some((alias) => typeof alias !== 'string' || alias.trim() === ''))
        ) {
            problems.push(`${key}: aliases is not a list of names`);
        }
        if (!Array.isArray(entry.files) || entry.files.length === 0) {
            problems.push(`${key}: no files`);
        }
        for (const file of entry.files ?? []) {
            if (!existsSync(join(root, file))) {
                problems.push(`${key}: ${file} is missing`);
            }
            // The fronts' notices carry the native-* crates; an engine binary carries its engine's own notices.
            if (!/^native-[a-z0-9-]+\//u.test(file)) {
                problems.push(`${key}: ${file} is outside the native-* crates, whose notices the fronts carry`);
            }
        }
        for (const file of Object.keys(entry.references ?? {})) {
            if (!existsSync(join(root, file))) {
                problems.push(`${key}: the reference ${file} is missing`);
            }
        }
        const kept = join(directory, key);
        const onDisk = existsSync(kept) && statSync(kept).isDirectory() ? readdirSync(kept).sort() : [];
        const listed = Object.keys(entry.licenseFiles ?? {}).sort();
        if (listed.length === 0) {
            problems.push(`${key}: no license file`);
        }
        for (const name of listed) {
            const record = entry.licenseFiles[name];
            if (!onDisk.includes(name)) {
                problems.push(`${key}: ported/${key}/${name} is missing`);
            } else if (record.sha256 !== sha256(readFileSync(join(kept, name)))) {
                problems.push(`${key}: ported/${key}/${name} does not have its recorded SHA-256`);
            }
            if (
                typeof entry.commit === 'string' &&
                (typeof record.url !== 'string' || !record.url.includes(`/${entry.commit}/`))
            ) {
                problems.push(`${key}: the URL of ${name} is not at the entry's commit`);
            }
        }
        for (const name of onDisk.filter((file) => !listed.includes(file))) {
            problems.push(`${key}: ported/${key}/${name} is not listed`);
        }
    }

    const named = entries.flatMap(([key, entry]) =>
        [
            key.slice(0, key.lastIndexOf('@')),
            ...(Array.isArray(entry.aliases) ? entry.aliases : []).filter(
                (alias) => typeof alias === 'string' && alias.trim() !== '',
            ),
        ].map((name) => ({ key, entry, name })),
    );
    const known = new Set(named.map(({ name }) => asciiLower(name)));
    const mentions = ported.mentions ?? {};
    for (const [name, files] of Object.entries(mentions)) {
        for (const file of Object.keys(files)) {
            if (!existsSync(join(root, file))) {
                problems.push(`mentions: ${name}'s ${file} is missing`);
            }
        }
    }
    const versioned = lockedNpmPackages(root)
        .filter((name) => !known.has(asciiLower(name)))
        .map((name) => ({
            name,
            pattern: new RegExp(`${nameStart(name)}(?:@| v?)\\d+\\.\\d+\\.\\d+`, 'u'),
        }));
    const inventoried = new Set([
        ...entries.flatMap(([, entry]) => [...(entry.files ?? []), ...Object.keys(entry.references ?? {})]),
        ...Object.values(mentions).flatMap((files) => Object.keys(files)),
    ]);
    const own = ownFiles(sourceRoot);
    for (const file of nativeRustFiles(root)) {
        const comments = rustComments(readFileSync(join(root, file), 'utf8'));
        const reported = new Set();
        if (!inventoried.has(file)) {
            const cited = comments
                .flatMap((comment) => citedSourcePaths(comment.text).map((path) => ({ comment, path })))
                .find(({ path }) => !ownSourcePath(path, own));
            if (cited !== undefined) {
                problems.push(
                    `${file}:${String(cited.comment.line)} cites ${cited.path}, which is not Erden's, but no ported/PORTED.json entry lists ${file} and mentions does not explain it`,
                );
            }
        }
        for (const { key, entry, name } of named) {
            const listed = (entry.files ?? []).includes(file) || Object.hasOwn(entry.references ?? {}, file);
            const mention = comments.find((comment) => mentionsName(comment.text, name));
            if (!listed && mention !== undefined && !reported.has(key)) {
                reported.add(key);
                problems.push(`${file}:${String(mention.line)} names ${name}, but ${key} does not list ${file}`);
            }
        }
        for (const comment of comments) {
            for (const match of comment.text.matchAll(PORT_WORDING)) {
                const source = match[1];
                // "not ported from V8": a denial, not a source.
                if (/\b(?:not|never)\s+$/u.test(comment.text.slice(0, match.index))) {
                    continue;
                }
                if (!ownSource(source, sourceRoot) && ![...known].some((name) => mentionsName(source, name))) {
                    problems.push(
                        `${file}:${String(comment.line)} says code came from "${source.trim()}", which no ported/PORTED.json entry names`,
                    );
                }
            }
            for (const { name, pattern } of versioned) {
                if (pattern.test(asciiLower(comment.text)) && !Object.hasOwn(mentions[name] ?? {}, file)) {
                    problems.push(
                        `${file}:${String(comment.line)} names ${name} at an exact version, which no ported/PORTED.json entry names`,
                    );
                }
            }
        }
    }
    return problems;
}

/** The PORTED.json entries whose files belong to one of `crates` (Cargo package names), each with those files. */
export function portedEntriesFor(crates, root = repository) {
    const linked = new Set(crates);
    return Object.entries(readPorted(root).entries)
        .map(([key, entry]) => ({ key, entry, files: entry.files.filter((file) => linked.has(crateOf(file, root))) }))
        .filter(({ files }) => files.length > 0);
}

/** The SHA-256 of PORTED.json, as front-notices.json records it. */
export function portedDigest(root = repository) {
    return `sha256:${sha256(readFileSync(join(root, 'native-cli', 'qualification', 'ported', 'PORTED.json')))}`;
}

/**
 * The problems of a front's notices directory (a committed notice set, or THIRD-PARTY-NOTICES/erden-front/ of a built
 * archive) for the PORTED.json entries `keys`: each must be in its THIRD-PARTY-NOTICES.md with its project, version,
 * repository, commit and copyright, and each of its license texts in licenses/, named by and of its SHA-256.
 */
export function portedNoticeProblems(directory, keys, root = repository) {
    const problems = [];
    const entries = readPorted(root).entries;
    const notices = readFileSync(join(directory, 'THIRD-PARTY-NOTICES.md'), 'utf8');
    for (const key of keys) {
        const entry = entries[key];
        if (entry === undefined) {
            problems.push(`${key} is not an entry of ported/PORTED.json`);
            continue;
        }
        const version = key.slice(key.lastIndexOf('@') + 1);
        const heading = `- ${entry.project} ${version} (${entry.repository}, commit ${entry.commit}): \`${entry.license}\`, ${entry.copyright};`;
        if (!notices.includes(heading)) {
            problems.push(`THIRD-PARTY-NOTICES.md has no notice of ported ${key}`);
        }
        for (const [name, record] of Object.entries(entry.licenseFiles)) {
            const path = join(directory, 'licenses', `${record.sha256}.txt`);
            if (!existsSync(path) || sha256(readFileSync(path)) !== record.sha256) {
                problems.push(`licenses/${record.sha256}.txt (${key} ${name}) is missing or altered`);
            } else if (!notices.includes(`licenses/${record.sha256}.txt (${name}, sha256:${record.sha256})`)) {
                problems.push(`THIRD-PARTY-NOTICES.md does not name ${key}'s ${name}`);
            }
        }
    }
    return problems;
}
