/** A target whose native front runs the native check (native-check-targets.mjs). */
export interface NativeCheckTarget {
    readonly triple: string;
    /** The engine package directory reasoner/ and shacl/ commit for it, and its `qualifiedEngineRuntimeKey`. */
    readonly directory: string;
    /** The key the engine resolvers pin it under (artifacts.js). */
    readonly runtimeKey: string;
    /** Its Rust `cfg` predicate. */
    readonly cfg: string;
}

export const NATIVE_CHECK_TARGETS: ReadonlyArray<NativeCheckTarget>;
