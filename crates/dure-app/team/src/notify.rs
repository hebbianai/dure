//! What alerts a person: what they chose, and why a message would.
//!
//! A message alerts only the people it names, the other side of a direct
//! conversation and the people who follow its thread. Each of them decides
//! how much of that reaches them. Nobody is alerted by being in a channel.

use serde::{Deserialize, Serialize};

use crate::id::{PrincipalId, ResourceId};

/// The most people one person mutes.
pub const MAX_MUTED: usize = 100;
/// The most followers of a thread that one reply alerts.
pub const MAX_FOLLOWERS_ALERTED: usize = 50;
/// The most followers of a thread that one reply reads to find them.
/// Followers who are not alerted (they lost their place, or chose not to
/// be) do not use up the others' places, but how many are read is bounded
/// all the same.
pub const MAX_FOLLOWERS_READ: usize = 200;

/// How much of a conversation alerts someone.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Level {
    /// Everything that could: being named, a direct message, a reply in a
    /// thread they follow.
    #[default]
    All,
    /// Only being named.
    Mentions,
    None,
    /// A level a newer peer names that this build does not know. A host
    /// stores none it does not know, so nobody has chosen this one.
    #[serde(other)]
    Unknown,
}

/// What one person chose for one conversation, or for every conversation
/// they chose nothing else for. Nothing chosen is [`Level::All`], unmuted.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NotificationPref {
    pub level: Level,
    /// Nothing alerts them before this time, whatever the level. A
    /// document says whether there is one: left out, it would be read as
    /// lifting a mute.
    #[serde(deserialize_with = "crate::wire::stated")]
    pub muted_until_ms: Option<i64>,
}

/// Why a message would alert someone. The strongest reason is the one
/// kept: being named, then a direct message, then a followed thread.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AlertReason {
    Mention,
    Direct,
    Thread,
    /// A reason this build does not know.
    #[serde(other)]
    Unknown,
}

/// A message to bring to one person's attention. It names the message and
/// never what the message says: whoever sends the alert reads the message
/// as it is then, and only if the person may still read it.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Alert {
    pub principal: PrincipalId,
    pub conversation: ResourceId,
    pub seq: u64,
    pub why: AlertReason,
    pub at_ms: i64,
}

/// Whether a message alerts one person at `now_ms`, given why it would,
/// what they chose for its conversation, and whether they muted anyone it
/// comes from.
pub fn alerts(why: AlertReason, pref: &NotificationPref, muted_sender: bool, now_ms: i64) -> bool {
    if muted_sender || pref.muted_until_ms.is_some_and(|until| now_ms < until) {
        return false;
    }
    match pref.level {
        Level::All => true,
        // A level this build does not know was chosen by someone, so it
        // is not read as everything. Being named is the least any level
        // but none would alert by.
        Level::Mentions | Level::Unknown => why == AlertReason::Mention,
        Level::None => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_message_alerts_by_what_its_reader_chose() {
        let chose = |level| NotificationPref {
            level,
            muted_until_ms: None,
        };
        let every = [
            AlertReason::Mention,
            AlertReason::Direct,
            AlertReason::Thread,
            AlertReason::Unknown,
        ];
        for why in every {
            // Nothing chosen is everything.
            assert!(
                alerts(why, &NotificationPref::default(), false, 0),
                "{why:?}"
            );
            assert!(alerts(why, &chose(Level::All), false, 0), "{why:?}");
            // A level this build does not know alerts as being named does.
            assert_eq!(
                alerts(why, &chose(Level::Unknown), false, 0),
                alerts(why, &chose(Level::Mentions), false, 0),
                "{why:?}"
            );
            assert!(!alerts(why, &chose(Level::None), false, 0), "{why:?}");
            assert_eq!(
                alerts(why, &chose(Level::Mentions), false, 0),
                why == AlertReason::Mention,
                "{why:?}"
            );
            // Whoever muted where it comes from is not alerted, whatever
            // the level.
            assert!(!alerts(why, &chose(Level::All), true, 0), "{why:?}");
        }
    }

    #[test]
    fn a_muted_conversation_alerts_nobody_until_its_time_is_up() {
        let muted = NotificationPref {
            level: Level::All,
            muted_until_ms: Some(5_000),
        };
        assert!(!alerts(AlertReason::Mention, &muted, false, 0));
        assert!(!alerts(AlertReason::Mention, &muted, false, 4_999));
        assert!(alerts(AlertReason::Mention, &muted, false, 5_000));
        assert!(alerts(AlertReason::Direct, &muted, false, 5_001));
        // The level still holds once the mute has passed.
        let mentions_only = NotificationPref {
            level: Level::Mentions,
            ..muted
        };
        assert!(!alerts(AlertReason::Thread, &mentions_only, false, 5_000));
    }
}
