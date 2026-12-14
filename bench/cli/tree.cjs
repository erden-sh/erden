'use strict';
// The tree listing bench/cli/diff.mjs compares, shared with the marker every Node.js process of a diff case loads, so
// that the state at the moment the front hands off can be compared with the state before it ran.
const { createHash } = require('node:crypto');
const { existsSync, lstatSync, readFileSync, readdirSync, readlinkSync } = require('node:fs');
const { join, relative } = require('node:path');

/** Every entry below `directory`, with its mode and, for files, its link count and digest; symbolic links' targets. */
function tree(directory, skip = () => false) {
    const out = [];
    function walk(current) {
        if (!existsSync(current)) {
            return;
        }
        for (const name of readdirSync(current).sort()) {
            const path = join(current, name);
            const rel = relative(directory, path);
            if (skip(rel)) {
                continue;
            }
            const stat = lstatSync(path);
            const mode = (stat.mode & 0o7777).toString(8);
            if (stat.isDirectory()) {
                out.push(`${rel}/ ${mode}`);
                walk(path);
            } else if (stat.isSymbolicLink()) {
                out.push(`${rel} -> ${readlinkSync(path)}`);
            } else {
                // The link count tells a hard link into the package store from a copy.
                const digest = createHash('sha256').update(readFileSync(path)).digest('hex');
                out.push(`${rel} ${mode} links=${String(stat.nlink)} ${digest}`);
            }
        }
    }
    walk(directory);
    return out;
}

/**
 * The directory `path` below `root` and each directory between them, each as one entry: absent, or its type and mode.
 * A tree lists only what is below its directory, so these entries are what tells creating, deleting or changing the
 * mode of the directory itself (or of an ancestor that a creation would make).
 */
function roots(root, path) {
    const out = [];
    const parts = path.split('/');
    for (let index = 1; index <= parts.length; index += 1) {
        const rel = parts.slice(0, index).join('/');
        let stat;
        try {
            stat = lstatSync(join(root, rel));
        } catch (error) {
            if (error.code !== 'ENOENT') {
                throw error;
            }
            out.push(`${rel}@ absent`);
            continue;
        }
        const type = stat.isDirectory() ? 'directory' : stat.isSymbolicLink() ? 'symlink' : 'other';
        out.push(`${rel}@ ${type} ${(stat.mode & 0o7777).toString(8)}`);
    }
    return out;
}

/**
 * What a hand-off must leave as it found it, below a case's scratch root: the project (with its lock and `.erden`),
 * the package store, and the state directory with the front's engine verification records, each with its own entry
 * (and its ancestors') first.
 */
function handOffState(root) {
    function part(path) {
        return [...roots(root, path), ...tree(join(root, path))];
    }
    return {
        project: part('project'),
        store: part('home/.local/share/erden'),
        state: part('config/erden'),
    };
}

module.exports = { handOffState, tree };
