// native-cli/src/generated/store.rs: what the store-backed commands (`path`, `install`, `add`, `remove`, `update`,
// `store`) take from the TypeScript CLI: the current dependency toolchain and the prune warning.
export async function render({ load, rustRaw, HEADER }) {
    const contracts = await load('packages/contracts/dist/index.js');
    const reasoner = await load('reasoner/distribution/src/index.js');
    const project = await load('packages/project/dist/index.js');
    // projectCurrentToolchain of an available, verified reasoner: the validator profile and the reasoner's tool version
    // and calculus digest, as the lock records them.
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
    if (typeof project.STORE_PRUNE_REACQUISITION_WARNING !== 'string') {
        throw new Error('@erden/project no longer exports STORE_PRUNE_REACQUISITION_WARNING');
    }
    return {
        'native-cli/src/generated/store.rs': `${HEADER}
//! The store-backed commands' constants.

/// The current dependency toolchain (\`projectCurrentToolchain\`): the validator profile's version and SHA-256.
pub const VALIDATOR_VERSION: &str = ${rustRaw(toolchain.validator.version)};
pub const VALIDATOR_SHA256: &str = ${rustRaw(toolchain.validator.sha256)};
/// The bundled reasoner's tool version and calculus digest (hex), as the lock records them.
pub const REASONER_VERSION: &str = ${rustRaw(toolchain.reasoner.version)};
pub const REASONER_SHA256: &str = ${rustRaw(toolchain.reasoner.sha256)};

/// \`STORE_PRUNE_REACQUISITION_WARNING\`: \`erden store prune\` writes it, then a newline, to standard error first.
pub const STORE_PRUNE_REACQUISITION_WARNING: &str = ${rustRaw(project.STORE_PRUNE_REACQUISITION_WARNING)};
`,
    };
}
