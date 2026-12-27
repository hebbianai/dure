//! Windows gives a process no limit on open files that the hub's links could
//! reach, so there is none to raise or to tell of.

/// A limit that is lower than what a hosting process needs. There is none.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
pub enum LowLimit {}

pub fn too_low() -> Option<LowLimit> {
    None
}

pub fn raise_at_startup() {}
