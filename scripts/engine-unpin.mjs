// Puts the reasoner back to the unpinned state a source change starts from (what commit e8626d0 did by hand), so the
// workspace builds it without a pin to match, for local work before a mint exists:
//
//   pnpm engine:unpin
//
// The anchors go to null, the mint record, the six platform packages and the resolver's optional dependencies are
// removed, and the lockfile is regenerated. Commit nothing from this state: `pnpm engine:apply-mint` writes the real
// pins from the pull request's mint. erden-shacl has no unpinned state (its record is always required); for a shacl
// change use the mint and `pnpm engine:apply-mint`.
import { execFileSync } from 'node:child_process';
import { readFileSync, rmSync, writeFileSync } from 'node:fs';
import { resolve } from 'node:path';

import { PLATFORMS, anchorsModule, entriesOf } from '../reasoner/qualification/finalize-artifacts.mjs';

const root = resolve(import.meta.dirname, '..');
const reasoner = resolve(root, 'reasoner');

writeFileSync(resolve(reasoner, 'distribution/src/artifacts.js'), anchorsModule(entriesOf(undefined)));
rmSync(resolve(reasoner, 'qualification/mint.json'), { force: true });
for (const platform of PLATFORMS) {
    rmSync(resolve(reasoner, platform.directory), { recursive: true, force: true });
}
const manifestPath = resolve(reasoner, 'distribution/package.json');
const manifest = JSON.parse(readFileSync(manifestPath, 'utf8'));
delete manifest.optionalDependencies;
writeFileSync(manifestPath, `${JSON.stringify(manifest, null, 4)}\n`);
execFileSync('pnpm', ['install', '--lockfile-only', '--ignore-scripts'], { cwd: root, stdio: 'inherit' });
console.log(
    'The reasoner is unpinned. Commit it only to open the pull request; then run `pnpm engine:apply-mint` and commit the pins.',
);
