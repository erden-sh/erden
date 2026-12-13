// native-cli/src/generated/lint.rs: what `erden lint` prints when it finds no manifest to lint
// (packages/project/src/manifest/discovery.ts and packages/project/src/lint).
import { join, resolve } from 'node:path';

/** The message of what `call` throws. */
function thrown(call) {
    try {
        call();
    } catch (error) {
        return error.message;
    }
    throw new Error('expected an error');
}

export async function render({ repository, load, rustRaw, HEADER }) {
    const contracts = await load('packages/contracts/dist/index.js');
    const project = await load('packages/project/dist/index.js');
    const { Effect } = await load('packages/project/node_modules/effect/dist/index.js');
    // The error the lint service reports for a manifest it cannot find, by running it where there is none.
    // resolve, as discoverManifest does: on Windows it adds the drive, which join would leave out.
    const missing = resolve('/var/empty', 'erden-native-cli-generator', 'missing');
    const error = await Effect.runPromise(Effect.flip(project.nodeLintProjectService.lint({ from: missing })));
    const notFound = new contracts.ManifestNotFoundError(missing, contracts.MANIFEST_FILENAMES).message;
    if (!(error instanceof project.LintProjectError) || error.details.length !== 1 || error.details[0] !== notFound) {
        throw new Error('the lint service no longer reports a missing manifest as the front renders it');
    }
    const header = project.renderLintError(new project.LintProjectError(error.code, error.message));
    // The reasons discoverManifest gives for an explicit path, from the messages it throws.
    function reason(path) {
        const message = thrown(() => project.discoverManifest({ from: repository, explicitPath: path }));
        const prefix = new contracts.InvalidManifestPathError(path, '').message;
        if (!message.startsWith(prefix)) {
            throw new Error(`discoverManifest no longer reports ${path} as an invalid manifest path`);
        }
        return message.slice(prefix.length);
    }
    function placeholder(name) {
        return `@@${name}@@`;
    }
    return {
        'native-cli/src/generated/lint.rs': `${HEADER}
//! What \`erden lint\` prints when it finds no manifest to lint.

/// \`MANIFEST_FILENAMES\` of packages/contracts, in the order discovery tries them.
pub const MANIFEST_FILENAMES: &[&str] = &[${contracts.MANIFEST_FILENAMES.map((name) => rustRaw(name)).join(', ')}];

/// \`SUPPORTED_MANIFEST_EXTENSIONS\`: the extensions an explicit manifest path may have.
pub const SUPPORTED_MANIFEST_EXTENSIONS: &[&str] = &[${contracts.SUPPORTED_MANIFEST_EXTENSIONS.map((name) => rustRaw(name)).join(', ')}];

/// \`renderLintError\` of the lint's manifest error without its details: each detail follows as \`  <detail>\\n\`.
pub const MANIFEST_ERROR_HEADER: &str = ${rustRaw(header)};

/// The messages of \`ManifestNotFoundError\`, \`ManifestAmbiguityError\` and \`InvalidManifestPathError\`, with
/// placeholders.
pub const NOT_FOUND: &str = ${rustRaw(new contracts.ManifestNotFoundError(placeholder('FROM'), contracts.MANIFEST_FILENAMES).message)};
pub const AMBIGUOUS: &str = ${rustRaw(new contracts.ManifestAmbiguityError(placeholder('DIRECTORY'), [placeholder('CANDIDATES')]).message)};
pub const INVALID_PATH: &str = ${rustRaw(new contracts.InvalidManifestPathError(placeholder('PATH'), placeholder('REASON')).message)};

/// The reasons of an explicit manifest path: it does not exist, it is no file, its extension is not supported.
pub const REASON_MISSING: &str = ${rustRaw(reason(join(repository, 'erden-native-cli-generator-missing.json')))};
pub const REASON_NOT_A_FILE: &str = ${rustRaw(reason(repository))};
pub const REASON_EXTENSION: &str = ${rustRaw(reason(join(repository, 'README.md')))};
`,
    };
}
