import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { existsSync, mkdirSync, mkdtempSync, rmSync, utimesSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { test } from 'node:test';

import { USER_DIRECTORIES, changedEntries, snapshotDirectories, userErdenDirectories } from '../lib/isolated-home.mjs';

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
