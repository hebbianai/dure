//! What the person chose on a phone for an agent of this box that waits to go
//! on by itself after a passing fault (#4529): it goes on now, or stays
//! stopped.
//!
//! # Who decides
//!
//! This box's backend ([`FaultChoices`]), whose account recovery holds the
//! wait. It does what the desktop's two buttons do there
//! (`agent_recovery.fault.settle`) and no more. The request names an attempt,
//! never an agent: the backend knows whose it is, and takes the choice only
//! while that attempt waits.
//!
//! # Who may
//!
//! A phone that may type a prompt to the agent. It is asked again
//! ([`PhonePermission`]) right before the backend is told.

use crate::permission::PhonePermission;
use dure_hub_protocol::catalog::HubCatalog;
use dure_hub_protocol::fault_choice::{FaultChoiceOutcome, HubFaultChoiceResult};
use std::collections::HashMap;
use std::time::Duration;

/// How long a choice waits for the backend's store.
pub const SETTLE_BUDGET: Duration = Duration::from_secs(5);

/// How long a list waits to learn which attempts wait.
pub const WAITING_BUDGET: Duration = Duration::from_secs(2);

/// The side that holds this box's waits after passing faults: its backend.
pub trait FaultChoices: Send + Sync {
    /// The attempt that waits now, by agent id, within `within`. Empty when
    /// it did not answer in time.
    fn waiting(&self, within: Duration) -> HashMap<String, String>;

    /// Settles `attempt_id` while it waits, asking `permission` right before.
    fn settle(
        &self,
        attempt_id: &str,
        go_on: bool,
        within: Duration,
        permission: &PhonePermission,
    ) -> FaultChoiceOutcome;
}

/// Names, on each row that says its agent goes on after a fault, the attempt a
/// phone may settle. Only this box's backend says so, so what a row said
/// before is dropped. `local` says which boxes are this host's.
pub fn present(
    catalog: &mut HubCatalog,
    choices: Option<&dyn FaultChoices>,
    local: impl Fn(&str) -> bool,
) {
    let mut rows = Vec::new();
    for session in &mut catalog.sessions {
        let Some(presentation) = session.presentation.as_mut() else {
            continue;
        };
        if let Some(fault) = presentation.recovery_fault.as_mut() {
            fault.attempt_id = None;
            if local(&session.box_id)
                && let Some(agent_id) = &presentation.agent_id
            {
                rows.push((agent_id, fault));
            }
        }
    }
    let Some(choices) = choices.filter(|_| !rows.is_empty()) else {
        return;
    };
    let mut waiting = choices.waiting(WAITING_BUDGET);
    for (agent_id, fault) in rows {
        fault.attempt_id = waiting.remove(agent_id);
    }
}

/// Settles the attempt a phone named.
pub fn answer(
    choices: Option<&dyn FaultChoices>,
    attempt_id: &str,
    go_on: bool,
    permission: &PhonePermission,
) -> HubFaultChoiceResult {
    HubFaultChoiceResult::new(match choices {
        Some(choices) => choices.settle(attempt_id, go_on, SETTLE_BUDGET, permission),
        None => FaultChoiceOutcome::Unavailable,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::server::{CatalogSource, HubServices};
    use crate::test_hub::{BOX_ID, NoSessions, TestHub};
    use dure_hub_protocol::catalog::{self, SessionPresentation, SessionRecoveryFault};
    use dure_hub_protocol::hello::HubRequest;
    use std::sync::Arc;

    struct Waiting;

    impl FaultChoices for Waiting {
        fn waiting(&self, _: Duration) -> HashMap<String, String> {
            [("cut".to_owned(), "attempt-1".to_owned())].into()
        }

        fn settle(&self, _: &str, _: bool, _: Duration, _: &PhonePermission) -> FaultChoiceOutcome {
            FaultChoiceOutcome::Settled
        }
    }

    /// A hub whose sessions say these waits, as a screen or an older backend
    /// might.
    struct Rows;

    impl CatalogSource for Rows {
        fn catalog(&self) -> HubCatalog {
            let row = |box_id: &str, agent_id: &str, waits: bool| {
                let mut entry =
                    crate::catalog::entry_from(&crate::test_hub::descriptor(), box_id, "Box", None);
                entry.presentation = Some(SessionPresentation {
                    agent_id: Some(agent_id.into()),
                    recovery_fault: waits.then(|| SessionRecoveryFault {
                        attempt_id: Some("stale".into()),
                        ..SessionRecoveryFault::default()
                    }),
                    ..SessionPresentation::default()
                });
                entry
            };
            HubCatalog {
                sessions: vec![
                    row(BOX_ID, "cut", true),
                    row(BOX_ID, "other", true),
                    row("elsewhere", "cut", true),
                    row(BOX_ID, "cut", false),
                ],
                ..NoSessions.catalog()
            }
        }
    }

    /// The list a phone reads names an attempt only by this box's own backend:
    /// not by the screen, nor for an agent of another box, nor for one whose
    /// row doesn't say that it waits.
    #[test]
    fn an_attempt_is_named_only_on_this_boxs_own_waiting_rows() {
        let named = |settles: bool| {
            let hub = TestHub::start(|services| {
                let services = HubServices {
                    source: Arc::new(Rows),
                    ..services
                };
                if settles {
                    services.settling_faults(Arc::new(Waiting))
                } else {
                    services
                }
            });
            let listed = catalog::read(&mut hub.ask(HubRequest::Catalog)).unwrap();
            let faults = listed.sessions.into_iter().map(|entry| {
                let fault = entry.presentation.unwrap().recovery_fault;
                fault.and_then(|fault| fault.attempt_id)
            });
            faults.collect::<Vec<_>>()
        };
        assert_eq!(
            named(true),
            [Some("attempt-1".to_owned()), None, None, None]
        );
        assert_eq!(named(false), [None, None, None, None]);
    }
}
