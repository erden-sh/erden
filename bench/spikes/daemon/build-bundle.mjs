// Builds the resident check process: the release bundler's one-file CLI, plus the
// sidecar files it still reads from disk. Engine binaries are hard links to the
// workspace copies, so a tampered workspace binary is the binary this process runs.
//
//   node bench/spikes/daemon/build-bundle.mjs
import {
    cpSync,
    existsSync,
    linkSync,
    mkdirSync,
    readdirSync,
    readFileSync,
    rmSync,
    statSync,
    writeFileSync,
} from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

import { bundleCli } from '../../../release/lib/bundle.mjs';

const repo = fileURLToPath(new URL('../../..', import.meta.url));
const stage = join(repo, 'bench/spikes/daemon/stage');
const lib = join(stage, 'lib');
const modules = join(lib, 'node_modules');

function copyPackage(name, from) {
    const to = join(modules, name);
    mkdirSync(dirname(to), { recursive: true });
    cpSync(from, to, { recursive: true, dereference: true });
}

function hardlinkBinary(packageName, fileName, source) {
    const destination = join(modules, packageName, 'bin', fileName);
    rmSync(destination, { force: true });
    mkdirSync(dirname(destination), { recursive: true });
    linkSync(source, destination);
}

function relinkEngines(directory, sources) {
    for (const entry of readdirSync(directory, { withFileTypes: true })) {
        const path = join(directory, entry.name);
        if (entry.isDirectory()) {
            relinkEngines(path, sources);
            continue;
        }
        const source = sources[entry.name];
        if (source === undefined || !entry.isFile() || statSync(path).size < 100_000) {
            continue;
        }
        rmSync(path);
        linkSync(source, path);
    }
}

function hoist(name, fromDirectory) {
    const source = join(fromDirectory, name);
    if (!existsSync(source)) {
        return false;
    }
    copyPackage(name, source);
    return true;
}

const bundle = join(stage, 'bin', 'checkd.cjs');
mkdirSync(dirname(bundle), { recursive: true });
await bundleCli(join(repo, 'apps/cli'), bundle);
const patched = readFileSync(bundle, 'utf8').replace(
    /function (\w+)\(e\)\{return new \w+\(e\|\|`n3-\$\{(\w+)\+\+\}`\)\}/,
    (match, _name, counter) =>
        `${match}globalThis.__erdenResetBlankNodes=function(){if(globalThis.__erdenBlankEpoch===void 0)globalThis.__erdenBlankEpoch=${counter};else ${counter}=globalThis.__erdenBlankEpoch;};`,
);
if (!patched.includes('__erdenResetBlankNodes')) {
    throw new Error('the bundle no longer contains the n3 anonymous blank-node counter');
}
writeFileSync(bundle, patched);

rmSync(lib, { recursive: true, force: true });
mkdirSync(modules, { recursive: true });
cpSync(join(repo, 'apps/cli/package.json'), join(lib, 'package.json'));
copyPackage('@erden/ontology', join(repo, 'packages/ontology'));
copyPackage('@erden/reasoner-distribution', join(repo, 'reasoner/distribution'));
copyPackage('@erden/shacl-distribution', join(repo, 'shacl/distribution'));
copyPackage('@erden/reasoner-linux-x64-gnu', join(repo, 'reasoner/linux-x64-gnu'));
copyPackage('@erden/shacl-linux-x64-gnu', join(repo, 'shacl/linux-x64-gnu'));
hardlinkBinary(
    '@erden/reasoner-linux-x64-gnu',
    'erden-reasoner',
    join(repo, 'reasoner/linux-x64-gnu/bin/erden-reasoner'),
);
hardlinkBinary('@erden/shacl-linux-x64-gnu', 'erden-shacl', join(repo, 'shacl/linux-x64-gnu/bin/erden-shacl'));
// pnpm nests the platform package under the distribution package. That nested
// copy is the one createRequire finds. Every large engine file in the stage
// must be the workspace inode, or a tamper of the workspace binary is invisible.
relinkEngines(modules, {
    'erden-reasoner': join(repo, 'reasoner/linux-x64-gnu/bin/erden-reasoner'),
    'erden-shacl': join(repo, 'shacl/linux-x64-gnu/bin/erden-shacl'),
});

const ontologyModules = join(repo, 'packages/ontology/node_modules');
for (const name of ['n3', 'oxigraph', 'rdf-canonize']) {
    hoist(name, ontologyModules);
}
const canonManifest = JSON.parse(readFileSync(join(ontologyModules, 'rdf-canonize/package.json'), 'utf8'));
const canonModules = join(ontologyModules, 'rdf-canonize/node_modules');
for (const dependency of Object.keys(canonManifest.dependencies ?? {})) {
    if (!hoist(dependency, canonModules)) {
        hoist(dependency, ontologyModules);
    }
}

process.stdout.write(`bundled check daemon at ${bundle}\n`);
