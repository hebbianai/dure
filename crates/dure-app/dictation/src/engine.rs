use std::path::Path;

use crate::{DictationError, ModelDescriptor, Speech};

/// What was said.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Transcript {
    pub text: String,
    /// The language the engine heard, as its code (`ko`, `en`), when it says.
    pub language: Option<String>,
}

/// One way of turning speech into words. An engine names the models it can
/// run and loads one of them; it does not record, download or keep files.
pub trait Engine: Send + Sync {
    /// Stable across releases: settings and the model directory use it.
    fn id(&self) -> &'static str;
    /// The models this engine runs, the one to use by default first.
    fn models(&self) -> &'static [ModelDescriptor];
    fn load(&self, model: &Path) -> Result<Box<dyn Transcriber>, DictationError>;
}

/// A loaded model. The language is the speaker's to choose by speaking: an
/// implementation detects it and never takes it from the keyboard layout.
pub trait Transcriber: Send {
    fn transcribe(&mut self, speech: &Speech) -> Result<Transcript, DictationError>;
}
