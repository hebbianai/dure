//! The earlier reset of another provider that an Agent waits for (#2857).
//!
//! An Agent whose own accounts and those of the provider its person allowed are
//! all used up waits for its own reset, which its attempt records. Where the
//! other provider's limit resets before that, recovery looks there again then,
//! and moves the Agent once a new reading shows room. That reset is a reading,
//! so it is kept here and read again after a restart; without room, or with no
//! reading, the Agent goes on at its own reset as recorded.

use std::collections::HashMap;
use std::sync::{Mutex, PoisonError};

use dure_app::{
    AgentIdV1, AgentRecoveryAttemptV1, AgentRecoveryStore as _, AgentRecoveryWaitV1,
    ProviderCredentialProfileV1, ProviderIdV1,
};

use crate::ServiceState;
use crate::account_usage::READ_WITHIN_MS;

const LOOK_AGAIN_MS: i64 = 60_000;

/// When a used-up login of the other provider can be used again, as last read.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct OtherResetV1 {
    pub(crate) login: ProviderCredentialProfileV1,
    pub(crate) resume_at_ms: i64,
}

#[derive(Debug)]
struct Look {
    attempt_id: String,
    at_ms: i64,
    /// None once nothing earlier than the Agent's own reset is left.
    waits_for: Option<OtherResetV1>,
    /// The settings it went by. Under newer ones it says nothing, and recovery
    /// looks again.
    settings: u64,
}

/// What a look found of the other providers' used-up logins.
#[derive(Debug, Default)]
pub(super) struct UsedUpV1 {
    /// Those the Agent may go on with once they have room.
    pub(super) logins: Vec<ProviderCredentialProfileV1>,
    /// When those whose reset is ahead can be used again.
    pub(super) opens: Vec<OtherResetV1>,
}

/// The last look for each Agent that waits for its own reset.
#[derive(Debug, Default)]
pub(crate) struct OtherResets(Mutex<Looks>);

#[derive(Debug, Default)]
struct Looks {
    by_agent: HashMap<AgentIdV1, Look>,
    /// Counts the changes of what a person allows.
    settings: u64,
}

impl OtherResets {
    /// Reads the attempt's last look, and whether it went by today's settings.
    fn read<T>(
        &self,
        agent_id: &AgentIdV1,
        attempt_id: &str,
        read: impl FnOnce(&Look, bool) -> T,
    ) -> Option<T> {
        let looks = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        looks
            .by_agent
            .get(agent_id)
            .filter(|look| look.attempt_id == attempt_id)
            .map(|look| read(look, look.settings == looks.settings))
    }

    /// Whether an attempt that waits for its own reset looks elsewhere now:
    /// first when it begins to wait, or this backend first sees it wait, once
    /// the settings changed, and from the other provider's reset on.
    pub(super) fn due(&self, record: &AgentRecoveryAttemptV1, now_ms: i64) -> bool {
        if record.repairs_passing_fault() || record.resume_at_ms().is_none_or(|own| own <= now_ms) {
            return false;
        }
        self.read(record.agent_id(), record.attempt_id(), |look, current| {
            !current
                || look.waits_for.as_ref().is_some_and(|other| {
                    other.resume_at_ms <= now_ms && look.at_ms + LOOK_AGAIN_MS <= now_ms
                })
        })
        .unwrap_or(true)
    }

    /// The provider whose accounts are to be read again before a look at
    /// `now_ms`: at the first one after its reset.
    pub(super) fn reads_again(
        &self,
        record: &AgentRecoveryAttemptV1,
        now_ms: i64,
    ) -> Option<ProviderIdV1> {
        self.read(record.agent_id(), record.attempt_id(), |look, _| {
            look.waits_for
                .as_ref()
                .filter(|other| look.at_ms < other.resume_at_ms && other.resume_at_ms <= now_ms)
                .map(|other| other.login.provider_id.clone())
        })
        .flatten()
    }

    /// The settings a look that begins now goes by.
    pub(super) fn settings(&self) -> u64 {
        let looks = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        looks.settings
    }

    /// What a person allows has changed. Each look is kept for the next one,
    /// which goes on with its wait where that is still allowed.
    fn settings_changed(&self) {
        let mut looks = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        looks.settings += 1;
    }

    /// Takes down the resets a look by `settings` found for an attempt that
    /// still waits.
    pub(super) fn looked(
        &self,
        record: &AgentRecoveryAttemptV1,
        found: UsedUpV1,
        now_ms: i64,
        settings: u64,
    ) {
        let mut looks = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        // One that changed meanwhile has it look again.
        if looks.settings != settings {
            return;
        }
        let looks = &mut looks.by_agent;
        let Some(own_ms) = record.resume_at_ms().filter(|_| record.stopped().is_none()) else {
            looks.remove(record.agent_id());
            return;
        };
        let before = looks
            .remove(record.agent_id())
            .filter(|look| look.attempt_id == record.attempt_id());
        let first = |opens: Vec<OtherResetV1>| {
            opens
                .into_iter()
                .filter(|other| other.resume_at_ms < own_ms)
                .min_by_key(|other| other.resume_at_ms)
        };
        let waits_for = match before {
            None => first(found.opens),
            Some(look) => {
                let changed = look.settings != settings;
                let kept = look
                    .waits_for
                    .filter(|other| found.logins.contains(&other.login));
                let kept = match kept {
                    // One wait for the other provider: a reading of that login
                    // made since that shows no room ends it, as does none in
                    // time.
                    Some(other) => (now_ms < other.resume_at_ms
                        || (found.opens.iter().all(|again| again.login != other.login)
                            && now_ms < other.resume_at_ms + READ_WITHIN_MS))
                        .then_some(other),
                    None => None,
                };
                // What a person changed may open an earlier way.
                if changed {
                    kept.into_iter()
                        .chain(first(found.opens))
                        .min_by_key(|other| other.resume_at_ms)
                } else {
                    kept
                }
            }
        };
        looks.insert(
            record.agent_id().clone(),
            Look {
                attempt_id: record.attempt_id().to_owned(),
                at_ms: now_ms,
                waits_for,
                settings,
            },
        );
    }

    /// When recovery takes up an attempt that waits next: at its own reset, or
    /// for the other provider's before it.
    pub(super) fn wakes_at(
        &self,
        record: &AgentRecoveryAttemptV1,
        own_ms: i64,
        now_ms: i64,
    ) -> i64 {
        self.read(record.agent_id(), record.attempt_id(), |look, _| {
            look.waits_for.as_ref().map(|other| {
                if now_ms < other.resume_at_ms {
                    other.resume_at_ms
                } else {
                    now_ms + LOOK_AGAIN_MS
                }
            })
        })
        .flatten()
        .map_or(own_ms, |other_ms| other_ms.min(own_ms))
    }

    /// Has the reset the Agent waits for come at `at_ms`, and its last look before.
    #[cfg(test)]
    pub(crate) fn came_at(&self, agent_id: &AgentIdV1, at_ms: i64) {
        let mut looks = self.0.lock().unwrap();
        let look = looks.by_agent.get_mut(agent_id).unwrap();
        look.at_ms = 0;
        look.waits_for.as_mut().unwrap().resume_at_ms = at_ms;
    }

    /// The other provider's reset the attempt waits for, while it is ahead.
    pub(crate) fn ahead(
        &self,
        agent_id: &AgentIdV1,
        attempt_id: &str,
        now_ms: i64,
    ) -> Option<OtherResetV1> {
        self.read(agent_id, attempt_id, |look, current| {
            look.waits_for.clone().filter(|_| current)
        })
        .flatten()
        .filter(|other| now_ms < other.resume_at_ms)
    }
}

/// What a person allows has changed: a recovery policy, whether an Agent stays
/// on its account, or a project's accounts. No Agent is said to go on where it
/// may not any more, and recovery looks again at once.
pub(crate) fn settings_changed(state: &ServiceState) {
    state.other_resets.settings_changed();
    state.goal_wakeup.notify_one();
}

/// The store's waits, each with the time its Agent goes on at: the other
/// provider's reset where that comes first.
pub(crate) async fn waits(
    state: &ServiceState,
    now_ms: i64,
) -> Result<Vec<AgentRecoveryWaitV1>, dure_app::DomainStoreErrorV1> {
    let mut waits = state.store.agent_recovery_waits().await?;
    for wait in &mut waits {
        let other = state
            .other_resets
            .ahead(&wait.agent_id, &wait.attempt_id, now_ms);
        if let Some(other) = other {
            wait.resume_at_ms = other.resume_at_ms;
        }
    }
    Ok(waits)
}

/// When an Agent that goes on at `own_ms` by its attempt does so.
pub(crate) fn goes_on_at(
    state: &ServiceState,
    agent_id: &AgentIdV1,
    attempt_id: &str,
    own_ms: Option<i64>,
    now_ms: i64,
) -> Option<i64> {
    own_ms.map(|own_ms| {
        let other = state.other_resets.ahead(agent_id, attempt_id, now_ms);
        other.map_or(own_ms, |other| other.resume_at_ms)
    })
}
