//! What this backend's account recovery does for its agents, as the hub's
//! rows say it beside their state (`dure_phone_hub::watched_rows`,
//! #1246 S4): where it moves an expired sign-in, and when the same account
//! continues an agent after its usage limit resets or a passing fault
//! (#4529). Beside them, since when an agent rests (#3928), as
//! `agent_runtime.resting.list` says, and whose request is still its lead's to
//! answer (`lead_wait.rs`), and when the limit an agent stopped at resets: a
//! chat agent's (`chat_limits.rs`), and a terminal agent's with the episode it
//! names (#4708). All are the backend's records, not a Host's reading, read as
//! the recovery API lists them (`provider_recovery_api.rs`). The alert watch
//! reads a sign-out's move from the same record, by the same rule and from the
//! same first sight, so a row and its alert agree; like the watch, this does
//! not ask whether this process owns recovery now.

use super::chats::BackendChats;
use super::lead_wait::wait_for_leads;
use crate::ServiceState;
use crate::agent_recovery::{LimitEpisodes, passing_fault};
use dure_app::{AgentRecoveryStore as _, AgentRecoveryWaitV1, AgentSignedOutSwitchV1};
use dure_app_sqlite::SqliteDomainStore;
use dure_hub_protocol::catalog::SessionRecoveryFault;
use dure_phone_hub::host::AgentRecovery;
use dure_phone_hub::row_state::{FaultOver, LimitReached, SignOutMove};
use dure_phone_hub::seats::SessionKey;
use dure_phone_hub::watched_rows::{FaultWait, Recovery, Rest};
use std::collections::HashMap;
use std::time::Duration;

impl AgentRecovery for BackendChats {
    fn read(&self, within: Duration) -> Recovery {
        let Ok(backend) = self.backend() else {
            return Recovery::default();
        };
        // A list that takes long costs only itself.
        let read = async {
            let resting = tokio::time::timeout(within / 2, resting_sessions(&backend.store));
            let leads = wait_for_leads(&backend, within / 2);
            let now_ms = super::alerts::now_ms();
            let recovery = recovery(&backend, now_ms);
            let limits =
                crate::chat_limits::resets(&backend, i64::try_from(now_ms).unwrap_or(i64::MAX));
            let limits = tokio::time::timeout(within / 2, limits);
            let (recovery, resting, leads, limits) = tokio::join!(recovery, resting, leads, limits);
            Recovery {
                resting_sessions: resting.unwrap_or_default(),
                wait_for_leads: leads,
                limit_resets_at_ms: limits.unwrap_or_default(),
                ..recovery
            }
        };
        self.wait(within, read).unwrap_or_default()
    }
}

/// Recovery's records at `now_ms`, by Agent id. A list the store cannot
/// read now is empty.
pub(crate) async fn recovery(state: &ServiceState, now_ms: u64) -> Recovery {
    let now = i64::try_from(now_ms).unwrap_or(i64::MAX);
    let sign_out_moves = state
        .store
        .agent_signed_out_switches(now)
        .await
        .unwrap_or_default()
        .into_iter()
        .map(|switch| (switch.agent_id.as_str().to_owned(), sign_out_move(switch)))
        .collect();
    let waits = state.store.agent_recovery_waits().await;
    let faults_over = match &waits {
        Ok(waits) => faults_over(state, waits, now).await,
        Err(_) => None,
    };
    let mut continues_at_ms = HashMap::new();
    let mut fault_waits = HashMap::new();
    for wait in waits.unwrap_or_default() {
        let agent_id = wait.agent_id.as_str().to_owned();
        if wait.repairs_passing_fault {
            fault_waits.insert(agent_id, fault_wait(state, &wait, now));
        } else if let Ok(at) = u64::try_from(wait.resume_at_ms) {
            continues_at_ms.insert(agent_id, at);
        }
    }
    Recovery {
        sign_out_moves,
        continues_at_ms,
        limits_reached: limits_reached(&state.native_limits, now),
        fault_waits,
        faults_over,
        ..Recovery::default()
    }
}

/// The terminal agents `agent_recovery.waits` lists at a usage limit, each
/// with the episode its limit began (#4708).
fn limits_reached(limits: &LimitEpisodes, now_ms: i64) -> HashMap<String, LimitReached> {
    limits
        .reached(now_ms)
        .into_iter()
        .filter_map(|limit| {
            let reached = LimitReached {
                resets_at_ms: u64::try_from(limit.resets_at_ms).ok()?,
                terminal_epoch: limit.terminal_epoch,
                attention_id: limit.attention_id,
            };
            Some((limit.agent_id.as_str().to_owned(), reached))
        })
        .collect()
}

fn fault_wait(state: &ServiceState, wait: &AgentRecoveryWaitV1, now_ms: i64) -> FaultWait {
    let fault = state.native_limits.fault(&wait.agent_id);
    let unreached = fault.as_ref().is_some_and(|fault| fault.unreached);
    FaultWait {
        continues_at_ms: u64::try_from(wait.resume_at_ms)
            .ok()
            .filter(|_| !unreached && wait.resume_at_ms > now_ms),
        fault: SessionRecoveryFault {
            cause: fault
                .and_then(|fault| fault.cause)
                .map(|cause| cause.as_str().to_owned()),
            attempt_id: None,
        },
    }
}

async fn faults_over(
    state: &ServiceState,
    waits: &[AgentRecoveryWaitV1],
    now_ms: i64,
) -> Option<HashMap<String, FaultOver>> {
    let over = passing_fault::over(state, waits, now_ms).await.ok()?;
    let named = over.into_iter().map(|over| {
        let went_on = over.went_on();
        (
            over.agent_id.as_str().to_owned(),
            FaultOver {
                terminal_epoch: over.terminal_epoch,
                attention_id: over.attention_id,
                went_on,
            },
        )
    });
    Some(named.collect())
}

/// The terminal Sessions whose Agent rests. Empty when the store cannot be
/// read now.
pub(crate) async fn resting_sessions(store: &SqliteDomainStore) -> HashMap<SessionKey, Rest> {
    crate::agent_runtime_resting::listed_sessions(store)
        .await
        .unwrap_or_default()
}

/// The move `switch` lists, as a row's rule reads it.
pub(super) fn sign_out_move(switch: AgentSignedOutSwitchV1) -> SignOutMove {
    SignOutMove {
        terminal_epoch: switch.terminal_epoch,
        moving_attention_id: switch.moving_attention_id,
        stopped_attention_id: switch.stopped_attention_id,
    }
}
