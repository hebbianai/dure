//! The rules a paired phone's Chat is answered by, wherever its agent runs.
//!
//! Two sides answer the phone's conversation requests: the desktop hub for
//! its own sessions (`src-tauri/src/hub/conversation.rs`), and
//! `hmux mobile-gateway` on a server the phone reaches over SSH
//! (`hmux/crates/hmux-cli/src/mobile_gateway/conversation.rs`). Both decide on
//! one bounded inspection of the session's Hmux Host and answer in the
//! `dure_hub_protocol::conversation` shape, so the phone draws both alike.
//! What they must agree on lives here once:
//!
//! - **Which sessions serve a chat** ([`serves_conversation`]): managed
//!   Claude Code and Codex agents.
//! - **What an inspection proves** ([`health_refusal`]): only an exited
//!   session is not running, and a Host that did not answer in time is worth
//!   asking again.
//! - **What the Host observed** ([`ObservedAgent::from_host`]): only the
//!   facts of the agent's current terminal epoch.
//! - **The transcript answer** ([`transcript_answer`]): `unchanged` while the
//!   turns are the same, what was appended or the newest messages otherwise,
//!   fitted to the largest document the side's carrier frames.
//! - **A phone's follow** ([`follow_observed`], [`FollowedStream`]): the
//!   observed conversation's transcript, followed through the one registry,
//!   and what a server's stream of answers writes for each watch signal.
//!
//! - **A picture pasted into a session's terminal** ([`paste`]): the order
//!   it is checked in, and how it is saved and given to the session.
//!
//! Each side keeps its own routing and fence checks, the reader it passes in
//! (where its providers keep their transcripts), and what it writes: the
//! desktop's prompts, approval answers and background work stay there.

mod attached_picture;
mod follow;
mod observed;
pub mod paste;
mod transcript;

pub use attached_picture::{
    ATTACHED_PICTURES_BUDGET, Picture, attached_pictures_answer, each_attached_picture,
    read_attached_picture,
};
pub use dure_provider_transcript::hub::{EntryReads, InboxWakes};
pub use follow::{FOLLOW_PACE, FollowRefusal, FollowStep, FollowedStream, follow_observed};
pub use observed::{
    ObservedAgent, ObservedConversation, ObservedRuntime, health_refusal, serves_conversation,
};
pub use transcript::transcript_answer;

#[cfg(test)]
mod test_support;
