use super::{AgentRuntimeAttention, ProgramStatusState, TerminalReplay, unix_ms_now};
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

    pub(crate) fn current_at(self, now: Instant) -> Option<ProcessLoadProjection> {
        (now < self.current_until).then_some(self.load)
    }
}

#[derive(Clone, Copy)]
pub(super) struct QuietWindow {
    pub(super) since: Instant,
    transcript: Option<u64>,
}

impl TerminalReplay {
    /// Keep the snapshot reading and the start of uninterrupted low CPU use.
    /// Missing samples and changes in tree membership break the evidence of a wait.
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
            .filter(|old| old.current_at(now).is_some());
        let load = observation.load;
        if observation.quiet_key.is_none()
            || load.process_count < 2
            || load.cpu_percent >= ProcessLoadObservation::IDLE_CPU_PERCENT
            || !self.quiet_turn(now)
            || self
                .agent_runtime_state()
                .is_none_or(|state| state.attention != AgentRuntimeAttention::None)
        {
            self.agent_progress.quiet = None;
            return;
        }
        let transcript = self.drawn_transcript();
        if previous.is_none_or(|old| {
            old.quiet_key != observation.quiet_key || old.load.process_count != load.process_count
        }) || self
            .agent_progress
            .quiet
            .is_none_or(|window| window.transcript != transcript)
        {
            self.agent_progress.quiet = Some(QuietWindow {
                since: now,
                transcript,
            });
        }
    }

    pub(super) fn quiet_turn(&self, now: Instant) -> bool {
        self.agent_runtime_state.as_ref().is_some_and(|state| {
            state.attention == AgentRuntimeAttention::None && !state.background_work
        }) && self.compacting_since().is_none()
            && (self.foreground_turn_active()
                || (!self.interrupt_requested
                    && self.program_status.turn_state() == Some(ProgramStatusState::Working)
                    && self.controller_rest(now).is_some()))
    }

    /// Count only the overlap of a foreground turn, current low CPU readings
    /// and silence. Neither a process count nor a quiet terminal identifies
    /// a command or gives permission to interrupt it.
    pub(super) fn quiet_since(&self, now: Instant) -> Option<u64> {
        let window = self.agent_progress.quiet?;
        self.process_load?.current_at(now)?;
        if !self.quiet_turn(now) {
            return None;
        }
        let mut since = window.since;
        if window.transcript.is_none()
            && let Some(output) = self.last_output_at
        {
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
            quiet_key: std::num::NonZeroU64::new(1),
            current_until: now + Duration::from_secs(1),
        };
        assert_eq!(observation.current_at(now), Some(observation.load));
        assert_eq!(observation.current_at(now + Duration::from_secs(1)), None);
    }
}
