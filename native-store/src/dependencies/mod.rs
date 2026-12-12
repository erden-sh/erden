//! packages/project/src/dependencies: the registry boundary (catalog, archive reader, fixture registry) and the
//! deterministic dependency resolver.

pub mod errors;
pub(crate) mod lock_api;
pub mod registry;
pub mod resolver;

pub use errors::*;
pub use registry::*;
pub use resolver::*;
