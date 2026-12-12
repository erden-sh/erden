//! The YAML manifest syntax (parsers.ts `yamlSyntax` over yaml 2.9.1).

use super::parsers::{ManifestTextError, ParsedSyntax};

pub fn yaml_syntax(_file_path: &str, _text: &[u16]) -> Result<ParsedSyntax, ManifestTextError> {
    unimplemented!("YAML manifests")
}
