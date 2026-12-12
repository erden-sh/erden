// The `--version`, `-V` and `version` cases (native-cli/src/commands/version.rs).

export const CASES = [
    { name: 'version', args: ['--version'], expect: 'native' },
    { name: 'version -V', args: ['-V'], expect: 'native' },
    { name: 'version word', args: ['version'], expect: 'native' },
    { name: 'version extra', args: ['version', 'extra', '--json'], expect: 'native' },
];
