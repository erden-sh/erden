import { Lexer } from 'n3';

/** One `@prefix` or `PREFIX` directive of a Turtle text. */
export interface TurtlePrefixDeclaration {
    /** The label without its colon; the empty string for the default prefix. */
    readonly label: string;
    /** The namespace as written, before any base resolution. */
    readonly namespace: string;
    /** The 1-based line of the directive. */
    readonly line: number;
}

export interface TurtlePrefixScan {
    readonly declarations: ReadonlyArray<TurtlePrefixDeclaration>;
    /** The labels that at least one prefixed name or datatype uses, sorted. */
    readonly usedLabels: ReadonlyArray<string>;
}

interface PrefixToken {
    readonly type: string;
    readonly value: string;
    readonly prefix: string;
    readonly line: number;
}

/**
 * The prefix directives of a Turtle text and the labels its prefixed names use, read from n3's token stream: the same
 * lexer the Turtle parser runs, so a comment or a string that only looks like a directive is never one. Undefined
 * when the text does not tokenize; a text that parses always does.
 */
export function scanTurtlePrefixes(text: string): TurtlePrefixScan | undefined {
    let tokens: ReadonlyArray<PrefixToken>;
    try {
        tokens = new Lexer({ n3: false }).tokenize(text) as unknown as ReadonlyArray<PrefixToken>;
    } catch {
        return undefined;
    }
    const declarations: TurtlePrefixDeclaration[] = [];
    const used = new Set<string>();
    for (let index = 0; index < tokens.length; index += 1) {
        const token = tokens[index] as PrefixToken;
        if (token.type === '@prefix' || token.type === 'PREFIX') {
            const label = tokens[index + 1];
            const namespace = tokens[index + 2];
            if (label?.type === 'prefix' && namespace?.type === 'IRI') {
                declarations.push(Object.freeze({ label: label.value, namespace: namespace.value, line: token.line }));
                index += 2;
            }
        } else if (token.type === 'prefixed' || token.type === 'type') {
            used.add(token.prefix);
        }
    }
    return Object.freeze({
        declarations: Object.freeze(declarations),
        usedLabels: Object.freeze([...used].sort((left, right) => (left < right ? -1 : left > right ? 1 : 0))),
    });
}
