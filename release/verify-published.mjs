// Checks a published release as a user meets it, on the platform it runs on: downloads the install script, SHA256SUMS
// and this platform's archives (the .tar.gz and .tar.xz on Linux and macOS, the .zip on Windows) from the release
// itself, checks the digests, installs with the script over the network, runs `erden --version`, `erden doctor` and
// an offline `erden check` of the demo in a fresh directory, and reads the live registry through the installed CLI.
// It installs each downloaded archive again offline (`--archive`) and runs `erden --version` from it. Then it requires
// the install script to refuse a changed and a truncated archive, leaving nothing installed. It changes nothing on the
// registry.
//
// `--platform linux-x64-musl` (or linux-arm64-musl, on an arm64 host) checks the musl archive the same way inside the
// pinned Alpine image with libstdc++ (test-install.mjs builds it): the install over the network, `erden --version`,
// `erden doctor`, the offline check of the demo and the two refusals. The registry reads are left to the glibc run.
//
// Usage: node release/verify-published.mjs --tag v<version> [--platform <linux-x64-musl|linux-arm64-musl>]
import { spawnSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { cpSync, existsSync, mkdirSync, mkdtempSync, readFileSync, realpathSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { parseArgs } from 'node:util';

import { RELEASE_PLATFORMS } from './lib/platforms.mjs';
import { containerArguments } from './test-install.mjs';

const REPOSITORY = 'https://github.com/erden-sh/erden/releases/download';
const USER_AGENT = 'erden-release-verify/1';
const REGISTRY = 'https://registry.erden.sh';

const repository = resolve(import.meta.dirname, '..');

function platformName() {
    const name = `${process.platform}-${process.arch}`;
    if (!['linux-x64', 'linux-arm64', 'darwin-arm64', 'win32-x64'].includes(name)) {
        throw new Error(`Erden releases no archive for ${name}`);
    }
    return name;
}

async function download(url) {
    const response = await fetch(url, { headers: { 'user-agent': USER_AGENT } });
    if (!response.ok) {
        throw new Error(`${url} answered ${String(response.status)}`);
    }
    return Buffer.from(await response.arrayBuffer());
}

function sha256(bytes) {
    return createHash('sha256').update(bytes).digest('hex');
}

/** The asset's digest in SHA256SUMS, refusing an asset the file does not list or lists with other bytes. */
function assertListed(sums, name, bytes) {
    const line = sums
        .trim()
        .split('\n')
        .find((entry) => entry.endsWith(`  ${name}`));
    if (line === undefined) {
        throw new Error(`SHA256SUMS does not list ${name}`);
    }
    if (line.slice(0, 64) !== sha256(bytes)) {
        throw new Error(`${name} is not the file SHA256SUMS lists`);
    }
}

function installArguments(script, archive) {
    if (process.platform === 'win32') {
        return [
            'powershell',
            [
                '-NoProfile',
                '-ExecutionPolicy',
                'Bypass',
                '-File',
                script,
                ...(archive === undefined ? [] : ['-Archive', archive]),
            ],
        ];
    }
    return ['sh', [script, ...(archive === undefined ? [] : ['--archive', archive])]];
}

/** A home directory for one install, with the variables each platform's script and CLI read. */
function homeEnvironment(home) {
    return {
        ...process.env,
        HOME: home,
        USERPROFILE: home,
        LOCALAPPDATA: join(home, 'AppData', 'Local'),
        DO_NOT_TRACK: '1',
    };
}

function installedTarget(home, version) {
    return process.platform === 'win32'
        ? join(home, 'AppData', 'Local', 'Programs', 'Erden', version)
        : join(home, '.local', 'share', 'erden', version);
}

function erdenCommand(home, version, args) {
    if (process.platform === 'win32') {
        // The single executable; releases from before it ran through bin\\erden.cmd.
        const executable = join(installedTarget(home, version), 'bin', 'erden.exe');
        if (existsSync(executable)) {
            return [executable, args];
        }
        return [
            process.env.ComSpec ?? 'cmd.exe',
            // `/s /c` takes off the outer quotes; each part keeps its own, for paths with spaces.
            [
                '/d',
                '/s',
                '/c',
                `""${join(installedTarget(home, version), 'bin', 'erden.cmd')}" ${args.map((arg) => `"${arg}"`).join(' ')}"`,
            ],
        ];
    }
    return [join(home, '.local', 'bin', 'erden'), args];
}

/** The steps of the musl check, run in the Alpine container as a user; $1 is the archive file name. */
const MUSL_STEPS = `set -eu
mkdir -p "$HOME"
sh /in/install.sh --no-modify-path
erden="$HOME/.local/bin/erden"
echo "version $("$erden" --version)"
# The single executable the native front runs (a release with a front only) answers a command the front hands it.
single="$HOME/.local/share/erden/$2/lib/erden-node"
if [ -e "$single" ]; then
    echo "single-version $("$single" --version)"
fi
echo "doctor $("$erden" doctor --json | tr '\\n' ' ')"
work=$(mktemp -d)
cp -R /in/demo "$work/demo"
(cd "$work" && echo "check $("$erden" check demo --offline --json | tr '\\n' ' ')")
for name in changed truncated; do
    home=$(mktemp -d)
    if HOME="$home" sh /in/install.sh --no-modify-path --archive "/in/$name-$1" > "$home.out" 2>&1; then
        echo "refused-$name no"
    elif [ -e "$home/.local/share/erden/$2" ]; then
        echo "refused-$name left-behind"
    else
        echo "refused-$name $(head -n 1 "$home.out")"
    fi
done
`;

async function verifyMusl(values) {
    const version = values.tag.replace(/^v/u, '');
    const platform = values.platform;
    if (RELEASE_PLATFORMS[platform]?.libc !== 'musl') {
        throw new Error(`--platform names a musl platform, not ${String(platform)}`);
    }
    const base = `${REPOSITORY}/${values.tag}`;
    const work = mkdtempSync(join(realpathSync.native(tmpdir()), 'erden-vp-'));
    const archiveName = `erden-${version}-${platform}.tar.gz`;
    const sums = (await download(`${base}/SHA256SUMS`)).toString('utf8');
    const script = await download(`${base}/install.sh`);
    const archive = await download(`${base}/${archiveName}`);
    assertListed(sums, 'install.sh', script);
    assertListed(sums, archiveName, archive);
    console.log(`${archiveName}: ${String(archive.byteLength)} bytes, sha256:${sha256(archive)}, listed`);
    const input = join(work, 'in');
    mkdirSync(input);
    writeFileSync(join(input, 'install.sh'), script);
    cpSync(join(repository, 'examples/erden-demo'), join(input, 'demo'), { recursive: true });
    const middle = Math.floor(archive.byteLength / 2);
    const changed = Buffer.from(archive);
    changed[middle] ^= 1;
    writeFileSync(join(input, `changed-${archiveName}`), changed);
    writeFileSync(join(input, `truncated-${archiveName}`), archive.subarray(0, middle));
    writeFileSync(join(input, 'steps.sh'), MUSL_STEPS);
    // The install downloads the archive itself, as a user's does, so this container has the network.
    const container = containerArguments(platform, false);
    const child = spawnSync(
        'docker',
        [
            'run',
            '--rm',
            ...container.platform,
            '--user',
            '1000:1000',
            '--env',
            'HOME=/tmp/home',
            '--env',
            'DO_NOT_TRACK=1',
            '--volume',
            `${input}:/in:ro`,
            container.image,
            'sh',
            '/in/steps.sh',
            archiveName,
            version,
        ],
        { encoding: 'utf8', maxBuffer: 1 << 26 },
    );
    if (child.status !== 0) {
        throw new Error(`The ${platform} check failed (${String(child.status)}):\n${child.stderr}${child.stdout}`);
    }
    const lines = Object.fromEntries(
        child.stdout
            .trim()
            .split('\n')
            .map((line) => [line.slice(0, line.indexOf(' ')), line.slice(line.indexOf(' ') + 1)]),
    );
    if (lines.version !== version) {
        throw new Error(`erden --version says ${String(lines.version)}, not ${version}`);
    }
    if (lines['single-version'] !== undefined && lines['single-version'] !== version) {
        throw new Error(`lib/erden-node --version says ${lines['single-version']}, not ${version}`);
    }
    const doctor = JSON.parse(lines.doctor ?? '{}');
    for (const engine of [doctor.reasoner, doctor.shaclEngine]) {
        if (engine?.availability !== 'available' || engine.selfTest?.status !== 'passed') {
            throw new Error(`erden doctor did not verify an engine: ${JSON.stringify(engine)}`);
        }
    }
    if (JSON.parse(lines.check ?? '{}').outcome !== 'passed') {
        throw new Error(`erden check on the demo: ${String(lines.check).slice(0, 2000)}`);
    }
    for (const name of ['changed', 'truncated']) {
        const refusal = lines[`refused-${name}`] ?? '';
        if (!refusal.startsWith('erden install: ')) {
            throw new Error(`The install script did not refuse a ${name} archive cleanly: ${refusal}`);
        }
        console.log(`${name} archive refused: ${refusal}`);
    }
    console.log(
        `erden doctor: ${String(doctor.outcome)}; ${String(doctor.reasoner.actualPlatformPackage)}, ${String(doctor.shaclEngine.actualPlatformPackage)}`,
    );
    console.log(`${platform}: the published release verified`);
}

function main(values) {
    if (values.platform !== undefined) {
        return verifyMusl(values);
    }
    return (async () => {
        const version = values.tag.replace(/^v/u, '');
        const platform = platformName();
        const base = `${REPOSITORY}/${values.tag}`;
        // The native real path expands a Windows 8.3 short name, which `erden init` refuses as an aliased parent. The
        // short prefix keeps the Windows install, extracted under home\AppData\Local, within the 260-character limit.
        const work = mkdtempSync(join(realpathSync.native(tmpdir()), 'erden-vp-'));
        const scriptName = process.platform === 'win32' ? 'install.ps1' : 'install.sh';
        const archiveNames = (process.platform === 'win32' ? ['zip'] : ['tar.gz', 'tar.xz']).map(
            (format) => `erden-${version}-${platform}.${format}`,
        );
        const sums = (await download(`${base}/SHA256SUMS`)).toString('utf8');
        const script = await download(`${base}/${scriptName}`);
        assertListed(sums, scriptName, script);
        const archives = [];
        for (const name of archiveNames) {
            const bytes = await download(`${base}/${name}`);
            assertListed(sums, name, bytes);
            const path = join(work, name);
            writeFileSync(path, bytes);
            archives.push({ name, bytes, path });
            console.log(`${name}: ${String(bytes.byteLength)} bytes, sha256:${sha256(bytes)}, listed`);
        }
        const [{ name: archiveName, bytes: archive }] = archives;
        const scriptPath = join(work, scriptName);
        writeFileSync(scriptPath, script);

        const home = join(work, 'home');
        mkdirSync(home);
        const environment = homeEnvironment(home);
        function must(command, args, options = {}) {
            const child = spawnSync(command, args, {
                encoding: 'utf8',
                env: environment,
                maxBuffer: 1 << 26,
                windowsHide: true,
                windowsVerbatimArguments: command.toLowerCase().endsWith('cmd.exe'),
                ...options,
            });
            if (child.status !== 0) {
                throw new Error(
                    `${command} ${args.join(' ')} failed (${String(child.status)}):\n${child.stderr}${child.stdout}`,
                );
            }
            return child.stdout;
        }
        function erden(args, options) {
            return must(...erdenCommand(home, version, args), options);
        }

        must(...installArguments(scriptPath));
        const reported = erden(['--version']).trim();
        if (reported !== version) {
            throw new Error(`erden --version says ${reported}, not ${version}`);
        }
        console.log(`erden --version: ${reported}`);
        // On Unix, `erden --version` is the native front's own answer; the single executable it runs answers too.
        const single = join(installedTarget(home, version), 'lib', 'erden-node');
        if (process.platform !== 'win32' && existsSync(single)) {
            const singleVersion = must(single, ['--version']).trim();
            if (singleVersion !== version) {
                throw new Error(`lib/erden-node --version says ${singleVersion}, not ${version}`);
            }
            console.log(`lib/erden-node --version: ${singleVersion}`);
        }

        const doctor = JSON.parse(erden(['doctor', '--json']));
        for (const engine of [doctor.reasoner, doctor.shaclEngine]) {
            if (
                engine.availability !== 'available' ||
                engine.selfTest.status !== 'passed' ||
                engine.actualPlatformPackage === 'source-build'
            ) {
                throw new Error(`erden doctor did not verify an engine: ${JSON.stringify(engine)}`);
            }
        }
        console.log(
            `erden doctor: ${doctor.outcome}; ${doctor.reasoner.actualPlatformPackage}, ${doctor.shaclEngine.actualPlatformPackage}`,
        );

        const fresh = join(work, 'fresh');
        mkdirSync(fresh);
        cpSync(join(repository, 'examples/erden-demo'), join(fresh, 'demo'), { recursive: true });
        const check = JSON.parse(erden(['check', 'demo', '--offline', '--json'], { cwd: fresh }));
        if (check.outcome !== 'passed') {
            throw new Error(`erden check on the demo: ${JSON.stringify(check).slice(0, 2000)}`);
        }
        console.log('erden check demo --offline: passed');

        // The hosted registry's public search, then the installed CLI's own read of an alias nothing has published.
        const searchResponse = await fetch(`${REGISTRY}/api/v1/registry/search?q=erden`, {
            headers: { accept: 'application/json', 'user-agent': USER_AGENT },
        });
        if (searchResponse.status !== 200) {
            throw new Error(`The registry search answered ${String(searchResponse.status)}`);
        }
        console.log(`registry search: ${JSON.stringify(await searchResponse.json()).slice(0, 200)}`);
        const project = join(work, 'project');
        erden(['init', project, '--json'], { cwd: work });
        const manifest = JSON.parse(readFileSync(join(project, 'erden.config.json'), 'utf8'));
        if (manifest.registry !== REGISTRY) {
            throw new Error(`erden init wrote the registry ${String(manifest.registry)}`);
        }
        // The CLI reports any failed resolution alike, so the registry itself says this alias is absent.
        const alias = '@erden-release-check/absent';
        const absent = await fetch(`${REGISTRY}/api/v1/registry/layers?alias=${encodeURIComponent(alias)}`, {
            headers: { accept: 'application/json', 'user-agent': USER_AGENT },
        });
        if (absent.status !== 404) {
            throw new Error(`The registry answered ${String(absent.status)} for an absent alias`);
        }
        const [addCommand, addArguments] = erdenCommand(home, version, ['add', `${alias}@1.0.0`, '--json']);
        const add = spawnSync(addCommand, addArguments, {
            cwd: project,
            encoding: 'utf8',
            env: environment,
            windowsHide: true,
            windowsVerbatimArguments: addCommand.toLowerCase().endsWith('cmd.exe'),
        });
        if (add.status !== 3 || !`${add.stdout}${add.stderr}`.includes('PROJECT_DEPENDENCIES_RESOLUTION_FAILED')) {
            throw new Error(`erden add of an absent alias: ${String(add.status)}\n${add.stderr}${add.stdout}`);
        }
        console.log('erden add of an absent alias: the live registry answered not found');

        // Each archive installs offline too, in a home of its own.
        for (const { name, path } of archives) {
            const offlineHome = join(work, `offline-${name}`);
            mkdirSync(offlineHome);
            const offline = spawnSync(...installArguments(scriptPath, path), {
                encoding: 'utf8',
                env: homeEnvironment(offlineHome),
                windowsHide: true,
            });
            if (offline.status !== 0) {
                throw new Error(`The install script refused ${name}: ${offline.stderr}${offline.stdout}`);
            }
            const [command, args] = erdenCommand(offlineHome, version, ['--version']);
            const offlineVersion = spawnSync(command, args, {
                encoding: 'utf8',
                env: homeEnvironment(offlineHome),
                windowsHide: true,
                windowsVerbatimArguments: command.toLowerCase().endsWith('cmd.exe'),
            });
            if (offlineVersion.status !== 0 || offlineVersion.stdout.trim() !== version) {
                throw new Error(`erden --version from ${name}: ${offlineVersion.stderr}${offlineVersion.stdout}`);
            }
            console.log(`${name} installed offline: erden --version ${version}`);
        }

        // The script carries the digests: a changed or short archive must be refused and leave nothing installed.
        const middle = Math.floor(archive.byteLength / 2);
        const changed = Buffer.from(archive);
        changed[middle] ^= 1;
        for (const [name, bytes] of [
            ['changed', changed],
            ['truncated', archive.subarray(0, middle)],
        ]) {
            const refusedHome = join(work, `refused-${name}`);
            mkdirSync(refusedHome);
            const bad = join(work, `${name}-${archiveName}`);
            writeFileSync(bad, bytes);
            const [command, args] = installArguments(scriptPath, bad);
            const refused = spawnSync(command, args, {
                encoding: 'utf8',
                env: homeEnvironment(refusedHome),
                windowsHide: true,
            });
            if (refused.status === 0) {
                throw new Error(`The install script accepted a ${name} archive`);
            }
            if (existsSync(installedTarget(refusedHome, version))) {
                throw new Error(`The install script left an install behind after refusing a ${name} archive`);
            }
            console.log(`${name} archive refused: ${(refused.stderr || refused.stdout).trim().split('\n')[0]}`);
        }
        console.log(`${platform}: the published release verified`);
    })();
}

const { values } = parseArgs({ options: { tag: { type: 'string' }, platform: { type: 'string' } } });
if (values.tag === undefined || !/^v\d+\.\d+\.\d+(?:-rc\.\d+)?$/u.test(values.tag)) {
    throw new Error('Usage: verify-published.mjs --tag v<version>');
}
await main(values);
