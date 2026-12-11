import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';

import { classifyChanges, isDocumentation } from '../ci-changes.mjs';
import { checkSteps, suiteDecision, testSteps } from '../gate.mjs';

test('a documentation-only change skips the full suites', function () {
    assert.deepEqual(
        classifyChanges([
            'README.md',
            'CHANGELOG.md',
            'CONTRIBUTING.md',
            'SECURITY.md',
            'TRADEMARKS.md',
            'docs/query.md',
            'docs/guides/first-project.md',
        ]),
        { full: false },
    );
});

test('anything that builds, packs or ships runs every suite', function () {
    for (const file of [
        'package.json',
        'pnpm-lock.yaml',
        'apps/cli/src/main.ts',
        'apps/cli/README.md',
        'packages/ontology/README.md',
        'reasoner/qualification/REPORT.md',
        'scripts/ci-changes.mjs',
        '.github/workflows/ci.yml',
        '.node-version',
        'LICENSE',
        'NOTICE',
        'REUSE.toml',
        'docs/diagram.svg',
        'docs/readme.txt',
        'workers/install/README.md',
    ]) {
        assert.deepEqual(classifyChanges(['docs/query.md', file]), { full: true }, file);
    }
});

test('an empty change set runs every suite', function () {
    assert.deepEqual(classifyChanges([]), { full: true });
});

test('documentation patterns match whole repository paths only', function () {
    assert.equal(isDocumentation('README.md'), true);
    assert.equal(isDocumentation('docs/a/b/c.md'), true);
    assert.equal(isDocumentation('README.md.bak'), false);
    assert.equal(isDocumentation('xdocs/a.md'), false);
    assert.equal(isDocumentation('docs.md'), false);
    assert.equal(isDocumentation('LICENSES/README.md'), false);
});

test('check:docs runs the checks that read documentation', function () {
    const scripts = JSON.parse(readFileSync(new URL('../../package.json', import.meta.url), 'utf8')).scripts;
    for (const script of ['check:boundaries', 'format:check', 'test:guards']) {
        assert.ok(scripts['check:docs'].includes(`pnpm run ${script}`), script);
    }
});

test('the gate runs the same documentation checks as check:docs, and the audits', function () {
    const scripts = JSON.parse(readFileSync(new URL('../../package.json', import.meta.url), 'utf8')).scripts;
    const steps = [...checkSteps({ full: false }), ...testSteps({ scratch: '/nonexistent', full: false })];
    const names = steps.map((step) => step.name);
    for (const script of scripts['check:docs'].split(' && ')) {
        assert.ok(names.includes(script), script);
    }
    assert.ok(names.includes('pnpm run audit'));
    assert.ok(names.includes('audit history'));
    assert.ok(!names.some((name) => name.startsWith('engine ') || name.startsWith('cargo ')));
});

test('the gate runs every suite when it cannot tell, or is told to', function () {
    assert.equal(suiteDecision({ environment: { ERDEN_GATE_FULL: '1' } }).full, true);
    assert.equal(suiteDecision({ base: 'no-such-ref', environment: {} }).full, true);
    assert.ok(checkSteps().length > checkSteps({ full: false }).length);
});
