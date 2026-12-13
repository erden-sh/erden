import assert from 'node:assert/strict';
import { join } from 'node:path';
import { test } from 'node:test';

import { UNISOLATED_STEPS, checkSteps, stepEnvironment, testSteps } from '../gate.mjs';

const PLATFORMS = ['linux', 'darwin', 'win32'];

/** Both gates' steps, listed as if on `platform`: the targets are given, so no step listing asks the host for its own. */
function stepsOn(platform) {
    const original = Object.getOwnPropertyDescriptor(process, 'platform');
    Object.defineProperty(process, 'platform', { ...original, value: platform });
    try {
        return [
            ...checkSteps(),
            ...testSteps({
                scratch: join('/var/empty', 'erden-gate-steps-test'),
                target: 'x86_64-unknown-linux-gnu',
                musl: 'x86_64-unknown-linux-musl',
            }),
        ];
    } finally {
        Object.defineProperty(process, 'platform', original);
    }
}

const shared = { HOME: 'real home', PATH: 'path' };
const isolated = { HOME: 'temporary home', PATH: 'path' };

/** What a step runs, for its argv function's sake without running it: its name says that too. */
function runsTestsOrErden(step) {
    return /cargo test|pnpm run (?:test|check|build|lint|typecheck|audit|determinism)|engine |determinism|qualification|w3c|cross-check|audit history/iu.test(
        step.name,
    );
}

for (const platform of PLATFORMS) {
    test(`every gate step that runs tests or Erden commands runs in the tests' environment (as on ${platform})`, () => {
        const steps = stepsOn(platform);
        const unisolated = [];
        for (const step of steps) {
            const environment = stepEnvironment(step, { shared, isolated });
            if (environment.HOME !== isolated.HOME) {
                unisolated.push(step.name);
            }
        }
        assert.deepEqual([...new Set(unisolated)], [...UNISOLATED_STEPS]);
        // The cargo tests of every crate, and the determinism and qualification scripts, are among the isolated ones.
        for (const crate of ['reasoner', 'shacl', 'native-gate', 'native-cli', 'native-package-format']) {
            assert.ok(
                steps.some((step) => step.name === `cargo test ${crate}`),
                `the gate runs cargo test ${crate}`,
            );
        }
        assert.ok(steps.filter(runsTestsOrErden).length > 20);
        for (const step of steps.filter(runsTestsOrErden)) {
            assert.equal(stepEnvironment(step, { shared, isolated }).HOME, isolated.HOME, step.name);
        }
    });

    test(`the steps that run outside it only install the workspace (as on ${platform})`, () => {
        for (const step of stepsOn(platform).filter((candidate) => UNISOLATED_STEPS.includes(candidate.name))) {
            assert.deepEqual(step.argv, ['pnpm', 'run', 'bootstrap:workspace']);
        }
    });
}

test("a step outside the list cannot leave the tests' environment, nor set its variables itself", () => {
    assert.throws(
        () => stepEnvironment({ name: 'cargo test example', isolated: false }, { shared, isolated }),
        /not one that may run outside/u,
    );
    for (const name of [
        'HOME',
        'XDG_CACHE_HOME',
        'LOCALAPPDATA',
        'npm_config_cache',
        'PNPM_HOME',
        'COREPACK_HOME',
        'TMPDIR',
    ]) {
        assert.throws(
            () => stepEnvironment({ name: 'cargo test example', env: { [name]: 'real home' } }, { shared, isolated }),
            new RegExp(`sets ${name}`, 'u'),
        );
    }
    assert.equal(
        stepEnvironment({ name: 'cargo test example', env: { CARGO_TARGET_DIR: 'target' } }, { shared, isolated })
            .CARGO_TARGET_DIR,
        'target',
    );
});
