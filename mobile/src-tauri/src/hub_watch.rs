//! Being told when what a chat shows changes (#592, #827).
//!
//! While a chat is shown it holds one watch stream to the paired computer:
//! `AgentChatWatchV1` for a chat-owned agent's conversation, and
//! `ConversationWatchV1` for a terminal agent's transcript while it works.
//! The computer writes a frame when it changes and now and then while it does
//! not (`dure_hub_protocol::watch`); this module turns those frames into the
//! two things the chat acts on — read again, or the watch is over — and hands
//! them to the screen on a channel. The chat still reads with its own request,
//! so nothing here carries conversation text.
//!
//! # Stopping
//!
//! The reader blocks on the socket, so stopping a watch shuts the socket down
//! ([`HubWatches::stop`]): the read fails, the reader ends, and the computer
//! notices on its next write and lets go of what it watched. A watch that
//! ends on its own (the computer stopped serving it, the network dropped, the
//! read timed out) says `ended` last, and the chat keeps asking on its
//! interval.
//!
//! A server's followed transcript (`server_follow.rs`) is held in the same
//! registry and stopped the same way, by interrupting its exec channel, so
//! every watch this phone holds stops through `hub_unwatch`.

use crate::hub_client;
use crate::hub_conversation::{self, AgentChatTarget, HubStream, SessionInput};
use crate::CommandError;
use dure_hub_protocol::agent_context::LoadUpdate;
use dure_hub_protocol::hello::HubRequest;
use dure_hub_protocol::watch::WatchSignal;
use dure_hub_protocol::{agent_chat, conversation, personal};
use serde::Serialize;
use std::collections::HashMap;
use std::io::Read;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use tauri::ipc::Channel;
use tauri::Manager;

/// What the chat hears from its watch.
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum WatchNotice {
    /// Read again.
    Changed,
    /// The watch is over. Always the last notice.
    Ended,
    /// A fresh watch resets the previous reading, including on older hubs.
    #[serde(untagged)]
    Load {
        agent_load_v1: bool,
        agent_load: LoadUpdate,
    },
}

/// What stops one open watch: true once it was stopped.
pub type StopWatch = Box<dyn FnOnce() -> bool + Send>;

/// The open watches, each with what stops it.
#[derive(Default)]
pub struct HubWatches {
    last: AtomicU64,
    open: Mutex<HashMap<u64, StopWatch>>,
}

impl HubWatches {
    /// Hold a watch that `stop` stops; the id `hub_unwatch` names it by.
    pub fn open(&self, stop: StopWatch) -> u64 {
        let id = self.last.fetch_add(1, Ordering::AcqRel) + 1;
        self.open
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(id, stop);
        id
    }

    /// Stop a watch. False when it already ended.
    pub fn stop(&self, id: u64) -> bool {
        self.forget(id).is_some_and(|stop| stop())
    }

    /// Let go of a watch that ended on its own.
    pub fn forget(&self, id: u64) -> Option<StopWatch> {
        self.open
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .remove(&id)
    }
}

/// Reads the next frame's signal of one document's watch; `None` once the
/// stream is broken, closed or of another version.
type ReadSignal<S> = fn(&mut S) -> Option<(WatchSignal, LoadUpdate)>;

fn agent_chat_signal<S: Read>(stream: &mut S) -> Option<(WatchSignal, LoadUpdate)> {
    agent_chat::read_watch_event(stream)
        .ok()
        .map(|event| (event.signal, event.agent_load))
}

fn conversation_signal<S: Read>(stream: &mut S) -> Option<(WatchSignal, LoadUpdate)> {
    conversation::read_watch_event(stream)
        .ok()
        .map(|event| (event.signal, event.agent_load))
}

fn personal_signal<S: Read>(stream: &mut S) -> Option<(WatchSignal, LoadUpdate)> {
    personal::read_watch_event(stream)
        .ok()
        .map(|event| (event.signal, LoadUpdate::Same))
}

/// Read a watch until it is over, telling `notify` what the chat should do.
/// `notify` returns false once nobody listens, which stops reading at once;
/// otherwise [`WatchNotice::Ended`] is the last thing it hears.
fn relay<S: Read>(
    stream: &mut S,
    read: ReadSignal<S>,
    load: Option<bool>,
    notify: impl Fn(WatchNotice) -> bool,
) {
    while let Some((signal, update)) = read(stream) {
        if let Some(offered) = load {
            let agent_load = match (offered, update) {
                (true, value @ LoadUpdate::Changed(_)) => value,
                _ if signal == WatchSignal::Watching => LoadUpdate::Changed(None),
                _ => LoadUpdate::Same,
            };
            if !agent_load.unchanged()
                && !notify(WatchNotice::Load {
                    agent_load_v1: offered,
                    agent_load,
                })
            {
                return;
            }
        }
        match signal {
            WatchSignal::Quiet => {}
            WatchSignal::Refused => break,
            // `watching` asks for one read too, and so does a signal a later
            // computer adds: reading again is always safe.
            WatchSignal::Watching | WatchSignal::Changed | WatchSignal::Unknown => {
                if !notify(WatchNotice::Changed) {
                    return;
                }
            }
        }
    }
    let _ = notify(WatchNotice::Ended);
}

/// Open `request`'s watch on the computer behind `id`. Answers once the
/// computer took the request, with the id that stops the watch.
async fn watch(
    app: tauri::AppHandle,
    id: String,
    request: HubRequest,
    read: ReadSignal<HubStream>,
    channel: Channel<WatchNotice>,
) -> Result<u64, CommandError> {
    let handle = app.clone();
    hub_conversation::with_stream(&app, &id, move |mut stream, token| {
        let chat = matches!(
            request,
            HubRequest::AgentChatWatchV1 { .. } | HubRequest::ConversationWatchV1 { .. }
        );
        let ack = hub_client::handshake_for(&mut stream, token, request)
            .map_err(|error| hub_conversation::client_error(&error))?;
        let load = chat.then_some(ack.agent_load_v1);
        let closer = stream.closer().map_err(|error| {
            hub_conversation::client_error(&hub_client::HubClientError::Unreachable(
                error.to_string(),
            ))
        })?;
        let watch_id = handle
            .state::<HubWatches>()
            .open(Box::new(move || closer.close()));
        std::thread::spawn(move || {
            relay(&mut stream, read, load, |notice| {
                channel.send(notice).is_ok()
            });
            handle.state::<HubWatches>().forget(watch_id);
        });
        Ok(watch_id)
    })
    .await
}

/// The chat of a chat-owned agent is shown: be told when it changes. Asked
/// only where the row carries `chat_watch`.
#[tauri::command]
pub async fn hub_agent_chat_watch(
    app: tauri::AppHandle,
    id: String,
    input: AgentChatTarget,
    channel: Channel<WatchNotice>,
) -> Result<u64, CommandError> {
    let request = HubRequest::AgentChatWatchV1 {
        box_id: input.box_id,
        agent_id: input.agent_id,
    };
    watch(app, id, request, agent_chat_signal, channel).await
}

/// The chat of a terminal agent is shown while it works: be told when its
/// transcript grows. Asked only where the row carries `chat_watch`.
#[tauri::command]
pub async fn hub_conversation_watch(
    app: tauri::AppHandle,
    id: String,
    input: SessionInput,
    channel: Channel<WatchNotice>,
) -> Result<u64, CommandError> {
    let request = HubRequest::ConversationWatchV1 {
        box_id: input.box_id,
        workspace_id: input.workspace_id,
        session_id: input.session_id,
    };
    watch(app, id, request, conversation_signal, channel).await
}

/// What agents say to the person is shown: be told when something was said or
/// read. Asked only where the computer's catalog says `personal`.
#[tauri::command]
pub async fn hub_personal_watch(
    app: tauri::AppHandle,
    id: String,
    box_id: String,
    channel: Channel<WatchNotice>,
) -> Result<u64, CommandError> {
    let request = HubRequest::PersonalWatchV1 { box_id };
    watch(app, id, request, personal_signal, channel).await
}

/// The chat no longer wants to be told. False when the watch already ended.
#[tauri::command]
pub fn hub_unwatch(watches: tauri::State<'_, HubWatches>, watch_id: u64) -> bool {
    watches.stop(watch_id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use dure_hub_protocol::agent_chat::{
        encode_watch_event, AgentChatRefusal, HubAgentChatWatchEvent,
    };
    use dure_hub_protocol::conversation::{ConversationRefusal, HubConversationWatchEvent};
    use dure_hub_protocol::personal::{HubPersonalWatchEvent, PersonalFailure};
    use std::cell::RefCell;

    fn frames(signals: &[WatchSignal]) -> Vec<u8> {
        signals
            .iter()
            .flat_map(|signal| {
                encode_watch_event(&HubAgentChatWatchEvent::signal(*signal)).expect("encodes")
            })
            .collect()
    }

    fn heard_as<'a>(incoming: &'a [u8], read: ReadSignal<&'a [u8]>) -> Vec<WatchNotice> {
        let notices = RefCell::new(Vec::new());
        relay(&mut &incoming[..], read, None, |notice| {
            notices.borrow_mut().push(notice);
            true
        });
        notices.into_inner()
    }

    fn heard(incoming: &[u8]) -> Vec<WatchNotice> {
        heard_as(incoming, agent_chat_signal)
    }

    /// A transcript watch reads the conversation document's frames, and a
    /// frame of another document ends it like any unreadable one.
    #[test]
    fn a_transcript_watch_reads_its_own_documents_frames() {
        let mut incoming = Vec::new();
        for event in [
            HubConversationWatchEvent::signal(WatchSignal::Watching),
            HubConversationWatchEvent::signal(WatchSignal::Quiet),
            HubConversationWatchEvent::signal(WatchSignal::Changed),
            HubConversationWatchEvent::refused(ConversationRefusal::ConversationUnknown, "new"),
        ] {
            incoming.extend(conversation::encode_watch_event(&event).expect("encodes"));
        }
        assert_eq!(
            heard_as(&incoming, conversation_signal),
            [
                WatchNotice::Changed,
                WatchNotice::Changed,
                WatchNotice::Ended
            ]
        );
        assert_eq!(
            heard_as(&frames(&[WatchSignal::Changed]), conversation_signal),
            [WatchNotice::Ended]
        );
    }

    #[test]
    fn a_watch_of_what_agents_say_reads_its_own_documents_frames() {
        let mut incoming = Vec::new();
        for event in [
            HubPersonalWatchEvent::signal(WatchSignal::Watching),
            HubPersonalWatchEvent::signal(WatchSignal::Quiet),
            HubPersonalWatchEvent::signal(WatchSignal::Changed),
            HubPersonalWatchEvent::refused(PersonalFailure::Unavailable),
            HubPersonalWatchEvent::signal(WatchSignal::Changed),
        ] {
            incoming.extend(personal::encode_watch_event(&event).expect("encodes"));
        }
        assert_eq!(
            heard_as(&incoming, personal_signal),
            [
                WatchNotice::Changed,
                WatchNotice::Changed,
                WatchNotice::Ended
            ]
        );
        assert_eq!(
            heard_as(&incoming, conversation_signal),
            [WatchNotice::Ended]
        );
    }

    #[test]
    fn quiet_frames_are_not_told_and_the_end_is() {
        use WatchSignal::{Changed, Quiet, Watching};
        assert_eq!(
            heard(&frames(&[Watching, Quiet, Changed, Quiet, Changed])),
            [
                WatchNotice::Changed,
                WatchNotice::Changed,
                WatchNotice::Changed,
                WatchNotice::Ended
            ]
        );
    }

    #[test]
    fn a_refused_watch_ends_and_reads_no_further() {
        let mut incoming = encode_watch_event(&HubAgentChatWatchEvent::refused(
            AgentChatRefusal::Unavailable,
            "no backend",
        ))
        .expect("encodes");
        incoming.extend(frames(&[WatchSignal::Changed]));
        assert_eq!(heard(&incoming), [WatchNotice::Ended]);
    }

    /// An older computer acks the greeting and closes: the watch just ends.
    #[test]
    fn a_closed_or_broken_stream_ends_the_watch() {
        assert_eq!(heard(&[]), [WatchNotice::Ended]);
        let mut cut = frames(&[WatchSignal::Changed]);
        cut.truncate(cut.len() - 1);
        assert_eq!(heard(&cut), [WatchNotice::Ended]);
    }

    #[test]
    fn nobody_listening_stops_the_reader() {
        let notices = RefCell::new(Vec::new());
        let incoming = frames(&[WatchSignal::Watching, WatchSignal::Changed]);
        relay(
            &mut incoming.as_slice(),
            agent_chat_signal,
            None,
            |notice| {
                notices.borrow_mut().push(notice);
                false
            },
        );
        assert_eq!(notices.into_inner(), [WatchNotice::Changed]);
    }

    #[test]
    fn stopping_a_watch_closes_its_connection_once() {
        let (closed, closes) = std::sync::mpsc::channel();
        let watches = HubWatches::default();
        let id = watches.open(Box::new(move || closed.send(()).is_ok()));
        assert!(watches.stop(id));
        assert!(!watches.stop(id), "already stopped");
        assert_eq!(closes.iter().count(), 1);
    }
}

#[cfg(test)]
#[test]
fn both_phone_watches_relay_a_load_clear_once() {
    use dure_hub_protocol::agent_context::LoadUpdate;
    let mut chat = agent_chat::HubAgentChatWatchEvent::signal(WatchSignal::Changed);
    chat.agent_load = LoadUpdate::Changed(None);
    let mut terminal = conversation::HubConversationWatchEvent::signal(WatchSignal::Changed);
    terminal.agent_load = LoadUpdate::Changed(None);
    let chat = agent_chat::encode_watch_event(&chat).unwrap();
    let terminal = conversation::encode_watch_event(&terminal).unwrap();
    for reading in [
        agent_chat_signal(&mut chat.as_slice()),
        conversation_signal(&mut terminal.as_slice()),
    ] {
        assert_eq!(
            reading,
            Some((WatchSignal::Changed, LoadUpdate::Changed(None)))
        );
    }
}
