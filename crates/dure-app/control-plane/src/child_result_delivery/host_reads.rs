//! What the Host pass reads of the terminal children that child-result
//! delivery keeps an exact inspection of.
//!
//! A terminal child's outcome lives in its Hmux Host. Delivery inspects that
//! Host exactly once and keeps the inspection. The Host pass
//! ([`crate::host_pass`]) already reads the same Hosts in batches: every 15 s,
//! and every 5 s while they work. So delivery doesn't inspect a child again
//! until the pass reads its Host showing another outcome than the kept
//! inspection, by delivery's own rules ([`super::shown_outcome`]), or a
//! complete pass reads nothing of it, for example because its Host exited.
//! Then the child's next inspection is due, and delivery is woken at once.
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
use tokio::sync::Notify;
use tokio::time::{Duration, Instant};

use crate::ServiceState;
use crate::hmux_session_inspection::HmuxSessionInspection;
use crate::host_pass::{Between, HostReader, HostReading, PASS_INTERVAL};

/// How long a complete pass vouches for the inspections it read unchanged.
const VOUCHES_FOR: Duration = Duration::from_secs(PASS_INTERVAL.as_secs() * 3);

/// The inspections that are due.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Due {
    /// No pass vouches for any inspection now.
    Every,
    These(BTreeSet<AgentIdV1>),
}

/// The record delivery and the pass's reader share.
#[derive(Default)]
pub(crate) struct ChildHosts {
    known: Mutex<Known>,
    due: Notify,
}

#[derive(Default)]
struct Known {
    /// The inspections delivery keeps.
    held: BTreeMap<AgentIdV1, HmuxSessionInspection>,
    /// The held children whose next inspection is due.
    due: BTreeSet<AgentIdV1>,
    /// When the last complete pass ended.
    vouched_at: Option<Instant>,
}

impl ChildHosts {
    fn known(&self) -> MutexGuard<'_, Known> {
        self.known
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// The inspections delivery keeps now, which replace those it kept.
    pub(crate) fn hold(&self, held: BTreeMap<AgentIdV1, HmuxSessionInspection>) {
        let mut known = self.known();
        known.due.retain(|agent_id| held.contains_key(agent_id));
        known.held = held;
    }

    /// Takes the inspections that are due.
    pub(crate) fn take_due(&self) -> Due {
        let mut known = self.known();
        let due = std::mem::take(&mut known.due);
        if known
            .vouched_at
            .is_some_and(|at| at.elapsed() < VOUCHES_FOR)
        {
            Due::These(due)
        } else {
            Due::Every
        }
    }

    /// Once an inspection is due after [`Self::take_due`].
    pub(crate) async fn became_due(&self) {
        self.due.notified().await;
    }

    pub(crate) fn reader(self: &Arc<Self>) -> ChildHostReader {
        ChildHostReader {
            hosts: Arc::clone(self),
            unchanged: BTreeSet::new(),
        }
    }

    fn holds_any(&self) -> bool {
        !self.known().held.is_empty()
    }

    fn holds(&self, agent_id: &AgentIdV1) -> bool {
        self.known().held.contains_key(agent_id)
    }

    /// Whether `reading` shows the outcome of the inspection delivery keeps.
    /// When it shows another, that inspection is due.
    fn unchanged(&self, reading: &HostReading) -> bool {
        let mut known = self.known();
        let Some(kept) = known.held.get(&reading.agent_id) else {
            return false;
        };
        if shows_the_kept_outcome(kept, reading) {
            return true;
        }
        known.due.insert(reading.agent_id.clone());
        false
    }

    /// A read ended. A complete pass makes due every inspection it did not
    /// read `unchanged`, and vouches for the rest.
    fn end(&self, unchanged: &BTreeSet<AgentIdV1>, complete: bool) {
        let mut known = self.known();
        if complete {
            let unread = known
                .held
                .keys()
                .filter(|agent_id| !unchanged.contains(*agent_id))
                .cloned()
                .collect::<Vec<_>>();
            known.due.extend(unread);
            known.vouched_at = Some(Instant::now());
        }
        if !known.due.is_empty() {
            self.due.notify_one();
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
        self.hosts.holds(&agent.agent_id)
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
        between == Between::Quick && self.hosts.holds_any()
    }

    fn reads_working(&self) -> bool {
        self.hosts.holds_any()
    }
}

#[cfg(test)]
mod tests;
