export type PublicationErrorCode =
    | 'PUBLICATION_ACTIVE_ATTEMPT'
    | 'PUBLICATION_CANDIDATE_INVALID'
    | 'PUBLICATION_DEPENDENCY_INELIGIBLE'
    | 'PUBLICATION_IDEMPOTENCY_CONFLICT'
    | 'PUBLICATION_INPUT_INVALID'
    | 'PUBLICATION_LEASE_LOST'
    | 'PUBLICATION_NOT_FOUND'
    | 'PUBLICATION_OBJECT_INVALID'
    | 'PUBLICATION_OBJECT_TRANSIENT'
    | 'PUBLICATION_POLICY_CHANGED'
    | 'PUBLICATION_REPOSITORY_TRANSIENT'
    | 'PUBLICATION_STATE_CONFLICT'
    | 'PUBLICATION_VERSION_IMMUTABLE';

/**
 * Why capture refused a publication candidate, one stable code per check. A reason names the check that failed and
 * nothing else: never an object key, an internal path, a digest or a value from the package. Codes are only ever added;
 * a client that does not know one shows the code as it is.
 */
export const PUBLICATION_CANDIDATE_REASONS = Object.freeze({
    'candidate-input-invalid': 'The upload did not describe a package this registry can take.',
    'archive-size-out-of-range': 'The package archive is empty or larger than this registry accepts.',
    'object-storage-refused': 'Object storage refused the package archive or its capture record.',
    'archive-entry-too-large': 'A file in the package archive is larger than the package format allows.',
    'archive-invalid': 'The package archive is not a valid Erden package.',
    'archive-digest-mismatch': 'The package archive does not have the digest or size the upload declared.',
    'manifest-missing': 'The package has no Erden manifest at its root.',
    'manifest-ambiguous': 'The package has more than one Erden manifest at its root.',
    'lock-missing': 'The package has no erden.lock at its root.',
    'manifest-invalid': 'The Erden manifest in the package is invalid.',
    'metadata-invalid': "The manifest's title or description is longer than the registry allows.",
    'lock-invalid': 'The erden.lock in the package is invalid.',
    'lock-inconsistent': 'The erden.lock in the package does not match its manifest; run erden install and pack again.',
    'root-iri-mismatch': "The erden.lock's root ontology IRI differs from the package's canonical IRI.",
    'root-alias-mismatch': "The erden.lock's root alias differs from the manifest's alias.",
    'version-missing': 'The package has no version.',
    'lock-registry-mismatch': 'The erden.lock was resolved against a different registry.',
    'lock-registry-missing': 'The erden.lock has dependencies but names no registry.',
    'manifest-registry-mismatch': 'The manifest names a different registry.',
    'toolchain-mismatch': "The erden.lock's toolchain differs from the package's toolchain.",
    'lock-archive-dependencies-differ': "The erden.lock's direct dependencies differ from the package's dependencies.",
    'dependency-unavailable': 'A locked dependency is not a release this registry has or that you can read.',
    'dependency-receipt-invalid': "A locked dependency's stored release does not match the lock.",
    'documentation-invalid': "The package's README could not be prepared for the release page.",
    'vocabulary-invalid': "The package's vocabulary could not be indexed.",
    'envelope-too-large': "The package's file list and metadata are larger than the registry records.",
} satisfies Readonly<Record<string, string>>);

export type PublicationCandidateReason = keyof typeof PUBLICATION_CANDIDATE_REASONS;

export function isPublicationCandidateReason(input: unknown): input is PublicationCandidateReason {
    return typeof input === 'string' && Object.hasOwn(PUBLICATION_CANDIDATE_REASONS, input);
}

/** A sentence for people, for a reason a client knows; null for one it does not. */
export function publicationCandidateReasonMessage(reason: string): string | null {
    return isPublicationCandidateReason(reason) ? PUBLICATION_CANDIDATE_REASONS[reason] : null;
}

const publicationErrors = new WeakSet<object>();

const safeMessages: Readonly<Record<PublicationErrorCode, string>> = Object.freeze({
    PUBLICATION_ACTIVE_ATTEMPT: 'A publication attempt is already active',
    PUBLICATION_CANDIDATE_INVALID: 'The publication candidate is invalid',
    PUBLICATION_DEPENDENCY_INELIGIBLE: 'The publication dependency closure is not eligible',
    PUBLICATION_IDEMPOTENCY_CONFLICT: 'The publication idempotency key is already bound to a different intent',
    PUBLICATION_INPUT_INVALID: 'The publication input is invalid',
    PUBLICATION_LEASE_LOST: 'The publication validation lease is no longer current',
    PUBLICATION_NOT_FOUND: 'The publication resource was not found',
    PUBLICATION_OBJECT_INVALID: 'A publication object is invalid',
    PUBLICATION_OBJECT_TRANSIENT: 'Publication object storage is temporarily unavailable',
    PUBLICATION_POLICY_CHANGED: 'Publication authority or project policy changed',
    PUBLICATION_REPOSITORY_TRANSIENT: 'The publication repository is temporarily unavailable',
    PUBLICATION_STATE_CONFLICT: 'The publication state conflicts with this operation',
    PUBLICATION_VERSION_IMMUTABLE: 'The publication version already exists',
});

const safeCodes = new Set<PublicationErrorCode>(Object.keys(safeMessages) as PublicationErrorCode[]);

function ownSafeCode(input: unknown): PublicationErrorCode | null {
    try {
        if (input === null || typeof input !== 'object' || !publicationErrors.has(input)) {
            return null;
        }
        const descriptor = Object.getOwnPropertyDescriptor(input, 'code');
        return descriptor !== undefined &&
            'value' in descriptor &&
            typeof descriptor.value === 'string' &&
            safeCodes.has(descriptor.value as PublicationErrorCode)
            ? (descriptor.value as PublicationErrorCode)
            : null;
    } catch {
        return null;
    }
}

export class PublicationError extends Error {
    readonly code: PublicationErrorCode;
    /** Which check refused a candidate, when one did. */
    readonly reason: PublicationCandidateReason | null;

    constructor(code: PublicationErrorCode, message: string, reason: PublicationCandidateReason | null = null) {
        super(message);
        this.name = 'PublicationError';
        this.code = safeCodes.has(code) ? code : 'PUBLICATION_STATE_CONFLICT';
        this.reason = isPublicationCandidateReason(reason) ? reason : null;
        publicationErrors.add(this);
        Object.freeze(this);
    }
}

export function isPublicationError(value: unknown): value is PublicationError {
    return ownSafeCode(value) !== null;
}

export function normalizePublicationError(
    error: unknown,
    fallback: PublicationErrorCode = 'PUBLICATION_STATE_CONFLICT',
): PublicationError {
    const code = ownSafeCode(error) ?? (safeCodes.has(fallback) ? fallback : 'PUBLICATION_STATE_CONFLICT');
    return new PublicationError(code, safeMessages[code]);
}

export function redactPublicationError(error: unknown): PublicationError {
    return normalizePublicationError(error);
}

export function publicationInputInvalid(): PublicationError {
    return new PublicationError('PUBLICATION_INPUT_INVALID', 'The publication input is invalid');
}

export function publicationNotFound(): PublicationError {
    return new PublicationError('PUBLICATION_NOT_FOUND', 'The publication resource was not found');
}
