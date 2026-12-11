export type LintProjectErrorCode = 'LINT_MANIFEST_INVALID' | 'LINT_SOURCE_UNREADABLE' | 'LINT_OPERATION_FAILED';

/** The lint could not be completed, so there is no report: the manifest or a source could not be read. */
export class LintProjectError extends Error {
    readonly code: LintProjectErrorCode;
    /** Bounded, path-free lines that say what was wrong, such as one manifest diagnostic each. */
    readonly details: ReadonlyArray<string>;
    override readonly cause!: unknown;

    constructor(code: LintProjectErrorCode, message: string, details: ReadonlyArray<string> = [], cause?: unknown) {
        super(message);
        this.name = 'LintProjectError';
        this.code = code;
        this.details = Object.freeze([...details]);
        Object.defineProperty(this, 'cause', {
            value: cause,
            enumerable: false,
            configurable: false,
            writable: false,
        });
    }
}
