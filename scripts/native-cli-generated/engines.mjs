// native-cli/src/generated/engines.rs: the linux-x64-gnu engine packages the front holds the installed engines to
// (src/engines.rs), as reasoner/ and shacl/ commit them.
import { readFileSync } from 'node:fs';
import { join } from 'node:path';

/** The engine packages the native gate's pins cover, and the files the front holds them to. */
const ENGINE_PACKAGES = Object.freeze([
    { constant: 'REASONER_PACKAGE', directory: 'reasoner/linux-x64-gnu' },
    { constant: 'SHACL_PACKAGE', directory: 'shacl/linux-x64-gnu' },
]);

export function render({ repository, rustRaw, sha256, HEADER }) {
    const packages = ENGINE_PACKAGES.map(({ constant, directory }) => {
        const manifestBytes = readFileSync(join(repository, directory, 'package.json'));
        const metadataBytes = readFileSync(join(repository, directory, 'metadata.json'));
        const manifest = JSON.parse(manifestBytes.toString('utf8'));
        const metadata = JSON.parse(metadataBytes.toString('utf8'));
        return `/// ${directory}: the npm package the CLI resolves this engine from.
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

/// A linux-x64-gnu engine package as reasoner/ and shacl/ commit it.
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
