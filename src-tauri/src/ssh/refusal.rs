//! The parts of the refusals this process worded.
//!
//! A refused host key travels as English text with the command that fixes it
//! inside the sentence, through every caller that adds its own context. The
//! app shows it in the person's language with the command on a line of its
//! own, so it asks here for what a text was made of instead of reading the
//! sentence.

use serde::Serialize;
use std::collections::VecDeque;
use std::sync::{Mutex, PoisonError};

/// Why Dure did not log in to a Host.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct HostRefusal {
    /// The name its key is looked up under in known_hosts.
    pub(super) name: String,
    /// Whether it is a host the route to the Host goes through.
    pub(super) jump_host: bool,
    #[serde(flatten)]
    pub(super) reason: Reason,
}

/// `connect` is the whole command that shows the key to accept.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "reason", rename_all = "camelCase")]
pub(super) enum Reason {
    Unknown { connect: String },
    CertificateAuthority { connect: String },
    KnownHostsCommand { connect: String },
    /// The SSH config keeps no known_hosts file to remember a key in.
    NotKept { connect: String },
    Revoked,
    Unreadable { detail: String },
}

/// How many texts are kept. A screen asks right after its request failed.
const KEPT: usize = 64;

/// Each text once, the one worded last at the end.
static WORDED: Mutex<VecDeque<(String, HostRefusal)>> = Mutex::new(VecDeque::new());

/// Keeps what `text` was made of.
pub(super) fn record(text: &str, refusal: HostRefusal) {
    let mut worded = WORDED.lock().unwrap_or_else(PoisonError::into_inner);
    worded.retain(|(known, _)| known != text);
    if worded.len() == KEPT {
        worded.pop_front();
    }
    worded.push_back((text.to_string(), refusal));
}

/// The refusal whose text `message` holds, possibly within a caller's context.
fn find(message: &str) -> Option<HostRefusal> {
    let worded = WORDED.lock().unwrap_or_else(PoisonError::into_inner);
    worded
        .iter()
        .rev()
        .find(|(text, _)| message.contains(text.as_str()))
        .map(|(_, refusal)| refusal.clone())
}

#[tauri::command]
pub(crate) fn ssh_host_refusal(text: String) -> Option<HostRefusal> {
    find(&text)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unknown(name: &str) -> HostRefusal {
        HostRefusal {
            name: name.into(),
            jump_host: false,
            reason: Reason::Unknown { connect: format!("ssh -- {name}") },
        }
    }

    #[test]
    fn a_refusal_is_found_in_the_text_a_caller_put_around_it() {
        record("untrusted: refusal-a.test has no key", unknown("refusal-a.test"));
        let found = find("git: untrusted: refusal-a.test has no key (retried)");
        assert_eq!(found, Some(unknown("refusal-a.test")));
        assert_eq!(find("untrusted: refusal-b.test has no key"), None);
    }

    #[test]
    fn the_app_reads_the_reason_beside_the_name() {
        let mut refusal = unknown("gate");
        refusal.jump_host = true;
        assert_eq!(
            serde_json::to_value(refusal).unwrap(),
            serde_json::json!({
                "name": "gate", "jumpHost": true, "reason": "unknown", "connect": "ssh -- gate",
            })
        );
        let connect = || "ssh -- db".to_string();
        for (reason, parts) in [
            (
                Reason::CertificateAuthority { connect: connect() },
                serde_json::json!({ "reason": "certificateAuthority", "connect": "ssh -- db" }),
            ),
            (
                Reason::KnownHostsCommand { connect: connect() },
                serde_json::json!({ "reason": "knownHostsCommand", "connect": "ssh -- db" }),
            ),
            (
                Reason::NotKept { connect: connect() },
                serde_json::json!({ "reason": "notKept", "connect": "ssh -- db" }),
            ),
            (Reason::Revoked, serde_json::json!({ "reason": "revoked" })),
            (
                Reason::Unreadable { detail: "no file".into() },
                serde_json::json!({ "reason": "unreadable", "detail": "no file" }),
            ),
        ] {
            assert_eq!(serde_json::to_value(reason).unwrap(), parts);
        }
    }
}
