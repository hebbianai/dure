//! Retention: how long a conversation's messages are kept, and what one
//! sweep removes.
//!
//! Retention is data on the organization, and one conversation may say
//! otherwise. What is removed is always the oldest part of a conversation,
//! whole: every message up to one sequence number, with what it carried.

use serde::{Deserialize, Serialize};

/// The shortest age a retention may remove messages at: one hour. Nothing
/// set by mistake removes what was just said.
pub const MIN_RETENTION_AGE_MS: i64 = 60 * 60 * 1_000;
/// The most messages one sweep removes from one conversation.
pub const MAX_PURGED_AT_ONCE: u64 = 500;
/// How long a file waits for a message to carry it before a sweep removes
/// it: one day.
pub const UNATTACHED_FOR_MS: i64 = 24 * 60 * 60 * 1_000;
/// The most such files one sweep removes from one conversation.
pub const MAX_FILES_DROPPED_AT_ONCE: usize = 100;

/// How long messages are kept. With neither an age nor a count, all of
/// them are: that is what a conversation says to keep everything where its
/// organization does not.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Retention {
    /// Messages older than this are removed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_age_ms: Option<i64>,
    /// Only this many of the newest messages are kept.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_count: Option<u64>,
    /// While set, nothing is removed, whatever the rest says. A document
    /// says whether it is: one that leaves it out is not read as lifting a
    /// hold.
    pub hold: bool,
}

/// Why a retention is not one that may be set.
pub fn check_retention(retention: &Retention) -> Result<(), &'static str> {
    if retention
        .max_age_ms
        .is_some_and(|age| age < MIN_RETENTION_AGE_MS)
    {
        return Err("age_too_short");
    }
    if retention.max_count == Some(0) {
        return Err("keeps_nothing");
    }
    Ok(())
}

/// Up to which sequence number one sweep removes a conversation's
/// messages, or `None` when it removes none.
///
/// - `purged_through`: up to where they were removed before.
/// - `last_seq`: the newest message.
/// - `aged_through`: up to where every message is older than the
///   retention's age, as the store finds it. Zero when no age is set.
///
/// A sweep removes at most [`MAX_PURGED_AT_ONCE`]: the next one goes on.
pub fn sweep(
    retention: &Retention,
    purged_through: u64,
    last_seq: u64,
    aged_through: u64,
) -> Option<u64> {
    if retention.hold {
        return None;
    }
    let over_count = retention
        .max_count
        .map_or(0, |keep| last_seq.saturating_sub(keep));
    let by_age = if retention.max_age_ms.is_some() {
        aged_through
    } else {
        0
    };
    // Never past the newest message, whatever a store answers.
    let through = over_count.max(by_age).min(last_seq);
    (through > purged_through).then(|| through.min(purged_through + MAX_PURGED_AT_ONCE))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keeps(max_age_ms: Option<i64>, max_count: Option<u64>) -> Retention {
        Retention {
            max_age_ms,
            max_count,
            hold: false,
        }
    }

    #[test]
    fn a_retention_removes_nothing_that_was_just_said() {
        assert_eq!(check_retention(&Retention::default()), Ok(()));
        assert_eq!(
            check_retention(&keeps(Some(MIN_RETENTION_AGE_MS), Some(1))),
            Ok(())
        );
        assert_eq!(
            check_retention(&keeps(Some(MIN_RETENTION_AGE_MS - 1), None)),
            Err("age_too_short")
        );
        assert_eq!(
            check_retention(&keeps(Some(-1), None)),
            Err("age_too_short")
        );
        assert_eq!(check_retention(&keeps(None, Some(0))), Err("keeps_nothing"));
        // A hold is always one that may be set.
        let held = Retention {
            hold: true,
            ..Retention::default()
        };
        assert_eq!(check_retention(&held), Ok(()));
    }

    #[test]
    fn a_sweep_removes_what_is_past_the_count_or_the_age() {
        let day = Some(24 * MIN_RETENTION_AGE_MS);
        // Nothing set keeps everything, whatever the store says of ages.
        assert_eq!(sweep(&Retention::default(), 0, 100, 60), None);
        // The newest ten of a hundred are kept.
        assert_eq!(sweep(&keeps(None, Some(10)), 0, 100, 0), Some(90));
        assert_eq!(sweep(&keeps(None, Some(100)), 0, 100, 0), None);
        assert_eq!(sweep(&keeps(None, Some(101)), 0, 100, 0), None);
        // What the store found older than the age goes, and only when an
        // age is set.
        assert_eq!(sweep(&keeps(day, None), 0, 100, 60), Some(60));
        assert_eq!(sweep(&keeps(None, Some(500)), 0, 100, 60), None);
        // Whichever removes more.
        assert_eq!(sweep(&keeps(day, Some(10)), 0, 100, 60), Some(90));
        assert_eq!(sweep(&keeps(day, Some(70)), 0, 100, 60), Some(60));
        // Never past the newest message.
        assert_eq!(sweep(&keeps(day, None), 0, 100, 250), Some(100));
    }

    #[test]
    fn a_sweep_goes_on_from_where_the_last_one_stopped_a_batch_at_a_time() {
        let ten = keeps(None, Some(10));
        // What was removed before is not removed again.
        assert_eq!(sweep(&ten, 90, 100, 0), None);
        assert_eq!(sweep(&ten, 95, 100, 0), None);
        assert_eq!(sweep(&ten, 40, 100, 0), Some(90));
        // At most a batch at once, and the next sweep goes on.
        let last = 3 * MAX_PURGED_AT_ONCE;
        let first = sweep(&ten, 0, last, 0);
        assert_eq!(first, Some(MAX_PURGED_AT_ONCE));
        let second = sweep(&ten, MAX_PURGED_AT_ONCE, last, 0);
        assert_eq!(second, Some(2 * MAX_PURGED_AT_ONCE));
        assert_eq!(
            sweep(&ten, 2 * MAX_PURGED_AT_ONCE, last, 0),
            Some(last - 10)
        );
        assert_eq!(sweep(&ten, last - 10, last, 0), None);
    }

    #[test]
    fn a_hold_stops_all_removal() {
        let held = Retention {
            max_age_ms: Some(MIN_RETENTION_AGE_MS),
            max_count: Some(1),
            hold: true,
        };
        assert_eq!(sweep(&held, 0, 100, 100), None);
        assert_eq!(
            sweep(
                &Retention {
                    hold: false,
                    ..held
                },
                0,
                100,
                100
            ),
            Some(100)
        );
    }
}
