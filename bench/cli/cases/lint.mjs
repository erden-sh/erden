// The `lint` cases (native-cli/src/commands/lint.rs). The front answers the usage errors and a manifest the lint
// cannot find; linting a project it finds is the Node.js CLI's.
import { mkdirSync, symlinkSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';

function files(names) {
    return (project) => {
        for (const name of names) {
            writeFileSync(join(project, name), '{}\n');
        }
    };
}

function directories(names) {
    return (project) => {
        for (const name of names) {
            mkdirSync(join(project, name), { recursive: true });
        }
    };
}

export const CASES = [
    { name: 'lint', args: ['lint'], expect: 'node' },
    { name: 'lint --json', args: ['lint', '--json'], expect: 'node' },
    { name: 'lint from a subdirectory', args: ['lint', 'sub'], prepare: directories(['sub']), expect: 'node' },
    { name: 'lint --config the manifest', args: ['lint', '--config', 'erden.config.json'], expect: 'node' },
    { name: 'lint no manifest', args: ['lint'], fixture: null, expect: 'native' },
    { name: 'lint no manifest --json', args: ['lint', '--json'], fixture: null, expect: 'native' },
    {
        name: 'lint no manifest with a release version',
        args: ['lint', '--release-version', '1.2.3-rc.1+build.5'],
        fixture: null,
        expect: 'native',
    },
    { name: 'lint missing project directory', args: ['lint', 'missing/deeper'], fixture: null, expect: 'native' },
    {
        name: 'lint project directory is a file',
        args: ['lint', 'notes.txt'],
        fixture: null,
        prepare: files(['notes.txt']),
        expect: 'native',
    },
    {
        name: 'lint manifest is a directory',
        args: ['lint'],
        fixture: null,
        prepare: directories(['erden.config.json']),
        expect: 'native',
    },
    {
        name: 'lint ambiguous manifests',
        args: ['lint', '--json'],
        fixture: null,
        prepare: files(['erden.config.toml', 'erden.config.json', 'erden.config.yml']),
        expect: 'native',
    },
    {
        name: 'lint ambiguous manifests above',
        args: ['lint', 'a/b'],
        fixture: null,
        prepare: (project) => {
            directories(['a/b'])(project);
            files(['a/erden.config.yaml', 'a/erden.config.jsonc'])(project);
        },
        expect: 'native',
    },
    {
        name: 'lint dangling manifest link',
        args: ['lint'],
        fixture: null,
        prepare: (project) => symlinkSync('missing.json', join(project, 'erden.config.json')),
        expect: 'native',
    },
    {
        name: 'lint non-ASCII project directory',
        args: ['lint', 'café ünï/日本'],
        fixture: null,
        prepare: directories(['café ünï/日本']),
        expect: 'native',
    },
    {
        name: 'lint control characters in the project directory',
        args: ['lint', 'tab\there\\back‮slash'],
        fixture: null,
        prepare: directories(['tab\there\\back‮slash']),
        expect: 'native',
    },
    { name: 'lint --config missing', args: ['lint', '--config', 'missing.json'], fixture: null, expect: 'native' },
    { name: 'lint --config a directory', args: ['lint', '--config', '.'], fixture: null, expect: 'native' },
    {
        name: 'lint --config unsupported extension',
        args: ['lint', '--config', 'notes.txt'],
        fixture: null,
        prepare: files(['notes.txt']),
        expect: 'native',
    },
    {
        name: 'lint --config non-ASCII missing',
        args: ['lint', '--config', 'ünï/erden.config.json', '--json'],
        expect: 'native',
    },
    { name: 'lint --json twice', args: ['lint', '--json', '--json'], expect: 'native' },
    { name: 'lint --config without a value', args: ['lint', '--config'], expect: 'native' },
    { name: 'lint --config before a flag', args: ['lint', '--config', '--json'], expect: 'native' },
    { name: 'lint --config twice', args: ['lint', '--config', 'a.json', '--config', 'b.json'], expect: 'native' },
    { name: 'lint --release-version inexact', args: ['lint', '--release-version', '1.2'], expect: 'native' },
    {
        name: 'lint --release-version with v',
        args: ['lint', '--release-version', 'v1.2.3', '--json'],
        expect: 'native',
    },
    { name: 'lint --release-version without a value', args: ['lint', '--release-version'], expect: 'native' },
    { name: 'lint unknown flag', args: ['lint', '--fix'], expect: 'native' },
    { name: 'lint unknown flag --json', args: ['lint', '--json', '-q'], expect: 'native' },
    { name: 'lint two project directories', args: ['lint', 'a', 'b'], expect: 'native' },
    {
        name: 'lint project directory with --config',
        args: ['lint', 'a', '--config', 'erden.config.json'],
        expect: 'native',
    },
];
