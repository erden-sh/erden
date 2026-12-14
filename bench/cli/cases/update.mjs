// The `update` cases (native-cli/src/commands/update.rs): usage errors are the front's, an update itself needs the
// registry.
export const CASES = [
    { name: 'update usage: two targets', args: ['update', '@example/a', '@example/b'], expect: 'native' },
    { name: 'update usage: invalid target', args: ['update', 'not-a-target', '--json'], expect: 'native' },
    { name: 'update usage: unknown flag', args: ['update', '--offline'], expect: 'native' },
    { name: 'update', args: ['update'], expect: 'node' },
    { name: 'update one', args: ['update', '@example/a'], expect: 'node' },
];
