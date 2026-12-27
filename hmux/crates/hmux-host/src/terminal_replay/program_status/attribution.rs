//! Which program status records a starting agent may call its own.
//!
//! The Host often sees an agent start after the agent has reported. A
//! program probes and reports as it draws its first screen, while its
//! provider's first hook and process inspection come later (#901). The order
//! of records alone does not say which program wrote them, so a starting
//! agent keeps records only on one of these positive grounds. Otherwise it
//! keeps none, because an earlier command may have written them:
//! - The agent was launched directly as the terminal's provider. It is then
//!   the terminal's first and only program, and every record is its own.
//! - The managed launch ran a known agent through a shell. Its first screen
//!   may precede process inspection. Only the first start may keep what
//!   followed the last answered probe without a recent inspection.
//! - Process inspection recently found no agent, a program then probed
//!   (`OSC 7501;?`) and was answered, and the record came after that probe.
//!   A program reports only once it is answered, so these records are the
//!   last prober's. A prober that started after no agent ran is most likely
//!   the agent, though a quick `tool; agent` chain can still pass for it.

use crate::local_protocol::AgentProvider;
use std::time::Instant;

/// A position on the records' clock, which orders reports, answered probes
/// and no-agent findings.
pub(super) type Tick = u64;

#[derive(Default)]
pub(super) struct StartAttribution {
    origin: Origin,
    latest_probe: Option<Tick>,
}

#[derive(Clone, Copy, Default)]
enum Origin {
    #[default]
    Unknown,
    DirectLaunch,
    ManagedShell(AgentProvider),
    NoAgentSeen {
        at: Tick,
        current_until: Instant,
    },
}

/// The records a starting agent keeps.
#[derive(Debug, Eq, PartialEq)]
pub(super) enum StartingAgentKeeps {
    All,
    ReportedAfter(Tick),
    Nothing,
}

impl StartAttribution {
    pub(super) fn direct_launch(&mut self) {
        self.origin = Origin::DirectLaunch;
    }

    pub(super) fn managed_shell(&mut self, provider: AgentProvider) {
        self.origin = Origin::ManagedShell(provider);
    }

    /// A sample taken while the launch is still exec'ing its program
    /// cannot move the boundary past the program's first report.
    pub(super) fn no_agent_seen(&mut self, at: Tick, current_until: Instant) {
        if !matches!(self.origin, Origin::DirectLaunch | Origin::ManagedShell(_)) {
            self.origin = Origin::NoAgentSeen { at, current_until };
        }
    }

    pub(super) fn probe_answered(&mut self, at: Tick) {
        self.latest_probe = Some(at);
    }

    /// A finding that is no longer current, as when the process sampler
    /// stopped, grounds nothing.
    pub(super) fn starting_agent_keeps(
        &mut self,
        now: Instant,
        observed: Option<AgentProvider>,
    ) -> StartingAgentKeeps {
        match self.origin {
            Origin::DirectLaunch => StartingAgentKeeps::All,
            Origin::ManagedShell(expected) => {
                self.origin = Origin::Unknown;
                self.latest_probe
                    .take()
                    .filter(|_| observed.is_none_or(|agent| agent == expected))
                    .map_or(
                        StartingAgentKeeps::Nothing,
                        StartingAgentKeeps::ReportedAfter,
                    )
            }
            Origin::NoAgentSeen { at, current_until } if now <= current_until => {
                self.latest_probe.filter(|probe| *probe > at).map_or(
                    StartingAgentKeeps::Nothing,
                    StartingAgentKeeps::ReportedAfter,
                )
            }
            Origin::NoAgentSeen { .. } | Origin::Unknown => StartingAgentKeeps::Nothing,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn seen_until(now: Instant) -> Instant {
        now + Duration::from_secs(2)
    }

    #[test]
    fn nothing_grounds_a_claim_until_the_host_learns_how_the_terminal_started() {
        let mut attribution = StartAttribution::default();
        attribution.probe_answered(1);
        assert_eq!(
            attribution.starting_agent_keeps(Instant::now(), None),
            StartingAgentKeeps::Nothing
        );
    }

    #[test]
    fn a_direct_launch_keeps_everything_and_later_findings_do_not_move_it() {
        let now = Instant::now();
        let mut attribution = StartAttribution::default();
        attribution.no_agent_seen(1, seen_until(now));
        attribution.direct_launch();
        attribution.no_agent_seen(5, seen_until(now));
        assert_eq!(
            attribution.starting_agent_keeps(now + Duration::from_secs(60), None),
            StartingAgentKeeps::All
        );
    }

    #[test]
    fn a_managed_shell_needs_a_probe_and_cannot_speak_for_another_provider() {
        let now = Instant::now();
        let mut attribution = StartAttribution::default();
        attribution.managed_shell(AgentProvider::Antigravity);
        assert_eq!(
            attribution.starting_agent_keeps(now, Some(AgentProvider::Antigravity)),
            StartingAgentKeeps::Nothing
        );
        attribution.managed_shell(AgentProvider::Antigravity);
        attribution.probe_answered(1);
        assert_eq!(
            attribution.starting_agent_keeps(now, Some(AgentProvider::Pi)),
            StartingAgentKeeps::Nothing
        );
        attribution.probe_answered(2);
        assert_eq!(
            attribution.starting_agent_keeps(now, Some(AgentProvider::Antigravity)),
            StartingAgentKeeps::Nothing
        );
    }

    #[test]
    fn a_current_finding_keeps_what_follows_the_probe_answered_after_it() {
        let now = Instant::now();
        let mut attribution = StartAttribution::default();
        attribution.probe_answered(1);
        attribution.no_agent_seen(3, seen_until(now));
        assert_eq!(
            attribution.starting_agent_keeps(now, None),
            StartingAgentKeeps::Nothing,
            "the only probe came before no agent was seen"
        );
        attribution.probe_answered(4);
        attribution.probe_answered(6);
        assert_eq!(
            attribution.starting_agent_keeps(now, None),
            StartingAgentKeeps::ReportedAfter(6)
        );
        attribution.no_agent_seen(7, seen_until(now));
        assert_eq!(
            attribution.starting_agent_keeps(now, None),
            StartingAgentKeeps::Nothing
        );
    }

    #[test]
    fn a_finding_that_is_no_longer_current_grounds_nothing() {
        let now = Instant::now();
        let mut attribution = StartAttribution::default();
        attribution.no_agent_seen(1, seen_until(now));
        attribution.probe_answered(2);
        assert_eq!(
            attribution.starting_agent_keeps(seen_until(now), None),
            StartingAgentKeeps::ReportedAfter(2)
        );
        assert_eq!(
            attribution.starting_agent_keeps(seen_until(now) + Duration::from_millis(1), None),
            StartingAgentKeeps::Nothing
        );
    }
}
