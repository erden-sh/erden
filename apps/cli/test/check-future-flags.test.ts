import { chmodSync, cpSync, existsSync, mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';

import { afterEach, describe, expect, it, vi } from 'vitest';

import {
    locateNativeGate,
    makeNodeInstallProjectService,
    NATIVE_GATE_RUNTIME,
    nativeGateRuntimeKey,
    nodeCheckProjectService,
    nodeDoctorService,
    nodeInitProjectService,
    nodePackProjectService,
    nodeProjectDependenciesService,
    nodeProjectPathService,
    nodeStoreMaintenanceService,
    nodeStorePathService,
    runNativeGate,
    unavailableDependencyRegistry,
} from '@erden/project';

import { cleanupTestTempRoot, makeTestTempRoot } from '../../../scripts/lib/test-temp-root.mjs';
import { CLI_EXIT, runCli, type CliNativeGateRuntime, type CliRuntime } from '../src/index.js';

import { errorDocument } from './own-lines.js';

// A manifest that sets futureFlags must require CLI 0.4.0, the release that reads the field. These tests run the CLI
// as that release; one runs it as an older one.
const release = vi.hoisted(() => ({ version: '0.4.0' }));
vi.mock(import('../src/installation.js'), async (original) => ({
    ...(await original()),
    cliVersion: () => release.version,
}));

const FIXTURES = fileURLToPath(new URL('../../../bench/latency/fixtures/', import.meta.url));
const NOTE = /^erden: .+; running the full check\n$/u;

const roots: string[] = [];
afterEach(() => {
    release.version = '0.4.0';
    for (const root of roots.splice(0)) {
        cleanupTestTempRoot(root);
    }
});

function scratch(): string {
    const root = makeTestTempRoot('erden-cli-future-flags-');
    roots.push(root);
    return root;
}

/** A copy of the passing latency fixture as `<root>/project`, its manifest extended with `extra`. */
function project(extra: Readonly<Record<string, unknown>>): string {
    const root = scratch();
    const directory = join(root, 'project');
    cpSync(join(FIXTURES, 'pass'), directory, { recursive: true });
    const manifestPath = join(directory, 'erden.config.json');
    const manifest = JSON.parse(readFileSync(manifestPath, 'utf8')) as Record<string, unknown>;
    writeFileSync(manifestPath, `${JSON.stringify({ ...manifest, ...extra }, null, 4)}\n`);
    // The check accepts only canonical 0644 manifest and lock modes; a checkout's umask may differ.
    for (const file of ['erden.config.json', 'erden.lock']) {
        chmodSync(join(directory, file), 0o644);
    }
    return root;
}

function flagged(nativeGate: boolean): string {
    return project({ requires: { cli: '0.4.0' }, futureFlags: { nativeGate } });
}

interface Captured {
    readonly runtime: CliRuntime;
    readonly stdout: string[];
    readonly stderr: string[];
    readonly located: number[];
}

/**
 * A runtime whose native gate is never available, so a check that wants it runs the full check: with one note when the
 * flag was set on, silently under the default.
 */
function capture(cwd: string, environment: Readonly<Record<string, string>>): Captured {
    const stdout: string[] = [];
    const stderr: string[] = [];
    const located: number[] = [];
    const cache = join(scratch(), 'cache');
    mkdirSync(cache, { recursive: true });
    const env: Record<string, string | undefined> = {
        PATH: process.env.PATH,
        HOME: process.env.HOME,
        XDG_CACHE_HOME: cache,
        ...environment,
    };
    const gate: CliNativeGateRuntime = {
        locate: () => {
            located.push(located.length);
            return { kind: 'absent', reason: 'none in this test' };
        },
        run: () => Promise.reject(new Error('the gate is absent in this test')),
    };
    const runtime: CliRuntime = {
        cwd: () => cwd,
        stdout: { write: (text) => void stdout.push(text) },
        stderr: { write: (text) => void stderr.push(text) },
        environment: () => env,
        nativeGate: gate,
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
    return { runtime, stdout, stderr, located };
}

const ARGV = ['check', 'project', '--offline', '--json'];

/** A runtime that finds and runs the native gate as the CLI does. */
function captureWith(cwd: string, environment: Readonly<Record<string, string>>): Captured {
    const captured = capture(cwd, environment);
    const runtime: CliRuntime = {
        ...captured.runtime,
        nativeGate: {
            locate: (environment_) => locateNativeGate({ environment: environment_ }),
            run: async (input) => await runNativeGate(input),
        },
    };
    return { ...captured, runtime };
}

/** Renumbers the n3 parser's blank-node labels (`n3-N`) in order of first appearance. */
function blankLabels(text: string): string {
    const labels = new Map<string, string>();
    return text.replace(/\bn3-\d+\b/gu, (label) => {
        const known = labels.get(label) ?? `n3-blank-${String(labels.size)}`;
        labels.set(label, known);
        return known;
    });
}

const BUILT_GATE = fileURLToPath(new URL('../../../native-gate/target/release/erden-gate', import.meta.url));

describe.skipIf(nativeGateRuntimeKey() !== NATIVE_GATE_RUNTIME || !existsSync(BUILT_GATE))(
    'a manifest with futureFlags and the built native gate',
    () => {
        it('gets the legacy report from the gate, byte for byte, when the manifest sets the flag either way', async () => {
            for (const nativeGate of [true, false]) {
                const root = flagged(nativeGate);
                const legacy = captureWith(root, { ERDEN_FUTURE_FLAGS: 'nativeGate=false' });
                const native = captureWith(root, { ERDEN_FUTURE_FLAGS: 'nativeGate', ERDEN_NATIVE_GATE: BUILT_GATE });
                expect(await runCli(ARGV, legacy.runtime)).toBe(CLI_EXIT.success);
                expect(await runCli(ARGV, native.runtime)).toBe(CLI_EXIT.success);
                expect(native.stderr).toEqual([]);
                expect(native.stdout).toHaveLength(1);
                // Blank-node labels are numbered per process, and both checks run in this one.
                expect(native.stdout.map(blankLabels)).toEqual(legacy.stdout.map(blankLabels));
            }
        });
    },
);

describe('erden check and futureFlags.nativeGate in the manifest', () => {
    it('turns the native gate on from the manifest', async () => {
        const captured = capture(flagged(true), {});
        expect(await runCli(ARGV, captured.runtime)).toBe(CLI_EXIT.success);
        expect(captured.located).toHaveLength(1);
        expect(captured.stderr).toHaveLength(1);
        expect(captured.stderr[0]).toMatch(NOTE);
        expect(captured.stderr[0]).toContain('not available');
        expect(captured.stdout).toHaveLength(1);
        expect(JSON.parse(captured.stdout[0] as string)).toMatchObject({ outcome: 'passed' });
    });

    it('reads the manifest named by --config', async () => {
        const root = flagged(true);
        const captured = capture(root, {});
        expect(
            await runCli(
                ['check', '--config', join('project', 'erden.config.json'), '--offline', '--json'],
                captured.runtime,
            ),
        ).toBe(CLI_EXIT.success);
        expect(captured.located).toHaveLength(1);
        expect(captured.stderr[0]).toMatch(NOTE);
    });

    it('turns it off when the manifest sets it false', async () => {
        const captured = capture(flagged(false), {});
        expect(await runCli(ARGV, captured.runtime)).toBe(CLI_EXIT.success);
        expect(captured.located).toEqual([]);
        expect(captured.stderr).toEqual([]);
        expect(JSON.parse(captured.stdout[0] as string)).toMatchObject({ outcome: 'passed' });
    });

    // Runs the real check several times, about 1.0 to 1.3 s at load 22: a budget that holds on a loaded host.
    it('is on by default, and falls back without a note, when the manifest sets no flag or only other flags', async () => {
        for (const root of [
            project({}),
            project({ requires: { cli: '0.4.0' } }),
            project({ requires: { cli: '0.4.0' }, futureFlags: { laterFlag: true } }),
        ]) {
            const captured = capture(root, {});
            expect(await runCli(ARGV, captured.runtime)).toBe(CLI_EXIT.success);
            expect(captured.located).toHaveLength(1);
            expect(captured.stderr).toEqual([]);
            expect(captured.stdout).toHaveLength(1);
            expect(JSON.parse(captured.stdout[0] as string)).toMatchObject({ outcome: 'passed' });
        }
    }, 20_000);

    // Runs the real check several times, about 1.0 to 1.3 s at load 22: a budget that holds on a loaded host.
    it('lets ERDEN_FUTURE_FLAGS override the manifest either way', async () => {
        const forcedOff = capture(flagged(true), { ERDEN_FUTURE_FLAGS: 'nativeGate=false' });
        expect(await runCli(ARGV, forcedOff.runtime)).toBe(CLI_EXIT.success);
        expect(forcedOff.located).toEqual([]);
        expect(forcedOff.stderr).toEqual([]);

        const forcedOn = capture(flagged(false), { ERDEN_FUTURE_FLAGS: 'nativeGate' });
        expect(await runCli(ARGV, forcedOn.runtime)).toBe(CLI_EXIT.success);
        expect(forcedOn.located).toHaveLength(1);
        expect(forcedOn.stderr[0]).toMatch(NOTE);

        const unrelated = capture(flagged(true), { ERDEN_FUTURE_FLAGS: 'laterFlag' });
        expect(await runCli(ARGV, unrelated.runtime)).toBe(CLI_EXIT.success);
        expect(unrelated.located).toHaveLength(1);
    }, 20_000);

    it('still refuses an ERDEN_FUTURE_FLAGS value that is not a boolean', async () => {
        const captured = capture(flagged(true), { ERDEN_FUTURE_FLAGS: 'nativeGate=yes' });
        expect(await runCli(ARGV, captured.runtime)).toBe(CLI_EXIT.usage);
        expect(captured.stdout).toEqual([]);
        expect(errorDocument(captured.stderr)).toMatchObject({ code: 'CLI_USAGE' });
    });

    it('leaves an invalid manifest to the check, which reports it as before', async () => {
        const captured = capture(project({ requires: { cli: '0.4.0' }, futureFlags: { nativeGate: 'yes' } }), {});
        expect(await runCli(ARGV, captured.runtime)).toBe(CLI_EXIT.operational);
        // The manifest sets nothing the CLI can read, so the flag has its default: the gate is looked for, is absent,
        // and the full check reports the manifest, with no note.
        expect(captured.located).toHaveLength(1);
        expect(captured.stdout).toEqual([]);
        expect(captured.stderr).toHaveLength(1);
        expect(errorDocument(captured.stderr)).toMatchObject({ code: 'CHECK_MANIFEST_INVALID' });
    });

    it('is refused as cli-too-old by a CLI older than 0.4.0, whatever the flag says', async () => {
        release.version = '0.3.0';
        for (const nativeGate of [true, false]) {
            const captured = capture(flagged(nativeGate), {});
            expect(await runCli(ARGV, captured.runtime)).toBe(CLI_EXIT.operational);
            expect(captured.stdout).toEqual([]);
            expect(captured.stderr).toHaveLength(1);
            const document = errorDocument(captured.stderr);
            expect(document).toMatchObject({ code: 'CHECK_MANIFEST_INVALID' });
            expect(JSON.stringify(document)).toContain('cli-too-old');
        }
    });

    it('cannot be turned off from the manifest by a CLI older than 0.4.0', async () => {
        release.version = '0.3.0';
        const captured = capture(flagged(false), {});
        expect(await runCli(ARGV, captured.runtime)).toBe(CLI_EXIT.operational);
        // The manifest does not parse for this CLI, so the flag has its default and the gate is looked for; the full
        // check then refuses the manifest as cli-too-old, with no note.
        expect(captured.located).toHaveLength(1);
        expect(captured.stderr).toHaveLength(1);
        expect(errorDocument(captured.stderr)).toMatchObject({ code: 'CHECK_MANIFEST_INVALID' });
    });
});
