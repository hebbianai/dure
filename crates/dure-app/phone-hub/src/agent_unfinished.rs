//! Unfinished-agent notices served to paired phones (#4859): what this box's
//! backend reports for local terminal and Chat agents, and durable per-episode
//! dismissal ("It's fine") via `DismissUnfinishedV1`.
//!
//! # Who decides
//!
//! This box's backend ([`AgentUnfinishedNotices`]). Screen-published layouts
//! never supply `unfinished`, so any incoming value is cleared before local
//! rows are populated from the backend.
//!
//! # Who may
//!
//! Any paired phone that may write to agents may dismiss an episode; the
//! permission ([`PhonePermission`]) is checked right before persisting.

use crate::permission::PhonePermission;
use dure_hub_protocol::agent_unfinished::{DismissUnfinishedOutcome, HubDismissUnfinishedResult};
use dure_hub_protocol::catalog::{HubCatalog, SessionUnfinished};
use std::collections::{BTreeSet, HashMap};
use std::time::Duration;

/// How long a catalog read waits for this box's unfinished list.
pub const LIST_BUDGET: Duration = Duration::from_secs(2);

/// How long a dismissal waits for the backend's store.
pub const DISMISS_BUDGET: Duration = Duration::from_secs(5);

/// This box's backend side for unfinished-agent notices.
pub trait AgentUnfinishedNotices: Send + Sync {
    /// Active unfinished notices by agent id within `within`. Empty when the
    /// backend cannot answer in time.
    fn list(&self, agent_ids: &[String], within: Duration) -> HashMap<String, SessionUnfinished>;

    /// Durably dismisses `(agent_id, episode)`, checking `permission` right
    /// before writing.
    fn dismiss(
        &self,
        agent_id: &str,
        episode: &str,
        within: Duration,
        permission: &PhonePermission,
    ) -> DismissUnfinishedOutcome;
}

/// Populates `presentation.unfinished` on this box's own terminal and Chat
/// rows from `notices`, clearing any value supplied by a screen layout first.
pub fn present(
    catalog: &mut HubCatalog,
    notices: Option<&dyn AgentUnfinishedNotices>,
    local: impl Fn(&str) -> bool,
) {
    let mut ids = BTreeSet::new();
    for session in &mut catalog.sessions {
        if let Some(presentation) = session.presentation.as_mut() {
            presentation.unfinished = None;
            if local(&session.box_id)
                && let Some(agent_id) = &presentation.agent_id
            {
                ids.insert(agent_id.clone());
            }
        }
    }
    for chat in &mut catalog.chat_sessions {
        if let Some(presentation) = chat.presentation.as_mut() {
            presentation.unfinished = None;
        }
        // `mark_read` names the chat agents this box's own backend runs.
        if chat.mark_read && local(&chat.box_id) {
            ids.insert(chat.agent_id.clone());
        }
    }
    let Some(notices) = notices.filter(|_| !ids.is_empty()) else {
        return;
    };
    let agent_ids: Vec<String> = ids.into_iter().collect();
    let listed = notices.list(&agent_ids, LIST_BUDGET);
    if listed.is_empty() {
        return;
    }
    for session in &mut catalog.sessions {
        if !local(&session.box_id) {
            continue;
        }
        let Some(presentation) = session.presentation.as_mut() else {
            continue;
        };
        let Some(agent_id) = presentation.agent_id.as_deref() else {
            continue;
        };
        if let Some(entry) = listed.get(agent_id) {
            presentation.unfinished = Some(SessionUnfinished {
                dismissable: true,
                ..entry.clone()
            });
        }
    }
    for chat in &mut catalog.chat_sessions {
        if !chat.mark_read || !local(&chat.box_id) {
            continue;
        }
        if let Some(entry) = listed.get(&chat.agent_id) {
            let presentation = chat.presentation.get_or_insert_default();
            presentation
                .agent_id
                .get_or_insert_with(|| chat.agent_id.clone());
            presentation.unfinished = Some(SessionUnfinished {
                dismissable: true,
                ..entry.clone()
            });
        }
    }
}

/// Dismisses the unfinished episode a phone named.
pub fn answer(
    notices: Option<&dyn AgentUnfinishedNotices>,
    agent_id: &str,
    episode: &str,
    permission: &PhonePermission,
) -> HubDismissUnfinishedResult {
    HubDismissUnfinishedResult::new(match notices {
        Some(notices) => notices.dismiss(agent_id, episode, DISMISS_BUDGET, permission),
        None => DismissUnfinishedOutcome::Unavailable,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::server::{CatalogSource, HubServices};
    use crate::test_hub::{BOX_ID, NoSessions, TestHub};
    use dure_hub_protocol::agent_chat::HubChatSession;
    use dure_hub_protocol::agent_unfinished::{self as wire, DismissUnfinishedOutcome};
    use dure_hub_protocol::catalog::{self, SessionPresentation, SessionUnfinishedWorktree};
    use dure_hub_protocol::hello::HubRequest;
    use std::sync::Arc;

    struct StubUnfinished;

    impl AgentUnfinishedNotices for StubUnfinished {
        fn list(&self, agent_ids: &[String], _: Duration) -> HashMap<String, SessionUnfinished> {
            let mut out = HashMap::new();
            for id in agent_ids {
                if id == "term-1" {
                    out.insert(
                        id.clone(),
                        SessionUnfinished {
                            episode: "ep-term-1".into(),
                            trigger: "stopped".into(),
                            worktree: Some(SessionUnfinishedWorktree {
                                uncommitted_files: 2,
                                unpushed_commits: 0,
                                branch: None,
                            }),
                            cause: None,
                            last_sentence: Some("Stopped before committing.".into()),
                            observed_at_ms: 1_700_000_000_000,
                            dismissable: false,
                        },
                    );
                } else if id == "chat-1" {
                    out.insert(
                        id.clone(),
                        SessionUnfinished {
                            episode: "ep-chat-1".into(),
                            trigger: "rested".into(),
                            worktree: None,
                            cause: Some("cut_off".into()),
                            last_sentence: None,
                            observed_at_ms: 1_700_000_000_001,
                            dismissable: false,
                        },
                    );
                }
            }
            out
        }

        fn dismiss(
            &self,
            agent_id: &str,
            episode: &str,
            _: Duration,
            permission: &PhonePermission,
        ) -> DismissUnfinishedOutcome {
            if !permission.holds() {
                return DismissUnfinishedOutcome::Refused;
            }
            if agent_id == "term-1" && episode == "ep-term-1" {
                DismissUnfinishedOutcome::Dismissed
            } else {
                DismissUnfinishedOutcome::Refused
            }
        }
    }

    struct Rows;

    impl CatalogSource for Rows {
        fn catalog(&self) -> HubCatalog {
            let stale = SessionUnfinished {
                episode: "stale".into(),
                trigger: "ended".into(),
                worktree: None,
                cause: Some("no_completed_turn".into()),
                last_sentence: None,
                observed_at_ms: 1_700_000_000_000,
                dismissable: true,
            };
            let row = |box_id: &str, agent_id: &str| {
                let mut entry =
                    crate::catalog::entry_from(&crate::test_hub::descriptor(), box_id, "Box", None);
                entry.presentation = Some(SessionPresentation {
                    agent_id: Some(agent_id.into()),
                    unfinished: Some(stale.clone()),
                    ..SessionPresentation::default()
                });
                entry
            };
            HubCatalog {
                sessions: vec![
                    row(BOX_ID, "term-1"),
                    row(BOX_ID, "clean-1"),
                    row("remote-box", "term-1"),
                ],
                chat_sessions: vec![
                    HubChatSession {
                        agent_id: "chat-1".into(),
                        provider_id: "claude".into(),
                        display_title: Some("Chat One".into()),
                        presentation: Some(SessionPresentation {
                            unfinished: Some(stale.clone()),
                            ..SessionPresentation::default()
                        }),
                        box_id: BOX_ID.into(),
                        box_label: "Box".into(),
                        watch: true,
                        mark_read: true,
                        runs_on: None,
                    },
                    HubChatSession {
                        agent_id: "chat-1".into(),
                        provider_id: "claude".into(),
                        display_title: Some("Other Backend Chat".into()),
                        presentation: Some(SessionPresentation {
                            unfinished: Some(stale.clone()),
                            ..SessionPresentation::default()
                        }),
                        box_id: BOX_ID.into(),
                        box_label: "Box".into(),
                        watch: true,
                        mark_read: false,
                        runs_on: None,
                    },
                    HubChatSession {
                        agent_id: "chat-1".into(),
                        provider_id: "claude".into(),
                        display_title: Some("Remote Chat".into()),
                        presentation: Some(SessionPresentation {
                            unfinished: Some(stale),
                            ..SessionPresentation::default()
                        }),
                        box_id: "remote-box".into(),
                        box_label: "Remote".into(),
                        watch: false,
                        mark_read: false,
                        runs_on: None,
                    },
                ],
                ..NoSessions.catalog()
            }
        }
    }

    #[test]
    fn unfinished_is_served_only_for_local_rows_and_clears_screen_values() {
        let hub = TestHub::start(|services| {
            HubServices {
                source: Arc::new(Rows),
                ..services
            }
            .serving_unfinished(Arc::new(StubUnfinished))
        });
        let listed = catalog::read(&mut hub.ask(HubRequest::Catalog)).unwrap();
        let term: Vec<_> = listed
            .sessions
            .into_iter()
            .map(|e| e.presentation.and_then(|p| p.unfinished))
            .collect();
        assert_eq!(
            term[0]
                .as_ref()
                .map(|u| (u.episode.as_str(), u.dismissable)),
            Some(("ep-term-1", true))
        );
        assert_eq!(term[1], None);
        assert_eq!(term[2], None);

        let chat: Vec<_> = listed
            .chat_sessions
            .into_iter()
            .map(|e| e.presentation.and_then(|p| p.unfinished))
            .collect();
        assert_eq!(
            chat[0]
                .as_ref()
                .map(|u| (u.episode.as_str(), u.dismissable)),
            Some(("ep-chat-1", true))
        );
        assert_eq!(chat[1], None);
        assert_eq!(chat[2], None);

        let dismissed = wire::read(&mut hub.ask(HubRequest::DismissUnfinishedV1 {
            agent_id: "term-1".into(),
            episode: "ep-term-1".into(),
        }))
        .unwrap();
        assert_eq!(dismissed.outcome, DismissUnfinishedOutcome::Dismissed);
    }
}
