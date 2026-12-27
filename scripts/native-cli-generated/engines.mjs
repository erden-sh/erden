// native-cli/src/generated/engines.rs: the engine packages the front holds the installed engines to (src/engines.rs),
// as reasoner/ and shacl/ commit them, one pair for each target with the native check (scripts/lib/native-check-targets.mjs).
import { readFileSync } from 'node:fs';
import { join } from 'node:path';

import { NATIVE_CHECK_TARGETS } from '../lib/native-check-targets.mjs';

/** The engine packages the native gate's pins cover, and the files the front holds them to. */
const ENGINE_PACKAGES = Object.freeze(
    NATIVE_CHECK_TARGETS.flatMap(({ directory, cfg }) => [
        { constant: 'REASONER_PACKAGE', directory: `reasoner/${directory}`, cfg },
        { constant: 'SHACL_PACKAGE', directory: `shacl/${directory}`, cfg },
    ]),
);

export function render({ repository, rustRaw, sha256, HEADER }) {
    const packages = ENGINE_PACKAGES.map(({ constant, directory, cfg }) => {
        const manifestBytes = readFileSync(join(repository, directory, 'package.json'));
        const metadataBytes = readFileSync(join(repository, directory, 'metadata.json'));
        const manifest = JSON.parse(manifestBytes.toString('utf8'));
        const metadata = JSON.parse(metadataBytes.toString('utf8'));
        return `/// ${directory}: the npm package the CLI resolves this engine from.
#[cfg(${cfg})]
pub const ${constant}: EnginePackage = EnginePackage {
    name: ${rustRaw(manifest.name)},
    binary: ${rustRaw(metadata.binary.path)},
    bytes: ${String(metadata.binary.bytes)},
    sha256: ${rustRaw(metadata.binary.sha256)},
    package_json_sha256: ${rustRaw(sha256(manifestBytes))},
    metadata_json_sha256: ${rustRaw(sha256(metadataBytes))},
};`;
    }).join('\n\n');
    return {
        'native-cli/src/generated/engines.rs': `${HEADER}
//! The engine packages the CLI resolves.

/// An engine package as reasoner/ and shacl/ commit it, for the target the front is built for.
pub struct EnginePackage {
    pub name: &'static str,
    /// The binary's path inside the package.
    pub binary: &'static str,
    pub bytes: u64,
    /// \`sha256:<hex>\` of the binary.
    pub sha256: &'static str,
    /// Hex SHA-256 of package.json and metadata.json, byte for byte.
    pub package_json_sha256: &'static str,
    pub metadata_json_sha256: &'static str,
}

${packages}
`,
    };
}
