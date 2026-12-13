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
 * What a hand-off must leave as it found it, below a case's scratch root: the project (with its lock and `.erden`),
 * the package store, and the state directory with the front's engine verification records.
 */
function handOffState(root) {
    return {
        project: tree(join(root, 'project')),
        store: tree(join(root, 'home/.local/share/erden')),
        state: tree(join(root, 'config/erden')),
    };
}

module.exports = { handOffState, tree };
