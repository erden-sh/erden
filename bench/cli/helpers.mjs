// What the differential's case files (bench/cli/cases/*.mjs) share: the fixtures, manifest edits and environments.
// No side effects on import: bench/cli/diff.mjs, the harness, imports it too.
import { spawnSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import {
    chmodSync,
    closeSync,
    lstatSync,
    openSync,
    readFileSync,
    readSync,
    readdirSync,
    renameSync,
    rmSync,
    statSync,
    utimesSync,
    writeFileSync,
    writeSync,
} from 'node:fs';
import { dirname, join, resolve } from 'node:path';

export const REPO = resolve(import.meta.dirname, '../..');
export const FIXTURES = join(REPO, 'bench/latency/fixtures');
/** This checkout's gate build, which the Node.js CLI finds by itself (build it first). */
export const GATE = join(REPO, 'native-gate/target/release/erden-gate');

export function sha256(text) {
    return createHash('sha256').update(text).digest('hex');
}

/** A lock for `manifest` as install writes it, from the pass fixture's lock: the identity lines and their digest. */
export function lockFor(canonicalIri, alias) {
    const template = readFileSync(join(FIXTURES, 'pass/erden.lock'), 'utf8');
    const projection = `${JSON.stringify({ canonicalIri, alias, registryOrigin: null, dependencies: [] })}\n`;
    return template
        .replace(/manifestDependencySha256: ".*"/u, `manifestDependencySha256: "${sha256(projection)}"`)
        .replace(/ {2}canonicalIri: ".*"/u, `  canonicalIri: ${JSON.stringify(canonicalIri)}`)
        .replace(/ {2}alias: ".*"/u, `  alias: ${JSON.stringify(alias)}`);
}

export function editManifest(project, edit) {
    const path = join(project, 'erden.config.json');
    const manifest = JSON.parse(readFileSync(path, 'utf8'));
    edit(manifest);
    writeFileSync(path, `${JSON.stringify(manifest, null, 4)}\n`);
    writeFileSync(join(project, 'erden.lock'), lockFor(manifest.canonicalIri, manifest.alias));
    chmodSync(path, 0o644);
    chmodSync(join(project, 'erden.lock'), 0o644);
}

/** Flips one byte in the middle of `path` and sets its times back: same size, same mtime (to the microsecond). */
export function alterInPlace(path) {
    const stat = statSync(path);
    const offset = Math.floor(stat.size / 2);
    const fd = openSync(path, 'r+');
    const byte = Buffer.alloc(1);
    readSync(fd, byte, 0, 1, offset);
    byte[0] ^= 0xff;
    writeSync(fd, byte, 0, 1, offset);
    closeSync(fd);
    utimesSync(path, stat.atime, stat.mtime);
}

export const FLAG = { ERDEN_FUTURE_FLAGS: 'nativeGate' };

/** The reasoner resolver's known-answer request in a front's release (`distributions` from diff.mjs `engineTree`). */
function knownAnswerFixture(distributions) {
    return join(distributions.reasoner, 'fixtures/known-answer.request.json');
}

/**
 * The toolchain's known-answer self-test failing for the front (native-cli/src/engines.rs `toolchain`), as variants of
 * `base(variant)`, a case the front would otherwise answer: the reasoner resolver's fixture missing or altered in the
 * front's release (the CLI keeps the checkout's, so it answers what the front hands it), and the reasoner giving a
 * wrong answer (`wrongAnswer` in diff.mjs, on both sides, so the CLI fails its self-test too). The front hands off
 * each, before it reads the project.
 */
export function knownAnswerCases(base) {
    return [
        {
            ...base('reasoner known-answer fixture missing'),
            frontEngines: (_packages, distributions) => rmSync(knownAnswerFixture(distributions)),
        },
        {
            ...base('reasoner known-answer fixture altered'),
            frontEngines: (_packages, distributions) => alterInPlace(knownAnswerFixture(distributions)),
        },
        { ...base('reasoner gives a wrong known answer'), frontEngines: () => {}, wrongAnswer: true },
    ];
}
export const FLAG_OFF = { ERDEN_FUTURE_FLAGS: 'nativeGate=false' };

/**
 * The CLI version both sides are built as, and whether it reads the manifest's futureFlags
 * (`MANIFEST_FIELD_SINCE.futureFlags`, 0.4.0). An older CLI refuses a manifest with futureFlags as cli-too-old, so the
 * manifest flag cases are the Node.js CLI's until the release that reads the field.
 */
export const CLI_VERSION = JSON.parse(readFileSync(join(REPO, 'apps/cli/package.json'), 'utf8')).version;
export const READS_FUTURE_FLAGS = (() => {
    const [major, minor] = CLI_VERSION.split('.').map(Number);
    return major > 0 || minor >= 4;
})();
export const WHEN_READ = READS_FUTURE_FLAGS ? 'native' : 'node';

/** A manifest edit that sets `futureFlags` (and the `requires.cli` it needs, unless `requires` is null). */
export function futureFlags(flags, requires = '0.4.0') {
    return (project) =>
        editManifest(project, (manifest) => {
            if (requires !== null) {
                manifest.requires = { cli: requires };
            }
            manifest.futureFlags = flags;
        });
}

/**
 * A `prepare` that builds a store-backed project (bench/cli/store-fixture.mjs) in the case's root: the project, and the
 * store under the root's home. `then`, if given, changes the result further (it gets the project directory). Use it
 * with `fixture: null`.
 */
export function storeFixture(scenario, then) {
    return (project) => {
        const result = spawnSync(
            process.execPath,
            [join(REPO, 'bench/cli/store-fixture.mjs'), dirname(project), scenario],
            { encoding: 'utf8' },
        );
        if (result.status !== 0) {
            throw new Error(`store fixture ${scenario} failed: ${result.stderr}`);
        }
        then?.(project);
    };
}

/** A `storeFixture` follow-up: the project directory made read-only, so that a command fails at its first write there. */
export function readOnlyProject(project) {
    chmodSync(project, 0o555);
}

/** A `storeFixture` follow-up: the store's objects directory made read-only, which the store's authentication refuses. */
export function readOnlyObjects(project) {
    chmodSync(join(dirname(project), 'home/.local/share/erden/store/v1/objects'), 0o500);
}

/** A `storeFixture` follow-up: the store's registrations directory made read-only, which only the prune itself refuses. */
export function readOnlyRegistrations(project) {
    chmodSync(join(dirname(project), 'home/.local/share/erden/store/v1/registrations'), 0o500);
}

/** A `storeFixture` follow-up: the project install moved aside and a regular file put at `.erden`. */
export function installReplacedByFile(project) {
    renameSync(join(project, '.erden'), join(dirname(project), 'moved-install'));
    writeFileSync(join(project, '.erden'), 'x\n');
    chmodSync(join(project, '.erden'), 0o644);
}

/** A `frontEngines` edit: the front's SHACL engine binary altered at the same size, so its verification fails. */
export function alterShacl(packages) {
    alterInPlace(join(packages.shacl, 'bin/erden-shacl'));
}

/** A `frontEngines` edit: the front's SHACL engine binary removed. */
export function removeShacl(packages) {
    rmSync(join(packages.shacl, 'bin/erden-shacl'));
}

/**
 * A `storeFixture` follow-up for the `abandoned-download` scenario: its download stage made stale, every entry's
 * modification time an hour back (staleness is the newest one in the stage), so that an install reclaims it.
 */
export function staleStage(project) {
    const objects = join(dirname(project), 'home/.local/share/erden/store/v1/objects');
    const hourAgo = new Date(Date.now() - 3_600_000);
    function backdate(path) {
        if (lstatSync(path).isDirectory()) {
            for (const name of readdirSync(path)) {
                backdate(join(path, name));
            }
        }
        utimesSync(path, hourAgo, hourAgo);
    }
    for (const name of readdirSync(objects).filter((entry) => entry.includes('.stage-'))) {
        backdate(join(objects, name));
    }
}
