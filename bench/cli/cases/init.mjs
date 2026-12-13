// The `init` cases (native-cli/src/commands/init.rs). The front writes a new project with an identity it vouches for,
// in every manifest format, and answers the target refusals and usage errors; the rest is the Node.js CLI's.
import { chmodSync, mkdirSync, symlinkSync } from 'node:fs';
import { join } from 'node:path';

function directories(names, mode) {
    return (project) => {
        for (const name of names) {
            mkdirSync(join(project, name), { recursive: true });
            if (mode !== undefined) {
                chmodSync(join(project, name), mode);
            }
        }
    };
}

export const CASES = [
    { name: 'init', args: ['init', 'new'], expect: 'native' },
    { name: 'init --json', args: ['init', 'new', '--json'], expect: 'native' },
    { name: 'init in an empty directory', args: ['init', 'new'], fixture: null, expect: 'native' },
    { name: 'init --format json', args: ['init', '--format', 'json', 'new'], expect: 'native' },
    { name: 'init --format jsonc', args: ['init', 'new', '--format', 'jsonc', '--json'], expect: 'native' },
    { name: 'init --format yml', args: ['init', 'new', '--format', 'yml'], expect: 'native' },
    { name: 'init --format yaml', args: ['init', 'new', '--format', 'yaml', '--json'], expect: 'native' },
    { name: 'init --format toml', args: ['init', 'new', '--format', 'toml'], expect: 'native' },
    {
        name: 'init identity',
        args: ['init', 'core', '--canonical-iri', 'https://example.org/onto/core', '--alias', '@acme-co/core-2'],
        expect: 'native',
    },
    {
        name: 'init identity --json',
        args: ['init', 'core', '--json', '--alias', '@a/b', '--canonical-iri', 'http://Example.ORG/vocab/'],
        expect: 'native',
    },
    {
        name: 'init canonical IRI ending in a hash',
        args: ['init', 'core', '--canonical-iri', 'https://example.org/onto#', '--format', 'toml'],
        expect: 'native',
    },
    {
        name: 'init owned prefixes',
        args: [
            'init',
            'core',
            '--owned-prefix',
            'https://example.org/onto/core#',
            '--canonical-iri',
            'https://example.org/onto/core',
            '--owned-prefix',
            'http://a.example/x/',
            '--format',
            'yaml',
            '--json',
        ],
        expect: 'native',
    },
    {
        name: 'init owned prefix with a template placeholder',
        args: [
            'init',
            'core',
            '--canonical-iri',
            'https://example.org/core',
            '--owned-prefix',
            'https://example.org/@@CANONICAL_IRI@@#',
            '--json',
        ],
        expect: 'native',
    },
    {
        name: 'init canonical IRI with a template placeholder',
        args: ['init', 'core', '--canonical-iri', 'https://example.org/@@OWNED_PREFIX@@/x'],
        expect: 'native',
    },
    { name: 'init nested target', args: ['init', 'a/b/../new'], prepare: directories(['a/b']), expect: 'native' },
    {
        name: 'init non-ASCII parent',
        args: ['init', 'répertoire ünï/日本/new', '--json'],
        prepare: directories(['répertoire ünï/日本']),
        expect: 'native',
    },
    {
        name: 'init beside non-ASCII entries',
        args: ['init', 'new'],
        prepare: directories(['ünï', 'Café', 'neẃ']),
        expect: 'native',
    },
    { name: 'init target exists', args: ['init', 'sub'], prepare: directories(['sub']), expect: 'native' },
    {
        name: 'init target exists --json',
        args: ['init', 'sub', '--json'],
        prepare: directories(['sub']),
        expect: 'native',
    },
    { name: 'init target is a file', args: ['init', 'erden.lock'], expect: 'native' },
    { name: 'init target is the working directory', args: ['init', '.'], expect: 'native' },
    { name: 'init empty target', args: ['init', ''], expect: 'native' },
    {
        name: 'init target exists by case',
        args: ['init', 'new', '--json'],
        prepare: directories(['NEW']),
        expect: 'native',
    },
    {
        name: 'init target a dangling link',
        args: ['init', 'new'],
        prepare: (project) => symlinkSync('missing', join(project, 'new')),
        expect: 'native',
    },
    { name: 'init parent missing', args: ['init', 'missing/deeper/new'], expect: 'native' },
    { name: 'init parent missing --json', args: ['init', 'missing/new', '--json'], expect: 'native' },
    { name: 'init parent is a file', args: ['init', 'erden.lock/new'], expect: 'native' },
    {
        name: 'init parent through a link',
        args: ['init', 'link/new', '--json'],
        prepare: (project) => symlinkSync('.', join(project, 'link')),
        expect: 'native',
    },
    // Handed off: what the front does not decide.
    { name: 'init non-ASCII target', args: ['init', 'café'], expect: 'node' },
    {
        name: 'init beside a Kelvin sign',
        args: ['init', 'kelvin'],
        prepare: directories(['\u212Aelvin']),
        expect: 'native',
    },
    {
        name: 'init beside Greek question mark and varia',
        args: ['init', 'a;`', '--json'],
        prepare: directories(['A\u037E\u1FEF']),
        expect: 'native',
    },
    {
        name: 'init parent not writable',
        args: ['init', 'ro/new'],
        prepare: directories(['ro'], 0o555),
        expect: 'native',
    },
    {
        name: 'init parent not writable --json',
        args: ['init', 'ro/new', '--json'],
        prepare: directories(['ro'], 0o555),
        expect: 'native',
    },
    { name: 'init target name too long for staging', args: ['init', 'n'.repeat(220)], expect: 'native' },
    { name: 'init target name too long', args: ['init', 'n'.repeat(256), '--json'], expect: 'native' },
    { name: 'init longest staging name', args: ['init', 'n'.repeat(206)], expect: 'native' },
    { name: 'init invalid canonical IRI', args: ['init', 'new', '--canonical-iri', 'not an iri'], expect: 'node' },
    {
        name: 'init URN canonical IRI',
        args: ['init', 'new', '--canonical-iri', 'urn:example:x', '--json'],
        expect: 'node',
    },
    { name: 'init invalid alias', args: ['init', 'new', '--alias', 'Example/Project'], expect: 'node' },
    {
        name: 'init repeated owned prefix',
        args: ['init', 'new', '--owned-prefix', 'https://a.example/x#', '--owned-prefix', 'https://a.example/x#'],
        expect: 'node',
    },
    // The front in a release layout with its own copies of the engines and their resolvers: the toolchain verifies, so
    // the front writes the project itself.
    {
        name: 'init from a release layout',
        args: ['init', 'new'],
        engines: () => {},
        expect: 'native',
    },
    // Usage errors.
    { name: 'init no target', args: ['init'], expect: 'native' },
    { name: 'init no target --json', args: ['init', '--json'], expect: 'native' },
    { name: 'init two targets', args: ['init', 'a', 'b'], expect: 'native' },
    { name: 'init unknown flag', args: ['init', 'new', '--force'], expect: 'native' },
    { name: 'init unsupported format', args: ['init', 'new', '--format', 'xml'], expect: 'native' },
    { name: 'init format case', args: ['init', 'new', '--format', 'JSON', '--json'], expect: 'native' },
    { name: 'init --format twice', args: ['init', 'new', '--format', 'json', '--format', 'toml'], expect: 'native' },
    { name: 'init --json twice', args: ['init', 'new', '--json', '--json'], expect: 'native' },
    { name: 'init --alias without a value', args: ['init', 'new', '--alias'], expect: 'native' },
    { name: 'init --alias before --json', args: ['init', 'new', '--alias', '--json'], expect: 'native' },
    { name: 'init --owned-prefix without a value', args: ['init', 'new', '--owned-prefix'], expect: 'native' },
    {
        name: 'init --canonical-iri twice',
        args: ['init', 'new', '--canonical-iri', 'https://a.example/x', '--canonical-iri', 'https://b.example/y'],
        expect: 'native',
    },
    { name: 'init non-ASCII flag', args: ['init', 'new', '--fürmat'], expect: 'native' },
];
