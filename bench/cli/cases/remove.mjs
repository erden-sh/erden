// The `remove` cases (native-cli/src/commands/remove.rs). The store-backed projects are bench/cli/store-fixture.mjs's.
import {
    alterShacl,
    installReplacedByFile,
    knownAnswerCases,
    readOnlyProject,
    removeShacl,
    staleStage,
    storeFixture,
} from '../helpers.mjs';

function stored(name, scenario, args, expect, then = undefined) {
    return { name, fixture: null, prepare: storeFixture(scenario, then), args, expect };
}

export const CASES = [
    { name: 'remove usage: no identifier', args: ['remove'], expect: 'native' },
    { name: 'remove usage: two identifiers', args: ['remove', '@example/a', '@example/b'], expect: 'native' },
    { name: 'remove usage: unknown flag', args: ['remove', '@example/a', '--offline', '--json'], expect: 'native' },
    stored('remove alias, installed', 'installed', ['remove', '@example/a'], 'native'),
    stored('remove IRI --json, installed', 'installed', ['remove', 'https://example.test/a', '--json'], 'native'),
    stored('remove unknown, installed', 'installed', ['remove', '@example/zzz'], 'node'),
    stored('remove invalid identifier, installed', 'installed', ['remove', 'not-an-identifier'], 'node'),
    stored('remove, tampered object', 'tampered-object', ['remove', '@example/a'], 'node'),
    stored('remove, not locked', 'not-locked', ['remove', '@example/a'], 'node'),
    stored('remove, abandoned transaction', 'abandoned-transaction', ['remove', '@example/a'], 'node'),
    // The commit's first write fails: the project directory is read-only.
    stored('remove, read-only project', 'installed', ['remove', '@example/a'], 'native', readOnlyProject),
    stored(
        'remove --json, read-only project',
        'installed',
        ['remove', '@example/a', '--json'],
        'native',
        readOnlyProject,
    ),
    stored('remove, .erden is a file', 'installed', ['remove', '@example/a'], 'node', installReplacedByFile),
    // One engine verifies and the other does not: the front hands off having written no verification record.
    {
        ...stored('remove, one engine altered', 'installed', ['remove', '@example/a'], 'node'),
        frontEngines: alterShacl,
    },
    // A stale download stage, as for install: reclaimed once committed, and left as it is when an engine is missing or
    // altered and the front hands off.
    { ...stored('remove, stale download', 'abandoned-download', ['remove', '@example/a'], 'native', staleStage) },
    {
        ...stored(
            'remove, stale download, one engine altered',
            'abandoned-download',
            ['remove', '@example/a'],
            'node',
            staleStage,
        ),
        frontEngines: alterShacl,
    },
    {
        ...stored(
            'remove, stale download, one engine missing',
            'abandoned-download',
            ['remove', '@example/a'],
            'node',
            staleStage,
        ),
        frontEngines: removeShacl,
    },
    // The toolchain's known-answer self-test fails (helpers.mjs `knownAnswerCases`): the front hands off.
    ...knownAnswerCases((variant) => stored(`remove, ${variant}`, 'installed', ['remove', '@example/a'], 'node')),
];
