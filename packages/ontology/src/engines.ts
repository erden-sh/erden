import { detectRuntime, resolveBundledReasonerArtifact } from '@erden/reasoner-distribution';
import { resolveBundledShaclEngine } from '@erden/shacl-distribution';

/**
 * The engine-package key of this runtime, as the distribution pins name it (`linux-x64-gnu`, `darwin-arm64`, ...), or
 * undefined when the C library is unknown.
 */
export function qualifiedEngineRuntimeKey(): string | undefined {
    const runtime = detectRuntime();
    if (runtime.platform !== 'linux') {
        return `${runtime.platform}-${runtime.arch}`;
    }
    const libc = runtime.libc === 'glibc' ? 'gnu' : runtime.libc === 'musl' ? 'musl' : undefined;
    return libc === undefined ? undefined : `${runtime.platform}-${runtime.arch}-${libc}`;
}

/**
 * The absolute paths of the qualified reasoner and erden-shacl for this runtime, resolved and verified against their
 * pins exactly as a check resolves them. Throws the resolvers' own errors when either is missing or altered.
 */
export function resolveQualifiedEnginePaths(): Readonly<{ reasoner: string; shacl: string }> {
    const reasoner = resolveBundledReasonerArtifact().path;
    const shacl = resolveBundledShaclEngine().path;
    return Object.freeze({ reasoner, shacl });
}
