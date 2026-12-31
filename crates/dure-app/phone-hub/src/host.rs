//! What the hub reaches outside itself, supplied by the process that hosts it.
//!
//! The hub answers a phone from facts about the machine it runs on: this
//! box's Hmux sessions, the provider transcripts its agents write, and the
//! remote boxes it reaches over SSH. Where those facts live, and with which
//! roots, binaries and credentials, is the host's to say: the desktop app
//! answers from its own environment (`desktop_host.rs`), and a host that
//! runs without the app answers from its own validated configuration. So the
//! hub asks through these seams, and is given the transcripts' locations
//! (`dure_agent_transcripts::TranscriptLocations`); it never looks anything
//! up itself.

use super::catalog::HubCatalogEntry;
use super::layout::{ChatAgent, RemoteHost, SidebarLayout};
use super::permission::PhonePermission;
use super::seats::{SessionKey, UnplacedAgent};
use crate::session_file::PasteTarget;
use dure_hub_protocol::offer::HostMachine;
use dure_hub_protocol::prompt_image::PromptImageHeader;
use dure_hub_protocol::session_file::SessionFileResult;
use hmux_client::transport::{FrameWriter, TransportInterrupt};
use hmux_client::{ClientError, LocalSessionCatalog, SessionDescriptor, SessionFence};
use std::collections::HashMap;
use std::io::Read;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// This box's stable id in a phone's lists, whichever process hosts the hub.
///
/// 호스트 이름이 아니다 — 사람은 컴퓨터 이름을 바꾸고, 그때마다 폰의 목록에서
/// 세션이 통째로 다른 상자로 옮겨 간 것처럼 보이면 안 된다. 보여주는 이름만
/// 호스트 이름을 따른다. A phone keeps its routes and its remembered layout under
/// this id, so every host of one identity names its box the same.
pub const THIS_BOX_ID: &str = "this-laptop";

/// 폰의 목록에 이 컴퓨터가 어떤 이름으로 보일지.
#[must_use]
pub fn this_box_label() -> String {
    #[cfg(unix)]
    {
        if let Ok(output) = std::process::Command::new("hostname").arg("-s").output() {
            let name = String::from_utf8_lossy(&output.stdout).trim().to_string();
            if !name.is_empty() {
                return name;
            }
        }
    }
    #[cfg(not(unix))]
    {
        if let Ok(name) = std::env::var("COMPUTERNAME")
            && !name.is_empty()
        {
            return name;
        }
    }
    "This computer".to_string()
}

/// The profile this computer's own backend is known by, to the app and the CLI.
/// A chat agent on another is reached over SSH.
pub const LOCAL_PROFILE: &str = "local";

/// This box's Hmux sessions and processes.
pub trait LocalBox: Send + Sync {
    /// Save a confirmed choice at the person's request, where supported.
    fn remember_resume(&self, _: hmux_client::ResumeChoice) -> bool {
        false
    }

    /// A managed terminal holds the agent lock until the Host answers.
    /// A backend may instead accept the message into its handover queue.
    fn prompt_guard(
        &self,
        _: &crate::conversation::PromptRequest,
        _: &crate::permission::PhonePermission,
    ) -> Result<Box<dyn Send>, dure_hub_protocol::conversation::HubAgentPromptResult> {
        Ok(Box::new(()))
    }

    /// The catalog one of this box's sessions is looked up in.
    fn catalog(&self) -> Result<LocalSessionCatalog, ClientError>;

    /// Every session on this box with its live state, within `budget`.
    fn census(&self, budget: Duration) -> Result<Vec<SessionDescriptor>, String>;

    /// When process `process_id` started, on the wall clock provider records
    /// use. Unknown when this box cannot tell.
    fn process_started_unix_ms(&self, process_id: u32) -> Option<u64>;

    /// Whether this box proves a session's Host and provider gone. A Host
    /// that dies without recording an exit, as every Host does when its
    /// computer restarts, leaves a manifest that still says ready; with this
    /// proof that session has ended, as the desktop shows it. A box that
    /// can't prove it says no, and the session goes as its manifest says.
    fn session_processes_gone(&self, _session: &SessionDescriptor) -> bool {
        false
    }

    /// The conversations this box's host records for its agents, so a
    /// session whose Host ended is still read (#844). A box whose host keeps
    /// none serves no ended session's conversation, and its catalog offers
    /// none (`HubCatalogEntry::last_conversation`).
    fn recorded_conversations(&self) -> Option<&dyn RecordedConversations> {
        None
    }
}

/// The conversation each of this box's agents was on, as its host records
/// it beside the agent's binding to an exact Host generation. The record
/// outlives the Host: once a session ended, no Host reports its
/// conversation, and this is where its last one is read from, read only.
pub trait RecordedConversations: Send + Sync {
    /// The provider conversation the host recorded for the one agent bound
    /// to this exact Host `generation`: none when no one agent is, or its
    /// record names none. An error, with why, when the records could not be
    /// read within the host's own short deadline: then a person may ask
    /// again.
    fn recorded(&self, generation: &SessionFence) -> Result<Option<String>, String>;
}

/// The chat-owned agents this box lists (#562).
///
/// They are not Hmux sessions, so no census finds them: whoever keeps the
/// agents names them. A phone reads and drives only an agent listed here, and
/// only reads one that [ended](ChatAgent::ended).
pub trait ChatAgents: Send + Sync {
    /// Every chat-owned agent a phone may open, beside the sessions `layout`
    /// places, within `within`.
    fn list(&self, layout: &SidebarLayout, within: Duration) -> ListedChats;

    /// The agent with this id, within `within`: a listed one, or one that is
    /// listed only while this host reaches it. One that
    /// [ended](ChatAgent::ended) is only read. An error is an agent that could
    /// not be read, never one that is not there.
    fn find(&self, agent_id: &str, within: Duration) -> Result<Option<ChatAgent>, String>;
}

/// The chat-owned agents that could be read, and why some could not be.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ListedChats {
    pub agents: Vec<ChatAgent>,
    pub unread: Option<String>,
}

/// This box's running agents that no screen placed (#1246).
///
/// The screen seats every agent it knows. A host that outlives the screen
/// also knows agents the screen never saw, such as one started while the app
/// was closed: it names them here, and the hub seats them (`seats.rs`).
pub trait UnplacedAgents: Send + Sync {
    /// The agents among `sessions`, this box's running sessions that no seat
    /// names, and `chats`, the chat-owned agents no seat names, within
    /// `within`. A session that is no agent's current one is left out.
    fn find(
        &self,
        sessions: &[SessionKey],
        chats: &[ChatAgent],
        within: Duration,
    ) -> Vec<UnplacedAgent>;

    /// The names somebody gave those of `agents` this host keeps names of,
    /// within `within`: seats a screen left don't hear of a new one. None
    /// where they can't be read, and by a host whose screen never leaves it.
    fn given_names(&self, _agents: &[String], _within: Duration) -> HashMap<String, String> {
        HashMap::new()
    }
}

/// A host whose screen seats every agent it knows: the desktop app.
pub struct NoUnplacedAgents;

impl UnplacedAgents for NoUnplacedAgents {
    fn find(&self, _: &[SessionKey], _: &[ChatAgent], _: Duration) -> Vec<UnplacedAgent> {
        Vec::new()
    }
}

/// What the backend's account recovery does for this box's terminal agents.
/// It is its own records, which no Host reading holds, so the catalog asks
/// for them as it serves the hub's rows (`watched_rows`).
pub trait AgentRecovery: Send + Sync {
    /// Its records within `within`. Empty when they cannot be read in time:
    /// then nothing moves a sign-out, which waits for a person, and no wait
    /// continues an agent.
    fn read(&self, within: Duration) -> crate::watched_rows::Recovery;
}

/// A host whose screen says what recovery does: the desktop app.
pub struct NoAgentRecovery;

impl AgentRecovery for NoAgentRecovery {
    fn read(&self, _: Duration) -> crate::watched_rows::Recovery {
        crate::watched_rows::Recovery::default()
    }
}

/// The inbox the host keeps its agents' messages in, if it keeps one: a
/// terminal agent's chat names the messages behind Dure's inbox wake
/// (`LocalConversations::naming_wakes_from`). A host without one names none,
/// and the phone says only that a message arrived.
pub use dure_hub_conversation::InboxWakes;

/// One remote box's sessions, as the rows a phone reads, and the account its
/// host reached the box as to read them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ListedBox {
    pub rows: Vec<HubCatalogEntry>,
    /// The user the host logged in as and the host keys it checked the box
    /// against for these rows (#2247). None from a host that does not say,
    /// such as a screen whose Dure predates it.
    pub account: Option<HostMachine>,
}

impl From<Vec<HubCatalogEntry>> for ListedBox {
    /// Rows whose host does not say which account it read them as.
    fn from(rows: Vec<HubCatalogEntry>) -> Self {
        Self {
            rows,
            account: None,
        }
    }
}

/// A gateway's diagnostic stays on this computer. Only a classified server
/// failure can be reported to the phone.
#[derive(Debug)]
pub struct GatewayError {
    pub detail: String,
    pub(crate) failure: Option<dure_hub_protocol::attach::Failure>,
}

impl From<String> for GatewayError {
    fn from(detail: String) -> Self {
        Self {
            detail,
            failure: None,
        }
    }
}

/// The remote boxes this hub's host reaches, with the credentials they were
/// added with. The hub never sees those: it is given rows and open streams.
pub trait RemoteBoxes: Send + Sync {
    /// One remote box's sessions within `within`, as the rows a phone reads,
    /// with the account they were read as. The layout places them afterwards.
    fn catalog(&self, host: &RemoteHost, within: Duration) -> Result<ListedBox, String>;

    /// Open one remote box's `hmux mobile-gateway`, while `permission`
    /// holds.
    fn gateway(
        &self,
        host: &RemoteHost,
        writable: bool,
        permission: &PhonePermission,
    ) -> Result<RemoteGateway, crate::host::GatewayError>;

    /// Whether [`Self::paste`] saves a picture pasted into a session's
    /// terminal on these boxes. The hub's catalog offers it on their rows
    /// (`paste_images`) only then.
    fn takes_pastes(&self) -> bool {
        false
    }

    /// Save `picture`, pasted on a phone into the terminal of the session
    /// `target` names on this box, and give it to that session (#1779): the
    /// path the session's program reads it by, or why not. `image` announced
    /// it, and the hub checked both. Whoever keeps the box's rows names the
    /// session's exact fence from the row the phone pasted from. The answer
    /// is due by `until`, when the phone stops waiting.
    fn paste(
        &self,
        host: &RemoteHost,
        target: &PasteTarget,
        image: &PromptImageHeader,
        picture: &[u8],
        until: Instant,
        permission: &PhonePermission,
    ) -> SessionFileResult {
        let _ = (target, image, picture, until, permission);
        SessionFileResult::refused(format!(
            "This computer cannot paste into the sessions of {}",
            host.name
        ))
    }
}

/// An open `hmux mobile-gateway` on a remote box, whatever carries it.
pub struct RemoteGateway {
    /// The gateway's frames, as the bytes it sent.
    pub reader: Box<dyn Read + Send>,
    /// Takes the phone's frames, each one whole.
    pub writer: Box<dyn FrameWriter>,
    /// Ends the stream, also for a reader that is waiting on it.
    pub interrupt: Arc<dyn TransportInterrupt>,
}

#[cfg(test)]
#[path = "remote_box_fixtures.rs"]
pub(crate) mod remote_box_fixtures;
#[cfg(all(test, unix))]
#[path = "remote_box_tests.rs"]
pub(crate) mod remote_box_tests;

#[cfg(test)]
mod tests {
    /// 호스트 이름을 읽지 못해도 이름이 비지 않아야 한다 — 폰의 목록에서 이름
    /// 없는 상자는 세션이 어디 있는지 말해 주지 못한다.
    #[test]
    fn this_box_always_has_a_name() {
        assert!(!super::this_box_label().is_empty());
    }
}
