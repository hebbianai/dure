use std::ffi::c_void;

use whisper_rs::{
    FullParams, SamplingStrategy, WhisperContext, WhisperContextParameters, WhisperSegment,
    WhisperState, WhisperTokenId,
};

use crate::{
    DictationError, Engine, ModelDescriptor, PhraseEnd, Reading, Speech, Stop, Transcriber,
    Transcript, WhisperModel,
    filter::{self, Segment},
};

/// OpenAI's Whisper run by whisper.cpp: a multilingual model that hears
/// which language is spoken, so Korean and English need no switch.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct WhisperEngine {
    model: WhisperModel,
}

impl WhisperEngine {
    pub const fn new(model: WhisperModel) -> Self {
        Self { model }
    }
}

/// More threads than this stop helping whisper.cpp and take the machine
/// from the agents that are running on it.
const MOST_THREADS: usize = 8;

/// Whisper's encoder window length in 16 kHz mono samples (30 seconds).
const WHISPER_CHUNK_SAMPLES: usize = 30 * crate::SPEECH_RATE as usize;

impl Engine for WhisperEngine {
    fn id(&self) -> &'static str {
        "whisper"
    }

    fn model(&self) -> &'static ModelDescriptor {
        self.model.descriptor()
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
        let single_segment = reading == Reading::Preview;
        let no_timestamps = matches!(
            reading,
            Reading::Phrase {
                end: PhraseEnd::Pause,
                ..
            }
        );
        let mut params = match reading {
            Reading::Preview => {
                let mut params = FullParams::new(SamplingStrategy::Greedy { best_of: 1 });
                params.set_temperature_inc(0.0);
                params.set_single_segment(single_segment);
                params
            }
            Reading::Phrase { .. } => {
                let mut params = FullParams::new(SamplingStrategy::BeamSearch {
                    beam_size: 5,
                    patience: -1.0,
                });
                // The pause detector already found the end of this short
                // phrase. Keep timing for long speech and unfinished words.
                params.set_no_timestamps(no_timestamps);
                params
            }
        };
        // For short, ambiguous speech only, use the last language as a tie-breaker.
        let language = if let Reading::Phrase {
            previous_language: Some(ref last),
            ..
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
        let eot = self.context.token_eot();
        let mut segments = Vec::new();
        for segment in state.as_iter() {
            segments.push(Segment {
                text: segment.to_str_lossy().map_err(failed)?.into_owned(),
                no_speech_prob: segment.no_speech_probability(),
                avg_logprob: segment_avg_logprob(&segment, eot),
            });
        }
        let lang_id = state.full_lang_id_from_state();
        // Only probe the cached encoder window when whisper.cpp ran strictly
        // one encoder pass (single_segment or no_timestamps within 30 s); multi-
        // seek timestamped decodes already populate per-window no_speech_prob
        // without `<|notimestamps|>` and overwrite kv_cross on later windows.
        let single_window =
            (single_segment || no_timestamps) && speech.samples().len() <= WHISPER_CHUNK_SAMPLES;
        if !segments.is_empty() && !stop.stopped() && single_window {
            let probed = probe_no_speech_probability(
                &self.context,
                &mut state,
                lang_id,
                no_timestamps,
                threads,
            );
            for segment in &mut segments {
                segment.no_speech_prob = segment.no_speech_prob.max(probed);
            }
        }
        let text = filter::filter_segments(&segments);
        let language = if text.is_empty() {
            None
        } else {
            whisper_rs::get_lang_str(lang_id).map(str::to_string)
        };
        Ok(Transcript { text, language })
    }
}

fn segment_avg_logprob(segment: &WhisperSegment<'_>, eot: WhisperTokenId) -> Option<f32> {
    let mut sum = 0.0f64;
    let mut count = 0usize;
    for index in 0..segment.n_tokens() {
        let Some(token) = segment.get_token(index) else {
            continue;
        };
        let data = token.token_data();
        if data.id < eot && data.plog.is_finite() {
            sum += f64::from(data.plog);
            count += 1;
        }
    }
    (count > 0).then_some((sum / count as f64) as f32)
}

/// Evaluates Whisper's `<|nospeech|>` probability directly on the encoder
/// features already cached in `state` from `state.full(...)`.
///
/// In whisper.cpp, setting `no_timestamps = true` appends `<|notimestamps|>`
/// to the initial prompt before reading `state->logits`, which suppresses the
/// `<|nospeech|>` token and leaves `segment.no_speech_probability()` near zero
/// even on pure silence. Probing `<|sot|>` (OpenAI Whisper's position) and,
/// when `no_timestamps` was set, `<|sot|><|lang|><|transcribe|>` recovers the
/// true probability without re-running the encoder.
fn probe_no_speech_probability(
    context: &WhisperContext,
    state: &mut WhisperState,
    lang_id: i32,
    no_timestamps: bool,
    threads: usize,
) -> f32 {
    let Ok(nosp) = usize::try_from(context.token_nosp()) else {
        return 0.0;
    };
    let sot = context.token_sot();
    let mut best = 0.0f32;
    if state.decode(&[sot], 0, threads).is_ok()
        && let Ok(logits) = state.get_logits()
    {
        best = best.max(filter::softmax_prob(logits, nosp));
        if no_timestamps && context.is_multilingual() && lang_id >= 0 {
            let tail = [context.token_lang(lang_id), context.token_transcribe()];
            if state.decode(&tail, 1, threads).is_ok()
                && let Ok(logits) = state.get_logits()
            {
                best = best.max(filter::softmax_prob(logits, nosp));
            }
        }
    }
    best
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
