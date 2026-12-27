//! Refused sends to an Agent: its Chat's input, and what the app's composer
//! writes in its terminal. A message that comes in steps from an older client
//! is left out: there a refused step is how the next one is chosen.
//!
//! A Chat's message keeps its ID over its tries, so what became of the first
//! try after a refusal gets a line of its own. A terminal's has none.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, PoisonError};

use dure_app::AgentInputOriginV1;
use serde::Serialize;
use serde_json::Value;

use super::{AskedBy, Refusal, Stage, append, link, reason};
use crate::agent_conversation_api::DELIVER_INPUT_OPERATION;
use crate::{
    BackendDispatchError, BackendRequest, ServiceState, control_plane_release_version, now_ms,
};

/// How many refused messages wait for their next try. The oldest goes first.
const MAX_WAITING: usize = 256;

/// The links of refused messages no later try was seen of, while this backend runs.
static WAITING: Mutex<VecDeque<String>> = Mutex::new(VecDeque::new());

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
enum Became {
    Succeeded,
    Refused,
    Unknown,
}

/// What became of the next try of a refused message.
#[derive(Debug, Serialize)]
struct NextTry {
    at: i64,
    operation: &'static str,
    link: String,
    result: Became,
}

/// A request to send a message, kept until its answer is known.
pub(crate) struct AskedSend {
    link: Option<String>,
    asked_by: AskedBy,
}

impl AskedSend {
    /// None for a request that sends no message.
    pub(super) fn of(request: &BackendRequest) -> Option<Self> {
        let text = |field: &str| request.body.get(field).and_then(Value::as_str);
        match request.operation.as_str() {
            DELIVER_INPUT_OPERATION => Some(Self {
                link: Some(link(&format!(
                    "send\0{}\0{}",
                    text("interactionSessionId")?,
                    text("clientMessageId")?
                ))),
                asked_by: match request.input_origin {
                    Some(AgentInputOriginV1::Person) => AskedBy::Person,
                    _ => AskedBy::Unknown,
                },
            }),
            // Only the app's composer sends text this way.
            "agent_runtime.native.input" => text("text").map(|_| Self {
                link: None,
                asked_by: AskedBy::Person,
            }),
            _ => None,
        }
    }

    /// Writes down that the message was refused, or what became of one that
    /// was refused before. Returns at once.
    pub(super) fn answered(
        self,
        state: &Arc<ServiceState>,
        answer: &Result<Value, BackendDispatchError>,
    ) {
        let (Ok(at), Some(root)) = (now_ms(), state.canonical_descriptor_path.parent()) else {
            return;
        };
        let root = root.to_owned();
        if let Some(reason) = answer.as_ref().err().and_then(reason) {
            if let Some(link) = &self.link {
                wait_for_next_try(link);
            }
            let refusal = Refusal {
                at,
                release: control_plane_release_version(),
                operation: "send",
                stage: match reason.as_str() {
                    "backend_busy" | "recovering" => Stage::Admission,
                    _ => Stage::Delivery,
                },
                reason,
                asked_by: self.asked_by,
                link: self.link,
            };
            tokio::task::spawn_blocking(move || append(&root, at, &refusal));
            return;
        }
        if let (Some(link), Some(result)) = (self.link, became(answer)) {
            if !stop_waiting(&link) {
                return;
            }
            let next = NextTry {
                at,
                operation: "send",
                link,
                result,
            };
            tokio::task::spawn_blocking(move || append(&root, at, &next));
        }
    }
}

/// None for a message withdrawn before a turn took it: nobody tried again.
fn became(answer: &Result<Value, BackendDispatchError>) -> Option<Became> {
    let Ok(answer) = answer else {
        return Some(Became::Unknown);
    };
    match answer.get("delivery").and_then(Value::as_str) {
        Some("started" | "steered" | "queued" | "relaunching") => Some(Became::Succeeded),
        Some("refused") => Some(Became::Refused),
        Some("withdrawn") => None,
        _ => Some(Became::Unknown),
    }
}

fn wait_for_next_try(link: &str) {
    let mut waiting = WAITING.lock().unwrap_or_else(PoisonError::into_inner);
    if waiting.iter().any(|known| known == link) {
        return;
    }
    if waiting.len() == MAX_WAITING {
        waiting.pop_front();
    }
    waiting.push_back(link.to_owned());
}

/// Whether `link` waited for its next try.
fn stop_waiting(link: &str) -> bool {
    let mut waiting = WAITING.lock().unwrap_or_else(PoisonError::into_inner);
    let place = waiting.iter().position(|known| known == link);
    place.and_then(|place| waiting.remove(place)).is_some()
}
