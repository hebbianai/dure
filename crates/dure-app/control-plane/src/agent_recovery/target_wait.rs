//! What recovery does next with a runtime its account switch started, and
//! when it looks at that runtime again.

use std::collections::BTreeSet;
use std::time::Duration;

use dure_app::{AgentIdV1, AgentRecoveryStopV1};

use crate::hmux_session_inspection::HmuxSessionInspection;
use crate::host_pass::{HostReading, KeptInspections};

/// What the Host shows of a runtime the account switch started.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct TargetFacts {
    pub exited: bool,
    /// It waits for a person to answer something in its terminal.
    pub awaits_person: bool,
    pub working: bool,
    /// It rests at its prompt, in a conversation the prompt can name.
    pub takes_prompt: bool,
    /// The turns it completed. A switched runtime starts with none.
    pub completed_turns: u64,
    /// A turn ended while background work it started still runs, which the
    /// Host does not count as completed.
    pub background_work: bool,
}

impl TargetFacts {
    /// `names_conversation` is whether a prompt can name the conversation the
    /// Host runs.
    pub(super) fn of(inspection: &HmuxSessionInspection, names_conversation: bool) -> Self {
        Self {
            exited: inspection.is_exited_exact(),
            awaits_person: inspection.awaits_person(),
            working: inspection.is_agent_working(),
            takes_prompt: names_conversation && inspection.is_agent_quiescent(),
            completed_turns: inspection.turn_completed_count().unwrap_or_default(),
            background_work: inspection.has_background_work(),
        }
    }
}

#[derive(Debug, Eq, PartialEq)]
pub(super) enum TargetStep {
    Deliver,
    /// Keep the continuation and look again at the next scan.
    Starting,
    /// Keep the continuation until the Host shows something else.
    UntilChange,
    Stop(AgentRecoveryStopV1),
}

/// `engaged_after_turns` is how many turns the runtime had completed when the
/// owner first saw it wait for a person or work. `start_expired` is a start
/// that took longer than [`super::NATIVE_TARGET_READY_TIMEOUT_MS`]. A Host
/// that did not answer (`None`) says nothing about the runtime, so it never
/// ends the attempt.
pub(super) fn next_step(
    facts: Option<TargetFacts>,
    engaged_after_turns: Option<u64>,
    start_expired: bool,
) -> TargetStep {
    let failed = |code: &str| TargetStep::Stop(AgentRecoveryStopV1::Failed { code: code.into() });
    let Some(facts) = facts else {
        return TargetStep::UntilChange;
    };
    if facts.exited {
        return failed("agent_recovery_target_exited");
    }
    // A provider can take a short turn of its own as it starts, before anyone
    // acted. Once it was seen asking or working, or long after the start, a
    // completed turn means the conversation already went on.
    let continued = engaged_after_turns
        .or(start_expired.then_some(0))
        .is_some_and(|turns| facts.completed_turns > turns || facts.background_work);
    if continued {
        TargetStep::Stop(AgentRecoveryStopV1::Superseded)
    } else if facts.takes_prompt {
        TargetStep::Deliver
    } else if facts.awaits_person || facts.working {
        TargetStep::UntilChange
    } else if start_expired {
        failed("agent_recovery_target_not_ready")
    } else {
        TargetStep::Starting
    }
}

/// How long an unchanged Host keeps the owner asleep. The owner also has to
/// notice a changed policy or an ended Host, which the scan does not show.
const LOOK_AGAIN: Duration = Duration::from_secs(5 * 60);

/// The runtimes recovery waits on and what their Hosts last showed.
/// Recovery's reader of the Host pass compares them with what the pass
/// reads through the shared [`KeptInspections`] record (#2172), and wakes
/// the owner for a change or missing Host instead of on every pass. In
/// memory only: a restarted backend looks at each once and waits again.
#[derive(Default)]
pub(crate) struct TargetWatches(KeptInspections<TargetWatch>);

struct TargetWatch {
    terminal_epoch: String,
    /// The Host's runtime revision, or `None` while it has not answered.
    revision: Option<String>,
    engaged_after_turns: Option<u64>,
}

impl TargetWatches {
    pub(super) fn engaged_after_turns(
        &self,
        agent_id: &AgentIdV1,
        terminal_epoch: &str,
    ) -> Option<u64> {
        self.0.inspect(agent_id, |watch, _| {
            (watch.terminal_epoch == terminal_epoch)
                .then_some(watch.engaged_after_turns)
                .flatten()
        })?
    }

    /// Waits on what the owner just saw. A Host that did not answer keeps
    /// what it showed before.
    pub(super) fn wait(
        &self,
        agent_id: &AgentIdV1,
        terminal_epoch: &str,
        seen: Option<(&HmuxSessionInspection, TargetFacts)>,
    ) {
        let engaged_now = seen
            .filter(|(_, facts)| facts.awaits_person || facts.working)
            .map(|(_, facts)| facts.completed_turns);
        let seen_revision = seen
            .and_then(|(inspection, _)| inspection.runtime_revision())
            .map(str::to_owned);
        self.0.upsert(agent_id.clone(), |before| {
            let before = before.filter(|watch| watch.terminal_epoch == terminal_epoch);
            let (revision, engaged_after_turns) = before
                .map(|watch| (watch.revision, watch.engaged_after_turns))
                .unwrap_or_default();
            TargetWatch {
                terminal_epoch: terminal_epoch.to_owned(),
                revision: seen_revision.or(revision),
                engaged_after_turns: engaged_after_turns.or(engaged_now),
            }
        });
    }

    pub(super) fn settle(&self, agent_id: &AgentIdV1) {
        self.0.remove(agent_id);
    }

    /// Whether the Host pass's reading decides when the owner looks again.
    pub(super) fn watches(&self, agent_id: &AgentIdV1, terminal_epoch: &str) -> bool {
        self.0
            .inspect(agent_id, |watch, held_at| {
                watch.terminal_epoch == terminal_epoch && held_at.elapsed() < LOOK_AGAIN
            })
            .unwrap_or(false)
    }

    /// Whether a probe of a watched Host shows what the owner already saw.
    #[cfg(test)]
    pub(super) fn saw(&self, agent_id: &AgentIdV1, revision: &str) -> bool {
        self.0
            .inspect(agent_id, |watch, _| {
                watch.revision.as_deref() == Some(revision)
            })
            .unwrap_or(false)
    }

    /// Compares a Host pass reading against the watched Host's kept revision.
    /// Returns `true` when unchanged; marks the Agent due when changed.
    pub(super) fn read(&self, reading: &HostReading) -> bool {
        self.0.read(reading, |watch, reading| {
            watch.terminal_epoch == reading.terminal_epoch()
                && watch.revision.as_deref() == Some(reading.runtime.revision())
        })
    }

    /// Finishes one pass over watched Hosts using the shared complete-pass
    /// rule, returning every watched Agent that is now due.
    pub(super) fn finish(
        &self,
        unchanged: &BTreeSet<AgentIdV1>,
        complete: bool,
    ) -> BTreeSet<AgentIdV1> {
        self.0.finish_and_drain_due(unchanged, complete)
    }
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[cfg(test)]
mod tests {
    use super::*;

    const STARTING: TargetFacts = TargetFacts {
        exited: false,
        awaits_person: false,
        working: false,
        takes_prompt: false,
        completed_turns: 0,
        background_work: false,
    };
    const ASKS: TargetFacts = TargetFacts {
        awaits_person: true,
        ..STARTING
    };
    const WORKS: TargetFacts = TargetFacts {
        working: true,
        ..STARTING
    };
    const RESTS: TargetFacts = TargetFacts {
        takes_prompt: true,
        ..STARTING
    };

    fn failed(code: &str) -> TargetStep {
        TargetStep::Stop(AgentRecoveryStopV1::Failed { code: code.into() })
    }

    #[test]
    fn only_a_start_the_host_showed_is_bounded() {
        for (facts, starting, expired) in [
            (
                Some(STARTING),
                TargetStep::Starting,
                failed("agent_recovery_target_not_ready"),
            ),
            // One probe that failed during a long wait decides nothing.
            (None, TargetStep::UntilChange, TargetStep::UntilChange),
            (Some(ASKS), TargetStep::UntilChange, TargetStep::UntilChange),
            (
                Some(WORKS),
                TargetStep::UntilChange,
                TargetStep::UntilChange,
            ),
            (Some(RESTS), TargetStep::Deliver, TargetStep::Deliver),
            (
                Some(TargetFacts {
                    exited: true,
                    ..STARTING
                }),
                failed("agent_recovery_target_exited"),
                failed("agent_recovery_target_exited"),
            ),
        ] {
            assert_eq!(next_step(facts, None, false), starting, "{facts:?}");
            assert_eq!(next_step(facts, None, true), expired, "{facts:?}");
        }
    }

    #[test]
    fn a_turn_after_it_asked_or_worked_means_the_conversation_went_on() {
        let turns = |completed_turns| {
            Some(TargetFacts {
                completed_turns,
                ..RESTS
            })
        };
        let superseded = TargetStep::Stop(AgentRecoveryStopV1::Superseded);
        // A turn nobody saw begin, right after the start: the provider's own.
        assert_eq!(next_step(turns(1), None, false), TargetStep::Deliver);
        // It asked or worked, and has not completed a turn since.
        assert_eq!(next_step(turns(1), Some(1), false), TargetStep::Deliver);
        // It has: a person answered or typed, and their turn ended.
        assert_eq!(next_step(turns(2), Some(1), false), superseded);
        // The same while the backend was away and remembers nothing.
        assert_eq!(next_step(turns(1), None, true), superseded);
        // A turn that left background work running never counts as completed.
        let left_work = Some(TargetFacts {
            background_work: true,
            ..WORKS
        });
        assert_eq!(next_step(left_work, Some(0), false), superseded);
    }

    #[test]
    fn a_watch_belongs_to_one_host_generation_and_survives_a_failed_look() {
        let watches = TargetWatches::default();
        let agent = AgentIdV1::new("agent-1").unwrap();
        watches.wait(&agent, "terminal-1", None);
        assert!(watches.watches(&agent, "terminal-1"));
        assert!(!watches.watches(&agent, "terminal-2"));
        assert!(!watches.saw(&agent, "3"), "anything it shows is news");
        watches.0.mutate_value(&agent, |watch| {
            watch.revision = Some("3".into());
            watch.engaged_after_turns = Some(1);
        });
        watches.wait(&agent, "terminal-1", None);
        assert!(watches.saw(&agent, "3"));
        assert_eq!(watches.engaged_after_turns(&agent, "terminal-1"), Some(1));
        assert_eq!(watches.engaged_after_turns(&agent, "terminal-2"), None);
        watches.settle(&agent);
        assert!(!watches.watches(&agent, "terminal-1"));
    }
}
