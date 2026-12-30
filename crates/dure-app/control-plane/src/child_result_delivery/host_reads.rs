//! What the Host pass reads of the terminal children that child-result
//! delivery keeps an exact inspection of.
//!
//! A terminal child's outcome lives in its Hmux Host. Delivery inspects that
//! Host exactly once and keeps the inspection in the Host pass's shared
//! [`KeptInspections`] record (#2172). The Host pass ([`crate::host_pass`])
//! already reads the same Hosts in batches: every 15 s, and every 5 s while
//! they work. So delivery doesn't inspect a child again until the pass reads
//! its Host showing another outcome than the kept inspection, by delivery's
//! own rules ([`super::shown_outcome`]), or a complete pass reads nothing of
//! it, for example because its Host exited or its record disappeared. Then
//! the child's next inspection is due, and delivery is woken at once.
//! Progress a working agent makes changes the Host's state, but not its
//! outcome, so it costs no inspection.
//!
//! The pass only vouches while it runs. When no pass completed for three of
//! its intervals, every inspection is due on each tick, as if there were no
//! pass.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex, MutexGuard};

use dure_app::{AgentCheckpointBindingAuthorityV1, AgentIdV1};
use dure_app_sqlite::NativeTerminalAgentV1;
#[cfg(test)]
use tokio::time::Duration;

use crate::ServiceState;
use crate::hmux_session_inspection::HmuxSessionInspection;
pub(crate) use crate::host_pass::Due;
#[cfg(test)]
use crate::host_pass::VOUCHES_FOR;
use crate::host_pass::{Between, HostReader, HostReading, KeptInspections};

/// The record delivery and the pass's reader share.
#[derive(Default)]
pub(crate) struct ChildHosts {
    kept: KeptInspections<HmuxSessionInspection>,
    /// Unfinished terminal children whose exact inspection failed before a
    /// first reading was kept (for example, a Host record already gone on
    /// startup): the pass probes them so [`crate::host_pass::HostAbsences`]
    /// can record a missing Host record (#2180).
    uninspected: Mutex<Uninspected>,
}

#[derive(Default)]
struct Uninspected {
    watched: BTreeSet<AgentIdV1>,
    due: BTreeSet<AgentIdV1>,
}

impl ChildHosts {
    fn uninspected(&self) -> MutexGuard<'_, Uninspected> {
        self.uninspected
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// The inspections delivery keeps now, which replace those it kept.
    pub(crate) fn hold(&self, held: BTreeMap<AgentIdV1, HmuxSessionInspection>) {
        self.kept.replace_all(held);
    }

    /// Uninspected terminal children whose Host failed exact inspection, so
    /// the pass still probes them to detect a missing Host record (#2180).
    pub(crate) fn watch_uninspected(&self, watched: BTreeSet<AgentIdV1>) {
        let mut uninspected = self.uninspected();
        uninspected
            .due
            .retain(|agent_id| watched.contains(agent_id));
        uninspected.watched = watched;
    }

    /// Takes the inspections that are due.
    pub(crate) fn take_due(&self) -> Due {
        let uninspected_due = std::mem::take(&mut self.uninspected().due);
        match self.kept.take_due() {
            Due::Every => Due::Every,
            Due::These(mut due) => {
                due.extend(uninspected_due);
                Due::These(due)
            }
        }
    }

    /// Once an inspection is due after [`Self::take_due`].
    pub(crate) async fn became_due(&self) {
        self.kept.became_due().await;
    }

    pub(crate) fn reader(self: &Arc<Self>) -> ChildHostReader {
        ChildHostReader {
            hosts: Arc::clone(self),
            unchanged: BTreeSet::new(),
        }
    }

    fn holds_any(&self) -> bool {
        self.kept.holds_any() || !self.uninspected().watched.is_empty()
    }

    fn wants(&self, agent_id: &AgentIdV1) -> bool {
        self.kept.holds(agent_id) || self.uninspected().watched.contains(agent_id)
    }

    fn unchanged(&self, reading: &HostReading) -> bool {
        if self.kept.holds(&reading.agent_id) {
            return self.kept.read(reading, shows_the_kept_outcome);
        }
        let mut uninspected = self.uninspected();
        if uninspected.watched.contains(&reading.agent_id) {
            uninspected.due.insert(reading.agent_id.clone());
            self.kept.notify_due();
        }
        false
    }

    fn end(&self, unchanged: &BTreeSet<AgentIdV1>, complete: bool) {
        self.kept.finish(unchanged, complete);
        if complete {
            let mut uninspected = self.uninspected();
            if !uninspected.watched.is_empty() {
                let watched: Vec<_> = uninspected.watched.iter().cloned().collect();
                uninspected.due.extend(watched);
                self.kept.notify_due();
            }
        }
    }
}

/// Whether the Host, as `reading` shows it now, still shows the outcome of
/// the `kept` inspection of the same Host generation. A state the Host could
/// not publish is no evidence: it makes the exact inspection due.
fn shows_the_kept_outcome(kept: &HmuxSessionInspection, reading: &HostReading) -> bool {
    if reading.terminal_epoch() != kept.terminal_epoch
        || !reading.runtime.is_well_formed(&kept.terminal_epoch)
    {
        return false;
    }
    let mut now = kept.clone();
    now.agent_runtime_state = Some(reading.runtime.clone());
    super::shown_outcome(&now) == super::shown_outcome(kept)
}

/// Child-result delivery's reader of the Host pass: it reads the Hosts of the
/// children delivery keeps an inspection of.
pub(crate) struct ChildHostReader {
    hosts: Arc<ChildHosts>,
    /// The children this read found unchanged.
    unchanged: BTreeSet<AgentIdV1>,
}

impl HostReader for ChildHostReader {
    /// A child need not be one of recovery's candidates.
    fn widens(&mut self, _: &ServiceState) -> bool {
        self.hosts.holds_any()
    }

    fn wants(
        &mut self,
        _: &ServiceState,
        agent: &NativeTerminalAgentV1,
        _: Option<&AgentCheckpointBindingAuthorityV1>,
    ) -> bool {
        self.hosts.wants(&agent.agent_id)
    }

    fn read(&mut self, _: &ServiceState, reading: &HostReading) {
        if self.hosts.unchanged(reading) {
            self.unchanged.insert(reading.agent_id.clone());
        }
    }

    fn finish(&mut self, complete: bool) {
        let unchanged = std::mem::take(&mut self.unchanged);
        self.hosts.end(&unchanged, complete);
    }

    /// The working children are read again 5 s after the last read, as long
    /// as they work. A nudged read is the phone hub's: delivery leaves it to
    /// the watch, which may still be busy with its last read.
    fn reads_between(&mut self, _: &ServiceState, between: Between) -> bool {
        between == Between::Quick && self.hosts.kept.holds_any()
    }

    fn reads_host_changes(&self) -> bool {
        self.hosts.holds_any()
    }

    fn reads_working(&self) -> bool {
        self.hosts.kept.holds_any()
    }
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[cfg(test)]
mod tests;
