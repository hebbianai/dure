//! Starts that wait for the person to trust their folder, for this hub's own
//! paired phones (`dure_hub_protocol::folder_question`, #3460).
//!
//! The desktop app builds the questions from what its backend holds and
//! publishes them here over the screen link. The hub only keeps them, leaves
//! out what a phone can't show as written, and hands a phone's answer to the
//! app with the phone it came from. The app checks it against the start that
//! waits now, and alone writes trust. Team members never reach any of it:
//! their link answers only team kinds (`team_gate`).

use super::permission::PhonePermission;
use super::shown_text::is_shown_word;
use dure_hub_protocol::catalog::HubCatalog;
use dure_hub_protocol::folder_question::{
    FolderAnswer, FolderAnswerOutcome, HubFolderAnswerResult, HubFolderQuestion,
    MAX_FOLDER_QUESTION_NAME_CODE_POINTS, MAX_FOLDER_QUESTION_PATH_BYTES, MAX_FOLDER_QUESTIONS,
};
use dure_provider_hooks::native_approval::is_drawn_as_written;
use serde::{Deserialize, Serialize};
use std::sync::{Arc, Mutex, MutexGuard};

/// The paired phone that answered, from this hub's own list of them.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AnsweringPhone {
    pub device_id: String,
    pub label: String,
}

/// Who answers a phone's [`FolderAnswer`]: the desktop app, which writes trust.
pub trait FolderAnswers: Send + Sync {
    /// `permission` is asked right before trust is written or a start ended.
    fn answer(
        &self,
        answer: &FolderAnswer,
        phone: &AnsweringPhone,
        permission: &PhonePermission,
    ) -> HubFolderAnswerResult;
}

/// The questions the desktop app published last, as a phone may see them.
#[derive(Default)]
pub struct FolderQuestionState(Mutex<Vec<HubFolderQuestion>>);

impl FolderQuestionState {
    fn held(&self) -> MutexGuard<'_, Vec<HubFolderQuestion>> {
        self.0.lock().unwrap_or_else(|error| error.into_inner())
    }

    /// Replace the whole: the app publishes every question each time.
    pub fn set(&self, published: Vec<HubFolderQuestion>) {
        *self.held() = published
            .into_iter()
            .filter_map(shown)
            .take(MAX_FOLDER_QUESTIONS)
            .collect();
    }

    /// The app is gone: no question may be answered through this hub.
    pub fn clear(&self) {
        self.held().clear();
    }

    #[must_use]
    pub fn get(&self) -> Vec<HubFolderQuestion> {
        self.held().clone()
    }

    /// Whether `answer` is to a question served now. One whose account is gone
    /// can only be ended.
    fn serves(&self, answer: &FolderAnswer) -> bool {
        self.held().iter().any(|question| {
            question.operation_id == answer.operation_id
                && question.folder == answer.folder
                && question.provider_id == answer.provider_id
                && question.account == answer.account
                && !(answer.trust && question.account_gone)
        })
    }
}

/// The questions a hub serves and who answers them.
#[derive(Clone)]
pub struct FolderQuestions {
    state: Arc<FolderQuestionState>,
    answers: Arc<dyn FolderAnswers>,
}

impl FolderQuestions {
    #[must_use]
    pub fn new(state: Arc<FolderQuestionState>, answers: Arc<dyn FolderAnswers>) -> Self {
        Self { state, answers }
    }

    /// Put the questions in a phone's catalog. The hub takes an answer while
    /// it has a question to answer.
    pub fn serve(&self, catalog: &mut HubCatalog) {
        catalog.folder_questions = self.state.get();
        catalog.folder_answer = !catalog.folder_questions.is_empty();
    }

    /// The answer of `phone`. One to no question this hub serves now is stale
    /// before it reaches the app, which checks it again.
    #[must_use]
    pub fn answer(
        &self,
        answer: &FolderAnswer,
        phone: &AnsweringPhone,
        permission: &PhonePermission,
    ) -> HubFolderAnswerResult {
        if !self.state.serves(answer) {
            return HubFolderAnswerResult::new(FolderAnswerOutcome::Stale);
        }
        self.answers.answer(answer, phone, permission)
    }
}

/// The question as a phone may show it, or None when its folder, its Agent,
/// its schedule or who asked can't be shown whole and as written: the person then answers it on
/// the computer. The ID stands for a provider's or an account's name that
/// can't be.
fn shown(question: HubFolderQuestion) -> Option<HubFolderQuestion> {
    let whole = question.folder.len() <= MAX_FOLDER_QUESTION_PATH_BYTES
        && is_shown_line(&question.folder)
        && std::iter::once(&question.agent_name)
            .chain(&question.asked_by)
            .chain(&question.schedule)
            .all(|name| is_shown_name(name));
    let named = [&question.operation_id, &question.provider_id]
        .into_iter()
        .chain(&question.account)
        .all(|text| is_shown_word(text));
    (whole && named).then(|| HubFolderQuestion {
        provider_name: question.provider_name.filter(|name| is_shown_name(name)),
        account_name: question.account_name.filter(|name| is_shown_name(name)),
        ..question
    })
}

fn is_shown_line(text: &str) -> bool {
    !text.contains('\n') && is_drawn_as_written(text)
}

fn is_shown_name(name: &str) -> bool {
    !name.trim().is_empty()
        && name.chars().count() <= MAX_FOLDER_QUESTION_NAME_CODE_POINTS
        && is_shown_line(name)
}

#[cfg(test)]
#[path = "folder_questions_tests.rs"]
mod tests;
