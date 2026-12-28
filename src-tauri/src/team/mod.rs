//! This app as a member device of team organizations (#1286): the keys it
//! holds for each organization, where they are kept, and what it records
//! about each one. The contract is D0, posted on #1286.
//!
//! What is signed, and when a signature is believed, is
//! `dure_team::identity`'s. This module keeps the keys and signs the inputs
//! that module builds, and asks the person at the system's prompt before a
//! management command is signed. The join and the commands build on it.

mod chained;
mod client;
mod command;
pub(crate) mod commands;
#[cfg(test)]
mod core_host;
mod held;
#[cfg(all(test, unix))]
mod e2e_tests;
pub(crate) mod hosting;
#[cfg(test)]
mod hostile_host_tests;
#[cfg(test)]
mod hostile_join_tests;
mod join;
mod join_record;
mod kept_log;
mod keys;
#[cfg(test)]
mod log_host;
mod management;
mod membership;
mod membership_changes;
mod messages;
mod moderation;
#[cfg(test)]
mod newer_host_tests;
mod pending;
mod presence;
mod reading;
mod record;
mod seal;
mod sign_again;
mod switch;
#[cfg(test)]
mod test_flows;
#[cfg(test)]
mod test_host;
mod watch;
mod went_back;

pub use client::{Answered, ClientError, DeviceClient};
pub use command::Attested;
pub use join_record::AnsweredJoin;
#[cfg(test)]
pub(crate) use keys::verify;
pub(crate) use keys::AppKey;
#[cfg(test)]
pub(crate) use keys::test_key;
pub use keys::{KeysError, OrganizationKeys};
pub(crate) use crate::keystore;
pub use crate::keystore::{Class, Keystore, KeystoreError};
pub use management::{Management, ModeratedMessage, NotManaged, SealedState};
pub use membership::{Person, Reading, Why};
pub use messages::{Checked, Shown, Target};
pub use presence::PresenceError;
pub use reading::{Change, ConversationsRead, EventsShown, MessagesRead, ShownEvent};
pub use record::{Host, Joined, Kept, Organizations, Progress, RecordError};
pub use watch::{WatchEnd, WatchNews, WatchStop, WatchedPage};

/// The time now, as the person's clock says it.
fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| {
            u64::try_from(since.as_millis()).unwrap_or(u64::MAX)
        })
}

/// A lock, also after a thread that held it panicked: what it guards is
/// kept whole by each writer.
fn lock<T>(mutex: &std::sync::Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}
