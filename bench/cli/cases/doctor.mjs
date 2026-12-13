// The `doctor` cases (native-cli/src/commands/doctor.rs). The front answers the healthy report of this checkout's
// pinned engines itself; its usage errors on every platform.
import { join } from 'node:path';

import { alterInPlace } from '../helpers.mjs';

export const CASES = [
    { name: 'doctor', args: ['doctor'], expect: 'native' },
    { name: 'doctor --json', args: ['doctor', '--json'], expect: 'native' },
    { name: 'doctor outside a project', args: ['doctor'], fixture: null, expect: 'native' },
    { name: 'doctor from the home directory', args: ['doctor', '--json'], cwd: 'home', expect: 'native' },
    {
        name: 'doctor with a reasoner source build named',
        args: ['doctor'],
        env: { ERDEN_REASONER_BIN: '/var/empty/erden-reasoner' },
        expect: 'native',
    },
    { name: 'doctor --json twice', args: ['doctor', '--json', '--json'], expect: 'native' },
    { name: 'doctor unknown flag', args: ['doctor', '--verbose'], expect: 'native' },
    { name: 'doctor unknown flag --json', args: ['doctor', '--verbose', '--json'], expect: 'native' },
    { name: 'doctor flag case', args: ['doctor', '--JSON'], expect: 'native' },
    { name: 'doctor dash', args: ['doctor', '-'], expect: 'native' },
    { name: 'doctor positional', args: ['doctor', 'now'], expect: 'native' },
    { name: 'doctor positional after --json', args: ['doctor', '--json', 'now'], expect: 'native' },
    { name: 'doctor non-ASCII positional', args: ['doctor', 'réseau '], expect: 'native' },
    { name: 'doctor non-ASCII flag', args: ['doctor', '--prüfen'], expect: 'native' },
    // The front in a release layout whose engines are its own copies: the CLI's resolvers would load the checkout's, so
    // the front leaves the report to it, healthy or not.
    {
        name: 'doctor from a release layout',
        args: ['doctor'],
        engines: () => {},
        expect: 'node',
    },
    {
        name: 'doctor from a release layout with an altered engine',
        args: ['doctor', '--json'],
        engines: (packages) => alterInPlace(join(packages.reasoner, 'bin/erden-reasoner')),
        expect: 'node',
    },
];
