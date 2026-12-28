//! A phone's answer to whether a provider may trust a folder: the app that
//! writes the trust answers it in Rust, with no window
//! (`crate::folder_questions`).
//!
//! The hub's half is [`ScreenFolderAnswers`]; the screen's half is
//! [`answer_folder`].

use super::hub::{HubLink, Unanswered};
use super::link_stream::LinkStream;
use super::screen::read_question;
use super::wire::{self, FolderAnswerRequest};
use crate::folder_questions::{AnsweringPhone, FolderAnswers};
use crate::permission::{Asks, PhonePermission};
use crate::roundtrip::ROUND_TRIP_DEADLINE;
use dure_hub_protocol::folder_question::{
    self, FolderAnswer, FolderAnswerOutcome, HubFolderAnswerResult,
};
use dure_hub_protocol::frame;
use std::io::Write as _;
use std::sync::Arc;
use std::time::Instant;

/// The attached screen answers. Without one, nothing is trusted.
pub struct ScreenFolderAnswers {
    link: Arc<HubLink>,
}

impl ScreenFolderAnswers {
    #[must_use]
    pub fn new(link: Arc<HubLink>) -> Self {
        Self { link }
    }
}

impl FolderAnswers for ScreenFolderAnswers {
    fn answer(
        &self,
        answer: &FolderAnswer,
        phone: &AnsweringPhone,
        permission: &PhonePermission,
    ) -> HubFolderAnswerResult {
        let asked = self.link.ask(
            wire::FOLDER_ANSWER,
            Instant::now() + ROUND_TRIP_DEADLINE,
            Asks::Writes(permission),
            |within_ms| {
                let request = FolderAnswerRequest {
                    answer: answer.clone(),
                    phone: phone.clone(),
                    within_ms,
                };
                frame::encode(&request, wire::MAX_REQUEST_BYTES)
            },
            wire::MAX_REQUEST_BYTES,
        );
        match asked {
            Ok((result, _stream)) => result,
            Err(Unanswered::NotAsked | Unanswered::Unsupported | Unanswered::MissingCapability) => {
                HubFolderAnswerResult::new(FolderAnswerOutcome::Refused)
            }
            // The app had it and may have acted.
            Err(Unanswered::Lost) => HubFolderAnswerResult::new(FolderAnswerOutcome::Unconfirmed),
        }
    }
}

/// Answer one phone's answer with `answer`, which checks it against the start
/// that waits now.
pub fn answer_folder(
    stream: LinkStream,
    answer: impl FnOnce(&FolderAnswer, &AnsweringPhone, &PhonePermission) -> HubFolderAnswerResult,
) {
    let Some((request, mut stream)) = read_question::<FolderAnswerRequest>(stream) else {
        return;
    };
    let permission = stream.permission();
    let result = answer(&request.answer, &request.phone, &permission);
    if let Ok(framed) = folder_question::encode(&result) {
        let _ = stream.write_all(&framed);
    }
}
