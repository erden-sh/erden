import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import {
    chmodSync,
    existsSync,
    mkdirSync,
    mkdtempSync,
    readdirSync,
    realpathSync,
    rmSync,
    symlinkSync,
    utimesSync,
    writeFileSync,
} from 'node:fs';
import { tmpdir, userInfo } from 'node:os';
import { dirname, join, posix, win32 } from 'node:path';
import { test } from 'node:test';

import {
    USER_DIRECTORIES,
    checkStartupOptions,
    nodeOptionsWords,
    changedEntries,
    installedPnpmStore,
    otherTestRuns,
    replaceEnvironment,
    snapshotDirectories,
    testEnvironment,
    userDirectoriesUnder,
    userErdenDirectories,
    isolatedEnvironment,
    workerEnvironment,
    assertOutsideErdenDirectories,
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

test("Windows' application data directories sit in the isolated home where Windows' known folders expect them", () => {
    // Windows resolves Roaming and Local AppData through %USERPROFILE%\AppData and fails when they are missing, and turbo's
    // global configuration lookup then fails the build; turbo is also pointed at an isolated configuration directory.
    function directory(name) {
        return join('isolated', USER_DIRECTORIES[name]);
    }
    assert.equal(directory('APPDATA'), join(directory('USERPROFILE'), 'AppData', 'Roaming'));
    assert.equal(directory('LOCALAPPDATA'), join(directory('USERPROFILE'), 'AppData', 'Local'));
    assert.equal(directory('TURBO_CONFIG_DIR_PATH'), join(directory('XDG_CONFIG_HOME'), 'turborepo'));
});

test('a script started by an isolated run keeps that run home, and only when the home variables name it', () => {
    withScratch((root) => {
        const runHome = join(root, 'run');
        const script = `
            import { isolateProcessHome } from ${JSON.stringify(helper)};
            console.log(isolateProcessHome());
        `;
        const homes = Object.fromEntries(Object.entries(USER_DIRECTORIES).map(([name, d]) => [name, join(runHome, d)]));
        const kept = spawnSync(process.execPath, ['--input-type=module', '-e', script], {
            encoding: 'utf8',
            env: { ...process.env, ...homes, ERDEN_ISOLATED_HOME: runHome },
        });
        assert.equal(kept.status, 0, kept.stderr);
        assert.equal(kept.stdout.trim(), runHome);
        // A run home the home variables do not name is no run's: the script makes its own.
        const claimed = spawnSync(process.execPath, ['--input-type=module', '-e', script], {
            encoding: 'utf8',
            env: { ...process.env, ERDEN_ISOLATED_HOME: runHome, HOME: join(root, 'real') },
        });
        assert.equal(claimed.status, 0, claimed.stderr);
        assert.notEqual(claimed.stdout.trim(), runHome);
    });
});

/** A `kind` for testEnvironment that answers from a list, so that the tests need no such files (or a Windows host). */
function kinds(directories, files = []) {
    return (path) => (directories.includes(path) ? 'directory' : files.includes(path) ? 'file' : undefined);
}

test('the toolchains and the shared build cache keep their locations, and the package caches move out of the home', () => {
    withScratch((root) => {
        const home = join(root, 'home');
        const cacheRoot = join(root, 'tools');
        for (const directory of ['.cargo', '.docker', '.npm', '.nvm', join('.cache', 'sccache')]) {
            mkdirSync(join(home, directory), { recursive: true });
        }
        writeFileSync(join(home, '.gitconfig'), '');
        assert.deepEqual(testEnvironment({}, { home, cacheRoot, root: join(root, 'worktree') }), {
            CARGO_HOME: join(home, '.cargo'),
            NVM_DIR: join(home, '.nvm'),
            SCCACHE_DIR: join(home, '.cache', 'sccache'),
            DOCKER_CONFIG: join(home, '.docker'),
            npm_config_cache: join(cacheRoot, 'npm'),
            npm_config_logs_dir: join(cacheRoot, 'npm', '_logs'),
            pnpm_config_cache_dir: join(cacheRoot, 'pnpm'),
            COREPACK_HOME: join(cacheRoot, 'corepack'),
            COREPACK_ENABLE_DOWNLOAD_PROMPT: '0',
        });
    });
});

test('the environment is built from scratch: only listed names are kept, whatever their values', () => {
    const base = posix.join(posix.sep, 'erden-test-root');
    const home = posix.join(base, 'home dir');
    const cacheRoot = posix.join(base, 'worktree', 'tools');
    const nvm = posix.join(home, '.nvm');
    const temporary = posix.join(base, 'tmp dir');
    const reasoner = posix.join(base, 'worktree', 'erden-reasoner');
    const source = {
        // Kept.
        PATH: [posix.join(nvm, 'bin'), 'node_modules/.bin', posix.join(base, 'bin')].join(':'),
        LANG: 'C.UTF-8',
        CI: 'true',
        DO_NOT_TRACK: '1',
        NVM_DIR: posix.join(nvm, 'versions', '..'),
        SCCACHE_DIR: posix.join(home, '.cache', 'sccache'),
        pnpm_config_store_dir: posix.join(base, 'pnpm-store'),
        ERDEN_REASONER_BIN: reasoner,
        TMPDIR: temporary,
        VITEST_POOL_ID: '1',
        // Dropped, whatever they name: settings that write, relative paths into the home, credentials, user directories.
        npm_config_logs_dir: '../../home dir/.npm-logs',
        npm_config_cache: posix.join(home, '.npm'),
        NPM_CONFIG_USERCONFIG: posix.join(home, '.npmrc'),
        npm_config_registry: 'https://registry.example.test/',
        npm_execpath: posix.join(nvm, 'pnpm.cjs'),
        pnpm_config_cache_dir: posix.join(home, '.cache', 'pnpm'),
        PNPM_HOME: posix.join(base, 'pnpm'),
        COREPACK_HOME: 'corepack',
        COREPACK_NPM_REGISTRY: 'https://registry.example.test/',
        YARN_CACHE_FOLDER: posix.join(home, '.yarn'),
        XDG_DATA_DIRS: posix.join(home, '.local', 'share'),
        XDG_RUNTIME_DIR: posix.join(base, 'run'),
        GIT_DIR: posix.join(home, 'repository', '.git'),
        NODE_OPTIONS: `--require ${posix.join(home, 'hook.js')}`,
        GH_TOKEN: 'token',
        SOME_TOOL_STATE: 'state',
        ERDEN_TELEMETRY_ORIGIN: 'https://telemetry.example.test/',
        ERDEN_ISOLATED_HOME: home,
        HOME: home,
        XDG_CACHE_HOME: posix.join(home, '.cache'),
    };
    const environment = testEnvironment(source, {
        home,
        platform: 'linux',
        cacheRoot,
        root: posix.join(base, 'worktree'),
        keep: ['VITEST_POOL_ID'],
        kind: kinds([nvm, temporary]),
        create: false,
    });
    assert.deepEqual(environment, {
        LANG: 'C.UTF-8',
        CI: 'true',
        DO_NOT_TRACK: '1',
        VITEST_POOL_ID: '1',
        PATH: [posix.join(nvm, 'bin'), posix.join(base, 'bin')].join(':'),
        NVM_DIR: nvm,
        SCCACHE_DIR: posix.join(home, '.cache', 'sccache'),
        pnpm_config_store_dir: posix.join(base, 'pnpm-store'),
        ERDEN_REASONER_BIN: reasoner,
        TMPDIR: temporary,
        npm_config_cache: posix.join(cacheRoot, 'npm'),
        npm_config_logs_dir: posix.join(cacheRoot, 'npm', '_logs'),
        pnpm_config_cache_dir: posix.join(cacheRoot, 'pnpm'),
        COREPACK_HOME: posix.join(cacheRoot, 'corepack'),
        COREPACK_ENABLE_DOWNLOAD_PROMPT: '0',
    });
});

test('a shared location must be absolute, of its kind, and outside the Erden directories', () => {
    const base = posix.join(posix.sep, 'erden-test-root');
    const home = posix.join(base, 'home');
    const cargo = posix.join(base, 'cargo');
    const options = {
        home,
        platform: 'darwin',
        cacheRoot: posix.join(base, 'tools'),
        kind: kinds([cargo]),
        create: false,
    };
    assert.throws(() => testEnvironment({ CARGO_HOME: 'cargo' }, options), /CARGO_HOME=cargo is not an absolute path/u);
    assert.throws(
        () => testEnvironment({ CARGO_HOME: posix.join(base, 'elsewhere') }, options),
        /CARGO_HOME=.* is not an existing directory/u,
    );
    assert.throws(
        () => testEnvironment({ ERDEN_REASONER_BIN: posix.join('..', 'erden-reasoner') }, options),
        /ERDEN_REASONER_BIN=.* is not an absolute path/u,
    );
    assert.throws(
        () => testEnvironment({ pnpm_config_store_dir: posix.join(home, '.local', 'share', 'erden', 'pnpm') }, options),
        /pnpm_config_store_dir=.* is in the user's Erden directories/u,
    );
    assert.throws(
        () =>
            testEnvironment(
                { XDG_DATA_HOME: posix.join(base, 'data'), SCCACHE_DIR: posix.join(base, 'data', 'erden') },
                options,
            ),
        /SCCACHE_DIR=.* is in the user's Erden directories/u,
    );
    assert.equal(testEnvironment({ RUSTC_WRAPPER: 'sccache' }, options).RUSTC_WRAPPER, 'sccache');
    assert.throws(
        () => testEnvironment({ RUSTC_WRAPPER: 'bin/sccache' }, options),
        /RUSTC_WRAPPER=bin\/sccache is not an absolute path/u,
    );
    // Absolute after resolving: the resolved path is what the run gets.
    assert.equal(testEnvironment({ CARGO_HOME: posix.join(cargo, 'bin', '..') }, options).CARGO_HOME, cargo);
});

test('a temporary directory in the home moves into the worktree, one outside it stays', () => {
    const base = posix.join(posix.sep, 'erden-test-root');
    const home = posix.join(base, 'home');
    const outside = posix.join(base, 'tmp');
    const options = {
        home,
        platform: 'linux',
        cacheRoot: posix.join(base, 'tools'),
        kind: kinds([outside, posix.join(home, 'tmp')]),
        create: false,
    };
    assert.equal(testEnvironment({ TMPDIR: outside }, options).TMPDIR, outside);
    assert.equal(
        testEnvironment({ TMPDIR: posix.join(home, 'tmp') }, options).TMPDIR,
        posix.join(base, 'tools', 'tmp'),
    );
    assert.equal(testEnvironment({ TMPDIR: 'tmp' }, options).TMPDIR, posix.join(base, 'tools', 'tmp'));
});

test('on Windows the names are read whatever their case, and the paths are Windows paths', () => {
    const home = win32.join('C:\\', 'erden-test-root', 'home dir');
    const cacheRoot = win32.join('D:\\', 'work tree', 'tools');
    const system = win32.join('C:\\', 'Windows');
    const cargo = win32.join(home, '.cargo');
    const source = {
        Path: [win32.join(system, 'system32'), 'relative\\bin', win32.join(cargo, 'bin')].join(';'),
        SystemRoot: system,
        ComSpec: win32.join(system, 'system32', 'cmd.exe'),
        PATHEXT: '.COM;.EXE;.BAT;.CMD',
        TEMP: win32.join(home, 'AppData', 'Local', 'Temp'),
        tmp: win32.join(home, 'AppData', 'Local', 'Temp'),
        USERPROFILE: home,
        APPDATA: win32.join(home, 'AppData', 'Roaming'),
        LOCALAPPDATA: win32.join(home, 'AppData', 'Local'),
        HOMEDRIVE: 'C:',
        HOMEPATH: '\\erden-test-root\\home dir',
        npm_config_prefix: win32.join(home, 'AppData', 'Roaming', 'npm'),
        Pnpm_Home: win32.join(home, 'AppData', 'Local', 'pnpm'),
    };
    const environment = testEnvironment(source, {
        home,
        platform: 'win32',
        cacheRoot,
        kind: kinds([cargo]),
        create: false,
    });
    assert.deepEqual(environment, {
        SystemRoot: system,
        ComSpec: win32.join(system, 'system32', 'cmd.exe'),
        PATHEXT: '.COM;.EXE;.BAT;.CMD',
        PATH: [win32.join(system, 'system32'), win32.join(cargo, 'bin')].join(';'),
        CARGO_HOME: cargo,
        TEMP: win32.join(cacheRoot, 'tmp'),
        TMP: win32.join(cacheRoot, 'tmp'),
        npm_config_cache: win32.join(cacheRoot, 'npm'),
        npm_config_logs_dir: win32.join(cacheRoot, 'npm', '_logs'),
        pnpm_config_cache_dir: win32.join(cacheRoot, 'pnpm'),
        COREPACK_HOME: win32.join(cacheRoot, 'corepack'),
        COREPACK_ENABLE_DOWNLOAD_PROMPT: '0',
    });
    assert.throws(
        () =>
            testEnvironment(
                { ...source, ERDEN_ENGINE_CACHE: win32.join(home, 'AppData', 'Local', 'Erden', 'engines') },
                {
                    home,
                    platform: 'win32',
                    cacheRoot,
                    kind: kinds([cargo]),
                    create: false,
                },
            ),
        /ERDEN_ENGINE_CACHE=.* is in the user's Erden directories/u,
    );
});

test('replacing an environment removes every variable the new one does not name', () => {
    const target = { HOME: 'old', npm_config_cache: 'old', PATH: 'old' };
    assert.equal(replaceEnvironment(target, { PATH: 'new', CI: '1' }), target);
    assert.deepEqual(target, { PATH: 'new', CI: '1' });
});

test("the pnpm store is read from pnpm's record of the install, without running pnpm", () => {
    withScratch((root) => {
        assert.equal(installedPnpmStore(root), undefined);
        mkdirSync(join(root, 'node_modules'));
        function record(store) {
            writeFileSync(
                join(root, 'node_modules', '.modules.yaml'),
                `{\n  "layoutVersion": 5,\n  "storeDir": ${JSON.stringify(store)},\n  "virtualStoreDir": ".pnpm"\n}\n`,
            );
        }
        const store = posix.join(posix.sep, 'erden-test-root', 'pnpm "store"');
        record(posix.join(store, 'v11'));
        assert.equal(installedPnpmStore(root, posix), store);
        // On Windows the record escapes every backslash.
        const windowsStore = win32.join('D:\\', 'erden test', 'pnpm-store');
        record(win32.join(windowsStore, 'v11'));
        assert.equal(installedPnpmStore(root, win32), windowsStore);
        record('relative/store/v11');
        assert.equal(installedPnpmStore(root, posix), undefined);
    });
});

test('a test root is made in the temporary directory the isolation sets, though the temp-root module loaded first', () => {
    withScratch((root) => {
        // As on Windows: the temporary directory is in the user's home, so the isolation moves it into the worktree.
        const home = join(root, 'real home');
        const temporary = join(home, 'AppData', 'Local', 'Temp');
        mkdirSync(temporary, { recursive: true });
        const temporaryRoot = new URL('../lib/test-temp-root.mjs', import.meta.url).href;
        const script = `
            import { cleanupTestTempRoot, makeTestTempRoot } from ${JSON.stringify(temporaryRoot)};
            import { TOOL_CACHE_ROOT, replaceEnvironment, testEnvironment } from ${JSON.stringify(helper)};
            import { tmpdir } from 'node:os';
            import { join } from 'node:path';
            replaceEnvironment(process.env, testEnvironment(process.env));
            const made = makeTestTempRoot('erden-test-home-');
            console.log(JSON.stringify({ made, temporary: tmpdir(), expected: join(TOOL_CACHE_ROOT, 'tmp') }));
            cleanupTestTempRoot(made);
        `;
        const child = spawnSync(process.execPath, ['--input-type=module', '-e', script], {
            encoding: 'utf8',
            env: { ...process.env, HOME: home, USERPROFILE: home, TMPDIR: temporary, TEMP: temporary, TMP: temporary },
        });
        assert.equal(child.status, 0, child.stderr);
        const { made, temporary: moved, expected } = JSON.parse(child.stdout);
        assert.equal(moved, expected);
        assert.equal(dirname(made), expected);
        assert.equal(existsSync(made), false);
        assert.deepEqual(readdirSync(temporary), []);
    });
});

/** npm's own command-line entry point beside this Node.js, run without a shell. */
function npmCli() {
    const bin = dirname(process.execPath);
    return process.platform === 'win32'
        ? join(bin, 'node_modules', 'npm', 'bin', 'npm-cli.js')
        : join(bin, '..', 'lib', 'node_modules', 'npm', 'bin', 'npm-cli.js');
}

test('a real npm install in an isolated script leaves a hostile home untouched', (t) => {
    const npm = npmCli();
    if (!existsSync(npm)) {
        t.skip(`no npm beside this Node.js at ${npm}`);
        return;
    }
    withScratch((root) => {
        // The "real home", with every writable package-manager and XDG setting pointing into it, and paths with spaces.
        const home = join(root, 'real home');
        const nvm = join(home, '.nvm');
        for (const directory of ['.npm', '.cache', '.config', join('.local', 'share'), '.nvm']) {
            mkdirSync(join(home, directory), { recursive: true });
        }
        writeFileSync(join(home, '.npmrc'), '');
        const temporary = join(root, 'tmp dir');
        mkdirSync(temporary);
        const hostile = {
            HOME: home,
            USERPROFILE: home,
            APPDATA: join(home, 'AppData', 'Roaming'),
            LOCALAPPDATA: join(home, 'AppData', 'Local'),
            TMPDIR: temporary,
            TEMP: temporary,
            TMP: temporary,
            NVM_DIR: nvm,
            npm_config_cache: join(home, '.npm'),
            npm_config_logs_dir: join(nvm, 'npm-logs'),
            npm_config_userconfig: join(home, '.npmrc'),
            npm_config_globalconfig: join(home, 'npmrc-global'),
            NPM_CONFIG_TMP: join(home, 'npm-tmp'),
            NPM_CONFIG_PREFIX: join(home, '.npm-global'),
            pnpm_config_cache_dir: join(home, '.cache', 'pnpm'),
            pnpm_config_state_dir: join(home, '.local', 'state', 'pnpm'),
            PNPM_HOME: join(home, '.local', 'share', 'pnpm'),
            COREPACK_HOME: join(home, '.cache', 'node', 'corepack'),
            YARN_CACHE_FOLDER: join(home, '.cache', 'yarn'),
            XDG_CONFIG_HOME: join(home, '.config'),
            XDG_CACHE_HOME: join(home, '.cache'),
            XDG_DATA_HOME: join(home, '.local', 'share'),
            XDG_STATE_HOME: join(home, '.local', 'state'),
            XDG_DATA_DIRS: join(home, '.local', 'share'),
            ERDEN_ISOLATED_HOME: '',
        };
        const work = join(root, 'work dir');
        const script = `
            import { spawnSync } from 'node:child_process';
            import { mkdirSync, writeFileSync } from 'node:fs';
            import { join } from 'node:path';
            import { isolateProcessHome } from ${JSON.stringify(helper)};
            isolateProcessHome();
            const work = ${JSON.stringify(work)};
            const tiny = join(work, 'tiny');
            const project = join(work, 'project');
            mkdirSync(tiny, { recursive: true });
            mkdirSync(project, { recursive: true });
            writeFileSync(join(tiny, 'package.json'), JSON.stringify({ name: 'erden-tiny', version: '1.0.0' }));
            writeFileSync(join(tiny, 'index.js'), 'export {};\\n');
            writeFileSync(join(project, 'package.json'), JSON.stringify({ name: 'erden-tiny-user', version: '1.0.0', private: true }));
            function npm(args, cwd) {
                const result = spawnSync(process.execPath, [${JSON.stringify(npm)}, ...args], { cwd, encoding: 'utf8' });
                if (result.status !== 0) {
                    console.error(result.stdout, result.stderr);
                    process.exit(1);
                }
            }
            npm(['pack', '--offline', '--pack-destination', work], tiny);
            npm(['install', '--offline', '--no-audit', '--no-fund', join(work, 'erden-tiny-1.0.0.tgz')], project);
            console.log(process.env.HOME);
        `;
        const before = snapshotDirectories([home]);
        const child = spawnSync(process.execPath, ['--input-type=module', '-e', script], {
            encoding: 'utf8',
            env: { ...process.env, ...hostile },
        });
        assert.equal(child.status, 0, child.stderr);
        assert.ok(child.stdout.trim().startsWith(join(temporary, 'erden-isolated-home-')), child.stdout);
        assert.equal(existsSync(join(work, 'project', 'node_modules', 'erden-tiny', 'package.json')), true);
        assert.deepEqual(changedEntries(before, snapshotDirectories([home])), []);
    });
});

test('the Erden directories are the default and XDG ones on Linux and macOS and the default and LOCALAPPDATA ones on Windows', () => {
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
        posix.join(home, '.config', 'erden'),
        posix.join(home, '.cache', 'erden'),
        posix.join(home, '.local', 'share', 'erden'),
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
        win32.join(windowsHome, 'AppData', 'Local', 'Erden'),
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

test(
    'a shared location that reaches the Erden directories through a symbolic link is refused',
    { skip: process.platform === 'win32' },
    () => {
        const base = mkdtempSync(join(tmpdir(), 'erden-isolation-link-'));
        try {
            const home = join(base, 'home');
            const config = join(home, '.config', 'erden');
            mkdirSync(config, { recursive: true });
            // A link outside the home that leads to it, and a report path through the link that does not exist yet.
            symlinkSync(home, join(base, 'alias'));
            const report = join(base, 'alias', '.config', 'erden', 'timing.json');
            const options = { home, platform: 'linux', cacheRoot: join(base, 'tools'), create: false };
            assert.throws(
                () => testEnvironment({ ERDEN_REASONER_TIMING_REPORT: report }, options),
                /ERDEN_REASONER_TIMING_REPORT=.* is in the user's Erden directories/u,
            );
            // A linked home: the Erden directory named through the link, the report through the real path.
            symlinkSync(home, join(base, 'linked-home'));
            assert.throws(
                () =>
                    testEnvironment(
                        { ERDEN_REASONER_TIMING_REPORT: join(home, '.config', 'erden', 'timing.json') },
                        { ...options, home: join(base, 'linked-home') },
                    ),
                /ERDEN_REASONER_TIMING_REPORT=.* is in the user's Erden directories/u,
            );
            // A location outside every Erden directory is kept.
            const outside = join(base, 'reports', 'timing.json');
            assert.equal(
                testEnvironment({ ERDEN_REASONER_TIMING_REPORT: outside }, options).ERDEN_REASONER_TIMING_REPORT,
                outside,
            );
        } finally {
            rmSync(base, { recursive: true, force: true });
        }
    },
);

test(
    'the isolation refuses dangling links, linked temporaries, linked defaults and names starting with two dots',
    { skip: process.platform === 'win32' },
    () => {
        const base = mkdtempSync(join(tmpdir(), 'erden-isolation-cases-'));
        try {
            const home = join(base, 'home');
            const config = join(home, '.config', 'erden');
            mkdirSync(config, { recursive: true });
            const options = { home, platform: 'linux', cacheRoot: join(base, 'tools'), create: false };
            const refused = /is in the user's Erden directories/u;
            // A report link whose target does not exist yet, under an Erden directory: writing it would create the target.
            mkdirSync(join(base, 'reports'));
            const dangling = join(base, 'reports', 'timing.json');
            symlinkSync(join(config, 'timing.json'), dangling);
            assert.throws(() => testEnvironment({ ERDEN_REASONER_TIMING_REPORT: dangling }, options), refused);
            // A name starting with two dots directly inside an Erden directory is inside it.
            assert.throws(
                () => testEnvironment({ ERDEN_REASONER_TIMING_REPORT: join(config, '..timing.json') }, options),
                refused,
            );
            // A temporary directory outside the home that links into it is moved to the run's own.
            symlinkSync(config, join(base, 'tmp-alias'));
            assert.equal(
                testEnvironment({ TMPDIR: join(base, 'tmp-alias') }, options).TMPDIR,
                join(base, 'tools', 'tmp'),
            );
            // A default location (CARGO_HOME unset, ~/.cargo) that links into an Erden directory is refused.
            mkdirSync(join(config, 'cargo'));
            symlinkSync(join(config, 'cargo'), join(home, '.cargo'));
            assert.throws(() => testEnvironment({}, options), /CARGO_HOME=.* is in the user's Erden directories/u);
        } finally {
            rmSync(base, { recursive: true, force: true });
        }
    },
);

test(
    'the isolation refuses a linked own temporary, links below an output directory, and the defaults under XDG overrides',
    { skip: process.platform === 'win32' },
    () => {
        const base = mkdtempSync(join(tmpdir(), 'erden-isolation-round3-'));
        try {
            const home = join(base, 'home');
            const config = join(home, '.config', 'erden');
            mkdirSync(config, { recursive: true });
            const options = { home, platform: 'linux', cacheRoot: join(base, 'tools'), create: false };
            const refused = /in the user's Erden directories/u;
            // XDG_CONFIG_HOME elsewhere: the default ~/.config/erden stays protected.
            assert.throws(
                () =>
                    testEnvironment(
                        {
                            XDG_CONFIG_HOME: join(base, 'alternate-config'),
                            ERDEN_REASONER_TIMING_REPORT: join(config, 'timing.json'),
                        },
                        options,
                    ),
                refused,
            );
            // An output directory holding a link into an Erden directory.
            const dump = join(base, 'reports');
            mkdirSync(dump);
            symlinkSync(join(config, 'state.json'), join(dump, 'synthetic-chain.txt'));
            assert.throws(
                () => testEnvironment({ ERDEN_CHECK_MAIN_REPORTS_DUMP: dump }, options),
                /holds .*synthetic-chain\.txt, a link into the user's Erden directories/u,
            );
            // The run's own temporary directory linked into an Erden directory, with a refused TMPDIR.
            mkdirSync(join(base, 'tools'));
            symlinkSync(config, join(base, 'tools', 'tmp'));
            assert.throws(() => testEnvironment({ TMPDIR: home }, options), /leads into the user's Erden directories/u);
        } finally {
            rmSync(base, { recursive: true, force: true });
        }
    },
);

test(
    'the isolation refuses an output directory it cannot list and a tool cache linked into the Erden directories',
    { skip: process.platform === 'win32' || process.getuid?.() === 0 },
    () => {
        const base = mkdtempSync(join(tmpdir(), 'erden-isolation-round4-'));
        try {
            const home = join(base, 'home');
            const config = join(home, '.config', 'erden');
            mkdirSync(config, { recursive: true });
            const options = { home, platform: 'linux', cacheRoot: join(base, 'tools'), create: false };
            // Writable and traversable by name, but not listable.
            const dump = join(base, 'reports');
            mkdirSync(dump);
            symlinkSync(join(config, 'state.json'), join(dump, 'synthetic-chain.txt'));
            chmodSync(dump, 0o300);
            try {
                assert.throws(
                    () => testEnvironment({ ERDEN_CHECK_MAIN_REPORTS_DUMP: dump }, options),
                    /cannot be listed .* to check it for links into the Erden directories/u,
                );
            } finally {
                chmodSync(dump, 0o700);
            }
            // npm's cache in the run's tool cache linked into an Erden directory, with an ordinary temporary directory.
            mkdirSync(join(base, 'tools', 'tmp'), { recursive: true });
            symlinkSync(config, join(base, 'tools', 'npm'));
            assert.throws(() => testEnvironment({}, options), /npm leads into the user's Erden directories/u);
        } finally {
            rmSync(base, { recursive: true, force: true });
        }
    },
);

test(
    'the isolation refuses a link into the Erden directories anywhere below the tool cache',
    { skip: process.platform === 'win32' },
    () => {
        const base = mkdtempSync(join(tmpdir(), 'erden-isolation-round5-'));
        try {
            const home = join(base, 'home');
            const config = join(home, '.config', 'erden');
            mkdirSync(config, { recursive: true });
            const tools = join(base, 'tools');
            const options = { home, platform: 'linux', cacheRoot: tools, create: false };
            // npm's content cache below ordinary npm and log directories.
            mkdirSync(join(tools, 'npm', '_logs'), { recursive: true });
            symlinkSync(config, join(tools, 'npm', '_cacache'));
            assert.throws(() => testEnvironment({}, options), /_cacache leads into the user's Erden directories/u);
            rmSync(join(tools, 'npm', '_cacache'));
            // The generated pnpm store, when no install record names one.
            symlinkSync(config, join(tools, 'pnpm-store'));
            assert.throws(
                () => testEnvironment({}, { ...options, pnpmStore: true, root: join(base, 'no-install') }),
                /pnpm-store leads into the user's Erden directories/u,
            );
        } finally {
            rmSync(base, { recursive: true, force: true });
        }
    },
);

test(
    'an inherited isolated environment is checked too, and so is a directory the gate creates files in',
    { skip: process.platform === 'win32' },
    () => {
        const realConfig = join(userInfo().homedir, '.config', 'erden');
        const base = mkdtempSync(join(tmpdir(), 'erden-isolation-inherited-'));
        try {
            const environment = { ...userDirectoriesUnder(base), ERDEN_ISOLATED_HOME: base };
            assert.ok(isolatedEnvironment(environment));
            // A matching marker does not carry an output path into the real Erden directories through.
            assert.throws(
                () =>
                    workerEnvironment({
                        ...environment,
                        ERDEN_CHECK_MAIN_REPORTS_RECORD: join(realConfig, 'record.json'),
                    }),
                /ERDEN_CHECK_MAIN_REPORTS_RECORD=.* is in the user's Erden directories/u,
            );
            assert.equal(workerEnvironment(environment).ERDEN_ISOLATED_HOME, base);
            // The gate's temporary parent, as written and through a link.
            assert.throws(() => assertOutsideErdenDirectories(realConfig, 'probe', {}), /probe .* leads into/u);
            symlinkSync(realConfig, join(base, 'alias'));
            assert.throws(
                () => assertOutsideErdenDirectories(join(base, 'alias'), 'probe', {}),
                /probe .* leads into/u,
            );
            assertOutsideErdenDirectories(base, 'probe', {});
        } finally {
            rmSync(base, { recursive: true, force: true });
        }
    },
);

test(
    'the isolation follows directory links below the tool cache, and re-checks every inherited location',
    { skip: process.platform === 'win32' },
    () => {
        const realConfig = join(userInfo().homedir, '.config', 'erden');
        const base = mkdtempSync(join(tmpdir(), 'erden-isolation-final-'));
        try {
            const home = join(base, 'home');
            const config = join(home, '.config', 'erden');
            mkdirSync(config, { recursive: true });
            const tools = join(base, 'tools');
            mkdirSync(join(tools, 'tmp'), { recursive: true });
            // tools/npm links to an ordinary directory elsewhere, whose _cacache links into an Erden directory.
            const elsewhere = join(base, 'elsewhere');
            mkdirSync(elsewhere);
            symlinkSync(config, join(elsewhere, '_cacache'));
            symlinkSync(elsewhere, join(tools, 'npm'));
            assert.throws(
                () => testEnvironment({}, { home, platform: 'linux', cacheRoot: tools, create: false }),
                /_cacache leads into the user's Erden directories/u,
            );
            // An inherited isolated environment whose TMPDIR or npm cache leads into the real Erden directories.
            const isolated = { ...userDirectoriesUnder(base), ERDEN_ISOLATED_HOME: base };
            for (const name of ['TMPDIR', 'npm_config_cache']) {
                assert.throws(
                    () => workerEnvironment({ ...isolated, [name]: join('..', '..', 'probe') }),
                    new RegExp(`${name}=.* is not an absolute path`, 'u'),
                );
                assert.throws(
                    () => workerEnvironment({ ...isolated, [name]: join(realConfig, 'probe') }),
                    new RegExp(`${name} .* leads into`, 'u'),
                );
            }
        } finally {
            rmSync(base, { recursive: true, force: true });
        }
    },
);

test('an inherited isolated environment keeps only what a fresh one would, and the variables a gate step declares', () => {
    const base = mkdtempSync(join(tmpdir(), 'erden-isolation-filter-'));
    try {
        const isolated = { ...userDirectoriesUnder(base), ERDEN_ISOLATED_HOME: base, PATH: '/usr/bin', LANG: 'C' };
        const worker = workerEnvironment({
            ...isolated,
            NODE_OPTIONS: '--max-old-space-size=4096',
            NODE_V8_COVERAGE: '/somewhere',
            GH_TOKEN: 'secret',
            CARGO_TARGET_DIR: join(base, 'target'),
            ERDEN_STEP_VARIABLES: 'CARGO_TARGET_DIR',
            VITEST_POOL_ID: '1',
        });
        assert.equal(worker.NODE_OPTIONS, undefined);
        assert.equal(worker.NODE_V8_COVERAGE, undefined);
        assert.equal(worker.GH_TOKEN, undefined);
        assert.equal(worker.CARGO_TARGET_DIR, join(base, 'target'));
        assert.equal(worker.VITEST_POOL_ID, '1');
        assert.equal(worker.LANG, 'C');
        assert.equal(worker.HOME, isolated.HOME);
    } finally {
        rmSync(base, { recursive: true, force: true });
    }
});

test(
    'a declared step variable is checked as a location, and so are startup options that cannot be undone',
    { skip: process.platform === 'win32' },
    () => {
        const realConfig = join(userInfo().homedir, '.config', 'erden');
        const base = mkdtempSync(join(tmpdir(), 'erden-isolation-startup-'));
        try {
            const isolated = { ...userDirectoriesUnder(base), ERDEN_ISOLATED_HOME: base, PATH: '/usr/bin' };
            assert.throws(
                () => workerEnvironment({ ...isolated, OUT: join(realConfig, 'out'), ERDEN_STEP_VARIABLES: 'OUT' }),
                /OUT .* leads into/u,
            );
            assert.throws(
                () => workerEnvironment({ ...isolated, OUT: 'relative-build', ERDEN_STEP_VARIABLES: 'OUT' }),
                /OUT=relative-build is not an absolute path/u,
            );
            // A sibling whose name only starts like an Erden directory is not one.
            const sibling = `${realConfig} backup`;
            assert.equal(workerEnvironment({ ...isolated, OUT: sibling, ERDEN_STEP_VARIABLES: 'OUT' }).OUT, sibling);
            // A worker checks the startup options it was started with, as isolateProcessHome does.
            assert.throws(
                () => workerEnvironment({ ...isolated, NODE_V8_COVERAGE: join(realConfig, 'coverage') }),
                /NODE_V8_COVERAGE .* leads into/u,
            );
            // Node's output options are refused whatever their value: quoted, relative or a sibling.
            for (const options of [
                `--report-on-signal --report-directory=${realConfig}`,
                `--diagnostic-dir="${realConfig}" --heapsnapshot-signal=SIGUSR2`,
                '--diagnostic-dir=diag',
                `--report-directory=${realConfig} backup`,
            ]) {
                assert.throws(
                    () => checkStartupOptions({ NODE_OPTIONS: options }, 'linux'),
                    /NODE_OPTIONS holds --(?:report-on-signal|diagnostic-dir|report-directory)/u,
                    options,
                );
            }
            for (const options of [
                '--tls-keylog=/somewhere',
                '--test-reporter-destination=/somewhere',
                '--build-snapshot',
            ]) {
                assert.throws(
                    () => checkStartupOptions({ NODE_OPTIONS: options }, 'linux'),
                    /NODE_OPTIONS holds/u,
                    options,
                );
            }
            checkStartupOptions(
                {
                    NODE_OPTIONS:
                        '--conditions=development --max-old-space-size=4096 --require ./setup.cjs --no-warnings',
                },
                'linux',
            );
            // Node splits NODE_OPTIONS on ASCII spaces only: a tab or newline stays inside the argument, so text after
            // it cannot pose as an option and hide the option that follows.
            assert.deepEqual(nodeOptionsWords('--conditions a\t--require "" --trace-warnings'), [
                '--conditions',
                'a\t--require',
                '--trace-warnings',
            ]);
            assert.throws(
                () => checkStartupOptions({ NODE_OPTIONS: '--conditions a\t--require --cpu-prof' }, 'linux'),
                /NODE_OPTIONS holds --cpu-prof/u,
            );
            checkStartupOptions({ NODE_OPTIONS: '--conditions=a\n--cpu-prof' }, 'linux');
            // A quoted value is one argument, as Node reads it; an experimental option is allowed only by name.
            checkStartupOptions({ NODE_OPTIONS: '--conditions="development --cpu-prof"' }, 'linux');
            assert.throws(
                () => checkStartupOptions({ NODE_OPTIONS: '--experimental-wasm-pgo-to-file' }, 'linux'),
                /NODE_OPTIONS holds --experimental-wasm-pgo-to-file/u,
            );
            assert.throws(
                () => checkStartupOptions({ NODE_V8_COVERAGE: realConfig }, 'linux'),
                /NODE_V8_COVERAGE .* leads into/u,
            );
            checkStartupOptions({}, 'linux');
            assert.equal(process.report.reportOnSignal, false);
        } finally {
            rmSync(base, { recursive: true, force: true });
        }
    },
);
