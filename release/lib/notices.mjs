// The CLI archive's third-party notices, generated from the deployed tree: every installed package's name, version,
// declared license and license files, under the same policy code as the reasoner's (license-policy.mjs). An unknown,
// denied or unlicensed package fails the build, and so does one with no license file unless the policy names it
// (`withoutLicenseFile`) with the file that covers it. License files are copied byte for byte and named by their SHA-256
// digest, as in the engines' notices. A package under a content-only license (the policy's `content` set, such as
// CC-BY-4.0) passes only if it is data-only (`dataOnlyProblems`).
import { createHash } from 'node:crypto';
import { cpSync, existsSync, lstatSync, mkdirSync, readFileSync, readdirSync, writeFileSync } from 'node:fs';
import nodePath, { extname, isAbsolute, join, relative } from 'node:path';
import { isDeepStrictEqual } from 'node:util';

import { selectLicenses } from '../../reasoner/qualification/license-policy.mjs';

const LICENSE_FILE = /^(?:licen[cs]e|copying|unlicense)(?:[-._].*)?$/iu;
const LICENSES = join(import.meta.dirname, '..', 'licenses');
const KEPT = join(LICENSES, 'kept');

/** The extensions of the files a data-only package may ship: data and text, never code. */
export const DATA_FILE_EXTENSIONS = Object.freeze(['.csv', '.json', '.markdown', '.md', '.tsv', '.txt']);
/** Files with no extension a data-only package may ship: its license, notice and documentation. */
const DATA_FILE_NAMES = /^(?:licen[cs]e|copying|unlicense|notice|readme|authors|changelog|history)$/iu;
/**
 * The package.json fields a data-only package may have: descriptive fields npm and Node.js do not act on as code, and
 * `main` and `exports` when they name only data files. Any other field (`scripts`, `bin`, `directories`, `imports`,
 * `gypfile`, `binary`, `type`, `module`, `browser`, `dependencies`, ...) makes the package not data-only.
 */
export const DATA_ONLY_PACKAGE_FIELDS = Object.freeze([
    'author',
    'bugs',
    'contributors',
    'description',
    'exports',
    'files',
    'funding',
    'homepage',
    'keywords',
    'license',
    'licenses',
    'main',
    'maintainers',
    'name',
    'repository',
    'version',
]);
const ENTRY_FIELDS = ['main', 'module', 'browser', 'exports', 'imports'];
/** The leading bytes of executable formats, refused in a data file whatever its name. */
const EXECUTABLE_MAGIC = [
    ['WebAssembly', [0x00, 0x61, 0x73, 0x6d]],
    ['ELF', [0x7f, 0x45, 0x4c, 0x46]],
    ['Mach-O', [0xfe, 0xed, 0xfa, 0xce]],
    ['Mach-O', [0xfe, 0xed, 0xfa, 0xcf]],
    ['Mach-O', [0xce, 0xfa, 0xed, 0xfe]],
    ['Mach-O', [0xcf, 0xfa, 0xed, 0xfe]],
    ['Mach-O universal', [0xca, 0xfe, 0xba, 0xbe]],
    ['PE', [0x4d, 0x5a]],
    ['script (#!)', [0x23, 0x21]],
];
const utf8 = new TextDecoder('utf-8', { fatal: true });

/** Every string an entry-point field holds, nested in objects and arrays (`exports` conditions) included. */
function entryTargets(value) {
    if (typeof value === 'string') {
        return [value];
    }
    if (Array.isArray(value)) {
        return value.flatMap(entryTargets);
    }
    if (value !== null && typeof value === 'object') {
        return Object.values(value).flatMap(entryTargets);
    }
    return [];
}

/**
 * Why the entry point `target` of the package at `directory` could load code, or undefined when it names a .json file
 * in the package that parses as JSON (the only file Node.js loads as data: any other extension, an extensionless name
 * or a directory, through its index, is loaded as code).
 */
function entryProblem(directory, target) {
    // Case-sensitive on purpose: Node.js picks the loader by the exact extension, so index.JSON loads as JavaScript.
    if (extname(target) !== '.json' || target.includes('*')) {
        return 'which is not a .json file';
    }
    const path = join(directory, target);
    const inside = relative(directory, path);
    // On Windows, a path on another drive comes back absolute rather than starting with '..'.
    if (inside.startsWith('..') || isAbsolute(inside) || !existsSync(path) || !lstatSync(path).isFile()) {
        return 'which is not a file in the package';
    }
    try {
        JSON.parse(readFileSync(path, 'utf8'));
    } catch {
        return 'which is not JSON';
    }
    return undefined;
}

/** Why the bytes of the data file `name` are not data: executable magic, not UTF-8, a NUL byte, or JSON that does not parse. */
function dataContentProblem(name, bytes) {
    const magic = EXECUTABLE_MAGIC.find(([, prefix]) => prefix.every((byte, index) => bytes[index] === byte));
    if (magic !== undefined) {
        return `it ships ${name}, which is ${magic[0]} code`;
    }
    let text;
    try {
        text = utf8.decode(bytes);
    } catch {
        return `it ships ${name}, which is not UTF-8 text`;
    }
    if (text.includes('\0')) {
        return `it ships ${name}, which holds a NUL byte`;
    }
    if (extname(name).toLowerCase() === '.json') {
        try {
            JSON.parse(text);
        } catch {
            return `it ships ${name}, which is not JSON`;
        }
    }
    return undefined;
}

/** The path of `child` relative to the package at `directory`, `/`-separated whatever the platform's separator. */
export function packagePath(directory, child, paths = nodePath) {
    return paths.relative(directory, child).split(paths.sep).join('/');
}

/**
 * Why the package at `directory` (with `manifest`, its package.json) is not data-only, or nothing when it is. A
 * data-only package ships only regular, non-executable files whose extension is one of `DATA_FILE_EXTENSIONS` (or that
 * have no extension and are named like a license, notice or readme), each valid UTF-8 text with no NUL byte and no
 * executable magic, each .json parsing as JSON; no `node_modules` directory anywhere in it; and a package.json with
 * only `DATA_ONLY_PACKAGE_FIELDS`, whose `main` and `exports` name only data files. `policy.dataOnlyScripts` may name,
 * for one `name@version`, the exact `scripts` it ships that npm never runs for an installed dependency. Every name it
 * reports is package-relative and `/`-separated on every platform (`paths` is the path module, replaceable in tests).
 */
export function dataOnlyProblems(directory, manifest, policy = {}, paths = nodePath, list = readdirSync) {
    const problems = [];
    // Two rules for case. Names the file system resolves (package.json, node_modules, .bin, license files) compare
    // without case, because Windows and macOS file systems ignore it: PACKAGE.JSON is package.json there. Extensions
    // Node.js's loader dispatches on (.json) compare exactly, because the loader does not ignore case: a.JSON loads
    // as JavaScript, so a data-only package may not ship one. Extensions only this walk reads (.md, .txt, ...)
    // compare without case.
    function visit(path) {
        const entries = list(path, { withFileTypes: true }).sort((a, b) => (a.name < b.name ? -1 : 1));
        // Names that differ only by case are one name on Windows and macOS: the first is checked, the others refused.
        const byCase = new Map();
        const unique = [];
        for (const entry of entries) {
            const folded = entry.name.toLowerCase();
            const other = byCase.get(folded);
            if (other === undefined) {
                byCase.set(folded, entry.name);
                unique.push(entry);
            } else {
                const names = [other, entry.name].map((item) => packagePath(directory, join(path, item), paths));
                problems.push(`it ships ${names.join(' and ')}, whose names differ only by case`);
            }
        }
        for (const entry of unique) {
            const child = join(path, entry.name);
            const name = packagePath(directory, child, paths);
            const folded = entry.name.toLowerCase();
            if (entry.isDirectory()) {
                if (folded === 'node_modules') {
                    problems.push(`it has a node_modules directory, ${name}`);
                } else if (folded === '.bin') {
                    problems.push(`it has a .bin directory, ${name}`);
                } else {
                    visit(child);
                }
            } else if (!entry.isFile()) {
                problems.push(`it ships ${name}, which is not a regular file`);
            } else if (
                !DATA_FILE_EXTENSIONS.includes(extname(entry.name).toLowerCase()) &&
                !(extname(entry.name) === '' && DATA_FILE_NAMES.test(entry.name))
            ) {
                problems.push(`it ships ${name}, which is not a data file`);
            } else if (extname(entry.name).toLowerCase() === '.json' && extname(entry.name) !== '.json') {
                problems.push(
                    `it ships ${name}, whose .json extension is not lowercase (Node.js loads it as JavaScript)`,
                );
            } else if ((lstatSync(child).mode & 0o111) !== 0) {
                problems.push(`it ships ${name} as an executable`);
            } else {
                const problem = dataContentProblem(name, readFileSync(child));
                if (problem !== undefined) {
                    problems.push(problem);
                } else if (folded === 'package.json' && path !== directory) {
                    // Node.js reads a nested package.json for the entry points of its directory.
                    problems.push(`it ships ${name}, a nested package.json`);
                }
            }
        }
    }
    visit(directory);
    const scripts = policy.dataOnlyScripts?.[`${String(manifest.name)}@${String(manifest.version)}`]?.scripts;
    for (const field of Object.keys(manifest).sort()) {
        if (field === 'scripts' && scripts !== undefined && isDeepStrictEqual(manifest.scripts, scripts)) {
            continue;
        }
        if (!DATA_ONLY_PACKAGE_FIELDS.includes(field)) {
            problems.push(`its package.json has ${field}, which a data-only package may not have`);
        }
    }
    for (const field of ENTRY_FIELDS) {
        for (const target of entryTargets(manifest[field])) {
            const problem = entryProblem(directory, target);
            if (problem !== undefined) {
                problems.push(`its package.json ${field} names ${target}, ${problem}`);
            }
        }
    }
    return problems;
}

/**
 * The kept license texts of `component` (`release/licenses/kept/<name>@<version>/`), each checked against the SHA-256
 * that `release/licenses/kept/PROVENANCE.json` records with its source URL, both ways: every listed file is kept and
 * every kept file is listed.
 */
export function keptLicenseFiles(component, kept = KEPT) {
    const provenance = JSON.parse(readFileSync(join(kept, 'PROVENANCE.json'), 'utf8'))[component];
    if (provenance === undefined) {
        throw new Error(`No kept license texts for ${component} in licenses/kept/PROVENANCE.json`);
    }
    const directory = join(kept, component);
    const present = existsSync(directory) ? readdirSync(directory).sort() : [];
    const listed = Object.keys(provenance.files).sort();
    if (present.join('\n') !== listed.join('\n')) {
        throw new Error(`The kept license texts of ${component} are not the ones licenses/kept/PROVENANCE.json lists`);
    }
    return listed.map((file) => {
        const path = join(directory, file);
        if (sha256(readFileSync(path)) !== provenance.files[file].sha256) {
            throw new Error(`licenses/kept/${component}/${file} does not have its recorded SHA-256`);
        }
        return { name: `kept ${file} from ${provenance.files[file].url}`, path };
    });
}

function sha256(bytes) {
    return createHash('sha256').update(bytes).digest('hex');
}

/** The declared license expression of a manifest: `license`, or the legacy `{ type }` and `licenses` forms. */
export function declaredLicense(manifest) {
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

/**
 * Every package directory installed under `nodeModules`, sorted by path: those under a package's own `node_modules`,
 * and those under a `node_modules` directory anywhere else inside a package (`assets/node_modules/helper`), so no
 * installed package escapes the license check. A directory in a `node_modules` that is neither a scope nor a package
 * (no package.json) is refused, since its files would belong to no package.
 */
export function installedPackages(nodeModules) {
    const found = [];
    function visit(directory) {
        if (!existsSync(directory)) {
            return;
        }
        for (const entry of readdirSync(directory, { withFileTypes: true })) {
            if (!entry.isDirectory() || entry.name.startsWith('.')) {
                continue;
            }
            const path = join(directory, entry.name);
            if (entry.name.startsWith('@')) {
                visit(path);
            } else if (readdirSync(path).some((name) => name.toLowerCase() === 'package.json')) {
                found.push(path);
                nested(path);
            } else {
                throw new Error(`${path} is in a node_modules directory but is not a package (it has no package.json)`);
            }
        }
    }
    // Windows and macOS file systems ignore case, so Node_Modules is a node_modules directory there.
    function nested(directory) {
        for (const entry of readdirSync(directory, { withFileTypes: true })) {
            if (!entry.isDirectory()) {
                continue;
            }
            const path = join(directory, entry.name);
            if (entry.name.toLowerCase() === 'node_modules') {
                visit(path);
            } else {
                nested(path);
            }
        }
    }
    visit(nodeModules);
    return found.sort();
}

function exceptionOf(name, policy) {
    const entries = Object.entries(policy.withoutLicenseFile ?? {});
    return entries.find(([pattern]) =>
        pattern.endsWith('*') ? name.startsWith(pattern.slice(0, -1)) : name === pattern,
    )?.[1];
}

/**
 * A package's license files, or, for a package the policy names as shipping none, the license file of the package it
 * is part of, its kept texts (`release/licenses/kept/<name>@<version>/`, with their sources in PROVENANCE.json), or the
 * committed standard text of its selected license (`release/licenses/<identifier>.txt`).
 */
function licenseFiles(directory, manifest, nodeModules, policy, component) {
    const name = manifest.name;
    const own = readdirSync(directory)
        .filter((file) => LICENSE_FILE.test(file))
        .sort()
        .map((file) => ({ name: file, path: join(directory, file) }));
    if (own.length > 0) {
        return own;
    }
    const exception = exceptionOf(name, policy);
    if (exception?.licenseFileOf !== undefined) {
        const owner = join(nodeModules, ...exception.licenseFileOf.split('/'));
        const files = existsSync(owner)
            ? readdirSync(owner)
                  .filter((file) => LICENSE_FILE.test(file))
                  .sort()
            : [];
        if (files.length === 0) {
            throw new Error(`No license file in ${component} or in ${exception.licenseFileOf}`);
        }
        return files.map((file) => ({ name: `${exception.licenseFileOf}/${file}`, path: join(owner, file) }));
    }
    if (exception?.keptText !== undefined) {
        const installed = `${name}@${String(manifest.version)}`;
        if (exception.keptText !== installed) {
            throw new Error(`The kept license texts are for ${exception.keptText}, and ${installed} is installed`);
        }
        return keptLicenseFiles(installed);
    }
    if (exception?.standardText !== undefined) {
        return [
            { name: `standard ${exception.standardText} text`, path: join(LICENSES, `${exception.standardText}.txt`) },
        ];
    }
    throw new Error(`No license file in ${component}`);
}

/**
 * Writes `<out>/npm/THIRD-PARTY-NOTICES.md` and its `licenses/` for every package in `nodeModules` except the
 * workspace's own (`ownScope`, covered by the archive's LICENSE and NOTICE). Returns the package count.
 */
export function writeNpmNotices(nodeModules, out, policy, ownScope = '@erden/') {
    const licenses = join(out, 'npm', 'licenses');
    mkdirSync(licenses, { recursive: true });
    const seen = new Map();
    for (const directory of installedPackages(nodeModules)) {
        const manifest = JSON.parse(readFileSync(join(directory, 'package.json'), 'utf8'));
        if (typeof manifest.name !== 'string' || manifest.name.startsWith(ownScope)) {
            continue;
        }
        const component = `${manifest.name} ${String(manifest.version)}`;
        // Every copy is checked; only the notice is written once per name and version.
        const declared = declaredLicense(manifest);
        const selected = selectLicenses(declared, policy, component, {
            codeIn: () => dataOnlyProblems(directory, manifest, policy),
        });
        const files = licenseFiles(directory, manifest, nodeModules, policy, component).map(({ name, path }) => {
            const bytes = readFileSync(path);
            return { name, bytes, digest: sha256(bytes) };
        });
        const terms = JSON.stringify({ declared, files: files.map(({ name, digest }) => [name, digest]) });
        const first = seen.get(component);
        if (first !== undefined) {
            if (first.terms !== terms) {
                throw new Error(
                    `Copies of ${component} differ in their declared license or license files: ${first.directory} and ${directory}`,
                );
            }
            continue;
        }
        const references = files.map(({ name, bytes, digest }) => {
            writeFileSync(join(licenses, `${digest}.txt`), bytes);
            return `licenses/${digest}.txt (${name}, sha256:${digest})`;
        });
        seen.set(component, {
            directory,
            terms,
            line: `- ${component}: declared \`${declared}\`; selected \`${selected.join(', ')}\`; ${references.join(', ')}`,
        });
    }
    const lines = [
        '# Third-party notices: npm packages',
        '',
        "Generated from the CLI's deployed dependency tree. The policy rejects unknown, denied or unlicensed packages and packages with no license file. Each license file is copied byte for byte and named by its SHA-256 digest.",
        '',
        ...[...seen.keys()].sort().map((key) => `${seen.get(key).line}\n`),
    ];
    writeFileSync(join(out, 'npm', 'THIRD-PARTY-NOTICES.md'), `${lines.join('\n').trimEnd()}\n`);
    return seen.size;
}

/**
 * What is wrong with the notices under `root` (an archive's THIRD-PARTY-NOTICES/): every `THIRD-PARTY-NOTICES.md` in
 * it must have each `licenses/<sha256>.txt` it names beside it, with bytes of that digest. Empty when every text is
 * there. The archive build and the npm packages refuse otherwise, so no release ships a notice without its text.
 */
export function noticeTextProblems(root) {
    if (!existsSync(root)) {
        return [`${root} is missing`];
    }
    const problems = [];
    const notices = readdirSync(root, { recursive: true, encoding: 'utf8' })
        .map((path) => path.replaceAll('\\', '/'))
        .filter((path) => path === 'THIRD-PARTY-NOTICES.md' || path.endsWith('/THIRD-PARTY-NOTICES.md'))
        .sort();
    for (const file of notices) {
        const directory = nodePath.posix.dirname(file);
        const named = new Set(
            [...readFileSync(join(root, file), 'utf8').matchAll(/licenses\/([0-9a-f]{64})\.txt/gu)].map(
                (match) => match[1],
            ),
        );
        for (const digest of [...named].sort()) {
            const path = join(root, directory, 'licenses', `${digest}.txt`);
            if (!existsSync(path)) {
                problems.push(`${file} names licenses/${digest}.txt, which is not beside it`);
            } else if (sha256(readFileSync(path)) !== digest) {
                problems.push(`${file} names licenses/${digest}.txt, whose bytes have another digest`);
            }
        }
    }
    return problems;
}

/** Throws, naming every problem, unless the notices under `root` carry each license text they name. */
export function assertNoticeTexts(root, what) {
    const problems = noticeTextProblems(root);
    if (problems.length > 0) {
        throw new Error(
            `${what} has notices that name license texts it does not carry; regenerate the notices that name them:\n` +
                problems.map((problem) => `  ${problem}`).join('\n'),
        );
    }
}

/** Copies an engine's committed notices (its THIRD-PARTY-NOTICES.md and the licenses/ it names) to `<out>/<name>/`. */
export function copyEngineNotices(qualification, out, name) {
    const destination = join(out, name);
    mkdirSync(destination, { recursive: true });
    cpSync(join(qualification, 'THIRD-PARTY-NOTICES.md'), join(destination, 'THIRD-PARTY-NOTICES.md'));
    cpSync(join(qualification, 'licenses'), join(destination, 'licenses'), { recursive: true });
}
