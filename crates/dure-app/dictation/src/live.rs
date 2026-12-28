use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use crate::{Captured, PhraseEnd, Reading, Speech, Stop, Transcriber, Transcript};

/// Replace the provisional suffix on every update. Only the settled prefix
/// can be announced or committed to a draft.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LiveText {
    pub settled: String,
    pub provisional: String,
}

#[derive(Default)]
pub(crate) struct Live {
    text: LiveText,
    language: Option<String>,
    sound: Option<Captured>,
    // Even an entirely quiet prefix counts towards the minimum recording length.
    released_prefix: bool,
    pending: Option<Pending>,
    // Minimum additional sound before attempting another preview.
    cadence: Option<Duration>,
    last: usize,
    pause: crate::audio::Pause,
}

struct Pending {
    stop: Arc<Stop>,
    result: mpsc::Receiver<(Option<Transcript>, Duration)>,
    // A careful reading through this many samples replaces the preview.
    through: Option<usize>,
}

pub(crate) struct Read {
    speech: Speech,
    reading: Reading,
    stop: Arc<Stop>,
    send: mpsc::Sender<(Option<Transcript>, Duration)>,
}

impl Read {
    pub fn run(self, engine: &mut dyn Transcriber) {
        if self.stop.stopped() {
            return;
        }
        let start = Instant::now();
        let read = engine.transcribe(&self.speech, self.reading, &self.stop);
        let _ = self.send.send((read.ok(), start.elapsed()));
    }
}

const INTERVAL: Duration = Duration::from_secs(1);

impl Live {
    pub fn text(&self) -> LiveText {
        self.text.clone()
    }

    fn append(&mut self, input: Captured) {
        match &mut self.sound {
            Some(sound) => sound.samples.extend(input.samples),
            None => self.sound = Some(input),
        }
    }

    /// One outstanding read at most. Until it returns, leave new sound with
    /// the recorder so a slow engine never queues obsolete previews.
    pub fn poll(&mut self, drain: impl FnOnce() -> Option<Captured>) -> Option<Read> {
        if let Some(pending) = &self.pending {
            match pending.result.try_recv() {
                Ok((text, elapsed)) => self.accept(text, elapsed),
                Err(mpsc::TryRecvError::Empty) => return None,
                Err(mpsc::TryRecvError::Disconnected) => self.accept(None, Duration::MAX),
            }
        }
        if let Some(input) = drain() {
            self.append(input);
        }
        let sound = self.sound.as_mut()?;
        let boundary = self.pause.boundary(sound);
        let through = boundary.map(|(end, _)| end);
        let rate = usize::from(sound.channels) * sound.sample_rate as usize;
        if through.is_none() {
            // Wait for a word's worth of new sound, including after a
            // failed phrase. Later guesses also account for reading time.
            let delay = self.cadence.unwrap_or(crate::audio::SHORTEST_SPEECH);
            // If there is no gap for a whole model window, keep listening
            // and wait for a pause instead of re-reading ever longer guesses.
            if self.pause.quiet()
                || sound.samples.len() >= rate * 30
                || delay == Duration::MAX
                || rate == 0
                || sound.samples.len() - self.last < (delay.as_secs_f64() * rate as f64) as usize
            {
                return None;
            }
        }
        self.last = sound.samples.len();
        let speech = Speech::from_prefix(sound, through.unwrap_or(self.last));
        if !speech.has_voice() {
            if let Some(end) = through {
                self.release(end);
            }
            return None;
        }
        let (send, result) = mpsc::channel();
        let stop = Arc::new(Stop::default());
        self.pending = Some(Pending {
            stop: stop.clone(),
            result,
            through,
        });
        Some(Read {
            speech,
            reading: boundary.map_or(Reading::Preview, |(_, end)| self.phrase(end)),
            stop,
            send,
        })
    }

    fn release(&mut self, end: usize) {
        let sound = self.sound.as_mut().expect("a phrase has audio");
        sound.samples.drain(..end);
        self.released_prefix = true;
        self.last = 0;
        self.pause = Default::default();
        self.text.provisional.clear();
    }

    fn accept(&mut self, read: Option<Transcript>, elapsed: Duration) {
        let pending = self.pending.take().expect("a pending reading");
        if let Some(end) = pending.through {
            if let Some(read) = read.filter(|read| !read.text.trim().is_empty()) {
                self.settle(read);
                self.release(end);
            }
            // A failed reading leaves the whole phrase for the next pause or Stop.
        } else {
            self.cadence = Some(if elapsed > INTERVAL * 2 || read.is_none() {
                Duration::MAX
            } else {
                INTERVAL.max(elapsed * 2)
            });
            if let Some(read) = read {
                self.text.provisional = read.text.trim().into();
            }
        }
    }

    fn settle(&mut self, read: Transcript) {
        let words = read.text.trim();
        if !words.is_empty() {
            if !self.text.settled.is_empty() {
                self.text.settled.push(' ');
            }
            self.text.settled.push_str(words);
        }
        if read.language.is_some() {
            self.language = read.language;
        }
    }

    /// Capture has already stopped. A preview can be interrupted. A careful
    /// reading already in flight can still save a second reading of its sound.
    pub fn end(&mut self, tail: Captured, stop: &Stop) -> Speech {
        if let Some(pending) = &self.pending {
            if pending.through.is_none() {
                pending.stop.stop();
            } else {
                let abort = pending.stop.clone();
                stop.on_stop(move || abort.stop());
                if let Ok((read, elapsed)) = pending.result.recv() {
                    self.accept(read, elapsed);
                }
            }
        }
        self.append(tail);
        let speech = Speech::from_captured(&self.sound.take().expect("appended tail"));
        if self.released_prefix {
            speech.after_pause()
        } else {
            speech
        }
    }

    pub fn phrase(&self, end: PhraseEnd) -> Reading {
        Reading::Phrase {
            previous_language: self.language.clone(),
            end,
        }
    }

    pub fn has_settled(&self) -> bool {
        !self.text.settled.is_empty()
    }

    pub fn finish(mut self, last: Option<Transcript>) -> Transcript {
        if let Some(last) = last {
            self.settle(last);
        }
        Transcript {
            text: std::mem::take(&mut self.text.settled),
            language: self.language.take(),
        }
    }
}

impl Drop for Live {
    fn drop(&mut self) {
        if let Some(pending) = &self.pending {
            pending.stop.stop();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn audio(voice_ms: usize, quiet_ms: usize) -> Captured {
        let mut samples = vec![0.3; voice_ms * 16];
        samples.resize((voice_ms + quiet_ms) * 16, 0.0);
        Captured {
            samples,
            channels: 1,
            sample_rate: 16_000,
        }
    }

    fn words(text: &str) -> Transcript {
        Transcript {
            text: text.into(),
            language: Some("ko".into()),
        }
    }

    fn answer(read: Read, text: &str, elapsed_ms: u64) {
        read.send
            .send((Some(words(text)), Duration::from_millis(elapsed_ms)))
            .unwrap();
    }

    #[test]
    fn the_first_preview_begins_on_the_first_meter_tick_with_enough_speech() {
        let mut live = Live::default();
        assert!(live.poll(|| Some(audio(240, 0))).is_none());
        let read = live.poll(|| Some(audio(120, 0))).unwrap();
        assert_eq!(read.reading, Reading::Preview);
        assert_eq!(read.speech.samples().len(), 360 * 16);
    }

    #[test]
    fn even_repeated_guesses_can_change_until_a_careful_reading() {
        let mut live = Live::default();
        let first = live.poll(|| Some(audio(720, 0))).unwrap();
        assert_eq!(first.reading, Reading::Preview);
        assert!(
            live.poll(|| panic!("a busy reader leaves the device buffer alone"))
                .is_none()
        );
        answer(first, "잘", 300);
        let next = live.poll(|| Some(audio(1000, 0))).unwrap();
        assert_eq!(live.text().provisional, "잘");
        answer(next, "잘", 300);
        assert!(live.poll(|| Some(audio(0, 599))).is_none());
        assert!(live.text().settled.is_empty());
        let phrase = live.poll(|| Some(audio(0, 1))).unwrap();
        assert_eq!(
            phrase.reading,
            Reading::Phrase {
                previous_language: None,
                end: PhraseEnd::Pause,
            }
        );
        answer(phrase, "  자주  ", 500);
        assert!(live.poll(|| Some(audio(400, 0))).is_none());
        assert_eq!(
            live.text(),
            LiveText {
                settled: "자주".into(),
                provisional: String::new()
            }
        );
        assert_eq!(live.sound.as_ref().unwrap().samples.len(), 400 * 16);

        let more = live.poll(|| Some(audio(200, 600))).unwrap();
        assert_eq!(
            more.reading,
            Reading::Phrase {
                previous_language: Some("ko".into()),
                end: PhraseEnd::Pause,
            }
        );
        answer(more, "만나요", 500);
        let last = live.end(audio(500, 0), &Stop::default());
        assert_eq!(last.samples().len(), 8000);
        assert_eq!(live.finish(Some(words("again"))).text, "자주 만나요 again");
    }

    #[test]
    fn a_slow_reader_spaces_out_guesses_then_reads_only_at_pauses() {
        let mut live = Live::default();
        let first = live.poll(|| Some(audio(1000, 0))).unwrap();
        answer(first, "one", 900);
        assert!(live.poll(|| Some(audio(1200, 0))).is_none());
        let second = live.poll(|| Some(audio(600, 0))).unwrap();
        answer(second, "one two", 2100);
        assert!(live.poll(|| Some(audio(5000, 0))).is_none());
        let phrase = live.poll(|| Some(audio(0, 600))).unwrap();
        assert!(matches!(phrase.reading, Reading::Phrase { .. }));
        assert!(phrase.speech.samples().len() >= 7800 * 16);
        answer(phrase, "one two three", 4000);
        assert!(!live.end(audio(0, 10), &Stop::default()).has_voice());
        assert_eq!(live.finish(None), words("one two three"));
    }

    #[test]
    fn failed_or_empty_readings_keep_the_sound_for_stop() {
        for result in [None, Some(words(" "))] {
            let mut live = Live::default();
            let read = live.poll(|| Some(audio(1000, 600))).unwrap();
            read.send.send((result, Duration::ZERO)).unwrap();
            assert!(live.poll(|| Some(audio(100, 0))).is_none());
            let all = live.end(audio(400, 0), &Stop::default());
            assert_eq!(all.samples().len(), 2100 * 16);
        }
    }

    #[test]
    fn silence_does_not_retry_the_same_failed_phrase() {
        let mut live = Live::default();
        let read = live.poll(|| Some(audio(900, 600))).unwrap();
        answer(read, "", 500);
        assert!(live.poll(|| Some(audio(0, 12_000))).is_none());
        let retry = live.poll(|| Some(audio(900, 600))).unwrap();
        assert!(matches!(retry.reading, Reading::Phrase { .. }));
        assert!(retry.speech.samples().len() >= 14_400 * 16);
    }

    #[test]
    fn a_disconnected_worker_leaves_the_recording_for_stop() {
        let mut live = Live::default();
        drop(live.poll(|| Some(audio(1000, 0))).unwrap());
        assert!(live.poll(|| Some(audio(1200, 0))).is_none());
        let all = live.end(audio(250, 0), &Stop::default());
        assert_eq!(all.samples().len(), 2450 * 16);
    }

    #[test]
    fn a_short_final_word_after_a_pause_is_not_a_click() {
        let mut live = Live::default();
        let read = live.poll(|| Some(audio(1000, 600))).unwrap();
        answer(read, "good", 500);
        let tail = live.end(audio(200, 0), &Stop::default());
        assert!(tail.has_voice());
        assert_eq!(&tail.samples()[..3200], &audio(200, 0).samples);
        assert_eq!(live.finish(Some(words("bye"))).text, "good bye");
        assert!(
            !Live::default()
                .end(audio(200, 0), &Stop::default())
                .has_voice()
        );
    }

    #[test]
    fn quiet_before_the_only_word_still_counts_towards_the_recording_length() {
        let mut live = Live::default();
        assert!(live.poll(|| Some(audio(0, 600))).is_none());
        let word = live.end(audio(200, 0), &Stop::default());
        assert!(word.has_voice());
        assert_eq!(&word.samples()[..3200], &audio(200, 0).samples);
    }

    #[test]
    fn stop_interrupts_a_guess_but_keeps_every_sample_including_the_tail() {
        let mut live = Live::default();
        let read = live.poll(|| Some(audio(1000, 0))).unwrap();
        let all = live.end(audio(250, 0), &Stop::default());
        assert!(read.stop.stopped());
        assert_eq!(all.samples().len(), 1250 * 16);
    }

    #[test]
    fn a_brief_gap_in_long_speech_leaves_the_resumed_word_for_the_next_phrase() {
        let mut live = Live::default();
        let preview = live.poll(|| Some(audio(20_000, 40))).unwrap();
        assert_eq!(preview.reading, Reading::Preview);
        answer(preview, "one", 200);
        let phrase = live.poll(|| Some(audio(400, 0))).unwrap();
        assert_eq!(
            phrase.reading,
            Reading::Phrase {
                previous_language: None,
                end: PhraseEnd::Cut,
            }
        );
        assert_eq!(phrase.speech.samples().len(), 20_040 * 16);
        answer(phrase, "one", 500);
        let rest = live.end(audio(200, 0), &Stop::default());
        assert_eq!(rest.samples(), &audio(600, 0).samples);
        assert_eq!(live.finish(Some(words("two"))), words("one two"));
    }

    #[test]
    fn padding_quiet_and_a_louder_word_never_erase_the_word_after_a_gap() {
        for (quiet, louder, volume) in
            [(0, 0, 0.0), (100, 0, 0.0), (400, 300, 0.05), (400, 20, 0.2)]
        {
            let mut live = Live::default();
            let mut input = audio(20_000, 40);
            input.samples.extend([0.00225; 40 * 16]);
            let phrase = live.poll(|| Some(input)).unwrap();
            assert!(matches!(phrase.reading, Reading::Phrase { .. }));
            answer(phrase, "one", 500);
            let mut tail = audio(160, quiet);
            tail.samples[..160 * 16].fill(0.00225);
            tail.samples
                .extend(std::iter::repeat_n(volume, louder * 16));
            let rest = live.end(tail, &Stop::default());
            assert!(rest.has_voice());
            assert_eq!(rest.samples().len(), (200 + quiet + louder).max(300) * 16);
            assert_eq!(rest.samples()[..200 * 16], [0.00225; 200 * 16]);
        }
    }

    #[test]
    fn a_brief_gap_needs_a_word_that_survives_the_mix_to_mono() {
        let mut live = Live::default();
        let mut input = audio(20_000, 40);
        input.channels = 2;
        input.samples = input.samples.into_iter().flat_map(|v| [v, v]).collect();
        for _ in 0..200 * 16 {
            input.samples.extend([0.0032, 0.0]);
        }
        let read = live.poll(|| Some(input)).unwrap();
        assert_eq!(read.reading, Reading::Preview);
        let rest = live.end(audio(0, 0), &Stop::default());
        assert_eq!(rest.samples().len(), 20_240 * 16);
    }

    #[test]
    fn an_incomplete_frame_after_quiet_is_not_speech() {
        let mut input = audio(0, 320);
        input.samples.push(0.00225);
        assert!(!Speech::from_captured(&input).has_voice());
    }

    #[test]
    fn a_brief_peak_does_not_raise_the_room_noise_above_a_quiet_word() {
        let mut input = audio(300, 300);
        input.samples[..300 * 16].fill(0.003);
        input.samples.extend([0.05; 280 * 16]);
        input.samples.extend([0.2; 20 * 16]);
        let speech = Live::default().end(input, &Stop::default());
        assert_eq!(speech.samples().len(), 900 * 16);
    }

    #[test]
    fn long_continuous_voice_is_never_cut_between_samples() {
        let mut live = Live::default();
        assert!(live.poll(|| Some(audio(30_000, 0))).is_none());
        assert!(live.poll(|| Some(audio(0, 79))).is_none());
        let read = live.poll(|| Some(audio(0, 1))).unwrap();
        assert_eq!(
            read.reading,
            Reading::Phrase {
                previous_language: None,
                end: PhraseEnd::Cut,
            }
        );
        assert_eq!(read.speech.samples().len(), 30080 * 16);
    }
}
