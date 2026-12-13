// native-cli/src/generated/init.rs: what `erden init` writes and prints, as samples of the CLI's own init service
// (packages/project/src/init) for the front's tests, and the texts the front renders a new project from.
import { readFileSync } from 'node:fs';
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
const FORMATS = Object.freeze(['json', 'jsonc', 'yml', 'yaml', 'toml']);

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
`,
    };
}
