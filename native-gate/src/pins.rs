//! The pinned engine binaries of each target with the native check (scripts/lib/native-check-targets.mjs), as
//! reasoner/distribution/src/artifacts.js and shacl/distribution/src/artifacts.js pin them: the gate holds the engines
//! it is given to the pins of the target it is built for. These must equal the CLI's own; a CLI test
//! (packages/project/test/native-gate.test.ts) reads every block and compares it with the resolvers' pins.

/// linux-x64-gnu (linux:x64:glibc).
#[cfg(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu"))]
mod target {
    /// The engine package directory reasoner/ and shacl/ commit for this target.
    pub const ENGINE_DIRECTORY: &str = "linux-x64-gnu";
    /// The pinned binaries (`sha256:<hex>`) and their sizes.
    pub const REASONER_PIN: &str =
        "sha256:56f645ac0ae61e286bcd5f204c28ed75728b90e54ce25ad9bcc75318605677cb";
    pub const SHACL_PIN: &str =
        "sha256:844b8a8035c4ee280e41dd430a3a20c27f9cced6963a59831bef1ecbbe4db33b";
    pub const REASONER_BYTES: u64 = 2_070_624;
    pub const SHACL_BYTES: u64 = 11_754_488;
}

/// linux-arm64-gnu (linux:arm64:glibc).
#[cfg(all(target_os = "linux", target_arch = "aarch64", target_env = "gnu"))]
mod target {
    /// The engine package directory reasoner/ and shacl/ commit for this target.
    pub const ENGINE_DIRECTORY: &str = "linux-arm64-gnu";
    /// The pinned binaries (`sha256:<hex>`) and their sizes.
    pub const REASONER_PIN: &str =
        "sha256:c9a45de59a401f07413322eea36e0711e86dc3c29af6e19a54a3f4d788cbe2ab";
    pub const SHACL_PIN: &str =
        "sha256:2e39dedbf173f4cf45235fd0d93313a70c48421211d0e1284fd709ba98554ad0";
    pub const REASONER_BYTES: u64 = 1_774_272;
    pub const SHACL_BYTES: u64 = 9_639_384;
}

/// linux-x64-musl (linux:x64:musl).
#[cfg(all(target_os = "linux", target_arch = "x86_64", target_env = "musl"))]
mod target {
    /// The engine package directory reasoner/ and shacl/ commit for this target.
    pub const ENGINE_DIRECTORY: &str = "linux-x64-musl";
    /// The pinned binaries (`sha256:<hex>`) and their sizes.
    pub const REASONER_PIN: &str =
        "sha256:6f54babd996d43c3ca650952ae95ed43ba99f102e92106b48a7a44bcb2ca64d7";
    pub const SHACL_PIN: &str =
        "sha256:36ea6981e84ce2f83dd356723884988278ebf45e1cb9ec53dbd935663453a300";
    pub const REASONER_BYTES: u64 = 2_175_632;
    pub const SHACL_BYTES: u64 = 11_855_280;
}

/// linux-arm64-musl (linux:arm64:musl).
#[cfg(all(target_os = "linux", target_arch = "aarch64", target_env = "musl"))]
mod target {
    /// The engine package directory reasoner/ and shacl/ commit for this target.
    pub const ENGINE_DIRECTORY: &str = "linux-arm64-musl";
    /// The pinned binaries (`sha256:<hex>`) and their sizes.
    pub const REASONER_PIN: &str =
        "sha256:c7bb6c8f369fdf3f277f688a1ec4396d77aff34ea3877ff971eafa31a509e7a9";
    pub const SHACL_PIN: &str =
        "sha256:592dc6a3d8c5b08000159d773a1fccfe7e4756b96250115f1d5e3c05df792d6e";
    pub const REASONER_BYTES: u64 = 1_839_232;
    pub const SHACL_BYTES: u64 = 9_507_736;
}

/// darwin-arm64 (darwin:arm64).
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
mod target {
    /// The engine package directory reasoner/ and shacl/ commit for this target.
    pub const ENGINE_DIRECTORY: &str = "darwin-arm64";
    /// The pinned binaries (`sha256:<hex>`) and their sizes.
    pub const REASONER_PIN: &str =
        "sha256:0297fc40671940387c8dcc0239605407f77b974bd3c5ed67fba6da252d830392";
    pub const SHACL_PIN: &str =
        "sha256:9fee0ac3954afe1732a515a1d047024c62924fc7951efb66c9b7c7239c5bfd27";
    pub const REASONER_BYTES: u64 = 1_645_152;
    pub const SHACL_BYTES: u64 = 9_616_432;
}

#[cfg(not(any(
    all(target_os = "linux", target_arch = "x86_64", target_env = "gnu"),
    all(target_os = "linux", target_arch = "aarch64", target_env = "gnu"),
    all(target_os = "linux", target_arch = "x86_64", target_env = "musl"),
    all(target_os = "linux", target_arch = "aarch64", target_env = "musl"),
    all(target_os = "macos", target_arch = "aarch64")
)))]
compile_error!(
    "the native gate pins engines only for the targets with the native check (scripts/lib/native-check-targets.mjs)"
);

pub use target::*;
