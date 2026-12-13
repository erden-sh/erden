import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { existsSync, mkdirSync, mkdtempSync, rmSync, symlinkSync, utimesSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { test } from 'node:test';

import {
    USER_DIRECTORIES,
    attributeChanges,
    changedEntries,
    otherTestRuns,
    snapshotDirectories,
    userErdenDirectories,
} from '../lib/isolated-home.mjs';

const helper = new URL('../lib/isolated-home.mjs', import.meta.url).href;

test('a script that isolates its home sends every user directory there and removes it on exit', () => {
    const script = `
        import { isolateProcessHome } from ${JSON.stringify(helper)};
        const root = isolateProcessHome();
        const nested = isolateProcessHome();
        console.log(JSON.stringify({ root, nested, env: process.env }));
    `;
    const child = spawnSync(process.execPath, ['--input-type=module', '-e', script], {
        encoding: 'utf8',
        env: { ...process.env, ERDEN_ISOLATED_HOME: '' },
    });
    assert.equal(child.status, 0, child.stderr);
    const { root, nested, env } = JSON.parse(child.stdout);
    assert.equal(nested, root);
    assert.equal(env.ERDEN_ISOLATED_HOME, root);
    for (const [name, directory] of Object.entries(USER_DIRECTORIES)) {
        assert.equal(env[name], join(root, directory), name);
    }
    assert.equal(existsSync(root), false);
});

test('a script started by an isolated run keeps that run home', () => {
    const script = `
        import { isolateProcessHome } from ${JSON.stringify(helper)};
        console.log(isolateProcessHome());
    `;
    const child = spawnSync(process.execPath, ['--input-type=module', '-e', script], {
        encoding: 'utf8',
        env: { ...process.env, ERDEN_ISOLATED_HOME: '/var/empty/run-home' },
    });
    assert.equal(child.status, 0, child.stderr);
    assert.equal(child.stdout.trim(), '/var/empty/run-home');
});

test('the snapshot of the Erden directories names what was added, removed or changed', () => {
    const home = mkdtempSync(join(tmpdir(), 'erden-isolated-home-test-'));
    try {
        const directories = userErdenDirectories({}, home);
        assert.deepEqual(directories, [
            join(home, '.config', 'erden'),
            join(home, '.cache', 'erden'),
            join(home, '.local', 'share', 'erden'),
        ]);
        const cache = directories[1];
        mkdirSync(cache, { recursive: true });
        writeFileSync(join(cache, 'kept'), 'a');
        writeFileSync(join(cache, 'touched'), 'a');
        writeFileSync(join(cache, 'removed'), 'a');
        // An old directory time, so that adding and removing an entry moves it even within one clock tick.
        utimesSync(cache, 1, 1);
        const before = snapshotDirectories(directories);
        assert.deepEqual(changedEntries(before, snapshotDirectories(directories)), []);
        utimesSync(join(cache, 'touched'), 1, 1);
        rmSync(join(cache, 'removed'));
        writeFileSync(join(cache, 'added'), 'a');
        assert.deepEqual(changedEntries(before, snapshotDirectories(directories)), [
            cache,
            join(cache, 'added'),
            join(cache, 'removed'),
            join(cache, 'touched'),
        ]);
    } finally {
        rmSync(home, { recursive: true, force: true });
    }
});

test("other worktrees' test runs are read from /proc, and this worktree's and other programs are not", () => {
    const proc = mkdtempSync(join(tmpdir(), 'erden-isolated-home-proc-'));
    try {
        function processEntry(pid, cwd, argv) {
            mkdirSync(join(proc, String(pid)));
            writeFileSync(join(proc, String(pid), 'cmdline'), `${argv.join('\0')}\0`);
            symlinkSync(cwd, join(proc, String(pid), 'cwd'));
        }
        processEntry(101, '/var/empty/work/other', ['node', '/var/empty/work/other/node_modules/.bin/vitest', 'run']);
        processEntry(102, '/var/empty/work/other-gate', ['node', 'scripts/gate.mjs', 'test']);
        processEntry(103, '/var/empty/work/this', ['node', 'scripts/gate.mjs', 'test']);
        processEntry(104, '/var/empty/work/this/apps/cli', ['node', 'vitest', 'run']);
        processEntry(105, '/var/empty/work/other', ['node', 'scripts/vitest-report.mjs']);
        processEntry(106, '/var/empty/work/other', ['bash']);
        mkdirSync(join(proc, '107'));
        writeFileSync(join(proc, 'self'), '');
        assert.deepEqual(
            otherTestRuns('/var/empty/work/this', proc).sort((left, right) => left.pid - right.pid),
            [
                {
                    pid: 101,
                    cwd: '/var/empty/work/other',
                    command: 'node /var/empty/work/other/node_modules/.bin/vitest run',
                },
                { pid: 102, cwd: '/var/empty/work/other-gate', command: 'node scripts/gate.mjs test' },
            ],
        );
    } finally {
        rmSync(proc, { recursive: true, force: true });
    }
});

test('every change is this run when no other worktree ran a test run during it', () => {
    const changed = ['/var/empty/home/.local/share/erden/store/v1/registrations/a.json'];
    assert.deepEqual(attributeChanges({ changed, ownRoots: ['/var/empty/work/this'], otherRuns: [], read: () => '' }), {
        ours: changed,
        theirs: [],
        others: [],
    });
});

test('with other runs going, a change is this run only when its name or content names this run', () => {
    const registrations = '/var/empty/home/.local/share/erden/store/v1/registrations';
    const contents = {
        [`${registrations}/mine.json`]: '{"projectRoot":"/var/empty/tmp/erden-gate-home-abc/project"}',
        [`${registrations}/theirs.json`]: '{"projectRoot":"/var/empty/tmp/erden-cli-xyz/project"}',
    };
    const changed = [
        registrations,
        `${registrations}/mine.json`,
        `${registrations}/theirs.json`,
        '/var/empty/home/.cache/erden/var/empty/work/this/entry.json',
        '/var/empty/home/.cache/erden/removed.json',
    ];
    const attributed = attributeChanges({
        changed,
        ownRoots: ['/var/empty/work/this', '/var/empty/tmp/erden-gate-home-abc'],
        otherRuns: [
            { pid: 2, cwd: '/var/empty/work/other', command: 'node vitest run' },
            { pid: 1, cwd: '/var/empty/work/other', command: 'node scripts/gate.mjs test' },
        ],
        read: (path) => contents[path] ?? null,
    });
    assert.deepEqual(attributed, {
        ours: [`${registrations}/mine.json`, '/var/empty/home/.cache/erden/var/empty/work/this/entry.json'],
        theirs: [registrations, `${registrations}/theirs.json`, '/var/empty/home/.cache/erden/removed.json'],
        others: ['/var/empty/work/other'],
    });
});
