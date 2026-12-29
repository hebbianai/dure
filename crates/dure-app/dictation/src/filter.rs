//! Post-decoding quality filter for Whisper segments.
//!
//! Whisper is trained on subtitled media and often emits fluent filler phrases
//! ("Thank you.", "Okay. Let's go."), sound-effect captions ("[BLANK_AUDIO]",
//! "(music)"), or looping repetitions when fed silence or ambient room noise.
//! Keeping this logic pure lets every rule run in unit tests without a model
//! file on disk.

/// Summary of one decoded Whisper segment used to discard non-speech and
/// silence hallucinations before text is shown or settled.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Segment {
    pub text: String,
    pub no_speech_prob: f32,
    /// Mean log-probability across the segment's non-special text tokens.
    pub avg_logprob: Option<f32>,
}

/// Above this probability Whisper itself says the audio holds no speech; drop
/// the segment even if the decoder filled it with a high-prior phrase.
const NO_SPEECH_HIGH_THRESHOLD: f32 = 0.80;

/// Combined non-speech + weak-confidence gate (tighter than whisper.cpp's
/// default `-1.0` logprob cutoff, which lets fluent filler phrases through).
const NO_SPEECH_THRESHOLD: f32 = 0.60;
const NO_SPEECH_LOGPROB_THRESHOLD: f32 = -0.50;

/// Unconditional low-confidence cutoff for garbled noise tokens regardless of
/// `no_speech_prob`.
const LOW_CONFIDENCE_LOGPROB_THRESHOLD: f32 = -1.20;

/// Minimum consecutive identical units within a segment to treat it as a
/// repetition hallucination (e.g. "Thank you. Thank you. Thank you. Thank you.").
const MIN_REPEATED_UNITS: usize = 4;

/// Minimum characters required before checking unspaced character-level loops.
const MIN_CHAR_LOOP_LEN: usize = 12;

/// Minimum consecutive identical segments in one decode to treat the run as a
/// looping silence hallucination.
const MIN_REPEATED_SEGMENTS: usize = 3;

/// Joins the segments that carry plausible speech, dropping non-speech,
/// low-confidence noise, non-speech annotations, and repetition loops.
pub(crate) fn filter_segments(segments: &[Segment]) -> String {
    let surviving: Vec<(&str, String)> = segments
        .iter()
        .filter(|segment| keep_segment(segment))
        .map(|segment| (segment.text.as_str(), normalize_phrase(&segment.text)))
        .collect();

    let mut out = String::new();
    let mut index = 0;
    while index < surviving.len() {
        let key = &surviving[index].1;
        let mut run_end = index + 1;
        while run_end < surviving.len() && surviving[run_end].1 == *key {
            run_end += 1;
        }
        if !key.is_empty() && run_end - index >= MIN_REPEATED_SEGMENTS {
            index = run_end;
            continue;
        }
        for (raw, _) in &surviving[index..run_end] {
            out.push_str(raw);
        }
        index = run_end;
    }

    if out.trim().is_empty() {
        String::new()
    } else {
        out
    }
}

/// Returns whether a single decoded segment looks like genuine speech.
pub(crate) fn keep_segment(segment: &Segment) -> bool {
    let trimmed = segment.text.trim();
    if trimmed.is_empty() {
        return false;
    }

    let no_speech = if segment.no_speech_prob.is_finite() {
        segment.no_speech_prob
    } else {
        0.0
    };
    if no_speech >= NO_SPEECH_HIGH_THRESHOLD {
        return false;
    }
    if let Some(avg_logprob) = segment.avg_logprob.filter(|v| v.is_finite()) {
        if avg_logprob < LOW_CONFIDENCE_LOGPROB_THRESHOLD {
            return false;
        }
        if no_speech >= NO_SPEECH_THRESHOLD && avg_logprob < NO_SPEECH_LOGPROB_THRESHOLD {
            return false;
        }
    }

    if is_non_speech_annotation(trimmed) || is_repetitive_hallucination(trimmed) {
        return false;
    }

    true
}

/// Numerically stable softmax probability for `index` in a logit vector.
pub(crate) fn softmax_prob(logits: &[f32], index: usize) -> f32 {
    let Some(&target) = logits.get(index) else {
        return 0.0;
    };
    if !target.is_finite() {
        return 0.0;
    }
    let max = logits
        .iter()
        .copied()
        .filter(|v| v.is_finite())
        .fold(f32::NEG_INFINITY, f32::max);
    if !max.is_finite() {
        return 0.0;
    }
    let sum: f64 = logits
        .iter()
        .copied()
        .filter(|v| v.is_finite())
        .map(|v| f64::from(v - max).exp())
        .sum();
    if sum <= 0.0 || !sum.is_finite() {
        return 0.0;
    }
    (f64::from(target - max).exp() / sum) as f32
}

/// Rejects punctuation-only text and standalone caption cues such as
/// `[BLANK_AUDIO]`, `(music)`, `(웃음)`, `*sigh*`, or `♪ ... ♪`.
fn is_non_speech_annotation(trimmed: &str) -> bool {
    if !trimmed.chars().any(char::is_alphanumeric) {
        return true;
    }
    let mut chars = trimmed.chars();
    let Some(first) = chars.next() else {
        return true;
    };
    let Some(last) = chars.next_back() else {
        return false;
    };
    let middle = chars.as_str();
    match (first, last) {
        ('[', ']') => !middle.contains(']'),
        ('(', ')') => !middle.contains(')'),
        ('*', '*') => !middle.contains('*'),
        ('♪' | '♫', '♪' | '♫') => true,
        _ => false,
    }
}

/// Detects runaway within-segment repetition typical of Whisper silence loops,
/// while allowing natural short repetitions like "네, 네, 네" or "No, no, no!".
fn is_repetitive_hallucination(trimmed: &str) -> bool {
    let words = normalized_words(trimmed);
    if has_repeated_run(&words, 6) {
        return true;
    }
    let compact: Vec<char> = trimmed
        .chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect();
    compact.len() >= MIN_CHAR_LOOP_LEN && has_repeated_run(&compact, 20)
}

fn has_repeated_run<T: PartialEq>(items: &[T], max_unit: usize) -> bool {
    let limit = (items.len() / MIN_REPEATED_UNITS).min(max_unit);
    for unit in 1..=limit {
        let mut start = 0;
        while start + unit * MIN_REPEATED_UNITS <= items.len() {
            let pattern = &items[start..start + unit];
            let mut reps = 1;
            while start + (reps + 1) * unit <= items.len()
                && &items[start + reps * unit..start + (reps + 1) * unit] == pattern
            {
                reps += 1;
            }
            if reps >= MIN_REPEATED_UNITS && reps * unit * 5 >= items.len() * 4 {
                return true;
            }
            start += if reps > 1 { reps * unit } else { 1 };
        }
    }
    false
}

fn normalized_words(text: &str) -> Vec<String> {
    text.split(|c: char| c.is_whitespace() || matches!(c, ',' | '.' | '!' | '?' | ';' | ':' | '·'))
        .map(|word| {
            word.trim_matches(|c: char| !c.is_alphanumeric())
                .to_lowercase()
        })
        .filter(|word| !word.is_empty())
        .collect()
}

fn normalize_phrase(text: &str) -> String {
    normalized_words(text).join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn segment(text: &str, no_speech_prob: f32, avg_logprob: Option<f32>) -> Segment {
        Segment {
            text: text.into(),
            no_speech_prob,
            avg_logprob,
        }
    }

    #[test]
    fn normal_korean_and_english_speech_segments_pass_unchanged() {
        let segments = [
            segment(" Hello world.", 0.05, Some(-0.18)),
            segment(" 안녕하세요, 오늘 회의 시작할게요.", 0.12, Some(-0.25)),
            segment(" 네", 0.35, Some(-0.40)),
        ];
        assert_eq!(
            filter_segments(&segments),
            " Hello world. 안녕하세요, 오늘 회의 시작할게요. 네"
        );
    }

    #[test]
    fn high_no_speech_probability_discards_fluent_hallucinations() {
        for phrase in [" Thank you.", " Okay. Let's go.", " MBC 뉴스 이덕영입니다."] {
            let segments = [segment(phrase, 0.85, Some(-0.30))];
            assert_eq!(filter_segments(&segments), "", "should drop {phrase:?}");
        }
        // Boundary check at 0.80.
        assert!(!keep_segment(&segment(" Thank you.", 0.80, Some(-0.20))));
    }

    #[test]
    fn moderate_no_speech_probability_needs_confident_tokens_to_survive() {
        // Hallucinated filler with moderate no_speech_prob and weak token confidence is dropped.
        assert!(!keep_segment(&segment(
            " Thank you for watching.",
            0.65,
            Some(-0.62),
        )));
        // Genuinely quiet but confident word still passes.
        assert!(keep_segment(&segment(" 알겠습니다.", 0.65, Some(-0.32))));
        // Low no_speech_prob with moderate logprob (accented or fast speech) still passes.
        assert!(keep_segment(&segment(" deploy the fix", 0.25, Some(-0.85))));
    }

    #[test]
    fn extremely_low_logprob_gibberish_is_discarded_even_when_no_speech_is_low() {
        assert!(!keep_segment(&segment(" uh mmm tsk", 0.10, Some(-1.35))));
        assert!(keep_segment(&segment(" quiet word", 0.10, Some(-1.05))));
    }

    #[test]
    fn non_speech_annotations_and_punctuation_only_segments_are_discarded() {
        for cue in [
            " [BLANK_AUDIO]",
            " [Silence]",
            " (music)",
            " (웃음)",
            " *cough*",
            " ♪ upbeat music ♪",
            " ...",
            " ♪",
            "   ",
        ] {
            assert!(!keep_segment(&segment(cue, 0.10, Some(-0.20))), "{cue:?}");
        }
        // Real speech containing parentheticals is never discarded.
        assert!(keep_segment(&segment(
            " Check (this) first.",
            0.10,
            Some(-0.20),
        )));
        assert!(keep_segment(&segment(
            " 이거 [테스트] 맞아요.",
            0.10,
            Some(-0.20),
        )));
    }

    #[test]
    fn within_segment_repetition_loops_are_discarded_while_natural_repeats_survive() {
        for loop_text in [
            " Thank you. Thank you. Thank you. Thank you.",
            " Okay. Let's go. Okay. Let's go. Okay. Let's go. Okay. Let's go.",
            " 네. 네. 네. 네.",
            " 감사합니다감사합니다감사합니다감사합니다",
            " 아아아아아아아아아아아아",
        ] {
            assert!(
                !keep_segment(&segment(loop_text, 0.10, Some(-0.25))),
                "should drop {loop_text:?}"
            );
        }
        for natural in [
            " 네, 네.",
            " 네, 네, 네.",
            " No, no, no!",
            " Wait, wait, wait, let me check the diff first.",
            " 안녕하세요 반갑습니다",
        ] {
            assert!(
                keep_segment(&segment(natural, 0.10, Some(-0.25))),
                "should keep {natural:?}"
            );
        }
    }

    #[test]
    fn repeated_identical_segments_are_dropped_without_harming_real_speech() {
        let all_loop = [
            segment(" Thank you.", 0.20, Some(-0.30)),
            segment(" Thank you.", 0.20, Some(-0.30)),
            segment(" Thank you.", 0.20, Some(-0.30)),
        ];
        assert_eq!(filter_segments(&all_loop), "");

        let speech_then_loop = [
            segment(" Let's ship this.", 0.05, Some(-0.15)),
            segment(" Thank you.", 0.20, Some(-0.30)),
            segment(" Thank you.", 0.20, Some(-0.30)),
            segment(" Thank you.", 0.20, Some(-0.30)),
        ];
        assert_eq!(filter_segments(&speech_then_loop), " Let's ship this.");

        // Two identical segments in a row can be real emphasis and stay intact.
        let pair = [
            segment(" 네.", 0.10, Some(-0.20)),
            segment(" 네.", 0.10, Some(-0.20)),
        ];
        assert_eq!(filter_segments(&pair), " 네. 네.");
    }

    #[test]
    fn softmax_prob_is_numerically_stable() {
        let logits = [1000.0, 1002.0, 1000.0];
        let p_max = softmax_prob(&logits, 1);
        let expected = (2.0f64.exp() / (1.0 + 2.0f64.exp() + 1.0)) as f32;
        assert!((p_max - expected).abs() < 1e-6, "got {p_max}");
        assert_eq!(softmax_prob(&logits, 99), 0.0);
        assert_eq!(softmax_prob(&[f32::NEG_INFINITY, 0.0], 0), 0.0);
        assert!((softmax_prob(&[f32::NEG_INFINITY, 0.0], 1) - 1.0).abs() < 1e-6);
        assert_eq!(softmax_prob(&[f32::NAN, 1.0], 0), 0.0);
    }
}
