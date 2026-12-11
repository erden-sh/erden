import { compareText, located, namedIris } from '../facts.js';
import { defineLintRule, type LintStatement } from '../model.js';

/**
 * Schemes an IRI without an authority may legitimately use; anything else followed by `//` is also accepted. The list
 * cannot be complete (`dtmi:` joined it after two published mirrors used it), which is why the rule warns by default.
 */
const KNOWN_SCHEMES = new Set([
    'about',
    'acct',
    'ark',
    'bitcoin',
    'blob',
    'cid',
    'data',
    'did',
    'doi',
    'dtmi',
    'file',
    'ftp',
    'ftps',
    'geo',
    'git',
    'hdl',
    'http',
    'https',
    'info',
    'ipfs',
    'ipns',
    'irc',
    'jar',
    'ldap',
    'magnet',
    'mailto',
    'mid',
    'news',
    'nntp',
    'pkg',
    'sftp',
    'sip',
    'sips',
    'sms',
    'ssh',
    'swh',
    'tag',
    'tel',
    'telnet',
    'urn',
    'ws',
    'wss',
    'xmpp',
]);
const SCHEME = /^([A-Za-z][A-Za-z0-9+.-]*):(.*)$/su;

/** The scheme of an IRI that reads as a prefixed name nobody expanded, such as `cefact` in `cefact:Party`. */
export function unexpandedPrefix(iri: string): string | null {
    const match = SCHEME.exec(iri);
    if (match === null) {
        return null;
    }
    const scheme = match[1] as string;
    return KNOWN_SCHEMES.has(scheme.toLowerCase()) || (match[2] as string).startsWith('//') ? null : scheme;
}

/**
 * IRIs whose scheme is really a prefix that was never declared. Turtle refuses an undeclared prefix, but JSON-LD
 * reads `cefact:Party` with no `cefact` term in its context as an absolute IRI, and `<owl:Thing>` in angle brackets
 * is one in every format, so a whole vocabulary can end up under a scheme that does not exist.
 */
export const undeclaredPrefix = defineLintRule({
    meta: {
        name: 'erden/undeclared-prefix',
        defaultSeverity: 'warn',
        summary: 'No IRI is a prefixed name whose prefix was never declared.',
        fix: 'source',
        needsDependencies: false,
    },
    check: (input) => {
        const groups = new Map<string, { count: number; readonly firstIri: string; readonly first: LintStatement }>();
        for (const source of input.sources) {
            const verdicts = new Map<string, string | null>();
            for (const quad of source.quads) {
                for (const iri of namedIris(quad)) {
                    let prefix = verdicts.get(iri);
                    if (prefix === undefined) {
                        prefix = unexpandedPrefix(iri);
                        verdicts.set(iri, prefix);
                    }
                    if (prefix === null) {
                        continue;
                    }
                    const key = `${source.file}\u0000${prefix}`;
                    const group = groups.get(key);
                    if (group === undefined) {
                        groups.set(key, { count: 1, firstIri: iri, first: { source, quad } });
                    } else {
                        group.count += 1;
                    }
                }
            }
        }
        return [...groups.entries()]
            .sort(([left], [right]) => compareText(left, right))
            .map(([key, group]) => {
                const prefix = key.slice(key.indexOf('\u0000') + 1);
                return {
                    message: `${String(group.count)} IRI${group.count === 1 ? ' uses' : 's use'} "${prefix}:" as a scheme (first: <${group.firstIri}>); it reads as a prefix that was never declared, so the names were not expanded`,
                    ...located(group.first),
                    hint: `Declare the prefix (Turtle: "@prefix ${prefix}: <namespace> ." and no angle brackets around the name; JSON-LD: add "${prefix}" to @context), or write the full IRIs.`,
                    data: { prefix, iris: String(group.count), firstIri: group.firstIri },
                };
            });
    },
});
