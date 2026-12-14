//! `erden add <identifier>@<range>`: `dependencyCommand` in apps/cli/src/main.ts. Its usage errors are answered here;
//! an add itself resolves the new dependency through the registry, which needs the network (native-client is not
//! wired yet), so it is the Node.js CLI's.

use super::install::common::{json_config_arguments, usage};
use super::{Invocation, Outcome};

pub const NAMES: &[&str] = &["add"];

pub fn run(invocation: &Invocation) -> Outcome {
    let arguments = match json_config_arguments("add", invocation.rest) {
        Ok(arguments) => arguments,
        Err(message) => return usage(invocation.name, invocation.rest, &message),
    };
    let [specification] = arguments.positional.as_slice() else {
        return usage(
            invocation.name,
            invocation.rest,
            "add requires exactly one dependency specification",
        );
    };
    if !valid_specification(specification) {
        return usage(
            invocation.name,
            invocation.rest,
            "add requires <identifier>@<range> with a valid authored identifier and semantic-version range",
        );
    }
    Outcome::HandOff
}

/// Whether `parseAddDependencySpec` accepts the specification. Off the platforms native-store is built for, every
/// specification counts as valid, so that the Node.js CLI decides.
#[cfg(unix)]
fn valid_specification(specification: &str) -> bool {
    erden_store::project_dependencies::parse_add_dependency_spec(specification).is_some()
}

#[cfg(not(unix))]
fn valid_specification(_specification: &str) -> bool {
    true
}
