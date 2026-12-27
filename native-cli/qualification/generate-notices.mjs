// The third-party notices and CycloneDX SBOM of the native front (native-cli/), for every target it is built for
// (release/build-front.mjs). Generated from the exact locked dependency graph that `cargo metadata --filter-platform`
// gives for each target, under the front's license policy (license-policy.json, the union of the engines' policies,
// applied by reasoner/qualification/license-policy.mjs): an unknown, denied or unlicensed crate, or one whose complete
// license terms are not found, fails the generation. License files are copied with LF line endings (as git checks
// them out) and named by their SHA-256 digest, as in the engines' notices.
//
// Two inventories result, and every target must have one of them:
// - `gate` (x86_64-unknown-linux-gnu): the front with the native gate, which links erden-reasoner and erden-shacl and
//   their crates in process, and native-query (`erden query`);
// - `check` (every other target): the front with the native gate and the engines, without native-query.
// Each lists the crates linked into the executable, and then the build-time crates (build scripts, procedural macros
// and what only they use), which are in the SBOM and the notices but not in the executable. Erden's own crates
// (erden-front, erden-gate, erden-package-format, erden-query, erden-reasoner, erden-shacl, erden-store) are covered by
// the archive's LICENSE and NOTICE.
//
// Third-party code ported into Erden's crates (ported/PORTED.json, checked by ported.mjs) is in the notices of every
// set whose executable links a crate holding it: a "Ported code" section of THIRD-PARTY-NOTICES.md, each upstream's
// license text in licenses/ beside the crates' ones, and a component of the SBOM.
//
// front-notices.json records the native-cli/Cargo.lock and ported/PORTED.json digests the outputs are of, the
// Cargo.toml digest of each of Erden's own crates in the graph (a target `cfg` can change what links without changing
// the lock), and Erden's own crates each set links; scripts/test/front.test.mjs fails when any of them changes without
// a regeneration, and when a set's notices lack a PORTED.json entry of a crate it links. That test file also generates
// the outputs in memory, as `--check` does, and fails when a committed file differs from them.
//
// Usage: node native-cli/qualification/generate-notices.mjs [--check] [--offline]
//
// `--check` writes nothing: it fails, naming each file, when a committed output differs from what would be written.
import { execFileSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { existsSync, mkdirSync, readFileSync, readdirSync, rmSync, statSync, writeFileSync } from 'node:fs';
import { basename, dirname, join, relative, resolve, sep } from 'node:path';
import { parseArgs } from 'node:util';

import { selectLicenses } from '../../reasoner/qualification/license-policy.mjs';
import { FRONT_TARGETS } from '../../release/build-front.mjs';
import { effectivePolicy, pathLicensesNote, pathLicensesOf } from '../../scripts/lib/path-licenses.mjs';

import { portedDigest, portedEntriesFor, portedLicenseSelection, portedProblems } from './ported.mjs';

const qualification = import.meta.dirname;
const crate = resolve(qualification, '..');
const repository = resolve(crate, '..');
const policy = effectivePolicy(JSON.parse(readFileSync(join(qualification, 'license-policy.json'), 'utf8')));
/** Erden's own crates: the archive's LICENSE and NOTICE cover them. */
const OWN_CRATES = Object.freeze([
    'erden-front',
    'erden-gate',
    'erden-package-format',
    'erden-query',
    'erden-reasoner',
    'erden-shacl',
    'erden-store',
]);
/** The inventory each target must have. */
export const NOTICE_SETS = Object.freeze({
    'x86_64-unknown-linux-gnu': 'gate',
    'aarch64-unknown-linux-gnu': 'check',
    'x86_64-unknown-linux-musl': 'check',
    'aarch64-unknown-linux-musl': 'check',
    'aarch64-apple-darwin': 'check',
});
const LICENSE_NAMES = /^(?:licen[cs]e|copying|copyright|notice|unlicense)(?:[._-].*)?$/iu;

function hash(bytes) {
    return createHash('sha256').update(bytes).digest('hex');
}

/** The notice set of a front target. */
export function noticeSetOf(target) {
    const set = NOTICE_SETS[target];
    if (set === undefined) {
        throw new Error(`${target} is not a front target with a notice set`);
    }
    return set;
}

/** The SHA-256 of each Cargo.toml (paths relative to the repository, sorted), as front-notices.json records them. */
export function manifestDigests(paths, root = repository) {
    return Object.fromEntries(
        [...paths].sort().map((path) => [path, `sha256:${hash(readFileSync(join(root, path)))}`]),
    );
}

/** The SHA-256 of native-cli/Cargo.lock, as front-notices.json records it. */
export function cargoLockDigest(root = crate) {
    return `sha256:${hash(readFileSync(join(root, 'Cargo.lock')))}`;
}

/** The `name@version` of every package native-cli/Cargo.lock locks. */
export function lockedComponents(root = crate) {
    const components = new Set();
    for (const block of readFileSync(join(root, 'Cargo.lock'), 'utf8').split('[[package]]').slice(1)) {
        const name = /^name = "([^"]+)"$/mu.exec(block)?.[1];
        const version = /^version = "([^"]+)"$/mu.exec(block)?.[1];
        if (name !== undefined && version !== undefined) {
            components.add(`${name}@${version}`);
        }
    }
    return components;
}

/**
 * The problems of the kept license texts under `directory` (`licenses/<name>@<version>/` and `PROVENANCE.json`), checked
 * both ways: every kept directory has a PROVENANCE component and every component a directory, the files on disk are
 * exactly the files it lists, each file has its recorded SHA-256, and every component is still in `locked`.
 */
export function keptLicenseProblems(directory, locked) {
    const problems = [];
    const provenance = JSON.parse(readFileSync(join(directory, 'PROVENANCE.json'), 'utf8'));
    const kept = readdirSync(directory, { withFileTypes: true }).filter((entry) => entry.name !== 'PROVENANCE.json');
    for (const entry of kept) {
        if (!entry.isDirectory()) {
            problems.push(`licenses/${entry.name} is not a kept component directory`);
        } else if (!Object.hasOwn(provenance, entry.name)) {
            problems.push(`licenses/${entry.name}/ has no component in licenses/PROVENANCE.json`);
        }
    }
    for (const [component, record] of Object.entries(provenance)) {
        if (!locked.has(component)) {
            problems.push(`licenses/PROVENANCE.json names ${component}, which native-cli/Cargo.lock no longer locks`);
        }
        const path = join(directory, component);
        const onDisk = existsSync(path) && statSync(path).isDirectory() ? readdirSync(path).sort() : [];
        const listed = Object.keys(record.files ?? {}).sort();
        for (const name of listed.filter((file) => !onDisk.includes(file))) {
            problems.push(`licenses/PROVENANCE.json lists ${component}/${name}, which is missing`);
        }
        for (const name of onDisk.filter((file) => !listed.includes(file))) {
            problems.push(`licenses/${component}/${name} is not listed in licenses/PROVENANCE.json`);
        }
        for (const name of listed.filter((file) => onDisk.includes(file))) {
            if (record.files[name].sha256 !== hash(readFileSync(join(path, name)))) {
                problems.push(`licenses/${component}/${name} does not have its recorded SHA-256`);
            }
        }
    }
    return problems;
}

function licenseFilesOf(item) {
    let directory = dirname(item.manifest_path);
    // A registry crate holds its own license files; a crate from a git repository may keep them at the repository root.
    const depth = item.source?.startsWith('registry+') === true ? 1 : 5;
    const found = [];
    for (let level = 0; level < depth; level += 1) {
        for (const name of readdirSync(directory)) {
            const path = join(directory, name);
            if (LICENSE_NAMES.test(name) && statSync(path).isFile()) {
                found.push(path);
            }
            // PurRDF ships its license texts, third-party ones included, under a `licenses/` directory (as the shacl
            // qualification reads them).
            if (/^licen[cs]es$/iu.test(name) && statSync(path).isDirectory()) {
                for (const entry of readdirSync(path, { recursive: true, withFileTypes: true })) {
                    if (entry.isFile()) {
                        found.push(join(entry.parentPath, entry.name));
                    }
                }
            }
        }
        const parent = dirname(directory);
        if (parent === directory) {
            break;
        }
        directory = parent;
    }
    // Some crates (Oxigraph's) publish no license file in the package. Their texts are kept under
    // `licenses/<name>@<version>/`, taken from the repository at the commit the package's `.cargo_vcs_info.json` names.
    // `licenses/PROVENANCE.json` records each kept file's source URL and SHA-256, and every kept file must match it.
    const component = `${item.name}@${item.version}`;
    const kept = join(qualification, 'licenses', component);
    if (found.length === 0 && existsSync(kept)) {
        const provenance = JSON.parse(readFileSync(join(qualification, 'licenses', 'PROVENANCE.json'), 'utf8'));
        for (const name of readdirSync(kept)) {
            const recorded = provenance[component]?.files?.[name];
            if (recorded === undefined || recorded.sha256 !== hash(readFileSync(join(kept, name)))) {
                throw new Error(`licenses/${component}/${name} does not match licenses/PROVENANCE.json`);
            }
            found.push(join(kept, name));
        }
    }
    return [...new Set(found)].sort();
}

/**
 * The crates of `target`'s locked graph, each with whether it is linked into the executable, and the names of Erden's
 * own crates linked into it.
 */
function inventory(target, offline) {
    const metadata = JSON.parse(
        execFileSync(
            'cargo',
            [
                'metadata',
                '--locked',
                ...(offline ? ['--offline'] : []),
                '--format-version',
                '1',
                '--filter-platform',
                target,
            ],
            { cwd: crate, encoding: 'utf8', maxBuffer: 1 << 28 },
        ),
    );
    const packages = new Map(metadata.packages.map((item) => [item.id, item]));
    const nodes = new Map(metadata.resolve.nodes.map((node) => [node.id, node]));
    function procMacro(id) {
        return packages.get(id).targets.some((entry) => entry.kind.includes('proc-macro'));
    }
    function closure(start, follow) {
        const seen = new Set();
        const pending = [start];
        while (pending.length > 0) {
            const id = pending.pop();
            if (seen.has(id)) {
                continue;
            }
            seen.add(id);
            for (const dependency of nodes.get(id)?.deps ?? []) {
                if (follow(dependency)) {
                    pending.push(dependency.pkg);
                }
            }
        }
        return seen;
    }
    const root = metadata.resolve.root;
    // Linked: reached by normal dependencies alone, never through a procedural macro (which runs in the compiler).
    const linked = closure(
        root,
        (dependency) => dependency.dep_kinds.some((kind) => kind.kind === null) && !procMacro(dependency.pkg),
    );
    const all = closure(root, (dependency) => dependency.dep_kinds.some((kind) => kind.kind !== 'dev'));
    const own = [...linked]
        .map((id) => packages.get(id))
        .filter((item) => item.source === null && OWN_CRATES.includes(item.name))
        .map((item) => [item.name, item.version])
        .sort(([left], [right]) => (left < right ? -1 : 1));
    const crates = [...all]
        .map((id) => packages.get(id))
        .filter((item) => !(item.source === null && OWN_CRATES.includes(item.name)))
        .map((item) => {
            if (item.source === null) {
                // A third-party crate kept in the repository with a change (license-policy.json `vendored`): recorded
                // as the published crate it was taken from.
                const vendored = policy.vendored?.[item.name];
                const expected = vendored === undefined ? null : resolve(crate, '..', vendored.path, 'Cargo.toml');
                if (expected !== item.manifest_path || vendored.version !== item.version) {
                    throw new Error(`${item.name} is a path dependency that is not one of Erden's own crates`);
                }
                return {
                    item: { ...item, source: vendored.source, vendoredPath: vendored.path },
                    linked: linked.has(item.id),
                };
            }
            return { item, linked: linked.has(item.id) };
        })
        .sort((left, right) =>
            `${left.item.name}@${left.item.version}` < `${right.item.name}@${right.item.version}` ? -1 : 1,
        );
    // The manifests of Erden's own crates in the graph, linked or not: a change to one (a dependency, a target `cfg`)
    // can change what a target links without changing Cargo.lock.
    const manifests = [...all]
        .map((id) => packages.get(id))
        .filter((item) => item.source === null)
        .map((item) => relative(repository, item.manifest_path).split('\\').join('/'));
    return { crates, own, manifests };
}

/** The record of one PORTED.json entry ported into a linked crate: its license texts, checked for complete terms. */
function portedRecord({ key, entry, files }) {
    const texts = Object.keys(entry.licenseFiles).map((name) => {
        const path = join(qualification, 'ported', key, name);
        const bytes = readFileSync(path);
        return { originalName: name, path, bytes, sha256: hash(bytes), text: bytes.toString('utf8') };
    });
    for (const identifier of portedLicenseSelection(key, entry)) {
        const markers = policy.completeTextMarkers[identifier];
        if (!Array.isArray(markers) || !texts.some((file) => markers.every((marker) => file.text.includes(marker)))) {
            throw new Error(`The complete ${identifier} terms of ported ${key} were not found`);
        }
    }
    return {
        key,
        project: entry.project,
        version: key.slice(key.lastIndexOf('@') + 1),
        repository: entry.repository,
        commit: entry.commit,
        license: entry.license,
        copyright: entry.copyright,
        description: entry.description,
        portedInto: files,
        files: texts.map(({ originalName, path, bytes, sha256 }) => ({ originalName, path, bytes, sha256 })),
    };
}

/** The notice line of a ported entry. */
export function portedNoticeLine(entry) {
    const files = entry.files
        .map((file) => `licenses/${file.sha256}.txt (${file.originalName}, sha256:${file.sha256})`)
        .join(', ');
    return `- ${entry.project} ${entry.version} (${entry.repository}, commit ${entry.commit}): \`${entry.license}\`, ${entry.copyright}; ported into ${entry.portedInto.map((file) => `\`${file}\``).join(', ')}: ${entry.description} ${files}`;
}

/** The record of one crate: its selected licenses and its license files, checked for complete terms. */
function record({ item, linked }) {
    const component = `${item.name}@${item.version}`;
    const selected = [...selectLicenses(item.license, policy, component)];
    const files = licenseFilesOf(item).map((path) => {
        // LF line endings: the repository checks every text file out with LF, so a CRLF original would not keep its name.
        const bytes = Buffer.from(readFileSync(path, 'utf8').replaceAll('\r\n', '\n'), 'utf8');
        return { originalName: basename(path), path, bytes, sha256: hash(bytes), text: bytes.toString('utf8') };
    });
    if (files.length === 0) {
        throw new Error(`No license or notice file found for ${component}`);
    }
    for (const identifier of selected) {
        const markers = policy.completeTextMarkers[identifier];
        if (!Array.isArray(markers) || !files.some((file) => markers.every((marker) => file.text.includes(marker)))) {
            throw new Error(`The complete ${identifier} terms of ${component} were not found`);
        }
    }
    // The licenses the crate carries for some of its paths (scripts/lib/path-licenses.mjs), each with its complete
    // text, which is added to the crate's files unless it is one of them already.
    const { pathLicenses, files: pathFiles } = pathLicensesOf(item, policy, dirname(item.manifest_path));
    for (const file of pathFiles) {
        const bytes = Buffer.from(file.bytes.toString('utf8').replaceAll('\r\n', '\n'), 'utf8');
        if (!files.some((existing) => existing.sha256 === hash(bytes))) {
            files.push({ originalName: file.originalName, path: file.path, bytes, sha256: hash(bytes) });
        }
    }
    selected.push(...pathLicenses.map(({ license }) => license).filter((license) => !selected.includes(license)));
    return {
        name: item.name,
        version: item.version,
        license: item.license,
        selected,
        source: item.source,
        checksum: item.checksum ?? null,
        repository: item.repository ?? null,
        vendoredPath: item.vendoredPath ?? null,
        pathLicenses,
        linked,
        files: files.map(({ originalName, path, bytes, sha256 }) => ({ originalName, path, bytes, sha256 })),
    };
}

function purl(entry) {
    const base = `pkg:cargo/${encodeURIComponent(entry.name)}@${encodeURIComponent(entry.version)}`;
    return entry.source.startsWith('git+') ? `${base}?vcs_url=${encodeURIComponent(entry.source)}` : base;
}

function noticeLine(entry) {
    const files = entry.files
        .map((file) => `licenses/${file.sha256}.txt (${file.originalName}, sha256:${file.sha256})`)
        .join(', ');
    const vendored = entry.vendoredPath === null ? '' : `; a modified copy kept at ${entry.vendoredPath}`;
    const paths = entry.pathLicenses.length === 0 ? '' : `; per path ${pathLicensesNote(entry.pathLicenses)}`;
    return `- ${entry.name} ${entry.version}: declared \`${entry.license}\`; selected ${entry.selected.map((license) => `\`${license}\``).join(' and ')}${paths}; ${files}${vendored}`;
}

/** The files of one notice set: THIRD-PARTY-NOTICES.md, licenses/ and sbom.json under `<set>/`. */
function setFiles(set, entries, ported, targets, lock) {
    const files = new Map();
    for (const entry of [...entries, ...ported]) {
        for (const file of entry.files) {
            files.set(`${set}/licenses/${file.sha256}.txt`, file.bytes);
        }
    }
    const linked = entries.filter((entry) => entry.linked);
    const buildTime = entries.filter((entry) => !entry.linked);
    const lines = [
        '# Third-party notices: the native front',
        '',
        `The crates of the native front \`erden\` (native-cli/) for ${targets.map((target) => `\`${target}\``).join(', ')}, generated by native-cli/qualification/generate-notices.mjs from the locked dependency graph (native-cli/Cargo.lock, ${lock}). The policy rejects unknown, denied or unlicensed crates and requires the complete terms of every selected license. Each license file is copied as it is, with LF line endings, and named by its SHA-256 digest; a license a crate carries for some of its paths only (scripts/lib/path-licenses.mjs) is listed per path, with its text (a notice kept in the sources is extracted into a file of its own).`,
        '',
        '## Linked into the executable',
        '',
        ...linked.flatMap((entry) => [noticeLine(entry), '']),
        '## Used only to build it',
        '',
        'Build scripts, procedural macros and the crates only they use. None of their code is in the executable.',
        '',
        ...buildTime.flatMap((entry) => [noticeLine(entry), '']),
        ...(ported.length === 0
            ? []
            : [
                  '## Ported code',
                  '',
                  "Code of these projects is ported into Erden's crates linked into the executable (native-cli/qualification/ported/PORTED.json). Each keeps its upstream copyright and license, whose text is beside the crates' ones.",
                  '',
                  ...ported.flatMap((entry) => [portedNoticeLine(entry), '']),
              ]),
    ];
    files.set(`${set}/THIRD-PARTY-NOTICES.md`, Buffer.from(`${lines.join('\n').trimEnd()}\n`, 'utf8'));
    const sbom = {
        $schema: 'https://cyclonedx.org/schema/bom-1.6.schema.json',
        bomFormat: 'CycloneDX',
        specVersion: '1.6',
        version: 1,
        metadata: {
            component: {
                'bom-ref': 'pkg:cargo/erden-front',
                type: 'application',
                name: 'erden-front',
                licenses: [{ license: { id: 'Apache-2.0' } }],
            },
            properties: [
                { name: 'erden:cargo-lock-sha256', value: lock },
                { name: 'erden:ported-sha256', value: portedDigest() },
                { name: 'erden:targets', value: targets.join(' ') },
            ],
        },
        components: entries.map((entry) => ({
            'bom-ref': purl(entry),
            type: 'library',
            name: entry.name,
            version: entry.version,
            purl: purl(entry),
            licenses: [{ expression: entry.license }],
            ...(entry.checksum === null ? {} : { hashes: [{ alg: 'SHA-256', content: entry.checksum }] }),
            ...(entry.repository === null ? {} : { externalReferences: [{ type: 'vcs', url: entry.repository }] }),
            scope: entry.linked ? 'required' : 'excluded',
            properties: [
                { name: 'erden:linked', value: String(entry.linked) },
                { name: 'erden:locked-source', value: entry.source },
                { name: 'erden:selected-licenses', value: entry.selected.join(' AND ') },
                ...entry.pathLicenses.map(({ license, paths }) => ({
                    name: 'erden:path-license',
                    value: `${license}: ${paths.join(' ')}`,
                })),
                ...(entry.vendoredPath === null ? [] : [{ name: 'erden:vendored-copy', value: entry.vendoredPath }]),
            ],
        })),
    };
    for (const entry of ported) {
        sbom.components.push({
            'bom-ref': `erden:ported/${entry.key}`,
            type: 'library',
            name: entry.project,
            version: entry.version,
            licenses: [{ license: { id: entry.license } }],
            copyright: entry.copyright,
            externalReferences: [{ type: 'vcs', url: entry.repository }],
            scope: 'required',
            properties: [
                { name: 'erden:ported-commit', value: entry.commit },
                { name: 'erden:ported-into', value: entry.portedInto.join(' ') },
            ],
        });
    }
    files.set(`${set}/sbom.json`, Buffer.from(`${JSON.stringify(sbom, null, 4)}\n`, 'utf8'));
    return files;
}

/**
 * Every file the generator writes, from the locked dependency graph, without writing any: `files` maps each path
 * (relative to native-cli/qualification/, with `/`) to its bytes, and `sets` holds each notice set's inventory.
 */
export function generateNotices({ offline = false } = {}) {
    const problems = keptLicenseProblems(join(qualification, 'licenses'), lockedComponents());
    if (problems.length > 0) {
        throw new Error(`The kept license texts do not match licenses/PROVENANCE.json:\n${problems.join('\n')}`);
    }
    const portedFailures = portedProblems();
    if (portedFailures.length > 0) {
        throw new Error(`ported/PORTED.json does not match the tree:\n${portedFailures.join('\n')}`);
    }
    const sets = new Map();
    const ownManifests = new Set();
    for (const target of FRONT_TARGETS) {
        const { crates, own, manifests } = inventory(target, offline);
        for (const manifest of manifests) {
            ownManifests.add(manifest);
        }
        const entries = crates.map(record);
        const ported = portedEntriesFor(own.map(([name]) => name)).map(portedRecord);
        const set = noticeSetOf(target);
        const existing = sets.get(set);
        const comparable = JSON.stringify([entries, ported, own]);
        if (existing !== undefined && existing.comparable !== comparable) {
            throw new Error(
                `${target}'s crates are not those of the other ${set} targets; give it a notice set of its own`,
            );
        }
        sets.set(set, { entries, ported, own, comparable, targets: [...(existing?.targets ?? []), target] });
    }
    const lock = cargoLockDigest();
    const files = new Map();
    for (const [set, { entries, ported, targets }] of sets) {
        for (const [path, bytes] of setFiles(set, entries, ported, targets, lock)) {
            files.set(path, bytes);
        }
    }
    const index = {
        schemaVersion: 1,
        cargoLockSha256: lock,
        portedSha256: portedDigest(),
        // Erden's own crates each set's executable links, with their versions (which PORTED.json entries it must carry), and the SHA-256 of
        // every own crate manifest they were read from.
        linkedCrates: Object.fromEntries([...sets].map(([set, { own }]) => [set, Object.fromEntries(own)])),
        cargoManifests: manifestDigests([...ownManifests]),
        // Each set's ported entries, with their licenses (an object, which the formatter keeps one entry a line).
        ported: Object.fromEntries(
            [...sets].map(([set, { ported }]) => [
                set,
                Object.fromEntries(ported.map((entry) => [entry.key, entry.license])),
            ]),
        ),
        targets: Object.fromEntries(FRONT_TARGETS.map((target) => [target, noticeSetOf(target)])),
    };
    files.set('front-notices.json', Buffer.from(`${JSON.stringify(index, null, 4)}\n`, 'utf8'));
    return { files, sets };
}

/** The notice set directories among the generated `files`. */
function setDirectories(files) {
    return [...new Set([...files.keys()].filter((path) => path.includes('/')).map((path) => path.split('/')[0]))];
}

/**
 * The paths under `directory` that differ from the generated `files`: changed, missing, or in a notice set's directory
 * but no longer generated.
 */
export function staleNotices(files, directory = qualification) {
    const stale = [...files]
        .filter(([path, bytes]) => {
            const committed = join(directory, path);
            return !existsSync(committed) || !readFileSync(committed).equals(bytes);
        })
        .map(([path]) => path);
    for (const set of setDirectories(files)) {
        if (!existsSync(join(directory, set))) {
            continue;
        }
        for (const entry of readdirSync(join(directory, set), { recursive: true, withFileTypes: true })) {
            const path = relative(directory, join(entry.parentPath, entry.name)).split(sep).join('/');
            if (!entry.isDirectory() && !files.has(path)) {
                stale.push(path);
            }
        }
    }
    return stale.sort();
}

/** What `--check` and the test say of `stale` paths: each file, and how to regenerate them. */
export function staleNoticesMessage(stale) {
    return [
        'The committed front notices differ from what generate-notices.mjs gives:',
        ...stale.map((path) => `  native-cli/qualification/${path}`),
        'Run `node native-cli/qualification/generate-notices.mjs` and commit the result.',
    ].join('\n');
}

function writeNotices(files) {
    for (const set of setDirectories(files)) {
        rmSync(join(qualification, set), { recursive: true, force: true });
    }
    for (const [path, bytes] of files) {
        mkdirSync(dirname(join(qualification, path)), { recursive: true });
        writeFileSync(join(qualification, path), bytes);
    }
}

function main() {
    const { values } = parseArgs({
        options: { check: { type: 'boolean', default: false }, offline: { type: 'boolean', default: false } },
    });
    const { files, sets } = generateNotices({ offline: values.offline });
    if (values.check) {
        const stale = staleNotices(files);
        if (stale.length > 0) {
            process.stderr.write(`${staleNoticesMessage(stale)}\n`);
            process.exitCode = 1;
            return;
        }
        process.stdout.write('the committed front notices are current\n');
        return;
    }
    writeNotices(files);
    for (const [set, { entries, ported }] of sets) {
        const linked = entries.filter((entry) => entry.linked).length;
        process.stdout.write(
            `${set}: ${String(linked)} linked crates, ${String(entries.length - linked)} build-time, ${String(ported.length)} ported\n`,
        );
    }
}

if (import.meta.main) {
    main();
}
