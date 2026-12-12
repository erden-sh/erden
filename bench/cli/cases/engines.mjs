// The front's engine verification records (native-cli/src/engines.rs) around `check`. `engines` and `records` are
// described in bench/cli/diff.mjs.
import { existsSync, readdirSync, statSync, utimesSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';

import { alterInPlace, FLAG } from '../helpers.mjs';

export const CASES = [
    // The front's engine verification records (src/engines.rs), with the front's own copy of the engine packages. The
    // first run of each case hashes both engines and records them (`before` has two records); `records` is whether
    // the timed run kept both records (no hash) or rewrote one (a hash). The crate tests also set an altered binary's
    // mtime back to the nanosecond, which shows the ctime is checked; here it is set back to the microsecond.
    {
        name: 'engines recorded: warm',
        args: ['check', '--offline', '--json'],
        env: FLAG,
        repeat: 2,
        engines: () => {},
        records: 'kept',
        expect: 'native',
    },
    {
        name: 'engines recorded: binary touched',
        args: ['check', '--offline', '--json'],
        env: FLAG,
        engines: (packages) => {
            const binary = join(packages.shacl, 'bin/erden-shacl');
            const { atime, mtime } = statSync(binary);
            utimesSync(binary, atime, new Date(mtime.getTime() - 60_000));
        },
        records: 'rewritten',
        expect: 'native',
    },
    {
        name: 'engines recorded: binary altered at the same size',
        args: ['check', '--offline', '--json'],
        env: FLAG,
        engines: (packages) => alterInPlace(join(packages.shacl, 'bin/erden-shacl')),
        records: 'kept',
        expect: 'node',
    },
    {
        name: 'engines recorded: records corrupt',
        args: ['check', '--offline', '--json'],
        env: FLAG,
        engines: (_packages, records) => {
            // No records directory means no records to corrupt: the timed run then shows the difference.
            for (const name of existsSync(records) ? readdirSync(records) : []) {
                writeFileSync(join(records, name), '{"schema":"erden.engine-verification/v1"');
            }
        },
        records: 'rewritten',
        expect: 'native',
    },
];
