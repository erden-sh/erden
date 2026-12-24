import { existsSync, readFileSync, readdirSync, writeFileSync } from 'node:fs';
import { createServer, type IncomingMessage } from 'node:http';
import { tmpdir } from 'node:os';
import { join } from 'node:path';

import { afterEach, describe, expect, it, vi } from 'vitest';

import { cleanupTestTempRoot, makeTestTempRoot } from '../../../scripts/lib/test-temp-root.mjs';
import { runBackgroundJob } from '../src/background.js';
import {
    cliUserAgent,
    cliVersion,
    describeInstallation,
    releaseChannel,
    stateDirectory,
    type Installation,
} from '../src/installation.js';
import { CLI_EXIT, nodeTelemetryRuntime, runCli, type CliRuntime } from '../src/main.js';
import { nodeCommandEntry, runSingleExecutable, type CommandEntry, type CommandTelemetry } from '../src/sea.js';
import {
    BACKGROUND_JOB_ARGUMENT,
    backgroundArguments,
    beginSession,
    interactiveRun,
    type BackgroundJob,
    type SessionDependencies,
} from '../src/session.js';
import {
    TELEMETRY_CHECK_PATHS,
    TELEMETRY_NOTICE,
    inCi,
    optOutSet,
    readTelemetryState,
    telemetryCommandName,
    telemetryOutcome,
    telemetryStatus,
    type TelemetryCheckPath,
} from '../src/telemetry.js';
import { compareVersions, readUpdateCheck, updateNotice, writeUpdateCheck } from '../src/updates.js';

const roots: string[] = [];
function tempRoot(): string {
    const root = makeTestTempRoot('erden-cli-telemetry-');
    roots.push(root);
    return root;
}

afterEach(() => {
    for (const root of roots.splice(0)) {
        cleanupTestTempRoot(root);
    }
});

// The workspace's vitest setup (scripts/lib/test-isolated-home.mjs) gives each test a temporary home, so anything that
// still reads this process's environment for the state directory (the CLI's own runtime, a session made without one)
// finds it, never this user's ~/.config/erden or %LOCALAPPDATA%\Erden.
it("keeps every state directory of this file out of this user's home", () => {
    const directory = stateDirectory(process.env, process.platform);
    expect(directory?.startsWith(join(tmpdir(), 'erden-test-home-'))).toBe(true);
});

const SCRIPT_INSTALL: Installation = { method: 'script', root: '/home/alice/.local/share/erden/0.1.0' };

interface SessionRun {
    readonly stderr: string;
    readonly jobs: BackgroundJob[];
}

function session(
    directory: string | undefined,
    overrides: Partial<SessionDependencies> = {},
    arguments_: string[] = ['check', '/home/alice/secret-project', '--offline'],
    exitCode: number | undefined = 1,
    checkPath?: TelemetryCheckPath,
): SessionRun {
    let stderr = '';
    const jobs: BackgroundJob[] = [];
    const dependencies: SessionDependencies = {
        environment: {},
        platform: 'linux',
        arch: 'x64',
        version: '0.1.0',
        userAgent: cliUserAgent('0.1.0', 'linux', 'x64'),
        installation: SCRIPT_INSTALL,
        stateDirectory: directory,
        stdoutIsTty: true,
        stderrIsTty: true,
        stderr: (text) => {
            stderr += text;
        },
        now: () => Date.parse('2026-11-19T12:00:00Z'),
        spawnBackground: (job) => jobs.push(job),
        ...overrides,
    };
    beginSession(arguments_, dependencies).finish(exitCode, 1234.4, checkPath);
    return { stderr, jobs };
}

describe('telemetry settings', () => {
    it('treats every opt-out value but empty, 0, false, no and off as set', () => {
        for (const value of ['1', 'true', 'TRUE', 'yes', 'anything']) {
            expect(optOutSet(value)).toBe(true);
        }
        for (const value of [undefined, '', '0', 'false', 'No', ' off ']) {
            expect(optOutSet(value)).toBe(false);
        }
        expect(inCi({ CI: 'true' })).toBe(true);
        expect(inCi({ GITHUB_ACTIONS: 'true' })).toBe(true);
        expect(inCi({ CI: 'false' })).toBe(false);
        expect(inCi({})).toBe(false);
    });

    it('lets DO_NOT_TRACK, ERDEN_TELEMETRY_DISABLED, CI and the setting turn telemetry off, in that order', () => {
        const state = { schema: 'erden.telemetry/v1', enabled: false, installId: 'x', noticeShown: true } as const;
        expect(
            telemetryStatus({ DO_NOT_TRACK: '1', ERDEN_TELEMETRY_DISABLED: '1' }, null, SCRIPT_INSTALL, true),
        ).toEqual({ enabled: false, reason: 'DO_NOT_TRACK' });
        expect(telemetryStatus({ ERDEN_TELEMETRY_DISABLED: 'true' }, null, SCRIPT_INSTALL, true).reason).toBe(
            'ERDEN_TELEMETRY_DISABLED',
        );
        expect(telemetryStatus({ CI: '1' }, null, SCRIPT_INSTALL, true).reason).toBe('ci');
        expect(telemetryStatus({}, state, SCRIPT_INSTALL, true).reason).toBe('disabled');
        expect(telemetryStatus({}, null, { method: 'source' }, true).reason).toBe('source-build');
        expect(telemetryStatus({}, null, SCRIPT_INSTALL, false).reason).toBe('no-state-directory');
        expect(telemetryStatus({}, null, SCRIPT_INSTALL, true)).toEqual({ enabled: true, reason: 'enabled' });
    });

    it('names commands only from the fixed list, never from what was typed', () => {
        expect(telemetryCommandName(['check', '/home/alice/project'])).toBe('check');
        expect(telemetryCommandName(['store', 'status', '--json'])).toBe('store status');
        expect(telemetryCommandName(['store', 'my-secret'])).toBe('store');
        expect(telemetryCommandName(['https://example.com/ontology'])).toBe('unknown');
        expect(telemetryCommandName(['store path'])).toBe('unknown');
        expect(telemetryCommandName(['--version'])).toBe('version');
        expect(telemetryCommandName([])).toBe('help');
        expect(telemetryCommandName(['telemetry', 'disable'])).toBe('telemetry');
        expect([0, 1, 2, 3, 70, undefined].map(telemetryOutcome)).toEqual([
            'success',
            'failure',
            'usage-error',
            'operational-error',
            'crash',
            'crash',
        ]);
    });
});

describe('the session around a command', () => {
    function queued(directory: string): unknown[] {
        const path = join(directory, 'telemetry-queue.jsonl');
        return existsSync(path)
            ? readFileSync(path, 'utf8')
                  .split('\n')
                  .filter(Boolean)
                  .map((line) => JSON.parse(line) as unknown)
            : [];
    }

    it('shows the notice once with nothing sent or checked that run, then queues only the documented fields', () => {
        const directory = tempRoot();
        const first = session(directory);
        expect(first).toEqual({ stderr: TELEMETRY_NOTICE, jobs: [] });
        expect(queued(directory)).toEqual([]);
        expect(existsSync(join(directory, 'update-check.json'))).toBe(false);
        const state = readTelemetryState(join(directory, 'telemetry.json'));
        expect(state).toMatchObject({ enabled: true, noticeShown: true });

        const second = session(directory);
        expect(second.stderr).toBe('');
        expect(queued(directory)).toEqual([
            {
                schema: 'erden.telemetry-event/v1',
                installId: state?.installId,
                version: '0.1.0',
                channel: 'stable',
                os: 'linux',
                arch: 'x64',
                command: 'check',
                outcome: 'failure',
                durationMs: 1234,
            },
        ]);
        expect(second.jobs).toEqual([
            {
                schema: 'erden.background-job/v2',
                userAgent: 'erden/0.1.0 (linux; x64)',
                events: {
                    url: 'https://telemetry.erden.sh/v1/events',
                    path: join(directory, 'telemetry-queue.jsonl'),
                },
                // Telemetry is on, so the check names this CLI, which the release Worker counts.
                updateCheck: {
                    url: 'https://erden.sh/updates/stable/linux/x64/0.1.0',
                    path: join(directory, 'update-check.json'),
                    channel: 'stable',
                },
            },
        ]);
        expect(readFileSync(join(directory, 'telemetry-queue.jsonl'), 'utf8')).not.toContain('secret-project');
    });

    it('adds the check path last, only to a check event, and leaves an event without one as before', () => {
        const directory = tempRoot();
        session(directory);
        session(directory, {}, ['check', '--json'], 0, 'native');
        session(directory, {}, ['check'], 1, 'legacy');
        session(directory, {}, ['check-native', '--json'], 0, 'native');
        session(directory, {}, ['query', 'x'], 0, 'legacy');
        session(directory, {}, ['check'], 2);
        const lines = readFileSync(join(directory, 'telemetry-queue.jsonl'), 'utf8').split('\n').filter(Boolean);
        const events = lines.map((line) => JSON.parse(line) as Record<string, unknown>);
        expect(events.map((event) => [event.command, event.checkPath])).toEqual([
            ['check', 'native'],
            ['check', 'legacy'],
            ['unknown', undefined],
            ['query', undefined],
            ['check', undefined],
        ]);
        // The native front (native-cli/src/session.rs) writes the same line: checkPath after durationMs.
        expect(lines[0]).toMatch(/,"durationMs":1234,"checkPath":"native"\}$/u);
        expect(Object.keys(events[4] ?? {})).not.toContain('checkPath');
        expect([...TELEMETRY_CHECK_PATHS]).toEqual(['native', 'legacy']);
    });

    it('on --json runs before the notice, prints nothing, keeps nothing and sends or checks nothing', () => {
        const directory = tempRoot();
        const json = ['store', 'status', '--json'];
        for (let run = 0; run < 2; run += 1) {
            // On a terminal, so the update check would run if the notice's rule did not stop it.
            expect(session(directory, {}, json)).toEqual({ stderr: '', jobs: [] });
        }
        expect(readdirSync(directory)).toEqual([]);
        // A run without --json shows the notice and still sends nothing; a --json run after it is counted.
        expect(session(directory, {}, ['store', 'status'])).toEqual({ stderr: TELEMETRY_NOTICE, jobs: [] });
        const after = session(directory, {}, json);
        expect(after.stderr).toBe('');
        expect(after.jobs.map((job) => [job.events?.url, job.updateCheck?.url])).toEqual([
            ['https://telemetry.erden.sh/v1/events', 'https://erden.sh/updates/stable/linux/x64/0.1.0'],
        ]);
        expect(queued(directory)).toMatchObject([{ command: 'store status' }]);
        // The opt-outs apply to --json runs as to any other: telemetry off still checks at the uncounted address.
        const switchedOff = tempRoot();
        expect(
            session(switchedOff, { environment: { ERDEN_TELEMETRY_DISABLED: '1' } }, json).jobs.map((job) => [
                job.events,
                job.updateCheck?.url,
            ]),
        ).toEqual([[undefined, 'https://erden.sh/updates/stable']]);
        for (const environment of [{ DO_NOT_TRACK: '1' }, { CI: 'true' }]) {
            const quiet = tempRoot();
            expect(session(quiet, { environment }, json)).toEqual({ stderr: '', jobs: [] });
            expect(readdirSync(quiet)).toEqual([]);
        }
    });

    it('starts at most one sender a second for events, queueing the rest', () => {
        const directory = tempRoot();
        // On a terminal, where telemetry runs, with the update check turned off.
        const quiet = { environment: { ERDEN_NO_UPDATE_NOTIFIER: '1' } };
        session(directory, quiet);
        function at(time: string) {
            return { ...quiet, now: () => Date.parse(time) };
        }
        expect(session(directory, at('2026-11-19T12:00:00.000Z')).jobs).toHaveLength(1);
        expect(session(directory, at('2026-11-19T12:00:00.500Z')).jobs).toEqual([]);
        expect(session(directory, at('2026-11-19T12:00:01.200Z')).jobs).toHaveLength(1);
        expect(queued(directory)).toHaveLength(3);
    });

    it('queues nothing when an opt-out applies, and checks updates only at the address that is not counted', () => {
        for (const environment of [{ ERDEN_TELEMETRY_DISABLED: '1' }, { ERDEN_TELEMETRY_DISABLED: 'yes' }]) {
            const directory = tempRoot();
            const run = session(directory, { environment });
            expect(run.stderr).toBe('');
            expect(run.jobs.map((job) => [job.events, job.updateCheck?.url])).toEqual([
                [undefined, 'https://erden.sh/updates/stable'],
            ]);
            expect(existsSync(join(directory, 'telemetry.json'))).toBe(false);
            expect(queued(directory)).toEqual([]);
        }
        const disabledByCommand = tempRoot();
        session(disabledByCommand);
        writeFileSync(
            join(disabledByCommand, 'telemetry.json'),
            JSON.stringify({ ...readTelemetryState(join(disabledByCommand, 'telemetry.json')), enabled: false }),
        );
        expect(session(disabledByCommand).jobs.map((job) => [job.events, job.updateCheck?.url])).toEqual([
            [undefined, 'https://erden.sh/updates/stable'],
        ]);
        for (const environment of [{ DO_NOT_TRACK: '1' }, { CI: 'true' }]) {
            const directory = tempRoot();
            expect(session(directory, { environment })).toEqual({ stderr: '', jobs: [] });
            expect(existsSync(join(directory, 'telemetry.json'))).toBe(false);
        }
        const source = tempRoot();
        expect(session(source, { installation: { method: 'source' } })).toEqual({ stderr: '', jobs: [] });
        expect(existsSync(join(source, 'telemetry.json'))).toBe(false);
    });

    it('sends no event for erden telemetry itself, and prints instead of sending under ERDEN_TELEMETRY_DEBUG', () => {
        const directory = tempRoot();
        session(directory);
        const quiet = { ERDEN_NO_UPDATE_NOTIFIER: '1' };
        expect(session(directory, { environment: quiet }, ['telemetry', 'status']).jobs).toEqual([]);
        const debug = session(directory, { environment: { ...quiet, ERDEN_TELEMETRY_DEBUG: '1' } });
        expect(debug.stderr).toContain('Erden telemetry (debug, not sent): {"schema":"erden.telemetry-event/v1"');
        expect(debug.jobs).toEqual([]);
        expect(queued(directory)).toEqual([]);
    });

    it('accepts only https or local http for the testing origins', () => {
        const directory = tempRoot();
        session(directory);
        let second = 0;
        function origins(environment: Record<string, string>) {
            second += 2000;
            const now = Date.parse('2026-11-25T00:00:00Z') + second;
            return session(directory, { environment, now: () => now }).jobs.map((job) => [
                job.events?.url,
                job.updateCheck?.url,
            ]);
        }
        expect(
            origins({
                ERDEN_TELEMETRY_ORIGIN: 'http://127.0.0.1:8788',
                ERDEN_RELEASES_ORIGIN: 'http://localhost:8789',
            }),
        ).toEqual([['http://127.0.0.1:8788/v1/events', 'http://localhost:8789/updates/stable/linux/x64/0.1.0']]);
        expect(
            origins({ ERDEN_TELEMETRY_ORIGIN: 'http://telemetry.example', ERDEN_RELEASES_ORIGIN: 'ftp://x.example' }),
        ).toEqual([['https://telemetry.erden.sh/v1/events', undefined]]);
    });

    it('checks for updates at most once a day and prints one line from the stored check', () => {
        const directory = tempRoot();
        const disabled = { stdoutIsTty: true, environment: { ERDEN_TELEMETRY_DISABLED: '1' } };
        const first = session(directory, disabled);
        expect(first.jobs).toEqual([
            {
                schema: 'erden.background-job/v2',
                userAgent: 'erden/0.1.0 (linux; x64)',
                updateCheck: {
                    url: 'https://erden.sh/updates/stable',
                    path: join(directory, 'update-check.json'),
                    channel: 'stable',
                },
            },
        ]);
        // The pending check is stored first, so the next run does not start another.
        expect(session(directory, disabled).jobs).toEqual([]);
        const path = join(directory, 'update-check.json');
        writeUpdateCheck(path, {
            schema: 'erden.update-check/v1',
            checkedAt: Date.parse('2026-11-19T11:00:00Z'),
            channel: 'stable',
            latest: '0.2.0',
        });
        const noticed = session(directory, disabled);
        expect(noticed.stderr).toBe(
            'Erden 0.2.0 is available (you have 0.1.0). Update: erden upgrade. Hide this: ERDEN_NO_UPDATE_NOTIFIER=1\n',
        );
        expect(noticed.jobs).toEqual([]);
        const later = session(directory, { ...disabled, now: () => Date.parse('2026-11-20T11:30:00Z') });
        expect(later.jobs).toHaveLength(1);
        for (const overrides of [
            { stdoutIsTty: false },
            { stderrIsTty: false },
            { environment: { ERDEN_TELEMETRY_DISABLED: '1', ERDEN_NO_UPDATE_NOTIFIER: '1' } },
            { environment: { ERDEN_TELEMETRY_DISABLED: '1', NO_UPDATE_NOTIFIER: '1' } },
            { environment: { DO_NOT_TRACK: '1' } },
            { environment: { CI: '1' } },
        ]) {
            expect(session(directory, { ...disabled, ...overrides })).toEqual({ stderr: '', jobs: [] });
        }
        expect(session(directory, disabled, ['upgrade'])).toEqual({ stderr: '', jobs: [] });
    });

    it('never fails a command when its state cannot be written', () => {
        const directory = tempRoot();
        writeFileSync(join(directory, 'blocker'), '');
        expect(() => session(join(directory, 'blocker', 'erden'))).not.toThrow();
    });
});

describe('update notices', () => {
    it('compares versions with a release above its own release candidates', () => {
        expect(compareVersions('0.2.0', '0.2.0-rc.3')).toBeGreaterThan(0);
        expect(compareVersions('0.2.0-rc.10', '0.2.0-rc.9')).toBeGreaterThan(0);
        expect(compareVersions('0.1.0', '0.1.0')).toBe(0);
        const check = {
            schema: 'erden.update-check/v1',
            checkedAt: 0,
            channel: 'canary',
            latest: '0.2.0-rc.2',
        } as const;
        expect(updateNotice(check, '0.2.0-rc.1', 'canary', 'homebrew')).toContain('brew upgrade erden');
        expect(updateNotice(check, '0.2.0-rc.1', 'stable', 'script')).toBeNull();
        expect(updateNotice(check, '0.2.0-rc.2', 'canary', 'script')).toBeNull();
        expect(releaseChannel('0.2.0-rc.1')).toBe('canary');
        expect(releaseChannel('0.2.0')).toBe('stable');
    });
});

describe('installation', () => {
    it('tells install-script, Homebrew, Scoop, hand-unpacked and source installs apart', () => {
        function probe(platform: NodeJS.Platform, root: string, environment: Record<string, string> = {}) {
            const sep = platform === 'win32' ? '\\' : '/';
            return describeInstallation({
                modulePath: [root, 'lib', 'dist', 'installation.js'].join(sep),
                execPath: [root, 'node', platform === 'win32' ? 'node.exe' : 'node'].join(sep),
                platform,
                environment,
                version: '0.1.0',
            }).method;
        }
        expect(probe('linux', '/home/alice/.local/share/erden/0.1.0', { HOME: '/home/alice' })).toBe('script');
        expect(probe('darwin', '/Users/alice/.local/share/erden/0.1.0', { HOME: '/Users/alice' })).toBe('script');
        expect(
            probe('win32', 'C:\\Users\\alice\\AppData\\Local\\Programs\\Erden\\0.1.0', {
                LOCALAPPDATA: 'C:\\Users\\alice\\AppData\\Local',
            }),
        ).toBe('script');
        expect(probe('darwin', '/opt/homebrew/Cellar/erden/0.1.0/libexec', { HOME: '/Users/alice' })).toBe('homebrew');
        expect(probe('linux', '/home/linuxbrew/.linuxbrew/Cellar/erden/0.1.0', { HOME: '/home/alice' })).toBe(
            'homebrew',
        );
        expect(probe('win32', 'C:\\Users\\alice\\scoop\\apps\\erden\\0.1.0', { LOCALAPPDATA: 'C:\\x' })).toBe('scoop');
        expect(probe('linux', '/opt/erden-0.1.0', { HOME: '/home/alice' })).toBe('archive');
        expect(probe('linux', '/home/alice/.local/share/erden/0.0.9', { HOME: '/home/alice' })).toBe('archive');
        expect(
            describeInstallation({
                modulePath: '/src/erden/apps/cli/dist/installation.js',
                execPath: '/usr/bin/node',
                platform: 'linux',
                environment: { HOME: '/home/alice' },
                version: '0.1.0',
            }).method,
        ).toBe('source');
        // The single executable (bin/erden) of a release archive, and Node.js running anything else.
        function sea(platform: NodeJS.Platform, root: string, executable: string, environment: Record<string, string>) {
            const sep = platform === 'win32' ? '\\' : '/';
            return describeInstallation({
                modulePath: [root, 'lib', 'dist', 'installation.js'].join(sep),
                execPath: [root, 'bin', executable].join(sep),
                sea: true,
                platform,
                environment,
                version: '0.1.0',
            }).method;
        }
        expect(sea('linux', '/home/alice/.local/share/erden/0.1.0', 'erden', { HOME: '/home/alice' })).toBe('script');
        expect(
            sea('win32', 'C:\\Users\\alice\\AppData\\Local\\Programs\\Erden\\0.1.0', 'erden.exe', {
                LOCALAPPDATA: 'C:\\Users\\alice\\AppData\\Local',
            }),
        ).toBe('script');
        expect(sea('darwin', '/opt/homebrew/Cellar/erden/0.1.0/libexec', 'erden', {})).toBe('homebrew');
        expect(sea('linux', '/opt/erden-0.1.0', 'node', { HOME: '/home/alice' })).toBe('source');
        // On Unix the single executable at lib/erden-node, with the native front at bin/erden beside it.
        function front(
            platform: NodeJS.Platform,
            root: string,
            environment: Record<string, string>,
            files: ReadonlyArray<string> = [`${root}/bin/erden`],
        ) {
            const sep = platform === 'win32' ? '\\' : '/';
            return describeInstallation({
                modulePath: [root, 'lib', 'dist', 'installation.js'].join(sep),
                execPath: [root, 'lib', platform === 'win32' ? 'erden-node.exe' : 'erden-node'].join(sep),
                sea: true,
                isFile: (path) => files.includes(path),
                platform,
                environment,
                version: '0.1.0',
            });
        }
        expect(front('linux', '/home/alice/.local/share/erden/0.1.0', { HOME: '/home/alice' })).toEqual({
            method: 'script',
            root: '/home/alice/.local/share/erden/0.1.0',
        });
        expect(front('darwin', '/opt/homebrew/Cellar/erden/0.1.0/libexec', {}).method).toBe('homebrew');
        expect(front('linux', '/opt/erden-0.1.0', { HOME: '/home/alice' }).method).toBe('archive');
        expect(
            front(
                'linux',
                '/work/project/node_modules/.pnpm/@erden-sh+cli-linux-x64@0.1.0/node_modules/@erden-sh/cli-linux-x64',
                { HOME: '/home/alice' },
            ).method,
        ).toBe('archive');
        // Without the front beside it, or without a way to look, lib/erden-node is not a release's.
        expect(front('linux', '/opt/erden-0.1.0', { HOME: '/home/alice' }, []).method).toBe('source');
        expect(
            describeInstallation({
                modulePath: '/opt/erden-0.1.0/lib/dist/installation.js',
                execPath: '/opt/erden-0.1.0/lib/erden-node',
                sea: true,
                platform: 'linux',
                environment: { HOME: '/home/alice' },
                version: '0.1.0',
            }).method,
        ).toBe('source');
        // A Node.js that is not a single executable at lib/erden-node is not one either.
        expect(
            describeInstallation({
                modulePath: '/opt/erden-0.1.0/lib/dist/installation.js',
                execPath: '/opt/erden-0.1.0/lib/erden-node',
                isFile: () => true,
                platform: 'linux',
                environment: { HOME: '/home/alice' },
                version: '0.1.0',
            }).method,
        ).toBe('source');
        // Windows keeps its single executable at bin\erden.exe: lib\erden-node.exe is not a release's.
        expect(
            front('win32', 'C:\\Users\\alice\\scoop\\apps\\erden\\0.1.0', {}, [
                'C:\\Users\\alice\\scoop\\apps\\erden\\0.1.0\\bin\\erden.exe',
            ]).method,
        ).toBe('source');
        // The single executable at bin/erden still classifies when a front-less archive has a lib/erden-node file.
        expect(
            describeInstallation({
                modulePath: '/opt/erden-0.1.0/lib/dist/installation.js',
                execPath: '/opt/erden-0.1.0/bin/erden',
                sea: true,
                isFile: () => true,
                platform: 'linux',
                environment: { HOME: '/home/alice' },
                version: '0.1.0',
            }).method,
        ).toBe('archive');
        expect(stateDirectory({ HOME: '/home/alice' }, 'linux')).toBe('/home/alice/.config/erden');
        expect(stateDirectory({ HOME: '/home/alice', XDG_CONFIG_HOME: '/x' }, 'linux')).toBe('/x/erden');
        expect(stateDirectory({ LOCALAPPDATA: 'C:\\L' }, 'win32')).toBe('C:\\L\\Erden');
        expect(stateDirectory({ HOME: 'relative' }, 'linux')).toBeUndefined();
        expect(cliUserAgent('0.1.0', 'win32', 'x64')).toBe('erden/0.1.0 (win32; x64)');
    });
});

describe('the background job of the single executable', () => {
    it('starts the executable in its background mode, and only a single executable runs that mode', async () => {
        const job: BackgroundJob = { schema: 'erden.background-job/v2', userAgent: 'erden/0.1.0 (linux; x64)' };
        const encoded = Buffer.from(JSON.stringify(job), 'utf8').toString('base64url');
        expect(backgroundArguments(job, true, '/x/background.js')).toEqual([BACKGROUND_JOB_ARGUMENT, encoded]);
        expect(backgroundArguments(job, false, '/x/background.js')).toEqual(['/x/background.js', encoded]);
        const before = process.exitCode;
        try {
            await runSingleExecutable([BACKGROUND_JOB_ARGUMENT, encoded], true);
            expect(process.exitCode).toBe(before);
        } finally {
            process.exitCode = before;
        }
    });
});

describe('erden telemetry', () => {
    function runtime(directory: string | undefined, environment: Record<string, string> = {}, terminal?: boolean) {
        let stdout = '';
        let stderr = '';
        const value = {
            cwd: () => '/',
            stdout: { write: (text: string) => (stdout += text) },
            stderr: { write: (text: string) => (stderr += text) },
            services: {} as CliRuntime['services'],
            telemetry: { environment, installation: SCRIPT_INSTALL, stateDirectory: directory, terminal },
        } as CliRuntime;
        return { value, output: () => ({ stdout, stderr }) };
    }

    it('shows, disables and enables the setting, keeping the install ID', async () => {
        const directory = tempRoot();
        const status = runtime(directory);
        expect(await runCli(['telemetry', 'status'], status.value)).toBe(CLI_EXIT.success);
        expect(status.output().stdout).toContain('Erden telemetry is enabled\n');
        const disable = runtime(directory);
        expect(await runCli(['telemetry', 'disable'], disable.value)).toBe(CLI_EXIT.success);
        expect(disable.output().stdout).toContain('Erden telemetry is disabled (erden telemetry disable)');
        const id = readTelemetryState(join(directory, 'telemetry.json'))?.installId;
        expect(id).toMatch(/^[0-9a-f-]{36}$/u);
        const enable = runtime(directory, { DO_NOT_TRACK: '1' });
        expect(await runCli(['telemetry', 'enable'], enable.value)).toBe(CLI_EXIT.success);
        expect(enable.output().stdout).toContain('disabled (DO_NOT_TRACK is set)');
        expect(enable.output().stdout).toContain('nothing is sent while the reason above applies');
        expect(readTelemetryState(join(directory, 'telemetry.json'))).toMatchObject({ enabled: true, installId: id });
        const usage = runtime(directory);
        expect(await runCli(['telemetry', 'off'], usage.value)).toBe(CLI_EXIT.usage);
        const homeless = runtime(undefined);
        expect(await runCli(['telemetry', 'disable'], homeless.value)).toBe(CLI_EXIT.operational);
    });

    it('takes a redirected stream, whose isTTY Node leaves undefined, as off a terminal', async () => {
        const terminal = { isTTY: true };
        const redirected = {};
        for (const [streams, expected] of [
            [{ stdout: redirected, stderr: terminal }, false],
            [{ stdout: terminal, stderr: redirected }, false],
            [{ stdout: redirected, stderr: redirected }, false],
            [{ stdout: { isTTY: false }, stderr: terminal }, false],
            [{ stdout: terminal, stderr: terminal }, true],
        ] as const) {
            expect(nodeTelemetryRuntime(streams).terminal).toBe(expected);
        }
        for (const command of ['status', 'enable'] as const) {
            const directory = tempRoot();
            const { terminal: computed } = nodeTelemetryRuntime({ stdout: redirected, stderr: redirected });
            const run = runtime(directory, {}, computed);
            expect(await runCli(['telemetry', command], run.value)).toBe(CLI_EXIT.success);
            expect(run.output().stdout).toContain('Erden telemetry is enabled\n');
            expect(run.output().stdout).toContain('This run is not on a terminal, so it sends nothing');
        }
    });

    it('says that a run off a terminal sends nothing, and only when telemetry is otherwise on', async () => {
        const directory = tempRoot();
        const piped = runtime(directory, {}, false);
        expect(await runCli(['telemetry', 'status'], piped.value)).toBe(CLI_EXIT.success);
        expect(piped.output().stdout).toContain('Erden telemetry is enabled\n');
        expect(piped.output().stdout).toContain('This run is not on a terminal, so it sends nothing');
        const watched = runtime(directory, {}, true);
        expect(await runCli(['telemetry', 'status'], watched.value)).toBe(CLI_EXIT.success);
        expect(watched.output().stdout).not.toContain('not on a terminal');
        const optedOut = runtime(directory, { DO_NOT_TRACK: '1' }, false);
        expect(await runCli(['telemetry', 'status'], optedOut.value)).toBe(CLI_EXIT.success);
        expect(optedOut.output().stdout).toContain('disabled (DO_NOT_TRACK is set)');
        expect(optedOut.output().stdout).not.toContain('not on a terminal');
    });
});

describe('the background process', () => {
    it('posts the queued events, empties the queue and stores the update check, with only the CLI User-Agent', async () => {
        const directory = tempRoot();
        const requests: Array<{ url: string; headers: IncomingMessage['headers']; body: string }> = [];
        const server = createServer((request, response) => {
            let body = '';
            request.on('data', (chunk: Buffer) => (body += chunk.toString('utf8')));
            request.on('end', () => {
                requests.push({ url: request.url ?? '', headers: request.headers, body });
                if (request.url?.startsWith('/updates/')) {
                    response.writeHead(200, { 'content-type': 'application/json' });
                    response.end(JSON.stringify({ schema: 'erden.cli-release/v1', version: '0.3.0', tag: 'v0.3.0' }));
                } else {
                    response.writeHead(204);
                    response.end();
                }
            });
        });
        await new Promise<void>((resolve) => server.listen(0, '127.0.0.1', resolve));
        const address = server.address();
        const origin = `http://127.0.0.1:${String(typeof address === 'object' && address !== null ? address.port : 0)}`;
        try {
            const path = join(directory, 'update-check.json');
            const queue = join(directory, 'telemetry-queue.jsonl');
            const event = {
                schema: 'erden.telemetry-event/v1',
                installId: '3b241101-e2bb-4255-8caf-4136c566a962',
                version: '0.1.0',
                channel: 'stable',
                os: 'linux',
                arch: 'x64',
                command: 'check',
                outcome: 'success',
                durationMs: 5,
            };
            writeFileSync(queue, `${JSON.stringify(event)}\n${JSON.stringify({ ...event, command: 'pack' })}\n`);
            const job: BackgroundJob = {
                schema: 'erden.background-job/v2',
                userAgent: 'erden/0.1.0 (linux; x64)',
                events: { url: `${origin}/v1/events`, path: queue },
                updateCheck: { url: `${origin}/updates/stable/linux/x64/0.1.0`, path, channel: 'stable' },
            };
            await runBackgroundJob(Buffer.from(JSON.stringify(job)).toString('base64url'));
            expect(readUpdateCheck(path)).toMatchObject({ channel: 'stable', latest: '0.3.0' });
            expect(requests.map((request) => request.url).sort()).toEqual([
                '/updates/stable/linux/x64/0.1.0',
                '/v1/events',
                '/v1/events',
            ]);
            expect(readdirSync(directory).sort()).toEqual(['update-check.json']);
            for (const request of requests) {
                expect(request.headers['user-agent']).toBe('erden/0.1.0 (linux; x64)');
                expect(request.headers.cookie).toBeUndefined();
                expect(request.headers.authorization).toBeUndefined();
            }
            expect(
                requests
                    .filter((request) => request.url === '/v1/events')
                    .map((request) => JSON.parse(request.body) as unknown),
            ).toEqual([event, { ...event, command: 'pack' }]);
            expect(readFileSync(path, 'utf8')).not.toContain('installId');
        } finally {
            await new Promise<void>((resolve) => {
                server.close(() => {
                    resolve();
                });
            });
        }
    });
});

/** On a terminal the update check runs too; the cases about events turn it off. */
const NO_UPDATES = { ERDEN_NO_UPDATE_NOTIFIER: '1' };

describe('the command of the single executable', () => {
    const ARCHIVE: Installation = { method: 'archive', root: '/opt/erden' };
    const EVENT_FREE_ENVIRONMENTS: ReadonlyArray<Record<string, string>> = [
        { DO_NOT_TRACK: '1' },
        { ERDEN_TELEMETRY_DISABLED: '1' },
        { CI: 'true' },
        { GITHUB_ACTIONS: 'true' },
        { JENKINS_URL: 'https://jenkins.example' },
        { BUILD_NUMBER: '42' },
    ];

    interface ExecutableRun {
        readonly stdout: string;
        readonly stderr: string;
        readonly jobs: BackgroundJob[];
        readonly exitCode: number | string | null | undefined;
    }

    /**
     * Runs the single executable's entry with this process's real session wiring (its stdout and stderr included), the
     * session's environment, state directory, installation and terminals replaced, and background jobs recorded.
     */
    async function executable(
        argv: string[],
        overrides: Partial<SessionDependencies>,
        run?: CommandEntry['run'],
    ): Promise<ExecutableRun> {
        let stdout = '';
        let stderr = '';
        const jobs: BackgroundJob[] = [];
        const entry = nodeCommandEntry({
            environment: {},
            stateDirectory: tempRoot(),
            installation: ARCHIVE,
            // On a terminal, where telemetry runs; the cases that test the update notice turn it on.
            stdoutIsTty: true,
            stderrIsTty: true,
            spawnBackground: (job) => jobs.push(job),
            ...overrides,
        });
        const before = process.exitCode;
        const out = vi.spyOn(process.stdout, 'write').mockImplementation((chunk: string | Uint8Array) => {
            stdout += String(chunk);
            return true;
        });
        const err = vi.spyOn(process.stderr, 'write').mockImplementation((chunk: string | Uint8Array) => {
            stderr += String(chunk);
            return true;
        });
        let exitCode: ExecutableRun['exitCode'];
        try {
            await runSingleExecutable(argv, true, run === undefined ? entry : { ...entry, run });
            exitCode = process.exitCode;
        } finally {
            out.mockRestore();
            err.mockRestore();
            process.exitCode = before;
        }
        return { stdout, stderr, jobs, exitCode };
    }

    function printsJson(): CommandEntry['run'] {
        return () => {
            process.stdout.write('{"schema":"example/v1"}\n');
            return Promise.resolve(CLI_EXIT.success);
        };
    }

    /** Every file in the directory and its bytes. */
    function snapshot(directory: string): Record<string, string> {
        return Object.fromEntries(
            readdirSync(directory)
                .sort()
                .map((name) => [name, readFileSync(join(directory, name), 'utf8')]),
        );
    }

    function queuedEvents(directory: string): Array<Record<string, unknown>> {
        const path = join(directory, 'telemetry-queue.jsonl');
        return existsSync(path)
            ? readFileSync(path, 'utf8')
                  .split('\n')
                  .filter(Boolean)
                  .map((line) => JSON.parse(line) as Record<string, unknown>)
            : [];
    }

    it('puts the check path the command reports into its check event', async () => {
        const directory = tempRoot();
        async function reportsNative(_arguments: ReadonlyArray<string>, telemetry?: CommandTelemetry): Promise<number> {
            telemetry?.recordCheckPath('native');
            return await printsJson()([]);
        }
        await executable(['check'], { stateDirectory: directory }, reportsNative);
        await executable(['check', '--json'], { stateDirectory: directory }, reportsNative);
        await executable(['check', '--json'], { stateDirectory: directory }, printsJson());
        expect(queuedEvents(directory).map((event) => event.checkPath)).toEqual(['native', undefined]);
    });

    it('prints the notice once on stderr and sends nothing that run, then queues an event and starts the job', async () => {
        const directory = tempRoot();
        const version = cliVersion();
        // A --json run before the notice: no notice, no file, nothing sent.
        const quiet = await executable(
            ['check', '--json'],
            { stateDirectory: directory, environment: NO_UPDATES },
            printsJson(),
        );
        expect(quiet).toEqual({
            stdout: '{"schema":"example/v1"}\n',
            stderr: '',
            jobs: [],
            exitCode: CLI_EXIT.success,
        });
        expect(readdirSync(directory)).toEqual([]);
        const first = await executable(['check'], { stateDirectory: directory, environment: NO_UPDATES }, printsJson());
        expect(first).toEqual({
            stdout: '{"schema":"example/v1"}\n',
            stderr: TELEMETRY_NOTICE,
            jobs: [],
            exitCode: CLI_EXIT.success,
        });
        const state = readTelemetryState(join(directory, 'telemetry.json'));
        expect(state).toMatchObject({ enabled: true, noticeShown: true });
        expect(queuedEvents(directory)).toEqual([]);

        const second = await executable(
            ['check', '--json'],
            { stateDirectory: directory, environment: NO_UPDATES },
            printsJson(),
        );
        expect(second.stdout).toBe('{"schema":"example/v1"}\n');
        expect(second.stderr).toBe('');
        expect(queuedEvents(directory)).toMatchObject([
            { installId: state?.installId, version, command: 'check', outcome: 'success' },
        ]);
        // The update check is off, so the job sends the event only, as this CLI.
        expect(second.jobs).toEqual([
            {
                schema: 'erden.background-job/v2',
                userAgent: cliUserAgent(version),
                events: {
                    url: 'https://telemetry.erden.sh/v1/events',
                    path: join(directory, 'telemetry-queue.jsonl'),
                },
            },
        ]);
    });

    it('sends nothing and keeps the notice for a person when the run is not interactive', async () => {
        const unwatched = [
            { stdoutIsTty: false, stderrIsTty: true },
            { stdoutIsTty: true, stderrIsTty: false },
            { stdoutIsTty: false, stderrIsTty: false },
            { stdoutIsTty: true, stderrIsTty: true, environment: { CI: 'true' } },
        ];
        for (const overrides of unwatched) {
            const directory = tempRoot();
            for (let run = 0; run < 2; run += 1) {
                const result = await executable(['check'], { stateDirectory: directory, ...overrides }, printsJson());
                expect(result, JSON.stringify(overrides)).toMatchObject({ stderr: '', jobs: [] });
            }
            // Nothing read or written: the first run a person watches still shows the notice.
            expect(readdirSync(directory), JSON.stringify(overrides)).toEqual([]);
            const watched = await executable(
                ['check'],
                { stateDirectory: directory, environment: NO_UPDATES },
                printsJson(),
            );
            expect(watched.stderr, JSON.stringify(overrides)).toBe(TELEMETRY_NOTICE);
        }
        expect(
            interactiveRun({ environment: {}, stdoutIsTty: true, stderrIsTty: true }) &&
                !interactiveRun({ environment: { GITHUB_ACTIONS: 'true' }, stdoutIsTty: true, stderrIsTty: true }),
        ).toBe(true);
    });

    it('queues nothing, starts no job and changes no setting off a terminal once telemetry is on', async () => {
        for (const overrides of [
            { stdoutIsTty: false, stderrIsTty: true },
            { stdoutIsTty: true, stderrIsTty: false },
            { stdoutIsTty: false, stderrIsTty: false },
            { stdoutIsTty: true, stderrIsTty: true, environment: { CI: 'true', ...NO_UPDATES } },
        ]) {
            const directory = tempRoot();
            // A person ran Erden twice: the notice, then a counted run with an event waiting in the queue.
            for (let run = 0; run < 2; run += 1) {
                await executable(['check'], { stateDirectory: directory, environment: NO_UPDATES }, printsJson());
            }
            expect(queuedEvents(directory).length, JSON.stringify(overrides)).toBeGreaterThan(0);
            const before = snapshot(directory);
            for (let run = 0; run < 2; run += 1) {
                const result = await executable(['check'], { stateDirectory: directory, ...overrides }, printsJson());
                expect(result, JSON.stringify(overrides)).toMatchObject({ stderr: '', jobs: [] });
            }
            expect(snapshot(directory), JSON.stringify(overrides)).toEqual(before);
        }
    });

    it('asks the uncounted release endpoint on the notice run of erden upgrade, and the counted one after it', async () => {
        const asked: string[] = [];
        const server = createServer((request, response) => {
            asked.push(request.url ?? '');
            response.writeHead(200, { 'content-type': 'application/json' });
            response.end(JSON.stringify({ schema: 'erden.cli-release/v1', version: '0.1.0', tag: 'v0.1.0' }));
        });
        await new Promise<void>((resolve) => server.listen(0, '127.0.0.1', resolve));
        const address = server.address();
        const origin = `http://127.0.0.1:${String(typeof address === 'object' && address !== null ? address.port : 0)}`;
        // The upgrade command reads this process's environment, as it does in a release.
        vi.stubEnv('ERDEN_RELEASES_ORIGIN', origin);
        try {
            const directory = tempRoot();
            const first = await executable(['upgrade', '--check'], {
                stateDirectory: directory,
                environment: NO_UPDATES,
            });
            expect(first.stderr).toContain(TELEMETRY_NOTICE);
            expect(asked).toHaveLength(1);
            expect(asked[0]).toMatch(/^\/updates\/(?:stable|canary)$/u);
            await executable(['upgrade', '--check'], { stateDirectory: directory, environment: NO_UPDATES });
            expect(asked).toHaveLength(2);
            expect(asked[1]).toMatch(/^\/updates\/(?:stable|canary)\/[a-z0-9]+\/[a-z0-9]+\/[0-9]/u);
        } finally {
            vi.unstubAllEnvs();
            await new Promise<void>((resolve) => {
                server.close(() => {
                    resolve();
                });
            });
        }
    });

    it('prints no notice on a --json command and leaves its output as it is', async () => {
        const directory = tempRoot();
        const first = await executable(['store', 'path', '--json'], { stateDirectory: directory });
        const quiet = await executable(['store', 'path', '--json'], {
            stateDirectory: tempRoot(),
            environment: { DO_NOT_TRACK: '1' },
        });
        expect(first).toMatchObject({ stderr: '', jobs: [], exitCode: CLI_EXIT.success });
        expect(readdirSync(directory)).toEqual([]);
        expect(quiet.stderr).toBe('');
        expect(first.stdout).toBe(quiet.stdout);
        expect(() => JSON.parse(first.stdout) as unknown).not.toThrow();
    });

    it('queues no event, writes no telemetry file and starts no job under each opt-out and in CI', async () => {
        for (const environment of EVENT_FREE_ENVIRONMENTS) {
            const directory = tempRoot();
            for (let run = 0; run < 2; run += 1) {
                const result = await executable(
                    ['check'],
                    { stateDirectory: directory, environment: { ...environment, ...NO_UPDATES } },
                    printsJson(),
                );
                expect(result, JSON.stringify(environment)).toMatchObject({ stderr: '', jobs: [] });
            }
            expect(readdirSync(directory), JSON.stringify(environment)).toEqual([]);
        }
        const disabled = tempRoot();
        // erden telemetry disable, with its setting in this test's directory rather than this user's.
        await executable(['telemetry', 'disable'], { stateDirectory: disabled }, async (arguments_) => {
            const runtime = {
                cwd: () => '/',
                stdout: { write: () => true },
                stderr: { write: () => true },
                services: {} as CliRuntime['services'],
                telemetry: { environment: {}, installation: ARCHIVE, stateDirectory: disabled },
            } as CliRuntime;
            return await runCli([...arguments_], runtime);
        });
        expect(readTelemetryState(join(disabled, 'telemetry.json'))).toMatchObject({ enabled: false });
        for (let run = 0; run < 2; run += 1) {
            expect(
                await executable(['check'], { stateDirectory: disabled, environment: NO_UPDATES }, printsJson()),
            ).toMatchObject({
                stderr: '',
                jobs: [],
            });
        }
        expect(readdirSync(disabled)).toEqual(['telemetry.json']);
    });

    it('on a terminal, checks for updates without telemetry only where docs/telemetry.md says it may', async () => {
        const terminal = { stdoutIsTty: true, stderrIsTty: true };
        for (const environment of [{ DO_NOT_TRACK: '1' }, { CI: '1' }, { ERDEN_NO_UPDATE_NOTIFIER: '1' }]) {
            const directory = tempRoot();
            const environments = { ...environment, ERDEN_TELEMETRY_DISABLED: '1' };
            const run = await executable(
                ['check'],
                { ...terminal, stateDirectory: directory, environment: environments },
                printsJson(),
            );
            expect(run, JSON.stringify(environment)).toMatchObject({ stderr: '', jobs: [] });
            expect(readdirSync(directory)).toEqual([]);
        }
        // Telemetry off by its own switch or setting: no event, and the update check asks the address nobody counts.
        const switchedOff = tempRoot();
        const run = await executable(
            ['check'],
            { ...terminal, stateDirectory: switchedOff, environment: { ERDEN_TELEMETRY_DISABLED: '1' } },
            printsJson(),
        );
        expect(run.stderr).toBe('');
        expect(run.jobs.map((job) => [job.events, job.updateCheck?.url])).toEqual([
            [undefined, `https://erden.sh/updates/${releaseChannel(cliVersion())}`],
        ]);
        expect(queuedEvents(switchedOff)).toEqual([]);
    });

    it('prints the update notice only when stdout and stderr are terminals and nothing turns it off', async () => {
        const directory = tempRoot();
        const version = cliVersion();
        await executable(['check'], { stateDirectory: directory, environment: { DO_NOT_TRACK: '1' } }, printsJson());
        // The first run that may print the notice is past: telemetry is off here, so there is none.
        const now = Date.parse('2026-11-19T12:00:00Z');
        function stored(): void {
            writeUpdateCheck(join(directory, 'update-check.json'), {
                schema: 'erden.update-check/v1',
                checkedAt: now,
                channel: releaseChannel(version),
                latest: '99.0.0',
            });
        }
        const notice = `Erden 99.0.0 is available (you have ${version}). Update: see https://github.com/erden-sh/erden/releases. Hide this: ERDEN_NO_UPDATE_NOTIFIER=1\n`;
        const cases: Array<[Partial<SessionDependencies>, string]> = [
            [{ stdoutIsTty: true, stderrIsTty: true }, notice],
            [{ stdoutIsTty: true, stderrIsTty: true, environment: { ERDEN_TELEMETRY_DISABLED: '1' } }, notice],
            [{ stdoutIsTty: true, stderrIsTty: true, environment: { ERDEN_NO_UPDATE_NOTIFIER: '0' } }, notice],
            [{ stdoutIsTty: false, stderrIsTty: true }, ''],
            [{ stdoutIsTty: true, stderrIsTty: false }, ''],
            [{ stdoutIsTty: true, stderrIsTty: true, environment: { ERDEN_NO_UPDATE_NOTIFIER: '1' } }, ''],
            [{ stdoutIsTty: true, stderrIsTty: true, environment: { NO_UPDATE_NOTIFIER: 'true' } }, ''],
            [{ stdoutIsTty: true, stderrIsTty: true, environment: { DO_NOT_TRACK: '1' } }, ''],
            [{ stdoutIsTty: true, stderrIsTty: true, environment: { CI: 'true' } }, ''],
            [{ stdoutIsTty: true, stderrIsTty: true, installation: { method: 'source' } }, ''],
        ];
        for (const [overrides, expected] of cases) {
            stored();
            const run = await executable(
                ['check'],
                {
                    stateDirectory: directory,
                    now: () => now,
                    ...overrides,
                    environment: { ERDEN_TELEMETRY_DISABLED: '1', ...overrides.environment },
                },
                printsJson(),
            );
            expect(run.stderr, JSON.stringify(overrides)).toBe(expected);
            expect(run.stdout).toBe('{"schema":"example/v1"}\n');
        }
    });

    it('reports a command that throws as an operational failure and counts it as a crash', async () => {
        const directory = tempRoot();
        await executable(['check'], { stateDirectory: directory }, printsJson());
        const crashed = await executable(['check'], { stateDirectory: directory }, () =>
            Promise.reject(new Error('boom')),
        );
        expect(crashed).toMatchObject({
            stdout: '',
            stderr: 'Erden could not start [CLI_OPERATIONAL_FAILURE]\n',
            exitCode: CLI_EXIT.operational,
        });
        expect(queuedEvents(directory)).toMatchObject([{ command: 'check', outcome: 'crash' }]);
    });

    it('runs the command when its session cannot start, and runs the background job with no session at all', async () => {
        const commands: string[][] = [];
        const before = process.exitCode;
        try {
            await runSingleExecutable(['check'], true, {
                session: () => {
                    throw new Error('no session');
                },
                run: (arguments_) => {
                    commands.push([...arguments_]);
                    return Promise.resolve(CLI_EXIT.semanticFailure);
                },
                stderr: () => undefined,
                clock: () => 0,
            });
            expect(process.exitCode).toBe(CLI_EXIT.semanticFailure);
            process.exitCode = before;
            let sessions = 0;
            const job: BackgroundJob = { schema: 'erden.background-job/v2', userAgent: 'erden/0.1.0 (linux; x64)' };
            await runSingleExecutable(
                [BACKGROUND_JOB_ARGUMENT, Buffer.from(JSON.stringify(job)).toString('base64url')],
                true,
                {
                    session: () => {
                        sessions += 1;
                        throw new Error('no session');
                    },
                    run: (arguments_) => {
                        commands.push([...arguments_]);
                        return Promise.resolve(CLI_EXIT.success);
                    },
                    stderr: () => undefined,
                    clock: () => 0,
                },
            );
            expect(sessions).toBe(0);
            expect(process.exitCode).toBe(before);
        } finally {
            process.exitCode = before;
        }
        expect(commands).toEqual([['check']]);
    });

    it('is a source build when run from this checkout, so it sends nothing and checks nothing', () => {
        expect(nodeCommandEntry().session().installation).toEqual({ method: 'source' });
    });
});
