// The published bytes of third-party components, each verified against its lockfile checksum before it is used:
// - npm: the package's files in the pnpm store, found by pnpm-lock.yaml's `integrity` (pnpm verified the tarball
//   against it when it downloaded it) and each checked against the SHA-512 the store indexes it by;
// - cargo (crates.io): the `.crate` archive in Cargo's download cache, whose SHA-256 must equal Cargo.lock's `checksum`;
// - cargo (git): the files of the locked commit, read from Cargo's git database by object id.
// Nothing here trusts a hash Erden computed itself: the reference is always the lockfile's.
import { execFileSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { existsSync, readFileSync, readdirSync } from 'node:fs';
import { createRequire } from 'node:module';
import { homedir } from 'node:os';
import { join } from 'node:path';
import { DatabaseSync } from 'node:sqlite';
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

/** `value` with every Map (msgpackr decodes the store index's maps as Map objects) made a plain object. */
function plain(value) {
    if (value instanceof Map) {
        return Object.fromEntries([...value].map(([key, item]) => [String(key), plain(item)]));
    }
    if (Array.isArray(value)) {
        return value.map(plain);
    }
    if (value !== null && typeof value === 'object' && !(value instanceof Uint8Array)) {
        return Object.fromEntries(Object.entries(value).map(([key, item]) => [key, plain(item)]));
    }
    return value;
}

/** The directory of the pnpm store the workspace at `source` installs from (`pnpm store path`). */
export function pnpmStorePath(source) {
    // On Windows pnpm is a .cmd script, which only a shell runs.
    return execFileSync('pnpm', ['store', 'path'], {
        cwd: source,
        encoding: 'utf8',
        shell: process.platform === 'win32',
    }).trim();
}

/**
 * A source of verified npm package files, read from the pnpm store at `store` (`pnpm store path`), read only. pnpm
 * keeps no tarball: it verifies the downloaded tarball against the lockfile's integrity, then indexes its files by
 * content (`index.db`, keyed by `<integrity>\t<name>@<version>`, with an alias from the tarball's integrity when pnpm
 * keys the package by another), and stores each file under `files/` by its SHA-512. `files(name, version, integrity)`
 * finds the index entry of exactly that lockfile integrity, reads every file it lists and checks each file's bytes
 * against the SHA-512 recorded for it, and returns the package's files (Map from package path to bytes) with the
 * evidence of that chain. It throws when the store has no entry for that integrity or a file does not match.
 * msgpackr, the index's encoding, is resolved from the workspace at `source` (a dependency of effect).
 */
export function pnpmStore({ store, source }) {
    const require = createRequire(createRequire(join(source, 'packages/contracts/package.json')).resolve('effect'));
    const { Unpackr } = require('msgpackr');
    let database;
    const memo = new Map();
    function open() {
        database ??= new DatabaseSync(join(store, 'index.db'), { readOnly: true });
        return database;
    }
    function entry(name, version, integrity) {
        const key = `${integrity}\t${name}@${version}`;
        const db = open();
        let row = db.prepare('SELECT key, data FROM package_index WHERE key = ?').get(key);
        let via = 'index';
        if (row === undefined) {
            const alias = db.prepare('SELECT target FROM package_index_alias WHERE key = ?').get(key);
            if (alias !== undefined) {
                row = db.prepare('SELECT key, data FROM package_index WHERE key = ?').get(alias.target);
                via = 'alias';
            }
        }
        if (row === undefined) {
            throw new Error(`the pnpm store has no package indexed by the lockfile integrity of ${name}@${version}`);
        }
        const index = plain(new Unpackr({ useRecords: true, moreTypes: true }).unpack(row.data));
        // An alias stands for the tarball integrity, which the entry must record.
        if (via === 'alias' && index.tarIntegrity !== integrity) {
            throw new Error(`the pnpm store's entry for ${name}@${version} does not record the lockfile integrity`);
        }
        if (index.manifest?.name !== name || index.manifest?.version !== version) {
            throw new Error(`the pnpm store's entry for ${integrity} is not ${name}@${version}`);
        }
        return { index, key: row.key, via };
    }
    return {
        files(name, version, integrity) {
            const key = `${name}@${version}@${integrity}`;
            if (!memo.has(key)) {
                const { index } = entry(name, version, integrity);
                const algorithm = index.algo ?? 'sha512';
                const files = new Map();
                const listed = new Map(Object.entries(index.files ?? {}));
                if (listed.size === 0) {
                    throw new Error(`the pnpm store's entry for ${name}@${version} lists no file`);
                }
                for (const path of [...listed.keys()].sort()) {
                    const { digest, mode } = listed.get(path);
                    const base = join(store, 'files', digest.slice(0, 2), digest.slice(2));
                    const candidates = (mode & 0o111) !== 0 ? [`${base}-exec`, base] : [base, `${base}-exec`];
                    const found = candidates.find((candidate) => existsSync(candidate));
                    if (found === undefined) {
                        throw new Error(`the pnpm store lacks ${path} of ${name}@${version}`);
                    }
                    const bytes = readFileSync(found);
                    if (createHash(algorithm).update(bytes).digest('hex') !== digest) {
                        throw new Error(
                            `the pnpm store's ${path} of ${name}@${version} does not have its indexed ${algorithm}`,
                        );
                    }
                    files.set(path, bytes);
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
