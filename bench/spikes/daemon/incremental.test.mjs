// Differential check: the dependency cone over an edit sequence, and the daemon's
// report versus a full CLI recompute of the same bytes. The cone never replaces
// the check; a non-empty or doubtful cone falls through to that full recompute.
import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { cpSync, mkdtempSync, readFileSync, rmSync, utimesSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { test } from 'node:test';

import { observeEdit, resetEditSnapshots } from './incremental.mjs';

const repo = new URL('../../..', import.meta.url).pathname;
const fixture = join(repo, 'bench/latency/fixtures/pass');
const cli = join(repo, 'apps/cli/dist/bin.js');
const client = join(repo, 'bench/spikes/daemon/client/target/release/erden-check');

function shape(analysis, name) {
    return analysis.shapes.find((item) => item.id.endsWith(name));
}

test('a moduleName edit touches ModuleShape and not FunctionShape', () => {
    resetEditSnapshots();
    const root = mkdtempSync(join(tmpdir(), 'erden-cone-'));
    try {
        cpSync(fixture, root, { recursive: true });
        const baseline = observeEdit(root);
        assert.equal(baseline.baseline, true);
        assert.equal(baseline.entailments, 'baseline');
        const ontology = join(root, 'ontology.ttl');
        writeFileSync(
            ontology,
            readFileSync(ontology, 'utf8').replace('gate:moduleName "src/auth"', 'gate:moduleName "src/auth-2"'),
        );
        const edited = observeEdit(root);
        assert.equal(edited.tier, 'cone');
        assert.deepEqual(edited.canonicalized, ['ontology.ttl']);
        assert.equal(edited.doubtful, false);
        assert.equal(edited.added, 1);
        assert.equal(edited.removed, 1);
        assert.equal(edited.entailments, 'doubtful');
        assert.equal(shape(edited, 'ModuleShape')?.affected, true);
        assert.equal(shape(edited, 'FunctionShape')?.affected, false);
    } finally {
        rmSync(root, { recursive: true, force: true });
    }
});

test('a comment edit has an empty triple delta, so no shape is affected', () => {
    resetEditSnapshots();
    const root = mkdtempSync(join(tmpdir(), 'erden-cone-'));
    try {
        cpSync(fixture, root, { recursive: true });
        observeEdit(root);
        const ontology = join(root, 'ontology.ttl');
        writeFileSync(ontology, `${readFileSync(ontology, 'utf8')}\n# comment only\n`);
        const edited = observeEdit(root);
        assert.equal(edited.tier, 'graph');
        assert.deepEqual(edited.canonicalized, ['ontology.ttl']);
        assert.equal(edited.doubtful, false);
        assert.equal(edited.added, 0);
        assert.equal(edited.removed, 0);
        assert.equal(edited.entailments, 'unchanged');
        assert.deepEqual(edited.affectedShapes, []);
    } finally {
        rmSync(root, { recursive: true, force: true });
    }
});

test('unchanged metadata does not canonicalize, and a timestamp-only change stops at the byte hash', () => {
    resetEditSnapshots();
    const root = mkdtempSync(join(tmpdir(), 'erden-cone-'));
    try {
        cpSync(fixture, root, { recursive: true });
        const baseline = observeEdit(root);
        assert.equal(baseline.tier, 'baseline');
        assert.ok(baseline.canonicalized.includes('ontology.ttl'));
        const again = observeEdit(root);
        assert.equal(again.tier, 'metadata');
        assert.deepEqual(again.canonicalized, []);
        const ontology = join(root, 'ontology.ttl');
        const now = new Date();
        utimesSync(ontology, now, now);
        const touched = observeEdit(root);
        assert.equal(touched.tier, 'bytes');
        assert.deepEqual(touched.canonicalized, []);
    } finally {
        rmSync(root, { recursive: true, force: true });
    }
});

test('reordering triples and a shapes comment keep the canonical graph', () => {
    resetEditSnapshots();
    const root = mkdtempSync(join(tmpdir(), 'erden-cone-'));
    try {
        cpSync(fixture, root, { recursive: true });
        observeEdit(root);
        const ontology = join(root, 'ontology.ttl');
        const text = readFileSync(ontology, 'utf8');
        writeFileSync(
            ontology,
            text.replace(
                'gate:login a gate:ExportedFunction ;\n    gate:functionName "login" ;\n    gate:calls gate:checkToken .\n\ngate:checkToken a gate:Function ;\n    gate:functionName "checkToken" .',
                'gate:checkToken a gate:Function ;\n    gate:functionName "checkToken" .\n\ngate:login a gate:ExportedFunction ;\n    gate:functionName "login" ;\n    gate:calls gate:checkToken .',
            ),
        );
        const reordered = observeEdit(root);
        assert.equal(reordered.tier, 'graph');
        assert.deepEqual(reordered.canonicalized, ['ontology.ttl']);
        const shapes = join(root, 'shapes.ttl');
        writeFileSync(shapes, `${readFileSync(shapes, 'utf8')}\n# shape comment\n`);
        const commented = observeEdit(root);
        assert.equal(commented.tier, 'graph');
        assert.deepEqual(commented.canonicalized, ['shapes.ttl']);
    } finally {
        rmSync(root, { recursive: true, force: true });
    }
});

test('daemon output matches a full CLI recompute across the edit sequence', () => {
    const root = mkdtempSync(join(tmpdir(), 'erden-diff-'));
    const project = join(root, 'project');
    const run = join(root, 'run');
    cpSync(fixture, project, { recursive: true });
    const env = { ...process.env, ERDEN_BENCH_RUN_DIR: run };
    try {
        spawnSync(client, ['--daemon-stop'], { env });
        const started = spawnSync(client, ['--daemon-start'], { env });
        assert.equal(started.status, 0);
        const edits = [
            {
                apply: (text) => text.replace('gate:moduleName "src/auth"', 'gate:moduleName "src/auth-9"'),
                reuse: false,
            },
            { apply: (text) => `${text}\n# still no triples\n`, reuse: true },
            {
                apply: (text) => text.replace('gate:functionName "login"', 'gate:functionName "signIn"'),
                reuse: false,
            },
        ];
        const ontology = join(project, 'ontology.ttl');
        let previous = null;
        for (const edit of edits) {
            writeFileSync(ontology, edit.apply(readFileSync(ontology, 'utf8')));
            const daemon = spawnSync(client, ['check', project, '--offline', '--json'], { env });
            const full = spawnSync(process.execPath, [cli, 'check', project, '--offline', '--json']);
            assert.equal(daemon.status, full.status);
            assert.deepEqual(daemon.stderr, full.stderr);
            if (edit.reuse) {
                // The stored check is reused. A fresh CLI run mints new axiom ids because those ids
                // still hash the whole file; that digest split is a separate spike.
                assert.deepEqual(daemon.stdout, previous);
                assert.equal(full.status, 0);
            } else {
                assert.deepEqual(daemon.stdout, full.stdout);
            }
            previous = daemon.stdout;
        }
    } finally {
        spawnSync(client, ['--daemon-stop'], { env });
        rmSync(root, { recursive: true, force: true });
    }
});
