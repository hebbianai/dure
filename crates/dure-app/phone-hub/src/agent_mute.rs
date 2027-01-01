//! Whether the person muted one of this box's agents (#2247): a fact this box's
//! backend holds for every computer and phone that reaches it.
//!
//! # Why the hub applies it, not the screen
//!
//! The mute is the backend's record (`agent_mute.set`), not a field of one
//! desktop client's Agent. So the host whose backend holds it sets it itself,
//! with or without a screen, and a full Host's own hub, which has none, can do
//! it at all.
//!
//! # What a row says
//!
//! What the backend holds, where anybody set it there. Otherwise what the
//! screen last said, as for an agent another backend runs.

use crate::permission::PhonePermission;
use dure_hub_protocol::agent_setting::HubAgentSettingResult;
use dure_hub_protocol::catalog::{HubCatalog, SessionPresentation};
use std::time::Duration;

/// How long setting one waits for the backend's store.
pub const SET_BUDGET: Duration = Duration::from_secs(5);

/// The kind a row lists where a phone may mute its agent.
const KIND: &str = "notifications_muted";

/// The side that holds this box's agents' mutes: its backend.
pub trait AgentMutes: Send + Sync {
    /// Whether `agent_id` is muted, where anybody set that here.
    fn held(&self, agent_id: &str) -> Option<bool>;

    /// Sets it within `within`, asking `permission` right before it writes. `None`
    /// for an agent this backend doesn't run: whoever does is asked instead.
    fn set(
        &self,
        agent_id: &str,
        muted: bool,
        within: Duration,
        permission: &PhonePermission,
    ) -> Option<HubAgentSettingResult>;
}

/// Say on each row of this box's own agents whether it is muted, and offer to
/// change it. `local` says which boxes are this host's.
pub fn present(catalog: &mut HubCatalog, mutes: &dyn AgentMutes, local: impl Fn(&str) -> bool) {
    let say = |presentation: &mut SessionPresentation, agent_id: &str| {
        if let Some(muted) = mutes.held(agent_id) {
            presentation.notifications_muted = Some(muted);
        }
        if !presentation.agent_settings.iter().any(|kind| kind == KIND) {
            presentation.agent_settings.push(KIND.to_owned());
        }
    };
    for session in &mut catalog.sessions {
        if let Some(presentation) = session
            .presentation
            .as_mut()
            .filter(|_| local(&session.box_id))
            && let Some(agent_id) = presentation.agent_id.clone()
        {
            say(presentation, &agent_id);
        }
    }
    for chat in &mut catalog.chat_sessions {
        // `mark_read` names the chat agents this box's own backend runs.
        if chat.mark_read && local(&chat.box_id) {
            say(chat.presentation.get_or_insert_default(), &chat.agent_id);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dure_hub_protocol::agent_chat::HubChatSession;

    /// The backend runs `muted` and `loud`, and nobody ever set `unset`.
    struct Held;

    impl AgentMutes for Held {
        fn held(&self, agent_id: &str) -> Option<bool> {
            match agent_id {
                "muted" => Some(true),
                "loud" => Some(false),
                _ => None,
            }
        }

        fn set(
            &self,
            _: &str,
            _: bool,
            _: Duration,
            _: &PhonePermission,
        ) -> Option<HubAgentSettingResult> {
            None
        }
    }

    /// Each row as the screen last said it: every agent muted.
    fn said(agent_id: &str) -> Option<SessionPresentation> {
        Some(SessionPresentation {
            agent_id: Some(agent_id.into()),
            notifications_muted: Some(true),
            ..SessionPresentation::default()
        })
    }

    #[test]
    fn a_row_says_what_this_hosts_backend_holds_and_otherwise_what_the_screen_said() {
        let terminal = |box_id: &str, agent_id: &str| {
            let descriptor = crate::test_hub::descriptor();
            let mut row = crate::catalog::entry_from(&descriptor, box_id, "Box", None);
            row.presentation = said(agent_id);
            row
        };
        let chat = |agent_id: &str, own: bool| HubChatSession {
            runs_on: None,
            agent_id: agent_id.into(),
            provider_id: "claude".into(),
            display_title: None,
            presentation: None,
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
            // The last one runs on another backend and is listed here too.
            chat_sessions: vec![chat("muted", true), chat("loud", false)],
            changes: None,
            hub_catalog_version: dure_hub_protocol::catalog::HUB_CATALOG_VERSION,
            now_unix_ms: None,
            layout: None,
            push_registration: None,
            sessions: vec![
                terminal("this-laptop", "loud"),
                terminal("this-laptop", "unset"),
                terminal("gate", "loud"),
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
        // Saying it twice offers it once.
        for _ in 0..2 {
            present(&mut catalog, &Held, |box_id| box_id == "this-laptop");
        }
        let row = |presentation: &Option<SessionPresentation>| {
            presentation.as_ref().map(|presentation| {
                (
                    presentation.notifications_muted,
                    presentation.agent_settings.len(),
                )
            })
        };
        let sessions: Vec<_> = catalog
            .sessions
            .iter()
            .map(|session| row(&session.presentation))
            .collect();
        assert_eq!(
            sessions,
            [
                Some((Some(false), 1)),
                Some((Some(true), 1)),
                Some((Some(true), 0)),
            ]
        );
        let chats: Vec<_> = catalog
            .chat_sessions
            .iter()
            .map(|chat| row(&chat.presentation))
            .collect();
        assert_eq!(chats, [Some((Some(true), 1)), None]);
    }
}
