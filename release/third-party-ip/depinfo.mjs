// What each crate of a Rust binary compiles in, from the compiler itself: `cargo check` of the binary's workspace for
// its target, release profile and cfg flags, in the evaluator's own target directory, and for each crate compiled for
// the target, rustc's dep-info (the `.d` file beside its metadata): every source file the crate compiled, `mod`,
// `#[path]`, `include!`, `include_str!` and `include_bytes!` (with `concat!` or not) included. A build script's
// inputs are what it declares with `rerun-if-changed`, as Cargo reads them; one that declares none, or that links a
// native library, has the whole package as its input, as Cargo then treats it.
//
// `depInfo({ source, workspace, target, cfg, cache })` returns `{ toolchain, packages }`: the `rustc -vV` commit hash
// used, and per Cargo package id `{ files, whole, generated, host }`: the absolute paths of the files its crates
// compiled, whether its whole package is an input, the files its build script wrote (OUT_DIR) that it compiled, and
// whether only the host compiles it (a proc-macro and what only proc-macros use; build scripts are not crates here).
import { execFileSync, spawnSync } from 'node:child_process';
import { existsSync, readFileSync, readdirSync, statSync } from 'node:fs';
import { basename, dirname, isAbsolute, join, resolve } from 'node:path';

/** The directory of the evaluator's `cargo check` target directories in `source`. */
export function depInfoCachePath(source) {
    return join(source, 'node_modules', '.cache', 'erden-third-party-ip', 'cargo-check');
}

/**
 * The source files of a dep-info (`.d`) file: the prerequisites of its rules, with `\ ` as a space; `# env-dep:` and
 * other comment lines are not files.
 */
export function parseDepInfo(text) {
    const files = new Set();
    for (const line of text.split('\n')) {
        if (line.startsWith('#') || !line.includes(':')) {
            continue;
        }
        // `target: prerequisite prerequisite...`; a path's own colon (none on Unix) is escaped by rustc as `\:`.
        const at = line.search(/(?<!\\):\s/u) === -1 ? line.search(/(?<!\\):$/u) : line.search(/(?<!\\):\s/u);
        const rest = line.slice(at + 1);
        for (const match of rest.matchAll(/(?:\\.|\S)+/gu)) {
            files.add(match[0].replaceAll(/\\(.)/gu, '$1'));
        }
    }
    return [...files];
}

/** The `rerun-if-changed` paths a build script's `output` declares, absolute (relative ones are the package's). */
function rerunPaths(output, packageDirectory) {
    const paths = [];
    for (const match of output.matchAll(/^cargo::?rerun-if-changed=(.+)$/gmu)) {
        paths.push(isAbsolute(match[1]) ? match[1] : resolve(packageDirectory, match[1]));
    }
    return paths;
}

/** Every file under `path` (itself, when a file). */
function filesAt(path) {
    if (!existsSync(path)) {
        return [];
    }
    if (!statSync(path).isDirectory()) {
        return [path];
    }
    return readdirSync(path, { recursive: true })
        .map((name) => join(path, String(name)))
        .filter((file) => statSync(file).isFile());
}

export function depInfo({ source, workspace, target, cfg = [], cache = depInfoCachePath(source), manifests }) {
    const directory = join(source, workspace);
    // Nothing from the environment changes what compiles: only the target's cfg flags, as its build passes them.
    const env = Object.fromEntries(
        Object.entries(process.env).filter(
            ([name]) =>
                !/^(?:RUSTFLAGS|RUSTDOCFLAGS|CARGO_ENCODED_RUSTFLAGS|CARGO_BUILD_.+|CARGO_TARGET_DIR)$/u.test(name),
        ),
    );
    env.CARGO_TARGET_DIR = join(cache, workspace);
    env.RUSTFLAGS = cfg.map((flag) => `--cfg ${flag}`).join(' ');
    const toolchain = /^commit-hash: (\S+)$/mu.exec(
        execFileSync('rustc', ['-vV'], { cwd: directory, env, encoding: 'utf8' }),
    )?.[1];
    const result = spawnSync(
        'cargo',
        ['check', '--release', '--locked', '--offline', '--target', target, '--message-format=json', '--bins'],
        { cwd: directory, env, encoding: 'utf8', maxBuffer: 1 << 28 },
    );
    if (result.status !== 0) {
        throw new Error(`cargo check of ${workspace} for ${target} failed:\n${result.stderr.slice(-4000)}`);
    }
    const packages = new Map();
    function entry(id) {
        if (!packages.has(id)) {
            packages.set(id, { files: new Set(), whole: false, generated: new Set(), host: true });
        }
        return packages.get(id);
    }
    const targetDirectory = `/${target}/`;
    for (const line of result.stdout.split('\n').filter((each) => each.startsWith('{'))) {
        const message = JSON.parse(line);
        if (message.reason === 'compiler-artifact' && !message.target.kind.includes('custom-build')) {
            // A crate compiled for the target, or on the host for a proc-macro (what it expands to is compiled in):
            // not a build script. `host` stays true for a crate only the host compiles.
            const onTarget = message.filenames.some((file) => file.includes(targetDirectory));
            const metadata = message.filenames.find((file) => /\.(?:rmeta|so|dylib|dll)$/u.test(file));
            if (metadata === undefined) {
                continue;
            }
            const stem = basename(metadata)
                .replace(/\.[a-z]+$/u, '')
                .replace(/^lib/u, '');
            const dependencies = join(dirname(metadata), `${stem}.d`);
            const item = entry(message.package_id);
            item.host &&= !onTarget;
            for (const file of parseDepInfo(readFileSync(dependencies, 'utf8'))) {
                item.files.add(resolve(file));
            }
        } else if (message.reason === 'build-script-executed') {
            const item = entry(message.package_id);
            const packageDirectory = manifests?.get(message.package_id);
            const output = join(dirname(message.out_dir), 'output');
            const declared =
                packageDirectory === undefined || !existsSync(output)
                    ? []
                    : rerunPaths(readFileSync(output, 'utf8'), packageDirectory);
            if (declared.length === 0 || message.linked_libs.length > 0) {
                item.whole = true;
            }
            for (const path of declared) {
                for (const file of filesAt(path)) {
                    item.files.add(file);
                }
            }
            item.outDirs = [...(item.outDirs ?? []), message.out_dir];
        }
    }
    // What a crate compiled from its build script's OUT_DIR is generated: kept apart from the package's files.
    for (const item of packages.values()) {
        for (const file of [...item.files]) {
            if ((item.outDirs ?? []).some((directory) => file.startsWith(`${directory}/`))) {
                item.files.delete(file);
                item.generated.add(file);
            }
        }
        delete item.outDirs;
    }
    return { toolchain, packages };
}
