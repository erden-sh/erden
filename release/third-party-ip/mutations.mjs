// The proof of the third-party IP evaluator (evaluate.mjs) on a real built tree, its real dependency graphs and its
// real published files (docs/third-party-ip.md):
// - determinism: two runs of the evaluator, each in its own process, write byte-identical reports;
// - the mutation suite: each rule is broken on purpose, once, in a copy of the real inputs (a crate's declared license
//   in the real `cargo metadata`, a package's published package.json, a byte of a shipped file, a file added to the
//   tree, a policy entry, a notices file removed), and the evaluation must fail for exactly that rule and no other.
//   Two controls must pass: `MIT OR LGPL-2.1-or-later` on a linked crate (it selects MIT), and an MPL-2.0 crate with
//   an exact copyleftExceptions entry (and a resolution entry for its MIT and Apache texts, which contradict MPL-2.0).
//
// Usage: node release/third-party-ip/mutations.mjs --tree <dir> --facts <dir> [--source <repository>] [--store <dir>]
import { spawnSync } from 'node:child_process';
import { mkdtempSync, readFileSync, rmSync, unlinkSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { parseArgs } from 'node:util';

import { brokenRules, canonicalJson, cargoMetadata, cargoTree, evaluate, readPnpmLock } from './evaluate.mjs';
import { loadPolicy } from './licenses.mjs';
import { crateSources, pnpmStore, pnpmStorePath, sha256 } from './sources.mjs';

/** Runs the evaluator CLI twice, each in its own process, and refuses unless the two reports are the same bytes. */
export function checkDeterminism({ source, tree, facts, store }) {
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
                    '--store',
                    store,
                    '--out',
                    out,
                ],
                { encoding: 'utf8', maxBuffer: 1 << 26 },
            );
            if (child.status !== 0) {
                throw new Error(`The third-party IP evaluation of ${tree} fails:\n${child.stderr}`);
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

function clone(value) {
    return JSON.parse(JSON.stringify(value));
}

/**
 * The mutation suite over the real inputs. Returns `{ base, results }`: the unmutated report, and per mutation its
 * name, the rule it must break, the rules it broke and whether that is exactly its own (`ok`).
 */
export function mutationSuite({ source, tree, facts, store }) {
    // The real inputs, read once and shared: each mutation replaces one of them with a changed copy.
    const policy = loadPolicy(join(source, 'release/third-party-ip/policy.json'));
    const pnpmLock = readPnpmLock(source);
    const npm = pnpmStore({ store, source });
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
    const real = { source, tree, facts, store, policy, pnpmLock, npm, crates, metadata, cargoTree: graph };
    function run(changes = {}) {
        return evaluate({ ...real, ...changes });
    }
    const base = run();
    if (base.verdict !== 'pass') {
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
    const mitOnly = linked.find(
        (item) =>
            item.license.declared === 'MIT' &&
            item.license.files.length === 1 &&
            item.license.files[0].kind === 'license',
    );
    const anyCrate = linked[0];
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
    const withNotice = linked.find((item) => item.license.files.some((file) => file.kind === 'notice'));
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
            name: `a license file that contradicts the declared license (${crateId(mitOnly)}: MIT text, Apache-2.0 declared)`,
            rule: 'license-contradiction',
            changes: () => ({ metadata: relicensed(crateId(mitOnly), 'Apache-2.0') }),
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
                          npm: withFiles(apache.name, apache.version, (files) =>
                              files.set(
                                  'NOTICE',
                                  Buffer.from(`${apache.name}\nCopyright the ${apache.name} authors.\n`),
                              ),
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
        // Controls: these must pass.
        {
            name: `MIT OR LGPL-2.1-or-later declared (${crateId(mitOnly)}), which selects MIT`,
            rule: null,
            changes: () => ({ metadata: relicensed(crateId(mitOnly), 'MIT OR LGPL-2.1-or-later') }),
        },
        {
            name: `an MPL-2.0 crate with an exact copyleftExceptions entry and a resolution of its texts (${crateId(anyCrate)})`,
            rule: null,
            changes: () => ({
                metadata: relicensed(crateId(anyCrate), 'MPL-2.0'),
                policy: {
                    ...policy,
                    copyleftExceptions: [exception(anyCrate, anyCrate.version)],
                    resolutions: [
                        {
                            ecosystem: 'cargo',
                            component: crateId(anyCrate),
                            checksum: anyCrate.checksum,
                            problem: 'license-contradiction',
                            license: 'MPL-2.0',
                            evidence: 'none: a test entry',
                            approved: '2026-12-13',
                        },
                    ],
                },
            }),
        },
    ];
    const results = [];
    for (const mutation of mutations) {
        if (mutation.changes === undefined && mutation.tree === undefined) {
            results.push({ name: mutation.name, rule: mutation.rule, broken: null, ok: false });
            continue;
        }
        const restore = mutation.tree?.();
        let report;
        try {
            report = run(mutation.changes?.() ?? {});
        } finally {
            restore?.();
        }
        const broken = brokenRules(report);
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
            store: { type: 'string' },
        },
    });
    const source = resolve(values.source);
    const inputs = {
        source,
        tree: resolve(values.tree),
        facts: resolve(values.facts),
        store: values.store ?? pnpmStorePath(source),
    };
    checkDeterminism(inputs);
    const { base, results } = mutationSuite(inputs);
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
