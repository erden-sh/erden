// The text report of `erden check` (without --json): the front renders it from the native gate's report
// (native-cli/src/commands/check/text.rs) for exactly the projects it checks with --json, and runs the Node.js CLI for
// every other. The Node.js CLI writes the report the same way on a terminal and off one (no color, no width), so the
// terminal and NO_COLOR/FORCE_COLOR cases show the front does too.
import { chmodSync, mkdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';

import { CLI_VERSION, editManifest, FLAG, FLAG_OFF } from '../helpers.mjs';

/** Replaces `from` with `to` in a project file. */
function edit(project, name, from, to) {
    const path = join(project, name);
    const text = readFileSync(path, 'utf8');
    if (!text.includes(from)) {
        throw new Error(`${name} has no ${from}`);
    }
    writeFileSync(path, text.replace(from, to));
}

function twoCodes(project) {
    edit(project, 'question.rq', 'rows == 1', 'rows == 2');
}

/** `tty` runs the command on a pseudo-terminal. */
export const CASES = [
    { name: 'text check pass', args: ['check'], expect: 'native' },
    { name: 'text check pass offline', args: ['check', '--offline'], expect: 'native' },
    { name: 'text check pass, flag set', args: ['check'], env: FLAG, expect: 'native' },
    { name: 'text check pass warm x3', args: ['check', '--offline'], repeat: 3, expect: 'native' },
    { name: 'text check fail', fixture: 'fail', args: ['check'], expect: 'native' },
    { name: 'text check fail warm x2', fixture: 'fail', args: ['check'], repeat: 2, expect: 'native' },
    {
        name: 'text check fail, two failure codes',
        fixture: 'fail',
        prepare: twoCodes,
        args: ['check'],
        expect: 'native',
    },
    {
        name: 'text check pass, question fails alone',
        prepare: twoCodes,
        args: ['check'],
        expect: 'native',
    },
    {
        name: 'text check fail, message to escape',
        fixture: 'fail',
        prepare: (project) =>
            edit(project, 'shapes.ttl', '"a function needs a name"', String.raw`"a function\tneeds a ‮name\\"`),
        args: ['check'],
        expect: 'native',
    },
    {
        name: 'text check fail, property without a domain',
        prepare: (project) =>
            edit(
                project,
                'ontology.ttl',
                'gate:moduleName a owl:DatatypeProperty ;\n    rdfs:domain gate:Module ;',
                'gate:moduleName a owl:DatatypeProperty ;',
            ),
        args: ['check'],
        expect: 'native',
    },
    { name: 'text check pass, cross-warm', args: ['check', '--offline'], prewarm: true, expect: 'native' },
    { name: 'text check fail, cross-warm', fixture: 'fail', args: ['check'], prewarm: true, expect: 'native' },
    {
        name: 'text check from a subdirectory',
        prepare: (project) => mkdirSync(join(project, 'sub')),
        cwd: 'project/sub',
        args: ['check'],
        expect: 'native',
    },
    { name: 'text check project dir', cwd: '.', args: ['check', 'project'], expect: 'native' },
    {
        name: 'text check --config',
        cwd: '.',
        args: ['check', '--config', 'project/erden.config.json'],
        expect: 'native',
    },
    { name: 'text check-native pass', args: ['check-native'], expect: 'native' },
    { name: 'text check-native fail', fixture: 'fail', args: ['check-native', '--offline'], expect: 'native' },
    { name: 'text check NO_COLOR', fixture: 'fail', args: ['check'], env: { NO_COLOR: '1' }, expect: 'native' },
    {
        name: 'text check FORCE_COLOR',
        fixture: 'fail',
        args: ['check'],
        env: { FORCE_COLOR: '3', COLUMNS: '40', TERM: 'xterm-256color' },
        expect: 'native',
    },
    { name: 'text check pass on a terminal', args: ['check'], tty: true, expect: 'native' },
    {
        name: 'text check fail on a terminal',
        fixture: 'fail',
        args: ['check'],
        tty: true,
        env: { TERM: 'xterm-256color', COLUMNS: '40' },
        expect: 'native',
    },
    // Everything below is the Node.js CLI's.
    { name: 'text check flag off', args: ['check'], env: FLAG_OFF, expect: 'node' },
    { name: 'text check fail, flag off', fixture: 'fail', args: ['check'], env: FLAG_OFF, expect: 'node' },
    {
        name: 'text check unsorted owned prefixes',
        prepare: (project) =>
            editManifest(project, (manifest) => {
                manifest.ownedIriPrefixes = ['https://example.invalid/z#', ...manifest.ownedIriPrefixes];
            }),
        args: ['check'],
        env: FLAG,
        expect: 'node',
    },
    {
        name: 'text check missing lock',
        prepare: (project) => rmSync(join(project, 'erden.lock')),
        args: ['check'],
        expect: 'node',
    },
    { name: 'text check missing manifest', fixture: null, args: ['check'], expect: 'node' },
    {
        name: 'text check manifest mode 0664',
        prepare: (project) => chmodSync(join(project, 'erden.config.json'), 0o664),
        args: ['check'],
        expect: 'node',
    },
    {
        name: 'text check limit set',
        args: ['check'],
        env: { ERDEN_REASONER_MAX_WALL_TIME_MS: '30000' },
        expect: 'node',
    },
    {
        name: 'text check manifest with registry',
        prepare: (project) =>
            editManifest(project, (manifest) => {
                manifest.registry = 'https://registry.erden.sh';
            }),
        args: ['check'],
        expect: 'node',
    },
    { name: 'text check two directories', args: ['check', 'a', 'b'], expect: 'node' },
    { name: 'text check unknown flag', args: ['check', '--fast'], expect: 'node' },
    { name: 'text check --offline twice', args: ['check', '--offline', '--offline'], expect: 'node' },
    { name: 'text check --config without value', args: ['check', '--config'], expect: 'node' },
    {
        name: 'text check flag invalid',
        args: ['check'],
        env: { ERDEN_FUTURE_FLAGS: 'nativeGate=maybe' },
        expect: 'node',
    },
    {
        name: 'text check-native --config other name',
        args: ['check-native', '--config', 'other.json'],
        expect: 'node',
    },
];

/** This CLI's release channel, as installation.ts names it, and the other one. */
const CHANNEL = /-rc\.\d+$/u.test(CLI_VERSION) ? 'canary' : 'stable';
const OTHER_CHANNEL = CHANNEL === 'canary' ? 'stable' : 'canary';

/** update-check.json as updates.ts writes it. */
function updateCheck(checkedAt, latest, channel = CHANNEL) {
    return `{\n    "schema": "erden.update-check/v1",\n    "checkedAt": ${String(checkedAt)},\n    "channel": "${channel}",\n    "latest": ${latest === null ? 'null' : `"${latest}"`}\n}\n`;
}

/**
 * Session cases with a text check: on a terminal, the first run without --json shows the telemetry notice before the
 * report (off a terminal nothing is shown or kept). On a terminal, a release install also shows the stored update notice after the output, with --json too, but not in the
 * run that shows the telemetry notice (`notices`: in which runs the Node.js CLI shows it, checked by diff.mjs), for each
 * state of the stored update check.
 */
export const SESSION_CASES = [
    // Telemetry and its notice are for runs a person watches, on a terminal: off one, neither side shows or keeps
    // anything, and the notice waits for the first run on a terminal.
    { name: 'session text check off the terminal (no notice)', runs: [['check-native'], ['check']] },
    { name: 'session text check first run (notice)', runs: [['check-native']], tty: true },
    {
        name: 'session text check after a --json run',
        runs: [['check-native', '--json'], ['check-native']],
        tty: true,
    },
    { name: 'session text check counted', runs: [['--version'], ['check']], tty: true },
    {
        name: 'session text check, update notice on a terminal',
        runs: [['--version'], ['check-native']],
        tty: true,
        update: updateCheck(1, '0.9.0'),
        notices: [false, true],
    },
    {
        name: 'session text check, update notice, check',
        runs: [['--version'], ['check']],
        tty: true,
        update: updateCheck(1, '0.9.0'),
        notices: [false, true],
    },
    {
        name: 'session text check, update notice, --json',
        runs: [['--version'], ['check', '--json']],
        tty: true,
        update: updateCheck(1, '0.9.0'),
        notices: [false, true],
    },
    {
        name: 'session text check, update checked today',
        runs: [['--version'], ['check']],
        tty: true,
        update: updateCheck(Date.now(), '0.9.0'),
        notices: [false, true],
    },
    {
        name: 'session text check, update to the same version',
        runs: [['--version'], ['check']],
        tty: true,
        update: updateCheck(1, CLI_VERSION),
        notices: [false, false],
    },
    {
        name: 'session text check, update check stale without a version',
        runs: [['--version'], ['check']],
        tty: true,
        update: updateCheck(1, null),
        notices: [false, false],
    },
    {
        name: 'session text check, update check of another channel',
        runs: [['--version'], ['check']],
        tty: true,
        update: updateCheck(1, '0.9.0', OTHER_CHANNEL),
        notices: [false, false],
    },
    {
        name: 'session text check, update check corrupt',
        runs: [['--version'], ['check']],
        tty: true,
        update: '{"schema": "erden.update-check/v1", "checkedAt": "yesterday"',
        notices: [false, false],
    },
    {
        name: 'session text check, update notice off',
        runs: [['--version'], ['check']],
        tty: true,
        env: { ERDEN_NO_UPDATE_NOTIFIER: '1' },
        update: updateCheck(1, '0.9.0'),
        notices: [false, false],
    },
    {
        name: 'session text check, update notice off the terminal',
        runs: [['--version'], ['check']],
        update: updateCheck(1, '0.9.0'),
        notices: [false, false],
    },
];
