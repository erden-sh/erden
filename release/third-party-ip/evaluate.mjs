// The third-party IP evaluation of a built CLI archive tree (docs/third-party-ip.md): a pure function of the
// lockfiles, the built tree and its build facts (release/build-cli-archive.mjs --facts), the policy
// (release/third-party-ip/policy.json, with its copyleftExceptions, resolutions and ccByOnCode entries) and PORTED.json
// when the repository has one. It derives every fact mechanically and returns a report, whose one serialization is
// canonicalJson: every component, its contributions, its evidence and the rule applied. Two runs over the same inputs
// give byte-identical reports.
//
// Facts:
// - linked: the crates of each shipped Rust binary (the native front, and each engine): `cargo tree -p <binary>
//   --target <target> -e normal` of its workspace (normal edges only, the features the build resolves), with each
//   crate's license, source and manifest from `cargo metadata --filter-platform <target>`. A crate missing from
//   `-e normal,no-proc-macro` is marked `procMacro`: it runs at build time, and the code it generates is in the binary.
// - bundled: the inputs of the single executable's bundle, from esbuild's metafile, each compared with the file of
//   the package's verified published files.
// - verbatim: every third-party file shipped under lib/node_modules, compared byte for byte with the package's
//   verified published files.
// - ported: the entries of native-cli/qualification/ported/PORTED.json, when present.
// An npm package's files are read from the pnpm store by pnpm-lock.yaml's integrity (sources.mjs), a crate's from its
// `.crate` archive checked against Cargo.lock's checksum, or from Cargo's git database at the locked commit.
//
// Closure: every file of the tree must be one the build wrote (facts.json `files`) and be attributed, as built by us
// or as a verbatim third-party file; anything else fails. What only stage 2 attributes (the code inside Node.js, the
// Rust toolchain's code, the crates inside oxigraph's WebAssembly, esbuild's helpers, the V8 code cache, ...) is
// listed in every report as unattributed by design, never passed over.
//
// Usage: node release/third-party-ip/evaluate.mjs --tree <dir> --facts <dir> [--source <repository>] [--store <pnpm
//        store>] [--out <report>]
import { execFileSync } from 'node:child_process';
import { existsSync, lstatSync, readFileSync, readdirSync, writeFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import { extname, join, relative, resolve, sep } from 'node:path';
import { parseArgs } from 'node:util';

import {
    ENTRY_LISTS,
    contradictionProblems,
    detectLicenses,
    entryFor,
    entryProblems,
    judgeLicense,
    licenseClass,
    duplicateKeys,
    markerKey,
    staleEntryFor,
} from './licenses.mjs';
import { crateSources, pnpmStore, pnpmStorePath, sha256 } from './sources.mjs';

export const REPORT_SCHEMA = 'erden.third-party-ip-report/v1';
export const FACTS_SCHEMA = 'erden.third-party-ip-facts/v1';

/** Every rule a report's failures can name. */
export const RULES = Object.freeze([
    'policy-duplicate-key',
    'closure-unattributed',
    'verbatim-mismatch',
    'component-unverified',
    'license-undeclared',
    'license-unparseable',
    'license-banned',
    'license-unknown',
    'copyleft-incorporated',
    'cc-by-on-code',
    'entry-incomplete',
    'entry-stale',
    'license-text-missing',
    'license-contradiction',
    'notice-license-missing',
    'notice-file-missing',
]);

/** The names of license and notice files in a package or crate, as the notices generators read them. */
const LICENSE_NAMES = /^(?:licen[cs]e|copying|copyright|notice|unlicense)(?:[._-].*)?$/iu;
const NOTICE_NAMES = /^(?:notice|copyright)(?:[._-].*)?$/iu;
/** The extensions and names of the files a data component contributes. */
const DATA_EXTENSIONS = Object.freeze(['.csv', '.json', '.markdown', '.md', '.tsv', '.txt']);
const DATA_NAMES = /^(?:licen[cs]e|copying|unlicense|notice|readme|authors|changelog|history)(?:\.[a-z]+)?$/iu;
/** The binary crate of each Rust workspace whose executable ships. */
const BINARY_CRATES = Object.freeze({ 'native-cli': 'erden-front', reasoner: 'erden-reasoner', shacl: 'erden-shacl' });

/** What only stage 2 attributes: listed in every report, unattributed by design. */
export const STAGE_2 = Object.freeze([
    {
        item: 'the third-party code inside the pinned Node.js executable (V8, ICU, OpenSSL, libuv, llhttp, ...)',
        kind: 'embedded',
        plan: "facts from the pinned Node.js archive's LICENSE, identified by the archive's sha256, per dependency it lists",
    },
    {
        item: 'the Rust standard library and the C runtime linked into each Rust binary (musl on musl targets, the MSVC runtime on Windows)',
        kind: 'linked',
        plan: "identified by the pinned toolchain (rustc, the musl target, the MSVC version) and its own license manifest; the Windows runtime's redistribution terms checked explicitly",
    },
    {
        item: "the crates compiled into oxigraph's node_bg.wasm (the file itself is verbatim)",
        kind: 'bundled',
        plan: "from the package's published Cargo.lock or SBOM, else a resolution entry",
    },
    {
        item: "esbuild's runtime helpers in the bundle (not metafile inputs)",
        kind: 'bundled',
        plan: 'attributed to esbuild at its locked version',
    },
    {
        item: 'the V8 code cache in the single-executable blob',
        kind: 'derived',
        plan: 'a derivation of the bundle by the pinned Node.js, stated as such, not a component',
    },
    {
        item: 'the messages copied from rdf-validate-shacl 0.6.5 into packages/ontology/src/shacl-engine/messages.ts (REUSE.toml), bundled',
        kind: 'ported',
        plan: 'declared in PORTED.json',
    },
    {
        item: 'code copied or rewritten from a third-party source that PORTED.json does not declare, in Rust and TypeScript',
        kind: 'ported',
        plan: 'clone detection (token winnowing) against a hashed corpus of the locked components and the declared upstreams',
    },
    {
        item: "the published bytes of the crates native-query vendors and modifies (sparopt, spareval): linked and judged here, their original's checksum not checked",
        kind: 'linked',
        plan: "the original .crate checked against the crates.io index checksum, and the vendored copy's changes recorded",
    },
    {
        item: "each Rust binary's crate list recorded at build time (cargo-auditable), compared with cargo metadata",
        kind: 'linked',
        plan: 'cross-derivation, kept only if the recorded list survives the strip step',
    },
]);

/** JSON with object keys sorted at every level, two-space indented, newline-terminated: the report's one form. */
export function canonicalJson(value) {
    function sort(item) {
        if (Array.isArray(item)) {
            return item.map(sort);
        }
        if (item !== null && typeof item === 'object') {
            return Object.fromEntries(
                Object.keys(item)
                    .sort(compareStrings)
                    .map((key) => [key, sort(item[key])]),
            );
        }
        return item;
    }
    return `${JSON.stringify(sort(value), null, 2)}\n`;
}

function compareStrings(a, b) {
    if (a === b) {
        return 0;
    }
    return a < b ? -1 : 1;
}

/** The SHA-256 of text with CRLF line endings made LF: the form the notices generators may keep license files in. */
function normalizedDigest(bytes) {
    return sha256(Buffer.from(bytes.toString('utf8').replaceAll('\r\n', '\n'), 'utf8'));
}

/** Every file under `directory` (anything but a directory), as `/`-separated paths relative to it, sorted. */
export function filesUnder(directory) {
    if (!existsSync(directory)) {
        return [];
    }
    return readdirSync(directory, { recursive: true, withFileTypes: true })
        .filter((entry) => !entry.isDirectory())
        .map((entry) => relative(directory, join(entry.parentPath, entry.name)).split(sep).join('/'))
        .sort(compareStrings);
}

/** The package entries of pnpm-lock.yaml (its last YAML document). */
export function readPnpmLock(source) {
    const yaml = createRequire(join(source, 'packages/contracts/package.json'))('yaml');
    const documents = yaml.parseAllDocuments(readFileSync(join(source, 'pnpm-lock.yaml'), 'utf8'));
    return documents.at(-1).toJS();
}

/** The `[[package]]` entries of a Cargo.lock, keyed `name@version@source` (source empty for a path crate). */
export function readCargoLock(text) {
    const entries = new Map();
    for (const block of text.split('[[package]]').slice(1)) {
        function field(name) {
            return new RegExp(`^${name} = "([^"]*)"`, 'mu').exec(block)?.[1];
        }
        entries.set(`${field('name')}@${field('version')}@${field('source') ?? ''}`, { checksum: field('checksum') });
    }
    return entries;
}

/** `cargo metadata` of a workspace for one target, locked and offline (tests and mutations replace it). */
export function cargoMetadata(directory, target) {
    return JSON.parse(
        execFileSync(
            'cargo',
            ['metadata', '--locked', '--offline', '--format-version', '1', '--filter-platform', target],
            { cwd: directory, encoding: 'utf8', maxBuffer: 1 << 28 },
        ),
    );
}

/**
 * The crates `cargo tree` resolves for the package `root` of a workspace, built for `target` with its default
 * features, over `edges` (`normal`, or `normal,no-proc-macro`): a Set of `name@version`, the root included. Unlike
 * `cargo metadata`, whose resolve unites the features every workspace member and dev-dependency asks for, this is the
 * graph `cargo build -p <root> --target <target>` compiles.
 */
export function cargoTree(directory, root, target, edges) {
    const text = execFileSync(
        'cargo',
        [
            'tree',
            '--locked',
            '--offline',
            '-p',
            root,
            '--target',
            target,
            '-e',
            edges,
            '--prefix',
            'none',
            '--no-dedupe',
            '--format',
            '{p}',
        ],
        { cwd: directory, encoding: 'utf8', maxBuffer: 1 << 28 },
    );
    const crates = new Set();
    for (const line of text.split('\n').filter(Boolean)) {
        const match = /^(\S+) v(\S+)/u.exec(line);
        if (match === null) {
            throw new Error(`cargo tree printed ${line}`);
        }
        crates.add(`${match[1]}@${match[2]}`);
    }
    return crates;
}

/**
 * The crates of the binary crate `root` (a package name) in `metadata`, each with `procMacro` true when it is a
 * procedural macro or reached only through one. With `graph` (`{ normal, noProcMacro }`, cargo tree's `-e normal` and
 * `-e normal,no-proc-macro` sets), the crates are exactly cargo tree's; without it, the closure over normal edges in
 * `metadata`'s resolve. The root itself is not listed.
 */
export function linkedCrates(metadata, root, graph) {
    const packages = new Map(metadata.packages.map((item) => [item.id, item]));
    const nodes = new Map(metadata.resolve.nodes.map((node) => [node.id, node]));
    const rootPackage = metadata.packages.find((item) => item.name === root && item.source === null);
    if (rootPackage === undefined) {
        throw new Error(`cargo metadata has no path package ${root}`);
    }
    function isProcMacro(id) {
        return packages.get(id).targets.some((entry) => entry.kind.includes('proc-macro'));
    }
    function closure(throughProcMacros) {
        const seen = new Set();
        const pending = [rootPackage.id];
        while (pending.length > 0) {
            const id = pending.pop();
            if (seen.has(id)) {
                continue;
            }
            seen.add(id);
            if (!throughProcMacros && isProcMacro(id)) {
                continue;
            }
            for (const dependency of nodes.get(id)?.deps ?? []) {
                if (dependency.dep_kinds.some((kind) => kind.kind === null)) {
                    pending.push(dependency.pkg);
                }
            }
        }
        return seen;
    }
    let all = closure(true);
    let linked = closure(false);
    if (graph !== undefined) {
        const byName = new Map(metadata.packages.map((item) => [`${item.name}@${item.version}`, item.id]));
        for (const id of [...graph.normal].filter((key) => !byName.has(key))) {
            throw new Error(`cargo tree lists ${id}, which cargo metadata does not`);
        }
        all = new Set([...graph.normal].map((key) => byName.get(key)));
        linked = new Set([...graph.noProcMacro].map((key) => byName.get(key)));
    }
    return [...all]
        .filter((id) => id !== rootPackage.id)
        .map((id) => ({ item: packages.get(id), procMacro: !linked.has(id) || isProcMacro(id) }))
        .sort((a, b) => compareStrings(a.item.id, b.item.id));
}

/** The workspace packages of the repository at `source` (`<dir>/<package>/package.json`), by name. */
function workspacePackages(source) {
    const found = new Map();
    for (const entry of readdirSync(source, { withFileTypes: true })) {
        if (!entry.isDirectory() || entry.name.startsWith('.') || entry.name === 'node_modules') {
            continue;
        }
        const parent = join(source, entry.name);
        for (const child of readdirSync(parent, { withFileTypes: true })) {
            const path = join(parent, child.name, 'package.json');
            if (child.isDirectory() && existsSync(path)) {
                const manifest = JSON.parse(readFileSync(path, 'utf8'));
                if (typeof manifest.name === 'string' && manifest.name.startsWith('@erden/')) {
                    found.set(manifest.name, manifest);
                }
            }
        }
    }
    return found;
}

/** The declared license expression of a package.json: `license`, or the legacy `{ type }` and `licenses` forms. */
function declaredOf(manifest) {
    if (typeof manifest.license === 'string') {
        return manifest.license;
    }
    if (typeof manifest.license?.type === 'string') {
        return manifest.license.type;
    }
    if (Array.isArray(manifest.licenses) && manifest.licenses.length > 0) {
        return manifest.licenses.map((entry) => (typeof entry === 'string' ? entry : entry.type)).join(' OR ');
    }
    return undefined;
}

/** Whether a file of a package or crate, at `path` inside it, is a license or notice file the notices must carry. */
function isLicensePath(path) {
    const parts = path.split('/');
    return (parts.length === 1 && LICENSE_NAMES.test(path)) || (parts.length > 1 && /^licen[cs]es$/iu.test(parts[0]));
}

/** Whether a license file (by its name, with any `kept ` prefix or directory) is a NOTICE or copyright file. */
function isNoticeName(name) {
    return NOTICE_NAMES.test(
        name
            .replace(/^(?:kept|standard) /u, '')
            .split('/')
            .at(-1),
    );
}

function textPairs(files) {
    return files.map((file) => [file.name, file.bytes.toString('utf8')]);
}

/**
 * The evaluation. `inputs`:
 * - `source`: the repository the archive was built from (lockfiles, policies, kept texts, PORTED.json);
 * - `tree`: the archive tree; `facts`: the build facts directory (facts.json and bundle.cjs, from build-cli-archive.mjs
 *   --facts);
 * - `store`: the pnpm store (default: `pnpm store path` in `source`);
 * - optional replacements, for the tests and the mutation suite: `policy`, `policyTexts` (by path in `source`), `pnpmLock`, `cargoLocks` (by workspace),
 *   `metadata(workspace, target)`, `cargoTree(workspace, target)` ({ normal, noProcMacro }), `npm` ({ files(name, version, integrity) }), `crates` (crateSources), `ported`
 *   (the PORTED.json object, or null for none).
 * Returns the report object.
 */
export function evaluate(inputs) {
    const source = resolve(inputs.source);
    const tree = resolve(inputs.tree);
    const factsDirectory = resolve(inputs.facts);
    const facts = JSON.parse(readFileSync(join(factsDirectory, 'facts.json'), 'utf8'));
    if (facts.schema !== FACTS_SCHEMA) {
        throw new Error(`${join(factsDirectory, 'facts.json')} is not ${FACTS_SCHEMA}`);
    }
    const failures = [];
    function fail(rule, subject, reason) {
        if (!RULES.includes(rule)) {
            throw new Error(`Unknown rule ${rule}`);
        }
        failures.push({ rule, subject, reason });
    }
    // The policies and PORTED.json, each read strictly: JSON.parse keeps the last of a repeated key silently, so a
    // repeated key is a failure of its own (policy-duplicate-key), never a lost entry.
    function readPolicyFile(path) {
        const text = inputs.policyTexts?.[path] ?? readFileSync(join(source, path), 'utf8');
        for (const key of duplicateKeys(text)) {
            fail('policy-duplicate-key', path, `the key ${key} is given twice, and JSON keeps only the last`);
        }
        return JSON.parse(text);
    }
    const policy = inputs.policy ?? readPolicyFile('release/third-party-ip/policy.json');
    const releasePolicy = readPolicyFile('release/license-policy.json');
    const nativePolicy = readPolicyFile('native-cli/qualification/license-policy.json');
    const pnpmLock = inputs.pnpmLock ?? readPnpmLock(source);
    function cargoLockText(workspace) {
        return inputs.cargoLocks?.[workspace] ?? readFileSync(join(source, workspace, 'Cargo.lock'), 'utf8');
    }
    function graphOf(workspace, target) {
        if (inputs.cargoTree !== undefined) {
            return inputs.cargoTree(workspace, target);
        }
        const directory = join(source, workspace);
        const root = BINARY_CRATES[workspace];
        return {
            normal: cargoTree(directory, root, target, 'normal'),
            noProcMacro: cargoTree(directory, root, target, 'normal,no-proc-macro'),
        };
    }
    function metadataOf(workspace, target) {
        return inputs.metadata === undefined
            ? cargoMetadata(join(source, workspace), target)
            : inputs.metadata(workspace, target);
    }
    const npm = inputs.npm ?? pnpmStore({ store: inputs.store ?? pnpmStorePath(source), source });
    const crates = inputs.crates ?? crateSources();
    let ported = null;
    if (inputs.ported !== undefined) {
        ported = inputs.ported;
    } else if (existsSync(join(source, 'native-cli/qualification/ported/PORTED.json'))) {
        ported = readPolicyFile('native-cli/qualification/ported/PORTED.json');
    }

    /** Components by `ecosystem:name@version`. */
    const components = new Map();
    function component(ecosystem, name, version, checksum) {
        const key = `${ecosystem}:${name}@${version}`;
        if (!components.has(key)) {
            components.set(key, {
                ecosystem,
                name,
                version,
                checksum: checksum ?? null,
                contributions: [],
                verified: null,
            });
        }
        return components.get(key);
    }

    // ---- Closure: every file of the tree is one the build wrote, attributed.
    const treeFiles = filesUnder(tree);
    const written = new Map(facts.files.map((file) => [file.path, file.origin]));
    const attribution = new Map();
    const members = workspacePackages(source);
    const engines = [];
    /** Third-party files under lib/node_modules, by package name. */
    const packageFiles = new Map();
    const bundle = readFileSync(join(factsDirectory, 'bundle.cjs'));
    if (sha256(bundle) !== facts.bundle.sha256) {
        throw new Error('bundle.cjs is not the bundle facts.json describes');
    }
    for (const path of treeFiles) {
        const origin = written.get(path);
        const full = join(tree, path);
        if (lstatSync(full).isSymbolicLink()) {
            fail('closure-unattributed', path, 'a symbolic link');
        } else if (origin === undefined) {
            fail('closure-unattributed', path, 'the build wrote no such file (facts.json files)');
        } else if (origin === 'license') {
            if (readFileSync(full).equals(readFileSync(join(source, path)))) {
                attribution.set(path, `first-party: the repository's ${path}`);
            } else {
                fail('closure-unattributed', path, `not the repository's ${path}`);
            }
        } else if (origin === 'notices') {
            // Generated by the notices writers; what they must hold is checked per component below.
            attribution.set(path, 'generated: third-party notices');
        } else if (origin === 'launcher') {
            attribution.set(path, 'built: the den launcher (release/lib/sea.mjs)');
        } else if (origin === 'front') {
            if (`sha256:${sha256(readFileSync(full))}` === facts.front?.sha256) {
                attribution.set(path, `built: the native front for ${facts.front.target}, as its build record pins`);
            } else {
                fail('closure-unattributed', path, 'not the front its build record pins');
            }
        } else if (origin === 'single-executable') {
            if (readFileSync(full).includes(bundle)) {
                attribution.set(
                    path,
                    'built: the pinned Node.js with our bundle injected (Node.js and the code cache: stage 2)',
                );
            } else {
                fail('closure-unattributed', path, 'the single executable does not hold the bundle the facts describe');
            }
        } else if (origin === 'sidecar') {
            const match = /^lib\/node_modules\/((?:@[^/]+\/)?[^/]+)\/(.+)$/u.exec(path);
            if (match === null) {
                if (path === 'lib/package.json' && JSON.parse(readFileSync(full, 'utf8')).name === '@erden/cli') {
                    attribution.set(path, 'built: the deployed @erden/cli manifest');
                } else {
                    fail('closure-unattributed', path, 'a sidecar file in no package');
                }
                continue;
            }
            const [, name, inside] = match;
            if (!members.has(name)) {
                if (!packageFiles.has(name)) {
                    packageFiles.set(name, []);
                }
                packageFiles.get(name).push(inside);
                continue;
            }
            const metadataPath = join(tree, 'lib/node_modules', name, 'metadata.json');
            const engine = existsSync(metadataPath) ? JSON.parse(readFileSync(metadataPath, 'utf8')) : undefined;
            if (engine?.binary?.path !== inside) {
                attribution.set(path, `built: our workspace package ${name}`);
            } else if (`sha256:${sha256(readFileSync(full))}` === engine.binary.sha256) {
                attribution.set(path, `built: the ${engine.tool.name} engine for ${engine.target}, as pinned`);
                engines.push({ path, tool: engine.tool.name, target: engine.target });
            } else {
                fail('closure-unattributed', path, `not the binary ${name}/metadata.json pins`);
            }
        } else {
            fail('closure-unattributed', path, `an unknown origin ${String(origin)}`);
        }
    }

    // ---- Verbatim: each third-party sidecar file equals the file of the package's verified published files.
    for (const [name, files] of [...packageFiles].sort(([a], [b]) => compareStrings(a, b))) {
        const manifestPath = join(tree, 'lib/node_modules', name, 'package.json');
        const manifest = existsSync(manifestPath) ? JSON.parse(readFileSync(manifestPath, 'utf8')) : undefined;
        if (manifest?.name !== name || typeof manifest.version !== 'string') {
            for (const inside of files) {
                fail('closure-unattributed', `lib/node_modules/${name}/${inside}`, 'in no locked package');
            }
            continue;
        }
        const integrity = pnpmLock.packages?.[`${name}@${manifest.version}`]?.resolution?.integrity;
        const item = component('npm', name, manifest.version, integrity);
        let published;
        try {
            if (integrity === undefined) {
                throw new Error(`pnpm-lock.yaml does not lock ${name}@${manifest.version}`);
            }
            published = npm.files(name, manifest.version, integrity);
            item.published = published;
            item.verified = { by: 'pnpm-lock.yaml integrity, through the pnpm store', integrity };
        } catch (error) {
            fail('component-unverified', `npm:${name}@${manifest.version}`, error.message);
        }
        const verbatim = [];
        for (const inside of files) {
            const path = `lib/node_modules/${name}/${inside}`;
            const original = published?.get(inside);
            if (published === undefined) {
                attribution.set(path, `unverified: ${name}@${manifest.version}`);
            } else if (original === undefined) {
                fail('closure-unattributed', path, `not a file of ${name}@${manifest.version} as published`);
            } else if (original.equals(readFileSync(join(tree, path)))) {
                attribution.set(path, `verbatim: ${name}@${manifest.version}`);
                verbatim.push(inside);
            } else {
                // Attributed to the package, but no longer its bytes: a modified file is not verbatim.
                attribution.set(path, `modified: ${name}@${manifest.version}`);
                fail('verbatim-mismatch', path, `differs from ${name}@${manifest.version}'s published file`);
            }
        }
        if (verbatim.length > 0) {
            item.contributions.push({
                kind: 'verbatim',
                files: verbatim.length,
                sha256: sha256(Buffer.from(verbatim.map((inside) => `${inside}\n`).join(''))),
            });
            item.verbatimFiles = verbatim;
        }
    }

    // ---- Bundled: the bundle's third-party inputs, each compared with the package's verified published file.
    const bundled = new Map();
    for (const input of facts.bundle.inputs) {
        if (members.has(input.package)) {
            continue;
        }
        const key = `${input.package}@${input.version}`;
        if (!bundled.has(key)) {
            bundled.set(key, []);
        }
        bundled.get(key).push(input);
    }
    for (const [key, list] of [...bundled].sort(([a], [b]) => compareStrings(a, b))) {
        const { package: name, version } = list[0];
        const integrity = pnpmLock.packages?.[key]?.resolution?.integrity;
        const item = component('npm', name, version, integrity);
        try {
            if (integrity === undefined) {
                throw new Error(`pnpm-lock.yaml does not lock ${key}`);
            }
            const published = npm.files(name, version, integrity);
            item.published = published;
            item.verified = { by: 'pnpm-lock.yaml integrity, through the pnpm store', integrity };
            for (const input of list) {
                const original = published.get(input.path);
                if (original === undefined || sha256(original) !== input.sha256) {
                    fail('component-unverified', `npm:${key}`, `the bundled ${input.path} is not the published file`);
                }
            }
        } catch (error) {
            fail('component-unverified', `npm:${key}`, error.message);
        }
        item.contributions.push({
            kind: 'bundled',
            files: list.length,
            sha256: sha256(Buffer.from(list.map((input) => `${input.path} ${input.sha256}\n`).join(''))),
        });
        item.bundledFiles = list.map((input) => input.path);
    }

    // ---- Linked: the crates of each shipped Rust binary.
    const binaries = [];
    if (facts.front !== null) {
        binaries.push({ path: facts.front.path, workspace: 'native-cli', target: facts.front.target });
    }
    for (const engine of engines) {
        binaries.push({ path: engine.path, workspace: engine.tool.replace(/^erden-/u, ''), target: engine.target });
    }
    binaries.sort((a, b) => compareStrings(a.path, b.path));
    const firstPartyCrates = [];
    const vendored = nativePolicy.vendored ?? {};
    for (const binary of binaries) {
        const lock = readCargoLock(cargoLockText(binary.workspace));
        const crateList = linkedCrates(
            metadataOf(binary.workspace, binary.target),
            BINARY_CRATES[binary.workspace],
            graphOf(binary.workspace, binary.target),
        );
        binary.crates = crateList.length;
        binary.procMacroCrates = crateList.filter((entry) => entry.procMacro).length;
        for (const { item, procMacro } of crateList) {
            const contribution = { kind: 'linked', binary: binary.path, target: binary.target, procMacro };
            if (item.source === null) {
                const entry = vendored[item.name];
                const vendoredManifest = entry === undefined ? undefined : resolve(source, entry.path, 'Cargo.toml');
                if (vendoredManifest !== item.manifest_path) {
                    const directory = relative(source, resolve(item.manifest_path, '..')).split(sep).join('/');
                    firstPartyCrates.push({ directory, binary: binary.path });
                    if (item.license !== 'Apache-2.0' || directory.startsWith('..')) {
                        fail(
                            'component-unverified',
                            `cargo:${item.name}@${item.version}`,
                            'a path crate that is neither ours (Apache-2.0, in the repository) nor vendored',
                        );
                    }
                    continue;
                }
                const copy = component('cargo', item.name, item.version, null);
                copy.declared = item.license;
                copy.verified = {
                    by: "vendored: a modified copy kept in the repository; its original's published bytes: stage 2",
                    path: entry.path,
                };
                copy.contributions.push({ ...contribution, modified: true });
                const vendor = resolve(source, entry.path, '..');
                const provenance = JSON.parse(readFileSync(join(vendor, 'PROVENANCE.json'), 'utf8'));
                copy.keptFiles = Object.entries(provenance.files).map(([name, file]) => ({
                    name,
                    path: join(vendor, name),
                    sha256: file.sha256,
                }));
                continue;
            }
            const locked = lock.get(`${item.name}@${item.version}@${item.source}`);
            const crate = component('cargo', item.name, item.version, locked?.checksum ?? null);
            crate.declared = item.license;
            crate.contributions.push(contribution);
            if (crate.verified !== null || crate.unverified === true) {
                continue;
            }
            crate.keptTexts = join(source, binary.workspace, 'qualification/licenses', `${item.name}@${item.version}`);
            try {
                if (locked === undefined) {
                    throw new Error(`${binary.workspace}/Cargo.lock does not lock ${item.name}@${item.version}`);
                }
                if (item.source.startsWith('registry+')) {
                    if (locked.checksum === undefined) {
                        throw new Error(
                            `${binary.workspace}/Cargo.lock has no checksum for ${item.name}@${item.version}`,
                        );
                    }
                    crate.published = crates.registry(item.name, item.version, locked.checksum);
                    crate.verified = { by: 'Cargo.lock checksum of the published .crate', checksum: locked.checksum };
                } else if (item.source.startsWith('git+')) {
                    const git = crates.git(item);
                    crate.git = git;
                    crate.checksum = `git:${git.commit}`;
                    crate.verified = { by: "git object ids at Cargo.lock's locked commit", commit: git.commit };
                } else {
                    throw new Error(`unknown source ${item.source}`);
                }
            } catch (error) {
                crate.unverified = true;
                fail('component-unverified', `cargo:${item.name}@${item.version}`, error.message);
            }
        }
    }

    // ---- Ported: PORTED.json, when present.
    if (ported !== null) {
        for (const [key, entry] of Object.entries(ported.entries ?? {}).sort(([a], [b]) => compareStrings(a, b))) {
            const at = key.lastIndexOf('@');
            const item = component('upstream', key.slice(0, at), key.slice(at + 1), entry.commit ?? null);
            item.declared = entry.license;
            // A ported entry's notice line names the upstream repository and commit (generate-notices.mjs
            // portedNoticeLine), not the npm name.
            item.noticeKey = `ported ${entry.repository} ${entry.commit}`;
            item.verified = { by: 'declared in PORTED.json, at its pinned commit', commit: entry.commit ?? null };
            item.keptFiles = Object.entries(entry.licenseFiles ?? {}).map(([name, file]) => ({
                name,
                path: join(source, 'native-cli/qualification/ported', key, name),
                sha256: file.sha256,
            }));
            for (const file of entry.files ?? []) {
                const owners = [
                    ...new Set(
                        firstPartyCrates
                            .filter(({ directory }) => file.startsWith(`${directory}/`))
                            .map(({ binary }) => binary),
                    ),
                ].sort(compareStrings);
                for (const binary of owners) {
                    item.contributions.push({ kind: 'ported', file, binary });
                }
                if (owners.length === 0) {
                    item.contributions.push({ kind: 'ported', file, binary: null });
                }
            }
        }
    }

    // ---- Licenses, license files and notices.
    // Each notices set (THIRD-PARTY-NOTICES/<set>/: npm, erden-front, erden-reasoner, erden-shacl) with the entries its
    // index lists (`- name version:`) and the SHA-256 of every file it holds.
    const noticeSets = new Map();
    for (const path of treeFiles.filter((file) => file.startsWith('THIRD-PARTY-NOTICES/'))) {
        const name = path.split('/')[1];
        if (!noticeSets.has(name)) {
            noticeSets.set(name, { entries: new Set(), digests: new Set() });
        }
        const set = noticeSets.get(name);
        const bytes = readFileSync(join(tree, path));
        set.digests.add(normalizedDigest(bytes));
        if (path.endsWith('.md')) {
            for (const match of bytes.toString('utf8').matchAll(/^- (\S+) (\S+): /gmu)) {
                set.entries.add(`${match[1]} ${match[2]}`);
            }
            // The "Ported code" lines: `- <project> <version> (<repository>, commit <sha>): ...`.
            for (const match of bytes.toString('utf8').matchAll(/^- .+? \S+ \((\S+), commit ([0-9a-f]{40})\): /gmu)) {
                set.entries.add(`ported ${match[1]} ${match[2]}`);
            }
        }
    }
    const binaryNotices = new Map([
        ['bin/erden', 'erden-front'],
        ...engines.map((engine) => [engine.path, engine.tool]),
    ]);
    /** The notices sets that must carry a component: the npm set for a package, its binary's set for a crate. */
    function noticeSetsOf(item) {
        const sets = new Set();
        for (const contribution of item.contributions) {
            if (contribution.kind === 'bundled' || contribution.kind === 'verbatim') {
                sets.add('npm');
            } else if (contribution.binary !== null && contribution.binary !== undefined) {
                sets.add(binaryNotices.get(contribution.binary));
            }
        }
        return [...sets].sort(compareStrings);
    }
    function keptFrom(directory, provenanceFile, key, subject) {
        const provenance = JSON.parse(readFileSync(provenanceFile, 'utf8'))[key];
        return filesUnder(directory).map((name) => {
            const bytes = readFileSync(join(directory, name));
            if (provenance?.files?.[name]?.sha256 !== sha256(bytes)) {
                fail('component-unverified', subject, `the kept ${name} does not have its PROVENANCE.json SHA-256`);
            }
            return { name: `kept ${name}`, bytes };
        });
    }
    for (const item of components.values()) {
        const subject = `${item.ecosystem}:${item.name}@${item.version}`;
        // The license and notice files: from the verified published files, else the kept texts a policy names.
        let files = [];
        let textSource = 'the published package';
        if (item.ecosystem === 'npm' && item.published !== undefined) {
            item.declared = declaredOf(JSON.parse(item.published.get('package.json').toString('utf8')));
            files = [...item.published]
                .filter(([path]) => !path.includes('/') && LICENSE_NAMES.test(path))
                .sort(([a], [b]) => compareStrings(a, b))
                .map(([name, bytes]) => ({ name, bytes }));
            if (files.length === 0) {
                const fallback = Object.entries(releasePolicy.withoutLicenseFile ?? {}).find(([pattern]) =>
                    pattern.endsWith('*') ? item.name.startsWith(pattern.slice(0, -1)) : item.name === pattern,
                )?.[1];
                if (fallback?.keptText === `${item.name}@${item.version}`) {
                    textSource = 'kept texts (release/licenses/kept, PROVENANCE.json)';
                    files = keptFrom(
                        join(source, 'release/licenses/kept', fallback.keptText),
                        join(source, 'release/licenses/kept/PROVENANCE.json'),
                        fallback.keptText,
                        subject,
                    );
                } else if (fallback?.standardText !== undefined) {
                    textSource = `the standard ${fallback.standardText} text (release/licenses)`;
                    files = [
                        {
                            name: `standard ${fallback.standardText}`,
                            bytes: readFileSync(join(source, 'release/licenses', `${fallback.standardText}.txt`)),
                        },
                    ];
                }
            }
        } else if (item.ecosystem === 'cargo' && item.published !== undefined) {
            files = [...item.published]
                .filter(([path]) => isLicensePath(path))
                .sort(([a], [b]) => compareStrings(a, b))
                .map(([name, bytes]) => ({ name, bytes, topLevel: !name.includes('/') }));
        } else if (item.ecosystem === 'cargo' && item.git !== undefined) {
            // A git crate: its directory and up to four levels above it, as the notices generator reads them.
            const segments = item.git.crateDirectory === '' ? [] : item.git.crateDirectory.split('/');
            for (let depth = segments.length; depth >= Math.max(0, segments.length - 4); depth -= 1) {
                const prefix = depth === 0 ? '' : `${segments.slice(0, depth).join('/')}/`;
                for (const path of [...item.git.files.keys()].sort(compareStrings)) {
                    const inside = path.slice(prefix.length);
                    if (path.startsWith(prefix) && isLicensePath(inside)) {
                        files.push({ name: path, bytes: item.git.read(path), topLevel: !inside.includes('/') });
                    }
                }
            }
        }
        if (files.length === 0 && item.keptTexts !== undefined && existsSync(item.keptTexts)) {
            textSource = 'kept texts (qualification/licenses, PROVENANCE.json)';
            files = keptFrom(
                item.keptTexts,
                join(item.keptTexts, '..', 'PROVENANCE.json'),
                `${item.name}@${item.version}`,
                subject,
            );
        }
        if (item.keptFiles !== undefined) {
            textSource =
                item.ecosystem === 'upstream'
                    ? 'PORTED.json licenseFiles'
                    : "the vendored copy's kept texts (PROVENANCE.json)";
            files = item.keptFiles.map((text) => {
                const bytes = existsSync(text.path) ? readFileSync(text.path) : Buffer.alloc(0);
                if (sha256(bytes) !== text.sha256) {
                    fail('component-unverified', subject, `the kept ${text.name} does not have its recorded SHA-256`);
                }
                return { name: text.name, bytes };
            });
        }
        const kinds = [...new Set(item.contributions.map((contribution) => contribution.kind))].sort(compareStrings);
        const incorporated = kinds.some((kind) => ['linked', 'bundled', 'embedded', 'ported'].includes(kind));
        const use = incorporated ? 'incorporated' : 'redistributed';
        const data =
            item.ecosystem === 'npm' &&
            (item.bundledFiles ?? []).every((path) => extname(path) === '.json') &&
            (item.verbatimFiles ?? []).every(
                (path) =>
                    DATA_EXTENSIONS.includes(extname(path).toLowerCase()) || DATA_NAMES.test(path.split('/').at(-1)),
            );
        const identity = { ecosystem: item.ecosystem, name: item.name, version: item.version, checksum: item.checksum };
        const resolution = entryFor(policy, 'resolutions', identity);
        const declared = resolution?.problem === 'license-undeclared' ? resolution.license : item.declared;
        const texts = files.filter((file) => !isNoticeName(file.name));
        const detected = new Set(texts.flatMap((file) => detectLicenses(file.bytes.toString('utf8'), policy)));
        const verdict = judgeLicense(declared, policy, {
            hasText: (license) => detected.has(markerKey(license, policy)),
            use,
            ported: kinds.includes('ported'),
            data,
            copyleftException: (license) => entryFor(policy, 'copyleftExceptions', identity, license),
            staleException: (license) => staleEntryFor(policy, 'copyleftExceptions', identity, license),
            ccByOnCode: (license) => entryFor(policy, 'ccByOnCode', identity, license),
        });
        if (!verdict.ok) {
            fail(verdict.rule, subject, verdict.reasons.join('; '));
        }
        // The license texts (not NOTICE files) are cross-checked with the declared expression: the package's own
        // license files, at its top level, else those directly in its licenses/ directory. Deeper files and other
        // names there are the texts of material it includes (PurRDF keeps licenses/third-party/ and documentation
        // under CC-BY-4.0), which are shipped in the notices but are not its own license.
        const topLevel = texts.filter((file) => file.topLevel !== false);
        const own =
            topLevel.length > 0
                ? topLevel
                : texts.filter(
                      (file) => /^licen[cs]es\/[^/]+$/iu.test(file.name) && LICENSE_NAMES.test(file.name.split('/')[1]),
                  );
        if (verdict.ok && resolution?.problem !== 'license-contradiction') {
            if (files.length === 0) {
                fail('license-text-missing', subject, 'it has no license file, and no policy names a kept text');
            } else {
                const contradictions = contradictionProblems(
                    declared,
                    [],
                    textPairs(own.length > 0 ? own : texts),
                    policy,
                );
                const missing = contradictionProblems(declared, verdict.selected, textPairs(texts), policy).filter(
                    (problem) => problem.startsWith('no license file'),
                );
                for (const problem of new Set([...contradictions, ...missing])) {
                    fail('license-contradiction', subject, problem);
                }
            }
        }
        const required = files.map((file) => ({
            name: file.name,
            kind: isNoticeName(file.name) ? 'notice' : 'license',
            sha256: normalizedDigest(file.bytes),
        }));
        const notices = noticeSetsOf(item).map((name) => {
            const set = noticeSets.get(name) ?? { entries: new Set(), digests: new Set() };
            return {
                set: `THIRD-PARTY-NOTICES/${name}`,
                listed: set.entries.has(item.noticeKey ?? `${item.name} ${item.version}`),
                missing: required.filter((file) => !set.digests.has(file.sha256)),
            };
        });
        if (verdict.ok) {
            for (const notice of notices) {
                if (!notice.listed) {
                    fail('notice-license-missing', subject, `${notice.set} does not list it`);
                }
                for (const file of notice.missing) {
                    fail(
                        file.kind === 'notice' ? 'notice-file-missing' : 'notice-license-missing',
                        subject,
                        `${notice.set} lacks its ${file.name} (sha256:${file.sha256})`,
                    );
                }
            }
        }
        item.report = {
            ecosystem: item.ecosystem,
            name: item.name,
            version: item.version,
            checksum: item.checksum,
            verified: item.verified,
            contributions: item.contributions,
            use,
            data,
            license: {
                declared: declared ?? null,
                ...(resolution === undefined ? {} : { resolution: resolution.problem }),
                textSource,
                files: required,
                notices: notices.map((notice) => ({
                    set: notice.set,
                    listed: notice.listed,
                    missing: notice.missing.map((file) => file.name),
                })),
            },
            rule: verdict.ok
                ? {
                      result: 'allowed',
                      selected: verdict.selected,
                      classes: [
                          ...new Set(
                              verdict.selected.map((license) => licenseClass(license.split(' WITH ')[0], policy)),
                          ),
                      ].sort(compareStrings),
                      via: verdict.via,
                  }
                : { result: 'refused', rule: verdict.rule, reasons: verdict.reasons },
        };
    }

    // ---- Entries: complete, and pinned to what is resolved.
    for (const kind of ENTRY_LISTS) {
        for (const entry of policy[kind]) {
            const subject = `${kind} ${String(entry?.component)}`;
            for (const problem of entryProblems(kind, entry, policy)) {
                fail('entry-incomplete', subject, problem);
            }
            const at = String(entry?.component).lastIndexOf('@');
            const name = String(entry?.component).slice(0, at);
            const resolved = [...components.values()].filter(
                (item) => item.ecosystem === entry?.ecosystem && item.name === name,
            );
            const exact = resolved.some(
                (item) => `${item.name}@${item.version}` === entry.component && item.checksum === entry.checksum,
            );
            if (resolved.length > 0 && !exact) {
                fail(
                    'entry-stale',
                    subject,
                    `resolved ${resolved.map((item) => `${item.name}@${item.version} (${String(item.checksum)})`).join(', ')}, not ${String(entry.component)} (${String(entry.checksum)}): an approval never carries over to another version`,
                );
            }
        }
    }

    // ---- The report.
    const list = [...components.values()]
        .map((item) => item.report)
        .sort((a, b) =>
            compareStrings(`${a.ecosystem}:${a.name}@${a.version}`, `${b.ecosystem}:${b.name}@${b.version}`),
        );
    const summary = {};
    for (const item of list) {
        const classes = item.rule.result === 'allowed' ? item.rule.classes.join('+') : 'refused';
        const key = `${classes}/${item.use}`;
        summary[key] = (summary[key] ?? 0) + 1;
    }
    const unique = new Map(
        failures.map((failure) => [`${failure.rule}\n${failure.subject}\n${failure.reason}`, failure]),
    );
    const sortedFailures = [...unique.keys()].sort(compareStrings).map((key) => unique.get(key));
    const lockfiles = { 'pnpm-lock.yaml': sha256(readFileSync(join(source, 'pnpm-lock.yaml'))) };
    for (const binary of binaries) {
        lockfiles[`${binary.workspace}/Cargo.lock`] = sha256(Buffer.from(cargoLockText(binary.workspace)));
    }
    return {
        schema: REPORT_SCHEMA,
        verdict: sortedFailures.length === 0 ? 'pass' : 'fail',
        artifact: { platform: facts.platform, files: treeFiles.length },
        inputs: {
            policy: sha256(Buffer.from(canonicalJson(policy))),
            lockfiles,
            portedJson: ported === null ? null : sha256(Buffer.from(canonicalJson(ported))),
            bundle: facts.bundle.sha256,
        },
        summary,
        failures: sortedFailures,
        components: list,
        binaries: binaries.map(({ path, workspace, target, crates: count, procMacroCrates }) => ({
            path,
            workspace,
            target,
            crates: count,
            procMacroCrates,
        })),
        closure: treeFiles.map((path) => ({ path, attribution: attribution.get(path) ?? null })),
        awaitingClassification: [
            ...policy.classes.alternativeOnly.identifiers.map((identifier) => ({
                identifier,
                kind: 'license',
                allowed: 'only as an unselected alternative',
            })),
            ...policy.allowedExceptions.identifiers.map((identifier) => ({
                identifier,
                kind: 'exception',
                allowed: 'selectable',
            })),
        ],
        stage2: { unattributedByDesign: STAGE_2 },
    };
}

/** The rules a report's failures break, sorted and unique. */
export function brokenRules(report) {
    return [...new Set(report.failures.map((failure) => failure.rule))].sort(compareStrings);
}

function main() {
    const { values } = parseArgs({
        options: {
            tree: { type: 'string' },
            facts: { type: 'string' },
            source: { type: 'string', default: resolve(import.meta.dirname, '..', '..') },
            store: { type: 'string' },
            out: { type: 'string' },
        },
    });
    if (values.tree === undefined || values.facts === undefined) {
        throw new Error(
            'Usage: evaluate.mjs --tree <dir> --facts <dir> [--source <repository>] [--store <pnpm store>] [--out <report>]',
        );
    }
    const report = evaluate({ source: values.source, tree: values.tree, facts: values.facts, store: values.store });
    const text = canonicalJson(report);
    if (values.out === undefined) {
        process.stdout.write(text);
    } else {
        writeFileSync(values.out, text);
    }
    for (const failure of report.failures) {
        process.stderr.write(`${failure.rule}: ${failure.subject}: ${failure.reason}\n`);
    }
    process.stderr.write(`third-party IP: ${report.verdict} (${JSON.stringify(report.summary)})\n`);
    process.exitCode = report.verdict === 'pass' ? 0 : 1;
}

if (import.meta.main) {
    main();
}
