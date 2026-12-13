// native-cli/src/generated/query.rs: what `erden query` reads of the TypeScript CLI and the reasoner it is held to
// (src/commands/query/).
export async function render({ load, rustRaw, HEADER }) {
    const local = await load('apps/cli/dist/local-query.js');
    const reasoner = await load('reasoner/distribution/src/index.js');
    const tool = reasoner.REASONER_TOOL;
    if (!tool.calculusDigest.startsWith('sha256:')) {
        throw new Error('the reasoner calculus digest is no longer a sha256: digest');
    }
    return {
        'native-cli/src/generated/query.rs': `${HEADER}
//! The local query's limits and the reasoner whose cached inferences it reads.

/// \`MAXIMUM_LOCAL_QUERY_BYTES\` of apps/cli/src/local-query.ts.
pub const MAXIMUM_LOCAL_QUERY_BYTES: u64 = ${String(local.MAXIMUM_LOCAL_QUERY_BYTES)};
/// \`DEFAULT_LOCAL_QUERY_TIMEOUT_SECONDS\`.
pub const DEFAULT_LOCAL_QUERY_TIMEOUT_SECONDS: u64 = ${String(local.DEFAULT_LOCAL_QUERY_TIMEOUT_SECONDS)};
/// The bundled reasoner's version (\`REASONER_TOOL.version\` of reasoner/distribution): the toolchain's.
pub const REASONER_VERSION: &str = ${rustRaw(tool.version)};
/// The hex of its calculus digest (\`REASONER_TOOL.calculusDigest\` after \`sha256:\`): the toolchain's \`sha256\`.
pub const REASONER_CALCULUS_SHA256: &str = ${rustRaw(tool.calculusDigest.slice('sha256:'.length))};
`,
    };
}
