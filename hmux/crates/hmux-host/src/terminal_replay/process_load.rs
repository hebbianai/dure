use super::{TerminalReplay, unix_ms_now};
use crate::local_protocol::ProcessLoadProjection;
use std::time::{Duration, Instant};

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
    /// Below this share of one CPU the Host can slow its inspections.
    pub const IDLE_CPU_PERCENT: u32 = 3;

    pub(crate) fn current_at(self, now: Instant) -> Option<ProcessLoadProjection> {
        (now < self.current_until).then_some(self.load)
    }
}

impl TerminalReplay {
    /// Keep the snapshot reading and the start of uninterrupted low CPU use.
    /// Missing samples and changes in tree size break the evidence of a wait.
    pub fn observe_process_load(&mut self, observation: ProcessLoadObservation) {
        self.observe_process_load_at(observation, Instant::now());
    }

    pub(super) fn observe_process_load_at(
        &mut self,
        observation: ProcessLoadObservation,
        now: Instant,
    ) {
        let previous = self
            .process_load
            .replace(observation)
            .and_then(|old| old.current_at(now));
        let load = observation.load;
        if load.process_count < 2 || load.cpu_percent >= ProcessLoadObservation::IDLE_CPU_PERCENT {
            self.low_cpu_since = None;
        } else if self.low_cpu_since.is_none()
            || previous.is_none_or(|old| old.process_count != load.process_count)
        {
            self.low_cpu_since = Some(now);
        }
    }

    /// Count only the overlap of a foreground turn, current low CPU readings
    /// and silence. Neither a process count nor a quiet terminal identifies
    /// a command or gives permission to interrupt it.
    pub(super) fn quiet_since(&self, now: Instant) -> Option<u64> {
        if !self.foreground_turn_active() || self.compacting_since().is_some() {
            return None;
        }
        self.process_load?.current_at(now)?;
        let mut since = self.low_cpu_since?.max(self.agent_runtime_changed_at?);
        if let Some(output) = self.last_output_at {
            since = since.max(output);
        }
        let elapsed = now.checked_duration_since(since)?;
        if elapsed < Duration::from_secs(3600) {
            return None;
        }
        self.agent_runtime_state()
            .and_then(|state| state.quiet_since_unix_ms)
            .or_else(|| unix_ms_now().checked_sub(u64::try_from(elapsed.as_millis()).ok()?))
    }
}

#[cfg(test)]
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
            current_until: now + Duration::from_secs(1),
        };
        assert_eq!(observation.current_at(now), Some(observation.load));
        assert_eq!(observation.current_at(now + Duration::from_secs(1)), None);
    }
}
