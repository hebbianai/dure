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
    released_prefix: Option<PhraseEnd>,
    // A successful, empty phrase read can be revisited with more speech.
    rejected_through: usize,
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
    boundary: Option<(usize, PhraseEnd)>,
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
        let speech = Speech::from_prefix_with_floor(
            sound,
            through.unwrap_or(self.last),
            self.pause.noise_floor(),
        );
        if !speech.has_voice() {
            if let Some((end, kind)) = boundary {
                self.release(end, kind);
            }
            return None;
        }
        let (send, result) = mpsc::channel();
        let stop = Arc::new(Stop::default());
        self.pending = Some(Pending {
            stop: stop.clone(),
            result,
            boundary,
        });
        Some(Read {
            speech,
            reading: boundary.map_or(Reading::Preview, |(_, end)| self.phrase(end)),
            stop,
            send,
        })
    }

    fn release(&mut self, end: usize, kind: PhraseEnd) {
        let sound = self.sound.as_mut().expect("a phrase has audio");
        sound.samples.drain(..end);
        self.released_prefix = Some(kind);
        self.rejected_through = 0;
        self.last = 0;
        self.pause.after_release();
        self.text.provisional.clear();
    }

    fn accept(&mut self, read: Option<Transcript>, elapsed: Duration) {
        let pending = self.pending.take().expect("a pending reading");
        if let Some((end, kind)) = pending.boundary {
            if let Some(read) = read {
                if !read.text.trim().is_empty() {
                    self.settle(read);
                    self.release(end, kind);
                } else {
                    self.rejected_through = end;
                    self.text.provisional.clear();
                }
            }
            // A failed read, unlike an empty one, always gets another try at Stop.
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
            if pending.boundary.is_none() {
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
        let sound = self.sound.take().expect("appended tail");
        let floor = self.pause.noise_floor();
        let after_phrase = self.has_settled() && self.released_prefix == Some(PhraseEnd::Pause);
        let read = |frames: &[f32]| {
            let mut speech = Speech::from_frames_with_floor(&sound, frames, floor);
            if after_phrase {
                speech.check_residual_noise();
            }
            if self.released_prefix.is_some() {
                speech.after_pause()
            } else {
                speech
            }
        };
        if self.rejected_through > 0 {
            // The reader already found no words. Retry only if it can hear
            // more speech, including a short word that arrived during the read.
            let more = read(&sound.samples[self.rejected_through..]);
            if !more.has_voice() {
                return more;
            }
        }
        read(&sound.samples)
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
    fn failed_or_empty_readings_keep_the_sound_when_speech_resumes() {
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
    fn stop_does_not_decode_rejected_noise_again_after_a_settled_phrase() {
        for already_polled in [false, true] {
            let mut live = Live::default();
            answer(
                live.poll(|| Some(audio(900, 600))).unwrap(),
                "여기까지",
                500,
            );
            let mut noise = room_noise(0.008, 320, 0);
            noise.samples.extend(audio(0, 600).samples);
            let candidate = live.poll(|| Some(noise)).unwrap();
            answer(candidate, "", 100);
            if already_polled {
                assert!(live.poll(|| None).is_none());
            }
            let mut quiet = audio(0, 400);
            quiet.samples[320..640].fill(0.1);
            let tail = live.end(quiet, &Stop::default());
            assert!(!tail.has_voice());
            assert_eq!(live.finish(None).text, "여기까지");
        }
    }

    #[test]
    fn stop_ignores_steady_noise_after_a_settled_pause_even_before_a_full_window() {
        for ms in [200, 320, 800, 1200] {
            for (polled, padding) in [(0, 0), (100, 0), (0, 400), (100, 180)] {
                let mut live = Live::default();
                answer(
                    live.poll(|| Some(audio(900, 600 + padding))).unwrap(),
                    "여기까지",
                    1400,
                );
                if polled > 0 {
                    assert!(live.poll(|| Some(room_noise(0.008, polled, 0))).is_none());
                }
                let mut rest = room_noise(0.008, ms - polled, polled / 20);
                rest.samples.extend(audio(0, padding).samples);
                let tail = live.end(rest, &Stop::default());
                assert!(!tail.has_voice(), "{ms} ms with {polled} ms already polled");
                assert_eq!(live.finish(None).text, "여기까지");
            }
        }
    }

    #[test]
    fn the_first_quiet_word_is_not_a_noise_sample_even_after_initial_silence() {
        for quiet in [0, 600] {
            let mut live = Live::default();
            assert!(live.poll(|| Some(audio(0, quiet))).is_none());
            let mut word = audio(320, 0);
            word.samples.fill(0.008);
            assert!(live.end(word, &Stop::default()).has_voice());
        }
    }

    #[test]
    fn a_gap_between_soft_words_is_not_stationary_room_noise() {
        let mut live = Live::default();
        answer(live.poll(|| Some(audio(900, 600))).unwrap(), "준비", 100);
        let mut words = audio(120, 100);
        words.samples[..120 * 16].fill(0.008);
        words.samples.extend([0.008; 100 * 16]);
        assert!(live.end(words, &Stop::default()).has_voice());
    }

    #[test]
    fn a_quiet_final_word_can_change_language_and_say_thanks() {
        let mut live = Live::default();
        answer(
            live.poll(|| Some(audio(900, 600))).unwrap(),
            "여기까지",
            100,
        );
        let mut word = audio(320, 0);
        for (n, frame) in word.samples.chunks_mut(320).enumerate() {
            frame.fill(if n % 6 < 2 { 0.003 } else { 0.015 });
        }
        assert!(live.end(word, &Stop::default()).has_voice());
        assert_eq!(
            live.finish(Some(words("Thank you."))).text,
            "여기까지 Thank you."
        );
    }

    #[test]
    fn stop_still_retries_a_failed_phrase_without_new_speech() {
        let mut live = Live::default();
        let read = live.poll(|| Some(audio(800, 600))).unwrap();
        read.send.send((None, Duration::ZERO)).unwrap();
        assert!(live.end(audio(0, 100), &Stop::default()).has_voice());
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

    fn room_noise(base_rms: f32, ms: usize, offset_frames: usize) -> Captured {
        let frames = ms / 20;
        let per_frame = 320;
        let mut samples = Vec::with_capacity(frames * per_frame);
        for frame in 0..frames {
            let factor = 1.0 + 0.35 * (((frame + offset_frames) as f32) * 0.7).sin();
            let amp = base_rms * factor;
            for i in 0..per_frame {
                let sign = if (i + frame) % 2 == 0 { 1.0 } else { -1.0 };
                samples.push(amp * sign);
            }
        }
        Captured {
            samples,
            channels: 1,
            sample_rate: 16_000,
        }
    }

    #[test]
    fn steady_room_noise_adapts_and_stops_triggering_reads_or_settling_text() {
        for base_rms in [0.003, 0.006, 0.012] {
            let mut live = Live::default();
            // During the initial 1-second stationary-window adaptation, at most
            // an early preview may run (answered empty by Whisper's filter),
            // and no Phrase read may ever fire.
            let mut early_previews = 0usize;
            for tick in 0..10 {
                let chunk = room_noise(base_rms, 200, tick * 10);
                if let Some(read) = live.poll(|| Some(chunk)) {
                    assert_eq!(
                        read.reading,
                        Reading::Preview,
                        "steady {base_rms} RMS noise must never emit a Phrase read"
                    );
                    early_previews += 1;
                    answer(read, "", 100);
                }
            }
            assert!(
                early_previews <= 1,
                "at most one early preview before {base_rms} RMS adaptation, got {early_previews}"
            );
            // Once adapted, subsequent ticks stay completely silent with zero reads.
            for tick in 10..50 {
                let chunk = room_noise(base_rms, 200, tick * 10);
                assert!(
                    live.poll(|| Some(chunk)).is_none(),
                    "post-adaptation tick {tick} at {base_rms} RMS should not trigger a read"
                );
            }
            assert_eq!(live.text(), LiveText::default());
            assert!(
                !live
                    .end(room_noise(base_rms, 200, 500), &Stop::default())
                    .has_voice(),
                "trailing {base_rms} RMS noise should not trigger a final read"
            );
        }
    }

    #[test]
    fn immediate_soft_speech_on_frame_zero_is_detected_and_settled() {
        for (level, duration_ms) in [(0.008, 400), (0.008, 800), (0.015, 400), (0.015, 800)] {
            let mut live = Live::default();
            // Stream soft speech from frame 0 in 200 ms meter ticks, then a 600 ms quiet pause.
            for _ in 0..(duration_ms / 200) {
                let chunk = Captured {
                    samples: vec![level; 200 * 16],
                    channels: 1,
                    sample_rate: 16_000,
                };
                if let Some(preview) = live.poll(|| Some(chunk)) {
                    assert_eq!(preview.reading, Reading::Preview);
                    answer(preview, "soft", 100);
                }
            }
            let phrase = live
                .poll(|| {
                    Some(Captured {
                        samples: vec![0.0; 600 * 16],
                        channels: 1,
                        sample_rate: 16_000,
                    })
                })
                .expect("immediate soft speech on frame 0 must trigger a phrase read");
            assert_eq!(
                phrase.reading,
                Reading::Phrase {
                    previous_language: None,
                    end: PhraseEnd::Pause,
                }
            );
            assert!(phrase.speech.has_voice());
            answer(phrase, "soft start", 200);
            assert!(live.poll(|| None).is_none());
            assert_eq!(live.text().settled, "soft start");
        }
    }

    #[test]
    fn isolated_single_frame_clicks_in_silence_do_not_trigger_reads() {
        let mut live = Live::default();
        for tick in 0..20 {
            let mut chunk = audio(0, 500);
            // Insert one 20 ms click (0.12 RMS) per half second.
            chunk.samples[160 * 16..180 * 16].fill(0.12);
            assert!(
                live.poll(|| Some(chunk)).is_none(),
                "click on tick {tick} should not trigger a read"
            );
        }
        assert_eq!(live.text(), LiveText::default());
        assert!(!live.end(audio(0, 200), &Stop::default()).has_voice());
    }

    #[test]
    fn noise_floor_survives_phrase_release_so_trailing_room_hum_stays_silent() {
        let mut live = Live::default();
        // Establish 0.008 RMS room noise over >1 s so the stationary floor adapts.
        for tick in 0..9 {
            let chunk = room_noise(0.008, 200, tick * 10);
            if let Some(read) = live.poll(|| Some(chunk)) {
                assert_eq!(read.reading, Reading::Preview);
                answer(read, "", 100);
            }
        }
        // Speak at normal level (0.2 RMS), then return to 0.008 RMS room noise.
        let mut spoken = audio(800, 0);
        spoken.samples.fill(0.2);
        spoken.samples.extend(room_noise(0.008, 600, 90).samples);
        let phrase = live.poll(|| Some(spoken)).unwrap();
        assert_eq!(
            phrase.reading,
            Reading::Phrase {
                previous_language: None,
                end: PhraseEnd::Pause,
            }
        );
        answer(phrase, "hello", 300);

        // After settling and releasing the phrase, continued room noise stays silent.
        for tick in 0..30 {
            let chunk = room_noise(0.008, 200, 120 + tick * 10);
            assert!(
                live.poll(|| Some(chunk)).is_none(),
                "post-release tick {tick} should not trigger a read"
            );
        }
        assert_eq!(
            live.text(),
            LiveText {
                settled: "hello".into(),
                provisional: String::new(),
            }
        );
        assert!(
            !live
                .end(room_noise(0.008, 200, 500), &Stop::default())
                .has_voice()
        );
    }

    #[test]
    fn filtered_empty_phrase_clears_provisional_and_does_not_loop_or_poison_next_phrase() {
        let mut live = Live::default();
        let preview = live.poll(|| Some(audio(600, 0))).unwrap();
        assert_eq!(preview.reading, Reading::Preview);
        answer(preview, "Okay. Let's go.", 200);

        let phrase = live.poll(|| Some(audio(0, 600))).unwrap();
        assert_eq!(
            phrase.reading,
            Reading::Phrase {
                previous_language: None,
                end: PhraseEnd::Pause,
            }
        );
        // Whisper filtered the audio as non-speech and returned empty text.
        answer(phrase, "", 200);

        // Subsequent silence (including an isolated 20 ms click) must not retry,
        // and the stale provisional hallucination must be cleared.
        let mut silence_with_click = audio(0, 2_000);
        silence_with_click.samples[800 * 16..820 * 16].fill(0.10);
        assert!(live.poll(|| Some(silence_with_click)).is_none());
        assert_eq!(live.text(), LiveText::default());

        // Speaking a real phrase afterwards still succeeds cleanly.
        let next = live.poll(|| Some(audio(800, 600))).unwrap();
        assert!(matches!(next.reading, Reading::Phrase { .. }));
        answer(next, "real words", 200);
        assert!(live.poll(|| None).is_none());
        assert_eq!(live.text().settled, "real words");
    }

    #[test]
    fn quiet_speech_on_a_quiet_room_floor_still_triggers_and_settles() {
        let mut live = Live::default();
        // Start with quiet room silence (0.0005 RMS).
        assert!(
            live.poll(|| Some(Captured {
                samples: vec![0.0005; 400 * 16],
                channels: 1,
                sample_rate: 16_000,
            }))
            .is_none()
        );
        // Follow with a genuinely quiet word (0.003 RMS for 400 ms) and a 600 ms pause.
        let mut quiet_word = vec![0.003; 400 * 16];
        quiet_word.extend(std::iter::repeat_n(0.0005, 600 * 16));
        let phrase = live
            .poll(|| {
                Some(Captured {
                    samples: quiet_word,
                    channels: 1,
                    sample_rate: 16_000,
                })
            })
            .unwrap();
        assert_eq!(
            phrase.reading,
            Reading::Phrase {
                previous_language: None,
                end: PhraseEnd::Pause,
            }
        );
        answer(phrase, "softly", 200);
        assert!(live.poll(|| None).is_none());
        assert_eq!(live.text().settled, "softly");
    }

    #[test]
    fn sudden_fan_onset_adapts_and_stops_firing_reads() {
        let mut live = Live::default();
        // Start in a quiet room (0.0005 RMS).
        assert!(
            live.poll(|| Some(Captured {
                samples: vec![0.0005; 600 * 16],
                channels: 1,
                sample_rate: 16_000,
            }))
            .is_none()
        );
        // A laptop fan turns on abruptly at 0.008 RMS and stays steady.
        // During the first ~4 s adaptation window at most preview reads may
        // run (which Whisper's filter answers with empty text); once adapted,
        // subsequent ticks must produce zero reads and settle nothing.
        for tick in 0..25 {
            let chunk = room_noise(0.008, 200, tick * 10);
            if let Some(read) = live.poll(|| Some(chunk)) {
                assert_eq!(read.reading, Reading::Preview);
                answer(read, "", 100);
            }
        }
        // After adaptation (5 seconds of steady fan), 6 more seconds stay completely silent.
        for tick in 25..55 {
            let chunk = room_noise(0.008, 200, tick * 10);
            assert!(
                live.poll(|| Some(chunk)).is_none(),
                "post-adaptation tick {tick} should not trigger a read"
            );
        }
        assert_eq!(live.text(), LiveText::default());
        assert!(
            !live
                .end(room_noise(0.008, 200, 600), &Stop::default())
                .has_voice()
        );
    }
}
