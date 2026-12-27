//! What a phone's request needs to write anything.
//!
//! A phone types into terminals, answers approvals, sends prompts, saves files,
//! starts agents. Each of these is done by another side of the hub, and some take a
//! while: a server has to be reached, a picture copied, the desktop app asked. The
//! phone may be removed meanwhile.
//!
//! So whatever writes for a phone takes a [`PhonePermission`] and asks it right
//! before it writes, each time. Two places give one, and a side that writes is only
//! ever handed one:
//! - the phone list, as a phone's connection gets its place (`server.rs`). It ends
//!   when the phone is removed, when the phone connection is turned off, and once its
//!   request is done.
//! - the hub's question to the desktop app (`screen_link`). It holds in the app while
//!   the hub keeps the question open, which it does as long as its own holds.
//!
//! What only reads may finish for a phone that was removed. Its answer goes nowhere.
//! Whoever asks another side for something says which of the two it is ([`Asks`]).

use std::fmt;
use std::sync::Arc;

/// Lets a phone's request write, for as long as it [`holds`](Self::holds).
#[derive(Clone)]
pub struct PhonePermission(Arc<dyn Fn() -> bool + Send + Sync>);

/// What a question to another side does, and with which permission.
#[derive(Clone, Copy, Debug)]
pub enum Asks<'a> {
    /// It changes nothing, so it may finish for nobody.
    Reads,
    Writes(&'a PhonePermission),
}

impl Asks<'_> {
    /// To be asked right before it is handed over, and again before it takes effect.
    #[must_use]
    pub fn may_go_on(self) -> bool {
        match self {
            Self::Reads => true,
            Self::Writes(permission) => permission.holds(),
        }
    }

    /// The permission, for work that outlives the question. None: it only reads.
    #[must_use]
    pub fn permission(self) -> Option<PhonePermission> {
        match self {
            Self::Reads => None,
            Self::Writes(permission) => Some(permission.clone()),
        }
    }
}

/// The phone may not have it written any more. Nobody is there to read why.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ended;

/// What a refusal says then, where a side has to answer something.
pub const ENDED: &str = "This phone is no longer paired with the computer";

impl PhonePermission {
    /// For as long as `holds` says so. See the module for who may give one.
    pub(crate) fn given_while(holds: impl Fn() -> bool + Send + Sync + 'static) -> Self {
        Self(Arc::new(holds))
    }

    /// For tests of a side that writes.
    #[cfg(any(test, feature = "test-support"))]
    #[must_use]
    pub fn always() -> Self {
        Self::given_while(|| true)
    }

    /// For tests of a side that writes: for as long as `holds` says so.
    #[cfg(any(test, feature = "test-support"))]
    #[must_use]
    pub fn told_by(holds: impl Fn() -> bool + Send + Sync + 'static) -> Self {
        Self::given_while(holds)
    }

    #[must_use]
    pub fn holds(&self) -> bool {
        (self.0)()
    }

    /// To be asked right before a write.
    pub fn to_write(&self) -> Result<(), Ended> {
        self.holds().then_some(()).ok_or(Ended)
    }
}

impl fmt::Debug for PhonePermission {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("PhonePermission(..)")
    }
}

#[cfg(test)]
#[path = "permission_tests.rs"]
mod tests;
