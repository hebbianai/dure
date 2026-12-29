use crate::{Captured, PhraseEnd};

/// The rate speech engines take: 16 kHz, one channel.
pub const SPEECH_RATE: u32 = 16_000;

/// Below this the recording holds no voice: a quiet room's floor, or a muted
/// microphone. An engine asked to read silence writes words nobody said.
const SILENCE_RMS: f32 = 0.002;
/// Voice must rise meaningfully above steady room hum (~8 dB above floor).
const NOISE_MARGIN: f32 = 2.5;
/// Upper bound on adaptive room noise so loud continuous speech or brief peaks
/// never raise the floor into the voice range.
const MAX_NOISE_FLOOR: f32 = 0.02;
/// Frames below this RMS keep `threshold_for_floor(rms) == SILENCE_RMS`, so
/// they can initialize the quiet-room baseline immediately on frame 0.
const QUIET_FLOOR_INIT: f32 = SILENCE_RMS / NOISE_MARGIN;
/// Stationary observation window (1 second) required before initializing or
/// raising the noise floor above [`SILENCE_RMS`].
const STATIONARY_WINDOW_FRAMES: usize = 50;
/// Maximum peak-to-trough RMS ratio within a window to treat it as steady room
/// or fan noise rather than modulated speech.
const STATIONARY_RANGE_RATIO: f32 = 2.5;
const FLOOR_DECAY_ALPHA: f32 = 0.25;
const FLOOR_ATTACK_ALPHA: f32 = 0.05;

const FRAMES_PER_SECOND: usize = 50;
const FRAME_SAMPLES: usize = SPEECH_RATE as usize / FRAMES_PER_SECOND;
/// Consecutive 20 ms frames required to confirm voice onset in `Pause` (40 ms).
/// Rejects single-frame clicks/pops while preserving 40 ms brief-gap resumes.
const MIN_ONSET_FRAMES: usize = 2;
/// Consecutive 20 ms frames required for a clip to count as spoken voice (60 ms).
const MIN_VOICE_FRAMES: usize = 3;

/// Shorter than this is a click on the button, not a word.
pub(crate) const SHORTEST_SPEECH: std::time::Duration = std::time::Duration::from_millis(300);
const SHORTEST_SPEECH_SAMPLES: usize =
    SPEECH_RATE as usize * SHORTEST_SPEECH.as_millis() as usize / 1000;

/// Mono 16 kHz samples in -1..1, the one shape every engine is handed.
#[derive(Debug, Clone, PartialEq)]
pub struct Speech {
    samples: Vec<f32>,
    threshold: f32,
}

impl Speech {
    /// Mixes the channels down, resamples to [`SPEECH_RATE`] and leaves out the
    /// quiet before and after the voice.
    pub fn from_captured(captured: &Captured) -> Self {
        Self::from_captured_with_floor(captured, None)
    }

    pub(crate) fn from_captured_with_floor(captured: &Captured, floor: Option<f32>) -> Self {
        Self::from_frames_with_floor(captured, &captured.samples, floor)
    }

    pub(crate) fn from_prefix_with_floor(
        captured: &Captured,
        end: usize,
        floor: Option<f32>,
    ) -> Self {
        Self::from_frames_with_floor(captured, &captured.samples[..end], floor)
    }

    fn mono_16k(captured: &Captured, frames: &[f32]) -> Vec<f32> {
        let channels = usize::from(captured.channels.max(1));
        let mono: Vec<f32> = frames
            .chunks_exact(channels)
            .map(|frame| frame.iter().sum::<f32>() / channels as f32)
            .collect();
        resample(&mono, captured.sample_rate, SPEECH_RATE)
    }

    pub(crate) fn from_frames_with_floor(
        captured: &Captured,
        frames: &[f32],
        floor: Option<f32>,
    ) -> Self {
        let mono = Self::mono_16k(captured, frames);
        let threshold = floor.map_or(SILENCE_RMS, threshold_for_floor);
        Self {
            samples: without_quiet_ends(mono, threshold),
            threshold,
        }
    }

    /// Stop can arrive before live polling has measured a full second of
    /// room noise. Only use a shorter estimate when the *whole* sound after
    /// a settled pause is stationary. Ignore quiet padding at the edges,
    /// but keep pauses between words as evidence that the level changed.
    pub(crate) fn check_residual_noise(&mut self) {
        let mut frames = self.samples.chunks_exact(FRAME_SAMPLES).map(frame_rms);
        let audible = |level: &f32| *level >= self.threshold;
        let (Some(first), Some(last)) = (frames.find(audible), frames.rfind(audible)) else {
            return;
        };
        let mut levels = Levels::default();
        levels.add(first);
        levels.add(last);
        for rms in frames {
            levels.add(rms);
        }
        if levels.count >= MIN_VOICE_FRAMES
            && let Some(room) = levels.stationary()
        {
            self.threshold = self.threshold.max(threshold_for_floor(room));
        }
    }

    // A short word after a pause belongs to a longer recording.
    // Restore enough quiet for the click filter and the engine's minimum input.
    pub(crate) fn after_pause(mut self) -> Self {
        if !self.samples.is_empty() && self.samples.len() < SHORTEST_SPEECH_SAMPLES {
            self.samples.resize(SHORTEST_SPEECH_SAMPLES, 0.0);
        }
        self
    }

    pub fn samples(&self) -> &[f32] {
        &self.samples
    }

    /// Whether there is anything in it worth an engine's time.
    pub fn has_voice(&self) -> bool {
        self.samples.len() >= SHORTEST_SPEECH_SAMPLES
            && has_sustained_voice(&self.samples, self.threshold, MIN_VOICE_FRAMES)
    }
}

fn threshold_for_floor(floor: f32) -> f32 {
    (floor.clamp(0.0, MAX_NOISE_FLOOR) * NOISE_MARGIN).max(SILENCE_RMS)
}

fn frame_rms(frame: &[f32]) -> f32 {
    if frame.is_empty() {
        return 0.0;
    }
    let power = frame.iter().map(|s| s * s).sum::<f32>() / frame.len() as f32;
    power.sqrt()
}

/// Use complete 20 ms frames for trimming so a brief loud ending is preserved
/// without averaging a soft word into surrounding quiet.
fn has_voiced_frame(samples: &[f32], threshold: f32) -> bool {
    samples
        .chunks_exact(FRAME_SAMPLES)
        .any(|frame| frame_rms(frame) >= threshold)
}

/// Require at least `required` consecutive 20 ms voiced frames so isolated
/// clicks, pops, or momentary noise fluctuations do not trigger speech.
fn has_sustained_voice(samples: &[f32], threshold: f32, required: usize) -> bool {
    let mut run = 0usize;
    for frame in samples.chunks_exact(FRAME_SAMPLES) {
        if frame_rms(frame) >= threshold {
            run += 1;
            if run >= required {
                return true;
            }
        } else {
            run = 0;
        }
    }
    false
}

/// Adaptive estimate of the room's steady background noise floor in 20 ms RMS.
///
/// Starts at [`SILENCE_RMS`] so immediate soft speech on frame 0 is never
/// swallowed. Only initializes or raises the floor above [`SILENCE_RMS`] after
/// observing a stationary, low-dynamic-range noise window (steady room/fan
/// hum), tracks downward rapidly when the room quiets, and ignores loud speech
/// and brief peaks above [`MAX_NOISE_FLOOR`]. Preserved across phrase releases
/// in [`crate::live::Live`].
#[derive(Clone, Debug, Default)]
struct NoiseFloor {
    level: Option<f32>,
    window: Levels,
}

#[derive(Clone, Debug, Default)]
struct Levels {
    min: f32,
    max: f32,
    sum: f32,
    count: usize,
}

impl Levels {
    fn add(&mut self, rms: f32) {
        self.min = if self.count == 0 {
            rms
        } else {
            self.min.min(rms)
        };
        self.max = self.max.max(rms);
        self.sum += rms;
        self.count += 1;
    }

    fn stationary(&self) -> Option<f32> {
        let mean = self.sum / self.count as f32;
        (mean <= MAX_NOISE_FLOOR && self.max <= self.min * STATIONARY_RANGE_RATIO).then_some(mean)
    }
}

impl NoiseFloor {
    fn level(&self) -> Option<f32> {
        self.level
    }

    fn threshold(&self) -> f32 {
        self.level.map_or(SILENCE_RMS, threshold_for_floor)
    }

    fn observe(&mut self, rms: f32) {
        if !rms.is_finite() {
            return;
        }
        match self.level {
            None => {
                // Only initialize immediately on quiet-room frames whose
                // threshold remains SILENCE_RMS; higher levels wait for a
                // stationary window so immediate soft speech is never dropped.
                if rms <= QUIET_FLOOR_INIT {
                    self.level = Some(rms);
                }
            }
            Some(current) => {
                let threshold = threshold_for_floor(current);
                if rms < current * 0.5 {
                    // The room became markedly quieter (e.g. fan stopped): drop quickly.
                    self.level = Some(current + FLOOR_DECAY_ALPHA * (rms - current));
                } else if rms < threshold && rms <= MAX_NOISE_FLOOR {
                    // Track normal ambient fluctuations symmetrically around the mean.
                    self.level = Some(current + FLOOR_ATTACK_ALPHA * (rms - current));
                }
            }
        }

        self.window.add(rms);
        if self.window.count >= STATIONARY_WINDOW_FRAMES {
            if let Some(room) = self.window.stationary()
                && room > self.level.unwrap_or_default()
            {
                self.level = Some(room);
            }
            self.window = Levels::default();
        }
    }
}

/// Scan complete 20 ms frames once, even if a device splits a frame across
/// callbacks. A continuous speaker may only leave short gaps between words.
#[derive(Default)]
pub(crate) struct Pause {
    scanned: usize,
    quiet: usize,
    voiced_run: usize,
    waiting_for_voice: bool,
    floor: NoiseFloor,
}

impl Pause {
    pub fn noise_floor(&self) -> Option<f32> {
        self.floor.level()
    }

    /// Reset phrase-local counters after draining audio, while retaining the
    /// learned ambient noise floor for subsequent phrases and silence.
    pub fn after_release(&mut self) {
        self.scanned = 0;
        self.quiet = 0;
        self.voiced_run = 0;
        self.waiting_for_voice = false;
    }

    // Leave the reader free for a pause instead of starting a guess in quiet.
    pub fn quiet(&self) -> bool {
        self.waiting_for_voice || self.quiet >= 8
    }

    pub fn boundary(&mut self, sound: &Captured) -> Option<(usize, PhraseEnd)> {
        let frame = (sound.sample_rate as usize / FRAMES_PER_SECOND).max(1)
            * usize::from(sound.channels.max(1));
        for moment in sound.samples[self.scanned..].chunks_exact(frame) {
            self.scanned += frame;
            let rms = frame_rms(moment);
            self.floor.observe(rms);
            let threshold = self.floor.threshold();
            if rms >= threshold {
                self.voiced_run = self.voiced_run.saturating_add(1);
                if self.voiced_run < MIN_ONSET_FRAMES {
                    continue;
                }
                // Prefer a clear pause. If we are two thirds of the way
                // through the model window, use even a 40 ms gap when
                // sustained speech resumes. Leave the resumed frames for the
                // next read.
                let onset_start = self.scanned - MIN_ONSET_FRAMES * frame;
                let gap = self.voiced_run == MIN_ONSET_FRAMES
                    && !self.waiting_for_voice
                    && self.quiet >= 2
                    && onset_start >= frame * FRAMES_PER_SECOND * 20;
                self.waiting_for_voice = false;
                self.quiet = 0;
                // A signal present on just one channel can fall below
                // the voice threshold in mono. Keep it with the phrase.
                if gap {
                    let resumed =
                        Speech::mono_16k(sound, &sound.samples[onset_start..self.scanned]);
                    let required = (resumed.len() / FRAME_SAMPLES).clamp(1, MIN_ONSET_FRAMES);
                    if has_sustained_voice(&resumed, threshold, required) {
                        return Some((onset_start, PhraseEnd::Cut));
                    }
                }
                continue;
            }
            self.voiced_run = 0;
            if self.waiting_for_voice {
                continue;
            }
            self.quiet += 1;
            // Prefer a 600 ms pause. After ten seconds accept a shorter
            // 80 ms gap, without ever cutting through continuous voice.
            let end = if self.quiet >= 30 {
                PhraseEnd::Pause
            } else if self.scanned >= frame * FRAMES_PER_SECOND * 10 && self.quiet >= 4 {
                PhraseEnd::Cut
            } else {
                continue;
            };
            self.waiting_for_voice = true;
            return Some((self.scanned, end));
        }
        None
    }
}

/// An engine fills a long quiet with words nobody said. One quiet moment stays
/// at each end, for a word that starts or ends softly.
fn without_quiet_ends(mut samples: Vec<f32>, threshold: f32) -> Vec<f32> {
    // Keep a soft word even when a later word is much louder. A phrase
    // boundary can put either of them right at the edge of the recording.
    let mut moments = samples.chunks(SHORTEST_SPEECH_SAMPLES);
    let (Some(first), Some(last)) = (
        moments
            .clone()
            .position(|chunk| has_voiced_frame(chunk, threshold)),
        moments.rposition(|chunk| has_voiced_frame(chunk, threshold)),
    ) else {
        return samples;
    };
    samples.truncate((last + 2) * SHORTEST_SPEECH_SAMPLES);
    samples.drain(..first.saturating_sub(1) * SHORTEST_SPEECH_SAMPLES);
    samples
}

/// Averages over each output sample's span when the rate goes down, which
/// keeps what is above the new rate's range from folding into the voice, and
/// interpolates between neighbours when it goes up.
fn resample(input: &[f32], from: u32, to: u32) -> Vec<f32> {
    if from == to || from == 0 || input.is_empty() {
        return input.to_vec();
    }
    let step = f64::from(from) / f64::from(to);
    let len = (input.len() as f64 / step).floor() as usize;
    let mut out = Vec::with_capacity(len);
    for i in 0..len {
        let start = i as f64 * step;
        if step > 1.0 {
            let first = start as usize;
            let last = (((i + 1) as f64 * step) as usize).clamp(first + 1, input.len());
            let span = &input[first..last];
            out.push(span.iter().sum::<f32>() / span.len() as f32);
        } else {
            let first = start as usize;
            let next = (first + 1).min(input.len() - 1);
            let t = (start - first as f64) as f32;
            out.push(input[first] * (1.0 - t) + input[next] * t);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(rate: u32, hz: f32, seconds: f32, channels: u16) -> Captured {
        let frames = (rate as f32 * seconds) as usize;
        let mut samples = Vec::with_capacity(frames * usize::from(channels));
        for i in 0..frames {
            let value = (i as f32 / rate as f32 * hz * std::f32::consts::TAU).sin() * 0.5;
            for _ in 0..channels {
                samples.push(value);
            }
        }
        Captured {
            samples,
            channels,
            sample_rate: rate,
        }
    }

    fn fluctuating_noise(rate: u32, base_rms: f32, seconds: f32) -> Captured {
        let frames = (seconds * FRAMES_PER_SECOND as f32) as usize;
        let per_frame = rate as usize / FRAMES_PER_SECOND;
        let mut samples = Vec::with_capacity(frames * per_frame);
        // Deterministic modulation in [0.70, 1.30] * base_rms mimicking fan/AC hum.
        for frame in 0..frames {
            let factor = 1.0 + 0.3 * ((frame as f32) * 0.7).sin();
            let amp = base_rms * factor;
            for i in 0..per_frame {
                let sign = if (i + frame) % 2 == 0 { 1.0 } else { -1.0 };
                samples.push(amp * sign);
            }
        }
        Captured {
            samples,
            channels: 1,
            sample_rate: rate,
        }
    }

    #[test]
    fn a_stereo_48k_second_becomes_a_mono_16k_second() {
        let speech = Speech::from_captured(&tone(48_000, 220.0, 1.0, 2));
        assert_eq!(speech.samples().len(), 16_000);
        assert!(speech.has_voice());
        // A 220 Hz tone at half scale keeps its loudness through the change.
        let peak = speech.samples().iter().fold(0f32, |m, s| m.max(s.abs()));
        assert!((0.45..=0.5).contains(&peak), "peak {peak}");
    }

    #[test]
    fn a_rate_that_is_no_multiple_of_16k_keeps_its_length_in_time() {
        let speech = Speech::from_captured(&tone(44_100, 220.0, 2.0, 1));
        assert!((31_990..=32_000).contains(&speech.samples().len()));
    }

    #[test]
    fn a_lower_rate_is_brought_up() {
        let speech = Speech::from_captured(&tone(8_000, 220.0, 1.0, 1));
        assert_eq!(speech.samples().len(), 16_000);
        assert!(speech.has_voice());
    }

    #[test]
    fn speech_already_at_16k_is_left_as_it_is() {
        let captured = tone(16_000, 220.0, 1.0, 1);
        assert_eq!(
            Speech::from_captured(&captured).samples(),
            captured.samples.as_slice()
        );
    }

    #[test]
    fn the_quiet_around_the_voice_is_left_out_and_the_pause_within_it_stays() {
        let word = tone(16_000, 220.0, 0.9, 1).samples;
        let quiet = |seconds: usize| vec![0.0005f32; seconds * 16_000];
        let said = [word.clone(), quiet(3), word].concat();
        let speech = Speech::from_captured(&Captured {
            samples: [quiet(20), said.clone(), quiet(10)].concat(),
            channels: 1,
            sample_rate: 16_000,
        });
        assert!(speech.has_voice());
        let around = speech.samples().len() - said.len();
        assert!(
            (1..=4 * SHORTEST_SPEECH_SAMPLES).contains(&around),
            "{around}"
        );
        assert!(
            speech
                .samples()
                .windows(said.len())
                .any(|part| part == said)
        );
    }

    #[test]
    fn silence_and_a_click_hold_no_voice() {
        let silence = Captured {
            samples: vec![0.0005; 32_000],
            channels: 1,
            sample_rate: 16_000,
        };
        assert!(!Speech::from_captured(&silence).has_voice());
        assert!(!Speech::from_captured(&tone(16_000, 220.0, 0.1, 1)).has_voice());
        let nothing = Captured {
            samples: Vec::new(),
            channels: 2,
            sample_rate: 48_000,
        };
        assert!(!Speech::from_captured(&nothing).has_voice());
    }

    #[test]
    fn standalone_soft_speech_clip_still_has_voice_while_single_frame_click_does_not() {
        let soft_word = Captured {
            samples: vec![0.008; 500 * 16],
            channels: 1,
            sample_rate: 16_000,
        };
        assert!(Speech::from_captured(&soft_word).has_voice());

        // An isolated 20 ms click surrounded by silence is not speech.
        let mut click = vec![0.0005; 16_000];
        click[8_000..8_000 + FRAME_SAMPLES].fill(0.15);
        let captured = Captured {
            samples: click,
            channels: 1,
            sample_rate: 16_000,
        };
        assert!(!Speech::from_captured(&captured).has_voice());
    }

    #[test]
    fn speech_over_known_room_noise_floor_is_kept_and_surrounding_hum_is_trimmed() {
        let hum = fluctuating_noise(16_000, 0.008, 3.0).samples;
        let word = tone(16_000, 220.0, 0.6, 1).samples;
        let speech = Speech::from_captured_with_floor(
            &Captured {
                samples: [hum.clone(), word.clone(), hum].concat(),
                channels: 1,
                sample_rate: 16_000,
            },
            Some(0.008),
        );
        assert!(speech.has_voice());
        assert!(speech.samples().len() < 3 * 16_000);
        assert!(
            speech
                .samples()
                .windows(word.len())
                .any(|part| part == word)
        );
    }

    #[test]
    fn noise_floor_adapts_only_to_stationary_room_hum_and_ignores_modulated_soft_speech() {
        let mut floor = NoiseFloor::default();
        // Immediate soft speech on frame 0 does not raise the threshold.
        for _ in 0..20 {
            floor.observe(0.012);
        }
        assert_eq!(floor.threshold(), SILENCE_RMS);

        // Loud speech never raises the ambient floor.
        for _ in 0..200 {
            floor.observe(0.3);
        }
        assert_eq!(floor.level(), None);
        assert_eq!(floor.threshold(), SILENCE_RMS);

        // Quiet room sets the floor low so soft words pass.
        floor.observe(0.0005);
        assert_eq!(floor.threshold(), SILENCE_RMS);

        // A brief peak does not raise the noise floor.
        floor.observe(0.2);
        assert_eq!(floor.threshold(), SILENCE_RMS);

        // Continuous modulated soft speech (0.003 consonants .. 0.015 vowels)
        // over 2 seconds is non-stationary and must not raise the floor.
        for i in 0..(STATIONARY_WINDOW_FRAMES * 2) {
            let rms = if i % 6 < 2 { 0.003 } else { 0.015 };
            floor.observe(rms);
        }
        assert_eq!(floor.threshold(), SILENCE_RMS);

        // A persistent stationary fan onset (0.008 RMS for 2 seconds) is absorbed.
        for i in 0..(STATIONARY_WINDOW_FRAMES * 2) {
            let rms = 0.008 * (1.0 + 0.3 * (i as f32 * 0.7).sin());
            floor.observe(rms);
        }
        assert!(floor.threshold() >= 0.008 * NOISE_MARGIN * 0.9);

        // When the room quiets again, the floor drops quickly back to SILENCE_RMS.
        for _ in 0..20 {
            floor.observe(0.0);
        }
        assert_eq!(floor.threshold(), SILENCE_RMS);
    }
}
