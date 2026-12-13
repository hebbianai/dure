//! The cases behind the sentences this process worded.
//!
//! A rejected host key travels as English text, through callers that add their
//! own context. An app that words the case itself, in the person's language and
//! with each command on a line of its own, asks here what a text was made of.

use super::rejected::RejectedKey;
use std::collections::VecDeque;
use std::sync::{Mutex, PoisonError};

/// How many sentences are kept. A screen asks right after its request failed.
const KEPT: usize = 64;

/// Each sentence once, the one worded last at the end.
static WORDED: Mutex<VecDeque<(String, RejectedKey)>> = Mutex::new(VecDeque::new());

impl RejectedKey {
    /// [`Self::sentence`], kept so that [`Self::in_text`] finds the case again.
    #[must_use]
    pub fn advice(&self) -> String {
        let sentence = self.sentence();
        let mut worded = WORDED.lock().unwrap_or_else(PoisonError::into_inner);
        worded.retain(|(known, _)| *known != sentence);
        if worded.len() == KEPT {
            worded.pop_front();
        }
        worded.push_back((sentence.clone(), self.clone()));
        sentence
    }

    /// The case whose sentence `message` holds, if this process worded it. A
    /// name can end with another one, so the longest sentence is the one.
    #[must_use]
    pub fn in_text(message: &str) -> Option<Self> {
        let worded = WORDED.lock().unwrap_or_else(PoisonError::into_inner);
        worded
            .iter()
            .filter(|(sentence, _)| message.contains(sentence.as_str()))
            .max_by_key(|(sentence, _)| sentence.len())
            .map(|(_, case)| case.clone())
    }
}
