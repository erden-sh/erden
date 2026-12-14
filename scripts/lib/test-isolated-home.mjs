// A vitest setup file: every test runs with its own temporary home. Code that reads this process's environment for a
// user directory (the package store in $XDG_DATA_HOME or ~/.local/share/erden, the entailment and native-gate caches
// in $XDG_CACHE_HOME or ~/.cache, the CLI state and credentials in $XDG_CONFIG_HOME or ~/.config/erden, and their
// Windows counterparts) then finds a directory that no other test, test file or concurrent run shares, never this
// user's own. Without it, every install a test ran added a registration to the real store, each later install read
// all of them, and two runs at once (two worktrees' gates) refused each other's in-flight store transaction.
//
// A test file's own module code, beforeAll and afterAll hooks (and the workers they start) get a home of their own for
// the whole file; each test gets a fresh one on top of it.
import { afterAll, afterEach, beforeEach } from 'vitest';

import { replaceEnvironment, userDirectoriesUnder, workerEnvironment } from './isolated-home.mjs';
import { cleanupTestTempRoot, makeTestTempRoot } from './test-temp-root.mjs';

// The worker's environment: the run's own when it is already isolated (a gate step), otherwise one built from scratch
// with only what testEnvironment lists and vitest's own variables (workerEnvironment).
replaceEnvironment(process.env, workerEnvironment(process.env));

/** Points every user directory at a fresh temporary root and returns the root and the values it replaced. */
function isolate() {
    const root = makeTestTempRoot('erden-test-home-');
    const variables = userDirectoriesUnder(root);
    const replaced = new Map(Object.keys(variables).map((name) => [name, process.env[name]]));
    Object.assign(process.env, variables);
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
