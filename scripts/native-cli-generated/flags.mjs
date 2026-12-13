// native-cli/src/generated/flags.rs: the future flags' defaults and the release that reads them (packages/contracts).
export async function render({ load, rustRaw, HEADER }) {
    const contracts = await load('packages/contracts/dist/index.js');
    const nativeGateDefault = contracts.FUTURE_FLAG_DEFAULTS.nativeGate;
    const futureFlagsSince = contracts.MANIFEST_FIELD_SINCE.futureFlags;
    if (typeof nativeGateDefault !== 'boolean' || !/^\d+\.\d+\.\d+$/u.test(futureFlagsSince ?? '')) {
        throw new Error('the nativeGate default or the futureFlags release is not one the front reads');
    }
    return {
        'native-cli/src/generated/flags.rs': `${HEADER}
//! The manifest's future flags, as packages/contracts decides them.

/// \`FUTURE_FLAG_DEFAULTS.nativeGate\` of packages/contracts/src/manifest/schema.ts: whether \`erden check\` runs the
/// native gate when neither ERDEN_FUTURE_FLAGS nor the manifest sets the flag.
pub const NATIVE_GATE_DEFAULT: bool = ${String(nativeGateDefault)};
/// \`MANIFEST_FIELD_SINCE.futureFlags\` of packages/contracts/src/manifest/requires.ts: the \`requires.cli\` a manifest
/// with \`futureFlags\` must declare at least.
pub const FUTURE_FLAGS_SINCE: &str = ${rustRaw(futureFlagsSince)};
`,
    };
}
