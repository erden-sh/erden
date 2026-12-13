// A vitest setup file: every test runs with its own temporary home. Code that reads this process's environment for a
// user directory (the package store in $XDG_DATA_HOME or ~/.local/share/erden, the entailment and native-gate caches
// in $XDG_CACHE_HOME or ~/.cache, the CLI state and credentials in $XDG_CONFIG_HOME or ~/.config/erden, and their
// Windows counterparts) then finds a directory that no other test, test file or concurrent run shares, never this
// user's own. Without it, every install a test ran added a registration to the real store, each later install read
// all of them, and two runs at once (two worktrees' gates) refused each other's in-flight store transaction.
//
// A test file's own module code, beforeAll and afterAll hooks (and the workers they start) get a home of their own for
// the whole file; each test gets a fresh one on top of it.
import { mkdirSync } from 'node:fs';
import { homedir } from 'node:os';
import { join } from 'node:path';

import { afterAll, afterEach, beforeEach } from 'vitest';

import { cleanupTestTempRoot, makeTestTempRoot } from './test-temp-root.mjs';

const DIRECTORIES = Object.freeze({
    HOME: 'home',
    USERPROFILE: 'home',
    XDG_CONFIG_HOME: 'config',
    XDG_CACHE_HOME: 'cache',
    XDG_DATA_HOME: 'data',
    XDG_STATE_HOME: 'state',
    LOCALAPPDATA: 'local',
    APPDATA: 'roaming',
});

// Toolchains that rustup and cargo find through the home directory keep pointing at the real one.
const realHome = homedir();
process.env.RUSTUP_HOME ??= join(realHome, '.rustup');
process.env.CARGO_HOME ??= join(realHome, '.cargo');

/** Points every user directory at a fresh temporary root and returns the root and the values it replaced. */
function isolate() {
    const root = makeTestTempRoot('erden-test-home-');
    const replaced = new Map();
    for (const [name, directory] of Object.entries(DIRECTORIES)) {
        replaced.set(name, process.env[name]);
        const path = join(root, directory);
        mkdirSync(path, { recursive: true, mode: 0o700 });
        process.env[name] = path;
    }
    return { root, replaced };
}

function restore({ root, replaced }) {
    for (const [name, value] of replaced) {
        if (value === undefined) {
            delete process.env[name];
        } else {
            process.env[name] = value;
        }
    }
    cleanupTestTempRoot(root);
}

const file = isolate();
let test;

beforeEach(() => {
    test = isolate();
});

afterEach(() => {
    if (test !== undefined) {
        restore(test);
        test = undefined;
    }
});

afterAll(() => {
    restore(file);
});
