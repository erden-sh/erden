import assert from 'node:assert/strict';
import { existsSync, readdirSync, readFileSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { test } from 'node:test';

import { parseSync } from 'oxc-parser';

import { checkSteps, gateVariables, stepEnvironment, testSteps } from '../gate.mjs';
import {
    COPIED_VARIABLES,
    ISOLATION_VARIABLES,
    SHARED_LOCATIONS,
    STEP_VARIABLES_VARIABLE,
    TEMPORARY_VARIABLES,
    USER_DIRECTORIES,
    VITEST_VARIABLES,
    testEnvironment,
    userDirectoriesUnder,
    workerEnvironment,
} from '../lib/isolated-home.mjs';
import { cleanupTestTempRoot, makeTestTempRoot } from '../lib/test-temp-root.mjs';

const repository = resolve(import.meta.dirname, '..', '..');
const SCRIPTS = JSON.parse(readFileSync(join(repository, 'package.json'), 'utf8')).scripts;
const TARGETS = { target: 'x86_64-unknown-linux-gnu', musl: 'x86_64-unknown-linux-musl' };

/** The workspace packages by name, for a test's `@erden/…` imports. */
const PACKAGES = new Map(
    readdirSync(join(repository, 'packages'), { withFileTypes: true })
        .filter((entry) => entry.isDirectory() && existsSync(join(repository, 'packages', entry.name, 'package.json')))
        .map((entry) => {
            const manifest = JSON.parse(readFileSync(join(repository, 'packages', entry.name, 'package.json'), 'utf8'));
            return [manifest.name, join(repository, 'packages', entry.name, 'src', 'index.ts')];
        }),
);

/** What vitest runs (vitest.config.ts `include`), and the setup file every worker loads first. */
const VITEST_ROOTS = ['apps', 'packages', 'reasoner', 'shacl', 'workers'];
const VITEST_SETUP = join(repository, 'scripts', 'lib', 'test-isolated-home.mjs');

/**
 * Variables a step's code reads that a test run does not take from outside, each with the reason. A name read by a
 * step must be here, on the copy list (scripts/lib/isolated-home.mjs), set by the isolation, or set by the gate for
 * every step (gateVariables) or for that step (its `env`); a new one fails until it is placed.
 */
const NOT_INHERITED = new Map([
    ['ERDEN_CLI_VERSION', 'set when the crate compiles, by native-cli/build.rs and native-gate/build.rs (env!)'],
    ['ERDEN_GATE_DEBUG', "the native gate's diagnostics: a gate's verdict must not depend on the caller's"],
    ['ERDEN_GATE_TRACE', "the native gate's diagnostics: a gate's verdict must not depend on the caller's"],
    ['ERDEN_GATE_PHASES', "the native gate's diagnostics: a gate's verdict must not depend on the caller's"],
    ['ERDEN_GATE_FAULTS', "the native gate's fault injection: a gate's verdict must not depend on the caller's"],
    ['ERDEN_GATE_DIFF_DUMP', "the native gate's diagnostics: a gate's verdict must not depend on the caller's"],
    ['ERDEN_GATE_FUZZ_ITERATIONS', "lengthens the native gate's fuzz test on demand; a gate runs the default"],
    ['ERDEN_GATE_STATE', "selects the native gate's state format; its tests choose their own"],
    ['TURTLE_CORPUS', 'an on-demand dump of a Turtle corpus, not part of a test run'],
    ['ERDEN_DIFF_MARK', "set by bench/cli/diff.mjs for the CLIs it starts, to record a hand-off; not the step's own"],
    [
        'ERDEN_DIFF_ROOT',
        "set by bench/cli/diff.mjs for the CLIs it starts, to read a hand-off's state; not the step's own",
    ],
    [
        'ERDEN_DIFF_HANDOFF',
        "set by bench/cli/diff.mjs for the CLIs it starts, to record a hand-off's state; not the step's own",
    ],
    ['SOURCE_DATE_EPOCH', "the release build's timestamp; the tests that build an archive pass their own"],
    ['ERDEN_REASONER_TEST_WORKER_MODE', 'set and restored by the test that reads it (packages/ontology/test)'],
    ['GITHUB_OUTPUT', "a workflow step's outputs file; only the minting workflow's own steps write it"],
    ['GH_TOKEN', 'a credential for fetching minted engines in GitHub Actions; a test run never contacts a service'],
    [
        'GITHUB_REPOSITORY',
        'where minted engines are fetched from in GitHub Actions; a test run never contacts a service',
    ],
]);

/** Set by the tools that run a step's code, never inherited: cargo for a crate's tests, pnpm for a script, node --test. */
const SET_BY_TOOLS =
    /^(?:CARGO_(?:MANIFEST_DIR|PKG_\w+|BIN_EXE_\w+|CRATE_NAME|TARGET_TMPDIR|PRIMARY_PACKAGE)|OUT_DIR|npm_(?:package|lifecycle)_\w+|npm_config_user_agent|npm_execpath|npm_node_execpath|INIT_CWD|NODE_TEST_CONTEXT)$/u;

function walk(directory, keep, found = []) {
    for (const entry of readdirSync(directory, { withFileTypes: true })) {
        const path = join(directory, entry.name);
        if (entry.isDirectory()) {
            if (!['node_modules', 'dist', 'target', '.git', 'source-build'].includes(entry.name)) {
                walk(path, keep, found);
            }
        } else if (keep(entry.name)) {
            found.push(path);
        }
    }
    return found;
}

/** The module `specifier` names from `from`, or undefined for a package outside the workspace or a built-in. */
function resolveImport(specifier, from) {
    if (PACKAGES.has(specifier)) {
        return PACKAGES.get(specifier);
    }
    if (!specifier.startsWith('.')) {
        return undefined;
    }
    const path = resolve(dirname(from), specifier);
    for (const candidate of [
        path,
        path.replace(/\.js$/u, '.ts'),
        `${path}.ts`,
        `${path}.mjs`,
        join(path, 'index.ts'),
    ]) {
        if (existsSync(candidate) && !candidate.endsWith('/')) {
            try {
                readFileSync(candidate);
                return candidate;
            } catch {
                // A directory.
            }
        }
    }
    return undefined;
}

/** `starts` and every workspace module they import, statically or by a literal dynamic import. */
function moduleGraph(starts) {
    const seen = new Set();
    const pending = [...starts];
    while (pending.length > 0) {
        const path = pending.pop();
        if (seen.has(path) || !/\.(?:[cm]?js|ts)$/u.test(path)) {
            continue;
        }
        seen.add(path);
        const { program } = parseSync(path, readFileSync(path, 'utf8'), {
            lang: path.endsWith('.ts') ? 'ts' : 'js',
            sourceType: 'module',
        });
        const specifiers = [];
        for (const statement of program.body) {
            if (statement.source?.value !== undefined) {
                specifiers.push(statement.source.value);
            }
        }
        for (const match of readFileSync(path, 'utf8').matchAll(/\bimport\(\s*['"]([^'"]+)['"]\s*\)/gu)) {
            specifiers.push(match[1]);
        }
        for (const specifier of specifiers) {
            const resolved = resolveImport(specifier, path);
            if (resolved !== undefined) {
                pending.push(resolved);
            }
        }
    }
    return [...seen];
}

/** The files a command runs: a node script's module graph, a vitest run's test files and theirs, a crate's sources. */
function commandFiles(argv, cwd = '') {
    const [command, ...rest] = argv;
    if (command === 'node') {
        if (rest[0] === '--test') {
            return moduleGraph(walk(join(repository, 'scripts', 'test'), (name) => name.endsWith('.test.mjs')));
        }
        const script = rest.find((argument) => !argument.startsWith('-'));
        return moduleGraph([join(repository, cwd, script)]);
    }
    if (command === 'pnpm' && rest[0] === 'run') {
        return scriptFiles(SCRIPTS[rest[1]]);
    }
    if (command === 'cargo') {
        return walk(join(repository, cwd), (name) => name.endsWith('.rs'));
    }
    if (command === 'vitest') {
        const files = rest.filter(
            (argument, index) => !argument.startsWith('-') && rest[index - 1] !== '--mode' && argument !== 'run',
        );
        const tests =
            files.length > 0
                ? files.map((file) => join(repository, file))
                : VITEST_ROOTS.flatMap((root) => walk(join(repository, root), (name) => name.endsWith('.test.ts')));
        return moduleGraph([VITEST_SETUP, ...tests]);
    }
    // A tool (turbo, tsc, oxlint, oxfmt, sh running npm): none of this repository's code reads its environment.
    return [];
}

function scriptFiles(script) {
    return script.split(/&&|\|\||;/u).flatMap((part) => commandFiles(part.trim().split(/\s+/u)));
}

function runsVitest(argv) {
    return argv[0] === 'pnpm' && argv[1] === 'run' && /\bvitest\b/u.test(SCRIPTS[argv[2]] ?? '');
}

/** The variables `files` read from their process's environment. */
function variablesRead(files) {
    const names = new Map();
    for (const file of files) {
        const source = readFileSync(file, 'utf8');
        const patterns = file.endsWith('.rs')
            ? [
                  /\b(?:env::)?var(?:_os)?\(\s*"([A-Za-z_][A-Za-z0-9_]*)"/gu,
                  /\b(?:option_)?env!\(\s*"([A-Za-z_][A-Za-z0-9_]*)"/gu,
              ]
            : [/\bprocess\.env\.([A-Za-z_][A-Za-z0-9_]*)/gu, /\bprocess\.env\[\s*['"]([^'"]+)['"]\s*\]/gu];
        for (const pattern of patterns) {
            for (const match of source.matchAll(pattern)) {
                if (!names.has(match[1])) {
                    names.set(match[1], file.slice(repository.length + 1));
                }
            }
        }
    }
    return names;
}

const steps = [
    ...checkSteps(),
    ...testSteps({ scratch: join('/var/empty', 'erden-gate-environment-test'), ...TARGETS }),
];

/** Every variable a step may hold without being told: the copy list, the shared locations, the isolation's own. */
const FROM_ISOLATION = new Set([
    'PATH',
    ...COPIED_VARIABLES,
    ...SHARED_LOCATIONS.map((location) => location.name),
    ...TEMPORARY_VARIABLES,
    ...Object.keys(USER_DIRECTORIES),
    ...ISOLATION_VARIABLES,
]);

test('every variable a gate step reads reaches it, or is listed as one it is not given', () => {
    const unplaced = [];
    const read = new Set();
    for (const step of steps.filter((candidate) => candidate.isolated !== false)) {
        const files =
            step.reads === undefined
                ? commandFiles(step.argv, step.cwd)
                : moduleGraph(step.reads.map((file) => join(repository, file)));
        const given = new Set([
            ...FROM_ISOLATION,
            ...Object.keys(gateVariables(TARGETS.target)),
            ...Object.keys(step.env ?? {}),
        ]);
        if (typeof step.argv !== 'function' && runsVitest(step.argv)) {
            for (const name of VITEST_VARIABLES) {
                given.add(name);
            }
        }
        for (const [name, file] of variablesRead(files)) {
            read.add(name);
            if (!given.has(name) && !SET_BY_TOOLS.test(name) && !NOT_INHERITED.has(name)) {
                unplaced.push(`${step.name}: ${name} (${file})`);
            }
        }
    }
    assert.deepEqual([...new Set(unplaced)].sort(), []);
    assert.deepEqual(
        [...NOT_INHERITED.keys()].filter((name) => !read.has(name)),
        [],
        'every NOT_INHERITED entry is read by some step',
    );
});

test("a step's own variables reach its code, through a vitest worker's isolation too", () => {
    const root = makeTestTempRoot('erden-gate-environment-');
    try {
        const shared = { PATH: process.env.PATH, HOME: join(root, 'real home') };
        const isolated = {
            ...testEnvironment(shared, { create: false }),
            ...userDirectoriesUnder(root),
            ...gateVariables(TARGETS.target),
        };
        for (const step of steps.filter((candidate) => candidate.isolated !== false)) {
            const environment = stepEnvironment(step, { shared, isolated });
            const effective =
                typeof step.argv !== 'function' && runsVitest(step.argv) ? workerEnvironment(environment) : environment;
            for (const [name, value] of Object.entries({ ...gateVariables(TARGETS.target), ...step.env })) {
                assert.equal(effective[name], value, `${step.name}: ${name}`);
            }
        }
        // The step that failed when a worker rebuilt its environment: the requests' directory reaches the test.
        const requests = steps.find((step) => step.name === 'reasoner determinism requests');
        assert.ok(runsVitest(requests.argv));
        assert.equal(
            workerEnvironment(stepEnvironment(requests, { shared, isolated })).ERDEN_DETERMINISM_REQUESTS_OUT,
            requests.env.ERDEN_DETERMINISM_REQUESTS_OUT,
        );
        // A flag a step sets names no location: it is copied, not declared, and reaches the worker unchecked as one.
        const workspace = steps.find((step) => step.env?.ERDEN_REQUIRE_RELEASED_CLIS !== undefined);
        const workspaceEnvironment = stepEnvironment(workspace, { shared, isolated });
        assert.ok(
            !(workspaceEnvironment[STEP_VARIABLES_VARIABLE] ?? '').split(',').includes('ERDEN_REQUIRE_RELEASED_CLIS'),
        );
        assert.equal(workerEnvironment(workspaceEnvironment).ERDEN_REQUIRE_RELEASED_CLIS, '1');
    } finally {
        cleanupTestTempRoot(root);
    }
});
