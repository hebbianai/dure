//! A native sheet, with no value in either direction of WebView IPC.
//! Each exchange dials the same paired and pinned endpoint afresh. Only
//! an in-flight give can be retried, with the very same padded bytes.
use crate::{hub_client, hub_store::HubEntry};
use dure_hub_protocol::hello::HubRequest;
use dure_hub_protocol::secret::{
    self, Action, Header, Lifetime, Outgoing, Preview, Refusal, Reply, Source, Submission,
};
use ring::rand::{SecureRandom, SystemRandom};
use serde::{Deserialize, Serialize};
use std::io::{Read, Write};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use zeroize::Zeroizing;

mod flight;
use flight::Flight;

#[cfg(any(test, target_os = "ios", target_os = "android"))]
mod native;

#[derive(Deserialize)]
#[serde(
    tag = "op",
    rename_all = "snake_case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum Operation {
    Notice {},
    Told {
        conversation: String,
        seq: u64,
    },
    Inspect {
        #[serde(default)]
        until: bool,
        conversation: String,
        agent_id: String,
        seq: u64,
    },
    Give {
        #[serde(default)]
        until: bool,
        conversation: String,
        agent_id: String,
        seq: Option<u64>,
        words: Box<Words>,
    },
    TakeBack {
        conversation: String,
        seq: u64,
    },
}

/// Only localized copy. The card and the choices it permits come from the
/// pinned connection, never from a stored message or a notification.
#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Words {
    title: String,
    label: String,
    visible: String,
    language: String,
    once: String,
    until: String,
    restart: String,
    once_for: String,
    until_any: String,
    until_for: String,
    invalid_time: String,
    give_until: String,
    give_until_then: String,
    give_once: String,
    cancel: String,
    close: String,
    placeholder: String,
    recording: String,
    unprotected: String,
    elsewhere: String,
    elsewhere_unnamed: String,
    value_short: String,
    value_long: String,
    value_lines: String,
    value_control: String,
    permission: String,
    full: String,
    settled: String,
    command: String,
    folder: String,
}

#[derive(Serialize, PartialEq, Eq)]
#[serde(tag = "result", rename_all = "snake_case")]
pub enum Outcome {
    Held {
        label: String,
        source: Source,
        #[serde(rename = "deadlineMs", skip_serializing_if = "Option::is_none")]
        deadline_ms: Option<i64>,
        #[serde(rename = "nowMs", skip_serializing_if = "Option::is_none")]
        now_ms: Option<i64>,
        #[serde(skip_serializing_if = "std::ops::Not::not")]
        repeated: bool,
    },
    Stopped {
        agent: String,
        label: String,
    },
    Expired,
    Notice {
        notice: Option<secret::Notice>,
    },
    Told,
    Accepted {
        seq: u64,
    },
    TakenBack,
    Refused {
        reason: Refusal,
    },
    Unknown,
    Cancelled,
}

fn refused(reason: Refusal) -> Outcome {
    Outcome::Refused { reason }
}

struct Entry {
    label: Option<String>,
    deadline_ms: Option<i64>,
    value: Arc<Flight>,
}

type Exchange = Result<Reply, Lost>;

/// Failure after even a partial write is uncertain. A second failed
/// acknowledgement cannot turn that uncertainty into a refusal.
#[derive(Clone, Copy)]
struct Lost;

fn on_stream(stream: &mut (impl Read + Write), token: &str, packet: &Flight) -> Exchange {
    match hub_client::handshake_for(stream, token, HubRequest::SecretV1) {
        Ok(_) => {}
        // A clean close before the acknowledgement means the computer
        // removed this pairing. No body was sent on this connection.
        Err(hub_client::HubClientError::Refused) => {
            return Ok(Reply::Refused {
                reason: Refusal::PermissionRequired,
            })
        }
        Err(_) => return Err(Lost),
    }
    match secret::read_reply(stream) {
        Ok(Reply::Ready {}) => {}
        Ok(reply @ Reply::Refused { .. }) => return Ok(reply),
        // A hub predating SecretV1 acknowledges and closes.
        _ => {
            return Ok(Reply::Refused {
                reason: Refusal::Unsupported,
            })
        }
    }
    packet.send(stream)?;
    secret::read_reply(stream).map_err(|_| Lost)
}

fn exchange(entry: &HubEntry, packet: &Flight) -> Exchange {
    let mut stream = packet.connect(entry)?;
    let result = on_stream(&mut stream, &entry.token, packet);
    packet.remaining()?;
    result
}

fn submit(
    submission: Submission,
    packet: Arc<Flight>,
    mut send: impl FnMut(&Flight) -> Exchange,
) -> Outcome {
    let expected = Header::Give(submission);
    if let Err(reason) = packet.prepare(&expected) {
        return refused(reason);
    }
    let Header::Give(give) = expected else {
        unreachable!()
    };
    for attempt in 0..2 {
        if packet.remaining().is_err() {
            break;
        }
        match send(&packet) {
            Ok(Reply::Accepted {
                submission_id,
                conversation,
                seq,
            }) if submission_id == give.submission_id
                && conversation == give.conversation
                && seq != 0
                && !matches!(give.action, Action::Answer { seq: asked } if seq != asked) =>
            {
                return Outcome::Accepted { seq }
            }
            Ok(Reply::Refused { reason }) if attempt == 0 => return refused(reason),
            Err(Lost) if attempt == 0 => continue,
            _ => break,
        }
    }
    Outcome::Unknown
}

fn read(entry: &HubEntry, header: Header) -> Exchange {
    let packet = Flight::start(Zeroizing::default());
    if packet.prepare(&header).is_err() {
        return Ok(Reply::Refused {
            reason: Refusal::InvalidInput,
        });
    }
    exchange(entry, &packet)
}

fn inspect(
    entry: &HubEntry,
    conversation: &str,
    agent_id: &str,
    seq: Option<u64>,
    until: bool,
) -> Reply {
    let header = Header::Inspect {
        conversation: conversation.into(),
        agent_id: agent_id.into(),
        seq,
        until,
    };
    match read(entry, header) {
        Ok(Reply::Preview { until: true, .. }) if !until => Reply::Refused {
            reason: Refusal::UnsupportedLifetime,
        },
        Ok(reply) => reply,
        Err(_) => Reply::Refused {
            reason: Refusal::TargetUnavailable,
        },
    }
}

fn receipt(entry: &HubEntry, header: Header) -> Outcome {
    match read(entry, header) {
        Ok(Reply::TakenBack {}) => Outcome::TakenBack,
        Ok(Reply::Told {}) => Outcome::Told,
        Ok(Reply::Notice { notice }) => Outcome::Notice { notice },
        Ok(Reply::Refused { reason }) => refused(reason),
        _ => Outcome::Unknown,
    }
}

fn perform(
    entry: &HubEntry,
    input: Operation,
    prompt: impl FnOnce(&Words, &Reply) -> Result<Option<Entry>, Refusal>,
) -> Outcome {
    let (conversation, agent_id, seq, until, words) = match input {
        Operation::Give {
            conversation,
            agent_id,
            seq,
            until,
            words,
        } => (conversation, agent_id, seq, until, words),
        Operation::Inspect {
            conversation,
            agent_id,
            seq,
            until,
        } => {
            return match inspect(entry, &conversation, &agent_id, Some(seq), until) {
                Reply::Preview {
                    card:
                        Preview::Held {
                            label,
                            source,
                            deadline_ms,
                            repeated,
                        },
                    now_ms,
                    ..
                } => Outcome::Held {
                    now_ms: deadline_ms.map(|_| now_ms),
                    label,
                    source,
                    deadline_ms,
                    repeated,
                },
                Reply::Preview {
                    agent,
                    card: Preview::Stopped { label },
                    ..
                } => Outcome::Stopped { agent, label },
                Reply::Preview {
                    card: Preview::Expired {},
                    ..
                } => Outcome::Expired,
                Reply::Refused { reason } => refused(reason),
                _ => refused(Refusal::SettledCard),
            };
        }
        Operation::Notice {} => return receipt(entry, Header::Notice {}),
        Operation::Told { conversation, seq } => {
            return receipt(entry, Header::Told { conversation, seq })
        }
        Operation::TakeBack { conversation, seq } => {
            return receipt(entry, Header::TakeBack { conversation, seq })
        }
    };
    let preview = inspect(entry, &conversation, &agent_id, seq, until);
    match (&preview, seq) {
        (
            Reply::Preview {
                card: Preview::Asked { .. },
                ..
            },
            Some(_),
        )
        | (
            Reply::Preview {
                card: Preview::Offer {},
                ..
            },
            None,
        ) => {}
        (Reply::Refused { reason }, _) => {
            let _ = prompt(&words, &preview);
            return refused(*reason);
        }
        _ => return refused(Refusal::SettledCard),
    }
    let input = match prompt(&words, &preview) {
        Ok(Some(input)) => input,
        Ok(None) => return Outcome::Cancelled,
        Err(reason) => return refused(reason),
    };
    let action = match (seq, input.label) {
        (Some(seq), None) => Action::Answer { seq },
        (None, Some(label)) => Action::SendFirst { label },
        _ => return refused(Refusal::InvalidInput),
    };
    let lifetime = match input.deadline_ms {
        None => Lifetime::Once {},
        Some(deadline_ms) if matches!(preview, Reply::Preview { until: true, .. }) => {
            Lifetime::Until { deadline_ms }
        }
        _ => return refused(Refusal::UnsupportedLifetime),
    };
    let mut id = [0u8; 16];
    if SystemRandom::new().fill(&mut id).is_err() {
        return refused(Refusal::TargetUnavailable);
    }
    let give = Submission {
        submission_id: format!("{:032x}", u128::from_be_bytes(id)),
        conversation,
        agent_id,
        action,
        lifetime,
    };
    submit(give, input.value, |packet| exchange(entry, packet))
}

// The phone has one foreground conversation. A slow inspect must never
// present its sheet over the conversation the person switched to.
static SCREEN: AtomicU64 = AtomicU64::new(0);

#[tauri::command]
pub fn hub_secret_leave() {
    SCREEN.fetch_add(1, Ordering::SeqCst);
}

#[tauri::command]
pub async fn hub_secret(
    window: tauri::WebviewWindow,
    app: tauri::AppHandle,
    id: String,
    input: Operation,
) -> Outcome {
    let screen = SCREEN.load(Ordering::SeqCst);
    let Ok(entry) = crate::hub_target(&app, &id) else {
        return refused(Refusal::TargetUnavailable);
    };
    tauri::async_runtime::spawn_blocking(move || {
        perform(&entry, input, |words, preview| {
            if screen != SCREEN.load(Ordering::SeqCst) {
                return Ok(None);
            }
            #[cfg(any(target_os = "ios", target_os = "android"))]
            return native::show(&window, &entry.box_label, words, preview, screen);
            #[cfg(not(any(target_os = "ios", target_os = "android")))]
            {
                let _ = (window, words, preview);
                Err(Refusal::Unsupported)
            }
        })
    })
    .await
    .unwrap_or(Outcome::Unknown)
}

#[cfg(test)]
mod tests;
