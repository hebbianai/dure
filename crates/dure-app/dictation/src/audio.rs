use crate::Captured;

/// The rate speech engines take: 16 kHz, one channel.
pub const SPEECH_RATE: u32 = 16_000;

/// Below this the recording holds no voice: a room's noise floor, or a muted
/// microphone. An engine asked to read silence writes words nobody said.
const SILENCE_RMS: f32 = 0.002;
/// A moment this much quieter than the loudest one is the room, not the voice.
const QUIET_SHARE: f32 = 0.02;
/// Shorter than this is a click on the button, not a word.
const SHORTEST_SPEECH_SAMPLES: usize = SPEECH_RATE as usize * 3 / 10;

/// Mono 16 kHz samples in -1..1, the one shape every engine is handed.
#[derive(Debug, Clone, PartialEq)]
pub struct Speech(Vec<f32>);

impl Speech {
    /// Mixes the channels down, resamples to [`SPEECH_RATE`] and leaves out the
    /// quiet before and after the voice.
    pub fn from_captured(captured: &Captured) -> Self {
        Self::from_prefix(captured, captured.samples.len())
    }

    pub(crate) fn from_prefix(captured: &Captured, end: usize) -> Self {
        let channels = usize::from(captured.channels.max(1));
        let mono: Vec<f32> = captured.samples[..end]
            .chunks_exact(channels)
            .map(|frame| frame.iter().sum::<f32>() / channels as f32)
            .collect();
        Self(without_quiet_ends(resample(
            &mono,
            captured.sample_rate,
            SPEECH_RATE,
        )))
    }

    // A short word after a pause belongs to a longer recording.
    // Restore enough quiet for the click filter and the engine's minimum input.
    pub(crate) fn after_pause(mut self) -> Self {
        if !self.0.is_empty() && self.0.len() < SHORTEST_SPEECH_SAMPLES {
            self.0.resize(SHORTEST_SPEECH_SAMPLES, 0.0);
        }
        self
    }

    pub fn samples(&self) -> &[f32] {
        &self.0
    }

    /// Whether there is anything in it worth an engine's time.
    pub fn has_voice(&self) -> bool {
        if self.0.len() < SHORTEST_SPEECH_SAMPLES {
            return false;
        }
        // By its loudest moment: one word in a long quiet is still a word.
        loudness(&self.0).any(|moment| moment >= SILENCE_RMS)
    }
}

/// How loud each moment is, a moment being as long as the shortest word.
fn loudness(samples: &[f32]) -> impl DoubleEndedIterator<Item = f32> + ExactSizeIterator + '_ {
    samples.chunks(SHORTEST_SPEECH_SAMPLES).map(rms)
}

fn rms(samples: &[f32]) -> f32 {
    (samples.iter().map(|s| s * s).sum::<f32>() / samples.len() as f32).sqrt()
}

/// Scan complete 20 ms frames once, even if a device splits a frame across
/// callbacks. A continuous speaker may only leave short gaps between words.
#[derive(Default)]
pub(crate) struct Pause {
    scanned: usize,
    quiet: usize,
    waiting_for_voice: bool,
}

impl Pause {
    // Leave the reader free for a pause instead of starting a guess in quiet.
    pub fn quiet(&self) -> bool {
        self.waiting_for_voice || self.quiet >= 8
    }

    pub fn boundary(&mut self, sound: &Captured) -> Option<usize> {
        let frame = (sound.sample_rate as usize / 50).max(1) * usize::from(sound.channels.max(1));
        for moment in sound.samples[self.scanned..].chunks_exact(frame) {
            self.scanned += frame;
            if rms(moment) >= SILENCE_RMS {
                self.waiting_for_voice = false;
                self.quiet = 0;
                continue;
            }
            if self.waiting_for_voice {
                continue;
            }
            self.quiet += 1;
            // Prefer a 600 ms pause. After ten seconds accept a shorter
            // 80 ms gap, without ever cutting through continuous voice.
            if self.quiet >= 30 || (self.scanned >= frame * 500 && self.quiet >= 4) {
                self.waiting_for_voice = true;
                return Some(self.scanned);
            }
        }
        None
    }
}

/// An engine fills a long quiet with words nobody said. One quiet moment stays
/// at each end, for a word that starts or ends softly.
fn without_quiet_ends(mut samples: Vec<f32>) -> Vec<f32> {
    let loudest = loudness(&samples).fold(0.0, f32::max);
    let voiced = |moment: f32| moment >= SILENCE_RMS.max(loudest * QUIET_SHARE);
    let (Some(first), Some(last)) = (
        loudness(&samples).position(voiced),
        loudness(&samples).rposition(voiced),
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
}
