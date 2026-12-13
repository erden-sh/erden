// native-cli/src/generated/completions.rs: what `erden completions <shell>` prints (apps/cli/src/completions.ts).
export async function render({ load, rustRaw, HEADER }) {
    const cli = await load('apps/cli/dist/main.js');
    const completions = await load('apps/cli/dist/completions.js');
    const scripts = completions.COMPLETION_SHELLS.map((shell) => {
        const script = completions.completionScript(shell, cli.CLI_HELP);
        if (script === undefined) {
            throw new Error(`no completion script for ${shell}`);
        }
        return `    (${rustRaw(shell)}, ${rustRaw(script)}),`;
    });
    if (
        completions.completionScript('pwsh', cli.CLI_HELP) !== completions.completionScript('powershell', cli.CLI_HELP)
    ) {
        throw new Error('pwsh is no longer another name for powershell');
    }
    return {
        'native-cli/src/generated/completions.rs': `${HEADER}
//! The completion scripts of the CLI's help.

/// \`COMPLETION_SHELLS\` of apps/cli/src/completions.ts, in order, as the usage error names them.
pub const COMPLETION_SHELLS: &str = ${rustRaw(completions.COMPLETION_SHELLS.join(', '))};

/// Each shell's script, \`completionScript(shell, CLI_HELP)\`. \`pwsh\` is another name for \`powershell\`.
pub const COMPLETION_SCRIPTS: &[(&str, &str)] = &[
${scripts.join('\n')}
];
`,
    };
}
