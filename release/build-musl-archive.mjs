// Builds a musl CLI archive (linux-x64-musl or linux-arm64-musl) on a glibc Linux host of the same architecture, by
// running build-cli-archive.mjs inside the pinned Node.js Alpine image: a fresh clone of the commit is installed from the
// lockfile there, so the workspace, the deployed packages and the smoke run are musl ones, as a user's Alpine machine
// has them. The inputs are checked against their pins by build-cli-archive.mjs, as on every platform. It runs as this
// host's user, never as root. linux-arm64-musl's Node.js is this image's own /usr/local/bin/node (release/node-runtime.json
// imageExecutable; --node is then the official source tarball, for its LICENSE): the unofficial-builds one is not
// position-independent, and postject cannot inject a single-executable blob into it.
//
// The image runs natively; `--allow-emulation` lets a local rehearsal run the other architecture under QEMU, which a
// mint never does.
//
// The native front (bin/erden) comes in built, as --front with its build record (release/build-front.mjs builds it in
// the pinned Rust Alpine image), so this Node.js image needs no Rust.
//
// Usage: node release/build-musl-archive.mjs --platform <linux-x64-musl|linux-arm64-musl> --node <pinned archive>
//            --reasoner <binary> --shacl <binary> --front <binary> --front-record <record> --out <directory>
//            [--commit <sha>] [--allow-emulation]
import { execFileSync, spawnSync } from 'node:child_process';
import { copyFileSync, mkdirSync, mkdtempSync, realpathSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { parseArgs } from 'node:util';

import { builderCpus, nicedShell } from './lib/builder.mjs';
import { RELEASE_PLATFORMS } from './lib/platforms.mjs';

const repository = resolve(import.meta.dirname, '..');

/** Node.js 26.15.1 on Alpine 3.24 (the version in .node-version), by its multi-platform index digest. */
export const MUSL_BUILD_IMAGE = 'node@sha256:dd6f241b9c59c6b93629e3b597f4581a834bce342b9834a68cd6cb264abe113f';

const DOCKER_PLATFORMS = Object.freeze({ x64: 'linux/amd64', arm64: 'linux/arm64' });

function main() {
    const { values } = parseArgs({
        options: {
            platform: { type: 'string' },
            node: { type: 'string' },
            reasoner: { type: 'string' },
            shacl: { type: 'string' },
            front: { type: 'string' },
            'front-record': { type: 'string' },
            out: { type: 'string' },
            commit: { type: 'string', default: 'HEAD' },
            'allow-emulation': { type: 'boolean', default: false },
        },
    });
    for (const name of ['platform', 'node', 'reasoner', 'shacl', 'front', 'front-record', 'out']) {
        if (values[name] === undefined) {
            throw new Error(`--${name} is required`);
        }
    }
    const platform = RELEASE_PLATFORMS[values.platform];
    if (platform?.libc !== 'musl') {
        throw new Error(`${values.platform} is not a musl release platform`);
    }
    if (process.platform !== 'linux' || (process.arch !== platform.cpu && !values['allow-emulation'])) {
        throw new Error(`${values.platform} builds only on a Linux ${platform.cpu} host (no emulation)`);
    }
    const commit = execFileSync('git', ['-C', repository, 'rev-parse', '--verify', `${values.commit}^{commit}`], {
        encoding: 'utf8',
    }).trim();
    // A runtime that takes its executable from an image (linux-arm64-musl) must name the image this build runs in.
    const runtime = JSON.parse(
        execFileSync('git', ['-C', repository, 'show', `${commit}:release/node-runtime.json`], { encoding: 'utf8' }),
    ).platforms[values.platform];
    if (runtime.imageExecutable !== undefined && runtime.imageExecutable.image !== MUSL_BUILD_IMAGE) {
        throw new Error(
            `release/node-runtime.json takes ${values.platform}'s Node.js from ${runtime.imageExecutable.image}, not the build image ${MUSL_BUILD_IMAGE}`,
        );
    }
    const out = resolve(values.out);
    mkdirSync(out, { recursive: true });
    const work = mkdtempSync(join(realpathSync.native(tmpdir()), 'erden-musl-archive-'));
    try {
        // A clone holds its own object store, so it works inside the container wherever this checkout's .git is.
        execFileSync('git', ['clone', '--quiet', '--no-checkout', '--no-local', repository, join(work, 'source')]);
        execFileSync('git', ['-C', join(work, 'source'), 'checkout', '--quiet', '--detach', commit]);
        const inputs = join(work, 'inputs');
        mkdirSync(inputs);
        const nodeName = values.node.split('/').at(-1);
        copyFileSync(resolve(values.node), join(inputs, nodeName));
        copyFileSync(resolve(values.reasoner), join(inputs, 'erden-reasoner'));
        copyFileSync(resolve(values.shacl), join(inputs, 'erden-shacl'));
        copyFileSync(resolve(values.front), join(inputs, 'erden-front'));
        copyFileSync(resolve(values['front-record']), join(inputs, 'erden-front.json'));
        const owner = `${String(process.getuid())}:${String(process.getgid())}`;
        // The pinned image with what build-cli-archive.mjs runs besides Node.js added: Git, which exports the commit,
        // binutils' strip, which strips the single executable's Node.js, and xz, which writes the .tar.xz.
        const image = `erden-musl-builder:${MUSL_BUILD_IMAGE.slice(-12)}-sea-${platform.cpu}`;
        const prepared = spawnSync(
            'docker',
            ['build', '--quiet', '--platform', DOCKER_PLATFORMS[platform.cpu], '--tag', image, '-'],
            { input: `FROM ${MUSL_BUILD_IMAGE}\nRUN apk add --no-cache git binutils xz\n`, encoding: 'utf8' },
        );
        if (prepared.status !== 0) {
            throw new Error(`Could not prepare the musl builder image: ${prepared.stderr}`);
        }
        mkdirSync(join(work, 'user', 'bin'), { recursive: true });
        // build-cli-archive.mjs runs pnpm by name. Node.js 25 and later ship no Corepack, so the image has none: the
        // pnpm that packageManager names is its native musl executable, from its npm package, unpacked onto the PATH.
        const pnpmVersion = packageManagerVersion(commit);
        const pnpmPackage = `@pnpm/exe.linux-${platform.cpu}-musl`;
        const script = [
            'set -eu',
            'cd /work/user',
            `npm pack --silent ${pnpmPackage}@${pnpmVersion} > /dev/null`,
            'mkdir pnpm-exe',
            `tar -xzf pnpm-exe.linux-${platform.cpu}-musl-${pnpmVersion}.tgz -C pnpm-exe`,
            'ln -s ../pnpm-exe/package/pnpm bin/pnpm',
            `test "$(pnpm --version)" = ${pnpmVersion}`,
            'cd /work/source',
            'pnpm install --frozen-lockfile --ignore-scripts',
            `node release/build-cli-archive.mjs --node "/work/inputs/${nodeName}" --reasoner /work/inputs/erden-reasoner --shacl /work/inputs/erden-shacl --front /work/inputs/erden-front --front-record /work/inputs/erden-front.json --out /out --commit ${commit}`,
        ].join('\n');
        // As this host's user, as the other platforms build: as root, tar would keep the exported files'
        // group-writable modes, which the CLI refuses in a project, and the smoke run would fail.
        const child = spawnSync(
            'docker',
            [
                'run',
                '--rm',
                '--platform',
                DOCKER_PLATFORMS[platform.cpu],
                '--memory',
                '8g',
                '--memory-swap',
                '8g',
                '--cpus',
                builderCpus(),
                '--user',
                owner,
                '--env',
                'HOME=/work/user',
                '--env',
                'PATH=/work/user/bin:/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin',
                '--env',
                'DO_NOT_TRACK=1',
                '--mount',
                `type=bind,source=${work},target=/work`,
                '--mount',
                `type=bind,source=${out},target=/out`,
                image,
                ...nicedShell(script),
            ],
            { stdio: 'inherit' },
        );
        if (child.status !== 0) {
            throw new Error(`The ${values.platform} archive build failed (${String(child.status)})`);
        }
    } finally {
        rmSync(work, { recursive: true, force: true, maxRetries: 5 });
    }
}

/** The pnpm version the commit's package.json pins (`packageManager: pnpm@<version>`). */
function packageManagerVersion(commit) {
    const { packageManager } = JSON.parse(
        execFileSync('git', ['-C', repository, 'show', `${commit}:package.json`], { encoding: 'utf8' }),
    );
    const match = /^pnpm@(\d+\.\d+\.\d+)$/u.exec(String(packageManager));
    if (match === null) {
        throw new Error(`package.json's packageManager is not pnpm@<version>: ${String(packageManager)}`);
    }
    return match[1];
}

if (import.meta.main) {
    main();
}
