import { Schema } from 'effect';

import { isSupportedRange } from '@erden/package-format';

import { compareCodePoints, MANIFEST_JSON_SCHEMA_URL, MANIFEST_SCHEMA_VERSION } from './constants.js';
import { isSpdxLicenseExpression, MANIFEST_LICENSE_LIMITS } from './license.js';
import { isRegistryOrigin } from './registry-origin.js';
import { EXACT_TOOLS_VERSION_PATTERN, isExactToolsVersion } from './requires.js';

export { isRegistryOrigin, normalizeRegistryOrigin } from './registry-origin.js';

const ABSOLUTE_IRI_PATTERN = /^[A-Za-z][A-Za-z0-9+.-]*:(?!.*[\s\u0000-\u001f\u007f-\u009f\uD800-\uDFFF])[\s\S]+$/u;
const SCOPED_ALIAS_PATTERN = /^@[a-z0-9][a-z0-9-]*\/[a-z0-9][a-z0-9-]*$/u;
const WELL_FORMED_UNICODE_PATTERN = /^(?![\s\S]*[\uD800-\uDFFF])[\s\S]*$/u;
const CITATION_ROOT_NAME_PATTERN = /^(?![\s\S]*[\uD800-\uDFFF])\S(?:[\s\S]*\S)?$/u;

function canonicalIriJsonSchema() {
    return {
        format: 'uri',
        pattern: ABSOLUTE_IRI_PATTERN.source,
        'x-erden-canonical-iri': true,
    };
}

function registryOriginJsonSchema() {
    return {
        format: 'uri',
        'x-erden-registry-origin': true,
    };
}

const ASCII_PRINTABLE_PATTERN = /^[\x21-\x7e]+$/u;
const IRI_AUTHORITY_PATTERN = /^([A-Za-z][A-Za-z0-9+.-]*:\/\/)([^/?#]*)/u;

/**
 * An absolute IRI written as its WHATWG URL serialization, except that the letters of the host may be in any ASCII
 * case. The URL parser lower-cases the host of http(s) and the other special schemes, but RDF 1.1 compares IRIs
 * character by character, so an ontology published as `https://sBPMN.github.io/2.0/` has to keep that spelling. The
 * value is never normalized: it is accepted or refused as written. Everything else (scheme case, default ports,
 * dot segments, percent-encoding, a missing root path) stays as strict as the serialization.
 */
export function isCanonicalOntologyIri(value: string): boolean {
    let url: URL;
    try {
        url = new URL(value);
    } catch {
        return false;
    }
    if (url.href === value) {
        return true;
    }
    const lead = `${url.protocol}//`;
    if (url.host === '' || url.username !== '' || url.password !== '' || !value.startsWith(lead)) {
        return false;
    }
    const written = value.slice(lead.length, lead.length + url.host.length);
    return (
        ASCII_PRINTABLE_PATTERN.test(written) &&
        written.toLowerCase() === url.host &&
        `${lead}${url.host}${value.slice(lead.length + url.host.length)}` === url.href
    );
}

/**
 * The key two IRIs share when they differ only in the ASCII letter case of their authority (`scheme://authority`),
 * which RFC 3986 treats as case-insensitive. Identity stays the exact string; this key is only for deciding who owns
 * an IRI, so that a registry can refuse `https://sbpmn.github.io/2.0/` once `https://sBPMN.github.io/2.0/` is taken.
 * An IRI without an authority is its own key. The registry's PostgreSQL function `erden_iri_ownership_key` computes the
 * same key and must stay in step with this one.
 */
export function iriOwnershipKey(value: string): string {
    const match = IRI_AUTHORITY_PATTERN.exec(value);
    if (match === null) {
        return value;
    }
    const lead = match[1] as string;
    const authority = match[2] as string;
    return `${lead}${authority.replace(/[A-Z]/gu, (letter) => letter.toLowerCase())}${value.slice(match[0].length)}`;
}

export function isScopedAlias(value: string): boolean {
    return SCOPED_ALIAS_PATTERN.test(value);
}

export function isCitationRootName(value: string): boolean {
    return CITATION_ROOT_NAME_PATTERN.test(value);
}

const WellFormedUnicode = Schema.makeFilter((value: string) => value.isWellFormed(), {
    expected: 'a well-formed Unicode string without lone UTF-16 surrogates',
    toJsonSchema: () => ({ pattern: WELL_FORMED_UNICODE_PATTERN.source }),
});

const NonEmptyTrimmedString = Schema.NonEmptyString.check(Schema.isTrimmed(), WellFormedUnicode);

export const CanonicalOntologyIri = Schema.String.check(
    Schema.makeFilter(isCanonicalOntologyIri, {
        expected: 'an absolute ontology IRI using its canonical URL serialization (the host may use any letter case)',
        toJsonSchema: canonicalIriJsonSchema,
    }),
);
export type CanonicalOntologyIri = typeof CanonicalOntologyIri.Type;

export const OwnedIriPrefix = Schema.String.check(
    Schema.makeFilter(isCanonicalOntologyIri, {
        expected: 'an absolute IRI prefix using its canonical URL serialization (the host may use any letter case)',
        toJsonSchema: canonicalIriJsonSchema,
    }),
);
export type OwnedIriPrefix = typeof OwnedIriPrefix.Type;

export const ScopedAlias = Schema.String.check(
    Schema.makeFilter(isScopedAlias, {
        expected: 'a scoped registry alias such as @org/package',
        toJsonSchema: () => ({ pattern: SCOPED_ALIAS_PATTERN.source }),
    }),
);
export type ScopedAlias = typeof ScopedAlias.Type;

export const RegistryOrigin = Schema.String.check(
    Schema.makeFilter(isRegistryOrigin, {
        expected: 'an http(s) origin with no credentials, no path beyond /, no query, and no fragment',
        toJsonSchema: registryOriginJsonSchema,
    }),
);
export type RegistryOrigin = typeof RegistryOrigin.Type;

export const ManifestPath = NonEmptyTrimmedString.check(
    Schema.makeFilter((value) => !value.includes('\u0000'), {
        expected: 'a non-empty path without NUL characters',
        toJsonSchema: () => ({ pattern: '^[^\\u0000]+$' }),
    }),
);
export type ManifestPath = typeof ManifestPath.Type;

export const CitationRootName = Schema.String.check(
    Schema.makeFilter((value) => value.isWellFormed() && isCitationRootName(value), {
        expected: 'a non-empty root name with no leading or trailing whitespace',
        toJsonSchema: () => ({ pattern: CITATION_ROOT_NAME_PATTERN.source }),
    }),
);
export type CitationRootName = typeof CitationRootName.Type;

export const SemverRange = NonEmptyTrimmedString.check(
    Schema.makeFilter((value) => isSupportedRange(value), {
        expected: 'a valid semantic-version range',
        toJsonSchema: () => ({ format: 'semver-range' }),
    }),
);
export type SemverRange = typeof SemverRange.Type;

export const DependencyIdentifier = Schema.Union([ScopedAlias, CanonicalOntologyIri]);
export type DependencyIdentifier = typeof DependencyIdentifier.Type;

export const ManifestSourcesV1 = Schema.Struct({
    ontology: Schema.Array(ManifestPath).check(Schema.isMinLength(1)).annotate({
        description:
            'Ontology sources. A file selector may name a Turtle (.ttl), N-Triples (.nt), RDF/XML (.rdf, .owl) or JSON-LD (.jsonld) file, read as published; a directory selector reads only its .ttl files.',
    }),
    shapes: Schema.optionalKey(Schema.Array(ManifestPath)),
    competencyQuestions: Schema.optionalKey(Schema.Array(ManifestPath)),
}).annotate({
    description:
        'Source layout: RDF ontology files, Turtle SHACL shapes and SPARQL competency questions. Directory selectors read .ttl (ontology, shapes) or .rq (questions) files.',
});
export type ManifestSourcesV1 = typeof ManifestSourcesV1.Type;

export const OwnedIriPrefixes = Schema.Array(OwnedIriPrefix).check(
    Schema.makeFilter((prefixes) => prefixes.length > 0 && new Set(prefixes).size === prefixes.length, {
        expected: 'a non-empty array of unique explicitly owned IRI prefixes',
        toJsonSchema: () => ({ minItems: 1, uniqueItems: true }),
    }),
);
export type OwnedIriPrefixes = typeof OwnedIriPrefixes.Type;

export const OutsideProfilePolicyV1 = Schema.Literals(['refuse', 'report']).annotate({
    description:
        'What the check does with statements Erden does not reason over yet. refuse (the default) fails listing every one; report reasons over everything else, leaves these unreasoned and lists them in the check report.',
});
export type OutsideProfilePolicyV1 = typeof OutsideProfilePolicyV1.Type;

const LINT_RULE_NAME_PATTERN = /^erden\/[a-z][a-z0-9]*(?:-[a-z0-9]+)*$/u;

/** Whether a string has the shape of an Erden lint rule name, such as `erden/import-without-dependency`. */
export function isLintRuleName(value: string): boolean {
    return LINT_RULE_NAME_PATTERN.test(value);
}

export const LintRuleName = Schema.String.check(
    Schema.makeFilter(isLintRuleName, {
        expected: 'a lint rule name such as erden/import-without-dependency',
        toJsonSchema: () => ({ pattern: LINT_RULE_NAME_PATTERN.source }),
    }),
);
export type LintRuleName = typeof LintRuleName.Type;

/** An absolute IRI as an RDF source writes it; unlike a canonical ontology IRI it is not checked against a URL serialization. */
export function isAbsoluteIri(value: string): boolean {
    return ABSOLUTE_IRI_PATTERN.test(value);
}

const AbsoluteIri = Schema.String.check(
    Schema.makeFilter(isAbsoluteIri, {
        expected: 'an absolute IRI',
        toJsonSchema: () => ({ pattern: ABSOLUTE_IRI_PATTERN.source }),
    }),
);

export const ProvidedIris = Schema.Array(AbsoluteIri)
    .check(
        Schema.makeFilter((iris) => new Set(iris).size === iris.length, {
            expected: 'an array of unique absolute IRIs',
            toJsonSchema: () => ({ uniqueItems: true }),
        }),
    )
    .annotate({
        description:
            'Other IRIs this package answers to in an owl:imports besides its canonical IRI, the ontologies its sources declare and their version IRIs: the file URL an upstream publishes it at, or a former IRI. A project that declares this package as a dependency may import it by any of them.',
    });
export type ProvidedIris = typeof ProvidedIris.Type;

export const LintSeverityV1 = Schema.Literals(['off', 'warn', 'error']).annotate({
    description:
        'How a packaging lint rule reports: off never reports, warn reports without failing, error fails erden lint, and a registry that enforces lint refuses the package at publication.',
});
export type LintSeverityV1 = typeof LintSeverityV1.Type;

/**
 * Packaging lint settings. The schema checks the shape of a rule name, not that the rule exists: the linter reports a
 * name it does not know (`erden/unknown-rule`), so a manifest that names a rule of a newer release still parses when
 * an older release reads it as a dependency.
 */
export const ManifestLintV1 = Schema.Struct({
    rules: Schema.optionalKey(Schema.Record(LintRuleName, LintSeverityV1)),
    allowedImports: Schema.optionalKey(
        Schema.Record(AbsoluteIri, NonEmptyTrimmedString).annotate({
            description:
                'owl:imports IRIs that erden/import-without-dependency accepts although no declared dependency provides them, each with the reason. The lint report lists every one.',
        }),
    ),
}).annotate({
    description:
        'Packaging lint settings for erden lint and publication: per-rule severity overrides, keyed by rule name.',
});
export type ManifestLintV1 = typeof ManifestLintV1.Type;

export const ManifestRequiresV1 = Schema.Struct({
    cli: Schema.String.check(
        Schema.makeFilter(isExactToolsVersion, {
            expected: 'an exact Erden CLI version such as 0.3.0',
            toJsonSchema: () => ({ pattern: EXACT_TOOLS_VERSION_PATTERN }),
        }),
    ).annotate({
        description:
            'The oldest Erden CLI release that can read this manifest. An older CLI stops and names this version and the upgrade command instead of refusing a field it does not know.',
    }),
}).annotate({
    description: 'What a tool needs in order to read this manifest.',
});
export type ManifestRequiresV1 = typeof ManifestRequiresV1.Type;

const FUTURE_FLAG_NAME_PATTERN = /^[a-z][A-Za-z0-9]*$/u;

/**
 * The future flags this release of Erden knows. `nativeGate`: `erden check` decides with the native gate. A flag
 * switches behavior that is planned to become, or has become, the default; it changes no check result and no package
 * identity.
 */
export const KNOWN_FUTURE_FLAGS = Object.freeze(['nativeGate'] as const);
export type KnownFutureFlag = (typeof KNOWN_FUTURE_FLAGS)[number];

/**
 * Each known flag's value when neither `ERDEN_FUTURE_FLAGS` nor the manifest sets it. A flag starts off (an opt-in)
 * and turns on here in the release that makes its behavior the default; it then stays settable to false (an opt-out)
 * until the old behavior is removed. `nativeGate` is on from Erden 0.4.0.
 */
export const FUTURE_FLAG_DEFAULTS: Readonly<Record<KnownFutureFlag, boolean>> = Object.freeze({
    nativeGate: true,
});

/** Whether a string has the shape of a future flag name, such as `nativeGate`. */
export function isFutureFlagName(value: string): boolean {
    return FUTURE_FLAG_NAME_PATTERN.test(value);
}

/** Whether this release of Erden knows a future flag. */
export function isKnownFutureFlag(value: string): value is KnownFutureFlag {
    return (KNOWN_FUTURE_FLAGS as ReadonlyArray<string>).includes(value);
}

export const FutureFlagName = Schema.String.check(
    Schema.makeFilter(isFutureFlagName, {
        expected: 'a future flag name such as nativeGate',
        toJsonSchema: () => ({ pattern: FUTURE_FLAG_NAME_PATTERN.source }),
    }),
);
export type FutureFlagName = typeof FutureFlagName.Type;

/**
 * Opt-ins to behavior planned to become the default, by flag name. The schema checks the shape of a name, not that
 * the flag exists: the linter reports a name it does not know (`erden/unknown-future-flag`), so a manifest that sets
 * a newer release's flag still parses when an older release reads it.
 */
export const ManifestFutureFlagsV1 = Schema.Record(FutureFlagName, Schema.Boolean).annotate({
    description:
        'Opt-ins to behavior planned to become the default, by flag name, each true or false. nativeGate: erden check decides with the native gate. Flags change no check result and no package identity; a name this release does not know is reported by erden/unknown-future-flag.',
});
export type ManifestFutureFlagsV1 = typeof ManifestFutureFlagsV1.Type;

/**
 * The license the project is published under, as an SPDX license expression. The registry records it with each
 * release and shows it on the release page and the layer's share card; a release published without one shows none.
 */
export const ManifestLicenseV1 = Schema.String.check(
    Schema.makeFilter(isSpdxLicenseExpression, {
        expected: 'an SPDX license expression such as CC-BY-4.0, Apache-2.0 or MIT OR Apache-2.0',
        toJsonSchema: () => ({ minLength: 1, maxLength: MANIFEST_LICENSE_LIMITS.maxBytes }),
    }),
).annotate({
    description:
        'The license the project is published under, as an SPDX license expression such as CC-BY-4.0, Apache-2.0 or MIT OR Apache-2.0 (https://spdx.org/licenses/; LicenseRef-<name> for a license not listed there). The registry shows it on the release page and the share card.',
});
export type ManifestLicenseV1 = typeof ManifestLicenseV1.Type;

export const RawManifestV1 = Schema.Struct({
    $schema: Schema.optionalKey(Schema.Literal(MANIFEST_JSON_SCHEMA_URL)),
    schemaVersion: Schema.Literal(MANIFEST_SCHEMA_VERSION).check(Schema.isInt()),
    canonicalIri: CanonicalOntologyIri,
    alias: ScopedAlias,
    ownedIriPrefixes: OwnedIriPrefixes,
    title: Schema.optionalKey(NonEmptyTrimmedString),
    description: Schema.optionalKey(NonEmptyTrimmedString),
    license: Schema.optionalKey(ManifestLicenseV1),
    registry: Schema.optionalKey(RegistryOrigin),
    outsideProfile: Schema.optionalKey(OutsideProfilePolicyV1),
    provides: Schema.optionalKey(ProvidedIris),
    requires: Schema.optionalKey(ManifestRequiresV1),
    sources: ManifestSourcesV1,
    citationRoots: Schema.optionalKey(Schema.Record(CitationRootName, ManifestPath)),
    dependencies: Schema.optionalKey(Schema.Record(DependencyIdentifier, SemverRange)),
    lint: Schema.optionalKey(ManifestLintV1),
    futureFlags: Schema.optionalKey(ManifestFutureFlagsV1),
}).annotate({
    title: 'Erden project manifest v1',
    description: 'The strict, format-neutral schema for erden.config.* project manifests.',
});
export type RawManifestV1 = typeof RawManifestV1.Type;

export interface ManifestV1 {
    readonly schemaVersion: typeof MANIFEST_SCHEMA_VERSION;
    readonly canonicalIri: string;
    readonly alias: string;
    readonly ownedIriPrefixes: ReadonlyArray<string>;
    readonly title?: string;
    readonly description?: string;
    /** An SPDX license expression, exactly as the manifest writes it. */
    readonly license?: string;
    readonly registry?: string;
    readonly outsideProfile?: OutsideProfilePolicyV1;
    /** Present only when the manifest lists at least one; sorted. */
    readonly provides?: ReadonlyArray<string>;
    readonly requires?: { readonly cli: string };
    readonly sources: {
        readonly ontology: ReadonlyArray<string>;
        readonly shapes: ReadonlyArray<string>;
        readonly competencyQuestions: ReadonlyArray<string>;
    };
    readonly citationRoots: Readonly<Record<string, string>>;
    readonly dependencies: Readonly<Record<string, string>>;
    /**
     * Present only when the manifest overrides a rule or allows an import. `rules` is always there, possibly empty;
     * `allowedImports` only when it has an entry. Both are sorted by key.
     */
    readonly lint?: {
        readonly rules: Readonly<Record<string, LintSeverityV1>>;
        readonly allowedImports?: Readonly<Record<string, string>>;
    };
    /** Present only when the manifest sets at least one flag; sorted by name. */
    readonly futureFlags?: Readonly<Record<string, boolean>>;
}

/** Whether a known future flag is on for this manifest: its own setting, else the flag's default. */
export function isFutureFlagEnabled(manifest: ManifestV1, flag: KnownFutureFlag): boolean {
    return manifest.futureFlags?.[flag] ?? FUTURE_FLAG_DEFAULTS[flag];
}

/** The future flags the manifest sets that this release of Erden does not know, sorted. */
export function unknownFutureFlags(manifest: ManifestV1): ReadonlyArray<string> {
    return Object.freeze(
        Object.keys(manifest.futureFlags ?? {})
            .filter((name) => !isKnownFutureFlag(name))
            .sort(compareCodePoints),
    );
}

/**
 * The source-descriptor field for a project's outside-profile policy: present only in report mode, so refuse-mode
 * descriptors, snapshot digests and reasoner requests are unchanged.
 */
export function outsideProfileSourceField(manifest: ManifestV1): { readonly outsideProfile?: 'report' } {
    return manifest.outsideProfile === 'report' ? { outsideProfile: 'report' } : {};
}

export function generateManifestJsonSchema(): object {
    const document = Schema.toJsonSchemaDocument(RawManifestV1, {
        additionalProperties: false,
        generateDescriptions: true,
    });
    const schema = document.schema as Record<string, unknown>;
    const properties = schema.properties as Record<string, Record<string, unknown>> | undefined;
    const dependencies = properties?.dependencies;
    if (dependencies !== undefined) {
        dependencies.propertyNames = {
            anyOf: [{ pattern: SCOPED_ALIAS_PATTERN.source }, canonicalIriJsonSchema()],
        };
        dependencies.additionalProperties = false;
    }
    const citationRoots = properties?.citationRoots;
    if (citationRoots !== undefined) {
        citationRoots.additionalProperties = false;
    }
    const lint = properties?.lint?.properties as Record<string, Record<string, unknown>> | undefined;
    for (const map of [lint?.rules, lint?.allowedImports, properties?.futureFlags]) {
        if (map !== undefined) {
            map.additionalProperties = false;
        }
    }
    return {
        $schema: 'https://json-schema.org/draft/2020-12/schema',
        $id: MANIFEST_JSON_SCHEMA_URL,
        ...schema,
        title: 'Erden project manifest v1',
        ...(Object.keys(document.definitions).length === 0 ? {} : { $defs: document.definitions }),
    };
}
