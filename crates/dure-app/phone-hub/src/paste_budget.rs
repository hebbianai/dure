//! How much one paired phone may paste into this computer's terminals
//! (`StageSessionFileV2`, #1779).
//!
//! A pasted picture is a file a phone writes on this computer, with or
//! without its app window open, so each phone has a budget: at most
//! [`PASTES_A_MINUTE`] pastes in any minute, and at most [`BYTES_AN_HOUR`]
//! of pictures in any hour. A paste is counted when the hub takes it, before
//! its picture is read, by the length its header announces. One past either
//! bound is refused `rate_limited`, with nothing read into a file.
//!
//! One budget serves every link of this process's hub ([`shared`]): its
//! listener and its relay link take the same phones, as they share the
//! device list. It keeps the last hour of each phone that pasted, and forgets
//! a phone an hour after its last paste.

use std::collections::{HashMap, VecDeque};
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

/// The most pastes one phone makes in any minute.
pub(crate) const PASTES_A_MINUTE: usize = 6;

/// The most bytes of pictures one phone pastes in any hour: ten of the
/// largest, or a hundred screenshots of a megabyte.
pub(crate) const BYTES_AN_HOUR: u64 = 100 * 1024 * 1024;

const MINUTE: Duration = Duration::from_secs(60);
const HOUR: Duration = Duration::from_secs(60 * 60);

/// The pastes each phone made in the last hour, oldest first.
#[derive(Default)]
pub(crate) struct PasteBudget {
    taken: Mutex<HashMap<String, VecDeque<(Instant, u64)>>>,
}

/// Which bound a paste would pass.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Spent {
    Minute,
    Hour,
}

impl std::fmt::Display for Spent {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Minute => write!(
                formatter,
                "This phone can paste up to {PASTES_A_MINUTE} pictures a minute here. Try again in a minute"
            ),
            Self::Hour => write!(
                formatter,
                "This phone can paste up to {} MB of pictures an hour here. Try again later",
                BYTES_AN_HOUR / (1024 * 1024)
            ),
        }
    }
}

impl PasteBudget {
    /// Count a paste of `bytes` from `device` at `now`, or say which bound it
    /// would pass and count nothing.
    pub(crate) fn take(&self, device: &str, bytes: u64, now: Instant) -> Result<(), Spent> {
        let mut taken = self
            .taken
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let within = |at: Instant, span: Duration| now.saturating_duration_since(at) < span;
        taken.retain(|_, pastes| {
            pastes.retain(|(at, _)| within(*at, HOUR));
            !pastes.is_empty()
        });
        let pastes = taken.entry(device.to_string()).or_default();
        if pastes.iter().filter(|(at, _)| within(*at, MINUTE)).count() >= PASTES_A_MINUTE {
            return Err(Spent::Minute);
        }
        let hour: u64 = pastes.iter().map(|(_, bytes)| bytes).sum();
        if hour.saturating_add(bytes) > BYTES_AN_HOUR {
            return Err(Spent::Hour);
        }
        pastes.push_back((now, bytes));
        Ok(())
    }
}

/// The budget of this process's hub.
pub(crate) fn shared() -> &'static PasteBudget {
    static SHARED: LazyLock<PasteBudget> = LazyLock::new(PasteBudget::default);
    &SHARED
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHOT: u64 = 300 * 1024;

    #[test]
    fn a_phone_pastes_a_few_pictures_a_minute() {
        let budget = PasteBudget::default();
        let start = Instant::now();
        for second in 0..PASTES_A_MINUTE as u64 {
            let at = start + Duration::from_secs(second);
            assert_eq!(budget.take("phone-1", SHOT, at), Ok(()));
        }
        let soon = start + Duration::from_secs(30);
        assert_eq!(budget.take("phone-1", SHOT, soon), Err(Spent::Minute));
        // Another phone has its own budget.
        assert_eq!(budget.take("phone-2", SHOT, soon), Ok(()));
        // A minute after the first, one more goes.
        let later = start + MINUTE;
        assert_eq!(budget.take("phone-1", SHOT, later), Ok(()));
        assert_eq!(budget.take("phone-1", SHOT, later), Err(Spent::Minute));
    }

    #[test]
    fn a_phone_pastes_a_bounded_amount_an_hour() {
        let budget = PasteBudget::default();
        let start = Instant::now();
        let largest = 10 * 1024 * 1024;
        for minute in 0..BYTES_AN_HOUR / largest {
            let at = start + MINUTE * u32::try_from(minute).unwrap();
            assert_eq!(budget.take("phone-1", largest, at), Ok(()));
        }
        let at = start + Duration::from_secs(30 * 60);
        assert_eq!(budget.take("phone-1", 1, at), Err(Spent::Hour));
        // A refused paste counts nothing: an hour after the first, room again.
        assert_eq!(budget.take("phone-1", largest, start + HOUR), Ok(()));
    }

    #[test]
    fn a_phone_that_stopped_pasting_is_forgotten() {
        let budget = PasteBudget::default();
        let start = Instant::now();
        budget.take("phone-1", SHOT, start).unwrap();
        budget.take("phone-2", SHOT, start + HOUR).unwrap();
        let taken = budget.taken.lock().unwrap();
        assert_eq!(taken.keys().collect::<Vec<_>>(), ["phone-2"]);
    }
}
