// The targets whose native front runs the native check (native-cli/build.rs sets `native_check` on each, and
// native-gate/src/pins.rs pins each one's engines): every Unix release target, each with the engine package directory
// reasoner/ and shacl/ commit for it and the key the engine resolvers pin it under (artifacts.js).

export const NATIVE_CHECK_TARGETS = Object.freeze([
    {
        triple: 'x86_64-unknown-linux-gnu',
        directory: 'linux-x64-gnu',
        runtimeKey: 'linux:x64:glibc',
        cfg: 'all(target_os = "linux", target_arch = "x86_64", target_env = "gnu")',
    },
    {
        triple: 'aarch64-unknown-linux-gnu',
        directory: 'linux-arm64-gnu',
        runtimeKey: 'linux:arm64:glibc',
        cfg: 'all(target_os = "linux", target_arch = "aarch64", target_env = "gnu")',
    },
    {
        triple: 'x86_64-unknown-linux-musl',
        directory: 'linux-x64-musl',
        runtimeKey: 'linux:x64:musl',
        cfg: 'all(target_os = "linux", target_arch = "x86_64", target_env = "musl")',
    },
    {
        triple: 'aarch64-unknown-linux-musl',
        directory: 'linux-arm64-musl',
        runtimeKey: 'linux:arm64:musl',
        cfg: 'all(target_os = "linux", target_arch = "aarch64", target_env = "musl")',
    },
    {
        triple: 'aarch64-apple-darwin',
        directory: 'darwin-arm64',
        runtimeKey: 'darwin:arm64',
        cfg: 'all(target_os = "macos", target_arch = "aarch64")',
    },
]);
