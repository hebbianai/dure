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
use zeroize::Zeroizing;

#[cfg(any(target_os = "ios", target_os = "android"))]
mod native;

#[derive(Deserialize)]
#[serde(
    tag = "op",
    rename_all = "snake_case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum Operation {
    Inspect {
        conversation: String,
        agent_id: String,
        seq: u64,
    },
    Give {
        conversation: String,
        agent_id: String,
        seq: Option<u64>,
        agent: String,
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
    any: String,
    repeated: String,
    once: String,
    until: String,
    give: String,
    give_once: String,
    cancel: String,
    close: String,
    placeholder: String,
    recording: String,
    unprotected: String,
    unavailable: String,
    permission: String,
    full: String,
    settled: String,
    invalid: String,
    command: String,
    folder: String,
}

#[derive(Serialize, PartialEq, Eq)]
#[serde(tag = "result", rename_all = "snake_case")]
pub enum Outcome {
    Held { label: String, source: Source },
    Accepted,
    TakenBack,
    Refused { reason: Refusal },
    Unknown,
    Cancelled,
}

fn refused(reason: Refusal) -> Outcome {
    Outcome::Refused { reason }
}

struct Entry {
    label: Option<String>,
    deadline_ms: Option<i64>,
    value: Zeroizing<Vec<u8>>,
}

type Exchange = Result<Reply, Lost>;

/// Failure after even a partial write is uncertain. A second failed
/// acknowledgement cannot turn that uncertainty into a refusal.
#[derive(Clone, Copy)]
struct Lost;

fn on_stream(stream: &mut (impl Read + Write), token: &str, packet: &Outgoing) -> Exchange {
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
        Ok(Reply::Ready) => {}
        Ok(reply @ Reply::Refused { .. }) => return Ok(reply),
        // A hub predating SecretV1 acknowledges and closes.
        _ => {
            return Ok(Reply::Refused {
                reason: Refusal::Unsupported,
            })
        }
    }
    packet.send(stream).map_err(|_| Lost)?;
    secret::read_reply(stream).map_err(|_| Lost)
}

fn exchange(entry: &HubEntry, packet: &Outgoing) -> Exchange {
    let relay = entry
        .relay_endpoint
        .as_deref()
        .zip(entry.server_id.as_deref());
    let mut stream = hub_client::dial_tls(relay, &entry.fingerprint).map_err(|_| Lost)?;
    on_stream(&mut stream, &entry.token, packet)
}

fn submit(
    submission: Submission,
    bytes: Zeroizing<Vec<u8>>,
    mut send: impl FnMut(&Outgoing) -> Exchange,
) -> Outcome {
    let expected = Header::Give(submission);
    let packet = Outgoing::new(&expected, &bytes);
    drop(bytes);
    let Ok(packet) = packet else {
        return refused(Refusal::InvalidInput);
    };
    let Header::Give(give) = expected else {
        unreachable!()
    };
    for attempt in 0..2 {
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
                return Outcome::Accepted
            }
            Ok(Reply::Refused { reason }) if attempt == 0 => return refused(reason),
            Err(Lost) if attempt == 0 => continue,
            _ => break,
        }
    }
    Outcome::Unknown
}

fn inspect(entry: &HubEntry, conversation: &str, agent_id: &str, seq: Option<u64>) -> Reply {
    let header = Header::Inspect {
        conversation: conversation.into(),
        agent_id: agent_id.into(),
        seq,
    };
    let Ok(packet) = Outgoing::new(&header, &[]) else {
        return Reply::Refused {
            reason: Refusal::InvalidInput,
        };
    };
    exchange(entry, &packet).unwrap_or(Reply::Refused {
        reason: Refusal::TargetUnavailable,
    })
}

fn perform(
    entry: &HubEntry,
    input: Operation,
    prompt: impl FnOnce(&str, &Words, &Reply) -> Result<Option<Entry>, Refusal>,
) -> Outcome {
    let (conversation, agent_id, seq, agent, words) = match input {
        Operation::TakeBack { conversation, seq } => {
            let Ok(packet) = Outgoing::new(&Header::TakeBack { conversation, seq }, &[]) else {
                return refused(Refusal::InvalidInput);
            };
            return match exchange(entry, &packet) {
                Ok(Reply::TakenBack) => Outcome::TakenBack,
                Ok(Reply::Refused { reason }) => refused(reason),
                _ => Outcome::Unknown,
            };
        }
        Operation::Inspect {
            conversation,
            agent_id,
            seq,
        } => {
            return match inspect(entry, &conversation, &agent_id, Some(seq)) {
                Reply::Preview {
                    card: Preview::Held { label, source },
                    ..
                } => Outcome::Held { label, source },
                Reply::Refused { reason } => refused(reason),
                _ => refused(Refusal::SettledCard),
            };
        }
        Operation::Give {
            conversation,
            agent_id,
            seq,
            agent,
            words,
        } => (conversation, agent_id, seq, agent, words),
    };
    let preview = inspect(entry, &conversation, &agent_id, seq);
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
                card: Preview::Offer,
                ..
            },
            None,
        ) => {}
        (Reply::Refused { reason }, _) => {
            let _ = prompt(&agent, &words, &preview);
            return refused(*reason);
        }
        _ => return refused(Refusal::SettledCard),
    }
    let input = match prompt(&agent, &words, &preview) {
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
        None => Lifetime::Once,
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
        perform(&entry, input, |agent, words, preview| {
            if screen != SCREEN.load(Ordering::SeqCst) {
                return Ok(None);
            }
            #[cfg(any(target_os = "ios", target_os = "android"))]
            return native::show(&window, &entry.box_label, agent, words, preview, screen);
            #[cfg(not(any(target_os = "ios", target_os = "android")))]
            {
                let _ = (window, agent, words, preview);
                Err(Refusal::Unsupported)
            }
        })
    })
    .await
    .unwrap_or(Outcome::Unknown)
}

#[cfg(test)]
mod tests;
