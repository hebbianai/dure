use std::ffi::c_void;

use whisper_rs::{FullParams, SamplingStrategy, WhisperContext, WhisperContextParameters};

use crate::{
    DictationError, Engine, ModelDescriptor, Reading, Speech, Stop, Transcriber, Transcript,
};

/// OpenAI's Whisper run by whisper.cpp: one multilingual model that hears
/// which language is spoken, so Korean and English need no switch.
pub struct WhisperEngine;

/// One of the models whisper.cpp publishes, at one revision of its repository.
/// The turbo model reads Korean about as
/// well as the full large one at a fraction of its time, and its 5-bit
/// quantization brings 1.5 GiB down to what a person will wait for.
const MODEL: ModelDescriptor = ModelDescriptor {
    file_name: "ggml-large-v3-turbo-q5_0.bin",
    url: "https://huggingface.co/ggerganov/whisper.cpp/resolve/5359861c739e955e79d9a303bcbc70fb988958b1/ggml-large-v3-turbo-q5_0.bin",
    sha256: "394221709cd5ad1f40c46e6031ca61bce88931e6e088c188294c6d5a55ffa7e2",
    bytes: 574_041_195,
};

/// More threads than this stop helping whisper.cpp and take the machine
/// from the agents that are running on it.
const MOST_THREADS: usize = 8;

impl Engine for WhisperEngine {
    fn id(&self) -> &'static str {
        "whisper"
    }

    fn model(&self) -> &'static ModelDescriptor {
        &MODEL
    }

    /// What .cargo/config.toml builds whisper.cpp for. Without these it would
    /// end the whole app at its first instruction of the kind.
    #[cfg(target_arch = "x86_64")]
    fn supported(&self) -> bool {
        is_x86_feature_detected!("avx2")
            && is_x86_feature_detected!("bmi2")
            && is_x86_feature_detected!("f16c")
            && is_x86_feature_detected!("fma")
    }

    /// Cargo.toml builds it for one on macOS only.
    fn on_graphics_chip(&self) -> bool {
        cfg!(target_os = "macos")
    }

    fn load(&self, model: &[u8]) -> Result<Box<dyn Transcriber>, DictationError> {
        if !self.supported() {
            return Err(DictationError::EngineUnsupported);
        }
        // whisper.cpp otherwise writes its loading report to the app's stderr.
        whisper_rs::install_logging_hooks();
        // Use the fused attention kernel on Apple silicon. It still reads
        // the full window, including when it detects the language.
        let mut params = WhisperContextParameters::default();
        params.flash_attn(cfg!(all(target_os = "macos", target_arch = "aarch64")));
        let context = WhisperContext::new_from_buffer_with_params(model, params)
            .map_err(|error| DictationError::EngineFailed(error.to_string()))?;
        Ok(Box::new(WhisperTranscriber { context }))
    }
}

struct WhisperTranscriber {
    context: WhisperContext,
}

impl Transcriber for WhisperTranscriber {
    fn transcribe(
        &mut self,
        speech: &Speech,
        reading: Reading,
        stop: &Stop,
    ) -> Result<Transcript, DictationError> {
        let failed =
            |error: whisper_rs::WhisperError| DictationError::EngineFailed(error.to_string());
        let mut state = self.context.create_state().map_err(failed)?;
        let threads = std::thread::available_parallelism()
            .map_or(4, usize::from)
            .min(MOST_THREADS);
        let mut params = match reading {
            Reading::Preview => {
                let mut params = FullParams::new(SamplingStrategy::Greedy { best_of: 1 });
                params.set_temperature_inc(0.0);
                params.set_single_segment(true);
                params
            }
            Reading::Phrase { .. } => FullParams::new(SamplingStrategy::BeamSearch {
                beam_size: 5,
                patience: -1.0,
            }),
        };
        // For short, ambiguous speech only, use the last language as a tie-breaker.
        let language = if let Reading::Phrase {
            previous_language: Some(ref last),
        } = reading
            && speech.samples().len() < 3 * crate::SPEECH_RATE as usize
        {
            state
                .pcm_to_mel(speech.samples(), threads)
                .map_err(failed)?;
            let (best, scores) = state.lang_detect(0, threads).map_err(failed)?;
            if scores[best as usize] < 0.5 {
                last.as_str()
            } else {
                whisper_rs::get_lang_str(best).unwrap_or("auto")
            }
        } else {
            "auto"
        };
        params.set_language(Some(language));
        params.set_translate(false);
        // Each dictation stands alone; what was said before is not a hint.
        params.set_no_context(true);
        params.set_suppress_blank(true);
        params.set_suppress_nst(true);
        params.set_print_special(false);
        params.set_print_progress(false);
        params.set_print_realtime(false);
        params.set_print_timestamps(false);
        params.set_n_threads(threads as i32);
        // SAFETY: `stop` outlives `state`, the only one that asks it.
        unsafe {
            let data = std::ptr::from_ref(stop).cast_mut().cast();
            params.set_abort_callback(Some(stopped));
            params.set_abort_callback_user_data(data);
            // Language detection runs a full encoder pass without checking
            // for cancellation. Skip the second pass on an obsolete guess.
            if reading == Reading::Preview {
                params.set_start_encoder_callback(Some(continue_preview));
                params.set_start_encoder_callback_user_data(data);
            }
        }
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

/// Asked by whisper.cpp between its steps, with the `Stop` it was given.
unsafe extern "C" fn stopped(stop: *mut c_void) -> bool {
    // SAFETY: `transcribe` hands over a live `Stop`.
    unsafe { &*stop.cast::<Stop>() }.stopped()
}

unsafe extern "C" fn continue_preview(
    _: *mut whisper_rs::WhisperSysContext,
    _: *mut whisper_rs::WhisperSysState,
    stop: *mut c_void,
) -> bool {
    // SAFETY: Both callbacks share the same live Stop.
    !unsafe { stopped(stop) }
}
