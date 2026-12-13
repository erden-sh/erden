import { chmodSync, mkdirSync, readFileSync, readdirSync, writeFileSync } from 'node:fs';
import { homedir } from 'node:os';
import { join } from 'node:path';

import { afterEach, beforeEach, describe, expect, it } from 'vitest';

import { parseLockfile } from '@erden/contracts';
import {
    buildStoreProjectReferenceMarker,
    encodeStoreProjectReferenceMarker,
    makeNodeInstallProjectService,
    nodeCheckProjectService,
    nodeDoctorService,
    nodeInitProjectService,
    nodePackProjectService,
    nodeProjectDependenciesService,
    nodeProjectPathService,
    nodeStoreMaintenanceService,
    nodeStorePathService,
    registrationIdFor,
    storeProjectReferenceGenerationSha256,
    unavailableDependencyRegistry,
} from '@erden/project';

import { cleanupTestTempRoot, makeTestTempRoot } from '../../../scripts/lib/test-temp-root.mjs';
import { CLI_EXIT, runCli, type CliRuntime, type CliServices } from '../src/index.js';

const PATH_STYLE = process.platform === 'win32' ? ('win32' as const) : ('posix' as const);
const ISOLATED = ['HOME', 'USERPROFILE', 'XDG_CONFIG_HOME', 'XDG_CACHE_HOME', 'XDG_DATA_HOME', 'XDG_STATE_HOME'];
const LOCAL_APP_DATA = 'LOCALAPPDATA';

// Toolchains that rustup and cargo find through the home directory keep pointing at the real one.
process.env['RUSTUP_HOME'] ??= join(homedir(), '.rustup');
process.env['CARGO_HOME'] ??= join(homedir(), '.cargo');

let root = '';
const saved = new Map<string, string | undefined>();

beforeEach(() => {
    root = makeTestTempRoot('erden-cli-store-scope-');
    const home = join(root, 'home');
    mkdirSync(home);
    for (const name of [...ISOLATED, LOCAL_APP_DATA, 'DO_NOT_TRACK', 'ERDEN_NO_UPDATE_NOTIFIER']) {
        saved.set(name, process.env[name]);
    }
    process.env['HOME'] = home;
    process.env['USERPROFILE'] = home;
    process.env['XDG_CONFIG_HOME'] = join(home, '.config');
    process.env['XDG_CACHE_HOME'] = join(home, '.cache');
    process.env['XDG_DATA_HOME'] = join(home, '.local', 'share');
    process.env['XDG_STATE_HOME'] = join(home, '.local', 'state');
    process.env[LOCAL_APP_DATA] = join(home, 'AppData', 'Local');
    process.env['DO_NOT_TRACK'] = '1';
    process.env['ERDEN_NO_UPDATE_NOTIFIER'] = '1';
});

afterEach(() => {
    for (const [name, value] of saved) {
        if (value === undefined) {
            Reflect.deleteProperty(process.env, name);
        } else {
            process.env[name] = value;
        }
    }
    saved.clear();
    cleanupTestTempRoot(root);
}, 60_000);

const SERVICES: CliServices = {
    check: nodeCheckProjectService,
    init: nodeInitProjectService,
    doctor: nodeDoctorService,
    install: makeNodeInstallProjectService(unavailableDependencyRegistry),
    dependencies: nodeProjectDependenciesService,
    path: nodeProjectPathService,
    pack: nodePackProjectService,
    storePath: nodeStorePathService,
    storeMaintenance: nodeStoreMaintenanceService,
};

function capture(cwd: string) {
    const stdout: string[] = [];
    const stderr: string[] = [];
    const runtime: CliRuntime = {
        services: SERVICES,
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
    };
    return { runtime, stdout, stderr };
}

async function erden(arguments_: ReadonlyArray<string>) {
    const captured = capture(root);
    const exitCode = await runCli([...arguments_], captured.runtime);
    return { exitCode, stdout: captured.stdout.join(''), stderr: captured.stderr.join('') };
}

function storeRegistrations(): string {
    const data = process.platform === 'win32' ? (process.env[LOCAL_APP_DATA] as string) : process.env['XDG_DATA_HOME'];
    const base = process.platform === 'win32' ? join(data as string, 'Erden') : join(data as string, 'erden');
    return join(base, 'store', 'v1', 'registrations');
}

/**
 * 1,000 other projects' registrations, a corrupt generation of one of them (its readable one says whose it is) and
 * another project's registration being written.
 */
function seedUnrelated(projectRoot: string) {
    const lock = parseLockfile(readFileSync(join(projectRoot, 'erden.lock')));
    const registrations = storeRegistrations();
    function marker(projectDirectory: string) {
        const manifestPath = join(projectDirectory, 'erden.config.json');
        return buildStoreProjectReferenceMarker({
            registrationId: registrationIdFor(PATH_STYLE, manifestPath),
            pathStyle: PATH_STYLE,
            previous: null,
            projectRoot: projectDirectory,
            manifestPath,
            project: lock.root,
            manifestSha256: 'e'.repeat(64),
            lock,
        });
    }
    function write(name: string, bytes: Uint8Array | string) {
        writeFileSync(join(registrations, name), bytes, { mode: 0o444 });
        chmodSync(join(registrations, name), 0o444);
    }
    for (let index = 0; index < 1000; index += 1) {
        const unrelated = marker(join(root, 'unrelated', String(index)));
        write(
            `${unrelated.registrationId}.${storeProjectReferenceGenerationSha256(unrelated)}.json`,
            encodeStoreProjectReferenceMarker(unrelated),
        );
    }
    const corruptId = registrationIdFor(PATH_STYLE, join(root, 'unrelated', '0', 'erden.config.json'));
    write(`${corruptId}.${'f'.repeat(64)}.json`, '{}\n');
    const staged = marker(join(root, 'in-flight'));
    write(
        `.${staged.registrationId}.${storeProjectReferenceGenerationSha256(staged)}.stage-cliInFlightStage00001.json`,
        encodeStoreProjectReferenceMarker(staged),
    );
    return { corruptId, busyId: staged.registrationId };
}

describe('erden install beside other projects in the store', () => {
    it('installs while unrelated registrations are many, corrupt or in flight, and store prune refuses them', async () => {
        expect(await erden(['init', 'project', '--json'])).toMatchObject({ exitCode: CLI_EXIT.success, stderr: '' });
        const projectRoot = join(root, 'project');
        const first = await erden(['install', 'project', '--offline', '--json']);
        expect(first).toMatchObject({ exitCode: CLI_EXIT.success, stderr: '' });
        // A repeat install on a clean store: what every later install must print, byte for byte.
        const repeat = await erden(['install', 'project', '--offline', '--json']);
        expect(repeat).toMatchObject({ exitCode: CLI_EXIT.success, stderr: '' });
        const unrelated = seedUnrelated(projectRoot);

        const again = await erden(['install', 'project', '--offline', '--json']);
        expect(again).toEqual(repeat);
        writeFileSync(
            join(projectRoot, 'erden.config.json'),
            `${readFileSync(join(projectRoot, 'erden.config.json'), 'utf8')}\n`,
        );
        const edited = await erden(['install', 'project', '--offline', '--json']);
        expect(edited).toEqual(repeat);

        const status = await erden(['store', 'status', '--json']);
        expect(status.exitCode).not.toBe(CLI_EXIT.success);
        expect(JSON.parse(status.stdout)).toMatchObject({
            registrations: { corrupt: [unrelated.corruptId], busy: [unrelated.busyId] },
        });
        const before = readdirSync(storeRegistrations()).sort();
        const prune = await erden(['store', 'prune', '--json']);
        expect(prune.exitCode).toBe(CLI_EXIT.operational);
        expect(prune.stdout).toBe('');
        expect(readdirSync(storeRegistrations()).sort()).toEqual(before);
    }, 60_000);
});
