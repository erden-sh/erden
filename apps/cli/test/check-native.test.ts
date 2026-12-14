import { chmodSync, cpSync, existsSync, mkdirSync, readdirSync, readFileSync, writeFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import { join } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';

import { afterEach, describe, expect, it } from 'vitest';

import { decodeCheckProjectReport } from '@erden/contracts';
import {
    locateNativeGate,
    makeNodeInstallProjectService,
    nodeCheckProjectService,
    nodeDoctorService,
    nodeInitProjectService,
    nodePackProjectService,
    nodeProjectDependenciesService,
    nodeProjectPathService,
    nodeStoreMaintenanceService,
    nodeStorePathService,
    NATIVE_GATE_RUNTIME,
    nativeGateRuntimeKey,
    runNativeGate,
    unavailableDependencyRegistry,
} from '@erden/project';

import { cleanupTestTempRoot, makeTestTempRoot } from '../../../scripts/lib/test-temp-root.mjs';
import { CLI_EXIT, runCli, type CliNativeGateRuntime, type CliRuntime } from '../src/index.js';

import { errorDocument } from './own-lines.js';

const FIXTURES = fileURLToPath(new URL('../../../bench/latency/fixtures/', import.meta.url));
/** Projects beyond the latency fixtures, each of which the native gate must answer as the legacy check does. */
const COVERAGE = fileURLToPath(new URL('../../../native-gate/fixtures/projects/', import.meta.url));
const BUILT_GATE = fileURLToPath(new URL('../../../native-gate/target/release/erden-gate', import.meta.url));
/** The gate's compiled-in pins cover this runtime only. */
const GATE_RUNTIME = nativeGateRuntimeKey() === NATIVE_GATE_RUNTIME;
const NOTE = /^erden: .+; running the full check\n$/u;

const roots: string[] = [];
afterEach(() => {
    for (const root of roots.splice(0)) {
        cleanupTestTempRoot(root);
    }
});

function scratch(): string {
    const root = makeTestTempRoot('erden-cli-check-native-');
    roots.push(root);
    return root;
}

/** A copy of a latency fixture as `<root>/project`. */
function project(name: 'pass' | 'fail'): string {
    const root = scratch();
    cpSync(join(FIXTURES, name), join(root, 'project'), { recursive: true });
    // The check accepts only canonical 0644 manifest and lock modes; a checkout's umask may differ.
    for (const file of ['erden.config.json', 'erden.lock']) {
        chmodSync(join(root, 'project', file), 0o644);
    }
    return root;
}

/** A stand-in gate: a shell script that writes `stderr` and exits with `code`. */
function fakeGate(code: number, stderr: string): string {
    const directory = scratch();
    const path = join(directory, 'erden-gate');
    writeFileSync(path, `#!/bin/sh\nprintf '%s\\n' '${stderr}' >&2\nexit ${String(code)}\n`);
    chmodSync(path, 0o755);
    return path;
}

interface Captured {
    readonly runtime: CliRuntime;
    readonly stdout: string[];
    readonly stderr: string[];
    readonly gateRuns: string[];
    /** The check paths the command reported for telemetry, in order. */
    readonly paths: string[];
}

function capture(cwd: string, environment: Readonly<Record<string, string>>, gate?: CliNativeGateRuntime): Captured {
    const stdout: string[] = [];
    const stderr: string[] = [];
    const gateRuns: string[] = [];
    const paths: string[] = [];
    const cache = join(scratch(), 'cache');
    mkdirSync(cache, { recursive: true });
    const env: Record<string, string | undefined> = {
        PATH: process.env.PATH,
        HOME: process.env.HOME,
        XDG_CACHE_HOME: cache,
        ...environment,
    };
    const recorded: CliNativeGateRuntime = {
        locate: gate?.locate ?? ((environment_) => locateNativeGate({ environment: environment_ })),
        run: async (input) => {
            gateRuns.push(input.gate);
            return await (gate?.run ?? runNativeGate)(input);
        },
    };
    const runtime: CliRuntime = {
        cwd: () => cwd,
        stdout: { write: (text) => void stdout.push(text) },
        stderr: { write: (text) => void stderr.push(text) },
        environment: () => env,
        nativeGate: recorded,
        recordCheckPath: (path) => void paths.push(path),
        services: {
            check: nodeCheckProjectService,
            init: nodeInitProjectService,
            doctor: nodeDoctorService,
            install: makeNodeInstallProjectService(unavailableDependencyRegistry),
            dependencies: nodeProjectDependenciesService,
            path: nodeProjectPathService,
            pack: nodePackProjectService,
            storePath: nodeStorePathService,
            storeMaintenance: nodeStoreMaintenanceService,
        },
    };
    return { runtime, stdout, stderr, gateRuns, paths };
}

/** A gate that is found and answers `outcome`, without running anything. */
function stubGate(outcome: Awaited<ReturnType<CliNativeGateRuntime['run']>>): CliNativeGateRuntime {
    return {
        locate: () => ({ kind: 'found', path: '/stub/erden-gate', source: 'environment' }),
        run: async () => await Promise.resolve(outcome),
    };
}

describe('the check path erden check reports for telemetry', () => {
    const ARGS = ['check', 'project', '--offline', '--json'];

    // Runs the real check twice, about 0.9 s at load 22: a budget that holds on a loaded host.
    it('reports legacy when the Node.js check runs, whether the flag is off or the gate is absent', async () => {
        const off = capture(project('pass'), { ...LEGACY });
        expect(await runCli(ARGS, off.runtime)).toBe(CLI_EXIT.success);
        expect(off.paths).toEqual(['legacy']);
        const absent = capture(project('pass'), { ERDEN_NATIVE_GATE: ABSENT });
        expect(await runCli(ARGS, absent.runtime)).toBe(CLI_EXIT.success);
        expect(absent.paths).toEqual(['legacy']);
    }, 20_000);

    it('reports legacy when the gate leaves the project to the Node.js check', async () => {
        const captured = capture(project('pass'), {}, stubGate({ kind: 'unsupported', reason: 'not this one' }));
        expect(await runCli(ARGS, captured.runtime)).toBe(CLI_EXIT.success);
        expect(captured.gateRuns).toHaveLength(1);
        expect(captured.paths).toEqual(['legacy']);
    });

    it('reports native when the gate answers, and when it refuses for integrity', async () => {
        const legacy = capture(project('pass'), { ...LEGACY });
        expect(await runCli(ARGS, legacy.runtime)).toBe(CLI_EXIT.success);
        const report = decodeCheckProjectReport(JSON.parse(legacy.stdout[0] as string));
        const answered = capture(project('pass'), {}, stubGate({ kind: 'report', report }));
        expect(await runCli(ARGS, answered.runtime)).toBe(CLI_EXIT.success);
        expect(answered.paths).toEqual(['native']);
        const refused = capture(project('pass'), {}, stubGate({ kind: 'refused', reason: 'pin mismatch' }));
        expect(await runCli(ARGS, refused.runtime)).toBe(CLI_EXIT.operational);
        expect(refused.paths).toEqual(['native']);
    });

    it('reports nothing when no path ran, and nothing for check-native', async () => {
        const usage = capture(project('pass'), {});
        expect(await runCli(['check', 'a', 'b', '--json'], usage.runtime)).toBe(CLI_EXIT.usage);
        expect(usage.paths).toEqual([]);
        const bad = capture(project('pass'), { ERDEN_FUTURE_FLAGS: 'nativeGate=yes' });
        expect(await runCli(ARGS, bad.runtime)).toBe(CLI_EXIT.usage);
        expect(bad.paths).toEqual([]);
        const native = capture(project('pass'), {}, stubGate({ kind: 'refused', reason: 'pin mismatch' }));
        expect(await runCli(['check-native', 'project', '--json'], native.runtime)).toBe(CLI_EXIT.operational);
        expect(native.paths).toEqual([]);
    });
});

/**
 * Renumbers the n3 parser's blank-node labels (`n3-N`) in order of first appearance. The parser's counter is per
 * process, so a second check in one process gives the same nodes higher labels.
 */
/**
 * The n3 module the legacy check parses with. Its blank-node counter is process-wide, and this
 * test runs many legacy checks in one process.
 */
const N3 = (await import(
    pathToFileURL(createRequire(new URL('../../../packages/ontology/package.json', import.meta.url)).resolve('n3')).href
)) as { readonly DataFactory: { blankNode(): { readonly value: string } } };

/** The label n3's next unnamed blank node takes: the count a fresh process would have started from. */
function blankCounter(): number {
    return Number(N3.DataFactory.blankNode().value.slice('n3-'.length)) + 1;
}

/**
 * Run the legacy check as a fresh process would: its report's n3 blank labels are shifted back by
 * the counter's value when the check began, exactly, so the result is the bytes a separate
 * process writes (the bench and the golden files compare those).
 */
async function runLegacy(argv: ReadonlyArray<string>, captured: Captured): Promise<number> {
    const offset = blankCounter();
    const code = await runCli([...argv], captured.runtime);
    for (const [index, text] of captured.stdout.entries()) {
        captured.stdout[index] = text.replace(/\bn3-(\d+)\b/gu, (_, value: string) => {
            const fresh = Number(value) - offset;
            if (fresh < 0) {
                throw new Error(`blank label n3-${value} predates the legacy check`);
            }
            return `n3-${String(fresh)}`;
        });
    }
    return code;
}

const ABSENT = '/nonexistent/erden-gate';
/** The flag turned off: the legacy check, whatever gate this checkout has built. */
const LEGACY = Object.freeze({ ERDEN_FUTURE_FLAGS: 'nativeGate=false' });

describe('erden check and the nativeGate future flag', () => {
    it('runs the legacy check when the flag is off', async () => {
        const root = project('pass');
        const captured = capture(root, { ...LEGACY, ERDEN_NATIVE_GATE: BUILT_GATE });
        expect(await runCli(['check', 'project', '--offline', '--json'], captured.runtime)).toBe(CLI_EXIT.success);
        expect(captured.gateRuns).toEqual([]);
        expect(captured.stderr).toEqual([]);
        expect(captured.stdout).toHaveLength(1);
        expect(JSON.parse(captured.stdout[0] as string)).toMatchObject({ outcome: 'passed' });
    });

    it('runs the legacy check without a note when the flag is on by default and the gate is absent', async () => {
        const root = project('pass');
        const captured = capture(root, { ERDEN_NATIVE_GATE: ABSENT });
        expect(await runCli(['check', 'project', '--offline', '--json'], captured.runtime)).toBe(CLI_EXIT.success);
        expect(captured.gateRuns).toEqual([]);
        expect(captured.stderr).toEqual([]);
        expect(captured.stdout).toHaveLength(1);
        expect(JSON.parse(captured.stdout[0] as string)).toMatchObject({ outcome: 'passed' });
    });

    it('runs the legacy check with one note on standard error when the flag is set and the gate is absent', async () => {
        const root = project('pass');
        const captured = capture(root, { ERDEN_FUTURE_FLAGS: 'nativeGate', ERDEN_NATIVE_GATE: ABSENT });
        expect(await runCli(['check', 'project', '--offline', '--json'], captured.runtime)).toBe(CLI_EXIT.success);
        expect(captured.gateRuns).toEqual([]);
        expect(captured.stderr).toHaveLength(1);
        expect(captured.stderr[0]).toMatch(NOTE);
        expect(captured.stderr[0]).toContain('not available');
        // Standard output is still the one report.
        expect(captured.stdout).toHaveLength(1);
        expect(JSON.parse(captured.stdout[0] as string)).toMatchObject({ outcome: 'passed' });
    });

    it('turns the flag off by name and refuses a value that is not a boolean', async () => {
        const root = project('pass');
        const off = capture(root, { ERDEN_FUTURE_FLAGS: 'otherFlag, nativeGate=false', ERDEN_NATIVE_GATE: ABSENT });
        expect(await runCli(['check', 'project', '--json'], off.runtime)).toBe(CLI_EXIT.success);
        expect(off.stderr).toEqual([]);
        const bad = capture(root, { ERDEN_FUTURE_FLAGS: 'nativeGate=yes' });
        expect(await runCli(['check', 'project', '--json'], bad.runtime)).toBe(CLI_EXIT.usage);
        expect(bad.stdout).toEqual([]);
        expect(errorDocument(bad.stderr)).toMatchObject({ code: 'CLI_USAGE' });
    });

    describe.skipIf(!GATE_RUNTIME)('with a gate on this runtime', () => {
        it('falls back with a note when the gate refuses the project as unsupported', async () => {
            const root = project('pass');
            const gate = fakeGate(3, 'this gate does not check package dependencies [NATIVE_GATE_UNSUPPORTED]');
            const captured = capture(root, { ERDEN_FUTURE_FLAGS: 'nativeGate', ERDEN_NATIVE_GATE: gate });
            expect(await runCli(['check', 'project', '--offline', '--json'], captured.runtime)).toBe(CLI_EXIT.success);
            expect(captured.gateRuns).toEqual([gate]);
            expect(captured.stderr).toHaveLength(1);
            expect(captured.stderr[0]).toMatch(NOTE);
            expect(captured.stderr[0]).toContain('this gate does not check package dependencies');
            expect(JSON.parse(captured.stdout[0] as string)).toMatchObject({ outcome: 'passed' });
        });

        it('falls back without a note under the default when the gate refuses the project as unsupported', async () => {
            const root = project('pass');
            const gate = fakeGate(3, 'this gate does not check package dependencies [NATIVE_GATE_UNSUPPORTED]');
            const captured = capture(root, { ERDEN_NATIVE_GATE: gate });
            expect(await runCli(['check', 'project', '--offline', '--json'], captured.runtime)).toBe(CLI_EXIT.success);
            expect(captured.gateRuns).toEqual([gate]);
            expect(captured.stderr).toEqual([]);
            expect(JSON.parse(captured.stdout[0] as string)).toMatchObject({ outcome: 'passed' });
        });

        it('runs the legacy check without the gate when there is no cache directory for it', async () => {
            const root = project('pass');
            const gate = fakeGate(0, '');
            const silent = capture(root, { ERDEN_NATIVE_GATE: gate, XDG_CACHE_HOME: 'relative-cache' });
            expect(await runCli(['check', 'project', '--json'], silent.runtime)).toBe(CLI_EXIT.success);
            expect(silent.gateRuns).toEqual([]);
            expect(silent.stderr).toEqual([]);
            const noted = capture(root, {
                ERDEN_FUTURE_FLAGS: 'nativeGate',
                ERDEN_NATIVE_GATE: gate,
                XDG_CACHE_HOME: 'relative-cache',
            });
            expect(await runCli(['check', 'project', '--json'], noted.runtime)).toBe(CLI_EXIT.success);
            expect(noted.gateRuns).toEqual([]);
            expect(noted.stderr).toHaveLength(1);
            expect(noted.stderr[0]).toContain('cache directory');
        });

        it('surfaces an integrity refusal under the default too', async () => {
            const root = project('pass');
            const gate = fakeGate(3, 'a qualified engine binary does not match its pin [NATIVE_GATE_INTEGRITY]');
            const captured = capture(root, { ERDEN_NATIVE_GATE: gate });
            expect(await runCli(['check', 'project', '--offline', '--json'], captured.runtime)).toBe(
                CLI_EXIT.operational,
            );
            expect(captured.stdout).toEqual([]);
            expect(errorDocument(captured.stderr)).toMatchObject({ code: 'CHECK_NATIVE_GATE_REFUSED', exitCode: 3 });
        });

        it('runs the legacy check without a note under the default when reasoner limits are set', async () => {
            const root = project('pass');
            const gate = fakeGate(0, '');
            const captured = capture(root, { ERDEN_NATIVE_GATE: gate, ERDEN_REASONER_MAX_WALL_TIME_MS: '60000' });
            expect(await runCli(['check', 'project', '--json'], captured.runtime)).toBe(CLI_EXIT.success);
            expect(captured.gateRuns).toEqual([]);
            expect(captured.stderr).toEqual([]);
        });

        it('surfaces an integrity refusal and does not run the legacy check', async () => {
            const root = project('pass');
            const gate = fakeGate(3, 'a qualified engine binary does not match its pin [NATIVE_GATE_INTEGRITY]');
            const captured = capture(root, { ERDEN_FUTURE_FLAGS: 'nativeGate', ERDEN_NATIVE_GATE: gate });
            expect(await runCli(['check', 'project', '--offline', '--json'], captured.runtime)).toBe(
                CLI_EXIT.operational,
            );
            expect(captured.stdout).toEqual([]);
            const document = errorDocument(captured.stderr);
            expect(document).toMatchObject({ code: 'CHECK_NATIVE_GATE_REFUSED', exitCode: 3 });
            expect(String(document.message)).toContain('does not match its pin');
        });

        it('surfaces a gate that fails without a classification', async () => {
            const root = project('pass');
            const gate = fakeGate(101, 'thread main panicked');
            const captured = capture(root, { ERDEN_FUTURE_FLAGS: 'nativeGate', ERDEN_NATIVE_GATE: gate });
            expect(await runCli(['check', 'project', '--json'], captured.runtime)).toBe(CLI_EXIT.operational);
            expect(captured.stdout).toEqual([]);
            expect(errorDocument(captured.stderr)).toMatchObject({ code: 'CHECK_NATIVE_GATE_REFUSED' });
        });

        it('runs the legacy check with a note when reasoner limits are set', async () => {
            const root = project('pass');
            const gate = fakeGate(0, '');
            const captured = capture(root, {
                ERDEN_FUTURE_FLAGS: 'nativeGate',
                ERDEN_NATIVE_GATE: gate,
                ERDEN_REASONER_MAX_WALL_TIME_MS: '60000',
            });
            expect(await runCli(['check', 'project', '--json'], captured.runtime)).toBe(CLI_EXIT.success);
            expect(captured.gateRuns).toEqual([]);
            expect(captured.stderr[0]).toMatch(NOTE);
        });

        it('refuses a gate whose report is not a check report', async () => {
            const root = project('pass');
            const gate = fakeGate(0, '');
            const captured = capture(root, { ERDEN_NATIVE_GATE: gate });
            expect(await runCli(['check-native', 'project', '--json'], captured.runtime)).toBe(CLI_EXIT.operational);
            expect(captured.stdout).toEqual([]);
            expect(errorDocument(captured.stderr)).toMatchObject({ code: 'CHECK_NATIVE_GATE_REFUSED' });
        });
    });

    describe.skipIf(!GATE_RUNTIME || !existsSync(BUILT_GATE))('with the built native gate', () => {
        for (const name of ['pass', 'fail'] as const) {
            it(`writes the legacy report for the ${name} fixture, byte for byte`, async () => {
                const root = project(name);
                const legacy = capture(root, LEGACY);
                const native = capture(root, { ERDEN_FUTURE_FLAGS: 'nativeGate', ERDEN_NATIVE_GATE: BUILT_GATE });
                const byDefault = capture(root, { ERDEN_NATIVE_GATE: BUILT_GATE });
                const direct = capture(root, { ERDEN_NATIVE_GATE: BUILT_GATE });
                const expected = name === 'pass' ? CLI_EXIT.success : CLI_EXIT.semanticFailure;
                const argv = ['check', 'project', '--offline', '--json'];
                expect(await runLegacy(argv, legacy)).toBe(expected);
                expect(await runCli(argv, native.runtime)).toBe(expected);
                expect(await runCli(argv, byDefault.runtime)).toBe(expected);
                expect(await runCli(['check-native', ...argv.slice(1)], direct.runtime)).toBe(expected);
                expect(native.gateRuns).toEqual([BUILT_GATE]);
                expect(byDefault.gateRuns).toEqual([BUILT_GATE]);
                expect(direct.gateRuns).toEqual([BUILT_GATE]);
                expect(legacy.gateRuns).toEqual([]);
                for (const run of [native, byDefault, direct]) {
                    // Both paths use one id scheme (content-addressed axiom and inference ids), so the reports are
                    // equal as bytes, ids, digests, order and blank labels included, with no field masked.
                    expect(run.stdout).toHaveLength(1);
                    expect(run.stdout).toEqual(legacy.stdout);
                    // The same standard error as the legacy check: nothing on a pass, the CHECK_FAILED line otherwise.
                    // Only `command` is masked: it names the subcommand that ran.
                    expect(
                        run.stderr.map((text) => text.replace('"command":"check-native"', '"command":"check"')),
                    ).toEqual(legacy.stderr);
                }
            });
        }

        /** The legacy check and check-native on `<root>/project`: the same exit code, report bytes and error line. */
        async function expectSameReport(root: string): Promise<void> {
            const legacy = capture(root, LEGACY);
            const direct = capture(root, { ERDEN_NATIVE_GATE: BUILT_GATE });
            const argv = ['check', 'project', '--offline', '--json'];
            const code = await runLegacy(argv, legacy);
            expect(await runCli(['check-native', ...argv.slice(1)], direct.runtime)).toBe(code);
            expect(direct.gateRuns).toEqual([BUILT_GATE]);
            expect(direct.stdout).toHaveLength(1);
            expect(direct.stdout).toEqual(legacy.stdout);
            expect(direct.stderr.map((text) => text.replace('"command":"check-native"', '"command":"check"'))).toEqual(
                legacy.stderr,
            );
        }

        it('writes the legacy report for a new erden init project, byte for byte', async () => {
            const root = scratch();
            const init = capture(root, {});
            expect(await runCli(['init', 'project', '--json'], init.runtime)).toBe(CLI_EXIT.success);
            await expectSameReport(root);
        });

        for (const name of readdirSync(COVERAGE).sort()) {
            it(`writes the legacy report for the ${name} coverage fixture, byte for byte`, async () => {
                const root = scratch();
                cpSync(join(COVERAGE, name), join(root, 'project'), { recursive: true });
                for (const file of ['erden.config.json', 'erden.lock']) {
                    chmodSync(join(root, 'project', file), 0o644);
                }
                await expectSameReport(root);
            });
        }

        it('renders the native report as text without --json', async () => {
            const root = project('fail');
            const legacy = capture(root, LEGACY);
            const direct = capture(root, { ERDEN_NATIVE_GATE: BUILT_GATE });
            expect(await runLegacy(['check', 'project'], legacy)).toBe(CLI_EXIT.semanticFailure);
            expect(await runCli(['check-native', 'project'], direct.runtime)).toBe(CLI_EXIT.semanticFailure);
            expect(direct.stdout.join('')).toContain('FAILED');
            expect(direct.stdout).toEqual(legacy.stdout);
        });
    });
});

interface ReportInference {
    readonly id: string;
    readonly premiseIds: ReadonlyArray<string>;
    readonly justificationDigest: string;
}

/** The legacy check's JSON report of `<root>/project`, with the ontology changed by `edit` first. */
async function legacyReport(
    root: string,
    edit: (text: string) => string,
): Promise<{ readonly inputDigest: string; readonly inferred: ReadonlyArray<ReportInference> }> {
    const file = join(root, 'project', 'ontology.ttl');
    writeFileSync(file, edit(readFileSync(file, 'utf8')));
    const captured = capture(root, LEGACY);
    expect(await runCli(['check', 'project', '--offline', '--json'], captured.runtime)).toBe(CLI_EXIT.success);
    const report = JSON.parse(captured.stdout.join('')) as {
        readonly reasoning: { readonly inputDigest: string; readonly inferred: ReadonlyArray<ReportInference> };
    };
    return report.reasoning;
}

describe('the legacy check ids', () => {
    // The native gate's ids name content, not position or file bytes. The legacy check now uses the same scheme, so an
    // unrelated edit, here an inference that sorts first and a comment, leaves every existing id and digest in place.
    it('keeps every axiom and inference id across an unrelated edit', async () => {
        const root = project('pass');
        const before = await legacyReport(root, (text) => text);
        const after = await legacyReport(root, (text) =>
            text.replace(
                '\ngate:Module a owl:Class .\n',
                [
                    '',
                    '# An unrelated edit.',
                    'gate:Aaa a owl:Class ;',
                    '    rdfs:subClassOf gate:Abb .',
                    'gate:Abb a owl:Class .',
                    'gate:aaa a gate:Aaa .',
                    'gate:Module a owl:Class .',
                    '',
                ].join('\n'),
            ),
        );
        expect(after.inputDigest).not.toBe(before.inputDigest);
        expect(after.inferred.length).toBeGreaterThan(before.inferred.length);
        // Every inference keeps its id, its premise ids (axiom ids among them) and its justification digest.
        expect(after.inferred).toEqual(expect.arrayContaining([...before.inferred]));
        for (const item of [...before.inferred, ...after.inferred]) {
            expect(item.id).toMatch(/^inferred:[0-9a-f]{64}$/u);
        }
    });

    it('keeps every id across an edit to comments and layout only', async () => {
        const root = project('pass');
        const before = await legacyReport(root, (text) => text);
        const after = await legacyReport(root, (text) => `# A comment.\n${text}\n\n# Another.\n`);
        // The bytes changed, so the request digest did: each axiom's provenance keeps its source's digest.
        expect(after.inputDigest).not.toBe(before.inputDigest);
        expect(after.inferred).toEqual(before.inferred);
    });
});

describe('erden check-native', () => {
    it('fails with a clear error and exit 3 when there is no gate', async () => {
        const root = project('pass');
        const captured = capture(root, { ERDEN_NATIVE_GATE: ABSENT });
        expect(await runCli(['check-native', 'project', '--offline', '--json'], captured.runtime)).toBe(
            CLI_EXIT.operational,
        );
        expect(captured.stdout).toEqual([]);
        const document = errorDocument(captured.stderr);
        expect(document).toMatchObject({ command: 'check-native', code: 'CHECK_NATIVE_GATE_UNAVAILABLE', exitCode: 3 });
        expect(String(document.message)).toContain('The native gate is not available');
    });

    it('names the missing gate in text mode', async () => {
        const root = project('pass');
        const captured = capture(root, { ERDEN_NATIVE_GATE: ABSENT });
        expect(await runCli(['check-native', 'project'], captured.runtime)).toBe(CLI_EXIT.operational);
        expect(captured.stderr[0]).toMatch(
            /^The native gate is not available: .+ \[CHECK_NATIVE_GATE_UNAVAILABLE\]\n$/u,
        );
    });

    it('refuses a manifest the gate cannot read as a usage error', async () => {
        const root = project('pass');
        const captured = capture(root, { ERDEN_NATIVE_GATE: ABSENT });
        expect(
            await runCli(['check-native', '--config', 'project/erden.config.yaml', '--json'], captured.runtime),
        ).toBe(CLI_EXIT.usage);
        expect(errorDocument(captured.stderr)).toMatchObject({ code: 'CLI_USAGE' });
        expect(captured.gateRuns).toEqual([]);
    });

    it.skipIf(!GATE_RUNTIME)('does not fall back when the gate refuses the project', async () => {
        const root = project('pass');
        const gate = fakeGate(3, 'this gate reads @expect rows only [NATIVE_GATE_UNSUPPORTED]');
        const captured = capture(root, { ERDEN_NATIVE_GATE: gate });
        expect(await runCli(['check-native', 'project', '--json'], captured.runtime)).toBe(CLI_EXIT.operational);
        expect(captured.stdout).toEqual([]);
        expect(errorDocument(captured.stderr)).toMatchObject({ code: 'CHECK_NATIVE_GATE_UNSUPPORTED' });
    });
});
