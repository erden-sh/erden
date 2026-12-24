import { mkdirSync, readFileSync, readdirSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';

import { Effect } from 'effect';
import { afterEach, describe, expect, it, vi } from 'vitest';

import { exchangeCliDeviceLogin, RegistryClientError } from '@erden/client';
import {
    CurrentToolchainError,
    makeCurrentToolchainService,
    makeEmptyLockfile,
    normalizeManifestV1,
    serializeLockfileBytes,
    serializeManifestV1,
} from '@erden/contracts';
import {
    nodeCheckProjectService,
    nodeDoctorService,
    nodeInitProjectService,
    nodeProjectPathService,
    nodePackProjectService,
    nodeStoreMaintenanceService,
    nodeStorePathService,
    makeNodeInstallProjectService,
    makeDependencyResolverFromReleaseIndex,
    makeNodeProjectDependencyStateFileSystemPort,
    makeProjectDependenciesService,
    makeProjectDependencyStateService,
    nodeProjectDependenciesService,
    unavailableDependencyRegistry,
    decodeInstallProjectReport,
    decodeProjectDependenciesReport,
    decodeProjectDependencyUpdateReport,
    decodeProjectPathReport,
    decodeStorePruneReport,
    decodeStoreStatusReport,
    decodeStorePathReport,
    STORE_PRUNE_REACQUISITION_WARNING,
    InstallProjectUnavailableError,
    InitProjectError,
    PackProjectError,
    REASONER_SOURCE_BUILD_GUIDANCE,
    makeDoctorService,
    type CheckProjectOptions,
    type DoctorRuntimePort,
    type InstallProjectOptions,
    type AddProjectDependencyOptions,
    type RemoveProjectDependencyOptions,
    type UpdateProjectDependenciesOptions,
    type ProjectPathOptions,
    type PackProjectOptions,
} from '@erden/project';

import { cleanupTestTempRoot, makeTestTempRoot } from '../../../scripts/lib/test-temp-root.mjs';
import { CLI_EXIT, CLI_HELP, runCli, type CliRuntime, type CliServices } from '../src/index.js';
import type { CliAuthenticationRuntime } from '../src/index.js';
import { makeCliDependencyRegistryComposition } from '../src/registry.js';

import { errorDocument, ownLines } from './own-lines.js';

const roots: string[] = [];
function tempRoot(): string {
    const root = makeTestTempRoot('erden-cli-');
    roots.push(root);
    return root;
}

afterEach(() => {
    for (const root of roots.splice(0)) {
        cleanupTestTempRoot(root);
    }
});

interface CapturedRuntime {
    readonly runtime: CliRuntime;
    readonly stdout: string[];
    readonly stderr: string[];
}

function captureRuntime(
    cwd: string,
    services: CliServices = {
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
): CapturedRuntime {
    const stdout: string[] = [];
    const stderr: string[] = [];
    return {
        stdout,
        stderr,
        runtime: {
            cwd: () => cwd,
            stdout: {
                write: (text) => {
                    stdout.push(text);
                },
            },
            stderr: {
                write: (text) => {
                    stderr.push(text);
                },
            },
            services,
        },
    };
}

async function initFixture(parent: string): Promise<string> {
    const target = join(parent, 'project');
    const captured = captureRuntime(parent);
    expect(await runCli(['init', 'project', '--json'], captured.runtime)).toBe(CLI_EXIT.success);
    expect(captured.stderr).toEqual([]);
    expect(captured.stdout).toHaveLength(1);
    expect(captured.stdout[0]?.endsWith('\n')).toBe(true);
    expect(readdirSync(target).sort()).toEqual(['erden.config.json', 'erden.lock', 'ontology.ttl']);
    return target;
}

/** apps/cli/package.json's version, which the CLI prints. */
const CLI_VERSION = (
    JSON.parse(readFileSync(join(import.meta.dirname, '..', 'package.json'), 'utf8')) as { version: string }
).version;

describe('erden CLI adapter', () => {
    it.each(['--version', '-V', 'version'])('prints the package version for %s', async (flag) => {
        const captured = captureRuntime(tempRoot());
        expect(await runCli([flag], captured.runtime)).toBe(CLI_EXIT.success);
        expect(captured.stdout).toEqual([`${CLI_VERSION}\n`]);
        expect(captured.stderr).toEqual([]);
    });

    it('names the hosted docs and registry in its help, and never self-hosting', () => {
        expect(CLI_HELP).toContain('Docs: https://erden.sh');
        expect(CLI_HELP).toContain('Registry: https://registry.erden.sh');
        expect(CLI_HELP.toLowerCase()).not.toContain('self-host');
    });

    it('documents the .erdenpkg suffix that pack and publish require of --output', () => {
        expect(CLI_HELP).toContain('Package output (pack, publish):');
        expect(CLI_HELP).toContain(
            '--output <file> must name a file ending in .erdenpkg outside the project directory',
        );
    });

    it('renders deterministic help on stdout', async () => {
        const captured = captureRuntime(tempRoot());
        expect(await runCli(['--help'], captured.runtime)).toBe(CLI_EXIT.success);
        expect(captured.stdout).toEqual([CLI_HELP]);
        expect(captured.stderr).toEqual([]);
        expect(CLI_HELP.endsWith('\n')).toBe(true);
        expect(CLI_HELP).toContain(
            'Add, install, login, logout, publish, publication status, and query use one origin-scoped credential when present.',
        );
        expect(CLI_HELP).not.toContain('Add/install registry composition remains unavailable.');
    });

    it.each([
        ['unknown command', ['unknown']],
        ['unknown check flag', ['check', '--wat']],
        ['duplicate check flag', ['check', '--offline', '--offline']],
        ['missing config value', ['check', '--config']],
        ['excess check operands', ['check', 'one', 'two']],
        ['conflicting selectors', ['check', 'one', '--config', 'erden.config.json']],
        ['missing init target', ['init']],
        ['duplicate init format', ['init', 'x', '--format', 'json', '--format', 'toml']],
        ['doctor operand', ['doctor', 'project']],
        ['duplicate doctor flag', ['doctor', '--json', '--json']],
        ['unknown install flag', ['install', '--wat']],
        ['duplicate frozen lock flag', ['install', '--frozen-lockfile', '--frozen-lockfile']],
        ['excess install operands', ['install', 'one', 'two']],
        ['conflicting install selectors', ['install', 'one', '--config', 'erden.config.json']],
        ['missing add spec', ['add']],
        ['invalid add spec', ['add', '@example/package@not-a-range']],
        ['unknown add flag', ['add', '@example/package@*', '--wat']],
        ['excess remove operands', ['remove', '@example/a', '@example/b']],
        ['unknown remove flag', ['remove', '@example/a', '--wat']],
        ['excess update operands', ['update', '@example/a', '@example/b']],
        ['invalid update target', ['update', 'not-an-identifier']],
        ['unknown update flag', ['update', '--offline']],
        ['missing pack version', ['pack']],
        ['unknown pack flag', ['pack', '1.0.0', '--wat']],
        ['duplicate pack output', ['pack', '1.0.0', '--output', 'a.erdenpkg', '--output', 'b.erdenpkg']],
        ['excess pack operands', ['pack', '1.0.0', 'one', 'two']],
        ['conflicting pack selectors', ['pack', '1.0.0', 'one', '--config', 'erden.config.json']],
        ['missing publish version', ['publish']],
        ['invalid publish version', ['publish', '^1.0.0']],
        ['unknown publish flag', ['publish', '1.0.0', '--registry', 'https://registry.test']],
        ['duplicate publish create', ['publish', '1.0.0', '--create', '--create']],
        ['excess publish operands', ['publish', '1.0.0', 'one', 'two']],
        ['conflicting publish selectors', ['publish', '1.0.0', 'one', '--config', 'erden.config.json']],
        ['publish visibility without create', ['publish', '1.0.0', '--visibility', 'public']],
        ['publish yes without visibility', ['publish', '1.0.0', '--create', '--yes']],
        ['missing publication attempt', ['publication']],
        ['invalid publication attempt', ['publication', '../attempt']],
        ['unknown publication flag', ['publication', 'attempt-1', '--wat']],
        [
            'duplicate publication registry',
            ['publication', 'attempt-1', '--registry', 'https://one.test', '--registry', 'https://two.test'],
        ],
        ['noncanonical publication registry', ['publication', 'attempt-1', '--registry', 'https://registry.test/']],
        ['excess publication operands', ['publication', 'attempt-1', 'attempt-2']],
        ['missing path layer', ['path']],
        ['excess path operands', ['path', '@example/a', 'other']],
        ['unknown path flag', ['path', '@example/a', '--wat']],
        ['missing store subcommand', ['store']],
        ['unknown store subcommand', ['store', 'unknown']],
        ['store subcommand extras', ['store', 'status', 'extra']],
        ['store path dry run', ['store', 'path', '--dry-run']],
        ['store status dry run', ['store', 'status', '--dry-run']],
        ['duplicate store dry run', ['store', 'prune', '--dry-run', '--dry-run']],
        ['unknown store flag', ['store', 'prune', '--wat']],
        ['duplicate store json', ['store', 'path', '--json', '--json']],
        ['unknown login flag', ['login', '--wat']],
        ['duplicate login registry', ['login', '--registry', 'https://one.test', '--registry', 'https://two.test']],
        ['logout operand', ['logout', 'https://registry.test']],
    ])('uses exit 2 and stderr only for %s', async (_label, arguments_) => {
        const captured = captureRuntime(tempRoot());
        expect(await runCli(arguments_, captured.runtime)).toBe(CLI_EXIT.usage);
        expect(captured.stdout).toEqual([]);
        // The usage text and then the recovery details, or with --json one erden.error/v1 line.
        expect(captured.stderr).toHaveLength(arguments_.includes('--json') ? 1 : 2);
        expect(captured.stderr[0]?.endsWith('\n')).toBe(true);
    });

    it('visibly escapes hostile argv in usage diagnostics', async () => {
        const captured = captureRuntime(tempRoot());
        const hostile = 'bad\\path\n\u001b\u061c';
        expect(await runCli([hostile], captured.runtime)).toBe(CLI_EXIT.usage);
        expect(captured.stdout).toEqual([]);
        expect(captured.stderr[0]).toContain('bad\\\\path\\n\\u001b\\u061c');
        expect(captured.stderr[0]).not.toContain('\u001b');
        expect(captured.stderr[0]).not.toContain('\u061c');
    });

    it('runs device login without exposing secrets and warns exactly before HTTP authentication', async () => {
        const root = tempRoot();
        const captured = captureRuntime(root);
        const deviceSecret = 'erden_dvc_v1_d1_AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA';
        const credential = 'erden_cli_v1_d1_BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB';
        const written: unknown[] = [];
        const authentication: CliAuthenticationRuntime = {
            begin: (registryOrigin, requestId) =>
                Promise.resolve({
                    registryOrigin,
                    requestId,
                    deviceSecret,
                    userCode: 'ABCD-EFGH',
                    verificationUrl: `${registryOrigin}/api/v1/auth/device?user_code=ABCD-EFGH`,
                    expiresAt: 10_000,
                    intervalSeconds: 5,
                }),
            exchange: () => Promise.resolve({ status: 'credential', credential, expiresAt: 20_000 }),
            revoke: () => Promise.resolve(),
            read: () => null,
            write: (value) => {
                written.push(value);
                return {
                    path: '/credential',
                    device: 1n,
                    inode: 1n,
                    sha256: 'a'.repeat(64),
                    value,
                };
            },
            remove: () => true,
            requestId: () => 'ERERERERERERERERERERERERERERERERERERERERERE',
            sleep: () => Promise.resolve(),
            now: () => 0,
        };
        const runtime: CliRuntime = { ...captured.runtime, authentication };
        expect(await runCli(['login', '--registry', 'http://registry.test'], runtime)).toBe(CLI_EXIT.success);
        expect(written).toHaveLength(1);
        expect(ownLines(captured.stderr)).toEqual([
            'WARNING: This registry uses HTTP. Authentication secrets may be intercepted or altered in transit.\n',
        ]);
        const visible = [...captured.stdout, ...captured.stderr].join('');
        expect(visible).toContain('ABCD-EFGH');
        expect(visible).not.toContain(deviceSecret);
        expect(visible).not.toContain(credential);
    });

    it('retries one lost exchange response and writes exactly one credential', async () => {
        const captured = captureRuntime(tempRoot());
        const deviceSecret = 'erden_dvc_v1_d1_AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA';
        const credential = 'erden_cli_v1_d1_BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB';
        const written: unknown[] = [];
        const sleeps: number[] = [];
        let exchangeCalls = 0;
        const authentication: CliAuthenticationRuntime = {
            begin: (registryOrigin, requestId) =>
                Promise.resolve({
                    registryOrigin,
                    requestId,
                    deviceSecret,
                    userCode: 'ABCD-EFGH',
                    expiresAt: 10_000,
                    intervalSeconds: 5,
                    verificationUrl: `${registryOrigin}/api/v1/auth/device?user_code=ABCD-EFGH`,
                }),
            exchange: () => {
                exchangeCalls += 1;
                return exchangeCalls === 1
                    ? Promise.reject(new RegistryClientError('CLIENT_TRANSPORT'))
                    : Promise.resolve({ status: 'credential', credential, expiresAt: 20_000 });
            },
            revoke: () => Promise.resolve(),
            read: () => null,
            write: (value) => {
                written.push(value);
                return {
                    path: '/credential',
                    device: 1n,
                    inode: 1n,
                    sha256: 'a'.repeat(64),
                    value,
                };
            },
            remove: () => true,
            requestId: () => 'ERERERERERERERERERERERERERERERERERERERERERE',
            sleep: (milliseconds) => {
                sleeps.push(milliseconds);
                return Promise.resolve();
            },
            now: () => 0,
        };
        expect(
            await runCli(['login', '--registry', 'https://registry.test'], {
                ...captured.runtime,
                authentication,
            }),
        ).toBe(CLI_EXIT.success);
        expect(exchangeCalls).toBe(2);
        expect(sleeps).toEqual([100]);
        expect(written).toHaveLength(1);
        expect([...captured.stdout, ...captured.stderr].join('')).not.toContain(deviceSecret);
        expect([...captured.stdout, ...captured.stderr].join('')).not.toContain(credential);
    });

    it('bounds retry exhaustion and hostile expiry polling without writing or leaking secrets', async () => {
        const deviceSecret = 'erden_dvc_v1_d1_AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA';
        const credential = 'erden_cli_v1_d1_BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB';
        function makeAuthentication(
            exchange: CliAuthenticationRuntime['exchange'],
            expiresAt: number,
            overrides: Partial<CliAuthenticationRuntime> = {},
        ) {
            let writes = 0;
            const authentication: CliAuthenticationRuntime = {
                begin: (registryOrigin, requestId) =>
                    Promise.resolve({
                        registryOrigin,
                        requestId,
                        deviceSecret,
                        userCode: 'ABCD-EFGH',
                        expiresAt,
                        intervalSeconds: 5,
                        verificationUrl: `${registryOrigin}/api/v1/auth/device?user_code=ABCD-EFGH`,
                    }),
                exchange,
                revoke: () => Promise.resolve(),
                read: () => null,
                write: (value) => {
                    writes += 1;
                    return {
                        path: '/credential',
                        device: 1n,
                        inode: 1n,
                        sha256: 'a'.repeat(64),
                        value,
                    };
                },
                remove: () => true,
                requestId: () => 'ERERERERERERERERERERERERERERERERERERERERERE',
                sleep: () => Promise.resolve(),
                now: () => 0,
                ...overrides,
            };
            return { authentication, writes: () => writes };
        }

        let failures = 0;
        const exhausted = makeAuthentication(() => {
            failures += 1;
            return Promise.reject(new RegistryClientError('CLIENT_TRANSPORT'));
        }, 10_000);
        const failed = captureRuntime(tempRoot());
        expect(
            await runCli(['login', '--registry', 'https://registry.test'], {
                ...failed.runtime,
                authentication: exhausted.authentication,
            }),
        ).toBe(CLI_EXIT.operational);
        // Every poll fails: the CLI keeps asking (three tries a poll) until its poll limit, then reports the failure.
        expect(failures).toBe(3 * 121);
        expect(exhausted.writes()).toBe(0);
        expect(failed.stderr.join('')).not.toContain('expired');

        // One bad moment in the wait, as a gateway's 502 was on 2026-12-23, no longer ends the login. The clock moves
        // with each sleep: the outage takes 15 of the code's 60 seconds.
        let answers = 0;
        let clock = 0;
        const recovered = makeAuthentication(
            () => {
                answers += 1;
                if (answers === 1) {
                    return Promise.resolve({ status: 'pending', intervalSeconds: 5 });
                }
                if (answers <= 4) {
                    return Promise.reject(new RegistryClientError('CLIENT_RETRY_EXHAUSTED'));
                }
                return Promise.resolve({ status: 'credential', credential, expiresAt: 10_000_000 });
            },
            60_000,
            {
                sleep: (milliseconds) => {
                    clock += milliseconds;
                    return Promise.resolve();
                },
                now: () => clock,
            },
        );
        const later = captureRuntime(tempRoot());
        expect(
            await runCli(['login', '--registry', 'https://registry.test'], {
                ...later.runtime,
                authentication: recovered.authentication,
            }),
        ).toBe(CLI_EXIT.success);
        expect(recovered.writes()).toBe(1);
        expect(answers).toBe(5);
        expect(clock).toBeGreaterThanOrEqual(20_000);

        // An outage that lasts until the CLI's own deadline cancels the wait: the failure is reported, not an expiry.
        vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] });
        const outage = makeAuthentication(
            () => Promise.reject(new RegistryClientError('CLIENT_RETRY_EXHAUSTED')),
            Number.MAX_SAFE_INTEGER,
            {
                sleep: (_milliseconds, signal) =>
                    new Promise<void>((_resolve, reject) => {
                        signal?.addEventListener(
                            'abort',
                            () => {
                                reject(new Error('Device login was cancelled'));
                            },
                            {
                                once: true,
                            },
                        );
                        vi.advanceTimersByTime(10 * 60 * 1000 + 1);
                    }),
            },
        );
        const cutOff = captureRuntime(tempRoot());
        try {
            expect(
                await runCli(['login', '--registry', 'https://registry.test'], {
                    ...cutOff.runtime,
                    authentication: outage.authentication,
                }),
            ).toBe(CLI_EXIT.operational);
        } finally {
            vi.useRealTimers();
        }
        expect(cutOff.stderr.join('')).toContain('DEVICE_LOGIN_FAILED');
        expect(cutOff.stderr.join('')).not.toContain('DEVICE_LOGIN_EXPIRED');
        expect(outage.writes()).toBe(0);

        // The same through the real client: pending answers, then a gateway's 502 at 599.95 seconds. The deadline
        // cancels the client's own retry delay, and the 502, not "expired", is what the login reports.
        vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout', 'Date'], now: 0 });
        function sleepUntil(milliseconds: number, signal?: AbortSignal): Promise<void> {
            return new Promise<void>((resolve, reject) => {
                const timer = setTimeout(resolve, milliseconds);
                signal?.addEventListener(
                    'abort',
                    () => {
                        clearTimeout(timer);
                        reject(new Error('Device login was cancelled'));
                    },
                    { once: true },
                );
            });
        }
        let gatewayErrors = 0;
        const late = makeAuthentication(
            async (registryOrigin, secret, signal) =>
                await exchangeCliDeviceLogin(
                    registryOrigin,
                    secret,
                    {
                        fetch: () => {
                            if (Date.now() < 599_000) {
                                return Promise.resolve(
                                    new Response('{"interval":5,"status":"pending"}\n', {
                                        status: 202,
                                        headers: { 'content-type': 'application/json; charset=utf-8' },
                                    }),
                                );
                            }
                            gatewayErrors += 1;
                            return Promise.resolve(
                                new Response('<html>502</html>', {
                                    status: 502,
                                    headers: { 'content-type': 'text/html' },
                                }),
                            );
                        },
                    },
                    signal,
                ),
            10 * 60 * 1000 + 60_000,
            {
                // The challenge arrives 4.95 seconds in, so the last poll before the deadline falls at 599.95 seconds.
                begin: async (registryOrigin, requestId, signal) => {
                    await sleepUntil(4_950, signal);
                    return {
                        registryOrigin,
                        requestId,
                        deviceSecret,
                        userCode: 'ABCD-EFGH',
                        expiresAt: 10 * 60 * 1000 + 60_000,
                        intervalSeconds: 5,
                        verificationUrl: `${registryOrigin}/api/v1/auth/device?user_code=ABCD-EFGH`,
                    };
                },
                sleep: sleepUntil,
                now: () => Date.now(),
            },
        );
        const lateRun = captureRuntime(tempRoot());
        let lateExit: number;
        try {
            const running = runCli(['login', '--registry', 'https://registry.test'], {
                ...lateRun.runtime,
                authentication: late.authentication,
            });
            await vi.advanceTimersByTimeAsync(10 * 60 * 1000 + 1_000);
            lateExit = await running;
        } finally {
            vi.useRealTimers();
        }
        expect(lateExit).toBe(CLI_EXIT.operational);
        expect(gatewayErrors).toBeGreaterThan(0);
        expect(lateRun.stderr.join('')).toContain('DEVICE_LOGIN_FAILED');
        expect(lateRun.stderr.join('')).not.toContain('DEVICE_LOGIN_EXPIRED');

        // The deadline can also land on the retried request itself: a 502 at 599.8 seconds, the 100 ms retry delay
        // ends, and the retry is still waiting at the deadline. The 502 is still what the login reports.
        vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout', 'Date'], now: 0 });
        let lateGatewayErrors = 0;
        let hanging = 0;
        const hung = makeAuthentication(
            async (registryOrigin, secret, signal) =>
                await exchangeCliDeviceLogin(
                    registryOrigin,
                    secret,
                    {
                        fetch: (_input, init) => {
                            if (Date.now() < 599_500) {
                                return Promise.resolve(
                                    new Response('{"interval":5,"status":"pending"}\n', {
                                        status: 202,
                                        headers: { 'content-type': 'application/json; charset=utf-8' },
                                    }),
                                );
                            }
                            if (lateGatewayErrors === 0) {
                                lateGatewayErrors += 1;
                                return Promise.resolve(
                                    new Response('<html>502</html>', {
                                        status: 502,
                                        headers: { 'content-type': 'text/html' },
                                    }),
                                );
                            }
                            hanging += 1;
                            return new Promise<Response>((_resolve, reject) => {
                                const requestSignal = init?.signal ?? undefined;
                                requestSignal?.addEventListener(
                                    'abort',
                                    () => {
                                        reject(requestSignal.reason as Error);
                                    },
                                    { once: true },
                                );
                            });
                        },
                    },
                    signal,
                ),
            10 * 60 * 1000 + 60_000,
            {
                // The challenge arrives 4.8 seconds in, so the last poll before the deadline falls at 599.8 seconds.
                begin: async (registryOrigin, requestId, signal) => {
                    await sleepUntil(4_800, signal);
                    return {
                        registryOrigin,
                        requestId,
                        deviceSecret,
                        userCode: 'ABCD-EFGH',
                        expiresAt: 10 * 60 * 1000 + 60_000,
                        intervalSeconds: 5,
                        verificationUrl: `${registryOrigin}/api/v1/auth/device?user_code=ABCD-EFGH`,
                    };
                },
                sleep: sleepUntil,
                now: () => Date.now(),
            },
        );
        const hungRun = captureRuntime(tempRoot());
        let hungExit: number;
        try {
            const running = runCli(['login', '--registry', 'https://registry.test'], {
                ...hungRun.runtime,
                authentication: hung.authentication,
            });
            await vi.advanceTimersByTimeAsync(10 * 60 * 1000 + 1_000);
            hungExit = await running;
        } finally {
            vi.useRealTimers();
        }
        expect(hungExit).toBe(CLI_EXIT.operational);
        expect(lateGatewayErrors).toBe(1);
        expect(hanging).toBeGreaterThan(0);
        expect(hungRun.stderr.join('')).toContain('DEVICE_LOGIN_FAILED');
        expect(hungRun.stderr.join('')).not.toContain('DEVICE_LOGIN_EXPIRED');

        // The same in the CLI's own retry: a transient failure at 599.8 seconds, its 100 ms sleep ends, and the
        // retried exchange is cancelled by the deadline without a cause of its own.
        vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout', 'Date'], now: 0 });
        let cliFailures = 0;
        const cliHung = makeAuthentication(
            (_registryOrigin, _secret, signal) => {
                if (Date.now() < 599_500) {
                    return Promise.resolve({ status: 'pending', intervalSeconds: 5 });
                }
                if (cliFailures === 0) {
                    cliFailures += 1;
                    return Promise.reject(new RegistryClientError('CLIENT_RETRYABLE'));
                }
                return new Promise((_resolve, reject) => {
                    signal?.addEventListener(
                        'abort',
                        () => {
                            reject(new RegistryClientError('CLIENT_ABORTED'));
                        },
                        { once: true },
                    );
                });
            },
            10 * 60 * 1000 + 60_000,
            {
                begin: async (registryOrigin, requestId, signal) => {
                    await sleepUntil(4_800, signal);
                    return {
                        registryOrigin,
                        requestId,
                        deviceSecret,
                        userCode: 'ABCD-EFGH',
                        expiresAt: 10 * 60 * 1000 + 60_000,
                        intervalSeconds: 5,
                        verificationUrl: `${registryOrigin}/api/v1/auth/device?user_code=ABCD-EFGH`,
                    };
                },
                sleep: sleepUntil,
                now: () => Date.now(),
            },
        );
        const cliHungRun = captureRuntime(tempRoot());
        let cliHungExit: number;
        try {
            const running = runCli(['login', '--registry', 'https://registry.test'], {
                ...cliHungRun.runtime,
                authentication: cliHung.authentication,
            });
            await vi.advanceTimersByTimeAsync(10 * 60 * 1000 + 1_000);
            cliHungExit = await running;
        } finally {
            vi.useRealTimers();
        }
        expect(cliHungExit).toBe(CLI_EXIT.operational);
        expect(cliFailures).toBe(1);
        expect(cliHungRun.stderr.join('')).toContain('DEVICE_LOGIN_FAILED');
        expect(cliHungRun.stderr.join('')).not.toContain('DEVICE_LOGIN_EXPIRED');

        let polls = 0;
        const bounded = makeAuthentication(() => {
            polls += 1;
            return Promise.resolve({ status: 'pending', intervalSeconds: 5 });
        }, Number.MAX_SAFE_INTEGER);
        const expired = captureRuntime(tempRoot());
        expect(
            await runCli(['login', '--registry', 'https://registry.test'], {
                ...expired.runtime,
                authentication: bounded.authentication,
            }),
        ).toBe(CLI_EXIT.operational);
        expect(polls).toBe(121);
        expect(bounded.writes()).toBe(0);
        const visible = [
            ...failed.stdout,
            ...failed.stderr,
            ...later.stdout,
            ...later.stderr,
            ...cutOff.stdout,
            ...cutOff.stderr,
            ...lateRun.stdout,
            ...lateRun.stderr,
            ...expired.stdout,
            ...expired.stderr,
        ].join('');
        expect(visible).not.toContain(deviceSecret);
        expect(visible).not.toContain(credential);
    });

    it('asks the hosted registry when --registry is omitted outside any project', async () => {
        const captured = captureRuntime(tempRoot());
        const origins: string[] = [];
        const authentication = {
            begin: (registryOrigin: string) => {
                origins.push(registryOrigin);
                return Promise.reject(new RegistryClientError('CLIENT_TRANSPORT'));
            },
            sleep: () => Promise.resolve(),
            requestId: () => 'ERERERERERERERERERERERERERERERERERERERERERE',
            now: () => 0,
        } as unknown as CliAuthenticationRuntime;
        await runCli(['login'], { ...captured.runtime, authentication });
        expect(new Set(origins)).toEqual(new Set(['https://registry.erden.sh']));
    });

    it('uses the nearest project manifest registry when --registry is omitted', async () => {
        const parent = tempRoot();
        const project = await initFixture(parent);
        const manifestPath = join(project, 'erden.config.json');
        const manifest = JSON.parse(readFileSync(manifestPath, 'utf8')) as Record<string, unknown>;
        manifest.registry = 'https://nearest-registry.test';
        writeFileSync(manifestPath, `${JSON.stringify(manifest, null, 2)}\n`);
        const captured = captureRuntime(project);
        const origins: string[] = [];
        const credential = 'erden_cli_v1_d1_BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB';
        const authentication: CliAuthenticationRuntime = {
            begin: (registryOrigin, requestId) => {
                origins.push(registryOrigin);
                return Promise.resolve({
                    registryOrigin,
                    requestId,
                    deviceSecret: 'erden_dvc_v1_d1_AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA',
                    userCode: 'ABCD-EFGH',
                    verificationUrl: `${registryOrigin}/api/v1/auth/device?user_code=ABCD-EFGH`,
                    expiresAt: 10_000,
                    intervalSeconds: 5,
                });
            },
            exchange: () => Promise.resolve({ status: 'credential', credential, expiresAt: 20_000 }),
            revoke: () => Promise.resolve(),
            read: () => null,
            write: (value) => ({ path: '/credential', device: 1n, inode: 1n, sha256: 'a'.repeat(64), value }),
            remove: () => true,
            requestId: () => 'ERERERERERERERERERERERERERERERERERERERERERE',
            sleep: () => Promise.resolve(),
            now: () => 0,
        };
        expect(await runCli(['login'], { ...captured.runtime, authentication })).toBe(CLI_EXIT.success);
        expect(origins).toEqual(['https://nearest-registry.test']);
        expect(captured.stderr).toEqual([]);
    });

    it.each(['https://erden.sh', 'https://erden.sh/', 'https://www.erden.sh', 'http://erden.sh'])(
        'logs in to the hosted registry, and stores its credential there, when --registry names the website %s',
        async (typed) => {
            const captured = captureRuntime(tempRoot());
            const origins: string[] = [];
            const written: Array<{ origin: string }> = [];
            const credential = 'erden_cli_v1_d1_BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB';
            const authentication: CliAuthenticationRuntime = {
                begin: (registryOrigin, requestId) => {
                    origins.push(registryOrigin);
                    return Promise.resolve({
                        registryOrigin,
                        requestId,
                        deviceSecret: 'erden_dvc_v1_d1_AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA',
                        userCode: 'ABCD-EFGH',
                        verificationUrl: `${registryOrigin}/device?user_code=ABCD-EFGH`,
                        expiresAt: 10_000,
                        intervalSeconds: 5,
                    });
                },
                exchange: (registryOrigin) => {
                    origins.push(registryOrigin);
                    return Promise.resolve({ status: 'credential', credential, expiresAt: 20_000 });
                },
                revoke: () => Promise.resolve(),
                read: () => null,
                write: (value) => {
                    written.push(value);
                    return { path: '/credential', device: 1n, inode: 1n, sha256: 'a'.repeat(64), value };
                },
                remove: () => true,
                requestId: () => 'ERERERERERERERERERERERERERERERERERERERERERE',
                sleep: () => Promise.resolve(),
                now: () => 0,
            };
            expect(await runCli(['login', '--registry', typed], { ...captured.runtime, authentication })).toBe(
                CLI_EXIT.success,
            );
            expect(new Set(origins)).toEqual(new Set(['https://registry.erden.sh']));
            expect(written.map((value) => value.origin)).toEqual(['https://registry.erden.sh']);
            expect(ownLines(captured.stderr)).toEqual([
                `${new URL(typed).origin} is the Erden website; using its registry, https://registry.erden.sh\n`,
            ]);
            expect(captured.stdout.at(-1)).toBe('Logged in to https://registry.erden.sh\n');
        },
    );

    it('logs out of the hosted registry when --registry names the website', async () => {
        const captured = captureRuntime(tempRoot());
        const read: string[] = [];
        const authentication = {
            read: (registryOrigin: string) => {
                read.push(registryOrigin);
                return null;
            },
        } as unknown as CliAuthenticationRuntime;
        expect(
            await runCli(['logout', '--registry', 'https://erden.sh'], { ...captured.runtime, authentication }),
        ).toBe(CLI_EXIT.success);
        expect(read).toEqual(['https://registry.erden.sh']);
        expect(captured.stdout).toEqual(['No credential is stored for https://registry.erden.sh\n']);
    });

    it.each(['erden.sh', 'https://registry.test/', 'https://erden.sh:8443/x'])(
        'names the hosted registry when --registry %s is not one origin',
        async (typed) => {
            const captured = captureRuntime(tempRoot());
            const authentication = {} as unknown as CliAuthenticationRuntime;
            expect(await runCli(['login', '--registry', typed], { ...captured.runtime, authentication })).toBe(
                CLI_EXIT.usage,
            );
            expect(captured.stderr[0]).toContain(
                'Erden usage error: --registry must be one canonical HTTP(S) origin, such as https://registry.erden.sh\n',
            );
        },
    );

    it('says an origin that does not answer device login is not a registry, and names the hosted one', async () => {
        for (const code of ['CLIENT_RESPONSE_INVALID', 'CLIENT_NOT_FOUND'] as const) {
            const captured = captureRuntime(tempRoot());
            const authentication = {
                begin: () => Promise.reject(new RegistryClientError(code)),
                sleep: () => Promise.resolve(),
                requestId: () => 'ERERERERERERERERERERERERERERERERERERERERERE',
                now: () => 0,
            } as unknown as CliAuthenticationRuntime;
            expect(
                await runCli(['login', '--registry', 'https://docs.example.test'], {
                    ...captured.runtime,
                    authentication,
                }),
            ).toBe(CLI_EXIT.operational);
            expect(ownLines(captured.stderr)).toEqual([
                'Erden login could not complete [DEVICE_LOGIN_FAILED]\nhttps://docs.example.test did not answer as an Erden registry. The hosted Erden registry is https://registry.erden.sh: run erden login --registry https://registry.erden.sh.\n',
            ]);
        }
        const hosted = captureRuntime(tempRoot());
        const unreachable = {
            begin: () => Promise.reject(new RegistryClientError('CLIENT_RESPONSE_INVALID')),
            sleep: () => Promise.resolve(),
            requestId: () => 'ERERERERERERERERERERERERERERERERERERERERERE',
            now: () => 0,
        } as unknown as CliAuthenticationRuntime;
        expect(await runCli(['login'], { ...hosted.runtime, authentication: unreachable })).toBe(CLI_EXIT.operational);
        expect(ownLines(hosted.stderr)).toEqual([
            'Erden login could not complete [DEVICE_LOGIN_FAILED]\nhttps://registry.erden.sh did not answer as an Erden registry.\n',
        ]);
        const transport = captureRuntime(tempRoot());
        const offline = {
            begin: () => Promise.reject(new RegistryClientError('CLIENT_TRANSPORT')),
            sleep: () => Promise.resolve(),
            requestId: () => 'ERERERERERERERERERERERERERERERERERERERERERE',
            now: () => 0,
        } as unknown as CliAuthenticationRuntime;
        expect(
            await runCli(['login', '--registry', 'https://registry.test'], {
                ...transport.runtime,
                authentication: offline,
            }),
        ).toBe(CLI_EXIT.operational);
        expect(ownLines(transport.stderr)).toEqual(['Erden login could not complete [DEVICE_LOGIN_FAILED]\n']);
    });

    it('refuses a project manifest whose registry is the website, naming the registry, before any request', async () => {
        const parent = tempRoot();
        const project = await initFixture(parent);
        const manifestPath = join(project, 'erden.config.json');
        const manifest = JSON.parse(readFileSync(manifestPath, 'utf8')) as Record<string, unknown>;
        manifest.registry = 'https://erden.sh';
        writeFileSync(manifestPath, `${JSON.stringify(manifest, null, 2)}\n`);
        const requested: string[] = [];
        const authentication = {
            begin: (registryOrigin: string) => {
                requested.push(registryOrigin);
                return Promise.reject(new RegistryClientError('CLIENT_TRANSPORT'));
            },
            read: (registryOrigin: string) => {
                requested.push(registryOrigin);
                return null;
            },
            sleep: () => Promise.resolve(),
            requestId: () => 'ERERERERERERERERERERERERERERERERERERERERERE',
            now: () => 0,
        } as unknown as CliAuthenticationRuntime;
        const refusal =
            'Erden could not complete [REGISTRY_IS_WEBSITE]\nThe project manifest\'s registry, https://erden.sh, is the Erden website, not a registry. Set "registry" to "https://registry.erden.sh".\n';
        let serviceCalls = 0;
        function unexpected() {
            serviceCalls += 1;
            return Effect.die('the service must not run');
        }
        const services: CliServices = {
            ...captureRuntime(project).runtime.services,
            install: { install: unexpected },
            dependencies: { add: unexpected, remove: unexpected, update: unexpected },
        };
        for (const command of [['login'], ['logout'], ['add', '@example/other@^1.0.0'], ['update'], ['install']]) {
            const captured = captureRuntime(project, services);
            expect(await runCli(command, { ...captured.runtime, authentication }), command.join(' ')).toBe(
                CLI_EXIT.operational,
            );
            expect(ownLines(captured.stderr), command.join(' ')).toEqual([refusal]);
        }
        expect(requested).toEqual([]);
        expect(serviceCalls).toBe(0);
        // Offline work never asks a registry, so the website in the manifest does not stop it.
        const offline = captureRuntime(project);
        const exit = await runCli(['install', '--offline', '--json'], offline.runtime);
        // The error document first, so that a failure names its code.
        expect(offline.stderr).toEqual([]);
        expect(exit).toBe(CLI_EXIT.success);
    });

    it("keeps the real services' store in this test's temporary home", async () => {
        // An install registers its project in the store, so a shared store would grow with every run and refuse a
        // concurrent run's transaction; scripts/lib/test-isolated-home.mjs gives each test its own.
        const captured = captureRuntime(tempRoot());
        expect(await runCli(['store', 'path', '--json'], captured.runtime)).toBe(CLI_EXIT.success);
        const report = JSON.parse(captured.stdout[0] as string) as { storeRoot: string };
        expect(report.storeRoot.startsWith(join(tmpdir(), 'erden-test-home-'))).toBe(true);
    });

    it('revokes remotely before removing the exact read revision and emits no HTTPS warning', async () => {
        const captured = captureRuntime(tempRoot());
        const credential = 'erden_cli_v1_d1_BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB';
        const revision = {
            path: '/credential',
            device: 1n,
            inode: 1n,
            sha256: 'a'.repeat(64),
            value: {
                schema: 'erden.cli-credential/v1' as const,
                origin: 'https://registry.test',
                credential,
                expiresAt: 20_000,
            },
        };
        const calls: string[] = [];
        const authentication: CliAuthenticationRuntime = {
            begin: () => Promise.reject(new Error()),
            exchange: () => Promise.reject(new Error()),
            revoke: () => {
                calls.push('revoke');
                return Promise.resolve();
            },
            read: () => revision,
            write: () => {
                throw new Error();
            },
            remove: () => {
                calls.push('remove');
                return true;
            },
            requestId: () => '',
            sleep: () => Promise.resolve(),
            now: () => 0,
        };
        expect(
            await runCli(['logout', '--registry', 'https://registry.test'], {
                ...captured.runtime,
                authentication,
            }),
        ).toBe(CLI_EXIT.success);
        expect(calls).toEqual(['revoke', 'remove']);
        expect(captured.stderr).toEqual([]);
        expect([...captured.stdout, ...captured.stderr].join('')).not.toContain(credential);
    });

    it('classifies unexpected runtime failures as redacted operational errors', async () => {
        const secret = 'secret-runtime-path';
        const captured = captureRuntime(tempRoot());
        const runtime: CliRuntime = {
            ...captured.runtime,
            cwd: () => {
                throw new Error(secret);
            },
        };
        expect(await runCli(['check'], runtime)).toBe(CLI_EXIT.operational);
        expect(captured.stdout).toEqual([]);
        expect(ownLines(captured.stderr)).toEqual([
            'Erden check could not complete [validation/CHECK_OPERATION_FAILED]: The project check could not complete\n',
        ]);
        expect(captured.stderr[0]).not.toContain(secret);
    });

    it('initializes once and checks the scaffold offline with canonical JSON', async () => {
        const parent = tempRoot();
        const project = await initFixture(parent);
        const captured = captureRuntime(parent);
        expect(await runCli(['check', 'project', '--offline', '--json'], captured.runtime)).toBe(CLI_EXIT.success);
        expect(captured.stderr).toEqual([]);
        expect(captured.stdout).toHaveLength(1);
        const report = JSON.parse(captured.stdout[0] as string) as { readonly outcome: string };
        expect(report.outcome).toBe('passed');
        expect(readFileSync(join(project, 'erden.config.json'), 'utf8')).toContain(
            'https://example.invalid/erden/project',
        );
    });

    it('keeps offline and normal report bytes identical and invokes CheckProject once', async () => {
        const parent = tempRoot();
        await initFixture(parent);
        const calls: CheckProjectOptions[] = [];
        const services: CliServices = {
            check: {
                check: (options = {}) => {
                    calls.push(options);
                    return nodeCheckProjectService.check(options);
                },
            },
            init: nodeInitProjectService,
            doctor: nodeDoctorService,
            install: makeNodeInstallProjectService(unavailableDependencyRegistry),
            dependencies: nodeProjectDependenciesService,
            path: nodeProjectPathService,
            pack: nodePackProjectService,
            storePath: nodeStorePathService,
            storeMaintenance: nodeStoreMaintenanceService,
        };
        const normal = captureRuntime(parent, services);
        const offline = captureRuntime(parent, services);
        expect(await runCli(['check', 'project', '--json'], normal.runtime)).toBe(CLI_EXIT.success);
        expect(await runCli(['check', 'project', '--offline', '--json'], offline.runtime)).toBe(CLI_EXIT.success);
        expect(normal.stdout).toEqual(offline.stdout);
        expect(calls).toHaveLength(2);
        expect(calls.map((call) => call.offline)).toEqual([false, true]);
    });

    it('names the next step when this source checkout has no reasoner build', async () => {
        const parent = tempRoot();
        const missing = new CurrentToolchainError(undefined, undefined, 'SOURCE_BUILD_MISSING');
        const services: CliServices = {
            ...captureRuntime(parent).runtime.services,
            init: Object.freeze({
                init: () =>
                    Effect.fail(
                        new InitProjectError(
                            'INIT_TRANSACTION_FAILED',
                            'The current validator and bundled reasoner identity is unavailable',
                            missing,
                        ),
                    ),
            }),
            pack: Object.freeze({
                pack: () =>
                    Effect.fail(
                        new PackProjectError(
                            'PACK_PROJECT_TOOLCHAIN_UNAVAILABLE',
                            'The current validator and reasoner identity is unavailable',
                            missing,
                        ),
                    ),
            }),
        };
        for (const command of [
            ['init', 'project'],
            ['pack', '0.1.0', 'project'],
        ]) {
            const captured = captureRuntime(parent, services);
            expect(await runCli(command, captured.runtime)).toBe(CLI_EXIT.operational);
            expect(captured.stdout).toEqual([]);
            expect(captured.stderr.join('')).toContain(`\nNext step: ${REASONER_SOURCE_BUILD_GUIDANCE}\n`);
        }

        // Any other toolchain failure keeps its message alone.
        const other = captureRuntime(parent, {
            ...services,
            init: Object.freeze({
                init: () =>
                    Effect.fail(
                        new InitProjectError(
                            'INIT_TRANSACTION_FAILED',
                            'The current validator and bundled reasoner identity is unavailable',
                            new CurrentToolchainError(undefined, undefined, 'BINARY_DIGEST_MISMATCH'),
                        ),
                    ),
            }),
        });
        expect(await runCli(['init', 'project'], other.runtime)).toBe(CLI_EXIT.operational);
        expect(other.stderr.join('')).not.toContain('Next step:');
    });

    it('packs a scaffold through the CLI with canonical JSON and one service call', async () => {
        const parent = tempRoot();
        await initFixture(parent);
        let calls = 0;
        const services: CliServices = {
            ...captureRuntime(parent).runtime.services,
            pack: Object.freeze({
                pack: (options: PackProjectOptions) => {
                    calls += 1;
                    return nodePackProjectService.pack(options);
                },
            }),
        };
        const captured = captureRuntime(parent, services);
        expect(await runCli(['pack', '1.2.3', 'project', '--json'], captured.runtime)).toBe(CLI_EXIT.success);
        expect(calls).toBe(1);
        expect(captured.stderr).toEqual([]);
        const report = JSON.parse(captured.stdout[0] as string) as {
            outcome: string;
            output: { path: string };
            archive: { sha256: string };
        };
        expect(report.outcome).toBe('packed');
        expect(report.output.path).toBe(join(parent, 'example-project-1.2.3.erdenpkg'));
        expect(report.archive.sha256).toBe('bb99509b93ec8dada8748c170fa5e74abcd8a6c8c1db8fbc2aef117e66167ff6');
    });

    it('walks up to the nearest manifest and honors an explicit config from unrelated CWD', async () => {
        const parent = tempRoot();
        const project = await initFixture(parent);
        const nested = join(project, 'nested');
        const unrelated = tempRoot();
        mkdirSync(nested);
        const walkUp = captureRuntime(nested);
        const explicit = captureRuntime(unrelated);
        expect(await runCli(['check', '--offline', '--json'], walkUp.runtime)).toBe(CLI_EXIT.success);
        expect(
            await runCli(
                ['check', '--config', join(project, 'erden.config.json'), '--offline', '--json'],
                explicit.runtime,
            ),
        ).toBe(CLI_EXIT.success);
        expect(walkUp.stdout).toEqual(explicit.stdout);
    });

    it('selects the nearest nested project and fails at a same-level manifest ambiguity', async () => {
        const parent = tempRoot();
        const outer = await initFixture(parent);
        const innerInit = captureRuntime(outer);
        expect(
            await runCli(
                [
                    'init',
                    'inner',
                    '--canonical-iri',
                    'https://example.test/inner',
                    '--alias',
                    '@example/inner',
                    '--json',
                ],
                innerInit.runtime,
            ),
        ).toBe(CLI_EXIT.success);
        const leaf = join(outer, 'inner', 'leaf');
        mkdirSync(leaf);
        const nested = captureRuntime(leaf);
        expect(await runCli(['check', '--offline', '--json'], nested.runtime)).toBe(CLI_EXIT.success);
        expect(JSON.parse(nested.stdout[0] as string)).toMatchObject({ manifest: { alias: '@example/inner' } });

        writeFileSync(join(outer, 'erden.config.yaml'), readFileSync(join(outer, 'erden.config.json')));
        const ambiguous = captureRuntime(outer);
        expect(await runCli(['check', '--offline'], ambiguous.runtime)).toBe(CLI_EXIT.operational);
        expect(ambiguous.stdout).toEqual([]);
        expect(ambiguous.stderr[0]).toContain('CHECK_MANIFEST_AMBIGUOUS');
        expect(ambiguous.stderr[0]).toContain('More than one Erden manifest');
        expect(ambiguous.stderr[0]).not.toContain(outer);
    });

    it('returns exit 1 with a completed semantic failure report on stdout', async () => {
        const parent = tempRoot();
        const project = await initFixture(parent);
        const ontology = join(project, 'ontology.ttl');
        writeFileSync(
            ontology,
            `${readFileSync(ontology, 'utf8')}\nex:missingMetadata a owl:ObjectProperty .\n`,
            'utf8',
        );
        const captured = captureRuntime(parent);
        expect(await runCli(['check', 'project', '--offline', '--json'], captured.runtime)).toBe(
            CLI_EXIT.semanticFailure,
        );
        expect(errorDocument(captured.stderr)).toMatchObject({ command: 'check', code: 'CHECK_FAILED', exitCode: 1 });
        expect(JSON.parse(captured.stdout[0] as string)).toMatchObject({ outcome: 'failed' });
    });

    it('returns exit 3 with a path-free operational diagnostic on stderr', async () => {
        const secret = `secret-root-${String(Date.now())}`;
        const parent = join(tempRoot(), secret);
        const captured = captureRuntime(parent);
        expect(await runCli(['check', '--offline'], captured.runtime)).toBe(CLI_EXIT.operational);
        expect(captured.stdout).toEqual([]);
        expect(ownLines(captured.stderr)).toHaveLength(1);
        expect(captured.stderr[0]).not.toContain(secret);
        expect(captured.stderr[0]).not.toContain('Error:');
    });

    it('runs the real doctor KAT without exposing physical paths', async () => {
        const captured = captureRuntime(tempRoot());
        expect(await runCli(['doctor', '--json'], captured.runtime)).toBe(CLI_EXIT.success);
        expect(captured.stderr).toEqual([]);
        expect(captured.stdout[0]).not.toMatch(/[A-Za-z]:\\|node_modules|erden-reasoner\.exe/u);
        expect(JSON.parse(captured.stdout[0] as string)).toMatchObject({
            outcome: 'passed',
            reasoner: { availability: 'available', selfTest: { status: 'passed' } },
        });
    });

    it('uses exit 1 and stdout only for an unhealthy completed doctor report', async () => {
        const inspection: ReturnType<DoctorRuntimePort['inspectReasoner']> = {
            runtime: { platform: 'test', arch: 'test', libc: null },
            availability: 'unavailable',
            expectedPlatformPackage: null,
            actualPlatformPackage: null,
            packageVersion: null,
            toolVersion: null,
            size: null,
            digest: null,
            target: null,
            requiredTool: null,
            failureCode: 'PACKAGE_NOT_FOUND',
            supportedPlatforms: null,
            selfTest: { status: 'not-run', failureCode: 'PACKAGE_NOT_FOUND' },
        };
        const captured = captureRuntime(tempRoot(), {
            check: nodeCheckProjectService,
            init: nodeInitProjectService,
            doctor: makeDoctorService({
                nodeVersion: () => '26.15.1',
                inspectReasoner: () => inspection,
            }),
            install: makeNodeInstallProjectService(unavailableDependencyRegistry),
            dependencies: nodeProjectDependenciesService,
            path: nodeProjectPathService,
            pack: nodePackProjectService,
            storePath: nodeStorePathService,
            storeMaintenance: nodeStoreMaintenanceService,
        });
        expect(await runCli(['doctor', '--json'], captured.runtime)).toBe(CLI_EXIT.semanticFailure);
        expect(captured.stderr).toEqual([]);
        expect(JSON.parse(captured.stdout[0] as string)).toMatchObject({ outcome: 'failed' });
    });

    it('delegates install, path, and store path exactly once with canonical JSON', async () => {
        const cwd = tempRoot();
        const archiveSha256 = 'c'.repeat(64);
        const installCalls: InstallProjectOptions[] = [];
        const pathCalls: ProjectPathOptions[] = [];
        let storePathCalls = 0;
        const installReport = decodeInstallProjectReport({
            schema: 'erden.install-report/v1',
            project: { canonicalIri: 'https://example.test/project', alias: '@example/project' },
            mode: { offline: true, frozenLockfile: true },
            lock: { status: 'existing', cleanup: 'clean', sha256: 'a'.repeat(64) },
            packages: { total: 1, reused: [archiveSha256], fetched: [], repaired: [] },
            materialization: {
                status: 'hit',
                cleanup: 'clean',
                strategies: { clone: 0, hardlink: 0, copy: 0 },
            },
            outcome: 'installed',
        });
        const physicalPath = join(cwd, '.erden', 'layers', archiveSha256);
        const pathReport = decodeProjectPathReport({
            schema: 'erden.path-report/v1',
            project: { canonicalIri: 'https://example.test/project', alias: '@example/project' },
            layer: {
                identifier: '@example/package',
                canonicalIri: 'https://example.test/package',
                version: '1.0.0',
                archiveSha256,
                path: physicalPath,
            },
            outcome: 'resolved',
        });
        const storeReport = decodeStorePathReport({
            schema: 'erden.store-path-report/v1',
            storeRoot: join(cwd, 'store'),
            outcome: 'resolved',
        });
        const services: CliServices = {
            check: nodeCheckProjectService,
            init: nodeInitProjectService,
            doctor: nodeDoctorService,
            install: Object.freeze({
                install: (options = {}) => {
                    installCalls.push(options);
                    return Effect.succeed(installReport);
                },
            }),
            dependencies: nodeProjectDependenciesService,
            path: Object.freeze({
                path: (options: ProjectPathOptions) => {
                    pathCalls.push(options);
                    return Effect.succeed(pathReport);
                },
            }),
            pack: nodePackProjectService,
            storePath: Object.freeze({
                path: () => {
                    storePathCalls += 1;
                    return Effect.succeed(storeReport);
                },
            }),
            storeMaintenance: nodeStoreMaintenanceService,
        };
        const install = captureRuntime(cwd, services);
        expect(await runCli(['install', 'project', '--offline', '--frozen-lockfile', '--json'], install.runtime)).toBe(
            CLI_EXIT.success,
        );
        expect(install.stderr).toEqual([]);
        expect(JSON.parse(install.stdout[0] as string)).toMatchObject({ outcome: 'installed' });
        expect(installCalls).toEqual([
            {
                from: join(cwd, 'project'),
                offline: true,
                frozenLockfile: true,
            },
        ]);

        const path = captureRuntime(cwd, services);
        expect(
            await runCli(['path', '@example/package', '--config', 'project/erden.config.json', '--json'], path.runtime),
        ).toBe(CLI_EXIT.success);
        expect(path.stderr).toEqual([]);
        expect(JSON.parse(path.stdout[0] as string)).toMatchObject({ layer: { path: physicalPath } });
        expect(pathCalls).toEqual([
            {
                identifier: '@example/package',
                manifestPath: join(cwd, 'project', 'erden.config.json'),
            },
        ]);

        const store = captureRuntime(cwd, services);
        expect(await runCli(['store', 'path', '--json'], store.runtime)).toBe(CLI_EXIT.success);
        expect(store.stderr).toEqual([]);
        expect(JSON.parse(store.stdout[0] as string)).toEqual(JSON.parse(JSON.stringify(storeReport)));
        expect(storePathCalls).toBe(1);
    });

    it('delegates store status and prune once with deterministic streams and semantic status exit', async () => {
        const cwd = tempRoot();
        const healthy = decodeStoreStatusReport({
            schema: 'erden.store-status-report/v1',
            store: 'available',
            transaction: 'idle',
            registrations: { total: 0, current: [], superseded: [], orphaned: [], stale: [], corrupt: [], busy: [] },
            objects: {
                total: 1,
                referenced: [],
                unreferenced: ['a'.repeat(64)],
                missingReferenced: [],
                busy: [],
                corrupt: [],
                logicalBytes: '12',
                unreferencedLogicalBytes: '12',
            },
            outcome: 'healthy',
        });
        const issues = decodeStoreStatusReport({
            ...healthy,
            objects: {
                ...healthy.objects,
                total: 0,
                unreferenced: [],
                missingReferenced: ['b'.repeat(64)],
                logicalBytes: '0',
                unreferencedLogicalBytes: '0',
            },
            outcome: 'issues',
        });
        const busyRegistrationIssues = decodeStoreStatusReport({
            ...healthy,
            transaction: 'busy',
            registrations: {
                ...healthy.registrations,
                busy: ['c'.repeat(64)],
            },
            objects: {
                ...healthy.objects,
                total: 0,
                unreferenced: [],
                logicalBytes: '0',
                unreferencedLogicalBytes: '0',
            },
            outcome: 'issues',
        });
        const pruned = decodeStorePruneReport({
            schema: 'erden.store-prune-report/v1',
            warning: STORE_PRUNE_REACQUISITION_WARNING,
            dryRun: true,
            registrations: { total: 0, retired: [] },
            objects: { total: 1, removed: ['a'.repeat(64)], logicalBytes: '12' },
            outcome: 'planned',
        });
        let statusCalls = 0;
        const pruneCalls: Array<{ readonly dryRun?: boolean }> = [];
        let statusReport = healthy;
        const services: CliServices = {
            ...captureRuntime(cwd).runtime.services,
            storeMaintenance: Object.freeze({
                status: () => {
                    statusCalls += 1;
                    return Effect.succeed(statusReport);
                },
                prune: (options: { readonly dryRun?: boolean }) => {
                    pruneCalls.push(options);
                    return Effect.succeed(pruned);
                },
            }),
        };
        const status = captureRuntime(cwd, services);
        expect(await runCli(['store', 'status', '--json'], status.runtime)).toBe(CLI_EXIT.success);
        expect(status.stderr).toEqual([]);
        expect(status.stdout).toEqual([`${JSON.stringify(healthy)}\n`]);
        expect(statusCalls).toBe(1);

        statusReport = issues;
        const issueStatus = captureRuntime(cwd, services);
        expect(await runCli(['store', 'status'], issueStatus.runtime)).toBe(CLI_EXIT.semanticFailure);
        expect(issueStatus.stdout[0]).toContain('Erden store: issues');
        expect(issueStatus.stderr).toEqual([]);
        expect(statusCalls).toBe(2);

        statusReport = busyRegistrationIssues;
        const busyStatus = captureRuntime(cwd, services);
        expect(await runCli(['store', 'status', '--json'], busyStatus.runtime)).toBe(CLI_EXIT.semanticFailure);
        expect(busyStatus.stderr).toEqual([]);
        expect(JSON.parse(busyStatus.stdout[0] as string)).toMatchObject({
            outcome: 'issues',
            registrations: { current: [], corrupt: [], busy: ['c'.repeat(64)] },
        });
        expect(statusCalls).toBe(3);

        const prune = captureRuntime(cwd, services);
        expect(await runCli(['store', 'prune', '--dry-run', '--json'], prune.runtime)).toBe(CLI_EXIT.success);
        expect(prune.stderr).toEqual([]);
        expect(prune.stdout).toEqual([`${JSON.stringify(pruned)}\n`]);
        expect(pruneCalls).toEqual([{ dryRun: true }]);
    });

    it.each([
        ['human', []],
        ['json', ['--json']],
    ] as const)(
        'writes the fixed prune warning before the single %s deletion delegation',
        async (_label, formatArguments) => {
            const cwd = tempRoot();
            const events: string[] = [];
            const report = decodeStorePruneReport({
                schema: 'erden.store-prune-report/v1',
                warning: STORE_PRUNE_REACQUISITION_WARNING,
                dryRun: false,
                registrations: { total: 0, retired: [] },
                objects: { total: 1, removed: ['a'.repeat(64)], logicalBytes: '12' },
                outcome: 'pruned',
            });
            const captured = captureRuntime(cwd, {
                ...captureRuntime(cwd).runtime.services,
                storeMaintenance: Object.freeze({
                    status: () => Effect.die('unexpected status'),
                    prune: () => {
                        events.push('service');
                        return Effect.succeed(report);
                    },
                }),
            });
            const runtime: CliRuntime = {
                ...captured.runtime,
                stderr: {
                    write: (text) => {
                        events.push('stderr');
                        captured.stderr.push(text);
                    },
                },
            };
            expect(await runCli(['store', 'prune', ...formatArguments], runtime)).toBe(CLI_EXIT.success);
            expect(ownLines(events)).toEqual(['stderr', 'service']);
            expect(ownLines(captured.stderr)).toEqual([`${STORE_PRUNE_REACQUISITION_WARNING}\n`]);
            expect(captured.stdout).toHaveLength(1);
            expect(captured.stdout[0]).toContain(STORE_PRUNE_REACQUISITION_WARNING);
        },
    );

    it('delegates add, remove, and update exactly once with strict grammar and canonical JSON', async () => {
        const cwd = tempRoot();
        const calls: Array<
            AddProjectDependencyOptions | RemoveProjectDependencyOptions | UpdateProjectDependenciesOptions
        > = [];
        const installation = decodeInstallProjectReport({
            schema: 'erden.install-report/v1',
            project: { canonicalIri: 'https://example.test/root', alias: '@example/root' },
            mode: { offline: false, frozenLockfile: false },
            lock: { status: 'existing', cleanup: 'clean', sha256: 'a'.repeat(64) },
            packages: { total: 0, reused: [], fetched: [], repaired: [] },
            materialization: { status: 'hit', cleanup: 'clean', strategies: { clone: 0, hardlink: 0, copy: 0 } },
            outcome: 'installed',
        });
        const addReport = decodeProjectDependenciesReport({
            schema: 'erden.dependency-change-report/v1',
            operation: 'add',
            project: installation.project,
            dependency: {
                identifier: 'https://user@example.test/layer',
                previousRange: '*',
                nextRange: '*',
                canonicalIri: 'https://user@example.test/layer',
            },
            state: {
                status: 'unchanged',
                manifestFormat: 'json',
                manifestSha256: 'b'.repeat(64),
                lockSha256: 'a'.repeat(64),
            },
            resolution: 'existing-lock',
            packageChanges: [],
            installation,
            warnings: [],
            outcome: 'installed',
        });
        const removeReport = decodeProjectDependenciesReport({
            ...addReport,
            operation: 'remove',
            dependency: { ...addReport.dependency, nextRange: null },
            state: { ...addReport.state, status: 'written' },
            resolution: 'pruned-exact',
            installation: { ...installation, lock: { ...installation.lock, status: 'written' } },
        });
        const updateReport = decodeProjectDependencyUpdateReport({
            schema: 'erden.dependency-update-report/v1',
            project: installation.project,
            strategy: 'targeted-frozen',
            target: { identifier: 'https://user@example.test/layer', canonicalIri: 'https://user@example.test/layer' },
            state: {
                status: 'unchanged',
                manifestFormat: 'json',
                manifestSha256: 'b'.repeat(64),
                lockSha256: 'a'.repeat(64),
            },
            packageChanges: [],
            installation,
            outcome: 'unchanged',
        });
        const services: CliServices = {
            ...captureRuntime(cwd).runtime.services,
            dependencies: Object.freeze({
                add: (options: AddProjectDependencyOptions) => {
                    calls.push(options);
                    return Effect.succeed(addReport);
                },
                remove: (options: RemoveProjectDependencyOptions) => {
                    calls.push(options);
                    return Effect.succeed(removeReport);
                },
                update: (options: UpdateProjectDependenciesOptions) => {
                    calls.push(options);
                    return Effect.succeed(updateReport);
                },
            }),
        };
        const add = captureRuntime(cwd, services);
        expect(
            await runCli(
                ['add', 'https://user@example.test/layer@*', '--config', 'erden.config.json', '--json'],
                add.runtime,
            ),
        ).toBe(CLI_EXIT.success);
        expect(JSON.parse(add.stdout[0] as string)).toMatchObject({ operation: 'add', outcome: 'installed' });
        const remove = captureRuntime(cwd, services);
        expect(await runCli(['remove', 'https://user@example.test/layer', '--json'], remove.runtime)).toBe(
            CLI_EXIT.success,
        );
        const update = captureRuntime(cwd, services);
        expect(
            await runCli(
                ['update', 'https://user@example.test/layer', '--config', 'erden.config.json', '--json'],
                update.runtime,
            ),
        ).toBe(CLI_EXIT.success);
        expect(JSON.parse(update.stdout[0] as string)).toMatchObject({
            strategy: 'targeted-frozen',
            outcome: 'unchanged',
        });
        expect(calls).toEqual([
            { identifier: 'https://user@example.test/layer', range: '*', manifestPath: join(cwd, 'erden.config.json') },
            { identifier: 'https://user@example.test/layer', from: cwd },
            { identifier: 'https://user@example.test/layer', manifestPath: join(cwd, 'erden.config.json') },
        ]);
    });

    it('names an alias the registry does not publish when add fails, with and without --json', async () => {
        const cwd = tempRoot();
        const registry = 'https://registry.example.test';
        const toolchain = Object.freeze({
            validator: Object.freeze({ version: '1.0.0', sha256: 'a'.repeat(64) }),
            reasoner: Object.freeze({ version: '1.0.0', sha256: 'b'.repeat(64) }),
        });
        const manifest = normalizeManifestV1({
            schemaVersion: 1,
            canonicalIri: 'https://example.test/project',
            alias: '@example/project',
            ownedIriPrefixes: ['https://example.test/project#'],
            registry,
            sources: { ontology: ['ontology.ttl'] },
        });
        writeFileSync(join(cwd, 'erden.config.json'), serializeManifestV1(manifest, 'json'), { mode: 0o644 });
        writeFileSync(join(cwd, 'erden.lock'), serializeLockfileBytes(makeEmptyLockfile(manifest, toolchain)), {
            mode: 0o644,
        });
        writeFileSync(join(cwd, 'ontology.ttl'), '<urn:root> <urn:p> <urn:o> .\n', { mode: 0o644 });
        const aliases: string[] = [];
        function unexpected(): Promise<never> {
            return Promise.reject(new Error('unexpected registry read'));
        }
        // The registry answers the alias lookup with 404, which the HTTP client reports as CLIENT_NOT_FOUND.
        const composition = makeCliDependencyRegistryComposition(
            {
                readCredential: () => null,
                resolveAlias: ({ alias }) => {
                    aliases.push(alias);
                    return Promise.reject(new RegistryClientError('CLIENT_NOT_FOUND'));
                },
                listReleases: unexpected,
                getExactRelease: unexpected,
                openArchive: unexpected,
                now: () => Date.now(),
            },
            { write: () => undefined },
        );
        const services: CliServices = {
            ...captureRuntime(cwd).runtime.services,
            dependencies: makeProjectDependenciesService(
                makeProjectDependencyStateService(makeNodeProjectDependencyStateFileSystemPort()),
                makeCurrentToolchainService(() => toolchain),
                makeDependencyResolverFromReleaseIndex(composition.releaseIndex),
                Object.freeze({ installCommitted: () => Effect.die('install must not run') }),
            ),
        };
        const expected = `Erden dependency change failed [PROJECT_DEPENDENCIES_RESOLUTION_FAILED]: The complete dependency graph could not be resolved: The registry ${registry} has no published ontology with the alias @erden/schema-org\n`;
        for (const format of [[], ['--json']]) {
            const captured = captureRuntime(cwd, services);
            expect(await runCli(['add', '@erden/schema-org@*', ...format], captured.runtime)).toBe(
                CLI_EXIT.operational,
            );
            expect(captured.stdout).toEqual([]);
            if (format.length === 0) {
                expect(ownLines(captured.stderr)).toEqual([expected]);
            } else {
                const document = errorDocument(captured.stderr);
                expect(document).toMatchObject({ code: 'PROJECT_DEPENDENCIES_RESOLUTION_FAILED', exitCode: 3 });
                expect(expected).toContain(document['message']);
            }
        }
        expect(aliases).toEqual(['@erden/schema-org', '@erden/schema-org']);
    });

    it('renders path commands as raw physical paths plus one LF', async () => {
        const cwd = tempRoot();
        const physicalPath = join(cwd, '.erden', 'layers', 'd'.repeat(64));
        const services: CliServices = {
            check: nodeCheckProjectService,
            init: nodeInitProjectService,
            doctor: nodeDoctorService,
            install: makeNodeInstallProjectService(unavailableDependencyRegistry),
            dependencies: nodeProjectDependenciesService,
            path: Object.freeze({
                path: () =>
                    Effect.succeed(
                        decodeProjectPathReport({
                            schema: 'erden.path-report/v1',
                            project: { canonicalIri: 'https://example.test/project', alias: '@example/project' },
                            layer: {
                                identifier: 'https://example.test/package',
                                canonicalIri: 'https://example.test/package',
                                version: '1.0.0',
                                archiveSha256: 'd'.repeat(64),
                                path: physicalPath,
                            },
                            outcome: 'resolved',
                        }),
                    ),
            }),
            pack: nodePackProjectService,
            storePath: Object.freeze({
                path: () =>
                    Effect.succeed(
                        decodeStorePathReport({
                            schema: 'erden.store-path-report/v1',
                            storeRoot: join(cwd, 'store'),
                            outcome: 'resolved',
                        }),
                    ),
            }),
            storeMaintenance: nodeStoreMaintenanceService,
        };
        const layer = captureRuntime(cwd, services);
        expect(await runCli(['path', 'https://example.test/package'], layer.runtime)).toBe(CLI_EXIT.success);
        expect(layer.stdout).toEqual([`${physicalPath}\n`]);
        expect(layer.stderr).toEqual([]);
        const store = captureRuntime(cwd, services);
        expect(
            await runCli(['store', 'path'], {
                ...store.runtime,
                cwd: () => {
                    throw new Error('must not read cwd');
                },
            }),
        ).toBe(CLI_EXIT.success);
        expect(store.stdout).toEqual([`${join(cwd, 'store')}\n`]);
        expect(store.stderr).toEqual([]);
    });

    it('uses exit 3 and stderr only for install unavailability with complete sorted issues', async () => {
        const cwd = tempRoot();
        const error = new InstallProjectUnavailableError({
            status: 'unavailable',
            packages: 3,
            missing: ['a'.repeat(64)],
            corrupt: ['b'.repeat(64)],
            busy: ['c'.repeat(64)],
        });
        const captured = captureRuntime(cwd, {
            check: nodeCheckProjectService,
            init: nodeInitProjectService,
            doctor: nodeDoctorService,
            install: Object.freeze({ install: () => Effect.fail(error) }),
            dependencies: nodeProjectDependenciesService,
            path: nodeProjectPathService,
            pack: nodePackProjectService,
            storePath: nodeStorePathService,
            storeMaintenance: nodeStoreMaintenanceService,
        });
        expect(await runCli(['install', '--offline'], captured.runtime)).toBe(CLI_EXIT.operational);
        expect(captured.stdout).toEqual([]);
        expect(ownLines(captured.stderr)).toHaveLength(1);
        expect(captured.stderr[0]).toContain(`- missing ${'a'.repeat(64)}`);
        expect(captured.stderr[0]).toContain(`- corrupt ${'b'.repeat(64)}`);
        expect(captured.stderr[0]).toContain(`- busy ${'c'.repeat(64)}`);
    });

    it.each(['install', 'path', 'pack', 'store'] as const)(
        'redacts unexpected %s service failures',
        async (command) => {
            const cwd = tempRoot();
            const secret = 'C:/private-service-secret';
            const captured = captureRuntime(cwd, {
                check: nodeCheckProjectService,
                init: nodeInitProjectService,
                doctor: nodeDoctorService,
                install: Object.freeze({ install: () => Effect.die(new Error(secret)) }),
                dependencies: nodeProjectDependenciesService,
                path: Object.freeze({ path: () => Effect.die(new Error(secret)) }),
                pack: Object.freeze({ pack: () => Effect.die(new Error(secret)) }),
                storePath: Object.freeze({ path: () => Effect.die(new Error(secret)) }),
                storeMaintenance: nodeStoreMaintenanceService,
            });
            const arguments_ =
                command === 'install'
                    ? ['install']
                    : command === 'path'
                      ? ['path', 'https://example.test/package']
                      : command === 'pack'
                        ? ['pack', '1.2.3']
                        : ['store', 'path'];
            expect(await runCli(arguments_, captured.runtime)).toBe(CLI_EXIT.operational);
            expect(captured.stdout).toEqual([]);
            expect(ownLines(captured.stderr)).toHaveLength(1);
            expect(captured.stderr[0]).not.toContain(secret);
            expect(captured.stderr[0]).not.toContain('Error:');
        },
    );
});
