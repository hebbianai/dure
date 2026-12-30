//! What usage readings decided about the error episodes a native terminal
//! Agent's Host gave no reason for (#1925), and about the dialogs Claude
//! shows at its limit, which reach the Host as any dialog does (#2662).
//!
//! agy reports a turn its group's quota stopped as a plain error. Whether
//! that was the limit, and when the group runs again, only the account's
//! usage reading says, which the app takes every 15 min. The owner decides
//! an episode from the latest reading and keeps its decision here, in
//! memory, for as long as the Host pass sees the episode open: a decision
//! the next process needs is made again from the same Host and reading.
//! A decision a newer reading may change waits for one: the Host pass wakes
//! the owner only once the app wrote its readings since the decision, and
//! the owner looks at the Host again only when the account's own reading is
//! newer. With recovery off, a limit's decision is what
//! `agent_recovery.waits` shows until the group runs again.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use dure_app::{AgentIdV1, AgentPassingFaultCauseV1};

use crate::provider_login_observation::UsageCheckStampV1;

/// One Host error episode: the Agent, its terminal epoch and attention.
pub(crate) type Episode = (AgentIdV1, String, String);

/// How a reached limit refreshes while recovery does not continue its agent.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ReachedRefreshV1 {
    /// Re-check on a newer usage reading (`read_at_ms`) or a change in active
    /// recovery policy (`policy_revision`), as when recovery is off or did
    /// not take the episode.
    OnChange {
        read_at_ms: i64,
        policy_revision: Option<u64>,
    },
    /// A stopped recovery attempt already closed this episode; keep the
    /// display fact until the episode ends without re-waking the pass.
    UntilEpisodeEnds,
}

/// What the readings decided about one error episode.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum LimitDecisionV1 {
    /// No reading made it a limit: the reading captured at `read_at_ms`
    /// (`None`: there was none) said nothing, and only a newer one decides
    /// again.
    Undecided { read_at_ms: Option<i64> },
    /// Claude's dialog, or a provider error, showed, but no look since `first_looked_at_ms` found
    /// its message about it, or could read its records: Claude writes the
    /// message apart from what its Host shows, so each pass asks the owner again
    /// until a look long enough after the first decides.
    Unread { first_looked_at_ms: i64 },
    /// No reading makes the episode a limit: agy's model has no family word,
    /// so it belongs to no group, or Claude's dialog follows no limit
    /// message of its own (#2662), or its provider error does not pass by
    /// itself (#4529).
    NeverALimit,
    /// A limit ran out and recovery does not continue the agent: it resets at
    /// `resets_at_ms`, refreshed according to `refresh`. `models` is the model
    /// or group of models it is for, where a client can show its name.
    Reached {
        models: Option<String>,
        resets_at_ms: i64,
        refresh: ReachedRefreshV1,
    },
}

impl LimitDecisionV1 {
    /// The capture time of the reading it was decided on, when a newer
    /// reading may decide it again.
    fn read_at_ms(&self) -> Option<Option<i64>> {
        match self {
            Self::Undecided { read_at_ms } => Some(*read_at_ms),
            Self::Reached {
                refresh: ReachedRefreshV1::OnChange { read_at_ms, .. },
                ..
            } => Some(Some(*read_at_ms)),
            Self::Reached {
                refresh: ReachedRefreshV1::UntilEpisodeEnds,
                ..
            }
            | Self::NeverALimit
            | Self::Unread { .. } => None,
        }
    }
}

/// A limit that stopped an Agent, which nothing continues by itself, as
/// `agent_recovery.waits` lists it until the group runs again. It is a
/// display fact: recovery never acts on it.
#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AgentLimitReachedV1 {
    pub(crate) agent_id: AgentIdV1,
    pub(crate) terminal_epoch: String,
    pub(crate) attention_id: String,
    /// The model or group of models whose limit it is, as the provider names
    /// it. Absent for a limit of every model, and when that name can't be
    /// shown. Clients that predate it ignore it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) models: Option<String>,
    pub(crate) resets_at_ms: i64,
}

/// An open Antigravity usage-limit menu whose reset time Dure read from usage,
/// as `agent_recovery.waits` exposes it (`limitMenus`) until the menu closes
/// or resets (#5049).
#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AgentLimitMenuV1 {
    pub(crate) agent_id: AgentIdV1,
    pub(crate) terminal_epoch: String,
    pub(crate) since_unix_ms: u64,
    pub(crate) resets_at_ms: i64,
}

#[derive(Clone, Debug)]
struct LimitMenuReset {
    terminal_epoch: String,
    since_unix_ms: u64,
    resets_at_ms: i64,
    /// True only when the reset timestamp came from a usage snapshot captured
    /// at or after `since_unix_ms`, so a stale pre-open snapshot can display
    /// the reset time while waiting without later proving a reset by itself.
    from_post_open_reading: bool,
}

impl LimitMenuReset {
    fn is(&self, terminal_epoch: &str, since_unix_ms: u64) -> bool {
        self.terminal_epoch == terminal_epoch && self.since_unix_ms == since_unix_ms
    }
}

/// How an error episode ended for recovery.
#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum AgentFaultOutcomeV1 {
    /// The agent was just told to go on, and its turn has yet to start.
    WentOn,
    /// Nothing goes on after it by itself.
    Lasts,
    /// A person left the agent stopped there, so it calls nobody.
    Left,
}

/// An error episode recovery is done with, as `agent_recovery.waits` lists
/// it: a client holds a new error back until recovery took it up.
#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AgentFaultOverV1 {
    pub(crate) agent_id: AgentIdV1,
    pub(crate) terminal_epoch: String,
    pub(crate) attention_id: String,
    pub(crate) outcome: AgentFaultOutcomeV1,
}

impl AgentFaultOverV1 {
    /// The agent was just told to go on, and its turn has yet to start.
    pub(crate) fn went_on(&self) -> bool {
        self.outcome == AgentFaultOutcomeV1::WentOn
    }
}

#[derive(Debug)]
struct Decided {
    terminal_epoch: String,
    attention_id: String,
    decision: LimitDecisionV1,
    /// The app's readings as written when the decision was read; `None`
    /// when that cannot be told, and then every pass asks the owner.
    stamp: Option<UsageCheckStampV1>,
}

impl Decided {
    fn is(&self, terminal_epoch: &str, attention_id: &str) -> bool {
        self.terminal_epoch == terminal_epoch && self.attention_id == attention_id
    }
}

/// A dialog a pass saw, by the turn it stood over.
#[derive(Debug)]
struct DialogTurn {
    terminal_epoch: String,
    turn: u64,
    attention_id: String,
}

/// What `agent_recovery` decided about an open Claude `terminal_dialog` (#4724).
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum DialogDecisionV1 {
    Confirmed {
        models: Option<String>,
        resets_at_ms: Option<i64>,
    },
    NotALimit,
    Pending,
}

/// The decisions of the episodes the Host pass sees open, one per Agent.
/// Clones share them: the owner writes them, the pass forgets the ones that
/// ended, and `agent_recovery.waits` reads them.
#[derive(Clone, Debug, Default)]
pub(crate) struct LimitEpisodes {
    decided: Arc<Mutex<BTreeMap<AgentIdV1, Decided>>>,
    /// The dialog each Agent's Host last waited on, with its terminal epoch
    /// and the turns completed before it: once the dialog is closed, a
    /// provider its limit stopped reads as working on that same turn, with
    /// no attention, and the episode stays the dialog's (#2662).
    dialog_turns: Arc<Mutex<BTreeMap<AgentIdV1, DialogTurn>>>,
    /// What the owner knows of each Agent's last passing fault. A restarted
    /// backend reads it anew at its next look; until then the wait is shown
    /// without its cause.
    faults: Arc<Mutex<BTreeMap<AgentIdV1, PassingFaultV1>>>,
    /// Open usage-limit menus whose reset time Dure read from usage, keyed by
    /// `(terminal_epoch, since_unix_ms)` so `dure send` and post-reset checks
    /// share the reading even when the provider raised no error attention
    /// (#5049).
    limit_menu_resets: Arc<Mutex<BTreeMap<AgentIdV1, LimitMenuReset>>>,
    /// The Agents whose move to another provider waits for unsent text in
    /// their terminal (#2857). A restarted backend finds that out again.
    held_for_text: Arc<Mutex<BTreeSet<AgentIdV1>>>,
}

/// A passing fault, as `agent_recovery.waits` names it beside its wait.
#[derive(Clone, Debug, Default)]
pub(crate) struct PassingFaultV1 {
    terminal_epoch: String,
    attention_id: String,
    pub(crate) cause: Option<AgentPassingFaultCauseV1>,
    /// The provider did not answer when the wait was over, so there is no
    /// time to name.
    pub(crate) unreached: bool,
    /// When the agent was told to go on.
    pub(super) went_on_at_ms: Option<i64>,
}

impl PassingFaultV1 {
    pub(super) fn is(&self, terminal_epoch: &str, attention_id: &str) -> bool {
        self.terminal_epoch == terminal_epoch && self.attention_id == attention_id
    }
}

impl LimitEpisodes {
    fn faults(&self) -> MutexGuard<'_, BTreeMap<AgentIdV1, PassingFaultV1>> {
        self.faults.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Notes what the owner found out about the fault of this episode. What
    /// it knew of an earlier one is dropped.
    pub(super) fn note_fault(
        &self,
        agent_id: &AgentIdV1,
        terminal_epoch: &str,
        attention_id: &str,
        note: impl FnOnce(&mut PassingFaultV1),
    ) {
        let mut faults = self.faults();
        let fault = faults.entry(agent_id.clone()).or_default();
        if !fault.is(terminal_epoch, attention_id) {
            *fault = PassingFaultV1 {
                terminal_epoch: terminal_epoch.to_owned(),
                attention_id: attention_id.to_owned(),
                ..PassingFaultV1::default()
            };
        }
        note(fault);
    }

    /// What this process knows of the Agent's last passing fault.
    pub(crate) fn fault(&self, agent_id: &AgentIdV1) -> Option<PassingFaultV1> {
        self.faults().get(agent_id).cloned()
    }

    fn text_holds(&self) -> MutexGuard<'_, BTreeSet<AgentIdV1>> {
        self.held_for_text
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    pub(super) fn hold_for_text(&self, agent_id: &AgentIdV1) {
        self.text_holds().insert(agent_id.clone());
    }

    pub(super) fn release_text(&self, agent_id: &AgentIdV1) {
        self.text_holds().remove(agent_id);
    }

    /// See `held_for_text`.
    pub(crate) fn held_for_text(&self) -> BTreeSet<AgentIdV1> {
        self.text_holds().clone()
    }

    fn decided(&self) -> MutexGuard<'_, BTreeMap<AgentIdV1, Decided>> {
        self.decided.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn dialog_turns(&self) -> MutexGuard<'_, BTreeMap<AgentIdV1, DialogTurn>> {
        self.dialog_turns
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// The pass saw the Agent's Host wait on the dialog `attention_id`, over
    /// the turn after `turn` completed ones, in `terminal_epoch`.
    pub(crate) fn saw_dialog(
        &self,
        agent_id: &AgentIdV1,
        terminal_epoch: &str,
        turn: u64,
        attention_id: &str,
    ) {
        self.dialog_turns().insert(
            agent_id.clone(),
            DialogTurn {
                terminal_epoch: terminal_epoch.to_owned(),
                turn,
                attention_id: attention_id.to_owned(),
            },
        );
    }

    /// The dialog the pass last saw over the turn the Agent works on.
    pub(crate) fn dialog_of(
        &self,
        agent_id: &AgentIdV1,
        terminal_epoch: &str,
        turn: u64,
    ) -> Option<String> {
        self.dialog_turns()
            .get(agent_id)
            .filter(|dialog| dialog.terminal_epoch == terminal_epoch && dialog.turn == turn)
            .map(|dialog| dialog.attention_id.clone())
    }

    /// The Agent's turn after its dialog ended, or its terminal did.
    pub(crate) fn dialog_turn_ended(&self, agent_id: &AgentIdV1) {
        self.dialog_turns().remove(agent_id);
    }

    /// A complete pass read only `read` of the Agents dialogs are kept for.
    pub(crate) fn retain_dialog_turns(&self, read: &BTreeSet<AgentIdV1>) {
        self.dialog_turns()
            .retain(|agent_id, _| read.contains(agent_id));
    }

    /// Whether the owner has yet to decide this episode of the Agent's.
    pub(crate) fn is_new(
        &self,
        agent_id: &AgentIdV1,
        terminal_epoch: &str,
        attention_id: &str,
    ) -> bool {
        !self
            .decided()
            .get(agent_id)
            .is_some_and(|decided| decided.is(terminal_epoch, attention_id))
    }

    /// The owner decided the Agent's episode from a reading read after
    /// `stamp` was taken.
    pub(crate) fn decide(
        &self,
        agent_id: &AgentIdV1,
        terminal_epoch: &str,
        attention_id: &str,
        decision: LimitDecisionV1,
        stamp: Option<UsageCheckStampV1>,
    ) {
        self.decided().insert(
            agent_id.clone(),
            Decided {
                terminal_epoch: terminal_epoch.to_owned(),
                attention_id: attention_id.to_owned(),
                decision,
                stamp,
            },
        );
    }

    /// The owner left the Agent's episode to an attempt, or to its next look.
    pub(crate) fn forget(&self, agent_id: &AgentIdV1) {
        self.decided().remove(agent_id);
    }

    /// The reset time already decided for this exact `(terminal_epoch,
    /// attention_id)`, whether still ahead or already passed, so a limit-menu
    /// check can tell that this episode's recorded reset has passed.
    pub(crate) fn recorded_reset_for(
        &self,
        agent_id: &AgentIdV1,
        terminal_epoch: &str,
        attention_id: &str,
    ) -> Option<i64> {
        let decided = self.decided();
        let decided = decided
            .get(agent_id)
            .filter(|decided| decided.is(terminal_epoch, attention_id))?;
        match decided.decision {
            LimitDecisionV1::Reached { resets_at_ms, .. } => Some(resets_at_ms),
            _ => None,
        }
    }

    fn limit_menu_resets(&self) -> MutexGuard<'_, BTreeMap<AgentIdV1, LimitMenuReset>> {
        self.limit_menu_resets
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// Notes the reset time Dure read for an Agent's open usage-limit menu.
    pub(crate) fn note_limit_menu_reset(
        &self,
        agent_id: &AgentIdV1,
        terminal_epoch: &str,
        since_unix_ms: u64,
        resets_at_ms: i64,
        from_post_open_reading: bool,
    ) {
        self.limit_menu_resets().insert(
            agent_id.clone(),
            LimitMenuReset {
                terminal_epoch: terminal_epoch.to_owned(),
                since_unix_ms,
                resets_at_ms,
                from_post_open_reading,
            },
        );
    }

    /// The reset time already recorded from a post-open reading for this exact
    /// `(terminal_epoch, since_unix_ms)` limit menu, whether still ahead or
    /// already passed.
    pub(crate) fn recorded_limit_menu_reset(
        &self,
        agent_id: &AgentIdV1,
        terminal_epoch: &str,
        since_unix_ms: u64,
    ) -> Option<i64> {
        self.limit_menu_resets()
            .get(agent_id)
            .filter(|entry| entry.is(terminal_epoch, since_unix_ms) && entry.from_post_open_reading)
            .map(|entry| entry.resets_at_ms)
    }

    /// The pass read the Agent's Host showing `open` limit menu, or none:
    /// any other menu's reset record ended.
    pub(crate) fn saw_limit_menu(&self, agent_id: &AgentIdV1, open: Option<(&str, u64)>) {
        let mut resets = self.limit_menu_resets();
        if resets.get(agent_id).is_some_and(|entry| {
            open.is_none_or(|(terminal_epoch, since_unix_ms)| {
                !entry.is(terminal_epoch, since_unix_ms)
            })
        }) {
            resets.remove(agent_id);
        }
    }

    /// A complete pass listed only `agents` as open native Agents: forget
    /// limit-menu reset records for Agents no longer listed, without wiping
    /// records for Agents skipped during recovery or transiently unreachable.
    pub(crate) fn retain_limit_menu_agents(&self, agents: &BTreeSet<AgentIdV1>) {
        self.limit_menu_resets()
            .retain(|agent_id, _| agents.contains(agent_id));
    }

    /// Open usage-limit menus whose recorded reset is still ahead of `now_ms`.
    pub(crate) fn limit_menus(&self, now_ms: i64) -> Vec<AgentLimitMenuV1> {
        self.limit_menu_resets()
            .iter()
            .filter(|(_, entry)| entry.resets_at_ms > now_ms)
            .map(|(agent_id, entry)| AgentLimitMenuV1 {
                agent_id: agent_id.clone(),
                terminal_epoch: entry.terminal_epoch.clone(),
                since_unix_ms: entry.since_unix_ms,
                resets_at_ms: entry.resets_at_ms,
            })
            .collect()
    }

    /// Whether the Agent's episode stands decided as the latest reading,
    /// captured at `read_at_ms`, and active recovery policy revision
    /// `policy_revision` would decide it: decided for good, or on that very
    /// reading and policy. The episode is the one the pass last saw open; one
    /// that ended is forgotten as the pass sees it. A decision that stands
    /// takes `stamp`, taken before that reading, so the pass waits for the
    /// app to write again.
    pub(crate) fn unchanged(
        &self,
        agent_id: &AgentIdV1,
        read_at_ms: Option<i64>,
        policy_revision: Option<u64>,
        stamp: Option<UsageCheckStampV1>,
    ) -> bool {
        let mut decided = self.decided();
        let Some(decided) = decided.get_mut(agent_id) else {
            return false;
        };
        let unchanged = match decided.decision {
            LimitDecisionV1::Unread { .. }
            | LimitDecisionV1::Reached {
                refresh: ReachedRefreshV1::UntilEpisodeEnds,
                ..
            } => false,
            LimitDecisionV1::Reached {
                refresh:
                    ReachedRefreshV1::OnChange {
                        read_at_ms: decided_on,
                        policy_revision: decided_policy,
                    },
                ..
            } => decided_policy == policy_revision && Some(decided_on) == read_at_ms,
            LimitDecisionV1::Undecided {
                read_at_ms: decided_on,
            } => decided_on == read_at_ms,
            LimitDecisionV1::NeverALimit => true,
        };
        if unchanged {
            decided.stamp = stamp;
        }
        unchanged
    }

    /// Whether the pass wakes the owner for this open episode: the owner
    /// looks again for Claude's limit message, or a newer reading may decide
    /// it again, and the app wrote its readings since the decision, or that
    /// cannot be told.
    pub(crate) fn awaits_reading(
        &self,
        (agent_id, terminal_epoch, attention_id): &Episode,
    ) -> bool {
        let stamp = {
            let decided = self.decided();
            let Some(decided) = decided
                .get(agent_id)
                .filter(|decided| decided.is(terminal_epoch, attention_id))
            else {
                return false;
            };
            if matches!(decided.decision, LimitDecisionV1::Unread { .. }) {
                return true;
            }
            if decided.decision.read_at_ms().is_none() {
                return false;
            }
            decided.stamp.clone()
        };
        stamp.is_none_or(|stamp| stamp.changed())
    }

    /// When the owner first looked for Claude's limit message at this open
    /// dialog without finding it, while no look has decided it since.
    pub(crate) fn unread_since(
        &self,
        agent_id: &AgentIdV1,
        terminal_epoch: &str,
        attention_id: &str,
    ) -> Option<i64> {
        let decided = self.decided();
        let decided = decided
            .get(agent_id)
            .filter(|decided| decided.is(terminal_epoch, attention_id))?;
        match decided.decision {
            LimitDecisionV1::Unread { first_looked_at_ms } => Some(first_looked_at_ms),
            _ => None,
        }
    }

    /// Makes the owner's first look for Claude's limit message at the
    /// Agent's dialog `ms` earlier than it was.
    #[cfg(test)]
    pub(crate) fn look_earlier(&self, agent_id: &AgentIdV1, ms: i64) {
        if let Some(Decided {
            decision: LimitDecisionV1::Unread { first_looked_at_ms },
            ..
        }) = self.decided().get_mut(agent_id)
        {
            *first_looked_at_ms -= ms;
        }
    }

    /// The pass read the Agent's Host showing `open`, the episode of an
    /// error with no reason, or none: any other episode's decision ended.
    pub(crate) fn saw(&self, agent_id: &AgentIdV1, open: Option<(&str, &str)>) {
        let mut decided = self.decided();
        if decided.get(agent_id).is_some_and(|decided| {
            open.is_none_or(|(terminal_epoch, attention_id)| {
                !decided.is(terminal_epoch, attention_id)
            })
        }) {
            decided.remove(agent_id);
        }
    }

    /// A complete pass saw only `open` open: every other decision ended.
    pub(crate) fn retain_open(&self, open: &BTreeSet<Episode>) {
        self.decided().retain(|agent_id, decided| {
            open.contains(&(
                agent_id.clone(),
                decided.terminal_epoch.clone(),
                decided.attention_id.clone(),
            ))
        });
    }

    /// The error episodes decided for good, in Agent order.
    pub(super) fn over(&self) -> Vec<AgentFaultOverV1> {
        self.decided()
            .iter()
            .filter(|(_, decided)| decided.decision == LimitDecisionV1::NeverALimit)
            .map(|(agent_id, decided)| AgentFaultOverV1 {
                agent_id: agent_id.clone(),
                terminal_epoch: decided.terminal_epoch.clone(),
                attention_id: decided.attention_id.clone(),
                outcome: AgentFaultOutcomeV1::Lasts,
            })
            .collect()
    }

    pub(crate) fn dialog_decision(
        &self,
        agent: &AgentIdV1,
        epoch: &str,
        att: &str,
        now: i64,
    ) -> DialogDecisionV1 {
        use DialogDecisionV1 as O;
        use LimitDecisionV1 as I;
        match self
            .decided()
            .get(agent)
            .filter(|d| d.is(epoch, att))
            .map(|d| &d.decision)
        {
            Some(I::Reached {
                models,
                resets_at_ms,
                ..
            }) => O::Confirmed {
                models: models.clone(),
                resets_at_ms: (*resets_at_ms > now).then_some(*resets_at_ms),
            },
            Some(I::Undecided { .. }) => O::Confirmed {
                models: None,
                resets_at_ms: None,
            },
            Some(I::NeverALimit) => O::NotALimit,
            Some(I::Unread { .. }) | None => O::Pending,
        }
    }

    /// The limits reached whose group has not run again by `now_ms`, in
    /// Agent order.
    pub(crate) fn reached(&self, now_ms: i64) -> Vec<AgentLimitReachedV1> {
        self.decided()
            .iter()
            .filter_map(|(agent_id, decided)| match &decided.decision {
                LimitDecisionV1::Reached {
                    models,
                    resets_at_ms,
                    ..
                } if *resets_at_ms > now_ms => Some(AgentLimitReachedV1 {
                    agent_id: agent_id.clone(),
                    terminal_epoch: decided.terminal_epoch.clone(),
                    attention_id: decided.attention_id.clone(),
                    models: models.clone(),
                    resets_at_ms: *resets_at_ms,
                }),
                _ => None,
            })
            .collect()
    }
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[cfg(test)]
mod tests {
    use super::*;

    fn agent(name: &str) -> AgentIdV1 {
        AgentIdV1::new(name).unwrap()
    }

    fn episode(name: &str, attention_id: &str) -> Episode {
        (agent(name), "terminal-1".into(), attention_id.into())
    }

    fn reached(resets_at_ms: i64) -> LimitDecisionV1 {
        LimitDecisionV1::Reached {
            models: Some("Gemini Models".into()),
            resets_at_ms,
            refresh: ReachedRefreshV1::OnChange {
                read_at_ms: 1_000,
                policy_revision: None,
            },
        }
    }

    #[test]
    fn a_decision_waits_only_for_a_newer_reading() {
        let limits = LimitEpisodes::default();
        let a = agent("a");
        assert!(!limits.unchanged(&a, None, None, None));
        for decision in [
            LimitDecisionV1::Undecided {
                read_at_ms: Some(1_000),
            },
            reached(9_000),
        ] {
            limits.decide(&a, "terminal-1", "attention-1", decision, None);
            assert!(limits.unchanged(&a, Some(1_000), None, None));
            assert!(!limits.unchanged(&a, Some(2_000), None, None));
            assert!(!limits.unchanged(&a, None, None, None));
            // Without a stamp, each pass asks the owner to compare.
            assert!(limits.awaits_reading(&episode("a", "attention-1")));
            assert!(!limits.awaits_reading(&episode("a", "attention-2")));
        }
        // Enabling recovery invalidates a reached decision taken with it off.
        assert!(!limits.unchanged(&a, Some(1_000), Some(1), None));
        // A reached limit left by a stopped attempt needs no pass re-read.
        limits.decide(
            &a,
            "terminal-1",
            "attention-1",
            LimitDecisionV1::Reached {
                models: None,
                resets_at_ms: 9_000,
                refresh: ReachedRefreshV1::UntilEpisodeEnds,
            },
            None,
        );
        assert!(!limits.awaits_reading(&episode("a", "attention-1")));
        assert!(!limits.unchanged(&a, Some(1_000), Some(1), None));
        // No reading at all is decided again once one arrives.
        limits.decide(
            &a,
            "terminal-1",
            "attention-1",
            LimitDecisionV1::Undecided { read_at_ms: None },
            None,
        );
        assert!(limits.unchanged(&a, None, None, None));
        assert!(!limits.unchanged(&a, Some(1_000), None, None));
        // A model with no family word needs no reading again, and the pass
        // stops asking for one.
        limits.decide(
            &a,
            "terminal-1",
            "attention-1",
            LimitDecisionV1::NeverALimit,
            None,
        );
        assert!(limits.unchanged(&a, Some(5_000), None, None));
        assert!(!limits.awaits_reading(&episode("a", "attention-1")));
        limits.forget(&a);
        assert!(!limits.unchanged(&a, Some(5_000), None, None));
    }

    /// The pass wakes the owner once the app wrote its readings since the
    /// decision, and the owner's finding that the account's reading is the
    /// same quiets it until the next write.
    #[test]
    fn the_pass_asks_again_only_after_the_app_wrote_its_readings() {
        let home = tempfile::tempdir().unwrap();
        let file = home.path().join("antigravity-usage-snapshots.json");
        let stamp = || UsageCheckStampV1::of(home.path(), "antigravity");
        assert_eq!(UsageCheckStampV1::of(home.path(), "claude"), None);
        let limits = LimitEpisodes::default();
        let a = agent("a");
        let open = episode("a", "attention-1");
        let undecided = LimitDecisionV1::Undecided { read_at_ms: None };
        limits.decide(&a, "terminal-1", "attention-1", undecided, stamp());
        assert!(!limits.awaits_reading(&open));
        std::fs::write(&file, b"{}").unwrap();
        assert!(limits.awaits_reading(&open));
        // Another account's reading changed; this one's did not.
        assert!(limits.unchanged(&a, None, None, stamp()));
        assert!(!limits.awaits_reading(&open));
        std::fs::write(&file, b"{\"schemaVersion\":1}").unwrap();
        assert!(limits.awaits_reading(&open));
        // A decision made on a newer reading waits for the next write.
        limits.decide(&a, "terminal-1", "attention-1", reached(9_000), stamp());
        assert!(!limits.awaits_reading(&open));
    }

    #[test]
    fn a_reached_limit_is_listed_until_its_group_runs_again_or_its_episode_ends() {
        let limits = LimitEpisodes::default();
        limits.decide(
            &agent("b"),
            "terminal-1",
            "attention-1",
            reached(9_000),
            None,
        );
        limits.decide(
            &agent("a"),
            "terminal-1",
            "attention-1",
            reached(5_000),
            None,
        );
        limits.decide(
            &agent("c"),
            "terminal-1",
            "attention-1",
            LimitDecisionV1::NeverALimit,
            None,
        );
        let listed = |now_ms| {
            limits
                .reached(now_ms)
                .into_iter()
                .map(|limit| (limit.agent_id.as_str().to_owned(), limit.resets_at_ms))
                .collect::<Vec<_>>()
        };
        assert_eq!(listed(1_000), [("a".into(), 5_000), ("b".into(), 9_000)]);
        assert_eq!(
            limits.reached(1_000)[0],
            AgentLimitReachedV1 {
                agent_id: agent("a"),
                terminal_epoch: "terminal-1".into(),
                attention_id: "attention-1".into(),
                models: Some("Gemini Models".into()),
                resets_at_ms: 5_000,
            }
        );
        // The reset passed.
        assert_eq!(listed(5_000), [("b".to_owned(), 9_000)]);

        // The pass saw a's Host show the same episode, and b's another one.
        limits.saw(&agent("a"), Some(("terminal-1", "attention-1")));
        limits.saw(&agent("b"), Some(("terminal-1", "attention-2")));
        assert_eq!(listed(1_000), [("a".to_owned(), 5_000)]);
        // The Host shows no error any more.
        limits.saw(&agent("a"), None);
        assert_eq!(listed(1_000), Vec::<(String, i64)>::new());

        // A complete pass keeps only the episodes it saw open.
        limits.decide(
            &agent("a"),
            "terminal-1",
            "attention-1",
            reached(5_000),
            None,
        );
        limits.decide(
            &agent("b"),
            "terminal-2",
            "attention-1",
            reached(5_000),
            None,
        );
        limits.retain_open(&BTreeSet::from([episode("a", "attention-1")]));
        assert_eq!(listed(1_000), [("a".to_owned(), 5_000)]);
        assert!(!limits.unchanged(&agent("c"), None, None, None));
    }

    #[test]
    fn dialog_decision_maps_each_limit_decision_state() {
        use DialogDecisionV1 as O;
        use LimitDecisionV1 as I;
        let (limits, a, g) = (
            LimitEpisodes::default(),
            agent("a"),
            Some("Gemini Models".into()),
        );
        assert_eq!(limits.dialog_decision(&a, "t1", "d1", 1_000), O::Pending);
        for (input, at, want) in [
            (
                I::Unread {
                    first_looked_at_ms: 1_000,
                },
                1_000,
                O::Pending,
            ),
            (
                I::Undecided { read_at_ms: None },
                1_000,
                O::Confirmed {
                    models: None,
                    resets_at_ms: None,
                },
            ),
            (
                reached(9_000),
                1_000,
                O::Confirmed {
                    models: g.clone(),
                    resets_at_ms: Some(9_000),
                },
            ),
            (
                reached(9_000),
                9_000,
                O::Confirmed {
                    models: g,
                    resets_at_ms: None,
                },
            ),
            (I::NeverALimit, 1_000, O::NotALimit),
        ] {
            limits.decide(&a, "t1", "d1", input, None);
            assert_eq!(limits.dialog_decision(&a, "t1", "d1", at), want);
        }
        assert_eq!(limits.dialog_decision(&a, "t1", "d2", 1_000), O::Pending);
    }
}
