use crate::{DictationError, ModelDescriptor, Speech, Stop};

/// What was said.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Transcript {
    pub text: String,
    /// The language the engine heard, as its code (`ko`, `en`), when it says.
    pub language: Option<String>,
}

/// One way of turning speech into words. An engine names the model it
/// runs and loads it; it does not record, download or keep files.
pub trait Engine: Send + Sync {
    /// Stable across releases: the model directory uses it.
    fn id(&self) -> &'static str;
    fn model(&self) -> &'static ModelDescriptor;
    /// Whether this computer can run it at all.
    fn supported(&self) -> bool {
        true
    }
    /// Whether it runs on a graphics chip here.
    fn on_graphics_chip(&self) -> bool {
        false
    }
    /// `model` is the file's content, already checked against its digest.
    fn load(&self, model: &[u8]) -> Result<Box<dyn Transcriber>, DictationError>;
}

/// A clear pause closes a phrase. A brief gap or Stop can cut through a word.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PhraseEnd {
    Pause,
    Cut,
}

/// A quick guess can be replaced. Only a careful reading can be settled.
#[derive(Debug, PartialEq, Eq)]
pub enum Reading {
    Preview,
    Phrase {
        previous_language: Option<String>,
        end: PhraseEnd,
    },
}

/// A loaded model. The language is the speaker's to choose by speaking: an
/// implementation detects it and never takes it from the keyboard layout.
pub trait Transcriber: Send {
    /// Gives up with an error soon after `stop`.
    fn transcribe(
        &mut self,
        speech: &Speech,
        reading: Reading,
        stop: &Stop,
    ) -> Result<Transcript, DictationError>;
}
