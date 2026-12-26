use std::path::Path;

use whisper_rs::{FullParams, SamplingStrategy, WhisperContext, WhisperContextParameters};

use crate::{DictationError, Engine, ModelDescriptor, Speech, Transcriber, Transcript};

/// OpenAI's Whisper run by whisper.cpp: one multilingual model that hears
/// which language is spoken, so Korean and English need no switch.
pub struct WhisperEngine;

/// The models whisper.cpp publishes, with the digests its `models/README.md`
/// lists. The first is the default: the turbo model reads Korean about as
/// well as the full large one at a fraction of its time, and its 5-bit
/// quantization brings 1.5 GiB down to what a person will wait for.
const MODELS: [ModelDescriptor; 1] = [ModelDescriptor {
    id: "large-v3-turbo-q5_0",
    file_name: "ggml-large-v3-turbo-q5_0.bin",
    url: "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-large-v3-turbo-q5_0.bin",
    sha1: "e050f7970618a659205450ad97eb95a18d69c9ee",
    about_bytes: 547 * 1024 * 1024,
}];

/// More threads than this stop helping whisper.cpp and take the machine
/// from the agents that are running on it.
const MOST_THREADS: usize = 8;

impl Engine for WhisperEngine {
    fn id(&self) -> &'static str {
        "whisper"
    }

    fn models(&self) -> &'static [ModelDescriptor] {
        &MODELS
    }

    fn load(&self, model: &Path) -> Result<Box<dyn Transcriber>, DictationError> {
        // whisper.cpp otherwise writes its loading report to the app's stderr.
        whisper_rs::install_logging_hooks();
        let path = model
            .to_str()
            .ok_or_else(|| DictationError::EngineFailed("model path is not UTF-8".into()))?;
        let context = WhisperContext::new_with_params(path, WhisperContextParameters::default())
            .map_err(|error| DictationError::EngineFailed(error.to_string()))?;
        Ok(Box::new(WhisperTranscriber { context }))
    }
}

struct WhisperTranscriber {
    context: WhisperContext,
}

impl Transcriber for WhisperTranscriber {
    fn transcribe(&mut self, speech: &Speech) -> Result<Transcript, DictationError> {
        let failed =
            |error: whisper_rs::WhisperError| DictationError::EngineFailed(error.to_string());
        let mut state = self.context.create_state().map_err(failed)?;
        let mut params = FullParams::new(SamplingStrategy::BeamSearch {
            beam_size: 5,
            patience: -1.0,
        });
        // The language is heard, not told: this is the whole point.
        params.set_language(Some("auto"));
        params.set_translate(false);
        // Each dictation stands alone; what was said before is not a hint.
        params.set_no_context(true);
        params.set_suppress_blank(true);
        params.set_suppress_nst(true);
        params.set_print_special(false);
        params.set_print_progress(false);
        params.set_print_realtime(false);
        params.set_print_timestamps(false);
        let threads = std::thread::available_parallelism()
            .map_or(4, usize::from)
            .min(MOST_THREADS);
        params.set_n_threads(threads as i32);
        state.full(params, speech.samples()).map_err(failed)?;
        let mut text = String::new();
        for segment in state.as_iter() {
            text.push_str(&segment.to_str_lossy().map_err(failed)?);
        }
        let language =
            whisper_rs::get_lang_str(state.full_lang_id_from_state()).map(str::to_string);
        Ok(Transcript { text, language })
    }
}
