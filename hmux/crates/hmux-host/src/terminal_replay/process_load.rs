use crate::local_protocol::ProcessLoadProjection;
use std::time::Instant;

/// One Host measurement of its provider's process tree. A reading is a fact
/// about a recent window, so it stops being reported once `current_until`
/// passes: a Host that can no longer sample reads as unknown, not as the last
/// load it saw.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ProcessLoadObservation {
    pub load: ProcessLoadProjection,
    pub current_until: Instant,
}

impl ProcessLoadObservation {
    pub(crate) fn current_at(self, now: Instant) -> Option<ProcessLoadProjection> {
        (now < self.current_until).then_some(self.load)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn a_reading_is_reported_only_until_it_expires() {
        let now = Instant::now();
        let observation = ProcessLoadObservation {
            load: ProcessLoadProjection {
                cpu_percent: 150,
                process_count: 4,
                window_ms: 3_000,
            },
            current_until: now + Duration::from_secs(1),
        };
        assert_eq!(observation.current_at(now), Some(observation.load));
        assert_eq!(observation.current_at(now + Duration::from_secs(1)), None);
    }
}
