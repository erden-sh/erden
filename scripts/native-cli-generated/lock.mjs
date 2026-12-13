// native-cli/src/generated/lock.rs: the canonical erden.lock of a project without dependencies (packages/contracts).
export async function render({ load, rustRaw, HEADER }) {
    const contracts = await load('packages/contracts/dist/index.js');
    const reasoner = await load('reasoner/distribution/src/index.js');
    // As install writes it for the current toolchain (contracts' makeEmptyLockfile, with the toolchain
    // projectCurrentToolchain gives), from its directDependencies line on. What comes before that names the project and
    // is rendered by the front (src/contracts/lock.rs).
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
    const sample = contracts.serializeLockfile(
        contracts.makeEmptyLockfile(
            {
                schemaVersion: 1,
                canonicalIri: 'https://example.invalid/lock-sample',
                alias: '@example/lock-sample',
                ownedIriPrefixes: ['https://example.invalid/lock-sample#'],
                sources: { ontology: ['ontology.ttl'], shapes: [], competencyQuestions: [] },
                citationRoots: {},
                dependencies: {},
            },
            toolchain,
        ),
    );
    const tail = sample.slice(sample.indexOf('\ndirectDependencies: []\n') + 1);
    if (!sample.startsWith('lockfileVersion: 1\nregistryOrigin: null\nmanifestDependencySha256: ') || tail === sample) {
        throw new Error('the canonical empty lock no longer has the layout the front renders');
    }
    return {
        'native-cli/src/generated/lock.rs': `${HEADER}
//! The lock the front holds a project to.

/// The canonical erden.lock of a project without dependencies, from its \`directDependencies\` line to the end. The
/// lines before it are \`lockfileVersion: 1\`, \`registryOrigin: null\`, the manifest dependency digest and the root.
pub const EMPTY_LOCK_TAIL: &str = ${rustRaw(tail)};
`,
    };
}
