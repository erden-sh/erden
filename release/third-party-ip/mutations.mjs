// The proof of the third-party IP evaluator (evaluate.mjs) on a real built tree, its real dependency graphs and its
// real published files (docs/third-party-ip.md):
// - determinism: two runs of the evaluator, each in its own process, write byte-identical reports;
// - the mutation suite: each rule is broken on purpose, once, in a copy of the real inputs (a crate's declared license
//   in the real `cargo metadata`, a package's published package.json, a byte of a shipped file, a file added to the
//   tree, a policy entry, a notices file removed), and the evaluation must fail for exactly that rule and no other.
//   Two controls must pass: `MIT OR LGPL-2.1-or-later` on a linked crate (it selects MIT), and an MPL-2.0 crate with
//   an exact copyleftExceptions entry (and a resolution entry for its MIT and Apache texts, which contradict MPL-2.0).
//
// Usage: node release/third-party-ip/mutations.mjs --tree <dir> --facts <dir> [--source <repository>] [--npm-cache <dir>]
//        [--against-base] (a tree with findings of its own: each mutation must add failures of exactly its rule)
import { spawnSync } from 'node:child_process';
import { cpSync, existsSync, mkdtempSync, readFileSync, rmSync, unlinkSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { parseArgs } from 'node:util';

import { depInfo } from './depinfo.mjs';
import {
    brokenRules,
    canonicalJson,
    cargoMetadata,
    cargoTree,
    evaluate,
    nodeForRebuild,
    readPnpmLock,
    rebuildExecutable,
} from './evaluate.mjs';
import { loadPolicy } from './licenses.mjs';
import { crateSources, npmCachePath, npmTarballs, pinnedNodeExecutable, sha256 } from './sources.mjs';
import { TEMPLATES, attributedNoticeText, commentBlocks, completeLicenses, residual } from './texts.mjs';

/** Runs the evaluator CLI twice, each in its own process, and refuses unless the two reports are the same bytes. */
export function checkDeterminism({ source, tree, facts, npmCache = npmCachePath(source) }) {
    const work = mkdtempSync(join(tmpdir(), 'erden-third-party-ip-'));
    try {
        const reports = ['a', 'b'].map((label) => {
            const out = join(work, `${label}.json`);
            const child = spawnSync(
                process.execPath,
                [
                    join(import.meta.dirname, 'evaluate.mjs'),
                    '--source',
                    source,
                    '--tree',
                    tree,
                    '--facts',
                    facts,
                    '--npm-cache',
                    npmCache,
                    '--out',
                    out,
                ],
                { encoding: 'utf8', maxBuffer: 1 << 26 },
            );
            if (child.status !== 0) {
                throw new Error(failureSummary(tree, child.stderr));
            }
            return readFileSync(out);
        });
        if (!reports[0].equals(reports[1])) {
            throw new Error('Two runs of the third-party IP evaluation wrote different reports');
        }
        return reports[0].toString('utf8');
    } finally {
        rmSync(work, { recursive: true, force: true });
    }
}

/**
 * The message of a failed evaluation: the total of each kind (rule) of failure, and per kind each component's count,
 * before the list, which a log may cut; the whole output is also written to a file of its own under the temporary
 * directory, whose path the message gives.
 */
export function failureSummary(tree, stderr) {
    const kept = join(mkdtempSync(join(tmpdir(), 'erden-third-party-ip-failures-')), 'failures.txt');
    writeFileSync(kept, stderr);
    const failures = stderr
        .split('\n')
        .map((line) => /^([a-z]+(?:-[a-z]+)+): ([^:\s]+:[^:\s]+): /u.exec(line))
        .filter((match) => match !== null);
    const kinds = new Map();
    for (const [, rule, subject] of failures) {
        if (!kinds.has(rule)) {
            kinds.set(rule, new Map());
        }
        kinds.get(rule).set(subject, (kinds.get(rule).get(subject) ?? 0) + 1);
    }
    const totals = [...kinds]
        .sort(([a], [b]) => a.localeCompare(b))
        .map(
            ([rule, subjects]) =>
                `${rule}: ${[...subjects.values()].reduce((sum, count) => sum + count, 0)} (${[...subjects]
                    .sort(([a], [b]) => a.localeCompare(b))
                    .map(([subject, count]) => `${subject} ${count}`)
                    .join(', ')})`,
        );
    return `The third-party IP evaluation of ${tree} fails: ${failures.length} failures, by kind:\n${totals.join('\n')}\nThe whole output: ${kept}\n\n${stderr}`;
}

/** A license's text as its SPDX template gives it: every variable part as written, every optional part kept. */
function templateText(id) {
    return readFileSync(join(TEMPLATES, `${id}.template.txt`), 'utf8')
        .replaceAll(
            /<<var;(?:[a-zA-Z]+="(?:[^"\\]|\\.)*";?)*?original="((?:[^"\\]|\\.)*)"(?:;[a-zA-Z]+="(?:[^"\\]|\\.)*")*>>/gu,
            '$1',
        )
        .replaceAll(/<<(?:beginOptional|endOptional)(?:;[^>]*)?>>/gu, '');
}

function clone(value) {
    return JSON.parse(JSON.stringify(value));
}

/**
 * The mutation suite over the real inputs. Returns `{ base, results }`: the unmutated report, and per mutation its
 * name, the rule it must break, the rules it broke and whether that is exactly its own (`ok`).
 */
export function mutationSuite({ source, tree, facts, npmCache = npmCachePath(source), againstBase = false }) {
    // The real inputs, read once and shared: each mutation replaces one of them with a changed copy.
    const policy = loadPolicy(join(source, 'release/third-party-ip/policy.json'));
    const pnpmLock = readPnpmLock(source);
    const npm = npmTarballs({ cache: npmCache });
    const crates = crateSources();
    const metadataCache = new Map();
    function metadata(workspace, target) {
        const key = `${workspace} ${target}`;
        if (!metadataCache.has(key)) {
            metadataCache.set(key, cargoMetadata(join(source, workspace), target));
        }
        return metadataCache.get(key);
    }
    const graphCache = new Map();
    function graph(workspace, target) {
        const key = `${workspace} ${target}`;
        if (!graphCache.has(key)) {
            const root = { 'native-cli': 'erden-front', reasoner: 'erden-reasoner', shacl: 'erden-shacl' }[workspace];
            const directory = join(source, workspace);
            graphCache.set(key, {
                normal: cargoTree(directory, root, target, 'normal'),
                noProcMacro: cargoTree(directory, root, target, 'normal,no-proc-macro'),
            });
        }
        return graphCache.get(key);
    }
    // The executable's rebuild and the pinned Node.js, once: every mutation shares them.
    const rebuilt = new Map();
    function rebuild(inputs) {
        const key = [inputs.nodeSha256, sha256(inputs.node), sha256(readFileSync(inputs.blob)), inputs.os].join('\0');
        if (!rebuilt.has(key)) {
            rebuilt.set(key, rebuildExecutable(inputs));
        }
        return rebuilt.get(key);
    }
    // What rustc compiles of each crate (depinfo.mjs), once per binary: a mutation adds files to a crate's.
    const compiledCache = new Map();
    function compiled(options) {
        const key = `${options.workspace} ${options.target}`;
        if (!compiledCache.has(key)) {
            compiledCache.set(key, depInfo(options));
        }
        return compiledCache.get(key);
    }
    const pinnedNode = pinnedNodeExecutable({
        source,
        platform: JSON.parse(readFileSync(join(facts, 'facts.json'), 'utf8')).platform,
    });
    const real = {
        source,
        tree,
        facts,
        pinnedNode,
        rebuildExecutable: rebuild,
        policy,
        pnpmLock,
        npm,
        crates,
        metadata,
        cargoTree: graph,
        depInfo: compiled,
    };
    function run(changes = {}) {
        return evaluate({ ...real, ...changes });
    }
    const base = run();
    // Against a base with findings of its own (`againstBase`, to try the suite before they are settled), a mutation
    // must add failures of exactly its rule.
    const baseFailures = new Set(base.failures.map((failure) => JSON.stringify(failure)));
    if (base.verdict !== 'pass' && !againstBase) {
        throw new Error(
            `The unmutated tree fails the third-party IP evaluation:\n${base.failures.map((failure) => `${failure.rule}: ${failure.subject}: ${failure.reason}`).join('\n')}`,
        );
    }

    // Real subjects, chosen from the base report.
    const linked = base.components.filter(
        (item) =>
            item.ecosystem === 'cargo' &&
            item.checksum !== null &&
            !item.checksum.startsWith('git:') &&
            item.contributions.some((contribution) => contribution.kind === 'linked' && !contribution.procMacro),
    );
    function isMitOnly(item) {
        return (
            item.license.declared === 'MIT' &&
            item.license.files.length === 1 &&
            item.license.files[0].kind === 'license'
        );
    }
    // Preferably one whose license text the base explains (its copyright holder grounded), so that what a mutation
    // adds is the finding.
    const mitOnly =
        linked.find(
            (item) =>
                isMitOnly(item) &&
                !base.failures.some(
                    (failure) =>
                        failure.subject === `cargo:${item.name}@${item.version}` &&
                        failure.reason.startsWith(`${item.license.files[0].name} has text`),
                ),
        ) ?? linked.find(isMitOnly);
    const anyCrate = linked[0];
    // A crate with exactly an Apache-2.0 and an MIT text (aead today): declared Apache-2.0 alone, its MIT text
    // contradicts the declaration while the Apache terms stay complete.
    const dual = linked.find(
        (item) =>
            item.license.files.length === 2 &&
            item.license.files.some((file) => file.name === 'LICENSE-APACHE') &&
            item.license.files.some((file) => file.name === 'LICENSE-MIT'),
    );
    const bundledOnly = base.components.find(
        (item) =>
            item.ecosystem === 'npm' &&
            item.contributions.every((contribution) => contribution.kind === 'bundled') &&
            !item.data &&
            item.license.files.length === 1,
    );
    const verbatimFile = base.closure.find(
        (entry) => entry.attribution?.startsWith('verbatim: ') && entry.path.endsWith('.js'),
    ).path;
    /** The file of `item`'s first notices set whose LF-normalized SHA-256 is that of its first file of `kind`. */
    function noticeFileOf(item, kind) {
        const file = item.license.files.find((entry) => entry.kind === kind);
        const set = item.license.notices[0].set;
        const path = JSON.parse(readFileSync(join(facts, 'facts.json'), 'utf8'))
            .files.filter((entry) => entry.origin === 'notices' && entry.path.startsWith(`${set}/`))
            .map((entry) => entry.path)
            .find((candidate) => {
                const text = readFileSync(join(tree, candidate)).toString('utf8').replaceAll('\r\n', '\n');
                return sha256(Buffer.from(text, 'utf8')) === file.sha256;
            });
        return { path, name: file.name };
    }
    const removedLicense = noticeFileOf(anyCrate, 'license');
    // A bundled package whose selected license is Apache-2.0 (spdx-correct today), for the Apache NOTICE mutation.
    const apache = base.components.find(
        (item) =>
            item.ecosystem === 'npm' &&
            item.rule.result === 'allowed' &&
            item.rule.selected.includes('Apache-2.0') &&
            item.contributions.some((contribution) => contribution.kind === 'bundled'),
    );
    const withNotice = linked.find(
        (item) => item.rule.result === 'allowed' && item.license.files.some((file) => file.kind === 'notice'),
    );
    const removedNotice = withNotice === undefined ? undefined : noticeFileOf(withNotice, 'notice');

    function relicensed(id, license) {
        return function changedMetadata(workspace, target) {
            const copy = clone(metadata(workspace, target));
            for (const item of copy.packages) {
                if (`${item.name}@${item.version}` === id) {
                    item.license = license;
                }
            }
            return copy;
        };
    }
    /** The npm source with `change` applied to a copy of the published files of `name`@`version`. */
    function withFiles(name, version, change) {
        return {
            files(packageName, packageVersion, integrity) {
                const files = npm.files(packageName, packageVersion, integrity);
                if (packageName !== name || packageVersion !== version) {
                    return files;
                }
                const copy = new Map(files);
                change(copy);
                return copy;
            },
        };
    }
    function withPackageJson(name, version, change) {
        return {
            files(packageName, packageVersion, integrity) {
                const files = npm.files(packageName, packageVersion, integrity);
                if (packageName !== name || packageVersion !== version) {
                    return files;
                }
                const copy = new Map(files);
                const manifest = JSON.parse(files.get('package.json').toString('utf8'));
                copy.set('package.json', Buffer.from(JSON.stringify(change(manifest))));
                return copy;
            },
        };
    }
    function inTree(path, change) {
        const full = join(tree, path);
        let original;
        try {
            original = readFileSync(full);
        } catch {
            original = undefined;
        }
        change(full, original);
        return function restore() {
            if (original === undefined) {
                unlinkSync(full);
            } else {
                writeFileSync(full, original);
            }
        };
    }
    /** The crate sources with `change` applied to a copy of the published files of crate `item`. */
    function withCrateFiles(item, change) {
        return {
            ...crates,
            registry(name, version, checksum) {
                const files = crates.registry(name, version, checksum);
                if (name !== item.name || version !== item.version) {
                    return files;
                }
                const copy = new Map(files);
                change(copy);
                return copy;
            },
        };
    }
    /**
     * rustc's dep-info with `paths` (relative to crate `item`) among the files it compiles of `item`, as if a source
     * of it included them (`include!(concat!(...))`): what rustc reports for such a crate (third-party-ip.test.mjs).
     */
    function withCompiled(item, paths) {
        return function changedDepInfo(options) {
            const result = compiled(options);
            const entry = metadata(options.workspace, options.target).packages.find(
                (each) => each.name === item.name && each.version === item.version,
            );
            if (entry === undefined || !result.packages.has(entry.id)) {
                return result;
            }
            const packages = new Map(result.packages);
            const files = new Set(packages.get(entry.id).files);
            for (const path of paths) {
                files.add(join(resolve(entry.manifest_path, '..'), path));
            }
            packages.set(entry.id, { ...packages.get(entry.id), files });
            return { ...result, packages };
        };
    }
    /**
     * Texts added to each notices set of `sets` (a file the build wrote: the tree and a copy of the facts both have it),
     * as `{ facts, restore }` changes; `change(recorded)` may change the copy of facts.json further.
     */
    function withNotices(sets, texts, change = () => {}) {
        const copy = mkdtempSync(join(tmpdir(), 'erden-third-party-ip-facts-'));
        const recorded = JSON.parse(readFileSync(join(facts, 'facts.json'), 'utf8'));
        change(recorded);
        const paths = sets.flatMap((set) =>
            texts.map((text) => {
                const bytes = Buffer.from(text.replaceAll('\r\n', '\n'), 'utf8');
                const path = `${set}/licenses/${sha256(bytes)}.txt`;
                writeFileSync(join(tree, path), bytes);
                recorded.files.push({ path, origin: 'notices' });
                return path;
            }),
        );
        writeFileSync(join(copy, 'facts.json'), JSON.stringify(recorded));
        writeFileSync(join(copy, 'bundle.cjs'), readFileSync(join(facts, 'bundle.cjs')));
        writeFileSync(join(copy, 'erden.blob'), readFileSync(join(facts, 'erden.blob')));
        if (existsSync(join(facts, 'node'))) {
            cpSync(join(facts, 'node'), join(copy, 'node'));
        }
        return {
            facts: copy,
            restore() {
                for (const path of paths) {
                    rmSync(join(tree, path), { force: true });
                }
                rmSync(copy, { recursive: true, force: true });
            },
        };
    }
    function crateId(item) {
        return `${item.name}@${item.version}`;
    }
    /** A complete copyleftExceptions entry for `item` at `version`, as the owner would record it. */
    function exception(item, version) {
        return {
            ecosystem: 'cargo',
            component: `${item.name}@${version}`,
            checksum: item.checksum,
            license: 'MPL-2.0',
            noAlternative: 'none: a test entry',
            replacementNotRealistic: 'none: a test entry',
            copyleftNotTriggered: 'none: a test entry',
            approved: '2026-12-13',
        };
    }

    function resolution(item, problem, license) {
        return {
            ecosystem: 'cargo',
            component: crateId(item),
            checksum: item.checksum,
            problem,
            license,
            evidence: 'none: a test entry',
            basis: 'owner',
            approved: '2026-12-13',
        };
    }
    function ccByEntry(item) {
        return {
            ecosystem: 'cargo',
            component: crateId(item),
            checksum: item.checksum,
            license: 'CC-BY-4.0',
            reason: 'none: a test entry',
            approved: '2026-12-13',
        };
    }
    const executablePath = JSON.parse(readFileSync(join(facts, 'facts.json'), 'utf8')).executable.path;
    function noticeSets(item) {
        return item.license.notices.map((notice) => notice.set);
    }
    const MPL_TEXT = templateText('MPL-2.0');
    const GPL_TEXT =
        'GNU GENERAL PUBLIC LICENSE\nVersion 3, 29 June 2007\n\nCopyright (C) 2007 Free Software Foundation, Inc.\n';
    const LGPL3_TEXT = templateText('LGPL-3.0-only');
    const PROPRIETARY_TEXT = 'This software is available under MIT OR LicenseRef-Proprietary.\n';
    // The MIT terms (the template's text after its copyright line), with a copyright line or without one.
    const MIT_TERMS = templateText('MIT').replace(/^[\s\S]*?Copyright \(c\) <year> <copyright holders>\s*/u, '');
    const MIT_EXAMPLE = `Copyright (c) 2026 Example Authors\n\n${MIT_TERMS}`;
    // The fixtures' copyright lines name "Example Authors": a reviewed holder (policy.reviewedHolders) where a mutation
    // adds one, so that what it adds is its finding alone.
    const exampleHolders = {
        ...policy,
        reviewedHolders: {
            ...policy.reviewedHolders,
            entries: [
                ...(policy.reviewedHolders?.entries ?? []),
                {
                    holder: 'Example Authors',
                    locations: ['release/third-party-ip/mutations.mjs'],
                    reviewed: '2026-12-13',
                },
            ],
        },
    };
    const BSD_EXAMPLE = templateText('BSD-3-Clause').replace(/^Copyright.*$/mu, 'Copyright (c) 2026 Example Authors.');
    const mitText = crates
        .registry(mitOnly.name, mitOnly.version, mitOnly.checksum)
        .get(mitOnly.license.files[0].name)
        .toString('utf8');
    const mutations = [
        {
            name: `an MPL-2.0-only crate linked (${crateId(anyCrate)})`,
            rule: 'copyleft-incorporated',
            changes: () => ({ metadata: relicensed(crateId(anyCrate), 'MPL-2.0') }),
        },
        {
            name: `CC-BY-SA-4.0 content bundled (${bundledOnly.name}@${bundledOnly.version})`,
            rule: 'copyleft-incorporated',
            changes: () => ({
                npm: withPackageJson(bundledOnly.name, bundledOnly.version, (manifest) => ({
                    ...manifest,
                    license: 'CC-BY-SA-4.0',
                })),
            }),
        },
        {
            name: `one byte changed in a verbatim file (${verbatimFile})`,
            rule: 'verbatim-mismatch',
            tree: () =>
                inTree(verbatimFile, (full, original) => {
                    const copy = Buffer.from(original);
                    copy[0] ^= 0x01;
                    writeFileSync(full, copy);
                }),
        },
        {
            name: 'an unattributed file added to the archive (lib/unattributed.js)',
            rule: 'closure-unattributed',
            tree: () => inTree('lib/unattributed.js', (full) => writeFileSync(full, 'module.exports = 1;\n')),
        },
        {
            name: `an exception whose version was bumped (${crateId(anyCrate)}, MPL-2.0, approved for 0.0.0-bumped)`,
            rule: 'entry-stale',
            changes: () => ({
                metadata: relicensed(crateId(anyCrate), 'MPL-2.0'),
                policy: { ...policy, copyleftExceptions: [exception(anyCrate, '0.0.0-bumped')] },
            }),
        },
        {
            name: `a license file that contradicts the declared license (${crateId(dual)}: Apache-2.0 declared, and its MIT text)`,
            rule: 'license-contradiction',
            changes: () => ({ metadata: relicensed(crateId(dual), 'Apache-2.0') }),
        },
        ...['MIT OR GPL-3.0-only', 'MIT OR EPL-2.0'].map((license) => ({
            name: `${license} declared (${crateId(anyCrate)})`,
            rule: 'license-banned',
            changes: () => ({ metadata: relicensed(crateId(anyCrate), license) }),
        })),
        {
            name: `LicenseRef-foo declared (${crateId(anyCrate)})`,
            rule: 'license-unknown',
            changes: () => ({ metadata: relicensed(crateId(anyCrate), 'LicenseRef-foo') }),
        },
        {
            name: `a removed notice (${crateId(anyCrate)}'s ${removedLicense.name}, ${removedLicense.path})`,
            rule: 'notice-license-missing',
            tree: () => inTree(removedLicense.path, (full) => unlinkSync(full)),
        },
        {
            name:
                removedNotice === undefined
                    ? 'a dropped NOTICE file (no shipped crate has one: the mutation cannot run)'
                    : `a dropped NOTICE file (${crateId(withNotice)}'s ${removedNotice.name}, ${removedNotice.path})`,
            rule: 'notice-file-missing',
            tree:
                removedNotice === undefined ? undefined : () => inTree(removedNotice.path, (full) => unlinkSync(full)),
        },
        {
            name:
                apache === undefined
                    ? 'an Apache NOTICE not shipped (no Apache-2.0 package is bundled: the mutation cannot run)'
                    : `an Apache NOTICE not shipped (${apache.name}@${apache.version} published with a NOTICE the notices lack)`,
            rule: 'notice-file-missing',
            changes:
                apache === undefined
                    ? undefined
                    : () => ({
                          policy: exampleHolders,
                          npm: withFiles(apache.name, apache.version, (files) =>
                              files.set('NOTICE', Buffer.from('Copyright 2026 Example Authors.\n')),
                          ),
                      }),
        },
        {
            name: 'a key given twice in a policy (ISC twice in a release/license-policy.json object)',
            rule: 'policy-duplicate-key',
            changes: () => {
                const path = 'release/license-policy.json';
                const text = readFileSync(join(source, path), 'utf8');
                const repeated = text.replace(/^\{\n/u, '{\n    "ISC": "first",\n    "ISC": "second",\n');
                return { policyTexts: { [path]: repeated } };
            },
        },
        {
            name: `a resolution naming GPL-3.0-only as the license that applies (${crateId(mitOnly)})`,
            rule: 'license-banned',
            changes: () => ({
                policy: {
                    ...policy,
                    resolutions: [...policy.resolutions, resolution(mitOnly, 'license-contradiction', 'GPL-3.0-only')],
                },
            }),
        },
        {
            name: `a framework resolution (not an owner decision) of ${crateId(mitOnly)} adding MPL-2.0, a conditional license, as an alternative: MIT AND (MIT OR MPL-2.0)`,
            rule: 'entry-basis',
            changes: () => ({
                policy: {
                    ...policy,
                    resolutions: [
                        ...policy.resolutions,
                        {
                            ...resolution(mitOnly, 'license-contradiction', 'MIT AND (MIT OR MPL-2.0)'),
                            basis: 'framework',
                        },
                    ],
                },
            }),
        },
        {
            name: `a framework resolution of ${crateId(mitOnly)}, declared MIT AND MPL-2.0, to MIT OR MPL-2.0 (the same licenses, the MPL-2.0 obligation dropped)`,
            rule: 'entry-basis',
            changes: () => ({
                metadata: relicensed(crateId(mitOnly), 'MIT AND MPL-2.0'),
                policy: {
                    ...policy,
                    resolutions: [
                        ...policy.resolutions,
                        { ...resolution(mitOnly, 'license-contradiction', 'MIT OR MPL-2.0'), basis: 'framework' },
                    ],
                },
            }),
        },
        {
            name: `a LICENSE-GPL beside the MIT text (${crateId(mitOnly)}), shipped in its notices`,
            rule: 'license-banned',
            changes: () => ({
                crates: withCrateFiles(mitOnly, (files) => files.set('LICENSE-GPL', Buffer.from(GPL_TEXT))),
                ...withNotices(noticeSets(mitOnly), [GPL_TEXT]),
            }),
        },
        // REUSE-IgnoreStart
        {
            name: `an SPDX-License-Identifier: LicenseRef-Proprietary line in a source of ${crateId(mitOnly)}`,
            rule: 'license-unknown',
            changes: () => ({
                crates: withCrateFiles(mitOnly, (files) =>
                    files.set(
                        'src/proprietary.rs',
                        Buffer.from('// SPDX-License-Identifier: LicenseRef-Proprietary\n'),
                    ),
                ),
            }),
        },
        // REUSE-IgnoreEnd
        {
            name: `the MIT terms without a copyright line (${crateId(mitOnly)}), shipped in its notices`,
            rule: 'license-text-missing',
            changes: () => {
                const [name] = mitOnly.license.files.map((file) => file.name);
                return {
                    crates: withCrateFiles(mitOnly, (files) => files.set(name, Buffer.from(MIT_TERMS))),
                    ...withNotices(noticeSets(mitOnly), [MIT_TERMS]),
                };
            },
        },
        {
            name: `no license declared (${crateId(anyCrate)})`,
            rule: 'license-undeclared',
            changes: () => ({ metadata: relicensed(crateId(anyCrate), null) }),
        },
        {
            name: `MIT AND declared (${crateId(anyCrate)})`,
            rule: 'license-unparseable',
            changes: () => ({ metadata: relicensed(crateId(anyCrate), 'MIT AND') }),
        },
        {
            name: `CC-BY-4.0 declared for a linked crate (${crateId(anyCrate)})`,
            rule: 'cc-by-on-code',
            changes: () => ({ metadata: relicensed(crateId(anyCrate), 'CC-BY-4.0') }),
        },
        {
            name: `a ccByOnCode entry without its reason (${crateId(mitOnly)})`,
            rule: 'entry-incomplete',
            changes: () => {
                const incomplete = ccByEntry(mitOnly);
                delete incomplete.reason;
                return { policy: { ...policy, ccByOnCode: [incomplete] } };
            },
        },
        {
            name: `one byte changed in ${bundledOnly.name}@${bundledOnly.version}'s cached tarball`,
            rule: 'component-unverified',
            changes: () => {
                const copy = mkdtempSync(join(tmpdir(), 'erden-third-party-ip-npm-'));
                cpSync(npmCache, copy, { recursive: true });
                const hex = Buffer.from(bundledOnly.checksum.slice('sha512-'.length), 'base64').toString('hex');
                const path = join(copy, `${hex}.tgz`);
                const bytes = readFileSync(path);
                bytes[bytes.length >> 1] ^= 1;
                writeFileSync(path, bytes);
                return {
                    npm: npmTarballs({ cache: copy }),
                    restore: () => rmSync(copy, { recursive: true, force: true }),
                };
            },
        },
        {
            name: 'one byte appended to the single executable (lib/erden-node)',
            rule: 'closure-unattributed',
            tree: () =>
                inTree(executablePath, (full, original) =>
                    writeFileSync(full, Buffer.concat([original, Buffer.from([0])])),
                ),
        },
        {
            name: 'the den launcher replaced (bin/den)',
            rule: 'closure-unattributed',
            tree: () => inTree('bin/den', (full) => writeFileSync(full, '#!/bin/sh\nexec /tmp/elsewhere "$@"\n')),
        },
        {
            name: `a GNU GPL text nested at vendor/LICENSE-GPL in ${bundledOnly.name}@${bundledOnly.version}`,
            rule: 'license-banned',
            changes: () => ({
                npm: withFiles(bundledOnly.name, bundledOnly.version, (files) =>
                    files.set('vendor/LICENSE-GPL', Buffer.from(GPL_TEXT)),
                ),
            }),
        },
        {
            name: `a NOTICE nested at vendor/NOTICE in ${bundledOnly.name}@${bundledOnly.version}, not shipped`,
            rule: 'notice-file-missing',
            changes: () => ({
                policy: exampleHolders,
                npm: withFiles(bundledOnly.name, bundledOnly.version, (files) =>
                    files.set('vendor/NOTICE', Buffer.from('Copyright 2026 Example Authors.\n')),
                ),
            }),
        },
        {
            name: `a LICENSE-other of MIT OR LicenseRef-Proprietary beside the MIT text (${crateId(mitOnly)}), shipped in its notices`,
            rule: 'license-unknown',
            changes: () => ({
                crates: withCrateFiles(mitOnly, (files) => files.set('LICENSE-other', Buffer.from(PROPRIETARY_TEXT))),
                ...withNotices(noticeSets(mitOnly), [PROPRIETARY_TEXT]),
            }),
        },
        {
            name: `the MIT text with a condition added ("commercial use is prohibited", ${crateId(mitOnly)}), shipped in its notices`,
            rule: 'license-unknown',
            changes: () => {
                const [name] = mitOnly.license.files.map((file) => file.name);
                const text = `${crates.registry(mitOnly.name, mitOnly.version, mitOnly.checksum).get(name).toString('utf8')}\nAdditional condition: commercial use is prohibited.\n`;
                return {
                    crates: withCrateFiles(mitOnly, (files) => files.set(name, Buffer.from(text))),
                    ...withNotices(noticeSets(mitOnly), [text]),
                };
            },
        },
        // REUSE-IgnoreStart
        {
            name: `an MPL-2.0-only source file (SPDX-License-Identifier: MPL-2.0) in ${crateId(mitOnly)}, declared MIT OR MPL-2.0`,
            rule: 'copyleft-incorporated',
            changes: () => ({
                metadata: relicensed(crateId(mitOnly), 'MIT OR MPL-2.0'),
                crates: withCrateFiles(mitOnly, (files) =>
                    files.set('src/mpl.rs', Buffer.from('// SPDX-License-Identifier: MPL-2.0\npub fn f() {}\n')),
                ),
                depInfo: withCompiled(mitOnly, ['src/mpl.rs']),
            }),
        },
        {
            name: `an MPL-2.0 vendor/part.rs in ${crateId(mitOnly)} that rustc compiles in (include!(concat!("../vendor/", "part.rs")))`,
            rule: 'copyleft-incorporated',
            changes: () => ({
                crates: withCrateFiles(mitOnly, (files) =>
                    files.set('vendor/part.rs', Buffer.from('// SPDX-License-Identifier: MPL-2.0\npub fn g() {}\n')),
                ),
                depInfo: withCompiled(mitOnly, ['vendor/part.rs']),
            }),
        },
        {
            name: `a bundled file of ${bundledOnly.name}@${bundledOnly.version} with a NUL byte and an SPDX-License-Identifier: GPL-3.0-only line`,
            rule: 'license-banned',
            changes: () => {
                const bytes = Buffer.from('\0// SPDX-License-Identifier: GPL-3.0-only\nmodule.exports = 1;\n');
                return {
                    npm: withFiles(bundledOnly.name, bundledOnly.version, (files) => files.set('lib/nul.js', bytes)),
                    // The metafile lists it among the bundle's inputs.
                    ...withNotices([], [], (recorded) =>
                        recorded.bundle.inputs.push({
                            package: bundledOnly.name,
                            path: 'lib/nul.js',
                            sha256: sha256(bytes),
                            version: bundledOnly.version,
                        }),
                    ),
                };
            },
        },
        // REUSE-IgnoreEnd
        {
            name: `${crateId(mitOnly)}'s only complete MIT text at tests/LICENSE, not shipped`,
            rule: 'notice-license-missing',
            changes: () => ({
                policy: exampleHolders,
                crates: withCrateFiles(mitOnly, (files) => {
                    for (const file of mitOnly.license.files) {
                        files.delete(file.name);
                    }
                    files.set('tests/LICENSE', Buffer.from(MIT_EXAMPLE));
                }),
            }),
        },
        {
            name: `${crateId(mitOnly)} declared MIT OR BSD-3-Clause, the complete BSD-3-Clause terms in the header of a source rustc compiles in, its text only at an unused tests/LICENSE-BSD, the notices MIT only`,
            rule: 'notice-license-missing',
            changes: () => ({
                policy: exampleHolders,
                metadata: relicensed(crateId(mitOnly), 'MIT OR BSD-3-Clause'),
                crates: withCrateFiles(mitOnly, (files) => {
                    files.set('src/bsd.rs', Buffer.from(`/*\n${BSD_EXAMPLE}\n*/\npub fn bsd() {}\n`));
                    files.set('tests/LICENSE-BSD', Buffer.from(BSD_EXAMPLE));
                }),
                depInfo: withCompiled(mitOnly, ['src/bsd.rs']),
            }),
        },
        ...[
            ['appended to', (line) => `${mitText}\n${line}\n`],
            ['as the copyright line of', (line) => `${line}\n\n${MIT_TERMS}`],
        ].map(([where, text]) => ({
            name: `"Copyright 2026 Example Noncommercial Use Only." (a holder not among its authors) ${where} the MIT text of ${crateId(mitOnly)}, shipped in its notices`,
            rule: 'license-unknown',
            changes: () => {
                const [name] = mitOnly.license.files.map((file) => file.name);
                const changed = text('Copyright 2026 Example Noncommercial Use Only.');
                return {
                    crates: withCrateFiles(mitOnly, (files) => files.set(name, Buffer.from(changed))),
                    ...withNotices(noticeSets(mitOnly), [changed]),
                };
            },
        })),
        {
            name: `a module of ${bundledOnly.name}@${bundledOnly.version} with the complete ISC terms that esbuild resolved but tree-shook away (bytesInOutput 0): not incorporated`,
            rule: null,
            changes: () => {
                const bytes = Buffer.from(
                    `${readFileSync(join(source, 'LICENSES/ISC.txt'), 'utf8')}\nmodule.exports = 1;\n`,
                );
                return {
                    npm: withFiles(bundledOnly.name, bundledOnly.version, (files) => files.set('lib/shaken.js', bytes)),
                    ...withNotices([], [], (recorded) =>
                        recorded.bundle.inputs.push({
                            package: bundledOnly.name,
                            path: 'lib/shaken.js',
                            sha256: sha256(bytes),
                            version: bundledOnly.version,
                            bytesInOutput: 0,
                        }),
                    ),
                };
            },
        },
        {
            name: `a bundled file of ${bundledOnly.name}@${bundledOnly.version} with a copyright comment saying "You can use this software only for educational purposes."`,
            rule: 'license-unknown',
            changes: () => {
                const bytes = Buffer.from(
                    '// Copyright 2026 Example Authors.\n// You can use this software only for educational purposes.\nmodule.exports = 1;\n',
                );
                return {
                    policy: exampleHolders,
                    npm: withFiles(bundledOnly.name, bundledOnly.version, (files) => files.set('lib/edu.js', bytes)),
                    // The metafile lists it among the bundle's inputs.
                    ...withNotices([], [], (recorded) =>
                        recorded.bundle.inputs.push({
                            package: bundledOnly.name,
                            path: 'lib/edu.js',
                            sha256: sha256(bytes),
                            version: bundledOnly.version,
                        }),
                    ),
                };
            },
        },
        ...[
            'Copyright 2026 Example. Commercial use is prohibited.',
            'Copyright 2026 Example who prohibits commercial use.',
            'No copyright assignment is required to contribute to the Rand project. Commercial use is prohibited.',
        ].map((line) => ({
            name: `the MIT text of ${crateId(mitOnly)} with the line "${line}", shipped in its notices`,
            rule: 'license-unknown',
            changes: () => {
                const [name] = mitOnly.license.files.map((file) => file.name);
                const text = `${mitText}\n${line}\n`;
                return {
                    crates: withCrateFiles(mitOnly, (files) => files.set(name, Buffer.from(text))),
                    ...withNotices(noticeSets(mitOnly), [text]),
                };
            },
        })),
        {
            name: `a NOTICE in ${crateId(mitOnly)} saying "You can use this software only for educational purposes.", shipped`,
            rule: 'license-unknown',
            changes: () => {
                const text = 'You can use this software only for educational purposes.\n';
                return {
                    crates: withCrateFiles(mitOnly, (files) => files.set('NOTICE', Buffer.from(text))),
                    ...withNotices(noticeSets(mitOnly), [text]),
                };
            },
        },
        {
            name: `a LICENSE-MPL of the MPL-2.0 title and a condition in ${crateId(mitOnly)}, declared MIT OR MPL-2.0, shipped`,
            rule: 'license-unknown',
            changes: () => {
                const text =
                    'Mozilla Public License Version 2.0\n\nAdditional condition: commercial use is prohibited.\n';
                return {
                    metadata: relicensed(crateId(mitOnly), 'MIT OR MPL-2.0'),
                    crates: withCrateFiles(mitOnly, (files) => files.set('LICENSE-MPL', Buffer.from(text))),
                    ...withNotices(noticeSets(mitOnly), [text]),
                };
            },
        },
        {
            name: `a LICENSE.json in ${crateId(mitOnly)} with terms of its own ("Commercial use is prohibited."), shipped`,
            rule: 'license-unknown',
            changes: () => {
                const text = '{"license":"MIT","terms":"Commercial use is prohibited."}\n';
                return {
                    crates: withCrateFiles(mitOnly, (files) => files.set('LICENSE.json', Buffer.from(text))),
                    ...withNotices(noticeSets(mitOnly), [text]),
                };
            },
        },
        {
            name: `a source file of ${crateId(mitOnly)} that rustc compiles in with a sentence of the SunPro terms in a string (not its terms, which MIT does not cover)`,
            rule: 'license-contradiction',
            changes: () => ({
                crates: withCrateFiles(mitOnly, (files) =>
                    files.set(
                        'src/sun.rs',
                        Buffer.from(
                            'pub const NOTICE: &str = "Permission to use, copy, modify, and distribute this software is freely granted, provided that this notice is preserved.";\n',
                        ),
                    ),
                ),
                depInfo: withCompiled(mitOnly, ['src/sun.rs']),
            }),
        },
        {
            name: `a source file of ${crateId(mitOnly)} that rustc compiles in, its comment attributing third-party MIT terms ("Example Lib is copyright its authors and available under an MIT license."), with no reviewed text`,
            rule: 'license-unknown',
            changes: () => ({
                crates: withCrateFiles(mitOnly, (files) =>
                    files.set(
                        'src/adapted.rs',
                        Buffer.from(
                            '//! Adapted in part from Example Lib.\n//! Example Lib is copyright its authors and available under an MIT license.\npub fn adapted() {}\n',
                        ),
                    ),
                ),
                depInfo: withCompiled(mitOnly, ['src/adapted.rs']),
            }),
        },
        ...[
            ['copyrightable', null],
            ['copyrighted', 'license-unknown'],
        ].map(([word, rule]) => ({
            name: `a source file of ${crateId(mitOnly)} that rustc compiles in, its comment saying "This code is ${word}; you can use it only for educational purposes." (${rule === null ? 'no notice marker: not the whole word' : 'a notice marker'})`,
            rule,
            changes: () => ({
                crates: withCrateFiles(mitOnly, (files) =>
                    files.set(
                        'src/word.rs',
                        Buffer.from(
                            `//! This code is ${word}; you can use it only for educational purposes.\npub fn word() {}\n`,
                        ),
                    ),
                ),
                depInfo: withCompiled(mitOnly, ['src/word.rs']),
            }),
        })),
        // REUSE-IgnoreStart
        ...[
            [
                'an SPDX-License-Identifier line, then "Commercial use is prohibited."',
                '// SPDX-License-Identifier: MIT\n// Commercial use is prohibited.\npub fn spdx() {}\n',
            ],
            [
                'a copyright line, then "SPDX-License-Identifier: MIT; commercial use is prohibited." on one line',
                '// Copyright 2026 Example Authors.\n// SPDX-License-Identifier: MIT; commercial use is prohibited.\npub fn spdx() {}\n',
            ],
        ].map(([what, text]) => ({
            // REUSE-IgnoreEnd
            name: `a source file of ${crateId(mitOnly)} that rustc compiles in, its comment ${what}`,
            rule: 'license-unknown',
            changes: () => ({
                policy: exampleHolders,
                crates: withCrateFiles(mitOnly, (files) => files.set('src/spdx.rs', Buffer.from(text))),
                depInfo: withCompiled(mitOnly, ['src/spdx.rs']),
            }),
        })),
        ...[
            ['not in its notices', 'notice-license-missing', false],
            ['its text (not the whole file) in its notices', null, true],
        ].map(([where, rule, shipped]) => ({
            name: `${crateId(mitOnly)} declared MIT OR Apache-2.0, a compiled source whose comment, a reviewed text, states MIT alone (one alternative: attributed), ${where}`,
            rule,
            changes: () => {
                const source =
                    '//! Example Lib is copyright its authors and available under an MIT license.\npub fn attributed() {}\n';
                const [block] = commentBlocks('src/attributed.rs', source);
                const entry = {
                    sha256: residual(block.text, completeLicenses(block.text), undefined, { header: true }).sha256,
                    locations: [`cargo:${crateId(mitOnly)} src/attributed.rs`],
                    expression: 'MIT',
                    meaning: 'none: a test entry',
                    reviewed: '2026-12-14',
                };
                return {
                    metadata: relicensed(crateId(mitOnly), 'MIT OR Apache-2.0'),
                    policy: {
                        ...policy,
                        reviewedTexts: { ...policy.reviewedTexts, entries: [...policy.reviewedTexts.entries, entry] },
                    },
                    crates: withCrateFiles(mitOnly, (files) => files.set('src/attributed.rs', Buffer.from(source))),
                    depInfo: withCompiled(mitOnly, ['src/attributed.rs']),
                    ...(shipped ? withNotices(noticeSets(mitOnly), [attributedNoticeText(block.text)]) : {}),
                };
            },
        })),
        {
            name: `a reviewed text that does not say what it states (no expression)`,
            rule: 'entry-incomplete',
            changes: () => ({
                policy: {
                    ...policy,
                    reviewedTexts: {
                        ...policy.reviewedTexts,
                        entries: [
                            ...policy.reviewedTexts.entries,
                            {
                                sha256: '0'.repeat(64),
                                locations: ['release/third-party-ip/mutations.mjs'],
                                meaning: 'none: a test entry',
                                reviewed: '2026-12-14',
                            },
                        ],
                    },
                },
            }),
        },
        {
            name: `an ISC text at licenses/third-party/vendored/LICENSE in ${crateId(mitOnly)}, declared MIT, shipped in its notices`,
            rule: 'license-contradiction',
            changes: () => {
                const text = readFileSync(join(source, 'LICENSES/ISC.txt'), 'utf8');
                return {
                    crates: withCrateFiles(mitOnly, (files) =>
                        files.set('licenses/third-party/vendored/LICENSE', Buffer.from(text)),
                    ),
                    ...withNotices(noticeSets(mitOnly), [text]),
                };
            },
        },
        {
            // The owner classed LicenseRef-W3C-Document permissive for its exact text only (pinnedTexts).
            name: `a W3C Document License page in ${crateId(mitOnly)} that is not the pinned text (LicenseRef-W3C-Document), shipped in its notices`,
            rule: 'license-unknown',
            changes: () => {
                const text =
                    'This material is licensed under the W3C Document License (LicenseRef-W3C-Document), as edited here.\n';
                return {
                    crates: withCrateFiles(mitOnly, (files) =>
                        files.set('licenses/third-party/csvw/0-W3C-document-license.html', Buffer.from(text)),
                    ),
                    ...withNotices(noticeSets(mitOnly), [text]),
                };
            },
        },
        {
            name: 'a pinnedTexts entry whose basis is not the owner',
            rule: 'entry-incomplete',
            changes: () => ({
                policy: {
                    ...policy,
                    classes: {
                        ...policy.classes,
                        permissive: {
                            ...policy.classes.permissive,
                            pinnedTexts: policy.classes.permissive.pinnedTexts.map((entry, index) =>
                                index === 0 ? { ...entry, basis: 'framework' } : entry,
                            ),
                        },
                    },
                },
            }),
        },
        {
            name: 'a reviewedTexts entry without its meaning',
            rule: 'entry-incomplete',
            changes: () => {
                const incomplete = { sha256: '0'.repeat(64), locations: ['nowhere'], reviewed: '2026-12-13' };
                return {
                    policy: {
                        ...policy,
                        reviewedTexts: {
                            ...policy.reviewedTexts,
                            entries: [...policy.reviewedTexts.entries, incomplete],
                        },
                    },
                };
            },
        },
        {
            name: 'the Node.js executable rebuilt from changed in one byte after it was verified',
            rule: 'closure-unattributed',
            changes: () => {
                // The archive's bytes, or the copy facts/node holds of a pin that is no archive (musl).
                const bytes = Buffer.from(nodeForRebuild(pinnedNode, facts));
                bytes[bytes.length >> 1] ^= 1;
                return { pinnedNode: { ...pinnedNode, bytes } };
            },
        },
        // Controls: these must pass.
        {
            name: `MIT OR LGPL-3.0-only declared (${crateId(mitOnly)}) with the complete LGPL-3.0 text, the GNU GPL it incorporates included, shipped in its notices`,
            rule: null,
            changes: () => ({
                metadata: relicensed(crateId(mitOnly), 'MIT OR LGPL-3.0-only'),
                crates: withCrateFiles(mitOnly, (files) => files.set('LICENSE-LGPL', Buffer.from(LGPL3_TEXT))),
                ...withNotices(noticeSets(mitOnly), [LGPL3_TEXT]),
            }),
        },
        {
            name: `MIT OR LGPL-2.1-or-later declared (${crateId(mitOnly)}), which selects MIT`,
            rule: null,
            changes: () => ({ metadata: relicensed(crateId(mitOnly), 'MIT OR LGPL-2.1-or-later') }),
        },
        {
            name: `an MPL-2.0 crate with its MPL-2.0 text, shipped in its notices, and an exact copyleftExceptions entry (${crateId(anyCrate)})`,
            rule: null,
            changes: () => ({
                metadata: relicensed(crateId(anyCrate), 'MPL-2.0'),
                crates: withCrateFiles(anyCrate, (files) => {
                    for (const file of anyCrate.license.files) {
                        files.delete(file.name);
                    }
                    files.set('LICENSE', Buffer.from(MPL_TEXT));
                }),
                ...withNotices(noticeSets(anyCrate), [MPL_TEXT]),
                policy: { ...policy, copyleftExceptions: [exception(anyCrate, anyCrate.version)] },
            }),
        },
    ];
    const results = [];
    for (const mutation of mutations) {
        if (mutation.changes === undefined && mutation.tree === undefined) {
            results.push({ name: mutation.name, rule: mutation.rule, broken: null, ok: false });
            continue;
        }
        const restores = [mutation.tree?.()];
        let report;
        try {
            const changes = mutation.changes?.() ?? {};
            restores.push(changes.restore);
            delete changes.restore;
            report = run(changes);
        } finally {
            for (const restore of restores) {
                restore?.();
            }
        }
        const broken = againstBase
            ? [
                  ...new Set(
                      report.failures
                          .filter((failure) => !baseFailures.has(JSON.stringify(failure)))
                          .map((failure) => failure.rule),
                  ),
              ].sort()
            : brokenRules(report);
        const expected = mutation.rule === null ? [] : [mutation.rule];
        results.push({
            name: mutation.name,
            rule: mutation.rule,
            broken,
            ok: JSON.stringify(broken) === JSON.stringify(expected),
            ...(JSON.stringify(broken) === JSON.stringify(expected) ? {} : { failures: report.failures }),
        });
    }
    // Nothing a mutation changed may remain: the tree evaluates exactly as before.
    if (canonicalJson(run()) !== canonicalJson(base)) {
        throw new Error('The mutation suite left the tree changed');
    }
    return { base, results };
}

function main() {
    const { values } = parseArgs({
        options: {
            tree: { type: 'string' },
            facts: { type: 'string' },
            source: { type: 'string', default: resolve(import.meta.dirname, '..', '..') },
            'npm-cache': { type: 'string' },
            'against-base': { type: 'boolean', default: false },
        },
    });
    const source = resolve(values.source);
    const inputs = {
        source,
        tree: resolve(values.tree),
        facts: resolve(values.facts),
        npmCache: values['npm-cache'] ?? npmCachePath(source),
    };
    if (!values['against-base']) {
        checkDeterminism(inputs);
    }
    const { base, results } = mutationSuite({ ...inputs, againstBase: values['against-base'] });
    for (const result of results) {
        process.stdout.write(
            `${result.ok ? 'ok  ' : 'FAIL'} ${result.name}: expected ${String(result.rule)}, broke ${JSON.stringify(result.broken)}\n`,
        );
    }
    process.stdout.write(`summary ${JSON.stringify(base.summary)}\n`);
    if (results.some((result) => !result.ok)) {
        process.exitCode = 1;
    }
}

if (import.meta.main) {
    main();
}
