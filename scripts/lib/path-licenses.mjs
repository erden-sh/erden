// Licenses that a crate carries for some of its paths only, beyond its Cargo `license` field, for the notice generators
// (native-cli/qualification/generate-notices.mjs, shacl/qualification/generate-evidence.mjs). No source is parsed for
// licenses here: for each crate in PATH_LICENSES, the license policy holds a reviewed list (`reviewedSources`) of every
// file of the package under its roots (and any other file rustc's dep-info names), each with its SHA-256, the SPDX
// expression a person read for it, and the exact notices it carries (by id in the crate's `notices`), or "none"; files
// that no binary compiles are marked `compiled: false`. The generator ships exactly those notices, and fails when a file
// is missing from the list, unlisted, a symbolic link the list does not record, or not of its recorded hash: a new
// version, an edit or a new file needs a new review. scripts/test/path-licenses.test.mjs checks the list against the
// dep-info of every binary these crates are compiled into.
// - regex-syntax 0.8 declares `MIT OR Apache-2.0` and compiles its Unicode tables (src/unicode_tables/) under the
//   Unicode, Inc. license kept beside them (src/unicode_tables/LICENSE-UNICODE);
// - libm 0.2 declares `MIT` and compiles musl's and FreeBSD's math code (src/math/), whose sources carry their own
//   notices (Sun Microsystems' SunPro grant, David Schultz's BSD-2-Clause terms, Alexei Sibidanov's MIT copyright);
// - purrdf-shapes 3 declares `MIT OR Apache-2.0 OR MulanPSL-2.0` and compiles in (include_str!) the W3C SHACL 1.2
//   vocabularies in spec/, which its licenses/inventory.json gives under W3C-20150513, with the text in
//   licenses/third-party/shacl/. The vocabularies carry no notice of their own, so W3C's copyright notice for them
//   (the W3C Short Notice that license asks for then) is kept in scripts/lib/path-notices/ and shipped with the text.
// The policy must allow each license (selectLicenses), and its complete text (by its SPDX template,
// scripts/lib/license-texts.mjs) must ship: a license file named here, or a reviewed notice that is the whole text.
import { createHash } from 'node:crypto';
import { existsSync, lstatSync, readFileSync, readdirSync, realpathSync } from 'node:fs';
import { dirname, join, posix, relative, sep } from 'node:path';
import { fileURLToPath } from 'node:url';

import { selectLicenses } from '../../reasoner/qualification/license-policy.mjs';

import { ALTERNATIVE_ONLY, PERMISSIVE, classifiedExpression } from './license-classes.mjs';
import { hasCompleteText, hasCopyrightLine, licenseListVersion } from './license-texts.mjs';

/** The crates in scope, each with the license files that ship for its path licenses (beside its reviewed notices). */
export const PATH_LICENSES = Object.freeze({
    'regex-syntax': [
        { license: 'Unicode-DFS-2016', path: 'src/unicode_tables/', text: 'src/unicode_tables/LICENSE-UNICODE' },
    ],
    libm: [],
    'purrdf-shapes': [
        {
            license: 'W3C-20150513',
            path: 'spec/',
            text: 'licenses/third-party/shacl/0-W3C-software-document-2015.html',
            notice: 'purrdf-shapes-spec-W3C.txt',
        },
    ],
});
/** The licenses whose terms require keeping the copyright notice: a text of one counts only with a copyright line. */
const NEEDS_COPYRIGHT = Object.freeze(['BSD-2-Clause', 'SunPro', 'Unicode-DFS-2016', 'W3C-20150513']);
/** Kept copyright notices for paths whose files carry none, with their provenance (PROVENANCE.json). */
const PATH_NOTICES = join(dirname(fileURLToPath(import.meta.url)), 'path-notices');

/** The text of a file as a license text: an HTML page without its markup and entities. */
export function licenseText(name, text) {
    if (!/\.html?$/iu.test(name)) {
        return text;
    }
    return text
        .replaceAll(/<(script|style)[\s\S]*?<\/\1>/giu, ' ')
        .replaceAll(/<[^>]+>/gu, ' ')
        .replaceAll('&nbsp;', ' ')
        .replaceAll('&quot;', '"')
        .replaceAll('&lt;', '<')
        .replaceAll('&gt;', '>')
        .replaceAll('&copy;', '©')
        .replaceAll('&amp;', '&');
}

function sha256(bytes) {
    return createHash('sha256').update(bytes).digest('hex');
}

/**
 * The kept notice `name` for `component`, checked against its SHA-256 in path-notices/PROVENANCE.json, and every file it
 * covers against the package's: the package's files under `path` must be exactly the covered ones, with their hashes.
 */
function keptNotice(name, component, packageDirectory, path) {
    const provenance = JSON.parse(readFileSync(join(PATH_NOTICES, 'PROVENANCE.json'), 'utf8')).notices[name];
    if (provenance === undefined || provenance.component !== component) {
        throw new Error(`${component}: path-notices/PROVENANCE.json has no ${name} for it; derive the notice again`);
    }
    const bytes = readFileSync(join(PATH_NOTICES, name));
    if (sha256(bytes) !== provenance.sha256) {
        throw new Error(`path-notices/${name} does not have its recorded SHA-256`);
    }
    const directory = join(packageDirectory, path);
    const present = readdirSync(directory, { recursive: true, withFileTypes: true })
        .filter((entry) => entry.isFile() && !/^README(?:\.md)?$/u.test(entry.name))
        .map((entry) => posix.join(path, relative(directory, join(entry.parentPath, entry.name)).split(sep).join('/')))
        .sort();
    const covered = Object.keys(provenance.covers).sort();
    if (present.join('\n') !== covered.join('\n')) {
        throw new Error(
            `${component}: path-notices/${name} covers ${covered.join(', ')}, and ${path} holds ${present.join(', ')}`,
        );
    }
    for (const file of covered) {
        if (sha256(readFileSync(join(packageDirectory, file))) !== provenance.covers[file].sha256) {
            throw new Error(`${component}: ${file} is not the file path-notices/${name} was derived for`);
        }
    }
    return { originalName: name, path: join(PATH_NOTICES, name), bytes };
}

/**
 * The policy with its `permissiveAttributionOnly` licenses allowed: each is a code license selectable on its own.
 */
export function effectivePolicy(policy) {
    const extra = Object.keys(policy.permissiveAttributionOnly ?? {});
    if (extra.length === 0) {
        return policy;
    }
    return {
        ...policy,
        allowedIdentifiers: [...new Set([...policy.allowedIdentifiers, ...extra])].sort(),
        selections: { ...policy.selections, ...Object.fromEntries(extra.map((id) => [id, [id]])) },
    };
}

function toPosix(path) {
    return path.split(sep).join('/');
}

/** Every file under `root` of a package, as package paths, with symbolic links reported as such (not followed). */
function filesUnder(packageDirectory, root) {
    const directory = join(packageDirectory, root);
    if (!existsSync(directory)) {
        return [];
    }
    return readdirSync(directory, { recursive: true, withFileTypes: true })
        .filter((entry) => !entry.isDirectory())
        .map((entry) => toPosix(relative(packageDirectory, join(entry.parentPath, entry.name))))
        .sort();
}

/**
 * The reviewed list of `component` in the policy, checked against the package: every file under its roots listed and
 * every listed file present, a regular file (or the symbolic link the list records, resolved inside the package), of
 * its recorded SHA-256. Returns the list.
 */
export function reviewedSourcesOf(component, policy, packageDirectory) {
    const reviewed = policy.reviewedSources?.[component];
    if (reviewed === undefined) {
        throw new Error(
            `${component} has no reviewed list of its files in the license policy (reviewedSources); review its sources`,
        );
    }
    const listed = Object.keys(reviewed.files).sort();
    const present = [...new Set(reviewed.roots.flatMap((root) => filesUnder(packageDirectory, root)))].sort();
    const unlisted = present.filter((path) => !Object.hasOwn(reviewed.files, path));
    if (unlisted.length > 0) {
        throw new Error(`${component}: ${unlisted.join(', ')} is not in the reviewed list; review it`);
    }
    const realPackage = realpathSync(packageDirectory);
    for (const path of listed) {
        const entry = reviewed.files[path];
        const absolute = join(packageDirectory, path);
        if (!existsSync(absolute)) {
            throw new Error(`${component}: ${path}, in the reviewed list, is not in the package`);
        }
        const link = lstatSync(absolute).isSymbolicLink();
        const target = toPosix(relative(realPackage, realpathSync(absolute)));
        if (link !== (entry.realPath !== undefined) || (link && target !== entry.realPath)) {
            throw new Error(
                `${component}: ${path} ${link ? `is a symbolic link to ${target}` : 'is not a symbolic link'}, and the reviewed list records ${entry.realPath === undefined ? 'a regular file' : `a link to ${entry.realPath}`}`,
            );
        }
        if (target.startsWith('..') || !lstatSync(realpathSync(absolute)).isFile()) {
            throw new Error(`${component}: ${path} is not a file inside the package`);
        }
        if (sha256(readFileSync(absolute)) !== entry.sha256) {
            throw new Error(
                `${component}: ${path} is not the file the reviewed list records (SHA-256); review it again`,
            );
        }
        for (const id of Array.isArray(entry.notices) ? entry.notices : []) {
            if (!Object.hasOwn(reviewed.notices, id)) {
                throw new Error(`${component}: ${path} names notice ${id}, which the reviewed list does not hold`);
            }
        }
        if (!Array.isArray(entry.notices) && entry.notices !== 'none') {
            throw new Error(`${component}: ${path} has neither a list of notices nor "none"`);
        }
    }
    return reviewed;
}

/**
 * The licenses `license` (the SPDX expression read for `path`) selects under `policy`. Every identifier and exception
 * in it is first checked wherever it stands (scripts/lib/license-classes.mjs, as for ported code): none banned, every
 * license classified, as permissive (the spec's class, or one of the policy's `permissiveAttributionOnly` owner
 * decisions) or as allowed only as an alternative that is not selected (weak copyleft and share-alike, or the policy's
 * `alternativeOnlyIdentifiers`), and every exception one the policy allows; unknown identifiers and LicenseRefs are
 * refused. The policy then selects, and every license selected must be permissive.
 */
function allowed(license, path, item, policy) {
    const component = `${item.name}@${item.version}`;
    const permissive = [...PERMISSIVE, ...Object.keys(policy.permissiveAttributionOnly ?? {})];
    try {
        classifiedExpression(license, component, {
            permissive,
            alternativeOnly: [...ALTERNATIVE_ONLY, ...(policy.alternativeOnlyIdentifiers ?? [])],
            exceptions: policy.allowedIdentifiers.filter((identifier) => identifier.endsWith('-exception')),
            subject: 'a compiled file',
        });
        const selected = selectLicenses(license, policy, component);
        const refused = selected.filter((identifier) => !permissive.includes(identifier));
        if (refused.length > 0) {
            throw new Error(`${refused.join(', ')} is allowed only as an alternative that is not selected`);
        }
        return selected;
    } catch (error) {
        throw new Error(
            `${component} compiles ${path} under \`${license}\`, which the license policy does not allow: ${error instanceof Error ? error.message : String(error)}`,
            { cause: error },
        );
    }
}

/**
 * Classifies the declared license of a crate without path licenses, as `allowed` does, without selecting (the
 * generator selects). Cargo still accepts `/` as a deprecated `OR` (`MIT/Apache-2.0`), which is not SPDX syntax, so
 * it is read as `OR` here; the policy's selection of such an expression stays keyed by its original text.
 */
function classifiedDeclared(item, policy) {
    const component = `${item.name}@${item.version}`;
    const expression = typeof item.license === 'string' ? item.license.replaceAll('/', ' OR ') : item.license;
    try {
        classifiedExpression(expression, component, {
            permissive: [...PERMISSIVE, ...Object.keys(policy.permissiveAttributionOnly ?? {})],
            alternativeOnly: [...ALTERNATIVE_ONLY, ...(policy.alternativeOnlyIdentifiers ?? [])],
            exceptions: policy.allowedIdentifiers.filter((identifier) => identifier.endsWith('-exception')),
            subject: 'a linked crate',
        });
    } catch (error) {
        throw new Error(
            `${component} is declared under \`${item.license}\`, which the license policy does not allow: ${error instanceof Error ? error.message : String(error)}`,
            { cause: error },
        );
    }
}

/**
 * The path licenses of a crate (`item`: name, version, license) under `policy`, and the files that hold their texts
 * and notices: `{ pathLicenses: [{ license, paths }], files: [{ originalName, path, bytes }] }`, `path` null for the
 * notice file written from the reviewed list. Throws when the reviewed list does not match the package, the policy
 * does not allow a license, or a license's complete text would not ship.
 */
export function pathLicensesOf(item, policy, packageDirectory) {
    // Every crate's declared license (Cargo metadata) passes the whole-expression classification, whether or not it
    // has path licenses: an alternative that is not selected may still be banned or unclassified.
    if (!Object.hasOwn(PATH_LICENSES, item.name)) {
        classifiedDeclared(item, policy);
        return { pathLicenses: [], files: [] };
    }
    const own = allowed(item.license, 'its sources (its declared license)', item, policy);
    const component = `${item.name}@${item.version}`;
    const reviewed = reviewedSourcesOf(component, policy, packageDirectory);
    const compiled = Object.entries(reviewed.files)
        .filter(([, entry]) => entry.compiled !== false)
        .sort(([left], [right]) => (left < right ? -1 : 1));
    const byLicense = new Map();
    for (const [path, entry] of compiled) {
        for (const license of allowed(entry.spdx, path, item, policy)) {
            if (!own.includes(license)) {
                byLicense.set(license, (byLicense.get(license) ?? new Set()).add(`${posix.dirname(path)}/`));
            }
        }
    }
    const recorded = new Set(allowed(reviewed.expression, '(the crate as reviewed)', item, policy));
    const found = new Set([...own, ...byLicense.keys()]);
    if ([...recorded].sort().join() !== [...found].sort().join()) {
        throw new Error(
            `${component}: the reviewed expression \`${reviewed.expression}\` selects ${[...recorded].sort().join(', ')}, and its declared license and files select ${[...found].sort().join(', ')}`,
        );
    }
    const files = [];
    const shipped = new Set();
    for (const entry of PATH_LICENSES[item.name]) {
        if (!byLicense.has(entry.license)) {
            throw new Error(`${component}: no reviewed file is under ${entry.license}, for which ${entry.text} ships`);
        }
        const path = join(packageDirectory, entry.text);
        const file = { originalName: posix.basename(entry.text), path, bytes: readFileSync(path) };
        const notice =
            entry.notice === undefined ? null : keptNotice(entry.notice, component, packageDirectory, entry.path);
        const text = licenseText(file.originalName, file.bytes.toString('utf8'));
        if (!hasCompleteText(entry.license, text)) {
            throw new Error(
                `${component}: ${file.originalName} does not hold the complete ${entry.license} terms (its SPDX template, license list ${licenseListVersion()})`,
            );
        }
        if (NEEDS_COPYRIGHT.includes(entry.license) && !hasCopyrightLine(notice?.bytes.toString('utf8') ?? text)) {
            throw new Error(
                `${component}: ${notice?.originalName ?? file.originalName} has no copyright line, which ${entry.license} requires keeping`,
            );
        }
        files.push(file);
        if (notice !== null) {
            files.push(notice);
        }
        shipped.add(entry.license);
    }
    // The reviewed notices of the compiled files, each distinct one once, with the files that carry it.
    const carriers = new Map();
    for (const [path, entry] of compiled) {
        for (const id of Array.isArray(entry.notices) ? entry.notices : []) {
            carriers.set(id, [...(carriers.get(id) ?? []), { path, spdx: entry.spdx }]);
        }
    }
    const noticeTexts = [...carriers.keys()].map((id) => reviewed.notices[id]);
    for (const license of byLicense.keys()) {
        if (shipped.has(license)) {
            continue;
        }
        const complete = noticeTexts.find((text) => hasCompleteText(license, text));
        if (complete === undefined || (NEEDS_COPYRIGHT.includes(license) && !hasCopyrightLine(complete))) {
            throw new Error(
                `${component}: no license file or reviewed notice that ships holds the complete ${license} terms, with a copyright line (its SPDX template, license list ${licenseListVersion()})`,
            );
        }
    }
    if (carriers.size > 0) {
        const text = [
            `The license and copyright notices in the sources of ${component} that rustc compiles, each distinct one as a`,
            'person read it in the files (comment markers removed), with the license expression read for the files that',
            'carry it, and those files. The license policy records them, for files of exact SHA-256 (reviewedSources).',
            '',
            ...[...carriers]
                .sort(([, left], [, right]) => (left[0].path < right[0].path ? -1 : 1))
                .flatMap(([id, carrying]) => [
                    '----',
                    '',
                    reviewed.notices[id],
                    '',
                    `License: ${[...new Set(carrying.map((carrier) => carrier.spdx))].join('; ')}`,
                    `Carried by: ${carrying.map((carrier) => carrier.path).join(', ')}`,
                    '',
                ]),
        ].join('\n');
        files.push({
            originalName: `${item.name}-notices-in-sources.txt`,
            path: null,
            bytes: Buffer.from(text, 'utf8'),
        });
    }
    return {
        pathLicenses: [...byLicense]
            .sort(([left], [right]) => (left < right ? -1 : 1))
            .map(([license, directories]) => ({ license, paths: [...directories].sort() })),
        files,
    };
}

/** A crate's path licenses for its notice line: `Unicode-DFS-2016` for src/unicode_tables/. */
export function pathLicensesNote(pathLicenses) {
    return pathLicenses.map(({ license, paths }) => `\`${license}\` for ${paths.join(', ')}`).join('; ');
}
