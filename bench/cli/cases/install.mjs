// The `install` cases (native-cli/src/commands/install.rs). The store-backed projects are
// bench/cli/store-fixture.mjs's. An install that needs a registry is the Node.js CLI's.
import {
    alterShacl,
    installReplacedByFile,
    knownAnswerCases,
    readOnlyProject,
    removeShacl,
    staleStage,
    storeFixture,
} from '../helpers.mjs';

function stored(name, scenario, args, expect, extra = {}, then = undefined) {
    return { name, fixture: null, prepare: storeFixture(scenario, then), args, expect, ...extra };
}

export const CASES = [
    { name: 'install usage: two projects', args: ['install', 'a', 'b'], expect: 'native' },
    { name: 'install usage: project and config', args: ['install', 'a', '--config', 'b', '--json'], expect: 'native' },
    { name: 'install usage: unknown flag', args: ['install', '--force'], expect: 'native' },
    { name: 'install usage: repeated offline', args: ['install', '--offline', '--offline'], expect: 'native' },
    { name: 'install usage: config without a value', args: ['install', '--config', '--offline'], expect: 'native' },
    stored('install --offline, installed', 'installed', ['install', '--offline'], 'native'),
    stored('install --offline --json, installed', 'installed', ['install', '--offline', '--json'], 'native'),
    stored(
        'install --offline --frozen-lockfile, installed',
        'installed',
        ['install', '--offline', '--frozen-lockfile'],
        'native',
    ),
    stored('install --offline, install removed', 'install-removed', ['install', '--offline', '--json'], 'native'),
    stored(
        'install --offline project, install removed',
        'install-removed',
        ['install', '--offline', 'project'],
        'native',
        {
            cwd: '.',
        },
    ),
    stored(
        'install --offline --config, installed',
        'installed',
        ['install', '--offline', '--config', 'erden.config.json'],
        'native',
    ),
    stored('install --offline, stale lock', 'stale-lock', ['install', '--offline'], 'native'),
    stored('install, no dependencies', 'no-dependencies-no-registry', ['install', '--json'], 'native'),
    stored('install --offline, no dependencies', 'no-dependencies', ['install', '--offline'], 'native'),
    // A networked install of a project that declares a registry is the CLI's: the front hands off before it verifies,
    // and records, the bundled engines (nothing is fetched: every package is in the store).
    stored('install, installed with a registry', 'installed', ['install'], 'node'),
    stored('install, no dependencies with a registry', 'no-dependencies', ['install'], 'node'),
    stored(
        'install --frozen-lockfile, not locked',
        'no-dependencies-no-registry',
        ['install', '--frozen-lockfile'],
        'node',
    ),
    stored('install --offline, not locked', 'not-locked', ['install', '--offline'], 'node'),
    stored('install --offline, tampered object', 'tampered-object', ['install', '--offline'], 'node'),
    stored('install --offline, abandoned download', 'abandoned-download', ['install', '--offline'], 'native'),
    stored('install --offline, abandoned transaction', 'abandoned-transaction', ['install', '--offline'], 'node'),
    // Past the first write (the store registration), the materialization fails: the project directory is read-only.
    stored(
        'install --offline, read-only project',
        'install-removed',
        ['install', '--offline'],
        'native',
        {},
        readOnlyProject,
    ),
    stored(
        'install --offline --json, read-only project',
        'install-removed',
        ['install', '--offline', '--json'],
        'native',
        {},
        readOnlyProject,
    ),
    // The materialization would refuse the file at .erden: the front leaves that to the CLI before it writes.
    stored(
        'install --offline, .erden is a file',
        'installed',
        ['install', '--offline'],
        'node',
        {},
        installReplacedByFile,
    ),
    // One engine verifies and the other does not: the front hands off having written no verification record.
    stored('install --offline, one engine altered', 'install-removed', ['install', '--offline'], 'node', {
        frontEngines: alterShacl,
    }),
    // A stale download stage the CLI reclaims (deletes) when it installs: the front decides without reclaiming and
    // reclaims it once committed, as the CLI does. With an engine missing or altered it hands off, and must leave the
    // stage as it found it (the CLI then fails before it touches the store).
    stored(
        'install --offline, stale download',
        'abandoned-download',
        ['install', '--offline'],
        'native',
        {},
        staleStage,
    ),
    stored(
        'install --offline, stale download, one engine altered',
        'abandoned-download',
        ['install', '--offline'],
        'node',
        { frontEngines: alterShacl },
        staleStage,
    ),
    stored(
        'install --offline, stale download, one engine missing',
        'abandoned-download',
        ['install', '--offline'],
        'node',
        { frontEngines: removeShacl },
        staleStage,
    ),
    // The toolchain's known-answer self-test fails (helpers.mjs `knownAnswerCases`): the front hands off.
    ...knownAnswerCases((variant) =>
        stored(`install --offline, ${variant}`, 'installed', ['install', '--offline'], 'node'),
    ),
];
