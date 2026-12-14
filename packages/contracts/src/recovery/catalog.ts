/**
 * What to do about every error code a person or an agent can meet in the Erden CLI or in a publication: one line of
 * cause and the fix as steps, with exact commands where a command is the step. The CLI prints an entry under the error
 * it belongs to and puts it in the `erden.error/v1` document; the docs have one advisory page per entry, built from
 * this file, at `https://erden.sh/docs/errors/<slug>`.
 *
 * This file is plain data with no imports, so a docs generator can load it as it is. Codes are only ever added; a code
 * keeps its meaning and its page. A step's command uses only commands this CLI has, or a plain shell command.
 */

/** One step of a fix. A command runs as written; a step without one is an edit or a decision. */
export interface RecoveryStep {
    readonly description: string;
    readonly command?: string;
}

export interface ErrorRecoveryEntry {
    /** The part of Erden the code belongs to; the error reference groups its pages by it. */
    readonly family: string;
    /** One line: what happened and the usual reason. */
    readonly cause: string;
    /** The oldest Erden CLI release that gets past this error, when a newer release is the fix. */
    readonly minimumCliVersion?: string;
    readonly fix: ReadonlyArray<RecoveryStep>;
}

export const ERROR_RECOVERY_CATALOG: Readonly<Record<string, ErrorRecoveryEntry>> = Object.freeze({
    ACCESS_DENIED: {
        family: 'login',
        cause: 'The person denied the device sign-in in the browser.',
        fix: [{ description: 'Start a new sign-in and approve it', command: 'erden login' }],
    },
    AUTHENTICATION_REQUIRED: {
        family: 'login',
        cause: 'A device login endpoint that needs a signed-in browser session or a bearer credential was called without one.',
        fix: [{ description: 'Sign in again', command: 'erden login' }],
    },
    CHECK_DEPENDENCY_EDGE_MISMATCH: {
        family: 'check',
        cause: 'The dependencies an installed package declares for itself differ from the graph recorded in the project erden.lock.',
        fix: [
            { description: 'Resolve the whole graph again', command: 'erden update' },
            { description: 'Install the result', command: 'erden install' },
            { description: 'Run the check again', command: 'erden check' },
        ],
    },
    CHECK_DEPENDENCY_IDENTITY_MISMATCH: {
        family: 'check',
        cause: 'An installed dependency is not the package the lock names: its canonical IRI or version differs, or it was published with a different reasoner or validator than this Erden release.',
        fix: [
            { description: 'Reinstall the locked dependencies', command: 'erden install' },
            {
                description: 'If it repeats, pick a release published under the current toolchain',
                command: 'erden update <identifier>',
            },
        ],
    },
    CHECK_DEPENDENCY_MANIFEST_INVALID: {
        family: 'check',
        cause: "An installed dependency's manifest cannot be read by this Erden release: the installed copy is damaged, or the package was published with a newer Erden release and uses a manifest field this one does not know.",
        fix: [
            {
                description: 'If a diagnostic names an unknown field or a newer CLI, upgrade the Erden CLI',
                command: 'curl -fsSL https://erden.sh/install | sh',
            },
            { description: 'Replace the installed copy of the dependencies', command: 'erden install' },
            { description: 'Check again', command: 'erden check' },
            {
                description: 'If you cannot upgrade, depend on an older release of the dependency the message names',
                command: 'erden add <identifier>@<older-range>',
            },
        ],
    },
    CHECK_DEPENDENCY_SOURCE_INVALID: {
        family: 'check',
        cause: 'A file inside an installed dependency under .erden is unreadable, altered, not valid, or a selector declared by that dependency matches no file.',
        fix: [
            { description: 'Reinstall the locked dependencies', command: 'erden install' },
            {
                description: 'If the same dependency fails again, remove the installed copy and reinstall',
                command: 'rm -rf .erden && erden install',
            },
            {
                description: 'If it still fails, the published package itself is broken: move to another version',
                command: 'erden update <identifier>',
            },
        ],
    },
    CHECK_DUPLICATE_DISCOVERED_SOURCE: {
        family: 'check',
        cause: 'Two source selectors in the manifest (for example a folder and a file inside it) pick the same file for the same stage.',
        fix: [
            {
                description:
                    'In the manifest sources section, remove or narrow one of the selectors named in each listed diagnostic',
            },
            { description: 'Run the check again', command: 'erden check' },
        ],
    },
    CHECK_FAILED: {
        family: 'check',
        cause: 'The check ran to the end and the project did not pass it; the failed stages in the report say what is wrong.',
        fix: [
            {
                description:
                    'Read the Failures section of the report: each failure code listed with this error has its own fix',
            },
            { description: 'Get the same report as one JSON document', command: 'erden check --json' },
        ],
    },
    CHECK_INSTALL_BUSY: {
        family: 'check',
        cause: 'Another install is writing .erden right now, or an earlier install was interrupted and left .erden.stage-* or .erden.backup-* folders.',
        fix: [
            {
                description:
                    'Wait for any running erden install to finish, then run install again to finish or roll back the leftover',
                command: 'erden install',
            },
            { description: 'Run the check again', command: 'erden check' },
        ],
    },
    CHECK_INSTALL_INVALID: {
        family: 'check',
        cause: 'The .erden directory does not match erden.lock: files were changed, removed or added, or a locked package layer is absent.',
        fix: [
            { description: 'Reinstall the exact locked dependencies', command: 'erden install' },
            {
                description: 'If install cannot repair it, remove the installed copy and install again',
                command: 'rm -rf .erden && erden install',
            },
            { description: 'Run the check again', command: 'erden check' },
        ],
    },
    CHECK_INSTALL_MISSING: {
        family: 'check',
        cause: 'The lock lists dependencies but the project has no .erden directory with them installed.',
        fix: [
            { description: 'Install the locked dependencies', command: 'erden install' },
            { description: 'Run the check again', command: 'erden check' },
        ],
    },
    CHECK_LOCK_INVALID: {
        family: 'check',
        cause: 'erden.lock exists but cannot be trusted: it was edited by hand, is not in the exact canonical form, does not have file mode 0644, or an interrupted install left .erden.dependencies.* files in the project.',
        fix: [
            {
                description: 'Let install recover an interrupted transaction and rewrite the lock',
                command: 'erden install',
            },
            {
                description: 'If that fails with INSTALL_PROJECT_LOCK_INVALID, reset the file mode',
                command: 'chmod 644 erden.lock',
            },
            {
                description: 'If it still fails, delete the lock and resolve again',
                command: 'rm erden.lock && erden install',
            },
            { description: 'Run the check again', command: 'erden check' },
        ],
    },
    CHECK_LOCK_MISSING: {
        family: 'check',
        cause: 'The project (or an installed dependency) has no erden.lock, and check never writes one.',
        fix: [
            { description: 'Create the lock and install dependencies', command: 'erden install' },
            { description: 'Run the check again', command: 'erden check' },
        ],
    },
    CHECK_LOCK_STALE: {
        family: 'check',
        cause: 'erden.lock no longer matches the manifest or this Erden release: dependencies, the registry, or the root identity changed in the manifest, or the lock was written by a different reasoner or validator version.',
        fix: [
            { description: 'Re-lock the project with the current manifest and toolchain', command: 'erden install' },
            { description: 'Run the check again', command: 'erden check' },
            { description: 'Commit the updated erden.lock', command: 'git add erden.lock' },
        ],
    },
    CHECK_MANIFEST_AMBIGUOUS: {
        family: 'check',
        cause: 'The project directory holds more than one recognized manifest file (for example erden.json and erden.yaml, or two names that differ only by case).',
        fix: [
            { description: 'List the manifest files in the project root', command: 'ls -la' },
            {
                description: 'Delete all but one manifest file, or select one explicitly',
                command: 'erden check --config <manifest-file>',
            },
        ],
    },
    CHECK_MANIFEST_INVALID: {
        family: 'check',
        cause: 'The project manifest (erden.config.*) was read and has errors; each line under the message names the position, a diagnostic code and what is wrong.',
        fix: [
            {
                description:
                    'Fix each listed diagnostic in the manifest; every diagnostic code has its own advisory page',
            },
            { description: 'Check again', command: 'erden check' },
        ],
    },
    CHECK_MANIFEST_UNAVAILABLE: {
        family: 'check',
        cause: 'No readable manifest was selected: none exists in the directory, the --config path is wrong or has an unsupported extension, the file is not UTF-8, the file mode is not 0644, or the project path passes through a symbolic link.',
        fix: [
            {
                description: 'Check that a manifest exists in the project directory and look at its mode',
                command: 'ls -la',
            },
            { description: 'Reset the manifest file mode', command: 'chmod 644 <manifest-file>' },
            { description: 'Run the check from the real project path', command: 'cd "$(realpath .)" && erden check' },
            { description: 'If there is no project yet, create one', command: 'erden init <dir>' },
        ],
    },
    CHECK_NATIVE_GATE_REFUSED: {
        family: 'check',
        cause: 'The native gate (erden-gate) refused the check because a qualified engine is missing, altered or not the pinned identity, or it failed in a way it did not classify; nothing else ran.',
        fix: [
            { description: 'See whether the reasoner and validator are intact', command: 'erden doctor' },
            {
                description:
                    'Rebuild or reinstall the native gate and the engines, or turn the nativeGate future flag off',
            },
            { description: 'Run the check again', command: 'erden check' },
        ],
    },
    CHECK_NATIVE_GATE_UNAVAILABLE: {
        family: 'check',
        cause: 'erden check-native found no native gate for this machine: ERDEN_NATIVE_GATE is unset or names no file, there is no source build, or the runtime is not linux x64 (glibc).',
        fix: [
            { description: 'Point ERDEN_NATIVE_GATE at the absolute path of an erden-gate build' },
            { description: 'Or run the full check instead', command: 'erden check' },
        ],
    },
    CHECK_NATIVE_GATE_UNSUPPORTED: {
        family: 'check',
        cause: 'The native gate checks a subset of projects (one erden.config.json, Turtle shapes, asserted competency questions, no dependencies, default limits), and this project or setting is outside it.',
        fix: [{ description: 'Run the full check, which checks every project', command: 'erden check' }],
    },
    CHECK_ONTOLOGY_OPERATION_FAILED: {
        family: 'check',
        cause: 'A source, reasoning or validation step failed with an error that carries no code of its own.',
        fix: [
            { description: 'Confirm the runtime is healthy', command: 'erden doctor' },
            { description: 'Run the check again', command: 'erden check' },
        ],
    },
    CHECK_OPERATION_FAILED: {
        family: 'check',
        cause: 'An unexpected error escaped the check; the CLI replaced it with this generic code and dropped the original error.',
        fix: [
            { description: 'Confirm the runtime is healthy', command: 'erden doctor' },
            { description: 'Run the check again', command: 'erden check' },
        ],
    },
    CHECK_PACKAGING_LINT_FAILED: {
        family: 'publication',
        cause: 'The registry linted the package and found packaging errors, most often an owl:imports of an ontology that is not among the declared dependencies.',
        fix: [
            {
                description: 'Upgrade to an Erden CLI release that has the erden lint command',
                command: 'curl -fsSL https://erden.sh/install | sh',
            },
            {
                description:
                    'Run erden lint --release-version <version> in the project; each finding names the rule, the file and line, and its fix',
            },
            {
                description: 'Declare the package that publishes each imported ontology',
                command: 'erden add <identifier>@<range>',
            },
            { description: 'Publish the same version again', command: 'erden publish <version>' },
        ],
    },
    CHECK_PUBLICATION_CANDIDATE_CHANGED: {
        family: 'publication',
        cause: 'The stored package changed while the registry was validating it.',
        fix: [
            { description: 'Publish the same version again', command: 'erden publish <version>' },
            {
                description:
                    "If it fails the same way again, only the registry's operator can fix it; give them the attempt ID",
            },
        ],
    },
    CHECK_PUBLICATION_CANDIDATE_CONSUMED: {
        family: 'publication',
        cause: 'The registry tried to validate the same stored candidate twice in one worker, which it never allows.',
        fix: [
            { description: 'Publish the same version again', command: 'erden publish <version>' },
            {
                description:
                    "If it fails the same way again, only the registry's operator can fix it; give them the attempt ID",
            },
        ],
    },
    CHECK_PUBLICATION_CANDIDATE_INVALID: {
        family: 'publication',
        cause: 'At validation the stored package could not be read back as one authenticated Erden package.',
        fix: [
            { description: 'Pack and publish again with the current CLI release', command: 'erden publish <version>' },
            {
                description:
                    "If it fails the same way again, only the registry's operator can fix it; give them the attempt ID",
            },
        ],
    },
    CHECK_PUBLICATION_DEPENDENCY_INVALID: {
        family: 'publication',
        cause: 'At validation a locked dependency could not be loaded from the registry as the exact release the lockfile names.',
        fix: [
            { description: 'Resolve the dependencies again against the registry', command: 'erden install' },
            { description: 'Check the project', command: 'erden check' },
            { description: 'Publish the same version again', command: 'erden publish <version>' },
        ],
    },
    CHECK_REPORT_CONSTRUCTION_FAILED: {
        family: 'check',
        cause: 'The check ran but its results did not fit the report format; this is a defect in Erden, not in the project.',
        fix: [
            { description: 'Confirm the runtime is healthy', command: 'erden doctor' },
            { description: 'Run the check again and, if it repeats, report it', command: 'erden check' },
        ],
    },
    CHECK_REQUEST_TOO_LARGE: {
        family: 'publication',
        cause: "The ontology's reasoner request is larger than the size limit, ERDEN_REASONER_MAX_REQUEST_BYTES (16 MiB unless set); a registry applies its own limit to a publication.",
        fix: [
            {
                description:
                    'For a local check, raise the limit (up to 134217728 bytes); to reproduce a registry, use its value',
                command: 'ERDEN_REASONER_MAX_REQUEST_BYTES=<bytes> erden check --offline',
            },
            {
                description:
                    'Move large instance data into a separate layer so the ontology itself reasons within the limit',
            },
            { description: "Only the registry's operator can raise ERDEN_REASONER_MAX_REQUEST_BYTES on the registry" },
        ],
    },
    CHECK_STDOUT_OVERFLOW: {
        family: 'publication',
        cause: "The reasoner's answer for this ontology is larger than this registry's size limit, ERDEN_REASONER_MAX_REQUEST_BYTES.",
        fix: [
            {
                description:
                    'For a local check, raise the limit (up to 134217728 bytes); to reproduce a registry, use its value',
                command: 'ERDEN_REASONER_MAX_REQUEST_BYTES=<bytes> erden check --offline',
            },
            {
                description:
                    'Move large instance data into a separate layer so the ontology itself reasons within the limit',
            },
            { description: "Only the registry's operator can raise ERDEN_REASONER_MAX_REQUEST_BYTES on the registry" },
        ],
    },
    CHECK_TOOLCHAIN_UNAVAILABLE: {
        family: 'check',
        cause: 'Erden could not find or verify its bundled reasoner and validator for this machine: the platform is unsupported, the binary is missing or altered, or a source checkout has no reasoner build.',
        fix: [
            {
                description: 'See which part of the runtime is missing and which platforms are supported',
                command: 'erden doctor',
            },
            {
                description:
                    'Reinstall the Erden CLI for this platform, or follow the guidance line printed under the error',
            },
            { description: 'Run the check again', command: 'erden check' },
        ],
    },
    CLIENT_ABORTED: {
        family: 'client',
        cause: "The caller's own deadline or cancel signal stopped the request: the 2-hour upload limit, the 5-minute publication wait, the 10-minute sign-in window or the query limit.",
        fix: [
            {
                description: 'Run the command again; for a publication that was accepted, wait for it instead',
                command: 'erden publication <attempt-id> --wait',
            },
        ],
    },
    CLIENT_CONFLICT: {
        family: 'client',
        cause: 'The registry answered 409: for a publish, the version exists already, another attempt for the project is active, or the --create visibility or a dependency is not acceptable; for a read, a cursor or limit is no longer valid.',
        fix: [
            {
                description: 'For a publish, wait for the active attempt or publish the next version',
                command: 'erden publish <next-version>',
            },
            { description: 'For a read, run the command again from the start' },
        ],
    },
    CLIENT_INPUT_INVALID: {
        family: 'client',
        cause: 'The request was refused before or by the registry as malformed: a non-canonical origin, alias, IRI, version or attempt ID, an archive that changed while it was read, a 400 answer, or a credential file that is not a plain file owned by the user.',
        fix: [
            {
                description:
                    'Check the registry origin and identifiers in the project manifest and on the command line',
            },
            {
                description:
                    'If it happens on login or logout, make sure the Erden credentials directory is a real directory owned by the current user, then sign in again',
                command: 'erden login',
            },
        ],
    },
    CLIENT_NOT_FOUND: {
        family: 'client',
        cause: 'The registry answered 404: the project, release, alias or attempt does not exist, or it exists and this account may not see it (the registry answers the same for both).',
        fix: [
            { description: 'Check the identifier, version and registry' },
            { description: 'Sign in with an account that can see it', command: 'erden login' },
            {
                description: 'For a first publish, create the project',
                command: 'erden publish <version> --create --visibility private --yes',
            },
        ],
    },
    CLIENT_RESPONSE_INVALID: {
        family: 'client',
        cause: 'The answer is not what an Erden registry sends: a redirect, another origin, wrong headers or media type, a body that does not decode, an unexpected status, or an answer about a different release or attempt.',
        fix: [
            {
                description: 'Check that the origin is an Erden registry and not a website or proxy page',
                command: 'erden login --registry https://registry.erden.sh',
            },
            { description: 'Install the current CLI release if the registry is newer than the CLI' },
        ],
    },
    CLIENT_RETRYABLE: {
        family: 'client',
        cause: 'The registry answered 503: it is restarting, its database or object storage is unavailable, or it is at capacity.',
        fix: [
            { description: 'Wait a minute and run the command again' },
            {
                description: 'For an accepted publication, check the attempt instead of publishing again',
                command: 'erden publication <attempt-id> --wait',
            },
        ],
    },
    CLIENT_RETRY_EXHAUSTED: {
        family: 'client',
        cause: 'Three tries in a row failed with a network error, a timeout or a 503.',
        fix: [
            {
                description:
                    'Check the network connection and the registry origin, wait a minute, then run the command again',
            },
        ],
    },
    CLIENT_TIMEOUT: {
        family: 'client',
        cause: 'One request got no answer within its time limit (at most 5 minutes; an upload stops after its idle limit).',
        fix: [{ description: 'Check the network and run the command again' }],
    },
    CLIENT_TOO_LARGE: {
        family: 'client',
        cause: 'The package archive is larger than the registry accepts (513 MiB), or the query text is over 8192 bytes.',
        fix: [
            {
                description: 'Keep large or generated files out of the package with .erdenignore, then pack again',
                command: 'erden pack <version>',
            },
            { description: 'Split large data into a separate layer and publish it by itself' },
        ],
    },
    CLIENT_TRANSPORT: {
        family: 'client',
        cause: 'The connection failed before an answer arrived: DNS, TLS, connection refused or reset, or no network.',
        fix: [
            {
                description: 'Check the network and that the registry origin is right',
                command: 'erden login --registry https://registry.erden.sh',
            },
        ],
    },
    CLIENT_UNAUTHORIZED: {
        family: 'client',
        cause: 'The registry rejected the credential (401), or the CLI found the stored credential expired, malformed or for another origin before sending anything.',
        fix: [{ description: 'Sign in again to the registry the project names', command: 'erden login' }],
    },
    CLI_NOT_SIGNED_IN: {
        family: 'publication',
        cause: 'No usable credential is stored for the registry this command talks to: none was saved, it expired, or it belongs to another registry.',
        fix: [
            {
                description:
                    'Sign in from the project directory, so the sign-in goes to the registry the manifest names',
                command: 'erden login',
            },
            { description: 'Run the command again' },
        ],
    },
    CLI_OPERATIONAL_FAILURE: {
        family: 'cli',
        cause: 'A command threw an error that no command-specific handler caught; the most common real cause is a project manifest in or above the current directory that cannot be read while the CLI looks up which registry to use.',
        fix: [
            {
                description: 'Name the registry explicitly so the manifest is not consulted (login and logout only)',
                command: 'erden login --registry https://registry.erden.sh',
            },
            { description: 'See what is wrong with the nearest manifest', command: 'erden check --offline' },
            { description: 'Verify the installation', command: 'erden doctor' },
        ],
    },
    CLI_PUBLICATION_ACTIVE: {
        family: 'publication',
        cause: '--report was asked for an attempt that is still queued or validating, so there is no report yet.',
        fix: [
            {
                description: 'Wait for the attempt to finish and print its report',
                command: 'erden publication <attempt-id> --wait --report',
            },
        ],
    },
    CLI_PUBLICATION_FAILED: {
        family: 'publication',
        cause: 'The attempt or its report could not be read: there is no usable credential for the registry, the attempt ID is unknown to this registry or belongs to another account, or the registry could not be reached.',
        fix: [
            {
                description: 'Sign in to the registry that holds the attempt',
                command: 'erden login --registry https://registry.erden.sh',
            },
            {
                description: 'Ask again, naming the registry the attempt was published to',
                command: 'erden publication <attempt-id> --registry https://registry.erden.sh',
            },
            {
                description: 'If it still fails, publish again to get a new attempt ID',
                command: 'erden publish <version>',
            },
        ],
    },
    CLI_PUBLICATION_RESPONSE_MISMATCH: {
        family: 'publication',
        cause: "The registry's answer names a different project, version or attempt than the one that was asked for, so the CLI refused it.",
        fix: [
            { description: 'Ask for the attempt again', command: 'erden publication <attempt-id> --wait' },
            {
                description: 'If it repeats, upgrade the Erden CLI: the registry may answer in a newer form',
                command: 'curl -fsSL https://erden.sh/install | sh',
            },
        ],
    },
    CLI_PUBLICATION_TIMEOUT: {
        family: 'publication',
        cause: 'The attempt was still queued or validating when the CLI stopped waiting: after 2 hours, or 5 minutes without any answer from the registry, in erden publish; after 5 minutes in erden publication --wait.',
        fix: [
            {
                description: 'Keep waiting for the same attempt; this does not publish again',
                command: 'erden publication <attempt-id> --wait',
            },
            {
                description:
                    'If it stays queued for hours, the registry has no validation worker running; only its operator can fix that',
            },
        ],
    },
    CLI_PUBLISH_FAILED: {
        family: 'publication',
        cause: "erden publish stopped before the registry accepted the upload: most often there is no usable credential for the project's registry, the project is not on the registry yet and --create was not passed, the version already exists, or the registry could not be reached.",
        fix: [
            { description: 'Sign in to the registry the project manifest names', command: 'erden login' },
            { description: 'Check that the project packs locally', command: 'erden check --offline' },
            {
                description: 'For a project that is not on the registry yet, create it with the first publish',
                command: 'erden publish <version> --create --visibility private --yes',
            },
            {
                description: 'If the version was published before, publish the next version',
                command: 'erden publish <next-version>',
            },
        ],
    },
    CLI_PUBLISH_PROJECT_CHANGED: {
        family: 'publication',
        cause: "The manifest's alias, canonical IRI or registry changed while the package was being built, so nothing was uploaded.",
        fix: [
            {
                description: 'Publish again without editing the manifest while it runs',
                command: 'erden publish <version>',
            },
        ],
    },
    CLI_QUERY_FAILED: {
        family: 'query',
        cause: "The query could not be sent or its answer could not be trusted: the registry could not be reached, it answered something outside the query protocol, or the result's checksum did not match.",
        fix: [
            {
                description:
                    'Check that the registry is reachable and the identifier and version are exact, then run it again',
                command: 'erden query <identifier>@<version> --file <path>',
            },
            {
                description: 'Name the registry explicitly if the release lives elsewhere',
                command: 'erden query <identifier>@<version> --file <path> --registry https://registry.erden.sh',
            },
        ],
    },
    CLI_QUERY_FILE_INVALID: {
        family: 'query',
        cause: 'The --file path does not exist, cannot be read, or is not a regular file (a directory, symbolic link, device or pipe).',
        fix: [
            {
                description: 'Point --file at a regular file that holds the SPARQL text',
                command: 'erden query <identifier>@<version> --file query.rq',
            },
            {
                description: 'Or send the text on standard input',
                command: 'erden query <identifier>@<version> --stdin < query.rq',
            },
        ],
    },
    CLI_QUERY_TIMEOUT: {
        family: 'query',
        cause: "No answer arrived within the CLI's limit (the registry's 60-second query limit plus 30 seconds), or a request timed out.",
        fix: [
            { description: 'Run the query again', command: 'erden query <identifier>@<version> --file <path>' },
            {
                description:
                    'If it times out again, make the query cheaper: fewer patterns, a LIMIT, no long property paths',
            },
        ],
    },
    CLI_QUERY_UNAUTHORIZED: {
        family: 'query',
        cause: 'The stored credential for this registry is expired, malformed or for another origin, or the registry rejected it (401).',
        fix: [
            {
                description: 'Sign in again to the registry being queried',
                command: 'erden login --registry https://registry.erden.sh',
            },
            { description: 'Run the query again', command: 'erden query <identifier>@<version> --file <path>' },
        ],
    },
    CLI_QUERY_UNSUPPORTED: {
        family: 'query',
        cause: 'The registry answered the query endpoint with a 404 that is not a query error body, so it does not offer release queries.',
        fix: [
            {
                description: 'Query the hosted registry, or a registry version that has release queries',
                command: 'erden query <identifier>@<version> --file <path> --registry https://registry.erden.sh',
            },
        ],
    },
    CLI_REGISTRY_UNNAMED: {
        family: 'publication',
        cause: 'The project manifest has no usable registry field, so the CLI does not know which registry the project belongs to.',
        fix: [
            {
                description:
                    'Add the registry to the manifest, for the hosted registry: "registry": "https://registry.erden.sh"',
            },
            { description: 'Refresh the lockfile against that registry', command: 'erden install' },
            { description: 'Run the command again' },
        ],
    },
    CLI_RUNTIME_UNAVAILABLE: {
        family: 'cli',
        cause: 'This copy of the CLI was started without its registry transport, which only happens when it is embedded or its installation is incomplete.',
        fix: [
            { description: 'Install the released CLI again', command: 'curl -fsSL https://erden.sh/install | sh' },
            { description: 'Verify the installation', command: 'erden doctor' },
        ],
    },
    CLI_USAGE: {
        family: 'cli',
        cause: 'The command line is not one the CLI accepts: an unknown command or flag, a missing value, or a combination that is not allowed.',
        fix: [
            {
                description: 'Read the usage for the command; the message says which argument was refused',
                command: 'erden help',
            },
        ],
    },
    DEVICE_CODE_INVALID: {
        family: 'login',
        cause: 'The device code sent to the exchange endpoint is unknown, expired or already used on the registry.',
        fix: [{ description: 'Start a new sign-in', command: 'erden login' }],
    },
    DEVICE_LOGIN_CLOSED: {
        family: 'login',
        cause: 'The registry closed the sign-in: the request was denied in the browser (403 ACCESS_DENIED), or the device code is no longer valid on the registry (400 DEVICE_CODE_INVALID).',
        fix: [
            {
                description:
                    'Start a new sign-in, open the printed URL, enter the code and approve it within 10 minutes',
                command: 'erden login',
            },
        ],
    },
    DEVICE_LOGIN_EXPIRED: {
        family: 'login',
        cause: "Nobody approved the code in the browser before the sign-in's lifetime (10 minutes) ran out.",
        fix: [
            {
                description: 'Start a new sign-in and approve it in the browser within 10 minutes',
                command: 'erden login',
            },
        ],
    },
    DEVICE_LOGIN_FAILED: {
        family: 'login',
        cause: 'The sign-in could not be started, polled or saved: the registry could not be reached, it answered something that is not the device login protocol, or the credential file could not be written.',
        fix: [
            {
                description:
                    'If the output says the origin did not answer as an Erden registry, sign in to the hosted registry',
                command: 'erden login --registry https://registry.erden.sh',
            },
            { description: 'Otherwise check the network and try again', command: 'erden login' },
            {
                description:
                    'If it still fails, check that the Erden credentials directory under the user configuration directory (erden/credentials/v1) is a real directory owned by the current user, not a symbolic link',
            },
        ],
    },
    DEVICE_LOGIN_RETRYABLE: {
        family: 'login',
        cause: "The registry's sign-in service failed for a reason it treats as temporary (its database, or any error it does not recognize).",
        fix: [
            { description: 'Wait a minute and try again', command: 'erden login' },
            { description: "If it keeps failing, the registry's operator has to look at the registry" },
        ],
    },
    DEVICE_LOGOUT_FAILED: {
        family: 'login',
        cause: 'The registry did not confirm that the credential was revoked (network failure, 503, or an answer other than {revoked: true}), or the stored credential file could not be read or removed; the local credential is kept.',
        fix: [
            { description: 'Check the network and try again', command: 'erden logout' },
            {
                description: 'To drop a credential the registry no longer accepts, sign in again, which replaces it',
                command: 'erden login',
            },
        ],
    },
    DOCTOR_OPERATIONAL_FAILURE: {
        family: 'doctor',
        cause: 'Doctor itself crashed while inspecting Node, the reasoner or the SHACL engine, which means the installation is damaged in a way doctor did not expect.',
        fix: [
            { description: 'Check the Node version Erden runs on', command: 'node --version' },
            { description: 'Reinstall the Erden CLI, then run doctor again', command: 'erden doctor' },
        ],
    },
    INIT_INVALID_OPTIONS: {
        family: 'init',
        cause: 'A value given to erden init is not valid: the alias is not @scope/name in lower case, the canonical IRI or an owned prefix is not an absolute IRI that can be written in Turtle, or the target path is unsafe.',
        fix: [
            {
                description: 'Run init again with an absolute IRI and a lower-case scoped alias',
                command:
                    'erden init my-ontology --canonical-iri https://example.org/my-ontology --alias @example/my-ontology',
            },
            { description: 'If you passed --owned-prefix, make it an absolute IRI ending in # or /' },
        ],
    },
    INIT_PARENT_UNAVAILABLE: {
        family: 'init',
        cause: 'The folder that should hold the new project does not exist, passes through a symbolic link, or is spelled differently from its real path.',
        fix: [
            { description: 'Create the parent folder if it is missing', command: 'mkdir -p "$(dirname <dir>)"' },
            { description: 'Find the real path of the parent', command: 'realpath "$(dirname <dir>)"' },
            { description: 'Run init again using that real path', command: 'erden init <real-parent>/<name>' },
        ],
    },
    INIT_ROLLBACK_UNSAFE: {
        family: 'init',
        cause: 'Another process changed the new project directory or its staging directory while init was writing, so init stopped and left what it had written in place.',
        fix: [
            {
                description: 'Look for the half-written target and a hidden staging folder beside it',
                command: 'ls -la "$(dirname <dir>)"',
            },
            {
                description:
                    'Delete the target and any .<name>.erden-init-* folder after checking they hold nothing you need',
            },
            { description: 'Run init again', command: 'erden init <dir>' },
        ],
    },
    INIT_TARGET_EXISTS: {
        family: 'init',
        cause: 'The target directory already exists (an empty directory counts, and so does a name that differs only by case or Unicode form).',
        fix: [
            { description: 'Pick a directory name that does not exist yet', command: 'erden init <new-dir>' },
            { description: 'Or remove the empty directory first, then run init again', command: 'rmdir <dir>' },
        ],
    },
    INIT_TRANSACTION_FAILED: {
        family: 'init',
        cause: 'Init could not write the scaffold (no write permission, full disk, unusual filesystem) or could not identify the bundled reasoner and validator; nothing was left behind.',
        fix: [
            { description: 'Check that the Erden runtime is healthy', command: 'erden doctor' },
            {
                description: 'Check that you can write to the parent folder',
                command: 'touch "$(dirname <dir>)/.write-test" && rm "$(dirname <dir>)/.write-test"',
            },
            { description: 'Run init again', command: 'erden init <dir>' },
        ],
    },
    INSTALL_PROJECT_BUSY: {
        family: 'install',
        cause: 'Another erden install, add, remove or update is running in this project and holds its install lock (.erden.install-lock.json). A lock left by a command that stopped is taken over once its process is provably gone; one whose process Erden cannot check (on another machine, from before a reboot, on macOS or Windows) is never taken over automatically.',
        fix: [
            { description: 'Wait for the other erden command in this project to finish' },
            { description: 'Run your erden install, add, remove or update command again' },
            {
                description:
                    'If the message names a process Erden cannot check and you know it has stopped, remove the lock it names',
                command: 'rm .erden.install-lock.json',
            },
        ],
    },
    INSTALL_PROJECT_FROZEN_LOCK_REQUIRED: {
        family: 'install',
        cause: 'With --frozen-lockfile, erden.lock is missing or does not match the manifest and the current Erden toolchain, and install may not rewrite it.',
        fix: [
            { description: 'Update the lock without the flag', command: 'erden install' },
            { description: 'Commit the new lock', command: 'git add erden.lock' },
            { description: 'Run the frozen install again', command: 'erden install --frozen-lockfile' },
        ],
    },
    INSTALL_PROJECT_INVALID_INPUT: {
        family: 'install',
        cause: 'The install options could not be used, or the default package store location could not be worked out (HOME is unset or not an absolute path).',
        fix: [
            { description: 'Check where the store would be', command: 'erden store path' },
            {
                description:
                    'Set HOME (or XDG_DATA_HOME, or LOCALAPPDATA on Windows) to an absolute path and run install again',
                command: 'erden install',
            },
        ],
    },
    INSTALL_PROJECT_LOCK_INVALID: {
        family: 'install',
        cause: 'erden.lock cannot be trusted (hand-edited, not canonical, wrong file mode, unsupported version) or the manifest or lock changed on disk while install was running.',
        fix: [
            {
                description:
                    'Make sure no other erden command or editor is writing the project, then reset the lock file mode',
                command: 'chmod 644 erden.lock',
            },
            { description: 'Run install again', command: 'erden install' },
            {
                description: 'If it still fails, delete the lock and resolve again',
                command: 'rm erden.lock && erden install',
            },
        ],
    },
    INSTALL_PROJECT_MANIFEST_UNAVAILABLE: {
        family: 'install',
        cause: 'Install could not use the project manifest: none was found, it has a syntax or schema error, there is more than one, its file mode is not 0644, or the path passes through a symbolic link.',
        fix: [
            {
                description:
                    'Read the diagnostic and "Caused by" lines under the error: they name the manifest problem; the check lists it too',
                command: 'erden check',
            },
            {
                description:
                    'If check reports only CHECK_MANIFEST_UNAVAILABLE, confirm the manifest exists and reset its mode',
                command: 'chmod 644 <manifest-file>',
            },
            {
                description: 'Run the command from the real project path, not through a symbolic link',
                command: 'cd "$(realpath .)"',
            },
            { description: 'Run install again', command: 'erden install' },
        ],
    },
    INSTALL_PROJECT_OFFLINE_LOCK_REQUIRED: {
        family: 'install',
        cause: 'With --offline, the project has dependencies but no matching erden.lock, and resolving one needs the registry.',
        fix: [
            { description: 'Run one install with network access to write the lock', command: 'erden install' },
            { description: 'Then offline installs work from the local store', command: 'erden install --offline' },
        ],
    },
    INSTALL_PROJECT_PACKAGES_UNAVAILABLE: {
        family: 'install',
        cause: 'Some locked packages are not usable from the local store: missing or corrupt while offline or with no registry in the lock, or busy because another install is writing them.',
        fix: [
            {
                description: 'If lines say "busy", wait for the other erden install to finish and retry',
                command: 'erden install',
            },
            {
                description: 'If lines say "missing" or "corrupt" and you used --offline, run once with network access',
                command: 'erden install',
            },
            { description: 'Check the store if it repeats', command: 'erden store status' },
        ],
    },
    INSTALL_PROJECT_REGISTRY_UNAVAILABLE: {
        family: 'install',
        cause: 'A locked package had to be downloaded and the registry could not be reached, refused the request, or does not have that exact archive.',
        fix: [
            { description: 'Check network access and the registry origin in the manifest registry field' },
            { description: 'Sign in again if the registry or package is private', command: 'erden login' },
            { description: 'Retry', command: 'erden install' },
            { description: 'If the registry no longer has the locked archive, resolve again', command: 'erden update' },
        ],
    },
    INSTALL_PROJECT_RESOLUTION_FAILED: {
        family: 'install',
        cause: 'No set of published versions satisfies the manifest dependencies: an alias or version does not exist, ranges conflict, a dependency was published under another Erden toolchain, the lock names another registry, or the registry answer was unusable.',
        fix: [
            {
                description:
                    'If the message names an alias, IRI, toolchain or registry, fix that dependency entry in the manifest, or follow the instruction in the message',
            },
            {
                description:
                    'If the message is only "The dependency closure could not be resolved", check the runtime first',
                command: 'erden doctor',
            },
            { description: 'Sign in again if the registry is private', command: 'erden login' },
            { description: 'Run install again', command: 'erden install' },
        ],
    },
    INSTALL_PROJECT_STORE_FAILURE: {
        family: 'install',
        cause: 'The local package store or the project .erden folder could not be read, written or verified: permissions, disk space, a concurrent Erden process, a damaged store, or a downloaded archive that does not match its locked digest.',
        fix: [
            { description: 'Check store health', command: 'erden store status' },
            {
                description: 'Find the store folder and check permissions and free space there',
                command: 'erden store path',
            },
            { description: 'Remove the project install and retry', command: 'rm -rf .erden && erden install' },
        ],
    },
    INSTALL_PROJECT_TOOLCHAIN_UNAVAILABLE: {
        family: 'install',
        cause: 'Erden could not find or verify its bundled reasoner and validator, which every lock records.',
        fix: [
            { description: 'See what is missing', command: 'erden doctor' },
            {
                description: 'Reinstall the Erden CLI for this platform, then run install again',
                command: 'erden install',
            },
        ],
    },
    INSTALL_PROJECT_TRANSACTION_PENDING: {
        family: 'install',
        cause: 'An earlier install or dependency change was interrupted and left .erden.dependencies.* files that install could not roll back or finish by itself.',
        fix: [
            {
                description:
                    'Check that the manifest and erden.lock are the versions you want (compare with version control)',
                command: 'git status',
            },
            { description: 'Delete the leftover files listed in the output', command: 'rm .erden.dependencies.*' },
            { description: 'Run install again', command: 'erden install' },
        ],
    },
    LOCAL_QUERY_ENGINE_UNAVAILABLE: {
        family: 'query',
        cause: 'The local SPARQL engine could not run the query; the reason after the colon names why, and it is usually a damaged or missing engine binary in the installation.',
        fix: [
            { description: 'Check the installation', command: 'erden doctor' },
            {
                description: 'Reinstall the Erden CLI, then run the query again',
                command: 'curl -fsSL https://erden.sh/install | sh',
            },
        ],
    },
    LOCAL_QUERY_FORMAT_UNSUITED: {
        family: 'query',
        cause: 'The output format does not fit the query form: CSV and TSV hold SELECT and ASK answers, while CONSTRUCT and DESCRIBE return triples.',
        fix: [
            {
                description: 'Print the answer as N-Triples or JSON instead',
                command: 'erden query --json --file <path>',
            },
            { description: 'Or rewrite the query as SELECT or ASK to keep the table, CSV or TSV output' },
        ],
    },
    LOCAL_QUERY_INVALID: {
        family: 'query',
        cause: 'The query could not be parsed or run: it is not valid UTF-8 text or not valid SPARQL; the reason after the colon names where.',
        fix: [
            {
                description: 'Fix the query text at the position the reason names, then run it again',
                command: 'erden query --file <path>',
            },
        ],
    },
    LOCAL_QUERY_SERVICE_FORBIDDEN: {
        family: 'query',
        cause: 'The query uses SERVICE, which would send part of it over the network; local query never reaches the network.',
        fix: [
            {
                description: "Remove the SERVICE clause and query the project's own data, then run it again",
                command: 'erden query --file <path>',
            },
        ],
    },
    LOCAL_QUERY_TOO_LARGE: {
        family: 'query',
        cause: 'The query text is larger than the 1 MiB that local query reads.',
        fix: [
            {
                description:
                    "Shorten the query or move bulk data out of it into the project's ontology, then run it again",
                command: 'erden query --file <path>',
            },
        ],
    },
    LOCAL_QUERY_UPDATE_FORBIDDEN: {
        family: 'query',
        cause: 'The text is a SPARQL Update (INSERT, DELETE, LOAD and so on); local query runs read-only queries and never changes a project.',
        fix: [
            {
                description: 'Use SELECT, ASK, CONSTRUCT or DESCRIBE, then run it again',
                command: 'erden query --file <path>',
            },
            { description: 'To change the project, edit its ontology files and check them', command: 'erden check' },
        ],
    },
    OUTSIDE_PROFILE: {
        family: 'check',
        cause: 'A statement in the sources uses an OWL construct that Erden does not reason over yet, and the project is set to refuse such statements.',
        fix: [
            { description: 'Rewrite or remove the statement at the listed file, line and column' },
            { description: 'Or set outsideProfile to report so such statements are counted instead of refused' },
            { description: 'Run the check again', command: 'erden check' },
        ],
    },
    PACK_PROJECT_CANDIDATE_INVALID: {
        family: 'pack',
        cause: 'Erden checked the package against the rules a registry applies to a published release and found that the registry would refuse it; the text after the colon names the rule.',
        fix: [
            { description: 'Fix what the message names in the project', command: 'erden check' },
            { description: 'Pack again', command: 'erden pack' },
        ],
    },
    PACK_PROJECT_CODEC_FAILURE: {
        family: 'pack',
        cause: 'The archive could not be encoded, or the encoded archive failed its own validation; a defect in Erden or a project at the edge of a size limit.',
        fix: [
            { description: 'Check the runtime', command: 'erden doctor' },
            {
                description: 'Pack again; if it repeats, report it with the project size and file count',
                command: 'erden pack <version>',
            },
        ],
    },
    PACK_PROJECT_DEPENDENCY_UNREPRESENTABLE: {
        family: 'pack',
        cause: 'The manifest lists the same ontology twice under different keys (for example by alias and by canonical IRI), which a package cannot record.',
        fix: [
            { description: 'Remove one of the two keys', command: 'erden remove <identifier>' },
            { description: 'Pack again', command: 'erden pack <version>' },
        ],
    },
    PACK_PROJECT_INVALID_INPUT: {
        family: 'pack',
        cause: 'The version is not an exact semantic version (for example 1.2.0, no leading "v", no range) or carries build metadata other than +erden.N (for example 3.0.1+erden.2), or the --output path is not a .erdenpkg file outside the project in an existing folder.',
        fix: [
            { description: 'Pass an exact version', command: 'erden pack 1.2.0' },
            {
                description: 'If you use --output, name a .erdenpkg file in an existing folder outside the project',
                command: 'erden pack 1.2.0 --output ../dist/pkg-1.2.0.erdenpkg',
            },
        ],
    },
    PACK_PROJECT_LOCK_INVALID: {
        family: 'pack',
        cause: 'erden.lock is missing, stale, not canonical, or an interrupted install left transaction files; pack never writes the lock.',
        fix: [
            { description: 'Create or refresh the lock', command: 'erden install' },
            { description: 'Pack again', command: 'erden pack <version>' },
        ],
    },
    PACK_PROJECT_MANIFEST_NOT_PORTABLE: {
        family: 'pack',
        cause: 'A source selector or citation root in the manifest points outside the project directory, so the package could not carry it.',
        fix: [
            {
                description:
                    'Edit the manifest so every sources entry and citation root is a relative path inside the project (no ../, no absolute paths)',
            },
            { description: 'Pack again', command: 'erden pack <version>' },
        ],
    },
    PACK_PROJECT_MANIFEST_UNAVAILABLE: {
        family: 'pack',
        cause: 'No usable manifest was found (missing, invalid, ambiguous, wrong file mode, symlinked path), or --config names a file that is not a recognized manifest name.',
        fix: [
            {
                description:
                    'Read the diagnostic and "Caused by" lines under the error: they name the manifest problem; the check lists it too',
                command: 'erden check',
            },
            {
                description:
                    'If check reports only CHECK_MANIFEST_UNAVAILABLE, confirm the manifest exists and reset its mode',
                command: 'chmod 644 <manifest-file>',
            },
            {
                description: 'Run the command from the real project path, not through a symbolic link',
                command: 'cd "$(realpath .)"',
            },
            { description: 'Pack again', command: 'erden pack <version>' },
        ],
    },
    PACK_PROJECT_OUTPUT_EXISTS: {
        family: 'pack',
        cause: 'A different file already exists at the output path (an identical archive is accepted), or a name differing only by case is in the way.',
        fix: [
            { description: 'Remove the old archive', command: 'rm <output-file>' },
            { description: 'Or write somewhere else', command: 'erden pack <version> --output <other-file>.erdenpkg' },
        ],
    },
    PACK_PROJECT_REQUIRED_FILE_IGNORED: {
        family: 'pack',
        cause: 'A .gitignore or .erdenignore rule excludes the manifest, erden.lock, or every file matched by a source selector the manifest declares.',
        fix: [
            { description: 'Find the ignore rule that matches the file', command: 'git check-ignore -v erden.lock' },
            { description: 'Remove that rule from .gitignore or .erdenignore' },
            { description: 'Pack again', command: 'erden pack <version>' },
        ],
    },
    PACK_PROJECT_ROLLBACK_UNSAFE: {
        family: 'pack',
        cause: 'The write was interrupted or the output folder changed mid-write, and pack could not prove what it had written, so it left a hidden .erden-pack-* file or a partial archive in place.',
        fix: [
            {
                description: 'Look in the output folder for the archive and hidden staging files',
                command: 'ls -la <output-folder>',
            },
            { description: 'Delete the .erden-pack-* file and any partial .erdenpkg' },
            { description: 'Pack again', command: 'erden pack <version>' },
        ],
    },
    PACK_PROJECT_SOURCE_INVALID: {
        family: 'pack',
        cause: 'The project tree cannot be packed safely: it contains symbolic links, hard-linked files, names that differ only by case, too many or too large files, the path is not the real path, or files changed while packing.',
        fix: [
            {
                description: 'Stop editors or watchers that write into the project and pack again',
                command: 'erden pack <version>',
            },
            {
                description:
                    'Look for symbolic links and hard links inside the project and replace them with regular files',
                command: 'find . -type l -o -type f -links +1',
            },
            { description: 'Run from the real project path', command: 'cd "$(realpath .)" && erden pack <version>' },
        ],
    },
    PACK_PROJECT_TOOLCHAIN_UNAVAILABLE: {
        family: 'pack',
        cause: 'Erden could not find or verify its bundled reasoner and validator, which every package records.',
        fix: [
            { description: 'See what is missing', command: 'erden doctor' },
            { description: 'Reinstall the Erden CLI, then pack again', command: 'erden pack <version>' },
        ],
    },
    PACK_PROJECT_TRANSACTION_FAILED: {
        family: 'pack',
        cause: 'The archive was built but could not be written: the output folder is not writable, the disk is full, or the folder changed during the write; nothing was left behind.',
        fix: [
            { description: 'Check that the output folder exists and is writable', command: 'ls -ld <output-folder>' },
            { description: 'Pack again', command: 'erden pack <version>' },
        ],
    },
    PROJECT_DEPENDENCIES_AMBIGUOUS_IDENTIFIER: {
        family: 'dependencies',
        cause: 'A canonical IRI was given, but more than one dependency key in the manifest points at that ontology.',
        fix: [
            {
                description: 'Remove by the exact key (the alias) written in the manifest',
                command: 'erden remove @scope/name',
            },
        ],
    },
    PROJECT_DEPENDENCIES_COMMITTED_NOT_INSTALLED: {
        family: 'dependencies',
        cause: 'The manifest and erden.lock were updated, but downloading or installing the packages failed afterwards.',
        fix: [{ description: 'Retry the installation', command: 'erden install' }],
    },
    PROJECT_DEPENDENCIES_COMMIT_FAILED: {
        family: 'dependencies',
        cause: 'The new manifest and erden.lock could not be written together: no write permission, a full disk, or another process changed the files.',
        fix: [
            { description: 'Check that the project directory is writable and nothing else is editing the manifest' },
            { description: 'Recover any leftover transaction files', command: 'erden install' },
            { description: 'Run the dependency command again', command: 'erden add <identifier>@<range>' },
        ],
    },
    PROJECT_DEPENDENCIES_DUPLICATE_CANONICAL: {
        family: 'dependencies',
        cause: 'The package is already a dependency under another key (for example by canonical IRI and now by alias).',
        fix: [
            { description: 'Remove the existing key', command: 'erden remove <existing-identifier>' },
            { description: 'Add again', command: 'erden add <identifier>@<range>' },
        ],
    },
    PROJECT_DEPENDENCIES_INSTALL_FAILED: {
        family: 'dependencies',
        cause: 'Nothing needed changing in the manifest or lock, but installing the existing lock failed.',
        fix: [{ description: 'Run install to see the specific install error', command: 'erden install' }],
    },
    PROJECT_DEPENDENCIES_INVALID_INPUT: {
        family: 'dependencies',
        cause: 'The identifier or range could not be used: the identifier is not a scoped alias or an absolute ontology IRI, or the range is not a semantic-version range.',
        fix: [
            {
                description: 'Use a scoped alias or canonical IRI and a valid range',
                command: 'erden add @scope/name@^1.0.0',
            },
            {
                description:
                    'For update and remove, pass the identifier exactly as written in the manifest dependencies',
                command: 'erden update @scope/name',
            },
        ],
    },
    PROJECT_DEPENDENCIES_LOCK_REQUIRED: {
        family: 'dependencies',
        cause: 'remove and update need an erden.lock that matches the manifest, and it is missing, stale, or does not contain the dependency.',
        fix: [
            { description: 'Create or refresh the lock', command: 'erden install' },
            { description: 'Run the command again', command: 'erden update' },
        ],
    },
    PROJECT_DEPENDENCIES_NOT_FOUND: {
        family: 'dependencies',
        cause: 'The identifier is not a key in the manifest dependencies.',
        fix: [
            {
                description: 'Look up the exact key in the manifest dependencies section and pass it as written',
                command: 'erden remove <identifier>',
            },
        ],
    },
    PROJECT_DEPENDENCIES_REGISTRY_INTEGRITY: {
        family: 'dependencies',
        cause: 'The registry now reports a different archive for a version that erden.lock already pins, which a registry must never do.',
        fix: [
            {
                description:
                    'Do not delete the lock to get past this; check that the manifest registry field points at the registry you expect',
            },
            { description: 'Retry once in case of a transient answer', command: 'erden update' },
            { description: 'If it repeats, report the package and version to the registry operator' },
        ],
    },
    PROJECT_DEPENDENCIES_REGISTRY_REQUIRED: {
        family: 'dependencies',
        cause: 'The manifest has no registry field, so Erden does not know where to look for published dependencies.',
        fix: [
            {
                description:
                    'Add the registry origin to the manifest, for example "registry": "https://registry.erden.sh"',
            },
            { description: 'Run the command again', command: 'erden add <identifier>@<range>' },
        ],
    },
    PROJECT_DEPENDENCIES_REGISTRY_UNAVAILABLE: {
        family: 'dependencies',
        cause: 'This Erden build has no registry client wired in, so nothing can be resolved.',
        fix: [
            { description: 'Check the runtime', command: 'erden doctor' },
            { description: 'Reinstall the released Erden CLI and retry', command: 'erden add <identifier>@<range>' },
        ],
    },
    PROJECT_DEPENDENCIES_REPORT_INVALID: {
        family: 'dependencies',
        cause: 'The change may have been applied, but the result summary did not pass its own format check; a defect in Erden.',
        fix: [
            { description: 'See what state the project is in', command: 'erden check' },
            { description: 'Make sure dependencies are installed', command: 'erden install' },
        ],
    },
    PROJECT_DEPENDENCIES_RESOLUTION_FAILED: {
        family: 'dependencies',
        cause: 'No set of published versions satisfies the dependencies: the alias or version does not exist, ranges conflict, a release was published under another Erden toolchain, or the registry could not be reached or gave an unusable answer.',
        fix: [
            {
                description: 'If the message names an alias or IRI, correct the identifier or range',
                command: 'erden add <identifier>@<range>',
            },
            { description: 'Otherwise check the runtime first', command: 'erden doctor' },
            { description: 'Sign in again if the registry is private', command: 'erden login' },
            { description: 'Retry; if a range conflict is likely, loosen the range in the manifest dependencies' },
        ],
    },
    PROJECT_DEPENDENCIES_STATE_UNAVAILABLE: {
        family: 'dependencies',
        cause: 'The manifest or erden.lock could not be read and trusted (missing, invalid, wrong file mode, leftover files from an interrupted install), they changed during the command, or the bundled toolchain is unavailable.',
        fix: [
            { description: 'See the exact manifest or lock problem', command: 'erden check' },
            { description: 'Recover an interrupted install and refresh the lock', command: 'erden install' },
            { description: 'If the message mentions the toolchain, check the runtime', command: 'erden doctor' },
            { description: 'Run the dependency command again', command: 'erden add <identifier>@<range>' },
        ],
    },
    PROJECT_DEPENDENCIES_UPDATE_FROZEN_CONFLICT: {
        family: 'dependencies',
        cause: 'Updating one dependency needs a newer version of a package that another dependency in the manifest also uses, and a targeted update may not change shared packages.',
        fix: [
            { description: 'Update the whole graph instead of one dependency', command: 'erden update' },
            {
                description: 'Or first update the dependency that shares the listed package',
                command: 'erden update <other-identifier>',
            },
        ],
    },
    PROJECT_PATH_INSTALL_UNAVAILABLE: {
        family: 'path',
        cause: 'The dependencies are not installed in .erden, the install is damaged, or another install is in progress.',
        fix: [
            { description: 'Install the locked dependencies', command: 'erden install' },
            { description: 'Retry', command: 'erden path <layer>' },
        ],
    },
    PROJECT_PATH_INVALID_INPUT: {
        family: 'path',
        cause: 'The layer identifier or the --config path is empty or malformed.',
        fix: [
            {
                description: 'Pass one dependency identifier exactly as written in the manifest dependencies',
                command: 'erden path @scope/name',
            },
        ],
    },
    PROJECT_PATH_LAYER_NOT_FOUND: {
        family: 'path',
        cause: 'The identifier is not one of the installed layers; it must match a dependency identifier recorded for the install, spelled exactly.',
        fix: [
            {
                description: 'Look up the dependency keys in the manifest dependencies section and pass one as written',
                command: 'erden path @scope/name',
            },
            {
                description: 'If the dependency is not in the manifest yet, add it',
                command: 'erden add <identifier>@<range>',
            },
        ],
    },
    PROJECT_PATH_LOCK_INVALID: {
        family: 'path',
        cause: 'erden.lock cannot be trusted (hand-edited, wrong mode, leftover files from an interrupted install) or the project changed while the path was being resolved.',
        fix: [
            { description: 'Recover and refresh the lock', command: 'erden install' },
            { description: 'If install fails on the lock, reset its mode', command: 'chmod 644 erden.lock' },
            { description: 'Retry', command: 'erden path <layer>' },
        ],
    },
    PROJECT_PATH_LOCK_REQUIRED: {
        family: 'path',
        cause: 'The project has no erden.lock.',
        fix: [
            { description: 'Create the lock and install dependencies', command: 'erden install' },
            { description: 'Retry', command: 'erden path <layer>' },
        ],
    },
    PROJECT_PATH_LOCK_STALE: {
        family: 'path',
        cause: 'erden.lock does not match the manifest or the current Erden toolchain.',
        fix: [
            { description: 'Refresh the lock and installation', command: 'erden install' },
            { description: 'Retry', command: 'erden path <layer>' },
        ],
    },
    PROJECT_PATH_MANIFEST_UNAVAILABLE: {
        family: 'path',
        cause: 'No usable manifest was found from the current directory (missing, invalid, ambiguous, wrong file mode, or a symlinked path).',
        fix: [
            {
                description:
                    'Read the diagnostic and "Caused by" lines under the error: they name the manifest problem; the check lists it too',
                command: 'erden check',
            },
            {
                description:
                    'If check reports only CHECK_MANIFEST_UNAVAILABLE, confirm the manifest exists and reset its mode',
                command: 'chmod 644 <manifest-file>',
            },
            {
                description: 'Run the command from the real project path, not through a symbolic link',
                command: 'cd "$(realpath .)"',
            },
            {
                description: 'Or point at the manifest directly',
                command: 'erden path <layer> --config <manifest-file>',
            },
        ],
    },
    PROJECT_PATH_STORE_FAILURE: {
        family: 'path',
        cause: 'The installed layer could not be read or verified for a reason other than a missing or busy install (I/O error, damaged .erden folder).',
        fix: [
            { description: 'Reinstall', command: 'erden install' },
            {
                description: 'If it repeats, remove the install and reinstall',
                command: 'rm -rf .erden && erden install',
            },
        ],
    },
    PROJECT_PATH_TOOLCHAIN_UNAVAILABLE: {
        family: 'path',
        cause: 'Erden could not find or verify its bundled reasoner and validator.',
        fix: [
            { description: 'See what is missing', command: 'erden doctor' },
            { description: 'Reinstall the Erden CLI, then retry', command: 'erden path <layer>' },
        ],
    },
    PUBLICATION_CANDIDATE_INVALID: {
        family: 'publication',
        cause: 'The registry refused the uploaded package before validation; the Reason line names which check refused it.',
        fix: [
            {
                description:
                    'Read the Reason line and follow the fix for that reason (see the publication-reason entries)',
                command: 'erden publication <attempt-id>',
            },
            { description: 'For most reasons: refresh the lockfile and publish again', command: 'erden install' },
            { description: 'Publish the same version again', command: 'erden publish <version>' },
        ],
    },
    PUBLICATION_CANDIDATE_OBJECT_INVALID: {
        family: 'publication',
        cause: 'Just before validation the stored package no longer matched what was captured (PUBLICATION_OBJECT_INVALID at preflight).',
        fix: [
            { description: 'Publish the same version again', command: 'erden publish <version>' },
            {
                description:
                    "If it fails the same way again, only the registry's operator can fix it; give them the attempt ID",
            },
        ],
    },
    PUBLICATION_CANDIDATE_VALIDATION_FAILED: {
        family: 'publication',
        cause: "The registry's own check refused the package before a verdict: a manifest, source or dependency error, statements outside the reasoning profile in refuse mode, or, on a registry that lints packages, a packaging lint error.",
        fix: [
            {
                description:
                    'Run the same check locally; it prints the code, file and line that the publication answer leaves out',
                command: 'erden check',
            },
            {
                description:
                    'If the local check passes, the registry found something this CLI cannot check (a newer rule, or a packaging lint error): upgrade the CLI and check again',
                command: 'curl -fsSL https://erden.sh/install | sh',
            },
            {
                description:
                    'After fixing the project, publish the same version again; a refused attempt does not use up the version',
                command: 'erden publish <version>',
            },
        ],
    },
    PUBLICATION_CONFLICT: {
        family: 'publication-api',
        cause: 'The request cannot be done in the current state: the version is already published, another attempt for the project is active, the account has 8 open uploads, the idempotency key is bound to a different request, the --create visibility differs from the existing project, a dependency is not eligible, or (on a report read) the refused upload has no report.',
        fix: [
            { description: 'If the version exists, publish the next version', command: 'erden publish <next-version>' },
            {
                description: 'If an earlier attempt is still running, wait for it',
                command: 'erden publication <attempt-id> --wait',
            },
            {
                description: 'If the project exists already, publish without --create',
                command: 'erden publish <version>',
            },
        ],
    },
    PUBLICATION_DEPENDENCY_INELIGIBLE: {
        family: 'publication',
        cause: "A locked dependency is not a release this project may depend on: it is not on this registry, its project is inactive, a public project depends on a non-public one, or a private project depends on another organization's private one.",
        fix: [
            { description: 'Resolve dependencies against this registry', command: 'erden install' },
            {
                description: 'Publish the dependency first, or make its visibility compatible, or remove it',
                command: 'erden remove <identifier>',
            },
            { description: 'Publish the same version again', command: 'erden publish <version>' },
        ],
    },
    PUBLICATION_INVALID_REQUEST: {
        family: 'publication-api',
        cause: 'The request is malformed: wrong method, headers, query string or body, both an Authorization header and a browser Origin, or upload input the registry rejects.',
        fix: [
            {
                description: 'Use the current CLI release, which builds these requests correctly',
                command: 'erden publish <version>',
            },
        ],
    },
    PUBLICATION_NOT_FOUND: {
        family: 'publication-api',
        cause: 'The project or attempt does not exist for this account: on publish, the project is not on the registry and --create was not passed, or the account lacks the publish or create-project role, or the alias and canonical IRI belong to different projects, or the account has no single personal organization to claim a new scope with; on a read, the attempt ID is unknown or belongs to someone else.',
        fix: [
            {
                description: 'For a project that is not on the registry yet, create it',
                command: 'erden publish <version> --create --visibility private --yes',
            },
            { description: 'For an existing project, ask an admin of the owning organization for the publish role' },
            {
                description: 'For a read, check the attempt ID and the registry',
                command: 'erden publication <attempt-id> --registry https://registry.erden.sh',
            },
        ],
    },
    PUBLICATION_POLICY_CHANGED: {
        family: 'publication',
        cause: "The project's settings or the publisher's rights do not match the request: --create named a visibility that differs from the existing project's, or the rights or project changed while the attempt was running.",
        fix: [
            {
                description: 'For a project that already exists, publish without --create',
                command: 'erden publish <version>',
            },
            {
                description:
                    'If rights changed, ask an organization admin to restore the publish role, then publish again',
            },
        ],
    },
    PUBLICATION_PREFLIGHT_DEFECT: {
        family: 'publication',
        cause: 'The registry hit an unexpected internal error while preparing the attempt for validation.',
        fix: [
            { description: 'Publish the same version again', command: 'erden publish <version>' },
            {
                description:
                    "If it fails the same way again, only the registry's operator can fix it; give them the attempt ID",
            },
        ],
    },
    PUBLICATION_PREFLIGHT_RETRY_EXHAUSTED: {
        family: 'publication',
        cause: "The registry's object storage or database failed three times while preparing the attempt for validation.",
        fix: [
            { description: 'Wait a few minutes and publish again', command: 'erden publish <version>' },
            {
                description:
                    "If it fails the same way again, only the registry's operator can fix it; give them the attempt ID",
            },
        ],
    },
    PUBLICATION_SEMANTIC_VALIDATION_FAILED: {
        family: 'publication',
        cause: 'The registry ran the full check and the ontology did not pass: a reasoner refusal or inconsistency, a core ontology finding, SHACL violations, a failing competency question or a citation finding.',
        fix: [
            { description: 'See which stage failed', command: 'erden publication <attempt-id> --report' },
            { description: 'Run the same check locally for the findings and their files', command: 'erden check' },
            { description: 'Fix the findings and publish again', command: 'erden publish <version>' },
        ],
    },
    PUBLICATION_TOO_LARGE: {
        family: 'publication-api',
        cause: "The declared archive size is over the registry's package limit (513 MiB compressed).",
        fix: [
            {
                description:
                    'Keep large or generated files out of the package with .erdenignore, or move data to its own layer, then publish again',
                command: 'erden publish <version>',
            },
        ],
    },
    PUBLICATION_UNAUTHORIZED: {
        family: 'publication-api',
        cause: 'No credential was sent, or the registry does not accept it (expired, revoked, or issued by another registry).',
        fix: [
            { description: 'Sign in to this registry', command: 'erden login' },
            { description: 'Run the command again' },
        ],
    },
    PUBLICATION_UNAVAILABLE: {
        family: 'publication-api',
        cause: 'The registry cannot serve the request right now: its database, object storage or sign-in check failed, staged uploads are not configured, or an unexpected error occurred.',
        fix: [
            { description: 'Wait a minute and run the command again' },
            {
                description: 'For an attempt that was accepted, check it instead of publishing again',
                command: 'erden publication <attempt-id> --wait',
            },
            {
                description:
                    "If it fails the same way again, only the registry's operator can fix it; give them the attempt ID",
            },
        ],
    },
    PUBLICATION_UPLOAD_ACTIVE_ATTEMPT: {
        family: 'publication',
        cause: "Another publication of the same project is still queued or validating, or this upload's idempotency key is already bound to a different request.",
        fix: [
            {
                description: 'Wait for the other attempt to finish',
                command: 'erden publication <other-attempt-id> --wait',
            },
            { description: 'Publish the same version again', command: 'erden publish <version>' },
        ],
    },
    PUBLICATION_UPLOAD_DIGEST_MISMATCH: {
        family: 'publication',
        cause: 'The bytes that reached object storage do not have the SHA-256 the CLI declared.',
        fix: [
            { description: 'Publish the same version again', command: 'erden publish <version>' },
            { description: 'If it repeats, check the network path for a proxy that alters uploads' },
        ],
    },
    PUBLICATION_UPLOAD_EXPIRED: {
        family: 'publication',
        cause: 'The upload was started but never finalized within 2 hours, so the registry dropped it.',
        fix: [{ description: 'Publish the same version again', command: 'erden publish <version>' }],
    },
    PUBLICATION_UPLOAD_IDENTITY_MISMATCH: {
        family: 'publication',
        cause: "The uploaded package's canonical IRI, alias or version differ from what the upload request declared.",
        fix: [
            {
                description: 'Make sure the manifest is not being edited while publishing, then publish again',
                command: 'erden publish <version>',
            },
        ],
    },
    PUBLICATION_UPLOAD_MISSING: {
        family: 'publication',
        cause: 'Finalize was called but no archive is in object storage for this upload.',
        fix: [
            { description: 'Publish the same version again', command: 'erden publish <version>' },
            { description: 'If it repeats, check the network path for a proxy that alters uploads' },
        ],
    },
    PUBLICATION_UPLOAD_RETRY_EXHAUSTED: {
        family: 'publication',
        cause: 'The registry failed more than 5 times to read and record the uploaded package, for reasons on its side.',
        fix: [
            { description: 'Wait a few minutes and publish again', command: 'erden publish <version>' },
            {
                description:
                    "If it fails the same way again, only the registry's operator can fix it; give them the attempt ID",
            },
        ],
    },
    PUBLICATION_UPLOAD_SIZE_MISMATCH: {
        family: 'publication',
        cause: 'The archive in object storage is not the size the CLI declared.',
        fix: [
            { description: 'Publish the same version again', command: 'erden publish <version>' },
            { description: 'If it repeats, check the network path for a proxy that alters uploads' },
        ],
    },
    PUBLICATION_UPLOAD_UNAUTHORIZED: {
        family: 'publication',
        cause: 'When the registry processed the upload, this account could not publish to the project: the project does not exist and --create was not passed, the account lacks the publish (or create-project) role in the owning organization, or the alias and IRI belong to different projects.',
        fix: [
            {
                description: 'For a new project, create it with the publish',
                command: 'erden publish <version> --create --visibility private --yes',
            },
            {
                description:
                    "Otherwise ask an admin of the organization that owns the alias's scope for the publish role, then publish again",
            },
        ],
    },
    PUBLICATION_VALIDATION_RESULT_INVALID: {
        family: 'publication',
        cause: 'The validation result for this package is too large for the registry to store (about 64 MiB), usually because of a very large number of findings.',
        fix: [
            {
                description:
                    'Run the check locally and reduce the findings (violations, warnings, unreasoned statements)',
                command: 'erden check',
            },
            { description: 'Publish the same version again', command: 'erden publish <version>' },
            {
                description:
                    "If it fails the same way again, only the registry's operator can fix it; give them the attempt ID",
            },
        ],
    },
    PUBLICATION_VALIDATION_RESULT_MISMATCH: {
        family: 'publication',
        cause: 'The validation result the worker returned does not describe the package that was uploaded.',
        fix: [
            { description: 'Publish the same version again', command: 'erden publish <version>' },
            {
                description:
                    "If it fails the same way again, only the registry's operator can fix it; give them the attempt ID",
            },
        ],
    },
    PUBLICATION_VALIDATION_RETRY_EXHAUSTED: {
        family: 'publication',
        cause: 'Validation was started 3 times and never finished: the worker crashed or was restarted, or the check stopped each time with an error at its reasoning or validation stage (for example the SHACL engine refusing the shapes, or a reasoner process failure).',
        fix: [
            {
                description:
                    "Run the same check locally; if it prints 'could not complete [reasoning/CHECK_...]' or '[validation/CHECK_SHACL_...]', fix that first",
                command: 'erden check',
            },
            {
                description: 'If the local check completes, wait a few minutes and publish again',
                command: 'erden publish <version>',
            },
            {
                description:
                    "If it fails the same way again, only the registry's operator can fix it; give them the attempt ID",
            },
        ],
    },
    PUBLICATION_VALIDATION_RUNNER_DEFECT: {
        family: 'publication',
        cause: "The registry's validation runner failed in a way it does not recognize, or the worker gave up on the attempt after repeated failures to finish it.",
        fix: [
            { description: 'Publish the same version again', command: 'erden publish <version>' },
            {
                description:
                    "If it fails the same way again, only the registry's operator can fix it; give them the attempt ID",
            },
        ],
    },
    PUBLICATION_VALIDATOR_DEFECT: {
        family: 'publication',
        cause: 'The validator failed without a check verdict: it threw an unexpected error, or the registry stopped it because it ran past the validation deadline or over the memory cap the operator set.',
        fix: [
            { description: 'Check how heavy the project is locally (time and size)', command: 'erden check' },
            {
                description:
                    'If the check is slow or large locally, split large data into a separate layer and publish again',
            },
            {
                description:
                    "If it fails the same way again, only the registry's operator can fix it; give them the attempt ID",
            },
        ],
    },
    PUBLICATION_VERSION_IMMUTABLE: {
        family: 'publication',
        cause: 'This version of the project is already published, and published versions cannot be replaced.',
        fix: [{ description: 'Publish under the next version', command: 'erden publish <next-version>' }],
    },
    REGISTRY_CONFLICT: {
        family: 'registry-api',
        cause: 'A release-list cursor is no longer valid or a paging limit was exceeded.',
        fix: [{ description: 'Run the command again so the listing starts from the first page' }],
    },
    REGISTRY_INVALID_REQUEST: {
        family: 'registry-api',
        cause: 'The read request is malformed: a bad path, query string or headers, or both an Authorization header and a browser Origin.',
        fix: [{ description: 'Check the alias or IRI and version for typos, and use the current CLI release' }],
    },
    REGISTRY_IS_WEBSITE: {
        family: 'cli',
        cause: 'The project manifest\'s "registry" field names https://erden.sh or https://www.erden.sh, which is the website and answers every API path with 404.',
        fix: [
            { description: 'Edit the project manifest and set "registry" to "https://registry.erden.sh"' },
            { description: 'Refresh the lockfile against the registry', command: 'erden install' },
        ],
    },
    REGISTRY_NOT_FOUND: {
        family: 'registry-api',
        cause: 'No such alias, project, version or archive on this registry, or it is private and this reader may not see it.',
        fix: [
            { description: 'Check the spelling of the identifier and the version' },
            {
                description: 'If the package is private, sign in with an account that can read it',
                command: 'erden login',
            },
            { description: 'Check that the project manifest\'s "registry" names the registry that holds the package' },
        ],
    },
    REGISTRY_UNAUTHORIZED: {
        family: 'registry-api',
        cause: 'A credential was sent and the registry does not accept it (expired, revoked, or from another registry).',
        fix: [{ description: 'Sign in again', command: 'erden login' }],
    },
    REGISTRY_UNAVAILABLE: {
        family: 'registry-api',
        cause: 'The registry cannot answer right now: its index or object storage failed, the sign-in check failed, or too many archive downloads are running at once.',
        fix: [
            { description: 'Wait a minute and run the command again' },
            {
                description: 'Install from the local store if the dependencies were fetched before',
                command: 'erden install --offline',
            },
        ],
    },
    RELEASE_QUERY_BUSY: {
        family: 'registry-api',
        cause: 'The registry is running as many queries as it allows at once.',
        fix: [
            {
                description: 'Wait a few seconds and run the query again',
                command: 'erden query <identifier>@<version> --file <path>',
            },
        ],
    },
    RELEASE_QUERY_DATASET_UNAVAILABLE: {
        family: 'registry-api',
        cause: 'This release has no queryable dataset: none was stored for it (dataset-missing), or it is larger than the query service loads, 200000 statements or 16 MiB (dataset-limit).',
        fix: [
            {
                description: 'Query a newer release of the same project, or download the package and query it locally',
                command: 'erden add <identifier>@<range>',
            },
            {
                description:
                    "For dataset-missing on a release that should have one, only the registry's operator can rebuild it",
            },
        ],
    },
    RELEASE_QUERY_INVALID_REQUEST: {
        family: 'registry-api',
        cause: 'The HTTP request is malformed: bad headers or Content-Length, a form body that is not exactly one query field, or both an Authorization header and a browser Origin.',
        fix: [
            {
                description: 'Use erden query, which builds the request correctly',
                command: 'erden query <identifier>@<version> --file <path>',
            },
        ],
    },
    RELEASE_QUERY_LIMIT_EXCEEDED: {
        family: 'registry-api',
        cause: 'The query is valid but over a limit: too complex to accept, or it ran out of time, memory, rows or result bytes while running.',
        fix: [
            {
                description:
                    'Make the query smaller: fewer triple patterns, OPTIONALs and UNION branches, a lower LIMIT, no large OFFSET',
            },
            {
                description: 'Fix the query text and run it again',
                command: 'erden query <identifier>@<version> --file <path>',
            },
        ],
    },
    RELEASE_QUERY_METHOD_NOT_ALLOWED: {
        family: 'registry-api',
        cause: 'The query endpoint was called with a method other than POST.',
        fix: [
            {
                description: 'Send the query with POST; erden query does',
                command: 'erden query <identifier>@<version> --file <path>',
            },
        ],
    },
    RELEASE_QUERY_NOT_ACCEPTABLE: {
        family: 'registry-api',
        cause: 'The Accept header asks for a result format the registry does not produce.',
        fix: [
            {
                description:
                    'Ask for application/sparql-results+json, application/json or application/vnd.erden.release-query+json; erden query does',
                command: 'erden query <identifier>@<version> --file <path>',
            },
        ],
    },
    RELEASE_QUERY_NOT_FOUND: {
        family: 'registry-api',
        cause: 'The alias, project or exact version is not on this registry, or it is private and this reader may not query it.',
        fix: [
            { description: 'Check the identifier and that the version is an exact published version' },
            { description: 'If the release is private, sign in', command: 'erden login' },
            {
                description: 'Name the registry that holds it',
                command: 'erden query <identifier>@<version> --file <path> --registry https://registry.erden.sh',
            },
        ],
    },
    RELEASE_QUERY_REJECTED: {
        family: 'registry-api',
        cause: 'The query is not in the read-only SPARQL subset the registry runs; the reason after the colon names the rule it broke.',
        fix: [
            {
                description:
                    'Rewrite the query to avoid what the reason names: only SELECT and ASK, no FROM, SERVICE, updates, subqueries, unbounded or negated property paths, REGEX, blank nodes, BASE or relative IRIs, and declare every prefix once',
            },
            {
                description: 'Fix the query text and run it again',
                command: 'erden query <identifier>@<version> --file <path>',
            },
        ],
    },
    RELEASE_QUERY_TOO_LARGE: {
        family: 'registry-api',
        cause: 'The query text is over 8192 bytes.',
        fix: [
            {
                description: 'Shorten the query (drop comments, split it into several queries) and run it again',
                command: 'erden query <identifier>@<version> --file <path>',
            },
        ],
    },
    RELEASE_QUERY_UNAUTHORIZED: {
        family: 'registry-api',
        cause: 'A credential was sent and the registry does not accept it.',
        fix: [{ description: 'Sign in again', command: 'erden login' }],
    },
    RELEASE_QUERY_UNAVAILABLE: {
        family: 'registry-api',
        cause: "The query service failed: its storage or sign-in check is unavailable, the release's query evidence failed its integrity check, or an unexpected error occurred.",
        fix: [
            {
                description: 'Wait a minute and run the query again',
                command: 'erden query <identifier>@<version> --file <path>',
            },
            {
                description:
                    "If it fails the same way again, only the registry's operator can fix it; give them the attempt ID",
            },
        ],
    },
    RELEASE_QUERY_UNSUPPORTED_MEDIA_TYPE: {
        family: 'registry-api',
        cause: "The request body's Content-Type is neither application/sparql-query nor a URL-encoded form.",
        fix: [
            {
                description: 'Send the query text as application/sparql-query; erden query does',
                command: 'erden query <identifier>@<version> --file <path>',
            },
        ],
    },
    REQUEST_INVALID: {
        family: 'login',
        cause: 'A device login, approval or revoke request was malformed: wrong headers, a body where none is allowed, a browser Origin on a CLI endpoint, or input the service rejects (DEVICE_LOGIN_INPUT_INVALID).',
        fix: [{ description: 'Install the current CLI release and sign in again', command: 'erden login' }],
    },
    STORE_MAINTENANCE_ENVIRONMENT_UNAVAILABLE: {
        family: 'store',
        cause: 'The store location cannot be worked out because HOME (or XDG_DATA_HOME, or LOCALAPPDATA on Windows) is unset or not an absolute path.',
        fix: [
            { description: 'Check the variables', command: 'echo "$HOME" "$XDG_DATA_HOME"' },
            { description: 'Set HOME to an absolute path and retry', command: 'erden store status' },
        ],
    },
    STORE_MAINTENANCE_INDEX_UNAVAILABLE: {
        family: 'store',
        cause: 'The store folder exists but its index of registered projects cannot be read or is inconsistent (damaged files, wrong permissions, history with a cycle).',
        fix: [
            { description: 'Find the store folder', command: 'erden store path' },
            { description: 'Check that you own it and can read it', command: 'ls -la "$(erden store path)"' },
            {
                description:
                    'If it cannot be read at all, move the store aside and reinstall each project (packages are downloaded again)',
                command: 'mv "$(erden store path)" "$(erden store path).broken" && erden install',
            },
        ],
    },
    STORE_MAINTENANCE_INVALID_INPUT: {
        family: 'store',
        cause: 'The prune options were malformed; the CLI always sends a valid value, so this points at a defect or an embedding caller.',
        fix: [{ description: 'Run the command as documented', command: 'erden store prune --dry-run' }],
    },
    STORE_MAINTENANCE_PROJECT_UNAVAILABLE: {
        family: 'store',
        cause: 'A project that once ran erden install could not be inspected (it changed during the scan, or is in an unexpected state), or the bundled toolchain is unavailable.',
        fix: [
            { description: 'Check the runtime', command: 'erden doctor' },
            {
                description: 'Make sure no install is running in another project, then retry',
                command: 'erden store status',
            },
        ],
    },
    STORE_MAINTENANCE_PRUNE_BLOCKED: {
        family: 'store',
        cause: 'Prune refuses to delete anything while the store has stale registrations, busy or corrupt objects, or an unfinished earlier prune.',
        fix: [
            { description: 'See what is stale, busy or corrupt', command: 'erden store status --json' },
            {
                description:
                    'Run install in each project the status lists as stale or with corrupt objects, so it re-registers and repairs',
                command: 'erden install',
            },
            { description: 'Wait for other Erden commands to finish, then prune again', command: 'erden store prune' },
        ],
    },
    STORE_PATH_ENVIRONMENT_UNAVAILABLE: {
        family: 'store',
        cause: 'The store location cannot be worked out because HOME (or XDG_DATA_HOME, or LOCALAPPDATA on Windows) is unset or not an absolute path.',
        fix: [
            { description: 'Check the variables', command: 'echo "$HOME" "$XDG_DATA_HOME"' },
            { description: 'Set HOME to an absolute path and retry', command: 'erden store path' },
        ],
    },
    TELEMETRY_NO_STATE: {
        family: 'telemetry',
        cause: 'Erden cannot keep the telemetry setting because it has no home directory to write it in (HOME, or LOCALAPPDATA on Windows, is unset).',
        fix: [
            {
                description: 'Set HOME to an absolute path and run the command again',
                command: 'erden telemetry status',
            },
            { description: 'Or turn telemetry off for one run without a setting: set ERDEN_TELEMETRY_DISABLED=1' },
        ],
    },
    TELEMETRY_STATE_FAILED: {
        family: 'telemetry',
        cause: 'Erden could not write the telemetry setting file, usually because its directory is read-only or the disk is full.',
        fix: [
            {
                description: 'Check that the Erden state directory is writable, then run the command again',
                command: 'erden telemetry status',
            },
            { description: 'Or turn telemetry off for one run without a setting: set ERDEN_TELEMETRY_DISABLED=1' },
        ],
    },
    UPGRADE_DIGEST_MISMATCH: {
        family: 'upgrade',
        cause: "A file downloaded for the upgrade does not match the SHA-256 the release's SHA256SUMS lists, so nothing was installed.",
        fix: [
            { description: 'Run the upgrade again; a one-off download problem clears', command: 'erden upgrade' },
            {
                description:
                    'If it repeats, install the release with the install script, which checks the same digests',
                command: 'curl -fsSL https://erden.sh/install | sh',
            },
        ],
    },
    UPGRADE_DOWNLOAD_FAILED: {
        family: 'upgrade',
        cause: 'The upgrade could not download a release file: the network failed, the file was larger than expected, or GitHub served it from a host Erden does not accept.',
        fix: [
            { description: 'Check the network connection and run the upgrade again', command: 'erden upgrade' },
            {
                description: 'Or install the release with the install script',
                command: 'curl -fsSL https://erden.sh/install | sh',
            },
        ],
    },
    UPGRADE_FAILED: {
        family: 'upgrade',
        cause: 'The upgrade stopped for a reason Erden did not expect; nothing is known to be half installed.',
        fix: [
            { description: 'Check which Erden is installed', command: 'erden --version' },
            { description: 'Run the upgrade again', command: 'erden upgrade' },
            {
                description: 'If it fails again, install the release with the install script',
                command: 'curl -fsSL https://erden.sh/install | sh',
            },
        ],
    },
    UPGRADE_INSTALL_FAILED: {
        family: 'upgrade',
        cause: "The release's install script ran and failed; its own output above says why.",
        fix: [
            {
                description: 'Fix what its output names (often a permission or a full disk) and run the upgrade again',
                command: 'erden upgrade',
            },
            { description: 'Or run the install script yourself', command: 'curl -fsSL https://erden.sh/install | sh' },
        ],
    },
    UPGRADE_MANAGED_INSTALL: {
        family: 'upgrade',
        cause: 'This Erden was installed with Homebrew or Scoop, which own its files, so erden upgrade does not replace them.',
        fix: [
            { description: 'Upgrade with Homebrew', command: 'brew upgrade erden' },
            { description: 'Or with Scoop', command: 'scoop update erden' },
        ],
    },
    UPGRADE_RELEASE_UNAVAILABLE: {
        family: 'upgrade',
        cause: 'Erden could not find the latest release on its channel: GitHub could not be reached or answered with something unexpected.',
        fix: [
            { description: 'Try again later', command: 'erden upgrade --check' },
            { description: 'Or install with the install script', command: 'curl -fsSL https://erden.sh/install | sh' },
        ],
    },
    UPGRADE_SOURCE_BUILD: {
        family: 'upgrade',
        cause: 'This Erden runs from a source checkout or a package built from one, so there is no installed release to replace.',
        fix: [
            {
                description: 'Update the checkout and build it again, or install a release',
                command: 'curl -fsSL https://erden.sh/install | sh',
            },
        ],
    },
    UPGRADE_UNKNOWN_INSTALL: {
        family: 'upgrade',
        cause: 'This Erden was not put in place by the Erden install script (it came from an archive or another tool), so erden upgrade cannot replace it.',
        fix: [
            {
                description: 'Install the new release with the install script, which then manages upgrades',
                command: 'curl -fsSL https://erden.sh/install | sh',
            },
            { description: 'On Windows use the PowerShell script', command: 'irm https://erden.sh/install.ps1 | iex' },
        ],
    },
    UPGRADE_UNSUPPORTED_PLATFORM: {
        family: 'upgrade',
        cause: 'Erden publishes no release for this operating system and processor, so erden upgrade has nothing to install.',
        fix: [
            { description: 'Read the supported platforms in the install instructions', command: 'erden --version' },
            { description: 'Check https://erden.sh/install for the list of platforms' },
        ],
    },
    'adapter-digest': {
        family: 'check',
        cause: 'The reasoner that answered is not the one this Erden release expects (the adapter-digest it reported differs), which points at a damaged or mixed installation.',
        fix: [
            { description: 'Check the runtime', command: 'erden doctor' },
            { description: 'Reinstall the Erden CLI, then check again', command: 'erden check' },
        ],
    },
    'alias-not-found': {
        family: 'resolution',
        cause: 'The registry has no published ontology under that alias: a typo, a package that was never published, the wrong registry, or a private package without sign-in.',
        fix: [
            { description: 'Check the spelling of the alias in the manifest dependencies and the registry field' },
            { description: 'Sign in if the package is private', command: 'erden login' },
            { description: 'Retry', command: 'erden install' },
        ],
    },
    'alias-retarget': {
        family: 'resolution',
        cause: 'An alias in the manifest now points at a different ontology than the one recorded in erden.lock.',
        fix: [
            { description: 'Confirm with the package owner that the alias moved' },
            {
                description: 'If the move is intended, delete the lock and resolve again',
                command: 'rm erden.lock && erden install',
            },
        ],
    },
    'archive-digest-mismatch': {
        family: 'publication-reason',
        cause: "The stored archive's SHA-256 or size differs from what the CLI declared.",
        fix: [{ description: 'Publish again', command: 'erden publish <version>' }],
    },
    'archive-entry-too-large': {
        family: 'publication-reason',
        cause: "One file in the package is over the package format's per-file size limit.",
        fix: [
            {
                description:
                    'Exclude or split the large file (add it to .erdenignore or move the data to its own layer)',
            },
            { description: 'Publish again', command: 'erden publish <version>' },
        ],
    },
    'archive-invalid': {
        family: 'publication-reason',
        cause: 'The uploaded bytes do not decode as an Erden package.',
        fix: [
            { description: 'Pack and publish again with the current CLI release', command: 'erden publish <version>' },
        ],
    },
    'archive-size-out-of-range': {
        family: 'publication-reason',
        cause: "The archive is zero bytes or over the registry's package size limit.",
        fix: [
            { description: 'Keep large or generated files out of the package with .erdenignore' },
            { description: 'Publish again', command: 'erden publish <version>' },
        ],
    },
    'borrowed-terms': {
        family: 'check',
        cause: 'The ontology uses a term from another namespace without declaring it.',
        fix: [
            {
                description:
                    'Add a declaration for each IRI listed as "[core] borrowed term lacks a declaration" in the ontology source, or add the package that defines it',
                command: 'erden add <identifier>@<range>',
            },
            { description: 'Run the check again', command: 'erden check' },
        ],
    },
    'bottom-data-property-known-divergence': {
        family: 'reasoner',
        cause: 'A statement uses owl:bottomDataProperty, for which the engine under the reasoner is known to miss an inconsistency, so the result is refused.',
        fix: [
            {
                description:
                    'Remove the statement about owl:bottomDataProperty that the diagnostic names; to say a property is never used, give it the domain owl:Nothing instead',
            },
            { description: 'Check again', command: 'erden check --offline' },
        ],
    },
    'bottom-object-property-known-divergence': {
        family: 'reasoner',
        cause: 'A statement uses owl:bottomObjectProperty, for which the engine under the reasoner is known to miss an inconsistency, so the result is refused.',
        fix: [
            {
                description:
                    'Remove the statement about owl:bottomObjectProperty that the diagnostic names; to say a property is never used, give it the domain owl:Nothing instead',
            },
            { description: 'Check again', command: 'erden check --offline' },
        ],
    },
    'bottom-property': {
        family: 'reasoner',
        cause: 'A statement uses owl:bottomObjectProperty or owl:bottomDataProperty, for which the engine under the reasoner is known to miss an inconsistency, so the result is refused.',
        fix: [
            {
                description:
                    'Remove the statement about the bottom property that the diagnostic names; to say a property is never used, give it the domain owl:Nothing instead',
            },
            { description: 'Check again', command: 'erden check --offline' },
        ],
    },
    'boundary-exhausted': {
        family: 'reasoner',
        cause: 'The ontology goes past what the reasoner decides completely: the engine under it reported a semantic boundary, or one individual has more than 4096 combinations of union-domain cases.',
        fix: [
            {
                description:
                    'For union-case-limit, reduce the properties with an owl:unionOf domain used on one individual, or replace a union domain with a named superclass',
            },
            {
                description:
                    'For purrdf-boundary, set "outsideProfile": "report" in the manifest so statements outside the profile are left out and listed, and see which statement is the cause',
            },
            { description: 'Check again', command: 'erden check --offline' },
        ],
    },
    'budget-exhausted': {
        family: 'reasoner',
        cause: 'The reasoner stopped at one of its limits: wall time, memory, input axioms, inferred statements, an internal step limit, or its worker process failed; the diagnostic code next to it says which.',
        fix: [
            {
                description:
                    'Find the diagnostic code in the Failures list (wall-time-budget, max-input-axioms, max-inferences, ...)',
                command: 'erden check --offline',
            },
            {
                description: 'For wall time, check again with a larger budget',
                command: 'ERDEN_REASONER_MAX_WALL_TIME_MS=120000 erden check --offline',
            },
            { description: "For a publication, the registry's limits apply and only its operator can raise them" },
        ],
    },
    'calculus-digest': {
        family: 'check',
        cause: 'The reasoner that answered is not the one this Erden release expects (the calculus-digest it reported differs), which points at a damaged or mixed installation.',
        fix: [
            { description: 'Check the runtime', command: 'erden doctor' },
            { description: 'Reinstall the Erden CLI, then check again', command: 'erden check' },
        ],
    },
    'candidate-input-invalid': {
        family: 'publication-reason',
        cause: "The upload request or the package's recorded identity was not acceptable to the registry.",
        fix: [
            { description: 'Pack and publish again with the current CLI release', command: 'erden publish <version>' },
        ],
    },
    'catalog-failure': {
        family: 'resolution',
        cause: 'The registry request failed: no network, DNS or TLS failure, timeout, HTTP error, or missing or expired sign-in.',
        fix: [
            { description: 'Check the runtime', command: 'erden doctor' },
            { description: 'Sign in again', command: 'erden login' },
            { description: 'Retry', command: 'erden install' },
        ],
    },
    'catalog-identity-mismatch': {
        family: 'resolution',
        cause: 'The registry now reports a different archive digest for a version already pinned in erden.lock.',
        fix: [
            {
                description:
                    'Do not delete the lock; verify the registry origin and report the package and version to the registry operator',
            },
        ],
    },
    'catalog-incoherent': {
        family: 'resolution',
        cause: 'The registry answered with data that breaks the protocol (invalid records, duplicate releases, broken pagination).',
        fix: [
            { description: 'Retry once', command: 'erden install' },
            {
                description:
                    'If it repeats, confirm the manifest registry field is a registry origin and report it to the registry operator',
            },
        ],
    },
    'citation-conformance': {
        family: 'check',
        cause: 'A citation points at a source file that is missing, unsafe, changed since the cited commit, or has ambiguous metadata.',
        fix: [
            {
                description:
                    'For each "[citations] <observation>: <status>" line, fix the cited path or commit, or commit the source file',
            },
            { description: 'Run the check again', command: 'erden check' },
        ],
    },
    'cli-too-old': {
        family: 'manifest',
        cause: 'The manifest declares, under requires.cli, a newer Erden CLI release than the one that is running, so this release cannot read it.',
        fix: [
            {
                description: 'Upgrade the Erden CLI to the newest release',
                command: 'curl -fsSL https://erden.sh/install | sh',
            },
            {
                description: 'Confirm the installed release is at least the one the message names',
                command: 'erden --version',
            },
            {
                description:
                    'If the manifest belongs to a dependency and you cannot upgrade, depend on an older release of it',
                command: 'erden add <identifier>@<older-range>',
            },
        ],
    },
    'competency-question-conformance': {
        family: 'check',
        cause: 'A competency question did not return its expected answer or its file is missing required metadata.',
        fix: [
            { description: 'Fix the question or the ontology for each "[competency-questions] <id>: <reason>" line' },
            { description: 'Run the check again', command: 'erden check' },
        ],
    },
    'cyclic-expression': {
        family: 'reasoner',
        cause: 'A class expression contains itself: a blank node of a restriction, intersection, union or list leads back to itself, and the engine under the reasoner gives no decided result for it.',
        fix: [
            {
                description:
                    'In the axiom the diagnostic names, break the loop: give the class a name (an IRI) and refer to it by name instead of nesting the blank node in itself',
            },
            { description: 'Check again', command: 'erden check --offline' },
        ],
    },
    'cyclic-expression-known-divergence': {
        family: 'reasoner',
        cause: 'A class expression contains itself: a blank node of a restriction, intersection, union or list leads back to itself, and the engine under the reasoner gives no decided result for it.',
        fix: [
            {
                description:
                    'In the axiom the diagnostic names, break the loop: give the class a name (an IRI) and refer to it by name instead of nesting the blank node in itself',
            },
            { description: 'Check again', command: 'erden check --offline' },
        ],
    },
    'dataset-build': {
        family: 'reasoner',
        cause: "The reasoner could not assemble the statements into the dataset its engine reads; the message is the engine's own error.",
        fix: [
            {
                description:
                    'Find the statement: the diagnostic names the axiom when it can; otherwise remove recently added statements until the check passes',
            },
            {
                description: 'Upgrade the Erden CLI: newer releases reason over more of OWL 2',
                command: 'curl -fsSL https://erden.sh/install | sh',
            },
            {
                description:
                    'If it repeats on the newest release, report it at https://github.com/erden-sh/erden/issues with the diagnostic line and the smallest ontology that shows it',
            },
        ],
    },
    'dependency-cycle': {
        family: 'resolution',
        cause: 'The selected packages depend on each other in a loop.',
        fix: [
            {
                description:
                    'Pick versions that do not form the loop by changing a range in the manifest, or ask the package owners to break the cycle',
            },
        ],
    },
    'dependency-projection-changed': {
        family: 'lock',
        cause: 'The dependencies section of the manifest was edited after erden.lock was written.',
        fix: [{ description: 'Re-lock and install', command: 'erden install' }],
    },
    'dependency-receipt-invalid': {
        family: 'publication-reason',
        cause: "A dependency's archive digest in erden.lock differs from the release the registry holds.",
        fix: [
            { description: 'Resolve the dependencies again', command: 'erden update' },
            { description: 'Publish again', command: 'erden publish <version>' },
        ],
    },
    'dependency-selector-empty': {
        family: 'check',
        cause: 'A source selector declared in an installed dependency manifest matches no file in that package; the file field is dependencies/<archive-sha256>/<selector>.',
        fix: [
            { description: 'Reinstall in case the installed copy is damaged', command: 'erden install' },
            {
                description: 'If it repeats, the published package is broken: move to another version',
                command: 'erden update <identifier>',
            },
        ],
    },
    'dependency-unavailable': {
        family: 'publication-reason',
        cause: 'A dependency in erden.lock is not published on this registry, or this account cannot read it.',
        fix: [
            { description: 'Resolve the dependencies from this registry while signed in', command: 'erden install' },
            { description: 'Publish the missing dependency first, or remove it', command: 'erden remove <identifier>' },
            { description: 'Publish again', command: 'erden publish <version>' },
        ],
    },
    'documentation-invalid': {
        family: 'publication-reason',
        cause: "The README in the package could not be rendered for the registry's release page.",
        fix: [
            { description: 'Simplify the README: plain Markdown in UTF-8, moderate size' },
            { description: 'Publish again', command: 'erden publish <version>' },
        ],
    },
    'duplicate-discovered-source': {
        family: 'check',
        cause: 'One file is selected twice for the same stage by the two selectors named in the message.',
        fix: [{ description: 'Edit the manifest sources section so only one selector covers the file' }],
    },
    'duplicate-key': {
        family: 'manifest',
        cause: 'The same key appears twice in one object of the manifest.',
        fix: [
            { description: 'Delete one of the two entries at the listed line' },
            { description: 'Run the check again', command: 'erden check' },
        ],
    },
    'envelope-too-large': {
        family: 'publication-reason',
        cause: "The package has too many files or too much metadata for the registry's capture record.",
        fix: [
            { description: 'Reduce the number of files in the package with .erdenignore' },
            { description: 'Publish again', command: 'erden publish <version>' },
        ],
    },
    'executable-digest': {
        family: 'check',
        cause: 'The reasoner that answered is not the one this Erden release expects (the executable-digest it reported differs), which points at a damaged or mixed installation.',
        fix: [
            { description: 'Check the runtime', command: 'erden doctor' },
            { description: 'Reinstall the Erden CLI, then check again', command: 'erden check' },
        ],
    },
    'existing-lock-mismatch': {
        family: 'resolution',
        cause: 'erden.lock was resolved against another registry than the manifest now names, or the lock no longer fits the manifest and toolchain during an update.',
        fix: [
            {
                description: 'Delete the lock and resolve against the registry in the manifest',
                command: 'rm erden.lock && erden install',
            },
        ],
    },
    'frozen-shared-conflict': {
        family: 'resolution',
        cause: 'A targeted update needs to change a package that another direct dependency also uses.',
        fix: [{ description: 'Update the whole graph', command: 'erden update' }],
    },
    'global-inconsistency': {
        family: 'check',
        cause: 'The reasoner proved the ontology contradicts itself.',
        fix: [
            {
                description:
                    'Read the "[reasoning/<code>] ..." lines for the statements involved (file:line:column) and remove the contradiction',
            },
            { description: 'Run the check again', command: 'erden check' },
        ],
    },
    'horn-axiom': {
        family: 'reasoner',
        cause: 'The reasoner could not read one of the normalized axioms into its rule engine; the message says which and why.',
        fix: [
            {
                description:
                    'Find the statement: the diagnostic names the axiom when it can; otherwise remove recently added statements until the check passes',
            },
            {
                description: 'Upgrade the Erden CLI: newer releases reason over more of OWL 2',
                command: 'curl -fsSL https://erden.sh/install | sh',
            },
            {
                description:
                    'If it repeats on the newest release, report it at https://github.com/erden-sh/erden/issues with the diagnostic line and the smallest ontology that shows it',
            },
        ],
    },
    'incomplete-certificate': {
        family: 'reasoner',
        cause: "The reasoner found that the ontology has no model, but Erden's proof checker cannot verify why, so the result is refused instead of reported as an unchecked inconsistency.",
        fix: [
            {
                description:
                    'Read the uncheckable-inconsistency lines: each names the subject, property, value, range and file position',
                command: 'erden check --offline',
            },
            {
                description:
                    'Write the value in the range\'s datatype, for example "2026-09-03T00:00:00"^^xsd:dateTime, or change the property\'s range',
            },
            { description: 'If both statements are in a dependency, its owner has to publish a fixed version' },
        ],
    },
    'inconsistency-unconfirmed': {
        family: 'reasoner',
        cause: 'The engine under the reasoner found an individual consistent although its union domains and disjoint classes rule every case out, so the two disagree and no result is certified.',
        fix: [
            {
                description:
                    "Look at individuals that use properties with an owl:unionOf domain where every member of the union is disjoint with one of the individual's classes: that is an inconsistency to fix in the data",
            },
            { description: 'Check again', command: 'erden check --offline' },
            {
                description:
                    'If it repeats on the newest release, report it at https://github.com/erden-sh/erden/issues with the diagnostic line and the smallest ontology that shows it',
            },
        ],
    },
    'individual-unnamed': {
        family: 'reasoner',
        cause: 'The reasoner derived a class for an individual that no statement declares or types, so it cannot cite a source for the conclusion; the message names the individual.',
        fix: [
            { description: 'Declare the individual the message names (an owl:NamedIndividual) or give it a type' },
            { description: 'Check again', command: 'erden check --offline' },
        ],
    },
    'input-digest': {
        family: 'check',
        cause: 'The reasoner that answered is not the one this Erden release expects (the input-digest it reported differs), which points at a damaged or mixed installation.',
        fix: [
            { description: 'Check the runtime', command: 'erden doctor' },
            { description: 'Reinstall the Erden CLI, then check again', command: 'erden check' },
        ],
    },
    'invalid-dependency-identifier': {
        family: 'manifest',
        cause: 'A key under dependencies is neither a scoped alias (@scope/name, lower case) nor an absolute ontology IRI.',
        fix: [
            { description: 'Rename the key at the listed line to @scope/name or the full canonical IRI' },
            { description: 'Run the check again', command: 'erden check' },
        ],
    },
    'invalid-resolver-input': {
        family: 'resolution',
        cause: 'The resolver was called with malformed input; from the CLI this is a defect, or an update target that is not an exact manifest dependency key.',
        fix: [
            {
                description: 'Pass the identifier exactly as written in the manifest',
                command: 'erden update <identifier>',
            },
        ],
    },
    'invalid-schema-version': {
        family: 'manifest',
        cause: 'schemaVersion is not an integer (for example the string "1").',
        fix: [
            { description: 'Set schemaVersion to the number 1, without quotes' },
            { description: 'Run the check again', command: 'erden check' },
        ],
    },
    'known-divergence': {
        family: 'reasoner',
        cause: 'The ontology has a statement for which the engine under the reasoner is known to give a wrong answer; the one case is owl:Thing declared equivalent to owl:Nothing.',
        fix: [
            {
                description:
                    'Remove the owl:equivalentClass statement between owl:Thing and owl:Nothing that the diagnostic names: it says nothing can exist, so the ontology has no model',
            },
            { description: 'Check again', command: 'erden check --offline' },
        ],
    },
    'lock-archive-dependencies-differ': {
        family: 'publication-reason',
        cause: 'The dependencies in the manifest and in erden.lock are not the same set.',
        fix: [
            { description: 'Bring erden.lock up to date with the manifest', command: 'erden install' },
            { description: 'Publish again', command: 'erden publish <version>' },
        ],
    },
    'lock-inconsistent': {
        family: 'publication-reason',
        cause: 'The manifest changed after erden.lock was written.',
        fix: [
            { description: 'Bring erden.lock up to date with the manifest', command: 'erden install' },
            { description: 'Publish again', command: 'erden publish <version>' },
        ],
    },
    'lock-invalid': {
        family: 'publication-reason',
        cause: 'The erden.lock in the archive does not decode.',
        fix: [
            { description: 'Rewrite the lockfile', command: 'erden install' },
            { description: 'Publish again', command: 'erden publish <version>' },
        ],
    },
    'lock-missing': {
        family: 'publication-reason',
        cause: 'The archive has no erden.lock.',
        fix: [
            { description: 'Write the lockfile', command: 'erden install' },
            { description: 'Publish again', command: 'erden publish <version>' },
        ],
    },
    'lock-registry-mismatch': {
        family: 'publication-reason',
        cause: 'The dependencies in erden.lock were resolved from another registry than the one being published to.',
        fix: [
            { description: 'Set "registry" in the manifest to the registry being published to' },
            { description: 'Resolve the dependencies again from that registry', command: 'erden install' },
            { description: 'Publish again', command: 'erden publish <version>' },
        ],
    },
    'lock-registry-missing': {
        family: 'publication-reason',
        cause: 'erden.lock lists dependencies but records no registry origin.',
        fix: [
            { description: 'Set "registry" in the manifest, for example "https://registry.erden.sh"' },
            { description: 'Bring erden.lock up to date with the manifest', command: 'erden install' },
            { description: 'Publish again', command: 'erden publish <version>' },
        ],
    },
    'lockfile-noncanonical': {
        family: 'lock',
        cause: 'erden.lock has the right content but not the exact bytes Erden writes (reformatted, re-ordered, different line endings or quoting), typically after a hand edit, a formatter, or a merge.',
        fix: [
            { description: 'Restore erden.lock from version control', command: 'git checkout -- erden.lock' },
            { description: 'Or delete it and resolve again', command: 'rm erden.lock && erden install' },
            { description: 'Keep formatters and line-ending conversion away from erden.lock' },
        ],
    },
    'lockfile-schema': {
        family: 'lock',
        cause: 'erden.lock parses as YAML but has missing, extra or wrongly typed fields.',
        fix: [
            { description: 'Restore erden.lock from version control', command: 'git checkout -- erden.lock' },
            { description: 'Or delete it and resolve again', command: 'rm erden.lock && erden install' },
        ],
    },
    'lockfile-syntax': {
        family: 'lock',
        cause: 'erden.lock is not one strict YAML document: it is not UTF-8, is too large, contains comments or merge keys, or was truncated.',
        fix: [
            { description: 'Restore erden.lock from version control', command: 'git checkout -- erden.lock' },
            { description: 'Or delete it and resolve again', command: 'rm erden.lock && erden install' },
        ],
    },
    'lockfile-truth': {
        family: 'lock',
        cause: 'erden.lock is well formed but inconsistent with itself: counts, ordering, digests or the package graph do not add up, usually after a hand edit or a bad merge.',
        fix: [
            { description: 'Restore erden.lock from version control', command: 'git checkout -- erden.lock' },
            { description: 'Or delete it and resolve again', command: 'rm erden.lock && erden install' },
        ],
    },
    'lockfile-version': {
        family: 'lock',
        cause: 'erden.lock uses a lockfile version this Erden release does not support, usually because a newer Erden wrote it.',
        fix: [
            { description: 'Check your Erden version and upgrade the CLI', command: 'erden --version' },
            {
                description: 'Or delete the lock and resolve again with this release',
                command: 'rm erden.lock && erden install',
            },
        ],
    },
    'malformed-normalized-axiom': {
        family: 'reasoner',
        cause: 'The reasoner was given a request it cannot read; the CLI builds the request, so this points at a CLI and a reasoner of different releases or a damaged installation. The message says what is wrong.',
        fix: [
            { description: 'Verify the bundled reasoner', command: 'erden doctor' },
            { description: 'Install the released CLI again', command: 'curl -fsSL https://erden.sh/install | sh' },
            { description: 'Check again', command: 'erden check --offline' },
            {
                description:
                    'If it repeats on the newest release, report it at https://github.com/erden-sh/erden/issues with the diagnostic line and the smallest ontology that shows it',
            },
        ],
    },
    'manifest-ambiguous': {
        family: 'publication-reason',
        cause: 'The archive holds more than one manifest file (for example erden.json and erden.toml) at its top level.',
        fix: [
            { description: 'Delete all but one manifest file from the project root' },
            { description: 'Publish again', command: 'erden publish <version>' },
        ],
    },
    'manifest-invalid': {
        family: 'publication-reason',
        cause: "The manifest in the archive does not pass the registry's manifest rules.",
        fix: [
            { description: 'Check the project locally', command: 'erden check' },
            { description: 'Fix the manifest field the check names' },
            { description: 'Publish again', command: 'erden publish <version>' },
        ],
    },
    'manifest-missing': {
        family: 'publication-reason',
        cause: 'The archive has no manifest file at its top level.',
        fix: [
            { description: 'Publish from the project root, where the manifest is', command: 'erden publish <version>' },
        ],
    },
    'manifest-registry-mismatch': {
        family: 'publication-reason',
        cause: 'The manifest\'s "registry" is not exactly this registry\'s public origin.',
        fix: [
            {
                description:
                    'Set "registry" in the manifest to this registry\'s origin, for example "https://registry.erden.sh"',
            },
            { description: 'Bring erden.lock up to date with the manifest', command: 'erden install' },
            { description: 'Publish again', command: 'erden publish <version>' },
        ],
    },
    'max-chain-steps': {
        family: 'reasoner',
        cause: 'Following the property chains (owl:propertyChainAxiom) over the data took more than 4000000 path steps, a fixed limit that no setting raises.',
        fix: [
            {
                description:
                    'Shorten or remove the chain axioms over the most connected properties, or move instance data that the chains walk into a separate layer',
            },
            { description: 'Check again', command: 'erden check --offline' },
            {
                description: 'Upgrade the Erden CLI: newer releases reason over more of OWL 2',
                command: 'curl -fsSL https://erden.sh/install | sh',
            },
        ],
    },
    'max-inferences': {
        family: 'reasoner',
        cause: 'Reasoning produced more inferred statements than the limit, 100000 by default.',
        fix: [
            {
                description: 'Check again with a higher limit (up to 1000000)',
                command: 'ERDEN_REASONER_MAX_INFERENCES=500000 erden check --offline',
            },
            { description: 'Move instance data into a separate layer' },
            { description: "For a publication, only the registry's operator can raise its limit" },
        ],
    },
    'max-input-axioms': {
        family: 'reasoner',
        cause: 'The ontology normalizes to more input axioms than the limit, 100000 by default.',
        fix: [
            {
                description: 'Check again with a higher limit (up to 1000000)',
                command: 'ERDEN_REASONER_MAX_INPUT_AXIOMS=500000 erden check --offline',
            },
            { description: 'Move instance data into a separate layer' },
            { description: "For a publication, only the registry's operator can raise its limit" },
        ],
    },
    'max-union-cases': {
        family: 'reasoner',
        cause: 'The properties with an owl:unionOf domain need more than 4096 cases in total, a fixed limit that no setting raises.',
        fix: [
            {
                description:
                    'Replace union domains with a named class that the union members are subclasses of, or use fewer such properties on the same individuals',
            },
            { description: 'Check again', command: 'erden check --offline' },
        ],
    },
    'memory-budget': {
        family: 'reasoner',
        cause: 'The reasoner reached its memory budget (ERDEN_REASONER_MAX_MEMORY_BYTES, 4 GiB unless set) before it finished, and stopped itself.',
        fix: [
            {
                description: 'If the computer has the memory, check again with a larger budget, here 8 GiB',
                command: 'ERDEN_REASONER_MAX_MEMORY_BYTES=8589934592 erden check',
            },
            {
                description:
                    'Reduce what is reasoned over at once: move instance data into a separate layer, or depend on fewer large ontologies',
            },
            { description: "For a publication, the registry's own budget applies and only its operator can raise it" },
        ],
    },
    'memory-budget-setting': {
        family: 'reasoner',
        cause: 'ERDEN_REASONER_MAX_MEMORY_BYTES is set to a value the reasoner does not accept: it must be a whole number of bytes from 16777216 (16 MiB) to 68719476736 (64 GiB). The CLI reports it as a usage error before the check starts.',
        fix: [
            {
                description: 'Set a valid number of bytes, here 8 GiB, or unset the variable to use 4 GiB',
                command: 'ERDEN_REASONER_MAX_MEMORY_BYTES=8589934592 erden check',
            },
        ],
    },
    'metadata-invalid': {
        family: 'publication-reason',
        cause: "The manifest's title or description is over the registry's length limit.",
        fix: [
            { description: 'Shorten "title" or "description" in the manifest' },
            { description: 'Publish again', command: 'erden publish <version>' },
        ],
    },
    'missing-provenance': {
        family: 'reasoner',
        cause: 'A statement reached the reasoner without the file it came from; the CLI always records it, so this points at a damaged installation or a CLI and reasoner of different releases.',
        fix: [
            { description: 'Verify the bundled reasoner', command: 'erden doctor' },
            { description: 'Install the released CLI again', command: 'curl -fsSL https://erden.sh/install | sh' },
            { description: 'Check again', command: 'erden check --offline' },
        ],
    },
    'missing-schema-version': {
        family: 'manifest',
        cause: 'The manifest has no schemaVersion field.',
        fix: [
            { description: 'Add schemaVersion with the number 1 at the top level of the manifest' },
            { description: 'Run the check again', command: 'erden check' },
        ],
    },
    'missing-version': {
        family: 'resolution',
        cause: 'The ontology exists in the registry but has no published version at all.',
        fix: [
            { description: 'Remove the dependency until a version is published', command: 'erden remove <identifier>' },
        ],
    },
    'named-graph': {
        family: 'reasoner',
        cause: 'A statement reached the reasoner in a named graph; it reasons over the default graph only.',
        fix: [
            {
                description:
                    'Move the statements the diagnostic names out of the named graph (in TriG or N-Quads, out of the GRAPH block) into the default graph, or into a Turtle file',
            },
            { description: 'Check again', command: 'erden check --offline' },
        ],
    },
    'non-regular-property-hierarchy': {
        family: 'reasoner',
        cause: 'The property chains depend on each other in a circle (one chain builds a property out of a property that another chain builds out of the first), which OWL 2 forbids because reasoning over it need not end.',
        fix: [
            {
                description:
                    'Remove or rewrite the owl:propertyChainAxiom the diagnostic names so that the properties built by chains can be put in an order, each built only from earlier ones',
            },
            { description: 'Check again', command: 'erden check --offline' },
        ],
    },
    'non-simple-property-in-cardinality': {
        family: 'reasoner',
        cause: 'A counting restriction (at most one, or a functional property) is placed on a property built from a transitive property or a property chain, which OWL 2 forbids.',
        fix: [
            {
                description:
                    'Remove the cardinality or functional declaration from that property, or make the property simple (not transitive, not the result of a chain)',
            },
            { description: 'Check again', command: 'erden check --offline' },
        ],
    },
    'object-storage-refused': {
        family: 'publication-reason',
        cause: "The registry's object storage would not store or return the archive.",
        fix: [
            { description: 'Publish again', command: 'erden publish <version>' },
            {
                description:
                    "If it fails the same way again, only the registry's operator can fix it; give them the attempt ID",
            },
        ],
    },
    'profile-digest': {
        family: 'check',
        cause: 'The reasoner that answered is not the one this Erden release expects (the profile-digest it reported differs), which points at a damaged or mixed installation.',
        fix: [
            { description: 'Check the runtime', command: 'erden doctor' },
            { description: 'Reinstall the Erden CLI, then check again', command: 'erden check' },
        ],
    },
    'profile-id': {
        family: 'check',
        cause: 'The reasoner that answered is not the one this Erden release expects (the profile-id it reported differs), which points at a damaged or mixed installation.',
        fix: [
            { description: 'Check the runtime', command: 'erden doctor' },
            { description: 'Reinstall the Erden CLI, then check again', command: 'erden check' },
        ],
    },
    'property-domain-range': {
        family: 'check',
        cause: 'A property the project owns has no rdfs:domain, no rdfs:range, or neither.',
        fix: [
            {
                description:
                    'Add the missing domain or range to each property listed as "[core] <property> is missing ..." in the ontology source',
            },
            { description: 'Run the check again', command: 'erden check' },
        ],
    },
    'protocol-version': {
        family: 'check',
        cause: 'The reasoner that answered is not the one this Erden release expects (the protocol-version it reported differs), which points at a damaged or mixed installation.',
        fix: [
            { description: 'Check the runtime', command: 'erden doctor' },
            { description: 'Reinstall the Erden CLI, then check again', command: 'erden check' },
        ],
    },
    'purrdf-boundary': {
        family: 'reasoner',
        cause: 'The engine under the reasoner reported that its answer for the phase the message names is not complete for some statements (a semantic boundary), so the result is refused.',
        fix: [
            {
                description:
                    'Set "outsideProfile": "report" in the manifest so statements outside the reasoning profile are left out and listed',
            },
            { description: 'Check again', command: 'erden check --offline' },
            {
                description: 'Upgrade the Erden CLI: newer releases reason over more of OWL 2',
                command: 'curl -fsSL https://erden.sh/install | sh',
            },
            {
                description:
                    'If it repeats on the newest release, report it at https://github.com/erden-sh/erden/issues with the diagnostic line and the smallest ontology that shows it',
            },
        ],
    },
    'purrdf-budget-exhausted': {
        family: 'reasoner',
        cause: 'The engine under the reasoner used up its fixed number of steps in the phase the message names; no setting raises this limit.',
        fix: [
            {
                description:
                    'Reduce what that phase works on: split instance data into a separate layer, or simplify deeply nested class expressions',
            },
            { description: 'Check again', command: 'erden check --offline' },
            {
                description: 'Upgrade the Erden CLI: newer releases reason over more of OWL 2',
                command: 'curl -fsSL https://erden.sh/install | sh',
            },
        ],
    },
    'purrdf-classify': {
        family: 'reasoner',
        cause: 'The engine under the reasoner failed while classifying the class hierarchy; the message is its own error.',
        fix: [
            {
                description:
                    'Find the statement: the diagnostic names the axiom when it can; otherwise remove recently added statements until the check passes',
            },
            {
                description: 'Upgrade the Erden CLI: newer releases reason over more of OWL 2',
                command: 'curl -fsSL https://erden.sh/install | sh',
            },
            {
                description:
                    'If it repeats on the newest release, report it at https://github.com/erden-sh/erden/issues with the diagnostic line and the smallest ontology that shows it',
            },
        ],
    },
    'purrdf-open': {
        family: 'reasoner',
        cause: 'The engine under the reasoner could not open the ontology it was given; the message is its own error.',
        fix: [
            {
                description:
                    'Find the statement: the diagnostic names the axiom when it can; otherwise remove recently added statements until the check passes',
            },
            {
                description: 'Upgrade the Erden CLI: newer releases reason over more of OWL 2',
                command: 'curl -fsSL https://erden.sh/install | sh',
            },
            {
                description:
                    'If it repeats on the newest release, report it at https://github.com/erden-sh/erden/issues with the diagnostic line and the smallest ontology that shows it',
            },
        ],
    },
    'purrdf-satisfiability': {
        family: 'reasoner',
        cause: 'The engine under the reasoner failed while deciding whether the classes of one individual can hold together; the message is its own error.',
        fix: [
            {
                description:
                    'Find the statement: the diagnostic names the axiom when it can; otherwise remove recently added statements until the check passes',
            },
            {
                description: 'Upgrade the Erden CLI: newer releases reason over more of OWL 2',
                command: 'curl -fsSL https://erden.sh/install | sh',
            },
            {
                description:
                    'If it repeats on the newest release, report it at https://github.com/erden-sh/erden/issues with the diagnostic line and the smallest ontology that shows it',
            },
        ],
    },
    'purrdf-unknown': {
        family: 'reasoner',
        cause: 'The engine under the reasoner answered Unknown when asked whether the ontology, or the classes of one individual, are consistent; the message names the question.',
        fix: [
            {
                description:
                    'Find the statement: the diagnostic names the axiom when it can; otherwise remove recently added statements until the check passes',
            },
            {
                description: 'Upgrade the Erden CLI: newer releases reason over more of OWL 2',
                command: 'curl -fsSL https://erden.sh/install | sh',
            },
            {
                description:
                    'If it repeats on the newest release, report it at https://github.com/erden-sh/erden/issues with the diagnostic line and the smallest ontology that shows it',
            },
        ],
    },
    'recursive-property-chain': {
        family: 'reasoner',
        cause: 'A property chain opens or closes with its own target beside a property that is not transitive (P o Q is a sub-property of P, and Q is not transitive); Erden cannot decide such a chain and refuses it at once.',
        fix: [
            {
                description:
                    'If the ontology means it, declare the other property of the chain transitive (owl:TransitiveProperty); the chain is then decided',
            },
            { description: 'Otherwise remove or rewrite the owl:propertyChainAxiom the diagnostic names' },
            { description: 'Check again', command: 'erden check' },
        ],
    },
    'registry-changed': {
        family: 'lock',
        cause: 'The registry field of the manifest differs from the registry recorded in erden.lock.',
        fix: [
            {
                description: 'If the registry change is intended, delete the lock and resolve against the new registry',
                command: 'rm erden.lock && erden install',
            },
            { description: 'Otherwise restore the registry field in the manifest' },
        ],
    },
    'registry-required': {
        family: 'resolution',
        cause: 'The manifest has dependencies but no registry field.',
        fix: [
            {
                description:
                    'Add the registry field to the manifest with your registry origin, for example https://registry.erden.sh',
            },
            { description: 'Retry', command: 'erden install' },
        ],
    },
    'report-contract-invalid': {
        family: 'check',
        cause: 'Internal check results did not fit the versioned report format; a defect in Erden.',
        fix: [{ description: 'Run the check again and report the failure if it repeats', command: 'erden check' }],
    },
    'requires-too-low': {
        family: 'manifest',
        cause: 'The manifest uses a field that older Erden releases do not know, without declaring the release that field needs.',
        fix: [
            {
                description:
                    'In the manifest, set requires.cli to the release the diagnostic names, for example "requires": { "cli": "0.4.0" }',
            },
            { description: 'Check again', command: 'erden check' },
        ],
    },
    'resolution-invariant': {
        family: 'resolution',
        cause: 'The resolver produced a result that breaks its own rules; a defect in Erden.',
        fix: [
            {
                description: 'Retry, and report it with the manifest dependencies if it repeats',
                command: 'erden install',
            },
        ],
    },
    'resolution-limit': {
        family: 'resolution',
        cause: 'The dependency graph or the registry metadata exceeds a fixed resolver bound (too many direct dependencies, constraints, release pages or bytes).',
        fix: [{ description: 'Reduce the number of direct dependencies or narrow version ranges in the manifest' }],
    },
    'root-alias-mismatch': {
        family: 'publication-reason',
        cause: 'The alias in the manifest was changed after erden.lock was written.',
        fix: [
            { description: 'Bring erden.lock up to date with the manifest', command: 'erden install' },
            { description: 'Publish again', command: 'erden publish <version>' },
        ],
    },
    'root-identity-changed': {
        family: 'lock',
        cause: 'The canonicalIri or alias of the project was changed in the manifest after erden.lock was written.',
        fix: [
            { description: 'Re-lock for the new identity', command: 'erden install' },
            { description: 'Commit the new lock', command: 'git add erden.lock' },
        ],
    },
    'root-iri-mismatch': {
        family: 'publication-reason',
        cause: 'The canonical IRI in the manifest was changed after erden.lock was written.',
        fix: [
            { description: 'Bring erden.lock up to date with the manifest', command: 'erden install' },
            { description: 'Publish again', command: 'erden publish <version>' },
        ],
    },
    'search-exhausted': {
        family: 'resolution',
        cause: 'The resolver gave up after its fixed number of search steps, registry calls, packages or edges.',
        fix: [
            { description: 'Narrow version ranges in the manifest so fewer candidates are tried' },
            { description: 'Retry', command: 'erden install' },
        ],
    },
    'self-dependency': {
        family: 'resolution',
        cause: 'The project depends on itself, or a dependency depends back on this project.',
        fix: [
            {
                description: 'Remove the dependency whose canonical IRI equals the project canonicalIri',
                command: 'erden remove <identifier>',
            },
        ],
    },
    'shacl-conformance': {
        family: 'shacl',
        cause: 'The shapes ran and the data has at least one SHACL violation.',
        fix: [
            {
                description: 'Read the SHACL findings: each names the focus node, the shape and the message',
                command: 'erden check --offline',
            },
            { description: 'Fix the data or the shape, then check again' },
        ],
    },
    'shacl-unsupported-construct': {
        family: 'shacl',
        cause: 'The shapes use SHACL the bundled engine cannot run (SHACL-JS, owl:imports in a shapes file, or sh:entailment), so the whole SHACL step is refused and no shape is checked.',
        fix: [
            {
                description:
                    'For SHACL-JS (kind js-constraint or constraint-component), rewrite the constraint in SHACL Core or SHACL-SPARQL',
            },
            {
                description:
                    'For kind owl-imports or entailment, delete the owl:imports or sh:entailment statement from the shapes file',
            },
            { description: 'Check again', command: 'erden check --offline' },
        ],
    },
    syntax: {
        family: 'manifest',
        cause: 'The manifest is not valid JSON, JSONC, YAML or TOML at the given position, is empty, or uses a non-string YAML key.',
        fix: [
            { description: 'Fix the syntax at the listed line and column of the manifest' },
            { description: 'Run the check again', command: 'erden check' },
        ],
    },
    'thing-nothing-empty-domain-known-divergence': {
        family: 'reasoner',
        cause: 'owl:Thing is declared equivalent to owl:Nothing, which says nothing can exist; the engine under the reasoner is known to call such an ontology satisfiable, so the result is refused.',
        fix: [
            {
                description:
                    'Remove the owl:equivalentClass statement between owl:Thing and owl:Nothing that the diagnostic names',
            },
            { description: 'Check again', command: 'erden check --offline' },
        ],
    },
    'tool-name': {
        family: 'check',
        cause: 'The reasoner that answered is not the one this Erden release expects (the tool-name it reported differs), which points at a damaged or mixed installation.',
        fix: [
            { description: 'Check the runtime', command: 'erden doctor' },
            { description: 'Reinstall the Erden CLI, then check again', command: 'erden check' },
        ],
    },
    'tool-version': {
        family: 'check',
        cause: 'The reasoner that answered is not the one this Erden release expects (the tool-version it reported differs), which points at a damaged or mixed installation.',
        fix: [
            { description: 'Check the runtime', command: 'erden doctor' },
            { description: 'Reinstall the Erden CLI, then check again', command: 'erden check' },
        ],
    },
    'toolchain-changed': {
        family: 'lock',
        cause: 'erden.lock was written by an Erden release with a different reasoner or validator than the one installed now.',
        fix: [
            { description: 'Re-lock with the current toolchain', command: 'erden install' },
            { description: 'Commit the new lock', command: 'git add erden.lock' },
        ],
    },
    'toolchain-incompatible': {
        family: 'resolution',
        cause: 'Every release of a dependency that fits the range was published under a different Erden reasoner or validator version than the one installed.',
        fix: [
            {
                description:
                    'If a release under the current toolchain exists, widen the range in the manifest to include it',
            },
            {
                description:
                    'Otherwise the dependency must be republished as a new version under the current toolchain',
            },
        ],
    },
    'toolchain-mismatch': {
        family: 'publication-reason',
        cause: 'erden.lock was written by a different CLI or reasoner version than the one that packed the archive.',
        fix: [
            { description: 'Bring erden.lock up to date with the manifest', command: 'erden install' },
            { description: 'Publish again', command: 'erden publish <version>' },
        ],
    },
    'uncheckable-inconsistency': {
        family: 'reasoner',
        cause: 'A value is outside the range of its data property (for example an xsd:string where the range is xsd:dateTime), or another inconsistency the proof checker cannot certify yet: an empty owl:Thing, two incomparable values of a functional data property, or an individual in two disjoint classes through subclasses, domains or ranges.',
        fix: [
            {
                description:
                    'Write the value in the range\'s datatype, for example "2026-09-03T00:00:00"^^xsd:dateTime, or change the range, at the file positions the line ends with',
            },
            { description: 'Check again', command: 'erden check --offline' },
        ],
    },
    'uncheckable-unsatisfiable-class': {
        family: 'reasoner',
        cause: "The engine under the reasoner found a class that can have no members, but Erden's proof checker cannot verify why, so the result is refused; the message names the class.",
        fix: [
            {
                description:
                    'Look for what makes the named class empty: it is a subclass of two disjoint classes, or of a restriction that cannot be met; fix or remove that statement',
            },
            { description: 'Check again', command: 'erden check --offline' },
            {
                description: 'Upgrade the Erden CLI: newer releases reason over more of OWL 2',
                command: 'curl -fsSL https://erden.sh/install | sh',
            },
        ],
    },
    'undeclared-annotation-property': {
        family: 'reasoner',
        cause: 'A property is used without a declaration, so it is read as an annotation property and left out of reasoning.',
        fix: [
            {
                description:
                    'Declare it in an ontology source, for example dct:title a owl:AnnotationProperty . (or as owl:ObjectProperty or owl:DatatypeProperty if it should carry logic)',
            },
        ],
    },
    'union-case-limit': {
        family: 'reasoner',
        cause: 'One individual uses properties whose rdfs:domain is an owl:unionOf, and the combinations of their cases number more than 4096.',
        fix: [
            {
                description:
                    'Use fewer properties with a union domain on that individual, or replace a union domain with a named class that the union members are subclasses of',
            },
            {
                description:
                    "Or state the individual's class directly (rdf:type), so its cases do not have to be worked out",
            },
            { description: 'Check again', command: 'erden check --offline' },
        ],
    },
    'union-domain-not-local': {
        family: 'reasoner',
        cause: 'An rdfs:domain with owl:unionOf has a case whose conclusion would reach another individual or class, which the reasoner cannot follow yet.',
        fix: [
            {
                description:
                    'Replace the union domain with a named class that both classes are subclasses of, or set "outsideProfile": "report" in the manifest so the statement is left out and listed',
            },
            { description: 'Check again', command: 'erden check --offline' },
        ],
    },
    'unknown-field': {
        family: 'manifest',
        cause: 'The manifest has a field this Erden release does not define: a misspelled field, or a field that a newer Erden release added.',
        fix: [
            {
                description:
                    'If the field is misspelled, correct or remove it in the manifest at the line the diagnostic names',
            },
            {
                description:
                    'If the field belongs to a newer Erden release (the advisory page lists the release that added each field), upgrade the CLI',
                command: 'curl -fsSL https://erden.sh/install | sh',
            },
            { description: 'Check again', command: 'erden check' },
        ],
    },
    'unknown-reserved-term': {
        family: 'reasoner',
        cause: 'The ontology uses, or is named by, an IRI in the rdf:, rdfs: or owl: namespace that is not a term the reasoner knows; the diagnostic names the IRI.',
        fix: [
            {
                description:
                    'Correct the IRI if it is a misspelling of an RDF, RDFS or OWL term (for example owl:subClassOf for rdfs:subClassOf)',
            },
            { description: 'Do not mint your own terms, or name your ontology, in the rdf:, rdfs: or owl: namespaces' },
            {
                description: 'Upgrade the Erden CLI: newer releases reason over more of OWL 2',
                command: 'curl -fsSL https://erden.sh/install | sh',
            },
            { description: 'Check again', command: 'erden check --offline' },
        ],
    },
    'unknown-result': {
        family: 'reasoner',
        cause: 'The engine under the reasoner could not open the ontology or answered Unknown to a question (consistency, classification or the satisfiability of a class); the diagnostic says which.',
        fix: [
            {
                description:
                    'Find the statement: the diagnostic names the axiom when it can; otherwise remove recently added statements until the check passes',
            },
            {
                description: 'Upgrade the Erden CLI: newer releases reason over more of OWL 2',
                command: 'curl -fsSL https://erden.sh/install | sh',
            },
            {
                description:
                    'If it repeats on the newest release, report it at https://github.com/erden-sh/erden/issues with the diagnostic line and the smallest ontology that shows it',
            },
        ],
    },
    'unsupported-construct': {
        family: 'reasoner',
        cause: 'The reasoner met a statement it does not reason over that the pre-check did not catch; the documented cases are a union domain whose conclusion reaches another individual (union-domain-not-local), a property chain that feeds itself (recursive-property-chain) and a counting restriction over a transitive or chained property (non-simple-property-in-cardinality).',
        fix: [
            {
                description: 'Read the diagnostic line under Failures for the axiom and file',
                command: 'erden check --offline',
            },
            {
                description:
                    'Change that statement, or set "outsideProfile": "report" in the manifest to reason over the rest',
            },
        ],
    },
    'unsupported-expression-context': {
        family: 'reasoner',
        cause: 'A class expression stands in a place where the reasoner does not accept that kind of expression, for example a restriction where only a named class is supported.',
        fix: [
            {
                description:
                    'In the axiom the diagnostic names, give the expression a name: declare a class equivalent to it and use that class instead',
            },
            {
                description:
                    'Or set "outsideProfile": "report" in the manifest so the statement is left out and listed',
            },
            { description: 'Check again', command: 'erden check --offline' },
        ],
    },
    'unsupported-field': {
        family: 'manifest',
        cause: '$schema is present in a YAML or TOML manifest, where it is not allowed.',
        fix: [
            { description: 'Remove the $schema entry, or convert the manifest to JSON or JSONC' },
            { description: 'Run the check again', command: 'erden check' },
        ],
    },
    'unsupported-import': {
        family: 'reasoner',
        cause: 'An owl:imports statement reached the reasoner unresolved; imports must be resolved to packages before reasoning.',
        fix: [
            {
                description: 'Declare the package that publishes the imported ontology as a dependency',
                command: 'erden add <identifier>@<range>',
            },
            { description: 'Install it', command: 'erden install' },
            { description: 'Check again', command: 'erden check' },
        ],
    },
    'unsupported-opaque-axiom': {
        family: 'reasoner',
        cause: 'A statement reached the reasoner in a form it does not reason over (an axiom kept as raw triples) that the pre-check did not catch.',
        fix: [
            {
                description:
                    'Rewrite or remove the statement the diagnostic names, or set "outsideProfile": "report" in the manifest so it is left out and listed',
            },
            { description: 'Check again', command: 'erden check --offline' },
            {
                description: 'Upgrade the Erden CLI: newer releases reason over more of OWL 2',
                command: 'curl -fsSL https://erden.sh/install | sh',
            },
        ],
    },
    'unsupported-schema-version': {
        family: 'manifest',
        cause: 'schemaVersion is an integer other than 1; the manifest was written for a newer Erden or by mistake.',
        fix: [
            { description: 'Check which Erden you run', command: 'erden --version' },
            {
                description:
                    'Set schemaVersion to 1, or upgrade the Erden CLI if the manifest really uses a newer format',
            },
        ],
    },
    validation: {
        family: 'manifest',
        cause: 'A field has the wrong type or a value the schema rejects (for example a missing required field, a bad IRI, or a bad version range).',
        fix: [
            { description: 'Fix the field at the listed line according to the message' },
            { description: 'Run the check again', command: 'erden check' },
        ],
    },
    'version-conflict': {
        family: 'resolution',
        cause: 'Two or more dependencies require versions of the same ontology that do not overlap.',
        fix: [
            { description: 'Loosen the range of one of the conflicting dependencies in the manifest' },
            { description: 'Or move the dependency that pins the old version forward', command: 'erden update' },
            { description: 'Retry', command: 'erden install' },
        ],
    },
    'version-missing': {
        family: 'publication-reason',
        cause: 'The archive carries no version.',
        fix: [
            { description: 'Pack with an explicit version by publishing with one', command: 'erden publish <version>' },
        ],
    },
    'vocabulary-invalid': {
        family: 'publication-reason',
        cause: "The registry could not build its term index from the package's ontology sources.",
        fix: [
            { description: 'Check the project locally', command: 'erden check' },
            { description: 'Publish again', command: 'erden publish <version>' },
            {
                description:
                    "If it fails the same way again, only the registry's operator can fix it; give them the attempt ID",
            },
        ],
    },
    'wall-time-budget': {
        family: 'reasoner',
        cause: 'Reasoning took longer than the wall-time budget, 30 seconds by default for a local check.',
        fix: [
            {
                description: 'Check again with more time, in milliseconds (1000 to 600000)',
                command: 'ERDEN_REASONER_MAX_WALL_TIME_MS=120000 erden check --offline',
            },
            { description: 'If ten minutes is not enough, move instance data out of the ontology into its own layer' },
            {
                description:
                    "For a publication, ask the registry's operator for its budget; it can be lower than the local one",
            },
        ],
    },
    'worker-output-invalid': {
        family: 'reasoner',
        cause: "The reasoner's worker process ended without a usable answer; in Erden 0.2.2 and older this is also what a worker killed for using too much memory looks like.",
        fix: [
            {
                description:
                    "Upgrade the Erden CLI: newer releases bound the reasoner's memory and end the property-chain rule that never ended",
                command: 'curl -fsSL https://erden.sh/install | sh',
            },
            { description: 'Verify the bundled reasoner', command: 'erden doctor' },
            { description: 'Check again', command: 'erden check' },
        ],
    },
    'worker-process-failed': {
        family: 'reasoner',
        cause: "The reasoner's worker process was ended from outside, usually by the operating system when the computer or container ran out of memory.",
        fix: [
            {
                description:
                    'Check again with more free memory, or with a smaller reasoner budget so the reasoner stops itself first',
                command: 'ERDEN_REASONER_MAX_MEMORY_BYTES=2147483648 erden check',
            },
            { description: 'Verify the bundled reasoner', command: 'erden doctor' },
        ],
    },
    'worker-stdout-limit': {
        family: 'reasoner',
        cause: "The reasoner's internal worker wrote more output than its supervisor accepts.",
        fix: [
            { description: 'Verify the bundled reasoner', command: 'erden doctor' },
            {
                description: 'Check again; if the machine was short of memory, free some first',
                command: 'erden check --offline',
            },
            { description: 'If it repeats, report the project to the Erden team' },
        ],
    },
});
