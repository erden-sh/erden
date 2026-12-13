import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import {
    existsSync,
    mkdirSync,
    mkdtempSync,
    realpathSync,
    rmSync,
    symlinkSync,
    utimesSync,
    writeFileSync,
} from 'node:fs';
import { tmpdir } from 'node:os';
import { delimiter, join, posix, win32 } from 'node:path';
import { test } from 'node:test';

import {
    USER_DIRECTORIES,
    applyEnvironment,
    changedEntries,
    otherTestRuns,
    snapshotDirectories,
    toolchainEnvironment,
    userErdenDirectories,
} from '../lib/isolated-home.mjs';

const helper = new URL('../lib/isolated-home.mjs', import.meta.url).href;

/** A fresh directory for one test, removed when `use` returns. */
function withScratch(use) {
    // Canonical, as snapshotDirectories reports it: on macOS the temporary directory is under /var, a link to /private/var.
    const root = realpathSync(mkdtempSync(join(tmpdir(), 'erden-isolated-home-test-')));
    try {
        return use(root);
    } finally {
        rmSync(root, { recursive: true, force: true });
    }
}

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
    const runHome = join(tmpdir(), 'erden-isolated-home-test-run');
    const script = `
        import { isolateProcessHome } from ${JSON.stringify(helper)};
        console.log(isolateProcessHome());
    `;
    const child = spawnSync(process.execPath, ['--input-type=module', '-e', script], {
        encoding: 'utf8',
        env: { ...process.env, ERDEN_ISOLATED_HOME: runHome },
    });
    assert.equal(child.status, 0, child.stderr);
    assert.equal(child.stdout.trim(), runHome);
});

test('the toolchains and the shared build cache keep their locations, and the package caches move out of the home', () => {
    withScratch((root) => {
        const home = join(root, 'home');
        const cacheRoot = join(root, 'tools');
        for (const directory of ['.cargo', '.docker', '.npm', '.nvm', join('.cache', 'sccache')]) {
            mkdirSync(join(home, directory), { recursive: true });
        }
        writeFileSync(join(home, '.gitconfig'), '');
        assert.deepEqual(toolchainEnvironment({}, { home, cacheRoot }), {
            CARGO_HOME: join(home, '.cargo'),
            NVM_DIR: join(home, '.nvm'),
            SCCACHE_DIR: join(home, '.cache', 'sccache'),
            DOCKER_CONFIG: join(home, '.docker'),
            npm_config_cache: join(cacheRoot, 'npm'),
            pnpm_config_cache_dir: join(cacheRoot, 'pnpm'),
        });
    });
});

test('inherited package-manager settings that point into the home are replaced or removed, the kept ones are not', () => {
    withScratch((root) => {
        const home = join(root, 'home');
        const cacheRoot = join(root, 'tools');
        const elsewhere = join(root, 'elsewhere');
        mkdirSync(join(home, '.nvm'), { recursive: true });
        const environment = {
            npm_config_cache: join(home, '.npm'),
            pnpm_config_cache_dir: join(home, '.cache', 'pnpm'),
            NPM_CONFIG_USERCONFIG: join(home, '.npmrc'),
            PNPM_HOME: join(home, '.local', 'share', 'pnpm'),
            YARN_CACHE_FOLDER: join(home, '.yarn'),
            COREPACK_HOME: join(home, '.cache', 'node', 'corepack'),
            XDG_DATA_DIRS: [elsewhere, join(home, '.local', 'share')].join(delimiter),
            XDG_RUNTIME_DIR: join(elsewhere, 'run'),
            XDG_CACHE_HOME: join(home, '.cache'),
            npm_config_node_gyp: join(home, '.nvm', 'node-gyp-bin'),
            npm_config_user_agent: 'pnpm/12',
            pnpm_config_store_dir: join(home, '.local', 'share', 'pnpm', 'store'),
            SCCACHE_DIR: join(home, '.cache', 'sccache'),
            npm_config_registry: 'https://registry.example.test/',
        };
        const changes = toolchainEnvironment(environment, { home, cacheRoot });
        assert.deepEqual(changes, {
            NVM_DIR: join(home, '.nvm'),
            NPM_CONFIG_USERCONFIG: undefined,
            PNPM_HOME: undefined,
            YARN_CACHE_FOLDER: undefined,
            COREPACK_HOME: undefined,
            XDG_DATA_DIRS: undefined,
            npm_config_cache: join(cacheRoot, 'npm'),
            pnpm_config_cache_dir: join(cacheRoot, 'pnpm'),
        });
        const applied = applyEnvironment({ ...environment }, changes);
        assert.equal('PNPM_HOME' in applied, false);
        assert.equal(applied.npm_config_cache, join(cacheRoot, 'npm'));
        assert.equal(applied.pnpm_config_store_dir, environment.pnpm_config_store_dir);
        assert.equal(applied.XDG_CACHE_HOME, environment.XDG_CACHE_HOME);
    });
});

test('the Erden directories are the XDG ones on Linux and macOS and the LOCALAPPDATA one on Windows', () => {
    const home = posix.join(posix.sep, 'erden-test-root', 'home');
    for (const platform of ['linux', 'darwin']) {
        assert.deepEqual(userErdenDirectories({}, home, platform), [
            posix.join(home, '.config', 'erden'),
            posix.join(home, '.cache', 'erden'),
            posix.join(home, '.local', 'share', 'erden'),
        ]);
    }
    const xdg = posix.join(home, 'xdg');
    const environment = {
        XDG_CONFIG_HOME: posix.join(xdg, 'c'),
        XDG_CACHE_HOME: posix.join(xdg, 'k'),
        XDG_DATA_HOME: posix.join(xdg, 'd'),
    };
    assert.deepEqual(userErdenDirectories(environment, home, 'linux'), [
        posix.join(xdg, 'c', 'erden'),
        posix.join(xdg, 'k', 'erden'),
        posix.join(xdg, 'd', 'erden'),
    ]);
    const windowsHome = win32.join('C:\\', 'erden-test-root', 'home');
    assert.deepEqual(userErdenDirectories({}, windowsHome, 'win32'), [
        win32.join(windowsHome, 'AppData', 'Local', 'Erden'),
    ]);
    const local = win32.join('D:\\', 'local');
    assert.deepEqual(userErdenDirectories({ ...environment, LOCALAPPDATA: local }, windowsHome, 'win32'), [
        win32.join(local, 'Erden'),
    ]);
});

test('the snapshot of the Erden directories names what was added, removed or changed', () => {
    withScratch((root) => {
        const cache = join(root, 'cache', 'erden');
        mkdirSync(cache, { recursive: true });
        writeFileSync(join(cache, 'kept'), 'a');
        writeFileSync(join(cache, 'touched'), 'a');
        writeFileSync(join(cache, 'removed'), 'a');
        // An old directory time, so that adding and removing an entry moves it even within one clock tick.
        utimesSync(cache, 1, 1);
        const directories = [cache, join(root, 'absent')];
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
    });
});

test('the snapshot reads an Erden directory that is a symbolic link through it', () => {
    withScratch((root) => {
        const target = join(root, 'other-disk', 'erden');
        mkdirSync(target, { recursive: true });
        utimesSync(target, 1, 1);
        const link = join(root, 'cache-erden');
        // A junction on Windows, which needs no privilege.
        symlinkSync(target, link, process.platform === 'win32' ? 'junction' : 'dir');
        const before = snapshotDirectories([link]);
        writeFileSync(join(target, 'entry.json'), '{}');
        assert.deepEqual(changedEntries(before, snapshotDirectories([link])), [target, join(target, 'entry.json')]);
    });
});

test('the snapshot reports paths under a temporary directory reached through a link, as on macOS, canonically', () => {
    withScratch((root) => {
        // root/var links to root/private/var, as /var does to /private/var on macOS.
        const canonical = join(root, 'private', 'var', 'folders', 'erden');
        mkdirSync(canonical, { recursive: true });
        utimesSync(canonical, 1, 1);
        symlinkSync(join(root, 'private', 'var'), join(root, 'var'), process.platform === 'win32' ? 'junction' : 'dir');
        const throughLink = join(root, 'var', 'folders', 'erden');
        const before = snapshotDirectories([throughLink]);
        writeFileSync(join(throughLink, 'entry.json'), '{}');
        assert.deepEqual(changedEntries(before, snapshotDirectories([throughLink])), [
            canonical,
            join(canonical, 'entry.json'),
        ]);
    });
});

// /proc exists on Linux only, the one platform the gate runs on; elsewhere otherTestRuns finds none.
const linuxOnly = { skip: process.platform !== 'linux' };

test(
    "other worktrees' test runs are read from /proc, and this worktree's and other programs are not",
    linuxOnly,
    () => {
        withScratch((root) => {
            const proc = join(root, 'proc');
            const work = join(root, 'work');
            const other = join(work, 'other');
            const otherGate = join(work, 'other-gate');
            const self = join(work, 'this');
            function processEntry(pid, cwd, argv) {
                mkdirSync(join(proc, String(pid)), { recursive: true });
                writeFileSync(join(proc, String(pid), 'cmdline'), `${argv.join('\0')}\0`);
                symlinkSync(cwd, join(proc, String(pid), 'cwd'));
            }
            const vitest = join(other, 'node_modules', '.bin', 'vitest');
            processEntry(101, other, ['node', vitest, 'run']);
            processEntry(102, otherGate, ['node', 'scripts/gate.mjs', 'test']);
            processEntry(103, self, ['node', 'scripts/gate.mjs', 'test']);
            processEntry(104, join(self, 'apps', 'cli'), ['node', 'vitest', 'run']);
            processEntry(105, other, ['node', 'scripts/vitest-report.mjs']);
            processEntry(106, other, ['bash']);
            mkdirSync(join(proc, '107'));
            writeFileSync(join(proc, 'self'), '');
            assert.deepEqual(
                otherTestRuns(self, proc).sort((left, right) => left.pid - right.pid),
                [
                    { pid: 101, cwd: other, command: `node ${vitest} run` },
                    { pid: 102, cwd: otherGate, command: 'node scripts/gate.mjs test' },
                ],
            );
        });
    },
);
