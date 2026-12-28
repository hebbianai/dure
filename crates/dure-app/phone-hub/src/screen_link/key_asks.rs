//! A phone's answer to a server key that waits on the person, when the backend
//! hosts the hub: the app that keeps the asks answers it in Rust, with no
//! window (`crate::ssh_key_asks`).
//!
//! The hub's half is [`ScreenKeyAnswers`]; the screen's half is
//! [`answer_key`].

use super::hub::{HubLink, Unanswered};
use super::link_stream::LinkStream;
use super::screen::read_question;
use super::wire::{self, SshKeyAnswerRequest};
use crate::permission::{Asks, PhonePermission};
use crate::roundtrip::ROUND_TRIP_DEADLINE;
use crate::ssh_key_asks::KeyAnswers;
use dure_hub_protocol::frame;
use dure_hub_protocol::ssh_key_ask::{
    self, HubSshKeyAnswerResult, SshKeyAnswer, SshKeyAnswerOutcome,
};
use std::io::Write as _;
use std::sync::Arc;
use std::time::Instant;

const NO_SCREEN: &str = "Dure is not open on this computer, so nothing was trusted.";

/// The attached screen answers. Without one, nothing is trusted.
pub struct ScreenKeyAnswers {
    link: Arc<HubLink>,
}

impl ScreenKeyAnswers {
    #[must_use]
    pub fn new(link: Arc<HubLink>) -> Self {
        Self { link }
    }
}

impl KeyAnswers for ScreenKeyAnswers {
    fn answer(&self, answer: &SshKeyAnswer, permission: &PhonePermission) -> HubSshKeyAnswerResult {
        let asked = self.link.ask(
            wire::SSH_KEY_ANSWER,
            Instant::now() + ROUND_TRIP_DEADLINE,
            Asks::Writes(permission),
            |within_ms| {
                let request = SshKeyAnswerRequest {
                    answer: answer.clone(),
                    within_ms,
                };
                frame::encode(&request, wire::MAX_REQUEST_BYTES)
            },
            wire::MAX_REQUEST_BYTES,
        );
        match asked {
            Ok((result, _stream)) => result,
            Err(Unanswered::NotAsked | Unanswered::Unsupported | Unanswered::MissingCapability) => {
                HubSshKeyAnswerResult::with_advice(SshKeyAnswerOutcome::Refused, NO_SCREEN)
            }
            // The app had it and may have acted: the phone reads the asks
            // again and sees what became of it.
            Err(Unanswered::Lost) => HubSshKeyAnswerResult::new(SshKeyAnswerOutcome::Stale),
        }
    }
}

/// Answer one phone's answer with `answer`, which checks it against the
/// current ask.
pub fn answer_key(
    stream: LinkStream,
    answer: impl FnOnce(&SshKeyAnswer, &PhonePermission) -> HubSshKeyAnswerResult,
) {
    let Some((request, mut stream)) = read_question::<SshKeyAnswerRequest>(stream) else {
        return;
    };
    let permission = stream.permission();
    if let Ok(framed) = ssh_key_ask::encode(&answer(&request.answer, &permission)) {
        let _ = stream.write_all(&framed);
    }
}
