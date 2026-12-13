// The `help`, `-h`, `--help` and no-argument cases (native-cli/src/commands/help.rs).

export const CASES = [
    { name: 'help none', args: [], expect: 'native' },
    { name: 'help', args: ['help'], expect: 'native' },
    { name: 'help -h', args: ['-h'], expect: 'native' },
    { name: 'help --help', args: ['--help'], expect: 'native' },
    { name: 'help extra', args: ['help', 'check'], expect: 'node' },
    { name: 'help --json', args: ['--help', '--json'], expect: 'node' },
];
