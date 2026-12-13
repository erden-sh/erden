//! The boundary between deciding and committing. A command that may still hand the Node.js CLI the run decides first,
//! reading only; the APIs that write, chmod, rename or delete (a store, a project, its lock or its install) take a
//! [`Committed`], which says the caller has decided to answer. native-cli constructs it in one place
//! (`commands::install::common::commit`), and its clippy.toml forbids [`Committed::after_decision`] anywhere else.

/// Proof that the caller has decided: nothing after this point hands the run off.
#[derive(Debug)]
pub struct Committed {
    _sealed: (),
}

impl Committed {
    /// The caller has made every decision that could hand the run off, and will now write.
    pub const fn after_decision() -> Self {
        Self { _sealed: () }
    }
}
