// The `store` cases (native-cli/src/commands/store.rs). The store-backed projects are bench/cli/store-fixture.mjs's.
import {
    alterShacl,
    knownAnswerCases,
    readOnlyObjects,
    readOnlyRegistrations,
    staleStage,
    storeFixture,
} from '../helpers.mjs';

function stored(name, scenario, args, expect, extra = {}, then = undefined) {
    return { name, fixture: null, prepare: storeFixture(scenario, then), args, expect, ...extra };
}

export const CASES = [
    { name: 'store status', args: ['store', 'status'], expect: 'native' },
    { name: 'store status --json, no store', args: ['store', 'status', '--json'], expect: 'native' },
    { name: 'store path', args: ['store', 'path'], expect: 'native' },
    { name: 'store path --json', args: ['store', 'path', '--json'], expect: 'native' },
    { name: 'store prune, no store', args: ['store', 'prune'], expect: 'native' },
    { name: 'store usage: no subcommand', args: ['store'], expect: 'native' },
    { name: 'store usage: unknown subcommand', args: ['store', 'list', '--json'], expect: 'native' },
    { name: 'store usage: two subcommands', args: ['store', 'path', 'status'], expect: 'native' },
    { name: 'store usage: unknown flag', args: ['store', 'status', '--verbose'], expect: 'native' },
    { name: 'store usage: repeated flag', args: ['store', 'status', '--json', '--json'], expect: 'native' },
    { name: 'store usage: dry run of status', args: ['store', 'status', '--dry-run'], expect: 'native' },
    stored('store status, installed', 'installed', ['store', 'status'], 'native'),
    stored('store status --json, installed', 'installed', ['store', 'status', '--json'], 'native'),
    stored('store status, tampered object', 'tampered-object', ['store', 'status', '--json'], 'native'),
    stored('store status, abandoned download', 'abandoned-download', ['store', 'status'], 'native'),
    stored('store status, stale lock', 'stale-lock', ['store', 'status', '--json'], 'native'),
    stored('store status, abandoned transaction', 'abandoned-transaction', ['store', 'status'], 'native'),
    stored('store prune --dry-run, installed', 'installed', ['store', 'prune', '--dry-run'], 'native'),
    stored('store prune --dry-run, stale lock', 'stale-lock', ['store', 'prune', '--dry-run', '--json'], 'node'),
    stored('store prune, installed', 'installed', ['store', 'prune'], 'native'),
    stored('store prune --json, install removed', 'install-removed', ['store', 'prune', '--json'], 'native'),
    stored('store prune, tampered object', 'tampered-object', ['store', 'prune'], 'node'),
    stored('store prune, abandoned download', 'abandoned-download', ['store', 'prune', '--json'], 'node'),
    stored('store prune, dependency dropped', 'dependency-dropped', ['store', 'prune'], 'native'),
    stored('store prune --json, dependency dropped', 'dependency-dropped', ['store', 'prune', '--json'], 'native'),
    // With standard error on standard output: the warning comes before the report, as the CLI writes it first.
    stored('store prune 2>&1, dependency dropped', 'dependency-dropped', ['store', 'prune'], 'native', {
        merged: true,
    }),
    stored('store prune 2>&1, installed', 'installed', ['store', 'prune'], 'native', { merged: true }),
    // The prune's own failure, past the status the front reads first: registrations/ is read-only.
    stored(
        'store prune, read-only registrations',
        'dependency-dropped',
        ['store', 'prune'],
        'native',
        {},
        readOnlyRegistrations,
    ),
    stored(
        'store prune 2>&1 --json, read-only registrations',
        'dependency-dropped',
        ['store', 'prune', '--json'],
        'native',
        { merged: true },
        readOnlyRegistrations,
    ),
    // The status already fails (before anything is written): the CLI's.
    stored('store prune, read-only objects', 'dependency-dropped', ['store', 'prune'], 'node', {}, readOnlyObjects),
    // One engine verifies and the other does not: the front hands off having written no verification record.
    {
        ...stored('store status, one engine altered', 'installed', ['store', 'status'], 'node'),
        frontEngines: alterShacl,
    },
    {
        ...stored('store prune, one engine altered', 'dependency-dropped', ['store', 'prune'], 'node'),
        frontEngines: alterShacl,
    },
    // A stale download stage: status and the dry run only read, and leave it when they hand off for an engine.
    stored('store status, stale download', 'abandoned-download', ['store', 'status'], 'native', {}, staleStage),
    {
        ...stored(
            'store status, stale download, one engine altered',
            'abandoned-download',
            ['store', 'status'],
            'node',
            {},
            staleStage,
        ),
        frontEngines: alterShacl,
    },
    {
        ...stored(
            'store prune --dry-run, stale download, one engine altered',
            'abandoned-download',
            ['store', 'prune', '--dry-run'],
            'node',
            {},
            staleStage,
        ),
        frontEngines: alterShacl,
    },
    // The toolchain's known-answer self-test fails (helpers.mjs `knownAnswerCases`): the front hands off once the
    // status inspects a registered project.
    ...knownAnswerCases((variant) =>
        stored(`store prune, ${variant}`, 'dependency-dropped', ['store', 'prune'], 'node'),
    ),
];
