// The `remove` cases (native-cli/src/commands/remove.rs). The store-backed projects are bench/cli/store-fixture.mjs's.
import { storeFixture } from '../helpers.mjs';

function stored(name, scenario, args, expect) {
    return { name, fixture: null, prepare: storeFixture(scenario), args, expect };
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
];
