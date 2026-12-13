// The recovery catalog (packages/contracts/src/recovery/catalog.ts), for the `erden.error/v1` line and the recovery
// lines a failed command writes (apps/cli/src/recovery.ts `writeCliFailure`):
//
// - native-gate/src/recovery_catalog.rs: each code with its `errorRecovery(code, { cliVersion })` JSON, for the line a
//   failed check writes;
// - native-cli/src/generated/recovery.rs: the same, with `renderErrorRecovery` of it, for src/contracts/recovery.rs,
//   and the failures `writeCliFailure` writes for a few samples, which the crate tests hold that module to.
//
// The CLI version is left as a placeholder the Rust side fills in.

/** The samples: `writeCliFailure` input, with the version and help text filled in by `render`. */
function samples(cliHelp) {
    const usage = {
        command: 'erden',
        code: 'CLI_USAGE',
        message: 'help does not accept additional arguments',
        exitCode: 2,
        rendered: `Erden usage error: help does not accept additional arguments\n\n${cliHelp}\n`,
    };
    const related = {
        command: 'install',
        code: 'INSTALL_PROJECT_MANIFEST_UNAVAILABLE',
        message: 'The manifest \u0007 could not be read',
        exitCode: 3,
        stage: 'manifest',
        rendered: 'Erden could not install [INSTALL_PROJECT_MANIFEST_UNAVAILABLE]\n',
        diagnostics: [
            { code: 'manifest-invalid', message: 'bad   field', file: 'erden.config.json', line: 3, column: 5 },
        ],
        relatedCodes: [
            'CHECK_FAILED',
            'INSTALL_PROJECT_MANIFEST_UNAVAILABLE',
            'no-such-code',
            'CHECK_FAILED',
            'CLI_USAGE',
        ],
        cause: {
            cause: {
                code: 'STORE_INVALID_INPUT',
                message: 'outer',
                cause: {
                    code: 'STORE_INVALID_INPUT',
                    message: 'outer',
                    cause: {
                        code: 'ab',
                        message: 'too short a code',
                        cause: { code: 'INNER_CODE', message: 'at /tmp/x' },
                    },
                },
            },
        },
    };
    return [
        ['USAGE', usage],
        ['RELATED', related],
    ];
}

export async function render({ load, rustRaw, HEADER, CLI_VERSION_PLACEHOLDER }) {
    const contracts = await load('packages/contracts/dist/index.js');
    const recovery = await load('apps/cli/dist/recovery.js');
    const cli = await load('apps/cli/dist/main.js');
    const codes = Object.keys(contracts.ERROR_RECOVERY_CATALOG).sort((left, right) =>
        Buffer.compare(Buffer.from(left), Buffer.from(right)),
    );
    const recoveries = codes.map((code) => [
        code,
        contracts.errorRecovery(code, { cliVersion: CLI_VERSION_PLACEHOLDER }),
    ]);
    const gateEntries = recoveries
        .map(([code, item]) => `    (${rustRaw(code)}, ${rustRaw(JSON.stringify(item))}),`)
        .join('\n');
    const frontEntries = recoveries
        .map(
            ([code, item]) =>
                `    (${rustRaw(code)}, ${rustRaw(JSON.stringify(item))}, ${rustRaw(contracts.renderErrorRecovery(item))}),`,
        )
        .join('\n');
    const written = samples(cli.CLI_HELP)
        .flatMap(([name, failure]) =>
            [false, true].map((json) => {
                let text = '';
                recovery.writeCliFailure(
                    { write: (chunk) => (text += chunk) },
                    { ...failure, json, cliVersion: CLI_VERSION_PLACEHOLDER },
                );
                return `pub const SAMPLE_${name}_${json ? 'JSON' : 'TEXT'}: &str = ${rustRaw(text)};`;
            }),
        )
        .join('\n');
    return {
        'native-gate/src/recovery_catalog.rs': `${HEADER}
//! The recovery catalog: each code with its \`errorRecovery(code, { cliVersion })\` JSON, sorted by code (bytewise),
//! with \`${CLI_VERSION_PLACEHOLDER}\` where the CLI version goes.

/// Where the CLI version goes in an entry's JSON.
pub const CLI_VERSION_PLACEHOLDER: &str = ${rustRaw(CLI_VERSION_PLACEHOLDER)};

/// Every code of packages/contracts/src/recovery/catalog.ts and its recovery JSON, sorted by code.
pub static CATALOG: &[(&str, &str)] = &[
${gateEntries}
];
`,
        'native-cli/src/generated/recovery.rs': `${HEADER}
//! The recovery catalog: each code with its \`errorRecovery(code, { cliVersion })\` JSON and that recovery's
//! \`renderErrorRecovery\` lines, sorted by code (bytewise), with \`${CLI_VERSION_PLACEHOLDER}\` where the CLI version
//! goes. Then what \`writeCliFailure\` writes for the samples of scripts/native-cli-generated/recovery.mjs.

/// Where the CLI version goes in an entry's JSON and text.
pub const CLI_VERSION_PLACEHOLDER: &str = ${rustRaw(CLI_VERSION_PLACEHOLDER)};

/// Every code of packages/contracts/src/recovery/catalog.ts, its recovery JSON and its rendered lines, sorted by code.
pub static CATALOG: &[(&str, &str, &str)] = &[
${frontEntries}
];

${written}
`,
    };
}
