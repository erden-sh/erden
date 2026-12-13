import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import { test } from 'node:test';

import { checkedPaths, pickRun } from '../engine-apply-mint.mjs';
import { MINT_RECORDS, porcelainPaths, recordsToRestore } from '../engine-mint-finalize.mjs';
import { decide } from '../engine-mint-status.mjs';
import {
    ENGINE_PINS_DOC,
    isEngineInput,
    isPinPath,
    stalePinsAdvice,
    withStalePinsAdvice,
} from '../lib/engine-pins.mjs';

test('pin paths are what a mint writes and nothing else', () => {
    for (const path of [
        'reasoner/qualification/mint.json',
        'reasoner/linux-x64-gnu/package.json',
        'reasoner/win32-x64-msvc/test/index.test.ts',
        'shacl/distribution/src/artifacts.js',
        'shacl/qualification/binary-reproducibility.json',
    ]) {
        assert.equal(isPinPath(path), true, path);
    }
    for (const path of [
        'reasoner/erden-reasoner/src/main.rs',
        'reasoner/Cargo.lock',
        'reasoner/linux-x64-gnu/bin/erden-reasoner',
        '../x',
        '/etc/passwd',
        'reasoner/../scripts/a.mjs',
        'package.json',
        'pnpm-lock.yaml',
    ]) {
        assert.equal(isPinPath(path), false, path);
    }
    assert.equal(isEngineInput('reasoner/Cargo.toml'), true);
    assert.equal(isEngineInput('reasoner/qualification/mint.json'), false);
    assert.equal(isEngineInput('docs/engine-pins.md'), false);
});

test('an artifact with a path outside the pins is refused whole', () => {
    assert.deepEqual(checkedPaths('reasoner/qualification/mint.json\nreasoner/linux-x64-gnu/\n'), [
        'reasoner/qualification/mint.json',
    ]);
    assert.throws(
        () => checkedPaths('reasoner/qualification/mint.json\nscripts/evil.mjs\n'),
        /not an engine pin file/u,
    );
    assert.throws(() => checkedPaths('../../outside/.profile\n'), /not an engine pin file/u);
});

test('the run for the pull request head is the newest one at that commit', () => {
    const runs = [
        { databaseId: 3, headSha: 'b', status: 'completed' },
        { databaseId: 2, headSha: 'a', status: 'completed' },
        { databaseId: 1, headSha: 'a', status: 'completed' },
    ];
    assert.equal(pickRun(runs, 'a').databaseId, 2);
    assert.equal(pickRun(runs, 'c'), undefined);
});

test('a push mints unless the pins match and only pin files changed', () => {
    assert.equal(decide({ pinsMatch: false, changedPaths: [] }).needed, true);
    assert.equal(decide({ pinsMatch: true, changedPaths: undefined }).needed, true);
    assert.equal(decide({ pinsMatch: true, changedPaths: ['reasoner/erden-reasoner/src/lib.rs'] }).needed, true);
    assert.equal(
        decide({
            pinsMatch: true,
            changedPaths: ['reasoner/qualification/mint.json', 'reasoner/darwin-arm64/metadata.json'],
        }).needed,
        false,
    );
});

test('a stale-pin failure names the commands and the doc', () => {
    const advice = stalePinsAdvice();
    for (const text of [
        'engine pins are stale',
        'engine-mint',
        'pnpm engine:apply-mint',
        'pnpm engine:unpin',
        ENGINE_PINS_DOC,
    ]) {
        assert.match(advice, new RegExp(text.replace(/[.*+?^${}()|[\]\\]/gu, '\\$&'), 'u'));
    }
    assert.throws(
        () =>
            withStalePinsAdvice(() => {
                throw new Error('built X, not the pinned Y');
            }),
        /built X, not the pinned Y[\s\S]*pnpm engine:apply-mint/u,
    );
});

test('a mint keeps a new record when the source changed, even with byte-identical binaries', () => {
    const shaclRecord = MINT_RECORDS.shacl;
    const reasonerRecord = MINT_RECORDS.reasoner;
    // A change to shacl/erden-shacl/tests/: the rebuilt binaries are the pinned ones, so only the records changed, but
    // the committed shacl record names the old crate tree. Its new record (the new tree, the same hashes) is the pin.
    assert.deepEqual(
        recordsToRestore({
            matchedSource: { reasoner: true, shacl: false },
            changedPaths: [reasonerRecord, shaclRecord],
        }),
        ['reasoner'],
    );
    // A mint of a source the pins already match: each record changed only its run, so both are put back and nothing
    // is left to apply.
    assert.deepEqual(
        recordsToRestore({
            matchedSource: { reasoner: true, shacl: true },
            changedPaths: [reasonerRecord, shaclRecord],
        }),
        ['reasoner', 'shacl'],
    );
    // New binaries: the record goes with them, whatever the source check said.
    assert.deepEqual(
        recordsToRestore({
            matchedSource: { reasoner: true, shacl: true },
            changedPaths: [shaclRecord, 'shacl/linux-x64-gnu/metadata.json', 'shacl/distribution/src/artifacts.js'],
        }),
        ['reasoner'],
    );
    assert.deepEqual(
        recordsToRestore({ matchedSource: { reasoner: false, shacl: false }, changedPaths: [reasonerRecord] }),
        [],
    );
    assert.deepEqual(porcelainPaths(` M ${shaclRecord}\n?? shacl/new/package.json\nR  a -> ${reasonerRecord}\n`), [
        shaclRecord,
        'shacl/new/package.json',
        reasonerRecord,
    ]);
});

test('engine-pins.yml decides from the finalized pins with the mint records counted', () => {
    const workflow = readFileSync(
        join(import.meta.dirname, '..', '..', '.github', 'workflows', 'engine-pins.yml'),
        'utf8',
    );
    assert.match(workflow, /node scripts\/engine-mint-finalize\.mjs --artifacts engines --run-id "\$GITHUB_RUN_ID"/u);
    const changed = /changed=\$\(git status --porcelain -- reasoner shacl([^)]*)\)/u.exec(workflow);
    assert.ok(changed, 'the changed-pins check');
    for (const record of Object.values(MINT_RECORDS)) {
        assert.ok(!changed[1].includes(record), `${record} is excluded from the changed-pins check`);
    }
    const mint = readFileSync(join(import.meta.dirname, '..', '..', '.github', 'workflows', 'engine-mint.yml'), 'utf8');
    assert.ok(
        mint.includes("- 'scripts/engine-mint-finalize.mjs'"),
        'engine-mint.yml runs when the finalize step changes',
    );
});
