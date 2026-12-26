use crate::Captured;

/// The rate speech engines take: 16 kHz, one channel.
pub const SPEECH_RATE: u32 = 16_000;

/// Below this the recording holds no voice: a room's noise floor, or a muted
/// microphone. An engine asked to read silence writes words nobody said.
const SILENCE_RMS: f32 = 0.002;
/// Shorter than this is a click on the button, not a word.
const SHORTEST_SPEECH_SAMPLES: usize = SPEECH_RATE as usize * 3 / 10;

/// Mono 16 kHz samples in -1..1, the one shape every engine is handed.
#[derive(Debug, Clone, PartialEq)]
pub struct Speech(Vec<f32>);

impl Speech {
    /// Mixes the channels down and resamples to [`SPEECH_RATE`].
    pub fn from_captured(captured: &Captured) -> Self {
        let channels = usize::from(captured.channels.max(1));
        let mono: Vec<f32> = captured
            .samples
            .chunks_exact(channels)
            .map(|frame| frame.iter().sum::<f32>() / channels as f32)
            .collect();
        Self(resample(&mono, captured.sample_rate, SPEECH_RATE))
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
        self.0.chunks(SHORTEST_SPEECH_SAMPLES).any(|moment| {
            let power = moment.iter().map(|s| s * s).sum::<f32>() / moment.len() as f32;
            power.sqrt() >= SILENCE_RMS
        })
    }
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
