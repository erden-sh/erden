import assert from 'node:assert/strict';
import { mkdirSync, readdirSync, readFileSync, writeFileSync } from 'node:fs';
import nodePath, { dirname, join, resolve, win32 } from 'node:path';
import { test } from 'node:test';

import { parseSync } from 'oxc-parser';

import { cleanupTestTempRoot, makeTestTempRoot } from '../lib/test-temp-root.mjs';

const repository = resolve(import.meta.dirname, '..', '..');
const ISOLATE_FIRST = join(repository, 'scripts', 'lib', 'isolate-first.mjs');

/** The scripts that run Erden, its tests or its benchmarks outside vitest and the gate. Each must isolate first. */
const ISOLATING_ENTRIES = [
    'bench/cli/diff.mjs',
    'bench/cli/phases.mjs',
    'bench/cli/run.mjs',
    'bench/latency/profile.mjs',
    'bench/latency/run-large.mjs',
    'bench/latency/run.mjs',
    'bench/native-flag/run.mjs',
    'reasoner/distribution/test-clean-install.mjs',
    'scripts/test-cli-archive.mjs',
    'scripts/test-cli-packed-install.mjs',
];

/** Top-level calls that do nothing but compute a value. Any other call at load may write, spawn or read the home. */
const PURE_CALLS = new Set(['Object.freeze', 'join', 'resolve', 'posix.join', 'win32.join', 'Set', 'Map', 'RegExp']);

/** `file` relative to `base`, with forward slashes whatever the platform's separator, as ISOLATING_ENTRIES names it. */
function slashed(file, base = repository, paths = nodePath) {
    return paths.relative(base, file).split(paths.sep).join('/');
}

function parse(path) {
    const { errors, program } = parseSync(path, readFileSync(path, 'utf8'), { lang: 'js', sourceType: 'module' });
    if (errors.length > 0) {
        throw new Error(`${path}: ${errors[0].message}`);
    }
    return program;
}

function calleeName(node) {
    if (node.type === 'Identifier') {
        return node.name;
    }
    if (node.type === 'MemberExpression' && !node.computed) {
        const object = calleeName(node.object);
        return object === undefined ? undefined : `${object}.${node.property.name}`;
    }
    return undefined;
}

/** The calls `node` makes when its module loads: function bodies (which run only when called) are skipped. */
function loadTimeCalls(node, calls = []) {
    if (node === null || typeof node !== 'object') {
        return calls;
    }
    if (Array.isArray(node)) {
        for (const child of node) {
            loadTimeCalls(child, calls);
        }
        return calls;
    }
    if (['FunctionDeclaration', 'FunctionExpression', 'ArrowFunctionExpression'].includes(node.type)) {
        return calls;
    }
    if (node.type === 'MethodDefinition' || (node.type === 'PropertyDefinition' && !node.static)) {
        return calls;
    }
    if (node.type === 'CallExpression' || node.type === 'NewExpression') {
        calls.push(calleeName(node.callee) ?? '<computed>');
    } else if (node.type === 'TaggedTemplateExpression' || node.type === 'ImportExpression') {
        calls.push(node.type);
    }
    for (const [key, value] of Object.entries(node)) {
        if (key !== 'type' && key !== 'start' && key !== 'end') {
            loadTimeCalls(value, calls);
        }
    }
    return calls;
}

/**
 * What runs at load in `start` and the modules it imports, before its own isolation: each load-time call that is not
 * PURE_CALLS (except `allowed`, the isolation itself), and each import of something other than a Node.js built-in or a
 * relative module.
 */
function sideEffectsAtLoad(start, allowed = new Map(), base = repository) {
    const found = [];
    const seen = new Set();
    function visit(path) {
        if (seen.has(path)) {
            return;
        }
        seen.add(path);
        const program = parse(path);
        const name = slashed(path, base);
        for (const statement of program.body) {
            if (
                statement.type === 'ImportDeclaration' ||
                statement.type === 'ExportNamedDeclaration' ||
                statement.type === 'ExportAllDeclaration'
            ) {
                const source = statement.source?.value;
                if (source === undefined) {
                    // An export of a declaration: its initializers run at load.
                } else if (source.startsWith('.')) {
                    visit(resolve(dirname(path), source));
                    continue;
                } else if (source.startsWith('node:')) {
                    continue;
                } else {
                    found.push(`${name} imports ${source}, which may do anything at load`);
                    continue;
                }
            }
            for (const call of loadTimeCalls(statement)) {
                if (!PURE_CALLS.has(call) && allowed.get(path) !== call) {
                    found.push(`${name} calls ${call} at load`);
                }
            }
        }
    }
    visit(start);
    return found;
}

/** The first import of `entry`, resolved, or undefined. */
function firstImport(entry) {
    const statement = parse(entry).body.find((node) => node.type === 'ImportDeclaration');
    return statement === undefined ? undefined : resolve(dirname(entry), statement.source.value);
}

test('every script that runs Erden outside vitest and the gate isolates before anything else loads', () => {
    const found = [];
    function walk(directory) {
        for (const entry of readdirSync(directory, { withFileTypes: true })) {
            const path = join(directory, entry.name);
            if (entry.isDirectory() && entry.name !== 'node_modules') {
                walk(path);
            } else if (
                entry.name.endsWith('.mjs') &&
                /^import '[^']*isolate-first\.mjs';|isolateProcessHome\(/mu.test(readFileSync(path, 'utf8'))
            ) {
                found.push(slashed(path));
            }
        }
    }
    for (const directory of ['bench', 'scripts', join('reasoner', 'distribution')]) {
        walk(join(repository, directory));
    }
    const helpers = ['scripts/lib/isolate-first.mjs', 'scripts/lib/isolated-home.mjs'];
    const entries = found.filter((path) => !helpers.includes(path) && !path.startsWith('scripts/test/')).sort();
    assert.deepEqual(entries, ISOLATING_ENTRIES);
    for (const entry of ISOLATING_ENTRIES) {
        const path = join(repository, entry);
        assert.equal(firstImport(path), ISOLATE_FIRST, `${entry} imports scripts/lib/isolate-first.mjs first`);
        assert.doesNotMatch(
            readFileSync(path, 'utf8'),
            /isolateProcessHome\(/u,
            `${entry} isolates through isolate-first.mjs only`,
        );
    }
});

test('nothing loaded before the isolation has a side effect', () => {
    assert.deepEqual(sideEffectsAtLoad(ISOLATE_FIRST, new Map([[ISOLATE_FIRST, 'isolateProcessHome']])), []);
});

test('the scan finds a module that compiles, writes or spawns at load', () => {
    const root = makeTestTempRoot('erden-isolate-first-test-');
    try {
        mkdirSync(join(root, 'lib'));
        writeFileSync(
            join(root, 'first.mjs'),
            "import './lib/timer.mjs';\nimport { x } from './lib/pure.mjs';\nexport const y = x;\n",
        );
        writeFileSync(
            join(root, 'lib', 'pure.mjs'),
            "import { join } from 'node:path';\nexport const x = Object.freeze([join('a', 'b')]);\nexport function later() { return compile(); }\n",
        );
        writeFileSync(
            join(root, 'lib', 'timer.mjs'),
            "import { spawnSync } from 'node:child_process';\nimport { mkdtempSync } from 'node:fs';\nimport 'some-package';\nconst TIMER = timerBinary();\nconst dir = mkdtempSync('x');\nspawnSync('cc');\nfunction timerBinary() { return 1; }\n",
        );
        const found = sideEffectsAtLoad(join(root, 'first.mjs'), new Map(), root);
        assert.deepEqual(found, [
            'lib/timer.mjs imports some-package, which may do anything at load',
            'lib/timer.mjs calls timerBinary at load',
            'lib/timer.mjs calls mkdtempSync at load',
            'lib/timer.mjs calls spawnSync at load',
        ]);
    } finally {
        cleanupTestTempRoot(root);
    }
});

test('names are relative and slashed on every platform', () => {
    const base = win32.join('D:\\', 'work tree', 'erden');
    assert.equal(slashed(win32.join(base, 'bench', 'cli', 'run.mjs'), base, win32), 'bench/cli/run.mjs');
    assert.equal(
        slashed(win32.join(base, 'scripts', 'test', 'x.test.mjs'), base, win32).startsWith('scripts/test/'),
        true,
    );
    assert.equal(
        slashed(nodePath.posix.join('/var/empty', 'erden', 'lib', 'timer.mjs'), '/var/empty/erden', nodePath.posix),
        'lib/timer.mjs',
    );
});
