// First, before anything else loads: an environment built from scratch and a temporary home, so that neither this
// script nor what it runs touches this user's Erden store, caches or settings (scripts/lib/isolate-first.mjs).
import '../../scripts/lib/isolate-first.mjs';
import { spawnSync } from 'node:child_process';
import { mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { dirname, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

import { packExactVersion } from '../../scripts/lib/exact-pack.mjs';
import { skipUntilReasonerRelease } from '../../scripts/lib/reasoner-release.mjs';
import { cleanupTestTempRoot, makeTestTempRoot } from '../../scripts/lib/test-temp-root.mjs';

import { REASONER_TOOL } from './src/index.js';

const PNPM_VERSION = '12.21.0';

skipUntilReasonerRelease(`reasoner clean install (${String(process.argv[2])})`);

const mode = process.argv[2];
const modes = new Set(['current', 'current-pnpm', 'linux-container', 'linux-container-pnpm']);
if (!modes.has(mode)) {
    throw new Error('Expected current, current-pnpm, linux-container, or linux-container-pnpm');
}
const usesPnpm = mode.endsWith('-pnpm');
const usesContainer = mode.startsWith('linux-container');

const root = resolve(dirname(fileURLToPath(import.meta.url)), '..', '..');
const temporary = makeTestTempRoot('erden-reasoner-clean-install-');
const artifacts = resolve(temporary, 'artifacts');
mkdirSync(artifacts);

function run(command, args, options = {}) {
    const child = spawnSync(command, args, { encoding: 'utf8', stdio: 'pipe', ...options });
    if (child.status !== 0) {
        throw new Error(`${command} failed:\n${child.stdout ?? ''}\n${child.stderr ?? ''}`);
    }
    return child.stdout;
}
function runPackageManager(command, args, cwd) {
    return process.platform === 'win32'
        ? run(process.env.ComSpec ?? 'cmd.exe', ['/d', '/s', '/c', `${command} ${args.join(' ')}`], { cwd })
        : run(command, args, { cwd });
}

/**
 * The committed lockfile's first document, which pins pnpm itself by integrity. pnpm 11 and later record it in a
 * project that pins pnpm, and an offline install has no registry metadata to resolve it from.
 */
function pnpmLockfileHeader() {
    const text = readFileSync(resolve(root, 'pnpm-lock.yaml'), 'utf8');
    const end = text.indexOf('\n---\n', 4);
    if (!text.startsWith('---\n') || end < 0 || !text.slice(0, end).includes(`\n  pnpm@${PNPM_VERSION}:\n`)) {
        throw new Error(`pnpm-lock.yaml does not begin with the pnpm ${PNPM_VERSION} document`);
    }
    return text.slice(0, end + 5);
}

try {
    packExactVersion(resolve(root, 'reasoner/distribution'), artifacts);
    // Every platform package the resolver depends on, the unminted ones too (without a binary), so an offline install
    // never looks one up in a registry.
    for (const directory of [
        'darwin-arm64',
        'linux-arm64-gnu',
        'linux-arm64-musl',
        'linux-x64-gnu',
        'linux-x64-musl',
        'win32-x64-msvc',
    ]) {
        packExactVersion(resolve(root, `reasoner/${directory}`), artifacts);
    }
    const packageJson = {
        name: 'erden-reasoner-clean-install-fixture',
        version: '0.0.0',
        private: true,
        type: 'module',
        packageManager: `pnpm@${PNPM_VERSION}`,
        dependencies: {
            '@erden/reasoner-distribution': `file:artifacts/erden-reasoner-distribution-${REASONER_TOOL.version}.tgz`,
        },
        optionalDependencies: {
            '@erden/reasoner-darwin-arm64': `file:artifacts/erden-reasoner-darwin-arm64-${REASONER_TOOL.version}.tgz`,
            '@erden/reasoner-linux-arm64-gnu': `file:artifacts/erden-reasoner-linux-arm64-gnu-${REASONER_TOOL.version}.tgz`,
            '@erden/reasoner-linux-arm64-musl': `file:artifacts/erden-reasoner-linux-arm64-musl-${REASONER_TOOL.version}.tgz`,
            '@erden/reasoner-linux-x64-gnu': `file:artifacts/erden-reasoner-linux-x64-gnu-${REASONER_TOOL.version}.tgz`,
            '@erden/reasoner-linux-x64-musl': `file:artifacts/erden-reasoner-linux-x64-musl-${REASONER_TOOL.version}.tgz`,
            '@erden/reasoner-win32-x64-msvc': `file:artifacts/erden-reasoner-win32-x64-msvc-${REASONER_TOOL.version}.tgz`,
        },
    };
    writeFileSync(resolve(temporary, 'package.json'), `${JSON.stringify(packageJson, null, 2)}\n`);
    if (usesPnpm) {
        writeFileSync(resolve(temporary, 'pnpm-lock.yaml'), pnpmLockfileHeader());
    }

    if (!usesContainer) {
        const expected = {
            'win32:x64': 'windows',
            'linux:x64': 'linux',
            'linux:arm64': 'linux-arm64',
            'darwin:arm64': 'darwin-arm64',
        }[`${process.platform}:${process.arch}`];
        if (expected === undefined) {
            throw new Error('Current clean install requires Windows x64, Linux x64 or arm64, or macOS arm64');
        }
        const install = usesPnpm
            ? runPackageManager('pnpm', ['install', '--offline', '--ignore-scripts'], temporary)
            : runPackageManager(
                  'npm',
                  ['install', '--offline', '--ignore-scripts', '--no-audit', '--no-fund', '--package-lock=false'],
                  temporary,
              );
        if (usesPnpm && !install.includes(`pnpm v${PNPM_VERSION}`)) {
            throw new Error(`pnpm ${PNPM_VERSION} was not used`);
        }
        const verified = run(
            process.execPath,
            [
                resolve(root, 'reasoner/distribution/verify-clean-install.mjs'),
                expected,
                usesPnpm ? 'may-be-present' : 'must-be-absent',
            ],
            { cwd: temporary },
        );
        process.stdout.write(install);
        process.stdout.write(verified);
    } else {
        const image = 'node:26.15.1-bookworm@sha256:46b1474ea201f33d5e7e48161021d9951de265d886ec0e638ebfb430ac3e84be';
        const mountFixture = `type=bind,source=${temporary},target=/fixture`;
        const mountRepository = `type=bind,source=${root},target=/repo,readonly`;
        for (const directory of ['.home', '.npm-cache']) {
            mkdirSync(resolve(temporary, directory), { mode: 0o700 });
        }
        const user =
            typeof process.getuid === 'function' && typeof process.getgid === 'function'
                ? ['--user', `${String(process.getuid())}:${String(process.getgid())}`]
                : [];
        const environment = ['--env', 'HOME=/fixture/.home', '--env', 'npm_config_cache=/fixture/.npm-cache'];
        const pnpmPlatform = { x64: 'linux-x64', arm64: 'linux-arm64' }[process.arch];
        if (usesPnpm) {
            if (pnpmPlatform === undefined) {
                throw new Error('The pnpm container clean install requires Linux x64 or arm64');
            }
            // Node.js 25 and later ship no Corepack, so the image has none. pnpm 12 is a native executable from a
            // package per platform: the host packs the pinned one, and the container, which has no network, unpacks
            // and runs it.
            runPackageManager(
                'npm',
                ['pack', '--silent', '--pack-destination', temporary, `@pnpm/exe.${pnpmPlatform}@${PNPM_VERSION}`],
                root,
            );
        }
        const install = usesPnpm
            ? `mkdir -p /fixture/.pnpm && tar -xzf /fixture/pnpm-exe.${String(pnpmPlatform)}-${PNPM_VERSION}.tgz --strip-components=1 -C /fixture/.pnpm && test "$(/fixture/.pnpm/pnpm --version)" = ${PNPM_VERSION} && /fixture/.pnpm/pnpm install --offline --ignore-scripts`
            : 'npm install --offline --ignore-scripts --no-audit --no-fund --package-lock=false';
        const policy = usesPnpm ? 'may-be-present' : 'must-be-absent';
        const command = `${install} && node /repo/reasoner/distribution/verify-clean-install.mjs linux ${policy} && node /repo/reasoner/distribution/verify-linux-integrity-failures.mjs`;
        const verified = run('docker', [
            'run',
            '--rm',
            '--network',
            'none',
            ...user,
            ...environment,
            '--mount',
            mountFixture,
            '--mount',
            mountRepository,
            '--workdir',
            '/fixture',
            image,
            'sh',
            '-c',
            command,
        ]);
        process.stdout.write(verified);
    }
} finally {
    cleanupTestTempRoot(temporary);
}
