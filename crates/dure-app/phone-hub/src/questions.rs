//! The questions agents wait on, as the catalog carries them (#2011): what it
//! says of a Host's request ([`question`]), and which it carries when many
//! agents ask at once ([`QuestionWaits::budget`]).

use crate::attention::Reading;
use crate::watched_rows::shown;
use dure_hub_protocol::catalog::HubCatalogEntry;
use dure_hub_protocol::question::{
    SessionAskedQuestion, SessionQuestion, SessionQuestionOption, SessionQuestionRequest,
};
use hmux_session_protocol::{AgentQuestionRequest, AgentRuntimeAttention, AgentRuntimeLifecycle};
use serde::Deserialize as _;
use std::cmp::Reverse;
use std::collections::HashMap;
use std::sync::{Mutex, PoisonError};

/// Most question text one catalog carries, over all its rows.
pub const MAX_CATALOG_TEXT_BYTES: usize = 64 * 1024;

/// What the desktop publishes of the question `reading` holds
/// (`pendingQuestion` in `src/lib/agents/questionRequest.ts`): the agent runs
/// and waits on an answer, and its Host reported a valid request beside it
/// (`reported`, the whole state). The characters that only format text
/// (Unicode Cf) are left out, and with them a question that has nothing else.
/// What only the Host reads, its `dialog` and `drawing`, stays there.
#[must_use]
pub fn question(reading: &Reading, reported: &serde_json::Value) -> Option<SessionQuestion> {
    if reading.lifecycle != AgentRuntimeLifecycle::Running
        || reading.attention != AgentRuntimeAttention::InputRequired
    {
        return None;
    }
    let attention_id = reading.attention_id.clone()?;
    let request = AgentQuestionRequest::deserialize(reported.get("question_request")?)
        .ok()
        .filter(AgentQuestionRequest::is_valid)?;
    let some = |text: &str| (!text.is_empty()).then(|| shown(text));
    let question = SessionQuestion {
        attention_id,
        request: SessionQuestionRequest {
            questions: request
                .questions
                .iter()
                .map(|asked| SessionAskedQuestion {
                    header: some(&asked.header),
                    question: shown(&asked.question),
                    options: asked
                        .options
                        .iter()
                        .map(|option| SessionQuestionOption {
                            label: shown(&option.label),
                            description: some(&option.description),
                        })
                        .collect(),
                    multi_select: asked.multi_select,
                    other_answer: asked.other_answer,
                })
                .collect(),
            dialog_name: request.dialog_name.filter(|name| shown(name) == *name),
        },
    };
    question.is_valid().then_some(question)
}

/// A question as one row holds it: its box, its session and its attention id.
type Wait = (String, String, String);

/// Most waits remembered: as many agents as the hub's other records keep.
const MAX_REMEMBERED: usize = 512;

/// The list a wait was first in, and the last one.
#[derive(Clone, Copy, Debug)]
struct Listed {
    first: u64,
    last: u64,
}

#[derive(Debug, Default)]
struct Waits {
    lists: u64,
    listed: HashMap<Wait, Listed>,
}

/// When this hub first listed each question, counted in lists. No Host dates a
/// question, and a row's activity time is its turn's, which may have started
/// long before the agent asked. A wait is remembered while its row is away, as
/// when its server does not answer, so it does not come back as the newest.
/// Questions new to the same list, as all are to a hub that has just started,
/// go by their rows' activity time.
#[derive(Debug, Default)]
pub struct QuestionWaits(Mutex<Waits>);

impl QuestionWaits {
    /// Leaves `rows` at most [`MAX_CATALOG_TEXT_BYTES`] of question text: the
    /// most recent waits keep theirs, and from the first that does not fit on
    /// the rows go without, as from a computer that predates the field.
    pub fn budget(&self, rows: &mut [HubCatalogEntry]) {
        let mut waits = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        waits.lists += 1;
        let now = waits.lists;
        let mut asking: Vec<_> = rows
            .iter_mut()
            .filter_map(|row| {
                let presentation = row.presentation.as_mut()?;
                let asked = presentation.question.as_ref()?;
                let wait = (
                    row.box_id.clone(),
                    row.session_id.clone(),
                    asked.attention_id.clone(),
                );
                let bytes = asked.text_bytes();
                let listed = waits.listed.entry(wait.clone()).or_insert(Listed {
                    first: now,
                    last: now,
                });
                listed.last = now;
                let recent = Reverse((listed.first, presentation.activity_at));
                Some(((recent, wait), bytes, presentation))
            })
            .collect();
        while waits.listed.len() > MAX_REMEMBERED.max(asking.len()) {
            let oldest = waits.listed.iter().min_by_key(|(_, listed)| listed.last);
            let Some(oldest) = oldest.map(|(wait, _)| wait.clone()) else {
                break;
            };
            waits.listed.remove(&oldest);
        }
        asking.sort_by(|left, right| left.0.cmp(&right.0));
        let mut total = 0;
        for (_, bytes, presentation) in asking {
            total += bytes;
            if total > MAX_CATALOG_TEXT_BYTES {
                presentation.question = None;
            }
        }
    }
}

#[cfg(test)]
#[path = "questions_tests.rs"]
mod tests;
