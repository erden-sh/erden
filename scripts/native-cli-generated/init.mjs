// native-cli/src/generated/init.rs: what `erden init` writes and prints, as samples of the CLI's own init service
// (packages/project/src/init) for the front's tests, and the texts the front renders a new project from.
import { createHash } from 'node:crypto';
import {
    chmodSync,
    lstatSync,
    mkdirSync,
    mkdtempSync,
    openSync,
    closeSync,
    readFileSync,
    readlinkSync,
    readdirSync,
    renameSync,
    rmSync,
    symlinkSync,
    writeFileSync,
    writeSync,
    constants,
    promises,
} from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';

/** The init options of the samples, each run in every manifest format. */
const SAMPLES = Object.freeze([
    {},
    { canonicalIri: 'https://Example.ORG/onto/core', alias: '@acme-co/core-2' },
    { canonicalIri: 'http://example.org/vocab/', alias: '@a/b' },
    { canonicalIri: 'https://example.org/onto#', alias: '@example/hash' },
    {
        canonicalIri: 'https://example.org/onto/core',
        alias: '@example/prefixes',
        ownedIriPrefixes: ['https://example.org/onto/core#', 'http://a.example/x/', 'https://example.org/Z/'],
    },
    // Placeholders of the front's ontology template inside the values, which stay as they are.
    {
        canonicalIri: 'https://example.org/core',
        alias: '@example/literal',
        ownedIriPrefixes: ['https://example.org/@@CANONICAL_IRI@@#'],
    },
    { canonicalIri: 'https://example.org/@@OWNED_PREFIX@@/x', alias: '@example/literal-iri' },
]);

/**
 * The init commit transaction under faults, for the front's transaction (native-cli/src/commands/init/transaction.rs):
 * the CLI's own `makeNodeInitProjectFileSystemPort` commits a new project into a scratch parent, with fixed tokens,
 * and before one file operation of the transaction (the nth call of one operation) either that operation fails with
 * EIO or the scratch tree is tampered with. Each outcome is recorded: the error's code, message and causes as
 * `causesBelow` reports them, and the tree left behind (null where a directory was swapped, since the CLI then works
 * through the swapped path and the front through its own handle).
 */
const TEMP_TOKEN = 'aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa';
const OWNERSHIP_TOKEN = 'bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb';
const TARGET = 'proj';
const STAGING = `.${TARGET}.erden-init-${TEMP_TOKEN}`;
const ACTIONS = Object.freeze(['fail', 'overwrite', 'extra', 'chmod', 'swap-target', 'link-staging']);
const SWAPS = new Set(['swap-target', 'link-staging']);

function isDirectory(path) {
    try {
        return lstatSync(path).isDirectory();
    } catch {
        return false;
    }
}

/** The regular files directly in the staging directory and the target, where each is a directory. */
function ownedFiles(parent) {
    const files = [];
    for (const name of [STAGING, TARGET]) {
        const directory = join(parent, name);
        if (isDirectory(directory)) {
            for (const entry of readdirSync(directory).sort()) {
                if (lstatSync(join(directory, entry)).isFile()) {
                    files.push(join(directory, entry));
                }
            }
        }
    }
    return files;
}

/** The tampering of one action, the same in the front's test. */
function tamper(action, parent) {
    if (action === 'overwrite') {
        for (const file of ownedFiles(parent)) {
            const fd = openSync(file, constants.O_WRONLY | constants.O_TRUNC);
            writeSync(fd, 'tampered\n');
            closeSync(fd);
        }
    } else if (action === 'extra') {
        for (const name of [TARGET, STAGING]) {
            if (isDirectory(join(parent, name))) {
                writeFileSync(join(parent, name, 'extra'), 'x');
                return;
            }
        }
    } else if (action === 'chmod') {
        for (const file of ownedFiles(parent)) {
            chmodSync(file, 0o640);
        }
    } else if (action === 'swap-target') {
        if (isDirectory(join(parent, TARGET))) {
            renameSync(join(parent, TARGET), join(parent, 'moved-target'));
            mkdirSync(join(parent, TARGET));
            chmodSync(join(parent, TARGET), 0o755);
        }
    } else if (action === 'link-staging') {
        if (isDirectory(join(parent, STAGING))) {
            renameSync(join(parent, STAGING), join(parent, 'moved-staging'));
            symlinkSync('moved-staging', join(parent, STAGING));
        }
    }
}

/** Every entry under `parent`, not following links: path, kind, mode and content digest or link target. */
function treeOf(parent) {
    const lines = [];
    function walk(directory, prefix) {
        for (const name of readdirSync(directory).sort()) {
            const path = join(directory, name);
            const stat = lstatSync(path);
            const mode = (stat.mode & 0o7777).toString(8).padStart(4, '0');
            const relative = `${prefix}${name}`;
            if (stat.isSymbolicLink()) {
                lines.push(`${relative} link ${readlinkSync(path)}`);
            } else if (stat.isDirectory()) {
                lines.push(`${relative} dir ${mode}`);
                walk(path, `${relative}/`);
            } else {
                const digest = createHash('sha256').update(readFileSync(path)).digest('hex');
                lines.push(`${relative} file ${mode} ${digest}`);
            }
        }
    }
    walk(parent, '');
    return lines;
}

async function transactionCases({ project, recovery, Effect, files }) {
    const previous = process.umask(0o022);
    const scratch = mkdtempSync(join(tmpdir(), 'erden-init-transaction-'));
    try {
        async function run(fault) {
            const parent = join(scratch, 'parent');
            rmSync(parent, { recursive: true, force: true });
            mkdirSync(parent, { mode: 0o755 });
            const trace = [];
            const counts = new Map();
            let counting = false;
            function wrap(name, operation) {
                return async (...args) => {
                    if (counting) {
                        const nth = (counts.get(name) ?? 0) + 1;
                        counts.set(name, nth);
                        trace.push(name);
                        if (fault !== undefined && fault.op === name && fault.nth === nth) {
                            if (fault.action === 'fail') {
                                throw Object.assign(new Error(`EIO: i/o error, ${name} '${String(args[0])}'`), {
                                    code: 'EIO',
                                    errno: -5,
                                    syscall: name,
                                    path: String(args[0]),
                                });
                            }
                            tamper(fault.action, parent);
                        }
                    }
                    return operation(...args);
                };
            }
            const operations = {
                lstat: wrap('lstat', promises.lstat),
                mkdir: wrap('mkdir', promises.mkdir),
                writeFile: wrap('writeFile', promises.writeFile),
                chmod: wrap('chmod', promises.chmod),
                readFile: wrap('readFile', promises.readFile),
                rename: wrap('rename', promises.rename),
                readdir: wrap('readdir', promises.readdir),
                rm: wrap('rm', promises.rm),
                rmdir: wrap('rmdir', promises.rmdir),
                realpath: wrap('realpath', promises.realpath),
                // The transaction starts with its tokens: only its operations are counted.
                tempToken: () => {
                    counting = true;
                    return TEMP_TOKEN;
                },
                ownershipToken: () => OWNERSHIP_TOKEN,
            };
            const port = project.makeNodeInitProjectFileSystemPort(operations);
            const outcome = await Effect.runPromise(Effect.result(port.commit(join(parent, TARGET), files)));
            const error = outcome._tag === 'Failure' ? outcome.failure : undefined;
            return {
                trace,
                code: error?.code ?? '',
                message: error?.message ?? '',
                causes: error === undefined ? [] : recovery.causesBelow(error),
                tree: treeOf(parent),
            };
        }
        const success = await run(undefined);
        if (success.code !== '') {
            throw new Error(`the init transaction failed without a fault: ${success.code}`);
        }
        const cases = [];
        const seen = new Map();
        for (const op of success.trace) {
            const nth = (seen.get(op) ?? 0) + 1;
            seen.set(op, nth);
            for (const action of ACTIONS) {
                const outcome = await run({ op, nth, action });
                cases.push({ op, nth, action, ...outcome, tree: SWAPS.has(action) ? null : outcome.tree });
            }
        }
        return { trace: success.trace, tree: success.tree, cases };
    } finally {
        rmSync(scratch, { recursive: true, force: true });
        process.umask(previous);
    }
}
const FORMATS = Object.freeze(['json', 'jsonc', 'yml', 'yaml', 'toml']);

/** The CLI's init transaction is captured on the real file system with POSIX faults (modes, links, renames over
 * directories), which Windows does not reproduce; the front writes projects only on Unix. */
export const CAPTURE_PLATFORM = 'posix';
export const OUTPUTS = Object.freeze(['native-cli/src/generated/init.rs']);

export async function render({ repository, load, rustRaw, HEADER }) {
    // The formats `initCommand` accepts (apps/cli/src/main.ts, not exported).
    const formats = /^const FORMATS = new Set<ManifestSerializationFormat>\(\[([^\]]*)\]\);$/mu.exec(
        readFileSync(join(repository, 'apps/cli/src/main.ts'), 'utf8'),
    )?.[1];
    if (formats === undefined) {
        throw new Error('initCommand no longer lists its formats as the front reads them');
    }
    const initFormats = formats.split(',').map((format) => /^\s*'([a-z]+)'\s*$/u.exec(format)?.[1]);
    if (initFormats.some((format) => format === undefined) || initFormats.join() !== FORMATS.join()) {
        throw new Error(`initCommand's formats are not the samples': ${formats}`);
    }
    const project = await load('packages/project/dist/index.js');
    const contracts = await load('packages/contracts/dist/index.js');
    const reasoner = await load('reasoner/distribution/src/index.js');
    const { Effect } = await load('packages/project/node_modules/effect/dist/index.js');
    const recovery = await load('apps/cli/dist/recovery.js');
    // The toolchain the lock names, as lock.mjs takes it (projectCurrentToolchain of the pinned reasoner).
    const toolchain = contracts.decodeLockToolchain({
        validator: {
            version: contracts.ERDEN_VALIDATOR_PROFILE_VERSION,
            sha256: contracts.ERDEN_VALIDATOR_PROFILE_SHA256,
        },
        reasoner: {
            version: reasoner.REASONER_TOOL.version,
            sha256: reasoner.REASONER_TOOL.calculusDigest.slice('sha256:'.length),
        },
    });
    async function init(options) {
        let written;
        const service = project.makeInitProjectService(
            project.makeManifestService(),
            {
                commit: (_target, files) => {
                    written = files;
                    return Effect.void;
                },
            },
            { inspect: () => Effect.succeed(toolchain) },
        );
        const report = await Effect.runPromise(
            service.init({ targetDirectory: 'sample', from: '/var/empty', ...options }),
        );
        function text(bytes) {
            return new TextDecoder().decode(bytes);
        }
        return {
            files: written.map((file) => ({ path: file.path, text: text(file.bytes) })),
            text: project.renderInitProjectReport(report),
            json: project.encodeInitProjectReport(report),
        };
    }
    // The texts of a new project: its title and description, the registry it names, and the ontology, with the IRI
    // and owned prefix as placeholders.
    const defaults = await init({});
    const manifest = JSON.parse(defaults.files.find((file) => file.path === 'erden.config.json').text);
    const ontology = defaults.files.find((file) => file.path === 'ontology.ttl').text;
    const prefix = `${project.DEFAULT_INIT_CANONICAL_IRI}#`;
    const template = ontology
        .replaceAll(`<${prefix}>`, '<@@OWNED_PREFIX@@>')
        .replaceAll(`<${project.DEFAULT_INIT_CANONICAL_IRI}>`, '<@@CANONICAL_IRI@@>');
    if (template.includes(project.DEFAULT_INIT_CANONICAL_IRI) || manifest.ownedIriPrefixes[0] !== prefix) {
        throw new Error('the init ontology no longer has the shape the front renders');
    }
    function strings(values) {
        return `&[${values.map((value) => rustRaw(value)).join(', ')}]`;
    }
    const samples = [];
    for (const options of SAMPLES) {
        for (const format of FORMATS) {
            const sample = await init({ ...options, format });
            samples.push(`    InitSample {
        format: ${rustRaw(format)},
        canonical_iri: ${options.canonicalIri === undefined ? 'None' : `Some(${rustRaw(options.canonicalIri)})`},
        alias: ${options.alias === undefined ? 'None' : `Some(${rustRaw(options.alias)})`},
        owned_iri_prefixes: ${strings(options.ownedIriPrefixes ?? [])},
        files: &[${sample.files.map((file) => `(${rustRaw(file.path)}, ${rustRaw(file.text)})`).join(', ')}],
        text: ${rustRaw(sample.text)},
        json: ${rustRaw(sample.json)},
    },`);
        }
    }
    const transactionFiles = (await init({ format: 'json' })).files;
    const transaction = await transactionCases({
        project,
        recovery,
        Effect,
        files: transactionFiles.map((file) => ({ path: file.path, bytes: new TextEncoder().encode(file.text) })),
    });
    function lines(values) {
        return `&[\n${values.map((value) => `            ${rustRaw(value)},`).join('\n')}\n        ]`;
    }
    const transactionCaseText = transaction.cases
        .map(
            (item) => `    TransactionCase {
        op: ${rustRaw(item.op)},
        nth: ${String(item.nth)},
        action: ${rustRaw(item.action)},
        code: ${rustRaw(item.code)},
        message: ${rustRaw(item.message)},
        causes: &[${item.causes.map((cause) => `(${rustRaw(cause.code)}, ${rustRaw(cause.message)})`).join(', ')}],
        tree: ${item.tree === null ? 'None' : `Some(${lines(item.tree)})`},
    },`,
        )
        .join('\n');
    return {
        'native-cli/src/generated/init.rs': `${HEADER}
//! The project \`erden init\` writes.

/// \`DEFAULT_INIT_CANONICAL_IRI\` and \`DEFAULT_INIT_ALIAS\` of packages/project/src/init/operation.ts.
pub const DEFAULT_CANONICAL_IRI: &str = ${rustRaw(project.DEFAULT_INIT_CANONICAL_IRI)};
pub const DEFAULT_ALIAS: &str = ${rustRaw(project.DEFAULT_INIT_ALIAS)};

/// The formats \`initCommand\` accepts for \`--format\`.
pub const FORMATS: &[&str] = &[${initFormats.map((format) => rustRaw(format)).join(', ')}];

/// \`INIT_REPORT_VERSION\`: the \`schema\` of the JSON report.
pub const REPORT_SCHEMA: &str = ${rustRaw(project.INIT_REPORT_VERSION)};

/// The manifest's \`$schema\` (json and jsonc), and the title, description and registry of a new project's manifest.
pub const SCHEMA_URL: &str = ${rustRaw(manifest.$schema)};
pub const TITLE: &str = ${rustRaw(manifest.title)};
pub const DESCRIPTION: &str = ${rustRaw(manifest.description)};
pub const REGISTRY: &str = ${rustRaw(manifest.registry)};
/// The one ontology source a new project names.
pub const ONTOLOGY_FILE: &str = ${rustRaw(manifest.sources.ontology[0])};

/// \`ontology.ttl\` of a new project, with \`@@CANONICAL_IRI@@\` and \`@@OWNED_PREFIX@@\` (its first owned prefix).
pub const ONTOLOGY_TEMPLATE: &str = ${rustRaw(template)};

/// One run of the CLI's init service: its options, the files it writes (path, text) and its text and JSON reports.
#[cfg(test)]
pub struct InitSample {
    pub format: &'static str,
    pub canonical_iri: Option<&'static str>,
    pub alias: Option<&'static str>,
    pub owned_iri_prefixes: &'static [&'static str],
    pub files: &'static [(&'static str, &'static str)],
    pub text: &'static str,
    pub json: &'static str,
}

#[cfg(test)]
pub const SAMPLES: &[InitSample] = &[
${samples.join('\n')}
];

/// The transaction's tokens and target in the fault cases, and the files it commits (the default json project).
#[cfg(test)]
pub const TRANSACTION_TEMP_TOKEN: &str = ${rustRaw(TEMP_TOKEN)};
#[cfg(test)]
pub const TRANSACTION_OWNERSHIP_TOKEN: &str = ${rustRaw(OWNERSHIP_TOKEN)};
#[cfg(test)]
pub const TRANSACTION_TARGET: &str = ${rustRaw(TARGET)};
#[cfg(test)]
pub const TRANSACTION_FILES: &[(&str, &str)] = &[${transactionFiles.map((file) => `(${rustRaw(file.path)}, ${rustRaw(file.text)})`).join(', ')}];

/// The file operations of a transaction without a fault, in order, and the tree it leaves.
#[cfg(test)]
pub const TRANSACTION_TRACE: &[&str] = &[${transaction.trace.map((op) => rustRaw(op)).join(', ')}];
#[cfg(test)]
pub const TRANSACTION_TREE: &[&str] = ${lines(transaction.tree)};

/// One fault: before the \`nth\` call of \`op\`, \`action\` (\`fail\`: the call fails with EIO; otherwise a tampering of the
/// tree), and the CLI's outcome: its error (empty code: none), the causes \`causesBelow\` reports, and the tree left
/// (None where a directory was swapped).
#[cfg(test)]
pub struct TransactionCase {
    pub op: &'static str,
    pub nth: u32,
    pub action: &'static str,
    pub code: &'static str,
    pub message: &'static str,
    pub causes: &'static [(&'static str, &'static str)],
    pub tree: Option<&'static [&'static str]>,
}

#[cfg(test)]
pub const TRANSACTION_CASES: &[TransactionCase] = &[
${transactionCaseText}
];
`,
    };
}
