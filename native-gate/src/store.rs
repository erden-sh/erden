//! In-memory provenance for one check. The disk path is unchanged when this is unset.
//!
//! The resident daemon installs a slot for the duration of `check_in`. Loads and saves then
//! hit that slot instead of reading or writing the provenance files. A missing slot is the
//! on-disk gate.

use std::cell::RefCell;

use serde_json::Value;

#[derive(Clone, Default)]
pub struct Mem {
    pub stamp: Option<Value>,
    pub prov: Option<Value>,
    /// True after this process built `prov`, or after one successful validation of a seed.
    pub prov_trusted: bool,
    pub trace: String,
}

thread_local! {
    static OVERLAY: RefCell<Option<Mem>> = RefCell::new(None);
}

pub fn active() -> bool {
    OVERLAY.with(|slot| slot.borrow().is_some())
}

pub fn begin(mem: Mem) {
    OVERLAY.with(|slot| *slot.borrow_mut() = Some(mem));
}

pub fn end() -> Mem {
    OVERLAY.with(|slot| slot.borrow_mut().take().unwrap_or_default())
}

pub fn stamp() -> Option<Value> {
    OVERLAY.with(|slot| slot.borrow().as_ref().and_then(|mem| mem.stamp.clone()))
}

pub fn set_stamp(value: Value) {
    OVERLAY.with(|slot| {
        if let Some(mem) = slot.borrow_mut().as_mut() {
            mem.stamp = Some(value);
        }
    });
}

pub fn prov() -> Option<Value> {
    OVERLAY.with(|slot| slot.borrow().as_ref().and_then(|mem| mem.prov.clone()))
}

pub fn has_prov() -> bool {
    OVERLAY.with(|slot| slot.borrow().as_ref().is_some_and(|mem| mem.prov.is_some()))
}

pub fn prov_trusted() -> bool {
    OVERLAY.with(|slot| {
        slot.borrow()
            .as_ref()
            .is_some_and(|mem| mem.prov_trusted && mem.prov.is_some())
    })
}

pub fn set_prov(value: Value, trusted: bool) {
    OVERLAY.with(|slot| {
        if let Some(mem) = slot.borrow_mut().as_mut() {
            mem.prov = Some(value);
            mem.prov_trusted = trusted;
        }
    });
}

pub fn set_prov_trusted(trusted: bool) {
    OVERLAY.with(|slot| {
        if let Some(mem) = slot.borrow_mut().as_mut() {
            mem.prov_trusted = trusted;
        }
    });
}

pub fn set_trace(line: &str) {
    OVERLAY.with(|slot| {
        if let Some(mem) = slot.borrow_mut().as_mut() {
            mem.trace = line.to_owned();
        }
    });
}
