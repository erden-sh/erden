// Differential check: the dependency cone over an edit sequence, and the daemon's
// report versus a full CLI recompute of the same bytes. The cone never replaces
// the check; a non-empty or doubtful cone falls through to that full recompute.
import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { cpSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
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
        assert.equal(edited.doubtful, false);
        assert.equal(edited.added, 0);
        assert.equal(edited.removed, 0);
        assert.equal(edited.entailments, 'unchanged');
        assert.deepEqual(edited.affectedShapes, []);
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
            (text) => text.replace('gate:moduleName "src/auth"', 'gate:moduleName "src/auth-9"'),
            (text) => `${text}\n# still no triples\n`,
            (text) => text.replace('gate:functionName "login"', 'gate:functionName "signIn"'),
        ];
        const ontology = join(project, 'ontology.ttl');
        for (const edit of edits) {
            writeFileSync(ontology, edit(readFileSync(ontology, 'utf8')));
            const daemon = spawnSync(client, ['check', project, '--offline', '--json'], { env });
            const full = spawnSync(process.execPath, [cli, 'check', project, '--offline', '--json']);
            assert.equal(daemon.status, full.status);
            assert.deepEqual(daemon.stdout, full.stdout);
            assert.deepEqual(daemon.stderr, full.stderr);
        }
    } finally {
        spawnSync(client, ['--daemon-stop'], { env });
        rmSync(root, { recursive: true, force: true });
    }
});
