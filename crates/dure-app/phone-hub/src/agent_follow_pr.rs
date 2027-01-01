//! Whether one of this box's agents follows its pull request (#3272): a fact
//! this box's backend owns (`agent_runtime.follow_checks.*`), so every computer
//! and phone that reaches it reads and changes one record.
//!
//! # Why the hub applies it, not the screen
//!
//! Pull request following lives in the backend store, not on a desktop client's
//! Agent record. So the host whose backend owns the agent lists and sets it
//! itself, with or without a screen, and a full Host's own hub offers it too.
//! An agent another backend runs is not offered here: that computer's own hub
//! offers it, as for `agent_remove`.
//!
//! # What a row says
//!
//! For this box's own agents, only what this backend holds: whether the agent
//! currently follows its pull request (`follow_pull_request`) and whether the
//! phone may switch it (`follow_pull_request` in `agent_settings`, offered only
//! when the agent has a followable branch or is already following so it can be
//! turned off). Its observed pull request can be known without a switch.
//! Rows of other boxes never carry either fact from this hub.

use crate::permission::PhonePermission;
use dure_hub_protocol::agent_setting::HubAgentSettingResult;
use dure_hub_protocol::catalog::{HubCatalog, SessionPresentation, SessionPullRequest};
use std::collections::HashMap;
use std::time::Duration;

/// How long a catalog waits to learn which of this box's agents can follow or
/// currently follow their pull requests.
pub const LIST_BUDGET: Duration = Duration::from_secs(2);

/// The kind a row lists where a phone may switch pull request following.
pub const KIND: &str = "follow_pull_request";

/// What the backend can show in one agent's menu. A missing switch is
/// distinct from a switch that is off.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct PullRequestStatus {
    pub following: Option<bool>,
    pub pull_request: Option<SessionPullRequest>,
}

impl PullRequestStatus {
    fn show(&self, presentation: &mut SessionPresentation) {
        presentation.pull_request.clone_from(&self.pull_request);
        if let Some(following) = self.following {
            presentation.follow_pull_request = following.then_some(true);
            presentation.agent_settings.push(KIND.to_owned());
        }
    }
}

fn clear(presentation: &mut SessionPresentation) {
    presentation.pull_request = None;
    presentation.follow_pull_request = None;
    presentation.agent_settings.retain(|kind| kind != KIND);
}

/// The side that holds this box's agents' pull request following: its backend.
pub trait PullRequestFollows: Send + Sync {
    /// One listing for all the agents, empty when the backend did not answer in time.
    fn statuses(&self, agent_ids: &[&str], within: Duration) -> HashMap<String, PullRequestStatus>;

    /// Turns pull request following on or off within `within`, asking
    /// `permission` right before it writes.
    fn set(
        &self,
        agent_id: &str,
        following: bool,
        within: Duration,
        permission: &PhonePermission,
    ) -> HubAgentSettingResult;
}

/// Say on each row of this box's own agents whether it follows its pull request
/// and offer to switch it when it has a branch to follow or is already
/// following. `local` says which boxes are this host's.
pub fn present(
    catalog: &mut HubCatalog,
    follows: Option<&dyn PullRequestFollows>,
    local: impl Fn(&str) -> bool,
) {
    let mut asked = Vec::new();
    for session in &mut catalog.sessions {
        if let Some(presentation) = session.presentation.as_mut() {
            clear(presentation);
            if local(&session.box_id)
                && let Some(agent_id) = presentation.agent_id.clone()
            {
                asked.push(agent_id);
            }
        }
    }
    for chat in &mut catalog.chat_sessions {
        if let Some(presentation) = chat.presentation.as_mut() {
            clear(presentation);
        }
        // `mark_read` names the chat agents this box's own backend runs; remote
        // chats also carry `THIS_BOX_ID` as `box_id` and must not be asked here.
        if chat.mark_read && local(&chat.box_id) {
            asked.push(chat.agent_id.clone());
        }
    }
    let Some(follows) = follows.filter(|_| !asked.is_empty()) else {
        return;
    };
    let refs: Vec<&str> = asked.iter().map(String::as_str).collect();
    let statuses = follows.statuses(&refs, LIST_BUDGET);
    if statuses.is_empty() {
        return;
    }
    for session in &mut catalog.sessions {
        if local(&session.box_id)
            && let Some(presentation) = session.presentation.as_mut()
            && let Some(agent_id) = presentation.agent_id.as_deref()
            && let Some(status) = statuses.get(agent_id)
        {
            status.show(presentation);
        }
    }
    for chat in &mut catalog.chat_sessions {
        if chat.mark_read
            && local(&chat.box_id)
            && let Some(status) = statuses.get(&chat.agent_id)
        {
            let presentation = chat.presentation.get_or_insert_default();
            presentation
                .agent_id
                .get_or_insert_with(|| chat.agent_id.clone());
            status.show(presentation);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dure_hub_protocol::agent_chat::HubChatSession;

    struct Held {
        timed_out: bool,
    }

    fn pr(number: u64) -> SessionPullRequest {
        SessionPullRequest {
            number,
            url: format!("https://example.org/pull/{number}"),
            state: "open".into(),
            checks_failed: true,
        }
    }

    impl PullRequestFollows for Held {
        fn statuses(
            &self,
            agents: &[&str],
            within: Duration,
        ) -> HashMap<String, PullRequestStatus> {
            assert_eq!(within, LIST_BUDGET);
            assert!(!agents.contains(&"remote-chat"));
            if self.timed_out {
                return HashMap::new();
            }
            [
                (
                    "following".to_owned(),
                    PullRequestStatus {
                        following: Some(true),
                        pull_request: Some(pr(42)),
                    },
                ),
                (
                    "can-follow".to_owned(),
                    PullRequestStatus {
                        following: Some(false),
                        pull_request: Some(pr(43)),
                    },
                ),
                (
                    "pr-only".to_owned(),
                    PullRequestStatus {
                        following: None,
                        pull_request: Some(pr(44)),
                    },
                ),
            ]
            .into()
        }

        fn set(&self, _: &str, _: bool, _: Duration, _: &PhonePermission) -> HubAgentSettingResult {
            HubAgentSettingResult::applied()
        }
    }

    fn said(agent_id: &str, following: bool) -> Option<SessionPresentation> {
        Some(SessionPresentation {
            agent_id: Some(agent_id.into()),
            notifications_muted: Some(true),
            follow_pull_request: following.then_some(true),
            pull_request: Some(pr(99)),
            agent_settings: vec!["notifications_muted".into(), KIND.to_owned()],
            ..SessionPresentation::default()
        })
    }

    #[derive(Debug, PartialEq)]
    struct RowSummary<'a> {
        agent_id: Option<&'a str>,
        muted: Option<bool>,
        following: Option<bool>,
        follow_setting_count: usize,
    }

    fn row_summary(presentation: &Option<SessionPresentation>) -> Option<RowSummary<'_>> {
        presentation.as_ref().map(|p| RowSummary {
            agent_id: p.agent_id.as_deref(),
            muted: p.notifications_muted,
            following: p.follow_pull_request,
            follow_setting_count: p
                .agent_settings
                .iter()
                .filter(|kind| kind.as_str() == KIND)
                .count(),
        })
    }

    #[test]
    fn local_rows_say_what_this_backend_holds_and_remote_rows_strip_it() {
        let terminal = |box_id: &str, agent_id: &str| {
            let descriptor = crate::test_hub::descriptor();
            let mut row = crate::catalog::entry_from(&descriptor, box_id, "Box", None);
            row.presentation = said(agent_id, true);
            row
        };
        let chat =
            |agent_id: &str, own: bool, presentation: Option<SessionPresentation>| HubChatSession {
                runs_on: (!own).then(|| "gate".into()),
                agent_id: agent_id.into(),
                provider_id: "claude".into(),
                display_title: None,
                presentation,
                box_id: "this-laptop".into(),
                box_label: "Box".into(),
                watch: true,
                mark_read: own,
            };
        let mut catalog = HubCatalog {
            boxes: Vec::new(),
            held_hosts: false,
            needs_server_key: false,
            direct_hosts: None,
            chat_sessions: vec![
                chat("following", true, None),
                chat("no-branch", true, None),
                chat("remote-chat", false, said("remote-chat", true)),
            ],
            changes: None,
            hub_catalog_version: dure_hub_protocol::catalog::HUB_CATALOG_VERSION,
            now_unix_ms: None,
            layout: None,
            push_registration: None,
            sessions: vec![
                terminal("this-laptop", "can-follow"),
                terminal("this-laptop", "no-branch"),
                terminal("gate", "no-branch"),
            ],
            unreachable: Vec::new(),
            ssh_key_asks: Vec::new(),
            ssh_key_answer: false,
            folder_questions: Vec::new(),
            server_folder_questions: Vec::new(),
            folder_answer: false,
            personal: None,
            agent_spawn: None,
        };
        // Presenting twice offers it once.
        for _ in 0..2 {
            present(&mut catalog, Some(&Held { timed_out: false }), |box_id| {
                box_id == "this-laptop"
            });
        }
        let listed =
            |p: &Option<SessionPresentation>| p.as_ref().and_then(|p| p.pull_request.clone());
        assert_eq!(listed(&catalog.sessions[0].presentation), Some(pr(43)));
        assert_eq!(listed(&catalog.chat_sessions[0].presentation), Some(pr(42)));
        for row in [
            &catalog.sessions[1].presentation,
            &catalog.sessions[2].presentation,
            &catalog.chat_sessions[2].presentation,
        ] {
            assert_eq!(listed(row), None);
        }
        assert_eq!(
            catalog
                .sessions
                .iter()
                .map(|s| row_summary(&s.presentation))
                .collect::<Vec<_>>(),
            [
                Some(RowSummary {
                    agent_id: Some("can-follow"),
                    muted: Some(true),
                    following: None,
                    follow_setting_count: 1,
                }),
                Some(RowSummary {
                    agent_id: Some("no-branch"),
                    muted: Some(true),
                    following: None,
                    follow_setting_count: 0,
                }),
                // Remote terminal row strips follow_pull_request while keeping other settings.
                Some(RowSummary {
                    agent_id: Some("no-branch"),
                    muted: Some(true),
                    following: None,
                    follow_setting_count: 0,
                }),
            ]
        );
        assert_eq!(
            catalog
                .chat_sessions
                .iter()
                .map(|c| row_summary(&c.presentation))
                .collect::<Vec<_>>(),
            [
                Some(RowSummary {
                    agent_id: Some("following"),
                    muted: None,
                    following: Some(true),
                    follow_setting_count: 1,
                }),
                // Unfollowable local chat keeps presentation = None (no empty struct allocated).
                None,
                // Remote chat (`mark_read: false`) strips follow_pull_request while keeping other settings.
                Some(RowSummary {
                    agent_id: Some("remote-chat"),
                    muted: Some(true),
                    following: None,
                    follow_setting_count: 0,
                }),
            ]
        );

        catalog.chat_sessions.push(chat("pr-only", true, None));
        catalog.sessions.push(terminal("gate", "can-follow"));
        present(&mut catalog, Some(&Held { timed_out: false }), |id| {
            id == "this-laptop"
        });
        let only = catalog.chat_sessions[3].presentation.as_ref().unwrap();
        assert_eq!(only.pull_request, Some(pr(44)));
        assert!(only.agent_settings.is_empty());
        assert_eq!(listed(&catalog.sessions[3].presentation), None);

        present(&mut catalog, Some(&Held { timed_out: true }), |id| {
            id == "this-laptop"
        });
        for row in [
            &catalog.sessions[0].presentation,
            &catalog.chat_sessions[0].presentation,
        ] {
            assert_eq!(listed(row), None);
            assert_eq!(row_summary(row).unwrap().follow_setting_count, 0);
        }
    }
}
