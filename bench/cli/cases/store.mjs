// The `store` cases (native-cli/src/commands/store.rs). The store-backed projects are bench/cli/store-fixture.mjs's.
import { storeFixture } from '../helpers.mjs';

function stored(name, scenario, args, expect) {
    return { name, fixture: null, prepare: storeFixture(scenario), args, expect };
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
];
