// The `check` and `check-native` cases (native-cli/src/commands/check.rs).
import { chmodSync, copyFileSync, mkdirSync, readFileSync, rmSync, symlinkSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';

import { CLI_VERSION, editManifest, FLAG, FLAG_OFF, futureFlags, GATE, WHEN_READ } from '../helpers.mjs';

export const CASES = [
    // The nativeGate flag is on by default: the front answers without ERDEN_FUTURE_FLAGS.
    { name: 'check pass, flag on by default', args: ['check', '--offline', '--json'], expect: 'native' },
    { name: 'check fail, flag on by default', fixture: 'fail', args: ['check', '--json'], expect: 'native' },
    {
        name: 'check, other flags only in the environment',
        args: ['check', '--json'],
        env: { ERDEN_FUTURE_FLAGS: 'laterFlag' },
        expect: 'native',
    },
    {
        name: 'check manifest requires this release',
        prepare: (project) =>
            editManifest(project, (manifest) => {
                // A canary's own version is a prerelease, which the front hands on; it reads its release's manifests.
                manifest.requires = { cli: CLI_VERSION.replace(/-rc\.\d+$/u, '') };
            }),
        args: ['check', '--json'],
        expect: 'native',
    },
    // The manifest's futureFlags, read from 0.4.0 (before that, both sides refuse the manifest as cli-too-old).
    {
        name: 'check manifest flag on',
        prepare: futureFlags({ nativeGate: true }),
        args: ['check', '--json'],
        expect: WHEN_READ,
    },
    {
        name: 'check manifest other flags only',
        prepare: futureFlags({ laterFlag: true }),
        args: ['check', '--json'],
        expect: WHEN_READ,
    },
    {
        name: 'check manifest flag off, environment on',
        prepare: futureFlags({ nativeGate: false }),
        args: ['check', '--json'],
        env: FLAG,
        expect: WHEN_READ,
    },
    { name: 'check pass', args: ['check', '--json'], env: FLAG, expect: 'native' },
    { name: 'check pass offline', args: ['check', '--offline', '--json'], env: FLAG, expect: 'native' },
    { name: 'check pass warm x3', args: ['check', '--offline', '--json'], env: FLAG, repeat: 3, expect: 'native' },
    { name: 'check fail', fixture: 'fail', args: ['check', '--json'], env: FLAG, expect: 'native' },
    { name: 'check fail warm x2', fixture: 'fail', args: ['check', '--json'], env: FLAG, repeat: 2, expect: 'native' },
    {
        name: 'check fail, two failure codes',
        fixture: 'fail',
        prepare: (project) => {
            const path = join(project, 'question.rq');
            writeFileSync(path, readFileSync(path, 'utf8').replace('rows == 1', 'rows == 2'));
        },
        args: ['check', '--json'],
        env: FLAG,
        expect: 'native',
    },
    {
        name: 'check pass, cross-warm',
        args: ['check', '--offline', '--json'],
        env: FLAG,
        prewarm: true,
        expect: 'native',
    },
    {
        name: 'check fail, cross-warm',
        fixture: 'fail',
        args: ['check', '--offline', '--json'],
        env: FLAG,
        prewarm: true,
        expect: 'native',
    },
    {
        name: 'check from a subdirectory',
        prepare: (project) => mkdirSync(join(project, 'sub')),
        cwd: 'project/sub',
        args: ['check', '--json'],
        env: FLAG,
        expect: 'native',
    },
    { name: 'check project dir', cwd: '.', args: ['check', 'project', '--json'], env: FLAG, expect: 'native' },
    {
        name: 'check --config',
        cwd: '.',
        args: ['check', '--config', 'project/erden.config.json', '--json'],
        env: FLAG,
        expect: 'native',
    },
    { name: 'check-native pass', args: ['check-native', '--json'], expect: 'native' },
    { name: 'check-native fail', fixture: 'fail', args: ['check-native', '--offline', '--json'], expect: 'native' },
    {
        name: 'check sorted owned prefixes',
        prepare: (project) =>
            editManifest(project, (manifest) => {
                manifest.ownedIriPrefixes = [...manifest.ownedIriPrefixes, 'https://example.invalid/z#'];
            }),
        args: ['check', '--json'],
        env: FLAG,
        expect: 'native',
    },
    {
        name: 'check upper-case host',
        prepare: (project) =>
            editManifest(project, (manifest) => {
                manifest.canonicalIri = manifest.canonicalIri.replace('example.invalid', 'Example.Invalid');
            }),
        args: ['check', '--json'],
        env: FLAG,
        expect: 'native',
    },
    // Everything below is the Node.js CLI's. The front verifies the engines beside the project inspection, so in the
    // cases it hands off after that (no project here; unsorted prefixes and the manifest's flag below), the state
    // comparison checks that it wrote no verification record before handing off.
    { name: 'check outside a project', fixture: null, args: ['check', '--json'], env: FLAG, expect: 'node' },
    {
        name: 'check unsorted owned prefixes',
        prepare: (project) =>
            editManifest(project, (manifest) => {
                manifest.ownedIriPrefixes = ['https://example.invalid/z#', ...manifest.ownedIriPrefixes];
            }),
        args: ['check', '--json'],
        env: FLAG,
        expect: 'node',
    },
    {
        name: 'check flag off in the environment',
        args: ['check', '--offline', '--json'],
        env: FLAG_OFF,
        expect: 'node',
    },
    {
        name: 'check fail, flag off in the environment',
        fixture: 'fail',
        args: ['check', '--json'],
        env: { ERDEN_FUTURE_FLAGS: 'laterFlag, nativeGate=false' },
        expect: 'node',
    },
    {
        name: 'check manifest flag off',
        prepare: futureFlags({ nativeGate: false }),
        args: ['check', '--json'],
        expect: 'node',
    },
    {
        name: 'check manifest flag on, environment off',
        prepare: futureFlags({ nativeGate: true }),
        args: ['check', '--json'],
        env: FLAG_OFF,
        expect: 'node',
    },
    {
        name: 'check manifest flags without requires',
        prepare: futureFlags({ nativeGate: true }, null),
        args: ['check', '--json'],
        expect: 'node',
    },
    {
        name: 'check manifest flag not a boolean',
        prepare: futureFlags({ nativeGate: 'yes' }),
        args: ['check', '--json'],
        expect: 'node',
    },
    {
        name: 'check manifest requires a newer release',
        prepare: (project) =>
            editManifest(project, (manifest) => {
                manifest.requires = { cli: '99.0.0' };
            }),
        args: ['check', '--json'],
        expect: 'node',
    },
    {
        name: 'check flag invalid',
        args: ['check', '--json'],
        env: { ERDEN_FUTURE_FLAGS: 'nativeGate=maybe' },
        expect: 'node',
    },
    {
        name: 'check without a cache directory',
        args: ['check', '--json'],
        env: { ...FLAG, XDG_CACHE_HOME: 'relative-cache' },
        expect: 'node',
    },
    // ERDEN_NATIVE_GATE, whatever it names (an empty value included), leaves the check to the Node.js CLI, which runs
    // the gate it names or reports it unavailable.
    {
        name: 'check with ERDEN_NATIVE_GATE',
        args: ['check', '--json'],
        env: { ...FLAG, ERDEN_NATIVE_GATE: GATE },
        expect: 'node',
    },
    {
        name: 'check-native with ERDEN_NATIVE_GATE naming no file',
        args: ['check-native', '--json'],
        env: { ERDEN_NATIVE_GATE: '/nonexistent/erden-gate' },
        expect: 'node',
    },
    {
        name: 'check with ERDEN_NATIVE_GATE empty',
        args: ['check', '--json'],
        env: { ...FLAG, ERDEN_NATIVE_GATE: '' },
        expect: 'node',
    },
    {
        name: 'check limit at its default',
        args: ['check', '--json'],
        env: { ...FLAG, ERDEN_REASONER_MAX_WALL_TIME_MS: '30000' },
        expect: 'node',
    },
    {
        name: 'check limit invalid',
        args: ['check', '--json'],
        env: { ...FLAG, ERDEN_REASONER_MAX_WALL_TIME_MS: 'soon' },
        expect: 'node',
    },
    {
        name: 'check manifest mode 0664',
        prepare: (project) => chmodSync(join(project, 'erden.config.json'), 0o664),
        args: ['check', '--json'],
        env: FLAG,
        expect: 'node',
    },
    {
        name: 'check lock mode 0600',
        prepare: (project) => chmodSync(join(project, 'erden.lock'), 0o600),
        args: ['check', '--json'],
        env: FLAG,
        expect: 'node',
    },
    {
        name: 'check residue',
        prepare: (project) => writeFileSync(join(project, '.erden.dependencies.transaction.json'), '{}\n'),
        args: ['check', '--json'],
        env: FLAG,
        expect: 'node',
    },
    {
        name: 'check stale lock',
        prepare: (project) => {
            const path = join(project, 'erden.lock');
            writeFileSync(path, readFileSync(path, 'utf8').replace('version: "1.0.0"', 'version: "1.0.1"'));
        },
        args: ['check', '--json'],
        env: FLAG,
        expect: 'node',
    },
    {
        name: 'check missing lock',
        prepare: (project) => rmSync(join(project, 'erden.lock')),
        args: ['check', '--json'],
        env: FLAG,
        expect: 'node',
    },
    { name: 'check missing manifest', fixture: null, args: ['check', '--json'], env: FLAG, expect: 'node' },
    {
        name: 'check through a symlinked ancestor',
        prepare: (project) => symlinkSync(project, join(project, '..', 'link')),
        cwd: '.',
        args: ['check', 'link', '--json'],
        env: FLAG,
        expect: 'node',
    },
    {
        name: 'check manifest with registry',
        prepare: (project) =>
            editManifest(project, (manifest) => {
                manifest.registry = 'https://registry.erden.sh';
            }),
        args: ['check', '--json'],
        env: FLAG,
        expect: 'node',
    },
    {
        name: 'check manifest with a byte order mark',
        prepare: (project) => {
            const path = join(project, 'erden.config.json');
            writeFileSync(path, `\uFEFF${readFileSync(path, 'utf8')}`);
        },
        args: ['check', '--json'],
        env: FLAG,
        expect: 'node',
    },
    {
        name: 'check manifest without title',
        prepare: (project) =>
            editManifest(project, (manifest) => {
                delete manifest.title;
            }),
        args: ['check', '--json'],
        env: FLAG,
        // The gate checks a manifest without a title since batch 2 (c0ab39b), as the CLI does.
        expect: 'native',
    },
    {
        name: 'check --config other name',
        prepare: (project) => copyFileSync(join(project, 'erden.config.json'), join(project, 'other.json')),
        args: ['check', '--config', 'other.json', '--json'],
        env: FLAG,
        expect: 'node',
    },
    { name: 'check unknown flag', args: ['check', '--fast', '--json'], env: FLAG, expect: 'node' },
    { name: 'check --config without value', args: ['check', '--config', '--json'], env: FLAG, expect: 'node' },
    { name: 'check two directories', args: ['check', 'a', 'b', '--json'], env: FLAG, expect: 'node' },
    { name: 'check --json twice', args: ['check', '--json', '--json'], env: FLAG, expect: 'node' },
    {
        name: 'check-native --config other name',
        args: ['check-native', '--config', 'other.json', '--json'],
        expect: 'node',
    },
];
