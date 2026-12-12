// native-cli/src/generated/help.rs: what `erden help` prints.
export async function render({ load, rustRaw, HEADER }) {
    const cli = await load('apps/cli/dist/main.js');
    return {
        'native-cli/src/generated/help.rs': `${HEADER}
//! The CLI's help text.

/// \`CLI_HELP\` of apps/cli/src/main.ts: what \`erden help\` prints.
pub const CLI_HELP: &str = ${rustRaw(cli.CLI_HELP)};
`,
    };
}
