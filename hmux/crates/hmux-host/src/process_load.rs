//! Process load shared by terminal Hosts and managed conversation drivers.
use crate::local_protocol::ProcessLoadProjection;
use std::time::{Duration, Instant};

/// One Host measurement of its provider's process tree. A reading is a fact
/// about a recent window, so it stops being reported once `current_until`
/// passes: a Host that can no longer sample reads as unknown, not as the last
/// load it saw.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ProcessLoadObservation {
    pub load: ProcessLoadProjection,
    /// Only equal, present keys can contribute to the same quiet hour.
    /// The sampler withholds this during deliberate CLI waits.
    pub quiet_key: Option<std::num::NonZeroU64>,
    pub current_until: Instant,
}

impl ProcessLoadObservation {
    /// Below this share of one CPU the Host can slow its inspections.
    pub const IDLE_CPU_PERCENT: u32 = 3;

    /// A foreground turn needs this much continuous silence on an idle tree.
    pub const QUIET_FOR: Duration = Duration::from_secs(3600);

    #[cfg(feature = "session-host")]
    pub(crate) fn current_at(self, now: Instant) -> Option<ProcessLoadProjection> {
        (now < self.current_until).then_some(self.load)
    }
}

/// Percent of one logical CPU, rounded to the nearest whole percent.
pub fn cpu_percent(used: Duration, window: Duration) -> u32 {
    let window = window.as_nanos().max(1);
    u32::try_from((used.as_nanos() * 100 + window / 2) / window).unwrap_or(u32::MAX)
}

#[cfg(all(test, feature = "session-host"))]
mod tests {
    use super::*;

    #[test]
    fn a_reading_is_reported_only_until_it_expires() {
        let now = Instant::now();
        let observation = ProcessLoadObservation {
            load: ProcessLoadProjection {
                cpu_percent: 150,
                process_count: 4,
                window_ms: 3_000,
            },
            quiet_key: std::num::NonZeroU64::new(1),
            current_until: now + Duration::from_secs(1),
        };
        assert_eq!(observation.current_at(now), Some(observation.load));
        assert_eq!(observation.current_at(now + Duration::from_secs(1)), None);
    }
}
