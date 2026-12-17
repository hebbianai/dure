//! A server's transcript, followed while its chat is shown and the agent
//! works (#2006).
//!
//! The stream (`server_conversation::follow`) runs on its own thread for as
//! long as it lasts. Each answer it reads goes to the chat on its channel as
//! it arrives, and `ended` is always the last notice. The stream is held in
//! the phone's one registry of open watches ([`HubWatches`]), so the chat
//! lets go of it through `hub_unwatch` as it lets go of a computer's watch:
//! that interrupts its exec channel, the read ends, and the server's next
//! write finds the channel closed and lets go of the file it followed.

use crate::hub_watch::{HubWatches, StopWatch, WatchNotice};
use crate::CommandError;
use dure_hub_protocol::conversation::HubConversationTranscriptResult;
use hmux_host::local_transport::TransportInterrupt;
use hmux_ssh_transport::SshInterrupt;
use serde::Serialize;
use std::sync::mpsc::SyncSender;
use std::sync::Arc;

/// What the chat hears from a followed transcript: an answer, read on from
/// the one before, or the end.
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(untagged)]
pub enum FollowNotice {
    Answer {
        answer: Box<HubConversationTranscriptResult>,
    },
    Ended(WatchNotice),
}

/// The stream itself: handed what to call with what stops it once it is
/// open, and with each answer, it returns once the stream ended (an error
/// before it opened means it never did).
pub type Follow = Box<
    dyn FnOnce(
            &mut dyn FnMut(StopWatch),
            &mut dyn FnMut(HubConversationTranscriptResult) -> bool,
        ) -> Result<(), CommandError>
        + Send,
>;

/// A server's stream stops by interrupting its exec channel.
pub fn stop_channel(interrupt: Arc<SshInterrupt>) -> StopWatch {
    Box::new(move || {
        interrupt.interrupt();
        true
    })
}

/// Hold `follow` on its own thread, telling `notify` what the chat should
/// hear. Answers once the stream opened, with the id `hub_unwatch` stops it
/// by; fails when it did not open.
pub async fn hold(
    app: tauri::AppHandle,
    notify: impl Fn(FollowNotice) -> bool + Send + 'static,
    follow: Follow,
) -> Result<u64, CommandError> {
    use tauri::Manager;
    let (opened, answer) = std::sync::mpsc::sync_channel(1);
    std::thread::spawn(move || run(&app.state::<HubWatches>(), &opened, &notify, follow));
    tauri::async_runtime::spawn_blocking(move || answer.recv())
        .await
        .ok()
        .and_then(Result::ok)
        .unwrap_or_else(|| {
            Err(CommandError {
                code: "ssh_conversation_follow_failed".into(),
                message: "The follow ended before it said whether it opened".into(),
            })
        })
}

/// Run one stream to its end: say whether it opened on `opened`, each answer
/// on `notify`, and `ended` last once it had opened.
fn run(
    watches: &HubWatches,
    opened: &SyncSender<Result<u64, CommandError>>,
    notify: &dyn Fn(FollowNotice) -> bool,
    follow: Follow,
) {
    let mut watch_id = None;
    let ended = follow(
        &mut |stop| {
            let id = watches.open(stop);
            watch_id = Some(id);
            let _ = opened.send(Ok(id));
        },
        &mut |answer| {
            notify(FollowNotice::Answer {
                answer: Box::new(answer),
            })
        },
    );
    match watch_id {
        Some(id) => {
            watches.forget(id);
            let _ = notify(FollowNotice::Ended(WatchNotice::Ended));
        }
        None => {
            let _ = opened.send(Err(ended.err().unwrap_or_else(|| CommandError {
                code: "ssh_conversation_follow_failed".into(),
                message: "The follow ended before it opened".into(),
            })));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dure_hub_protocol::conversation::ConversationRefusal;
    use std::cell::RefCell;
    use std::sync::atomic::{AtomicBool, Ordering};

    fn answer(detail: &str) -> HubConversationTranscriptResult {
        HubConversationTranscriptResult::refused(ConversationRefusal::Unavailable, detail)
    }

    /// Runs `follow` and says what was heard and whether it opened.
    fn heard(follow: Follow) -> (Vec<FollowNotice>, Result<u64, CommandError>) {
        let watches = HubWatches::default();
        let (opened, said) = std::sync::mpsc::sync_channel(1);
        let notices = RefCell::new(Vec::new());
        run(
            &watches,
            &opened,
            &|notice| {
                notices.borrow_mut().push(notice);
                true
            },
            follow,
        );
        (
            notices.into_inner(),
            said.recv().expect("said whether it opened"),
        )
    }

    /// An open stream says it opened, hands on each answer and ends with
    /// `ended`, which the chat hears last.
    #[test]
    fn an_open_stream_hands_on_each_answer_and_ends_last() {
        let (notices, opened) = heard(Box::new(|opened, each| {
            opened(Box::new(|| true));
            assert!(each(answer("one")));
            assert!(each(answer("two")));
            Ok(())
        }));
        assert!(opened.is_ok());
        assert_eq!(
            notices,
            [
                FollowNotice::Answer {
                    answer: Box::new(answer("one"))
                },
                FollowNotice::Answer {
                    answer: Box::new(answer("two"))
                },
                FollowNotice::Ended(WatchNotice::Ended),
            ]
        );
        assert_eq!(
            serde_json::to_value(&notices[2]).unwrap(),
            serde_json::json!("ended")
        );
        assert!(serde_json::to_value(&notices[0]).unwrap()["answer"].is_object());
    }

    /// A stream that never opened says why, and the chat hears nothing.
    #[test]
    fn a_stream_that_did_not_open_says_why_and_tells_nothing() {
        let (notices, opened) = heard(Box::new(|_, _| {
            Err(CommandError {
                code: "conversation_server_update_required".into(),
                message: "older".into(),
            })
        }));
        assert!(notices.is_empty());
        assert_eq!(
            opened.unwrap_err().code,
            "conversation_server_update_required"
        );
    }

    /// Letting go stops the stream through the registry, once.
    #[test]
    fn letting_go_interrupts_the_stream_once() {
        let watches = HubWatches::default();
        let stopped = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&stopped);
        let id = watches.open(Box::new(move || {
            flag.store(true, Ordering::SeqCst);
            true
        }));
        assert!(watches.stop(id));
        assert!(stopped.load(Ordering::SeqCst));
        assert!(!watches.stop(id), "already stopped");
    }
}
