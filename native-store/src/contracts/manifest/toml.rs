//! The TOML manifest syntax (parsers.ts `tomlSyntax` over @iarna/toml 2.2.5).

use super::parsers::{ManifestTextError, ParsedSyntax};

pub fn toml_syntax(_file_path: &str, _text: &[u16]) -> Result<ParsedSyntax, ManifestTextError> {
    unimplemented!("TOML manifests")
}
