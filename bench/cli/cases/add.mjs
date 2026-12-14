// The `add` cases (native-cli/src/commands/add.rs): usage errors are the front's, an add itself needs the registry.
export const CASES = [
    { name: 'add usage: no specification', args: ['add'], expect: 'native' },
    {
        name: 'add usage: two specifications',
        args: ['add', '@example/a@^1.0.0', '@example/b@^1.0.0'],
        expect: 'native',
    },
    { name: 'add usage: unknown flag', args: ['add', '@example/a@^1.0.0', '--offline'], expect: 'native' },
    { name: 'add usage: invalid specification', args: ['add', '@example/a', '--json'], expect: 'native' },
    { name: 'add usage: invalid range', args: ['add', '@example/a@not-a-range'], expect: 'native' },
    { name: 'add', args: ['add', '@example/a@^1.0.0'], expect: 'node' },
];
