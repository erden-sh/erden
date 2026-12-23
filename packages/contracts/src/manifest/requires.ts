import { gt, parse, valid } from 'semver';

/**
 * The first Erden CLI release that reads the manifest's `requires` field. A released CLI older than this refuses a
 * manifest that has it with `Unknown manifest field "requires"`, as it refuses every field it does not know.
 */
export const MANIFEST_REQUIRES_SINCE = '0.3.0';

/**
 * The Erden CLI release that first read each optional top-level manifest field. A field that is not listed is as old
 * as the manifest format. A change that adds a manifest field adds its line here, with the release that ships it.
 */
export const MANIFEST_FIELD_SINCE: Readonly<Record<string, string>> = Object.freeze({
    futureFlags: '0.4.0',
    license: '0.4.0',
    lint: '0.3.0',
    provides: '0.3.0',
    requires: MANIFEST_REQUIRES_SINCE,
});

let declaredToolsVersion: string | undefined;

/**
 * Says which Erden CLI release this process is, so that a manifest that needs a newer one is refused as that
 * (`cli-too-old`) instead of field by field. The CLI declares it when it starts. A process that never declares it,
 * such as the registry, compares nothing and refuses an unknown field as `unknown-field`.
 */
export function declareErdenToolsVersion(version: string | undefined): void {
    if (version !== undefined && valid(version, { loose: false }) === null) {
        throw new TypeError('The Erden tools version must be an exact semantic version');
    }
    declaredToolsVersion = version;
}

export function declaredErdenToolsVersion(): string | undefined {
    return declaredToolsVersion;
}

/** The shape of an exact semantic version, for the manifest's JSON Schema. */
export const EXACT_TOOLS_VERSION_PATTERN =
    '^(?:0|[1-9]\\d*)\\.(?:0|[1-9]\\d*)\\.(?:0|[1-9]\\d*)(?:-[0-9A-Za-z-]+(?:\\.[0-9A-Za-z-]+)*)?(?:\\+[0-9A-Za-z-]+(?:\\.[0-9A-Za-z-]+)*)?$';

export function isExactToolsVersion(value: string): boolean {
    return valid(value, { loose: false }) === value;
}

/**
 * Whether a manifest that requires `required` is too new for the CLI release `tools`. A prerelease such as
 * `0.4.0-rc.1` is a candidate of its release and reads what that release reads, so it meets `0.4.0`; it still compares
 * by semver against another prerelease, such as `0.4.0-rc.2`.
 */
export function requiresNewerTools(required: string, tools: string): boolean {
    const candidate = parse(tools, { loose: false });
    const release =
        candidate !== null &&
        candidate.prerelease.length > 0 &&
        parse(required, { loose: false })?.prerelease.length === 0
            ? `${String(candidate.major)}.${String(candidate.minor)}.${String(candidate.patch)}`
            : tools;
    return gt(required, release, { loose: false });
}

/**
 * The newest release among the fields a manifest uses, or undefined when every field is as old as `requires`
 * itself. A manifest must declare at least this version under `requires.cli`, so that an older CLI can name the
 * release it needs instead of only refusing the field.
 */
export function minimumToolsVersionForFields(
    fields: ReadonlyArray<string>,
    since: Readonly<Record<string, string>> = MANIFEST_FIELD_SINCE,
): Readonly<{ version: string; field: string }> | undefined {
    let newest: { version: string; field: string } | undefined;
    for (const field of [...fields].sort()) {
        const version = Object.hasOwn(since, field) ? since[field] : undefined;
        if (version === undefined || !gt(version, MANIFEST_REQUIRES_SINCE, { loose: false })) {
            continue;
        }
        if (newest === undefined || gt(version, newest.version, { loose: false })) {
            newest = { version, field };
        }
    }
    return newest;
}
