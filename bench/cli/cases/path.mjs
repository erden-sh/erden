// The `path` cases (native-cli/src/commands/path.rs). The store-backed projects are bench/cli/store-fixture.mjs's.
import { alterShacl, knownAnswerCases, storeFixture } from '../helpers.mjs';

function stored(name, scenario, args, expect) {
    return { name, fixture: null, prepare: storeFixture(scenario), args, expect };
}

export const CASES = [
    { name: 'path usage: no layer', args: ['path'], expect: 'native' },
    { name: 'path usage: two layers', args: ['path', '@example/a', '@example/b', '--json'], expect: 'native' },
    { name: 'path usage: unknown flag', args: ['path', '@example/a', '--offline'], expect: 'native' },
    { name: 'path usage: config without a value', args: ['path', '@example/a', '--config'], expect: 'native' },
    { name: 'path usage: repeated config', args: ['path', 'x', '--config', 'a', '--config', 'b'], expect: 'native' },
    { name: 'path, no dependencies', args: ['path', '@example/a'], expect: 'node' },
    stored('path alias, installed', 'installed', ['path', '@example/a'], 'native'),
    stored('path IRI --json, installed', 'installed', ['path', 'https://example.test/b', '--json'], 'native'),
    stored('path --config, installed', 'installed', ['path', '@example/a', '--config', 'erden.config.json'], 'native'),
    stored('path unknown layer, installed', 'installed', ['path', '@example/zzz'], 'node'),
    stored('path invalid identifier, installed', 'installed', ['path', 'not an identifier'], 'node'),
    stored('path, install removed', 'install-removed', ['path', '@example/a', '--json'], 'node'),
    stored('path, not locked', 'not-locked', ['path', '@example/a'], 'node'),
    stored('path, stale lock', 'stale-lock', ['path', '@example/a'], 'node'),
    // One engine verifies and the other does not: the front hands off having written no verification record.
    { ...stored('path, one engine altered', 'installed', ['path', '@example/a'], 'node'), frontEngines: alterShacl },
    // The toolchain's known-answer self-test fails (helpers.mjs `knownAnswerCases`): the front hands off.
    ...knownAnswerCases((variant) => stored(`path, ${variant}`, 'installed', ['path', '@example/a'], 'node')),
];
