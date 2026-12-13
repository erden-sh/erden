//! The native gate as a library: `erden-gate` (src/main.rs) and the native CLI front (native-cli/) run the same
//! check in process.

mod axiom;
mod binstate;
pub mod canonical;
mod citations;
mod closure;
pub mod gate;
pub mod heap;
mod prov;
mod rdfxml;
mod shacl_support;
pub mod recovery;
#[rustfmt::skip]
mod recovery_catalog;
mod slice;
mod tier;
mod turtle;
