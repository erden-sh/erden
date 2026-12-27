import { chmodSync, cpSync, mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';

import { afterEach, describe, expect, it } from 'vitest';

import { DEFAULT_REASONER_LIMITS } from '@erden/ontology';

import { NATIVE_CHECK_TARGETS } from '../../../scripts/lib/native-check-targets.mjs';
import { cleanupTestTempRoot, makeTestTempRoot } from '../../../scripts/lib/test-temp-root.mjs';
import {
    bundledNativeGate,
    FRONT_GATE_LAUNCH,
    FutureFlagSettingError,
    locateNativeGate,
    NATIVE_GATE_RUNTIMES,
    nativeGateMissingCache,
    nativeGateProject,
    nativeGateUnsupportedSettings,
    projectFutureFlags,
    readFutureFlag,
    readFutureFlagSetting,
    runNativeGate,
    type NativeGateRun,
} from '../src/index.js';

const roots: string[] = [];
afterEach(() => {
    for (const root of roots.splice(0)) {
        cleanupTestTempRoot(root);
    }
});

function scratch(): string {
    const root = makeTestTempRoot('erden-native-gate-');
    roots.push(root);
    return root;
}

describe('readFutureFlag', () => {
    it('is on by default, unless the environment or the manifest turns it off', () => {
        expect(readFutureFlag('nativeGate', { environment: {} })).toBe(true);
        expect(readFutureFlag('nativeGate', { environment: { ERDEN_FUTURE_FLAGS: '' } })).toBe(true);
        expect(readFutureFlag('nativeGate', { environment: { ERDEN_FUTURE_FLAGS: 'nativeGate' } })).toBe(true);
        expect(readFutureFlag('nativeGate', { environment: { ERDEN_FUTURE_FLAGS: ' other , nativeGate=true' } })).toBe(
            true,
        );
        expect(readFutureFlag('nativeGate', { environment: { ERDEN_FUTURE_FLAGS: 'other' } })).toBe(true);
        expect(readFutureFlag('nativeGate', { environment: { ERDEN_FUTURE_FLAGS: 'nativeGate=false' } })).toBe(false);
        expect(
            readFutureFlag('nativeGate', { environment: {}, manifest: { futureFlags: { nativeGate: false } } }),
        ).toBe(false);
        expect(readFutureFlag('nativeGate', { environment: {}, manifest: { futureFlags: { other: false } } })).toBe(
            true,
        );
    });

    it('says whether the environment, the manifest or the default decided', () => {
        expect(readFutureFlagSetting('nativeGate', { environment: {} })).toEqual({ on: true, source: 'default' });
        expect(
            readFutureFlagSetting('nativeGate', {
                environment: { ERDEN_FUTURE_FLAGS: 'other' },
                manifest: { futureFlags: { other: true } },
            }),
        ).toEqual({ on: true, source: 'default' });
        expect(
            readFutureFlagSetting('nativeGate', { environment: {}, manifest: { futureFlags: { nativeGate: true } } }),
        ).toEqual({ on: true, source: 'manifest' });
        expect(
            readFutureFlagSetting('nativeGate', { environment: {}, manifest: { futureFlags: { nativeGate: false } } }),
        ).toEqual({ on: false, source: 'manifest' });
        expect(
            readFutureFlagSetting('nativeGate', {
                environment: { ERDEN_FUTURE_FLAGS: 'nativeGate=true' },
                manifest: { futureFlags: { nativeGate: false } },
            }),
        ).toEqual({ on: true, source: 'environment' });
        expect(
            readFutureFlagSetting('nativeGate', { environment: { ERDEN_FUTURE_FLAGS: 'nativeGate=false' } }),
        ).toEqual({ on: false, source: 'environment' });
    });

    it('lets the environment override the manifest, either way', () => {
        const on = { futureFlags: { nativeGate: true } };
        const off = { futureFlags: { nativeGate: false } };
        expect(
            readFutureFlag('nativeGate', { environment: { ERDEN_FUTURE_FLAGS: 'nativeGate=false' }, manifest: on }),
        ).toBe(false);
        expect(readFutureFlag('nativeGate', { environment: { ERDEN_FUTURE_FLAGS: 'nativeGate' }, manifest: off })).toBe(
            true,
        );
        expect(readFutureFlag('nativeGate', { environment: { ERDEN_FUTURE_FLAGS: 'unrelated' }, manifest: on })).toBe(
            true,
        );
    });

    it('reads a manifest given as a function only when the environment does not name the flag', () => {
        const reads: string[] = [];
        function manifest() {
            reads.push('read');
            return { futureFlags: { nativeGate: false } };
        }
        expect(
            readFutureFlag('nativeGate', { environment: { ERDEN_FUTURE_FLAGS: 'nativeGate=false' }, manifest }),
        ).toBe(false);
        expect(readFutureFlag('nativeGate', { environment: { ERDEN_FUTURE_FLAGS: 'nativeGate' }, manifest })).toBe(
            true,
        );
        expect(reads).toEqual([]);
        expect(readFutureFlag('nativeGate', { environment: { ERDEN_FUTURE_FLAGS: 'other' }, manifest })).toBe(false);
        expect(readFutureFlag('nativeGate', { environment: {}, manifest: () => undefined })).toBe(true);
        expect(reads).toEqual(['read']);
    });

    it('refuses a value that is not true or false, for any flag name', () => {
        for (const text of ['nativeGate=1', 'nativeGate=yes', 'unknownFlag=on', 'nativeGate=']) {
            expect(() => readFutureFlag('nativeGate', { environment: { ERDEN_FUTURE_FLAGS: text } }), text).toThrow(
                FutureFlagSettingError,
            );
        }
    });
});

describe('projectFutureFlags', () => {
    const MANIFEST = {
        schemaVersion: 1,
        canonicalIri: 'https://example.test/flags',
        alias: '@example/flags',
        ownedIriPrefixes: ['https://example.test/flags#'],
        sources: { ontology: ['ontology.ttl'] },
        requires: { cli: '0.4.0' },
    };

    it('reads the futureFlags of the manifest the check would read, in any format and from a subdirectory', () => {
        const root = scratch();
        writeFileSync(
            join(root, 'erden.config.json'),
            JSON.stringify({ ...MANIFEST, futureFlags: { nativeGate: true, laterFlag: false } }),
        );
        mkdirSync(join(root, 'nested'));
        expect(projectFutureFlags(join(root, 'nested'), undefined)?.futureFlags).toEqual({
            laterFlag: false,
            nativeGate: true,
        });
        const yaml = scratch();
        const path = join(yaml, 'custom.yaml');
        writeFileSync(
            path,
            'schemaVersion: 1\ncanonicalIri: https://example.test/flags\nalias: "@example/flags"\n' +
                'ownedIriPrefixes: ["https://example.test/flags#"]\nsources: { ontology: [ontology.ttl] }\n' +
                'requires: { cli: "0.4.0" }\nfutureFlags: { nativeGate: true }\n',
        );
        expect(projectFutureFlags(scratch(), path)?.futureFlags).toEqual({ nativeGate: true });
    });

    it('answers undefined, not an error, when there is no manifest or it does not parse', () => {
        const root = scratch();
        expect(projectFutureFlags(join(root, 'missing'), join(root, 'missing', 'erden.config.json'))).toBeUndefined();
        writeFileSync(
            join(root, 'erden.config.json'),
            JSON.stringify({ ...MANIFEST, futureFlags: { nativeGate: 'yes' } }),
        );
        expect(projectFutureFlags(root, undefined)).toBeUndefined();
        // An invalid manifest sets nothing, so the flag has its default; the check reports the manifest itself.
        expect(
            readFutureFlagSetting('nativeGate', {
                environment: {},
                manifest: () => projectFutureFlags(root, undefined),
            }),
        ).toEqual({ on: true, source: 'default' });
    });
});

describe('locateNativeGate', () => {
    function executable(directory: string): string {
        const path = join(directory, 'erden-gate');
        writeFileSync(path, '#!/bin/sh\n');
        chmodSync(path, 0o755);
        return path;
    }

    it('prefers ERDEN_NATIVE_GATE, then a source build, and refuses a relative or missing override', () => {
        const root = scratch();
        const named = executable(root);
        const checkout = join(root, 'checkout');
        mkdirSync(join(checkout, 'native-gate', 'target', 'release'), { recursive: true });
        writeFileSync(join(checkout, 'native-gate', 'Cargo.toml'), '');
        const built = executable(join(checkout, 'native-gate', 'target', 'release'));
        const from = join(checkout, 'apps', 'cli', 'dist');
        const runtimeKey = 'linux-x64-gnu';
        expect(locateNativeGate({ environment: { ERDEN_NATIVE_GATE: named }, from, runtimeKey })).toEqual({
            kind: 'found',
            path: named,
            source: 'environment',
        });
        expect(locateNativeGate({ environment: {}, from, runtimeKey })).toEqual({
            kind: 'found',
            path: built,
            source: 'checkout',
        });
        expect(locateNativeGate({ environment: { ERDEN_NATIVE_GATE: 'erden-gate' }, from, runtimeKey })).toMatchObject({
            kind: 'absent',
        });
        expect(
            locateNativeGate({ environment: { ERDEN_NATIVE_GATE: join(root, 'absent') }, from, runtimeKey }),
        ).toMatchObject({ kind: 'absent' });
    });

    it('uses the bundled gate outside a checkout, and is absent on another runtime', () => {
        const root = scratch();
        const bundled = executable(root);
        expect(
            locateNativeGate({
                environment: {},
                from: root,
                runtimeKey: 'linux-x64-gnu',
                bundled: () => ({ path: bundled, launch: FRONT_GATE_LAUNCH }),
            }),
        ).toEqual({ kind: 'found', path: bundled, launch: FRONT_GATE_LAUNCH, source: 'package' });
        // A bundled gate that names no file is no gate.
        expect(
            locateNativeGate({
                environment: {},
                from: root,
                runtimeKey: 'linux-x64-gnu',
                bundled: () => ({ path: join(root, 'absent'), launch: FRONT_GATE_LAUNCH }),
            }),
        ).toMatchObject({ kind: 'absent' });
        expect(locateNativeGate({ environment: {}, from: root, runtimeKey: 'linux-x64-gnu' })).toMatchObject({
            kind: 'absent',
        });
        // Every runtime the gate's pins cover finds it, and one they do not cover never does.
        for (const runtimeKey of NATIVE_GATE_RUNTIMES) {
            expect(
                locateNativeGate({ environment: { ERDEN_NATIVE_GATE: bundled }, from: root, runtimeKey }),
            ).toMatchObject({ kind: 'found', path: bundled });
        }
        for (const runtimeKey of ['win32-x64', 'darwin-x64', undefined]) {
            const other = locateNativeGate({ environment: { ERDEN_NATIVE_GATE: bundled }, from: root, runtimeKey });
            expect(other.kind).toBe('absent');
            expect(other.kind === 'absent' ? other.reason : '').toContain(runtimeKey ?? 'this runtime');
        }
    });
});

describe('bundledNativeGate', () => {
    it("is the front beside a release's single executable", () => {
        // Built with this platform's join, as bundledNativeGate builds the front's path.
        const release = join('/opt', 'erden', '0.5.0');
        const older = join('/opt', 'erden', '0.4.0');
        const fronts = new Set([join(release, 'bin', 'erden')]);
        function exists(path: string): boolean {
            return fronts.has(path);
        }
        expect(bundledNativeGate(join(release, 'lib', 'erden-node'), exists)).toEqual({
            path: join(release, 'bin', 'erden'),
            launch: FRONT_GATE_LAUNCH,
        });
        // No front beside it (a Windows or older archive), or not a release's single executable: no gate.
        expect(bundledNativeGate(join(older, 'lib', 'erden-node'), exists)).toBeUndefined();
        expect(bundledNativeGate(join(release, 'bin', 'erden-node'), exists)).toBeUndefined();
        expect(bundledNativeGate(join(release, 'lib', 'node'), exists)).toBeUndefined();
        expect(bundledNativeGate(join('lib', 'erden-node'), () => true)).toBeUndefined();
        expect(bundledNativeGate(join('/usr', 'bin', 'node'), () => true)).toBeUndefined();
    });

    it('starts the front as the gate with its argument and variable', async () => {
        const calls: Array<{ command: string; arguments_: string[]; environment: Record<string, string | undefined> }> =
            [];
        function spawn(
            command: string,
            arguments_: ReadonlyArray<string>,
            environment: Readonly<Record<string, string | undefined>>,
        ): Promise<NativeGateRun> {
            calls.push({ command, arguments_: [...arguments_], environment: { ...environment } });
            return Promise.resolve({
                status: 3,
                signal: null,
                stdout: Buffer.alloc(0),
                stderr: Buffer.from('outside [NATIVE_GATE_UNSUPPORTED]\n'),
            });
        }
        function engines(): { reasoner: string; shacl: string } {
            return { reasoner: '/e/reasoner', shacl: '/e/shacl' };
        }
        const gateArguments = [
            'check',
            '/p',
            '--offline',
            '--json',
            '--reasoner',
            '/e/reasoner',
            '--shacl',
            '/e/shacl',
        ];
        await expect(
            runNativeGate({
                gate: '/r/bin/erden',
                launch: FRONT_GATE_LAUNCH,
                root: '/p',
                environment: { HOME: '/h' },
                spawn,
                engines,
            }),
        ).resolves.toEqual({ kind: 'unsupported', reason: 'outside' });
        await runNativeGate({ gate: '/g/erden-gate', root: '/p', environment: { HOME: '/h' }, spawn, engines });
        expect(calls).toEqual([
            {
                command: '/r/bin/erden',
                arguments_: ['--erden-internal-gate', ...gateArguments],
                environment: { HOME: '/h', ERDEN_INTERNAL_GATE: '1' },
            },
            { command: '/g/erden-gate', arguments_: gateArguments, environment: { HOME: '/h' } },
        ]);
    });
});

describe('what the native gate takes', () => {
    it('runs with the default limits only', () => {
        expect(nativeGateUnsupportedSettings({}, DEFAULT_REASONER_LIMITS)).toBeUndefined();
        // The gate keeps its pins and state under XDG_CACHE_HOME, else HOME/.cache, and refuses without either.
        expect(nativeGateMissingCache({ HOME: '/var/empty' })).toBeUndefined();
        expect(nativeGateMissingCache({ XDG_CACHE_HOME: '/cache' })).toBeUndefined();
        expect(nativeGateMissingCache({ XDG_CACHE_HOME: '/cache', HOME: 'relative' })).toBeUndefined();
        for (const environment of [{}, { HOME: '' }, { HOME: 'home' }, { XDG_CACHE_HOME: '', HOME: '/var/empty' }]) {
            expect(nativeGateMissingCache(environment), JSON.stringify(environment)).toContain('cache directory');
        }
        expect(nativeGateUnsupportedSettings({}, { ...DEFAULT_REASONER_LIMITS, maxInferences: 10 })).toContain(
            'default limits',
        );
        expect(
            nativeGateUnsupportedSettings({ ERDEN_SHACL_MAX_WALL_TIME_MS: '5000' }, DEFAULT_REASONER_LIMITS),
        ).toContain('default limits');
        expect(
            nativeGateUnsupportedSettings({ ERDEN_REASONER_MAX_MEMORY_BYTES: '16777216' }, DEFAULT_REASONER_LIMITS),
        ).toContain('default limits');
    });

    it('takes only a project the legacy check would start on', async () => {
        const fixture = new URL('../../../bench/latency/fixtures/pass/', import.meta.url);
        const root = scratch();
        cpSync(fixture, root, { recursive: true });
        for (const name of ['erden.config.json', 'erden.lock']) {
            chmodSync(join(root, name), 0o644);
        }
        mkdirSync(join(root, 'nested'));
        expect(await nativeGateProject(join(root, 'nested'), undefined)).toMatchObject({ kind: 'project', root });
        // A manifest mode the legacy check refuses is not the gate's to pass. Windows has no such modes: the legacy
        // check does not read them there, and chmod cannot set group write.
        if (process.platform !== 'win32') {
            chmodSync(join(root, 'erden.config.json'), 0o664);
            expect(await nativeGateProject(root, undefined)).toMatchObject({ kind: 'unsupported' });
            chmodSync(join(root, 'erden.config.json'), 0o644);
        }
        // Neither is a lock that is not the exact canonical serialization.
        writeFileSync(join(root, 'erden.lock'), `${readFileSync(join(root, 'erden.lock'), 'utf8')}\n`);
        expect(await nativeGateProject(root, undefined)).toMatchObject({ kind: 'unsupported' });
        expect(await nativeGateProject(scratch(), undefined)).toMatchObject({ kind: 'unsupported' });
    });
});

interface Pin {
    readonly bytes: number | null;
    readonly sha256: string | null;
}

/** A distribution package's pins and version, by URL: this package does not depend on the distribution packages. */
async function distribution(
    engine: 'reasoner' | 'shacl',
): Promise<{ readonly pins: Readonly<Record<string, Pin>>; readonly version: string }> {
    const module = (await import(new URL(`../../../${engine}/distribution/src/index.js`, import.meta.url).href)) as {
        readonly PACKAGE_VERSION: string;
        readonly QUALIFIED_REASONER_ARTIFACTS?: Readonly<Record<string, Pin>>;
        readonly QUALIFIED_SHACL_ARTIFACTS?: Readonly<Record<string, Pin>>;
    };
    return {
        pins: module.QUALIFIED_REASONER_ARTIFACTS ?? module.QUALIFIED_SHACL_ARTIFACTS ?? {},
        version: module.PACKAGE_VERSION,
    };
}

describe('the native gate holds the same engine pins as the CLI', () => {
    const gate = readFileSync(new URL('../../../native-gate/src/gate.rs', import.meta.url), 'utf8');
    const pins = readFileSync(new URL('../../../native-gate/src/pins.rs', import.meta.url), 'utf8');

    function constant(source: string, name: string): string {
        const match = new RegExp(`const ${name}: [^=]+=\\s*([^;]+);`, 'u').exec(source);
        expect(match, name).not.toBeNull();
        return (match?.[1] ?? '').trim().replaceAll('"', '').replaceAll('_', '');
    }

    /** The block of src/pins.rs a target's cfg selects. */
    function block(cfg: string): string {
        const start = pins.indexOf(`#[cfg(${cfg})]\nmod target {`);
        expect(start, cfg).toBeGreaterThanOrEqual(0);
        return pins.slice(start, pins.indexOf('\n}\n', start));
    }

    it('pins, for every target with the native check, the engines the distribution packages pin', async () => {
        const reasonerPackage = await distribution('reasoner');
        const shaclPackage = await distribution('shacl');
        // The same targets as the runtimes the CLI runs the gate on, and one pin block for each.
        expect(NATIVE_CHECK_TARGETS.map(({ directory }) => directory)).toEqual([...NATIVE_GATE_RUNTIMES]);
        expect(pins.match(/^mod target \{$/gmu)?.length).toBe(NATIVE_CHECK_TARGETS.length);
        for (const { directory, runtimeKey, cfg } of NATIVE_CHECK_TARGETS) {
            const reasoner = reasonerPackage.pins[runtimeKey];
            const shacl = shaclPackage.pins[runtimeKey];
            expect(reasoner?.sha256, runtimeKey).toMatch(/^sha256:[0-9a-f]{64}$/u);
            expect(shacl?.sha256, runtimeKey).toMatch(/^sha256:[0-9a-f]{64}$/u);
            const pinned = block(cfg);
            expect(constant(pinned, 'ENGINE_DIRECTORY')).toBe(directory);
            expect(constant(pinned, 'REASONER_PIN')).toBe(reasoner?.sha256);
            expect(constant(pinned, 'SHACL_PIN')).toBe(shacl?.sha256);
            expect(Number(constant(pinned, 'REASONER_BYTES'))).toBe(reasoner?.bytes);
            expect(Number(constant(pinned, 'SHACL_BYTES'))).toBe(shacl?.bytes);
        }
        expect(constant(gate, 'REASONER_VERSION')).toBe(reasonerPackage.version);
        expect(constant(gate, 'SHACL_VERSION')).toBe(shaclPackage.version);
    });
});
