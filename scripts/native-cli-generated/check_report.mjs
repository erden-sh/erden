// native-cli/src/generated/check_report.rs: what the front needs to hold a stored report to
// `decodeCheckProjectReport` of packages/contracts/src/check/report.ts before it answers from it
// (src/commands/check/report.rs).
//
// The structure is generated from the Effect schema itself, `CheckProjectReportSchema.ast`: one node per schema node,
// every check mapped to a Rust check by its representation (or, for a custom filter, by what it expects). A node, a
// check or a pattern the walk does not know stops the generation, so the Rust schema cannot drift from the TypeScript
// one. The semantic assertions after the schema (ordering, stage consistency, warnings) are code, ported by hand:
// `REPORT_SOURCE_SHA256` names the report.ts they were ported from, and a test fails until the port is reviewed
// against a changed one. The verdict cases are reports, valid and not, each with whether the TypeScript decoder
// accepts it; the Rust validator must agree on every one.
import { readFileSync } from 'node:fs';
import { join } from 'node:path';

const PATTERNS = new Map([
    [String.raw`^[A-Za-z][A-Za-z0-9+.-]*:(?!.*[\s\u0000-\u001f\u007f-\u009f\uD800-\uDFFF])[\s\S]+$`, 'AbsoluteIri'],
    [String.raw`^sha256:[0-9a-f]{64}$`, 'Sha256'],
    [String.raw`^[A-Za-z0-9][A-Za-z0-9._:/#-]*$`, 'Identifier'],
    [String.raw`^@[a-z0-9][a-z0-9-]*\/[a-z0-9][a-z0-9-]*$`, 'PackageAlias'],
    [String.raw`^[a-z0-9][a-z0-9.-]*@[0-9A-Za-z][0-9A-Za-z.+-]*$`, 'ParserIdentity'],
]);

/** Custom filters, by the text they expect: the Rust check of each. */
const EXPECTED = new Map([
    // A Rust string is well-formed Unicode, and serde_json refuses a lone surrogate escape.
    ['well-formed Unicode text', 'WellFormed'],
    ['a non-empty portable relative path using forward slashes', 'PortablePath'],
]);

/** The schema as a table of Rust nodes, the root first. */
function schemaNodes(root) {
    const indexes = new Map();
    const nodes = [];
    function fail(ast, why) {
        throw new Error(`check_report: ${why} (${ast._tag}); port it to src/commands/check/report.rs`);
    }
    function lengths(ast) {
        let min = 0;
        let max = null;
        for (const check of ast.checks ?? []) {
            const id = check._tag === 'Filter' ? check.annotations?.representation?.id : undefined;
            if (id === 'effect/schema/isMinLength') {
                min = Math.max(min, check.annotations.representation.payload.minLength);
            } else if (id === 'effect/schema/isMaxLength') {
                const value = check.annotations.representation.payload.maxLength;
                max = max === null ? value : Math.min(max, value);
            } else {
                fail(ast, `an array check ${JSON.stringify(id ?? check.annotations?.expected)}`);
            }
        }
        return { min, max };
    }
    function stringChecks(ast) {
        return (ast.checks ?? []).map((check) => {
            const representation = check._tag === 'Filter' ? check.annotations?.representation : undefined;
            if (representation === undefined) {
                const known = EXPECTED.get(check._tag === 'Filter' ? check.annotations?.expected : undefined);
                return known ?? fail(ast, `a string filter ${JSON.stringify(check.annotations?.expected)}`);
            }
            const { id, payload } = representation;
            if (id === 'effect/schema/isPattern') {
                const name = PATTERNS.get(payload.source);
                if (name === undefined || payload.flags !== 'u') {
                    fail(ast, `a pattern /${payload.source}/${payload.flags}`);
                }
                return `Pattern(Pattern::${name})`;
            }
            if (id === 'effect/schema/isMinLength') {
                return `MinLength(${String(payload.minLength)})`;
            }
            if (id === 'effect/schema/isMaxLength') {
                return `MaxLength(${String(payload.maxLength)})`;
            }
            return fail(ast, `a string check ${id}`);
        });
    }
    function numberChecks(ast) {
        return (ast.checks ?? []).map((check) => {
            const { id, payload } = (check._tag === 'Filter' ? check.annotations?.representation : undefined) ?? {};
            if (id === 'effect/schema/isInt') {
                return 'Int';
            }
            if (id === 'effect/schema/isGreaterThanOrEqualTo' && Number.isSafeInteger(payload.minimum)) {
                return `AtLeast(${String(payload.minimum)})`;
            }
            if (id === 'effect/schema/isGreaterThan' && Number.isSafeInteger(payload.exclusiveMinimum)) {
                return `Above(${String(payload.exclusiveMinimum)})`;
            }
            return fail(ast, `a number check ${JSON.stringify(id ?? check.annotations?.expected)}`);
        });
    }
    function visit(ast) {
        while (ast._tag === 'Suspend') {
            ast = ast.thunk();
        }
        if (indexes.has(ast)) {
            return indexes.get(ast);
        }
        if (ast.encoding !== undefined) {
            fail(ast, 'a transformation');
        }
        const index = nodes.length;
        indexes.set(ast, index);
        nodes.push(null);
        let node;
        switch (ast._tag) {
            case 'Objects': {
                if (ast.indexSignatures.length !== 0 || (ast.checks ?? []).length !== 0) {
                    fail(ast, 'an index signature or an object check');
                }
                const fields = ast.propertySignatures.map(
                    (property) =>
                        `Field { name: ${JSON.stringify(property.name)}, optional: ${String(property.type.context?.isOptional === true)}, node: ${String(visit(property.type))} }`,
                );
                node = `Object(&[${fields.join(', ')}])`;
                break;
            }
            case 'Arrays': {
                if (ast.rest.length > 1 || ast.elements.some((element) => element.context?.isOptional === true)) {
                    fail(ast, 'a tuple with optional elements or several rest elements');
                }
                const { min, max } = lengths(ast);
                const head = ast.elements.map(visit);
                const rest = ast.rest.length === 0 ? 'None' : `Some(${String(visit(ast.rest[0]))})`;
                node = `Array { head: &[${head.join(', ')}], rest: ${rest}, min: ${String(min)}, max: ${max === null ? 'None' : `Some(${String(max)})`} }`;
                break;
            }
            case 'Union': {
                if ((ast.checks ?? []).length !== 0) {
                    fail(ast, 'a union check');
                }
                const texts = ast.types.every(
                    (member) => member._tag === 'Literal' && typeof member.literal === 'string',
                );
                node = texts
                    ? `Texts(&[${ast.types.map((member) => JSON.stringify(member.literal)).join(', ')}])`
                    : `Union(&[${ast.types.map(visit).join(', ')}])`;
                break;
            }
            case 'Literal':
                if (typeof ast.literal === 'string') {
                    node = `Texts(&[${JSON.stringify(ast.literal)}])`;
                } else if (Number.isSafeInteger(ast.literal)) {
                    node = `Integer(${String(ast.literal)})`;
                } else {
                    fail(ast, `a literal ${JSON.stringify(ast.literal)}`);
                }
                break;
            case 'String':
                node = `String(&[${stringChecks(ast)
                    .map((check) => `StringCheck::${check}`)
                    .join(', ')}])`;
                break;
            case 'Number':
                node = `Number(&[${numberChecks(ast)
                    .map((check) => `NumberCheck::${check}`)
                    .join(', ')}])`;
                break;
            case 'Boolean':
            case 'Null':
                if ((ast.checks ?? []).length !== 0) {
                    fail(ast, 'a check');
                }
                node = ast._tag;
                break;
            default:
                fail(ast, 'a schema node');
        }
        nodes[index] = node;
        return index;
    }
    visit(root);
    return nodes;
}

/**
 * JSON with every UTF-16 code unit outside printable ASCII escaped (a bidirectional control in Rust source is an
 * error), a character past U+FFFF as its surrogate pair.
 */
function asciiJson(value) {
    return JSON.stringify(value).replace(
        /[^\x20-\x7e]/g,
        (character) => `\\u${character.charCodeAt(0).toString(16).padStart(4, '0')}`,
    );
}

/** The edits that turn `base` into `report`, as JSON pointers: a value to set, or null to remove the member. */
function edits(base, report, pointer = '', out = []) {
    function object(value) {
        return value !== null && typeof value === 'object';
    }
    if (object(base) && object(report) && Array.isArray(base) === Array.isArray(report)) {
        if (Array.isArray(report) && report.length !== base.length) {
            out.push([pointer, report]);
            return out;
        }
        const keys = new Set([...Object.keys(base), ...Object.keys(report)]);
        for (const key of keys) {
            const child = `${pointer}/${key.replaceAll('~', '~0').replaceAll('/', '~1')}`;
            if (!Object.hasOwn(report, key)) {
                out.push([child, undefined]);
            } else if (!Object.hasOwn(base, key)) {
                out.push([child, report[key]]);
            } else {
                edits(base[key], report[key], child, out);
            }
        }
        return out;
    }
    if (JSON.stringify(base) !== JSON.stringify(report)) {
        out.push([pointer, report]);
    }
    return out;
}

export async function render({ repository, load, rustRaw, sha256, HEADER }) {
    const contracts = await load('packages/contracts/dist/index.js');
    const { BASES, VERDICT_CASES } = await import('./check_report/cases.mjs');
    const nodes = schemaNodes(contracts.CheckProjectReportSchema.ast);
    function golden(name) {
        return JSON.parse(readFileSync(join(repository, 'bench/latency/golden', name), 'utf8'));
    }
    function demo() {
        return JSON.parse(
            readFileSync(join(repository, 'scripts/native-cli-generated/check_report/erden-demo.json'), 'utf8'),
        );
    }
    const bases = BASES.map(([name, make]) => {
        const report = make({ golden, demo, contracts });
        try {
            contracts.decodeCheckProjectReport(report);
        } catch (cause) {
            throw new Error(`check_report: the base report ${name} does not decode: ${cause.message}`, { cause });
        }
        return { name, report };
    });
    const cases = VERDICT_CASES.map(([name, baseName, edit]) => {
        const base = bases.find((item) => item.name === baseName);
        if (base === undefined) {
            throw new Error(`check_report: ${name} names no base report ${baseName}`);
        }
        const report = structuredClone(base.report);
        edit(report, contracts);
        let verdict = 'accepted';
        try {
            contracts.decodeCheckProjectReport(report);
        } catch (cause) {
            verdict = cause.message;
        }
        const changes = edits(base.report, report).map(
            ([pointer, value]) =>
                `Edit { pointer: ${rustRaw(pointer)}, value: ${value === undefined ? 'None' : `Some(${rustRaw(asciiJson(value))})`} }`,
        );
        if (changes.length === 0) {
            throw new Error(`check_report: ${name} does not change its base report`);
        }
        // The name as printable ASCII: an invisible or bidirectional character in Rust source is an error.
        const label = name.replace(/[^\x20-\x7e]/g, (unit) => `\\u${unit.charCodeAt(0).toString(16).padStart(4, '0')}`);
        return `    VerdictCase {
        name: ${rustRaw(label)},
        base: ${String(bases.indexOf(base))},
        edits: &[${changes.join(', ')}],
        verdict: ${rustRaw(verdict)},
    },`;
    });
    const source = readFileSync(join(repository, 'packages/contracts/src/check/report.ts'));
    return {
        'native-cli/src/generated/check_report.rs': `${HEADER}
//! What the front holds a stored check report to before it answers from it (src/commands/check/report.rs): the
//! schema of \`decodeCheckProjectReport\`, generated from its Effect schema, and verdict cases.

/// SHA-256 of packages/contracts/src/check/report.ts: the source the semantic checks were ported from.
pub const REPORT_SOURCE_SHA256: &str = ${rustRaw(sha256(source))};

/// \`UNREASONED_EXAMPLE_LIMIT\`: the examples an unreasoned construct lists.
pub const UNREASONED_EXAMPLE_LIMIT: usize = ${String(contracts.UNREASONED_EXAMPLE_LIMIT)};
/// \`SHACL_UNSUPPORTED_CONSTRUCT_CODE\`: the failure code of a refused SHACL step.
pub const SHACL_UNSUPPORTED_CONSTRUCT_CODE: &str = ${rustRaw(contracts.SHACL_UNSUPPORTED_CONSTRUCT_CODE)};
/// \`UNDECLARED_ANNOTATION_PROPERTY_WARNING\`: the warning code of an undeclared annotation property.
pub const UNDECLARED_ANNOTATION_PROPERTY_WARNING: &str = ${rustRaw(contracts.UNDECLARED_ANNOTATION_PROPERTY_WARNING)};

/// One schema node; a node refers to others by their index in \`NODES\`.
pub enum Node {
    /// An object with exactly these members (an optional one may be absent), and no other.
    Object(&'static [Field]),
    /// An array: the \`head\` items, then any number of \`rest\` items, \`min\` to \`max\` in all.
    Array { head: &'static [u16], rest: Option<u16>, min: usize, max: Option<usize> },
    /// A value of any of the nodes.
    Union(&'static [u16]),
    /// One of these strings.
    Texts(&'static [&'static str]),
    /// This integer.
    Integer(i64),
    String(&'static [StringCheck]),
    Number(&'static [NumberCheck]),
    Boolean,
    Null,
}

pub struct Field {
    pub name: &'static str,
    pub optional: bool,
    pub node: u16,
}

pub enum StringCheck {
    /// At least this many UTF-16 code units.
    MinLength(usize),
    /// At most this many UTF-16 code units.
    MaxLength(usize),
    Pattern(Pattern),
    WellFormed,
    PortablePath,
}

/// The patterns of the schema, by the regular expression each stands for.
pub enum Pattern {
${[...PATTERNS].map(([source, name]) => `    /// \`/${source.replaceAll('`', '\\`')}/u\`\n    ${name},`).join('\n')}
}

pub enum NumberCheck {
    /// A safe integer.
    Int,
    AtLeast(i64),
    Above(i64),
}

/// The schema of a check report: \`NODES[0]\` is the report.
pub static NODES: &[Node] = &[
${nodes.map((node, index) => `    /* ${String(index)} */ Node::${node},`).join('\n')}
];

/// A JSON pointer and the JSON value to set there, or None to remove the member.
pub struct Edit {
    pub pointer: &'static str,
    pub value: Option<&'static str>,
}

/// A base report with edits, and what \`decodeCheckProjectReport\` says of it: \`accepted\`, or its error.
pub struct VerdictCase {
    pub name: &'static str,
    pub base: usize,
    pub edits: &'static [Edit],
    pub verdict: &'static str,
}

/// Reports \`decodeCheckProjectReport\` accepts, which the verdict cases edit.
pub static BASES: &[&str] = &[
${bases.map(({ report }) => `    ${rustRaw(asciiJson(report))},`).join('\n')}
];

pub static VERDICT_CASES: &[VerdictCase] = &[
${cases.join('\n')}
];
`,
    };
}
