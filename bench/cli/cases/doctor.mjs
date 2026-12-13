// The `doctor` cases (native-cli/src/commands/doctor.rs). The front answers the healthy report of this checkout's
// pinned engines itself; its usage errors on every platform.
import { chmodSync, mkdirSync, writeFileSync } from 'node:fs';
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
    // A `node` on PATH the front cannot vouch for (a script running the same Node.js): it hands off after verifying
    // the engines, and must not have written its verification records.
    {
        name: 'doctor with a script for node on PATH',
        args: ['doctor'],
        env: { PATH: `bin:${process.env.PATH ?? '/usr/bin:/bin'}` },
        prepare: (project) => {
            mkdirSync(join(project, 'bin'));
            writeFileSync(join(project, 'bin/node'), `#!/bin/sh\nexec '${process.execPath}' "$@"\n`);
            chmodSync(join(project, 'bin/node'), 0o755);
        },
        expect: 'node',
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
