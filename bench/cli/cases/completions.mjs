// The `completions` cases (native-cli/src/commands/completions.rs).

export const CASES = [
    { name: 'completions bash', args: ['completions', 'bash'], expect: 'native' },
    { name: 'completions zsh', args: ['completions', 'zsh'], expect: 'native' },
    { name: 'completions fish', args: ['completions', 'fish'], expect: 'native' },
    { name: 'completions powershell', args: ['completions', 'powershell'], expect: 'native' },
    { name: 'completions pwsh', args: ['completions', 'pwsh'], expect: 'native' },
    { name: 'completions no shell', args: ['completions'], expect: 'native' },
    { name: 'completions unknown shell', args: ['completions', 'tcsh'], expect: 'native' },
    { name: 'completions shell case', args: ['completions', 'Bash'], expect: 'native' },
    { name: 'completions empty shell', args: ['completions', ''], expect: 'native' },
    { name: 'completions two shells', args: ['completions', 'bash', 'zsh'], expect: 'native' },
    { name: 'completions --json', args: ['completions', '--json'], expect: 'native' },
    { name: 'completions bash --json', args: ['completions', 'bash', '--json'], expect: 'native' },
    { name: 'completions --help', args: ['completions', '--help'], expect: 'native' },
    { name: 'completions non-ASCII shell', args: ['completions', 'bäsh‮'], expect: 'native' },
    { name: 'completions outside a project', args: ['completions', 'fish'], fixture: null, expect: 'native' },
];
