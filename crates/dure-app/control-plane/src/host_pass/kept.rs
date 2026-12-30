//! Per-Agent inspections kept by a reader of the Host pass (#2172).
//!
//! A reader inspects an Agent's exact Host once and keeps what it saw here.
//! The pass compares each reading against that kept record using the reader's
//! own predicate; only a change, or a complete pass that did not read a held
//! Agent unchanged, makes that Agent's inspection due again. A complete pass
//! vouches for its unchanged readings for [`VOUCHES_FOR`]; once no pass has
//! completed for that long, every inspection is due.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Mutex, MutexGuard};

use dure_app::AgentIdV1;
use tokio::sync::Notify;
use tokio::time::{Duration, Instant};

use super::{HostReading, PASS_INTERVAL};

/// How long a complete pass vouches for the inspections it read unchanged.
pub(crate) const VOUCHES_FOR: Duration = Duration::from_secs(PASS_INTERVAL.as_secs() * 3);

/// The inspections that are due.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Due {
    /// No pass vouches for any inspection now.
    Every,
    These(BTreeSet<AgentIdV1>),
}

/// One reader's kept per-Agent inspections, shared with the Host pass.
pub(crate) struct KeptInspections<T> {
    known: Mutex<Known<T>>,
    due: Notify,
}

impl<T> Default for KeptInspections<T> {
    fn default() -> Self {
        Self {
            known: Mutex::new(Known {
                held: BTreeMap::new(),
                due: BTreeSet::new(),
                vouched_at: None,
            }),
            due: Notify::new(),
        }
    }
}

struct Known<T> {
    held: BTreeMap<AgentIdV1, Held<T>>,
    due: BTreeSet<AgentIdV1>,
    vouched_at: Option<Instant>,
}

struct Held<T> {
    value: T,
    held_at: Instant,
}

impl<T> KeptInspections<T> {
    fn known(&self) -> MutexGuard<'_, Known<T>> {
        self.known
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Replaces the kept inspections with `held`, dropping any due entries
    /// that are no longer held.
    pub(crate) fn replace_all(&self, held: BTreeMap<AgentIdV1, T>) {
        let now = Instant::now();
        let mut known = self.known();
        known.due.retain(|agent_id| held.contains_key(agent_id));
        known.held = held
            .into_iter()
            .map(|(agent_id, value)| {
                (
                    agent_id,
                    Held {
                        value,
                        held_at: now,
                    },
                )
            })
            .collect();
    }

    /// Inserts or replaces one Agent's kept inspection, clearing any prior
    /// due mark for it.
    pub(crate) fn upsert(&self, agent_id: AgentIdV1, update: impl FnOnce(Option<T>) -> T) {
        let mut known = self.known();
        let previous = known.held.remove(&agent_id).map(|entry| entry.value);
        known.due.remove(&agent_id);
        known.held.insert(
            agent_id,
            Held {
                value: update(previous),
                held_at: Instant::now(),
            },
        );
    }

    /// Drops one Agent's kept inspection and any due mark for it.
    pub(crate) fn remove(&self, agent_id: &AgentIdV1) {
        let mut known = self.known();
        known.held.remove(agent_id);
        known.due.remove(agent_id);
    }

    /// Reads one Agent's kept value and when it was held.
    pub(crate) fn inspect<R>(
        &self,
        agent_id: &AgentIdV1,
        read: impl FnOnce(&T, Instant) -> R,
    ) -> Option<R> {
        let known = self.known();
        known
            .held
            .get(agent_id)
            .map(|entry| read(&entry.value, entry.held_at))
    }

    /// Mutates one Agent's kept value in place, for tests.
    #[cfg(test)]
    pub(crate) fn mutate_value(&self, agent_id: &AgentIdV1, edit: impl FnOnce(&mut T)) {
        let mut known = self.known();
        if let Some(entry) = known.held.get_mut(agent_id) {
            edit(&mut entry.value);
        }
    }

    pub(crate) fn holds_any(&self) -> bool {
        !self.known().held.is_empty()
    }

    pub(crate) fn holds(&self, agent_id: &AgentIdV1) -> bool {
        self.known().held.contains_key(agent_id)
    }

    /// Compares `reading` with the kept inspection for its Agent using
    /// `unchanged`. Returns `true` when the Agent is held and still matches;
    /// when held and changed, marks it due and returns `false`.
    pub(crate) fn read(
        &self,
        reading: &HostReading,
        unchanged: impl FnOnce(&T, &HostReading) -> bool,
    ) -> bool {
        let mut known = self.known();
        let Some(kept) = known.held.get(&reading.agent_id) else {
            return false;
        };
        if unchanged(&kept.value, reading) {
            return true;
        }
        known.due.insert(reading.agent_id.clone());
        false
    }

    /// Ends a read. A complete pass marks due every held Agent it did not
    /// read `unchanged`, and vouches for the rest for [`VOUCHES_FOR`]. Wakes
    /// [`Self::became_due`] when anything is due.
    pub(crate) fn finish(&self, unchanged: &BTreeSet<AgentIdV1>, complete: bool) {
        let mut known = self.known();
        record_finish(&mut known, unchanged, complete);
        if !known.due.is_empty() {
            self.due.notify_one();
        }
    }

    /// Like [`Self::finish`], returning and draining the Agents that are due
    /// now for a reader that wakes its owner over a channel.
    pub(crate) fn finish_and_drain_due(
        &self,
        unchanged: &BTreeSet<AgentIdV1>,
        complete: bool,
    ) -> BTreeSet<AgentIdV1> {
        let mut known = self.known();
        record_finish(&mut known, unchanged, complete);
        std::mem::take(&mut known.due)
    }

    /// Takes the inspections that are due, or [`Due::Every`] when no
    /// complete pass vouches now.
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

    /// Wakes [`Self::became_due`] directly.
    pub(crate) fn notify_due(&self) {
        self.due.notify_one();
    }
}

fn record_finish<T>(known: &mut Known<T>, unchanged: &BTreeSet<AgentIdV1>, complete: bool) {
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
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[cfg(test)]
mod tests {
    use dure_app::{
        AGENT_CHECKPOINT_SCHEMA_VERSION_V1, AgentCheckpointBindingAuthorityV1, RuntimeKindIdV1,
        SessionBindingRecordV1,
    };

    use super::*;
    use crate::hmux_session_inspection::AgentRuntimeState;

    fn reading(name: &str, revision: u32) -> HostReading {
        let reported = serde_json::json!({
            "terminal_epoch": format!("{name}-terminal"),
            "revision": revision.to_string(),
            "observed_through_output_seq": "1",
            "turn_completed_count": "0",
            "lifecycle": "running",
            "activity": "waiting",
            "attention": "none",
            "attention_id": null,
        });
        let runtime: AgentRuntimeState = serde_json::from_value(reported.clone()).unwrap();
        let agent_id = AgentIdV1::new(name).unwrap();
        HostReading {
            authority: AgentCheckpointBindingAuthorityV1 {
                schema_version: AGENT_CHECKPOINT_SCHEMA_VERSION_V1,
                binding: SessionBindingRecordV1 {
                    agent_id: agent_id.clone(),
                    runtime_kind_id: RuntimeKindIdV1::new("runtime.hmux").unwrap(),
                    session_id: format!("{name}-session"),
                    provider_conversation_id: None,
                    credential_reference_id: None,
                    binding_generation: 1,
                    bound_at_ms: 1,
                },
                runtime_workspace_id: format!("{name}-workspace"),
                runner_principal: "runner".into(),
                runner_instance: "instance".into(),
                channel_epoch: "1".into(),
                host_instance_id: "host".into(),
                terminal_epoch: format!("{name}-terminal"),
                updated_at_ms: 1,
            },
            agent_id,
            runtime,
            reported,
        }
    }

    #[tokio::test]
    async fn complete_pass_vouches_for_unchanged_and_marks_unread_or_changed_due() {
        let kept = KeptInspections::<String>::default();
        let a = AgentIdV1::new("a").unwrap();
        let b = AgentIdV1::new("b").unwrap();
        let c = AgentIdV1::new("c").unwrap();
        assert_eq!(kept.take_due(), Due::Every);

        kept.replace_all(BTreeMap::from([
            (a.clone(), "1".into()),
            (b.clone(), "1".into()),
            (c.clone(), "1".into()),
        ]));
        let mut unchanged = BTreeSet::new();
        for reading in [reading("a", 1), reading("b", 2)] {
            if kept.read(&reading, |rev, r| rev == r.runtime.revision()) {
                unchanged.insert(reading.agent_id);
            }
        }
        // `c` was not read at all; `b` changed revision; `a` matched.
        kept.finish(&unchanged, true);
        assert_eq!(kept.take_due(), Due::These(BTreeSet::from([b, c])));
        assert_eq!(kept.take_due(), Due::These(BTreeSet::new()));

        tokio::time::pause();
        tokio::time::advance(VOUCHES_FOR).await;
        assert_eq!(kept.take_due(), Due::Every);
    }
}
