// The published bytes of third-party components, each verified against its lockfile checksum before it is used:
// - npm: the files of the package's tarball, whose SHA-512 must equal pnpm-lock.yaml's `integrity` (npmTarballs);
// - cargo (crates.io): the `.crate` archive in Cargo's download cache, whose SHA-256 must equal Cargo.lock's `checksum`;
// - cargo (git): the files of the locked commit, read from Cargo's git database by object id.
// Nothing here trusts a hash Erden computed itself: the reference is always the lockfile's.
import { execFileSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { existsSync, readFileSync, readdirSync } from 'node:fs';
import { homedir } from 'node:os';
import { join } from 'node:path';
import { gunzipSync } from 'node:zlib';

/** The regular files of a tar archive as a Map from path to bytes (ustar, GNU long names and pax paths). */
export function readTar(bytes) {
    const files = new Map();
    let offset = 0;
    let longName;
    let paxPath;
    function text(start, length) {
        const slice = bytes.subarray(start, start + length);
        const end = slice.indexOf(0);
        return slice.subarray(0, end === -1 ? length : end).toString('utf8');
    }
    while (offset + 512 <= bytes.length) {
        const header = bytes.subarray(offset, offset + 512);
        if (header.every((byte) => byte === 0)) {
            break;
        }
        const size = Number.parseInt(text(offset + 124, 12).trim() || '0', 8);
        const type = String.fromCharCode(header[156] || 48);
        const prefix = text(offset + 345, 155);
        const name = text(offset, 100);
        const body = bytes.subarray(offset + 512, offset + 512 + size);
        const path = paxPath ?? longName ?? (prefix === '' ? name : `${prefix}/${name}`);
        if (type === 'L') {
            longName = body.toString('utf8').replace(/\0+$/u, '');
        } else if (type === 'x') {
            const record = /(?:^|\n)\d+ path=([^\n]*)\n/u.exec(`\n${body.toString('utf8')}`);
            paxPath = record?.[1];
        } else {
            if (type === '0' || type === '7') {
                files.set(path, Buffer.from(body));
            }
            longName = undefined;
            paxPath = undefined;
        }
        offset += 512 + Math.ceil(size / 512) * 512;
    }
    return files;
}

/** `<algorithm>-<base64>` integrity of `bytes` (Subresource Integrity form, as pnpm-lock.yaml records it). */
export function integrityOf(bytes, algorithm = 'sha512') {
    return `${algorithm}-${createHash(algorithm).update(bytes).digest('base64')}`;
}

export function sha256(bytes) {
    return createHash('sha256').update(bytes).digest('hex');
}

/** The directory of the evaluator's own npm tarball cache in `source` (inside node_modules, never the home directory). */
export function npmCachePath(source) {
    return join(source, 'node_modules', '.cache', 'erden-third-party-ip', 'npm');
}

/** The cache file of a tarball: named by the hexadecimal SHA-512 of its bytes, which every read recomputes. */
function cacheFile(cache, integrity) {
    const match = /^sha512-([A-Za-z0-9+/]+={0,2})$/u.exec(integrity ?? '');
    if (match === null) {
        throw new Error(
            `the lockfile integrity ${String(integrity)} is not a SHA-512 (no other algorithm is accepted)`,
        );
    }
    return join(cache, `${Buffer.from(match[1], 'base64').toString('hex')}.tgz`);
}

/** The registry URL of `name`@`version`'s tarball: the lockfile's own `tarball`, else `<registry><name>/-/<base>-<version>.tgz`. */
export function tarballUrl(name, version, registry, resolution = {}) {
    if (typeof resolution.tarball === 'string') {
        return resolution.tarball;
    }
    const base = name.startsWith('@') ? name.split('/')[1] : name;
    return `${registry.replace(/\/?$/u, '/')}${name}/-/${base}-${version}.tgz`;
}

/**
 * The npm source of the evaluator: a package's published files are those of its tarball, whose SHA-512 must equal
 * pnpm-lock.yaml's `integrity`. The tarball is the only root of trust: the lockfile integrity is the SHA-512 of its
 * gzip stream, which no extracted file set can be recomputed into, so pnpm's store (extracted files, and an index
 * mapping names to them that nothing binds to the integrity) cannot stand in for it. Tarballs are read from `cache`
 * (`npmCachePath`), content-addressed by their SHA-512 and checked again on every read; `fetch(name, version,
 * integrity)` (fetch.mjs) may fill a missing one, and nothing else touches the network. Throws when a tarball is
 * missing or is not of its integrity.
 */
export function npmTarballs({ cache, fetch } = {}) {
    const memo = new Map();
    return {
        cache,
        files(name, version, integrity) {
            const key = `${integrity}\t${name}@${version}`;
            if (!memo.has(key)) {
                const path = cacheFile(cache, integrity);
                if (!existsSync(path)) {
                    if (fetch === undefined) {
                        throw new Error(
                            `the tarball of ${name}@${version} is not in ${cache} (node release/third-party-ip/fetch.mjs fetches it)`,
                        );
                    }
                    fetch(name, version, integrity, path);
                }
                const bytes = readFileSync(path);
                if (integrityOf(bytes) !== integrity) {
                    throw new Error(`the cached tarball of ${name}@${version} is not of its lockfile integrity`);
                }
                const files = new Map();
                for (const [inside, body] of readTar(gunzipSync(bytes))) {
                    // npm tarballs keep the package under one top directory (package/, or another name).
                    files.set(inside.split('/').slice(1).join('/'), body);
                }
                memo.set(key, files);
            }
            return memo.get(key);
        },
    };
}

/**
 * A source of verified crate files. `cargoHome` is Cargo's home (CARGO_HOME, default ~/.cargo), read only.
 * `files(item)` takes a `cargo metadata` package with its Cargo.lock `checksum`:
 * - a crates.io crate: the files of its `.crate` archive (prefix `name-version/` removed), verified by SHA-256;
 * - a git crate: the files of the repository at the locked commit, with the crate's directory, read from Cargo's git
 *   database (object ids are content hashes).
 */
export function crateSources({ cargoHome = process.env.CARGO_HOME ?? join(homedir(), '.cargo'), crateArchive } = {}) {
    const memo = new Map();
    function registryCrate(name, version, checksum) {
        if (crateArchive !== undefined) {
            const bytes = crateArchive(name, version);
            if (bytes !== undefined) {
                return bytes;
            }
        }
        const cacheRoot = join(cargoHome, 'registry', 'cache');
        for (const index of existsSync(cacheRoot) ? readdirSync(cacheRoot).sort() : []) {
            const path = join(cacheRoot, index, `${name}-${version}.crate`);
            if (existsSync(path)) {
                const bytes = readFileSync(path);
                if (sha256(bytes) === checksum) {
                    return bytes;
                }
            }
        }
        return undefined;
    }
    function gitFiles(item) {
        const commit = /#([0-9a-f]{40})$/u.exec(item.source)?.[1];
        const checkouts = join(cargoHome, 'git', 'checkouts');
        const relative = item.manifest_path.startsWith(checkouts)
            ? item.manifest_path.slice(checkouts.length + 1)
            : undefined;
        if (commit === undefined || relative === undefined) {
            throw new Error(`${item.name}@${item.version} is not a locked git checkout under ${checkouts}`);
        }
        const [repository, , ...rest] = relative.split('/');
        const crateDirectory = rest.slice(0, -1).join('/');
        const gitDir = join(cargoHome, 'git', 'db', repository);
        function git(...args) {
            return execFileSync('git', ['--git-dir', gitDir, ...args], { maxBuffer: 1 << 28 });
        }
        if (git('cat-file', '-t', commit).toString().trim() !== 'commit') {
            throw new Error(`${item.name}@${item.version}: commit ${commit} is not in ${gitDir}`);
        }
        const files = new Map();
        for (const line of git('ls-tree', '-r', '-z', commit).toString('utf8').split('\0').filter(Boolean)) {
            const [meta, path] = line.split('\t');
            const [, type, object] = meta.split(' ');
            if (type === 'blob') {
                files.set(path, { object });
            }
        }
        return {
            commit,
            crateDirectory,
            files,
            read: (path) => git('cat-file', 'blob', files.get(path).object),
        };
    }
    return {
        registry(name, version, checksum) {
            const key = `${name}@${version}@${checksum}`;
            if (!memo.has(key)) {
                const bytes = registryCrate(name, version, checksum);
                if (bytes === undefined) {
                    throw new Error(`no .crate of ${name}@${version} matches the Cargo.lock checksum ${checksum}`);
                }
                const files = new Map();
                for (const [path, content] of readTar(gunzipSync(bytes))) {
                    files.set(path.slice(path.indexOf('/') + 1), content);
                }
                memo.set(key, files);
            }
            return memo.get(key);
        },
        git(item) {
            const key = `${item.name}@${item.version}@${item.source}`;
            if (!memo.has(key)) {
                memo.set(key, gitFiles(item));
            }
            return memo.get(key);
        },
    };
}

/** The directory of the evaluator's cache of pinned Node.js archives in `source`. */
export function nodeCachePath(source) {
    return join(source, 'node_modules', '.cache', 'erden-third-party-ip', 'node');
}

/**
 * The Node.js executable release/node-runtime.json pins for `platform`: `{ sha256, version, file, bytes }`.
 * - A pin of an executable inside the archive (`executable`): from the archive in `cache`, whose size and SHA-256 must
 *   be the pin's (`fetch(url, path)` may fill a missing one, as fetch.mjs does); `bytes` the executable extracted from
 *   it, `sha256` theirs.
 * - A pin of an image's executable (`imageExecutable`, linux-arm64-musl: the digest-pinned image the musl archives
 *   build in): `sha256` the pin's, and no `bytes`; the build's own copy (facts/node) must have that SHA-256.
 * Throws when the archive is missing or not the pinned one, or the pin names no executable.
 */
export function pinnedNodeExecutable({ source, platform, cache = nodeCachePath(source), fetch }) {
    const runtime = JSON.parse(readFileSync(join(source, 'release', 'node-runtime.json'), 'utf8'));
    const pin = runtime.platforms[platform];
    if (pin !== undefined && pin.imageExecutable !== undefined) {
        const image = pin.imageExecutable;
        if (!/^sha256:[0-9a-f]{64}$/u.test(image.sha256 ?? '')) {
            throw new Error(`release/node-runtime.json pins no SHA-256 of the ${platform} image executable`);
        }
        return {
            sha256: image.sha256.slice('sha256:'.length),
            version: runtime.version,
            file: `${image.image}:${image.path}`,
            bytes: undefined,
        };
    }
    if (pin === undefined || typeof pin.executable !== 'string') {
        throw new Error(
            `release/node-runtime.json gives no executable inside the ${platform} archive to verify against`,
        );
    }
    const archive = join(cache, pin.file);
    if (!existsSync(archive)) {
        if (fetch === undefined) {
            throw new Error(
                `the pinned ${pin.file} is not in ${cache} (node release/third-party-ip/fetch.mjs fetches it)`,
            );
        }
        fetch(`${(pin.baseUrl ?? runtime.baseUrl).replace(/\/?$/u, '/')}${pin.file}`, archive);
    }
    const bytes = readFileSync(archive);
    if (bytes.length !== pin.bytes || `sha256:${sha256(bytes)}` !== pin.sha256) {
        throw new Error(`the cached ${pin.file} is not the archive release/node-runtime.json pins`);
    }
    const top = pin.file.replace(/\.(?:tar\.xz|tar\.gz|zip)$/u, '');
    const flag = pin.file.endsWith('.tar.xz') ? '-xJOf' : pin.file.endsWith('.tar.gz') ? '-xzOf' : '-xOf';
    const executable = execFileSync('tar', [flag, archive, `${top}/${pin.executable}`], { maxBuffer: 1 << 30 });
    return { sha256: sha256(executable), version: runtime.version, file: pin.file, bytes: executable };
}
