// A store written by this CLI must stay usable by released ones (0.2.x and 0.3.x), which refuse any entry they do not
// know inside the store root. This runs each released CLI against a store this code wrote, in both orders. The
// releases are built from their tags into `.cache/released-cli/` by `node scripts/build-released-cli.mjs` (the gate
// and CI run it first). A tag without a build is skipped locally, and fails when ERDEN_REQUIRE_RELEASED_CLIS is set,
// as the gate and CI set it.
import { spawnSync } from 'node:child_process';
import { existsSync, promises as fs, readFileSync } from 'node:fs';
import { homedir } from 'node:os';
import { join } from 'node:path';

import { Effect } from 'effect';
import { afterEach, describe, expect, it } from 'vitest';

import { makeCurrentToolchainService, parseLockfile, type LockToolchain } from '@erden/contracts';
import { encodePackage } from '@erden/package-format';

import { cleanupTestTempRoot, makeTestTempRoot } from '../../../scripts/lib/test-temp-root.mjs';
import {
    decodeStoreProjectReferenceMarker,
    makeDependencyResolver,
    makeFixtureDependencyRegistry,
    makeInstallCommittedStateService,
    makeInstallProjectService,
    makeLocalPackageStore,
    makeNodeProjectDependencyStateFileSystemPort,
    makeProjectDependenciesService,
    makeProjectDependencyStateService,
    makeProjectPathService,
    makeStoreMaintenanceService,
} from '../src/index.js';
import { resolveDefaultStoreRoot } from '../src/store/filesystem.js';

const REQUIRED = process.env['ERDEN_REQUIRE_RELEASED_CLIS'] === '1';

/** The tags to run and their builds, from what scripts/build-released-cli.mjs last wrote. */
function releases(): ReadonlyArray<{ readonly tag: string; readonly bin: string | null }> {
    let manifest: { readonly tags?: unknown; readonly builds?: unknown };
    try {
        manifest = JSON.parse(
            readFileSync(join(import.meta.dirname, '../../../.cache/released-cli/released-cli.json'), 'utf8'),
        ) as typeof manifest;
    } catch {
        return [{ tag: 'every release', bin: null }];
    }
    const tags = Array.isArray(manifest.tags) ? manifest.tags.filter((tag) => typeof tag === 'string') : [];
    const builds = (typeof manifest.builds === 'object' && manifest.builds !== null ? manifest.builds : {}) as Record<
        string,
        unknown
    >;
    return tags.map((tag) => {
        const bin = builds[tag];
        return { tag, bin: typeof bin === 'string' && existsSync(bin) ? bin : null };
    });
}
const RELEASES = releases();
const REGISTRY = 'https://registry.example';
const PACKAGE_IRI = 'https://example.test/package-a';

const roots: string[] = [];
afterEach(() => {
    for (const root of roots.splice(0)) {
        cleanupTestTempRoot(root);
    }
}, 60_000);

describe('a released CLI on a store this CLI wrote', () => {
    for (const { tag, bin } of RELEASES) {
        it.skipIf(bin === null && !REQUIRED)(
            `${tag} installs, resolves a path, removes, reports and prunes, in both orders`,
            async () => {
                if (bin === null) {
                    throw new Error(`${tag} is not built; run \`node scripts/build-released-cli.mjs\` first`);
                }
                const RELEASED_CLI = bin;
                const root = makeTestTempRoot('erden-store-compat-');
                roots.push(root);
                const home = join(root, 'home');
                const environment = {
                    PATH: process.env['PATH'] ?? '',
                    HOME: home,
                    XDG_CONFIG_HOME: join(home, 'config'),
                    XDG_CACHE_HOME: join(home, 'cache'),
                    XDG_DATA_HOME: join(home, 'data'),
                    XDG_STATE_HOME: join(home, 'state'),
                    RUSTUP_HOME: process.env['RUSTUP_HOME'] ?? join(homedir(), '.rustup'),
                    CARGO_HOME: process.env['CARGO_HOME'] ?? join(homedir(), '.cargo'),
                    DO_NOT_TRACK: '1',
                    ERDEN_NO_UPDATE_NOTIFIER: '1',
                    // What a released CLI reads for its default store on Windows (and Node needs to start there).
                    ...(process.platform === 'win32'
                        ? {
                              USERPROFILE: home,
                              LOCALAPPDATA: join(home, 'local'),
                              APPDATA: join(home, 'roaming'),
                              SystemRoot: process.env['SystemRoot'] ?? 'C:\\Windows',
                          }
                        : {}),
                };
                for (const directory of [
                    environment.XDG_CONFIG_HOME,
                    environment.XDG_CACHE_HOME,
                    environment.XDG_DATA_HOME,
                    join(home, 'local'),
                ]) {
                    await fs.mkdir(directory, { recursive: true, mode: 0o700 });
                }
                const storeRoot = resolveDefaultStoreRoot({
                    platform: process.platform,
                    userHome: home,
                    xdgDataHome: environment.XDG_DATA_HOME,
                    ...(process.platform === 'win32' ? { localAppData: join(home, 'local') } : {}),
                });
                function released(arguments_: ReadonlyArray<string>) {
                    const result = spawnSync(process.execPath, [RELEASED_CLI, ...arguments_], {
                        cwd: root,
                        env: environment,
                        encoding: 'utf8',
                    });
                    return { exitCode: result.status, stdout: result.stdout, stderr: result.stderr };
                }

                // Both sides must use one store: the released CLI's default, and the root this code is given.
                const storePath = released(['store', 'path', '--json']);
                expect(storePath, storePath.stderr).toMatchObject({ exitCode: 0 });
                expect(JSON.parse(storePath.stdout)).toMatchObject({ outcome: 'resolved', storeRoot });

                // The released CLI creates the project, so its lock carries that release's toolchain.
                expect(released(['init', 'project', '--json'])).toMatchObject({ exitCode: 0, stderr: '' });
                const projectRoot = join(root, 'project');
                const manifestPath = join(projectRoot, 'erden.config.json');
                const toolchain: LockToolchain = parseLockfile(
                    await fs.readFile(join(projectRoot, 'erden.lock')),
                ).toolchain;
                const manifest = JSON.parse(await fs.readFile(manifestPath, 'utf8')) as Record<string, unknown>;
                await fs.writeFile(
                    manifestPath,
                    `${JSON.stringify({ ...manifest, registry: REGISTRY, dependencies: { '@example/package-a': '^1.0.0' } }, null, 2)}\n`,
                );
                await fs.rm(join(projectRoot, 'erden.lock'));
                const encoded = encodePackage({
                    canonicalIri: PACKAGE_IRI,
                    version: '1.0.0',
                    dependencies: [],
                    validator: toolchain.validator,
                    reasoner: toolchain.reasoner,
                    files: [{ path: 'ontology.ttl', bytes: '<urn:a> <urn:p> <urn:o> .\n', executable: false }],
                });
                const dependencies = makeFixtureDependencyRegistry({
                    registryOrigin: REGISTRY,
                    aliases: [{ alias: '@example/package-a', canonicalIri: PACKAGE_IRI }],
                    packages: [
                        {
                            canonicalIri: PACKAGE_IRI,
                            version: '1.0.0',
                            archiveSha256: encoded.archiveSha256,
                            manifest: encoded.manifest,
                            archive: encoded.archiveBytes,
                        },
                    ],
                });
                const states = makeProjectDependencyStateService(makeNodeProjectDependencyStateFileSystemPort());
                const toolchains = makeCurrentToolchainService(() => toolchain);
                const store = makeLocalPackageStore();
                const runtime = Object.freeze({ defaultStoreRoot: () => storeRoot });
                const install = makeInstallProjectService(states, toolchains, dependencies, store, runtime);

                // This CLI writes the store first, with a registration under another manifest name, so the index has entries.
                await fs.copyFile(manifestPath, join(projectRoot, 'custom.json'));
                const first = await Effect.runPromise(
                    install.install({ manifestPath: join(projectRoot, 'custom.json') }),
                );
                expect(first).toMatchObject({ outcome: 'installed', packages: { fetched: [encoded.archiveSha256] } });
                await fs.rm(join(projectRoot, 'custom.json'));
                expect(await Effect.runPromise(install.install({ from: projectRoot, offline: true }))).toMatchObject({
                    outcome: 'installed',
                });
                expect(await fs.readdir(`${storeRoot}.registration-index`)).toEqual(['manifests-v1.jsonl']);
                expect((await fs.readdir(storeRoot)).sort()).toEqual(['objects', 'registrations']);

                // The released CLI then uses it: install, path, a registration under another manifest name, status.
                expect(released(['install', 'project', '--offline', '--json'])).toMatchObject({
                    exitCode: 0,
                    stderr: '',
                });
                const path = released([
                    'path',
                    '@example/package-a',
                    '--config',
                    'project/erden.config.json',
                    '--json',
                ]);
                expect(path).toMatchObject({ exitCode: 0, stderr: '' });
                expect(JSON.parse(path.stdout)).toMatchObject({ outcome: 'resolved' });
                await fs.copyFile(manifestPath, join(projectRoot, 'legacy.json'));
                await fs.appendFile(join(projectRoot, 'legacy.json'), '\n');
                expect(released(['install', '--config', 'project/legacy.json', '--offline', '--json'])).toMatchObject({
                    exitCode: 0,
                    stderr: '',
                });
                const legacyHead = (await fs.readdir(join(storeRoot, 'registrations'))).length;
                const legacyStatus = released(['store', 'status', '--json']);
                expect(legacyStatus, legacyStatus.stdout).toMatchObject({ exitCode: 0, stderr: '' });
                expect(JSON.parse(legacyStatus.stdout)).toMatchObject({ outcome: 'healthy' });
                await fs.rm(join(projectRoot, 'legacy.json'));

                // This CLI finds the head the released one wrote under an ID its index did not know: one history, no fork.
                expect(await Effect.runPromise(install.install({ from: projectRoot, offline: true }))).toMatchObject({
                    outcome: 'installed',
                });
                const registrations = (await fs.readdir(join(storeRoot, 'registrations'))).sort();
                expect(registrations.length).toBe(legacyHead + 1);
                const maintenance = makeStoreMaintenanceService(states, toolchains, store, {
                    defaultStoreRoot: () => storeRoot,
                });
                const status = await Effect.runPromise(maintenance.status());
                expect(status).toMatchObject({ outcome: 'healthy', registrations: { corrupt: [], busy: [] } });
                expect(status.registrations.current).toHaveLength(1);
                const [current] = status.registrations.current;
                if (current === undefined) {
                    throw new Error('no current registration');
                }
                const head = decodeStoreProjectReferenceMarker(
                    await fs.readFile(
                        join(storeRoot, 'registrations', `${current.registrationId}.${current.generationSha256}.json`),
                    ),
                );
                expect(head.manifestPath).toBe(manifestPath);

                // The released CLI removes the dependency and prunes; this CLI then resolves paths and removes again.
                expect(
                    released(['remove', '@example/package-a', '--config', 'project/erden.config.json', '--json']),
                ).toMatchObject({ exitCode: 0, stderr: '' });
                // Prune prints its standing warning on stderr.
                const prune = released(['store', 'prune', '--json']);
                expect(prune, prune.stderr).toMatchObject({ exitCode: 0 });
                expect(JSON.parse(prune.stdout)).toMatchObject({ outcome: 'pruned' });
                const pruned = released(['store', 'status', '--json']);
                expect(pruned, pruned.stdout).toMatchObject({ exitCode: 0, stderr: '' });
                expect(JSON.parse(pruned.stdout)).toMatchObject({ outcome: 'healthy' });
                const changes = makeProjectDependenciesService(
                    states,
                    toolchains,
                    makeDependencyResolver(dependencies),
                    makeInstallCommittedStateService(states, dependencies, store, runtime),
                );
                expect(
                    await Effect.runPromise(
                        changes.add({ identifier: '@example/package-a', range: '^1.0.0', from: projectRoot }),
                    ),
                ).toMatchObject({ operation: 'add' });
                const paths = makeProjectPathService(
                    states,
                    toolchains,
                    Object.freeze({ pathForLayer: store.pathForLayer }),
                );
                expect(
                    await Effect.runPromise(paths.path({ identifier: '@example/package-a', from: projectRoot })),
                ).toMatchObject({ outcome: 'resolved' });
                expect(
                    await Effect.runPromise(changes.remove({ identifier: '@example/package-a', from: projectRoot })),
                ).toMatchObject({ operation: 'remove' });
                const again = released(['store', 'prune', '--json']);
                expect(again, again.stderr).toMatchObject({ exitCode: 0 });
                expect(JSON.parse(again.stdout)).toMatchObject({ outcome: 'pruned' });
                expect(released(['install', 'project', '--offline', '--json'])).toMatchObject({
                    exitCode: 0,
                    stderr: '',
                });
            },
            180_000,
        );
    }
});
