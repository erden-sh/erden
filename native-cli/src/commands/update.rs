//! `erden update [<identifier>]`: `updateCommand` in apps/cli/src/main.ts. Its usage errors are answered here; an
//! update itself asks the registry for newer releases, which needs the network (native-client is not wired yet), so it
//! is the Node.js CLI's.

use super::install::common::{json_config_arguments, usage};
use super::{Invocation, Outcome};

pub const NAMES: &[&str] = &["update"];

pub fn run(invocation: &Invocation) -> Outcome {
    let arguments = match json_config_arguments("update", invocation.rest) {
        Ok(arguments) => arguments,
        Err(message) => return usage(invocation.name, invocation.rest, &message),
    };
    match arguments.positional.as_slice() {
        [] => Outcome::HandOff,
        [identifier] if valid_target(identifier) => Outcome::HandOff,
        [_] => usage(
            invocation.name,
            invocation.rest,
            "update target must be one exact authored alias or canonical IRI",
        ),
        _ => usage(
            invocation.name,
            invocation.rest,
            "update accepts at most one exact authored dependency identifier",
        ),
    }
}

/// `isScopedAlias(identifier) || isCanonicalOntologyIri(identifier)`. Off the platforms native-store is built for,
/// every target counts as valid, so that the Node.js CLI decides.
#[cfg(unix)]
fn valid_target(identifier: &str) -> bool {
    use erden_store::contracts::identity::{is_canonical_ontology_iri, is_scoped_alias};
    is_scoped_alias(identifier) || is_canonical_ontology_iri(identifier)
}

#[cfg(not(unix))]
fn valid_target(_identifier: &str) -> bool {
    true
}
