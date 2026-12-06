//! What the hub reaches outside itself, supplied by the process that hosts it.
//!
//! The hub answers a phone from facts about the machine it runs on: this
//! box's Hmux sessions, the provider transcripts its agents write, and the
//! remote boxes it reaches over SSH. Where those facts live, and with which
//! roots, binaries and credentials, is the host's to say: the desktop app
//! answers from its own environment (`desktop_host.rs`), and a host that
//! runs without the app answers from its own validated configuration. So the
//! hub asks through these three seams and never looks anything up itself.

use super::layout::RemoteHost;
use super::watch::Changes;
use crate::conv::transcript_follow::{FollowError, FollowedConversation};
use dure_provider_profile::background_work::BackgroundWorkList;
use dure_provider_profile::transcript::{ActivityPage, ProviderConversationActivity};
use hmux_client::{ClientError, LocalSessionCatalog, SessionDescriptor};
use hmux_ssh_transport::{RemoteCatalogSession, SshExecConfig};
use std::path::PathBuf;
use std::time::Duration;

/// This box's Hmux sessions and processes.
pub trait LocalBox: Send + Sync {
    /// The catalog one of this box's sessions is looked up in.
    fn catalog(&self) -> Result<LocalSessionCatalog, ClientError>;

    /// Every session on this box with its live state, within `budget`.
    fn census(&self, budget: Duration) -> Result<Vec<SessionDescriptor>, String>;

    /// When process `process_id` started, on the wall clock provider records
    /// use. Unknown when this box cannot tell.
    fn process_started_unix_ms(&self, process_id: u32) -> Option<u64>;
}

/// The provider transcripts this box's agents write, wherever their account
/// keeps them.
pub trait ProviderTranscripts: Send + Sync {
    /// One page of a conversation's messages.
    fn activity(
        &self,
        provider: &str,
        conversation_id: &str,
        page: ActivityPage,
    ) -> Result<ProviderConversationActivity, String>;

    /// The file a conversation is read from now.
    fn file(&self, provider: &str, conversation_id: &str) -> Result<PathBuf, String>;

    /// The background work a conversation recorded since `since_unix_ms`.
    fn background_work(
        &self,
        provider: &str,
        conversation_id: &str,
        since_unix_ms: Option<u64>,
    ) -> BackgroundWorkList;

    /// Each write to a conversation's transcript, for as long as the
    /// returned follow is held.
    fn follow(&self, conversation: FollowedConversation) -> Result<Box<dyn Changes>, FollowError>;
}

/// The remote boxes this hub reaches over SSH, with the credentials their
/// hosts were added with.
pub trait RemoteBoxes: Send + Sync {
    /// The sessions on one remote box.
    fn catalog(&self, host: &RemoteHost) -> Result<Vec<RemoteCatalogSession>, String>;

    /// How to run one remote box's `hmux mobile-gateway`.
    fn gateway(&self, host: &RemoteHost, writable: bool) -> Result<SshExecConfig, String>;
}
