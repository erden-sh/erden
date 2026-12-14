#!/usr/bin/env node
// Builds a store-backed project for the differential's store cases (bench/cli/cases/{install,path,remove,store}.mjs):
// a project in <root>/project that depends on two packages, installed by the TypeScript install service against a
// fixture registry into the store the CLI uses under <root>/home (HOME, without XDG_DATA_HOME), and then changed as
// the scenario says. A case's `prepare` runs it synchronously (bench/cli/helpers.mjs `storeFixture`), once per side,
// at the same path, so both sides start from the same bytes. Nothing here uses the network.
//
//   node bench/cli/store-fixture.mjs <root> <scenario>
import { promises as fs } from 'node:fs';
import { join, resolve } from 'node:path';
import { pathToFileURL } from 'node:url';

const REPO = resolve(import.meta.dirname, '../..');
async function load(path) {
    return await import(pathToFileURL(join(REPO, path)).href);
}
const contracts = await load('packages/contracts/dist/index.js');
const packageFormat = await load('packages/package-format/dist/index.js');
const project = await load('packages/project/dist/index.js');
const reasoner = await load('reasoner/distribution/src/index.js');
const { Effect } = await load('packages/project/node_modules/effect/dist/index.js');

const [root, scenario] = process.argv.slice(2);
if (root === undefined || scenario === undefined) {
    throw new Error('usage: store-fixture.mjs <root> <scenario>');
}
const projectRoot = join(root, 'project');
const storeRoot = join(root, 'home/.local/share/erden/store/v1');
const A = 'https://example.test/a';
const B = 'https://example.test/b';
const ORIGIN = 'https://registry.example';

/** The toolchain the CLI inspects (projectCurrentToolchain), as scripts/native-cli-generated/store.mjs takes it. */
const TOOLCHAIN = contracts.decodeLockToolchain({
    validator: { version: contracts.ERDEN_VALIDATOR_PROFILE_VERSION, sha256: contracts.ERDEN_VALIDATOR_PROFILE_SHA256 },
    reasoner: {
        version: reasoner.REASONER_TOOL.version,
        sha256: reasoner.REASONER_TOOL.calculusDigest.slice('sha256:'.length),
    },
});

function packages() {
    const b = packageFormat.encodePackage({
        canonicalIri: B,
        version: '1.0.0',
        dependencies: [],
        validator: TOOLCHAIN.validator,
        reasoner: TOOLCHAIN.reasoner,
        files: [{ path: 'b.ttl', bytes: '<urn:b> <urn:p> <urn:o> .\n', executable: false }],
    });
    const a = packageFormat.encodePackage({
        canonicalIri: A,
        version: '1.0.0',
        dependencies: [{ requested: '^1.0.0', canonicalIri: B, version: '1.0.0', archiveSha256: b.archiveSha256 }],
        validator: TOOLCHAIN.validator,
        reasoner: TOOLCHAIN.reasoner,
        files: [
            { path: 'ontology/a.ttl', bytes: '<urn:a> <urn:p> <urn:o> .\n', executable: false },
            { path: 'bin/check', bytes: '#!/bin/sh\nexit 0\n', executable: true },
        ],
    });
    return { a, b };
}

async function writeProject(dependencies, { registry = true } = {}) {
    await fs.mkdir(projectRoot, { recursive: true });
    const manifest = contracts.normalizeManifestV1({
        schemaVersion: 1,
        canonicalIri: 'https://example.test/root',
        alias: '@example/root',
        ownedIriPrefixes: ['https://example.test/root#'],
        ...(registry ? { registry: ORIGIN } : {}),
        sources: { ontology: ['ontology.ttl'] },
        dependencies,
    });
    await fs.writeFile(join(projectRoot, 'erden.config.json'), contracts.serializeManifestV1(manifest, 'json'));
    await fs.chmod(join(projectRoot, 'erden.config.json'), 0o644);
    await fs.writeFile(join(projectRoot, 'ontology.ttl'), '<urn:root> <urn:p> <urn:o> .\n');
    await fs.chmod(join(projectRoot, 'ontology.ttl'), 0o644);
}

/** The TypeScript install of the project, from a fixture registry that serves both packages. */
async function install() {
    const { a, b } = packages();
    const registry = project.makeFixtureDependencyRegistry({
        registryOrigin: ORIGIN,
        aliases: [{ alias: '@example/a', canonicalIri: A }],
        packages: [a, b].map((encoded) => ({
            canonicalIri: encoded.manifest.canonicalIri,
            version: encoded.manifest.version,
            archiveSha256: encoded.archiveSha256,
            manifest: encoded.manifest,
            archive: encoded.archiveBytes,
        })),
    });
    const installer = project.makeInstallProjectService(
        project.nodeProjectDependencyStateService,
        contracts.makeCurrentToolchainService(() => TOOLCHAIN),
        registry,
        project.nodeLocalPackageStore,
        { defaultStoreRoot: () => storeRoot, transactionResidue: project.nodeTransactionResidue },
    );
    await Effect.runPromise(installer.install({ from: projectRoot }));
    return { a, b };
}

/** Flips the last byte of a file of the store object with this archive digest, keeping its size and mode. */
async function tamperObject(archiveSha256) {
    const file = join(storeRoot, 'objects', archiveSha256, 'package', 'b.ttl');
    const mode = (await fs.stat(file)).mode & 0o7777;
    await fs.chmod(file, 0o644);
    const bytes = await fs.readFile(file);
    bytes[bytes.length - 2] ^= 0x01;
    await fs.writeFile(file, bytes);
    await fs.chmod(file, mode);
}

/** The directory `put` leaves behind when it is killed while it extracts a download: a fresh object stage. */
async function abandonedDownload(archiveSha256) {
    const stage = join(storeRoot, 'objects', `.${archiveSha256}.stage-00000000-0000-4000-8000-000000000000`);
    await fs.mkdir(join(stage, 'package'), { recursive: true, mode: 0o700 });
    await fs.writeFile(join(stage, 'archive.erdenpkg'), 'partial', { mode: 0o600 });
}

/**
 * What a dependency transaction leaves behind when it is killed after it staged the manifest and the lock and before
 * it staged its marker (project-dependency-state's write order): the two stages, no marker.
 */
async function abandonedTransaction() {
    const token = '00000000-0000-4000-8000-000000000000';
    for (const [stage, source] of [
        [`.erden.dependencies.manifest.stage-${token}`, 'erden.config.json'],
        [`.erden.dependencies.lock.stage-${token}`, 'erden.lock'],
    ]) {
        await fs.writeFile(join(projectRoot, stage), await fs.readFile(join(projectRoot, source)), { mode: 0o600 });
    }
}

const SCENARIOS = {
    /** Installed: lock, `.erden/` and both packages in the store. */
    installed: async () => {
        await writeProject({ '@example/a': '^1.0.0' });
        await install();
    },
    /** Installed, then `.erden/` deleted: the store still has both packages. */
    'install-removed': async () => {
        await writeProject({ '@example/a': '^1.0.0' });
        await install();
        await fs.rm(join(projectRoot, '.erden'), { recursive: true, force: true });
    },
    /** Installed, then a file of a store object changed in place. */
    'tampered-object': async () => {
        await writeProject({ '@example/a': '^1.0.0' });
        const { b } = await install();
        await tamperObject(b.archiveSha256);
    },
    /** Installed, then a download of a locked package killed while it extracted. */
    'abandoned-download': async () => {
        await writeProject({ '@example/a': '^1.0.0' });
        const { b } = await install();
        await abandonedDownload(b.archiveSha256);
    },
    /** Installed, then a dependency transaction killed before its marker. */
    'abandoned-transaction': async () => {
        await writeProject({ '@example/a': '^1.0.0' });
        await install();
        await abandonedTransaction();
    },
    /** Installed, then the dependency removed from the manifest by hand: the lock is stale. */
    'stale-lock': async () => {
        await writeProject({ '@example/a': '^1.0.0' });
        await install();
        await writeProject({});
    },
    /** Installed, then the dependency dropped and the project installed again: both packages are unreferenced. */
    'dependency-dropped': async () => {
        await writeProject({ '@example/a': '^1.0.0' });
        await install();
        await writeProject({});
        await install();
    },
    /** A project without dependencies and no lock yet, and no store. */
    'no-dependencies': async () => {
        await writeProject({});
    },
    /** The same without a registry: a networked install of it asks no registry. */
    'no-dependencies-no-registry': async () => {
        await writeProject({}, { registry: false });
    },
    /** A project with a dependency and no lock, and no store. */
    'not-locked': async () => {
        await writeProject({ '@example/a': '^1.0.0' });
    },
};

const build = SCENARIOS[scenario];
if (build === undefined) {
    throw new Error(`unknown scenario ${scenario}`);
}
await build();
