use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::{
    AudioSource, DictationError, Engine, Meter, ModelStore, Recording, Speech, Stop, Transcriber,
    Transcript,
};

/// One dictation at a time for the whole app: start, then stop and read what
/// was said. It owns the recording that is going on and the model it loaded
/// last, and holds its parts only through their traits.
pub struct Dictation {
    engine: Arc<dyn Engine>,
    source: Box<dyn AudioSource>,
    store: ModelStore,
    recording: Option<Box<dyn Recording>>,
    loaded: Option<Loaded>,
}

struct Loaded {
    transcriber: Box<dyn Transcriber>,
    used: Instant,
}

impl Dictation {
    pub fn new(engine: Arc<dyn Engine>, source: Box<dyn AudioSource>, store: ModelStore) -> Self {
        Self {
            engine,
            source,
            store,
            recording: None,
            loaded: None,
        }
    }

    /// Starts listening. Refused before the microphone opens when the model
    /// that would read the speech is not here, so nobody talks to no one.
    /// The meter shows the recording without waiting for it, and `stop` ends
    /// one that is still opening.
    pub fn start(&mut self, stop: &Stop) -> Result<Arc<dyn Meter>, DictationError> {
        if self.recording.is_some() {
            return Err(DictationError::AlreadyRecording);
        }
        if !self.store.installed(self.engine.as_ref()) {
            return Err(DictationError::ModelMissing);
        }
        let recording = self.source.start(stop)?;
        let meter = recording.meter();
        self.recording = Some(recording);
        Ok(meter)
    }

    /// Stops listening and throws away what was heard.
    pub fn cancel(&mut self) {
        self.recording = None;
    }

    /// Stops listening and reads what was heard. A recording with no voice in
    /// it is an empty transcript, without asking the engine.
    pub fn finish(&mut self, stop: &Stop) -> Result<Transcript, DictationError> {
        let recording = self.recording.take().ok_or(DictationError::NotRecording)?;
        let speech = Speech::from_captured(&recording.finish()?);
        if !speech.has_voice() {
            return Ok(Transcript {
                text: String::new(),
                language: None,
            });
        }
        let transcriber = self.transcriber()?;
        // Loading takes a while, and an engine may ask only after its first step.
        if stop.stopped() {
            return Err(DictationError::NotRecording);
        }
        let transcript = transcriber.transcribe(&speech, stop)?;
        Ok(Transcript {
            text: transcript.text.trim().to_string(),
            ..transcript
        })
    }

    /// Lets go of a loaded model nobody has used for `idle`: it holds as
    /// much memory as its file is long.
    pub fn unload_idle(&mut self, idle: Duration) {
        self.loaded.take_if(|loaded| loaded.used.elapsed() >= idle);
    }

    fn transcriber(&mut self) -> Result<&mut dyn Transcriber, DictationError> {
        if self.loaded.is_none() {
            let model = self.store.read(self.engine.as_ref())?;
            self.loaded = Some(Loaded {
                transcriber: self.engine.load(&model)?,
                used: Instant::now(),
            });
        }
        let loaded = self.loaded.as_mut().expect("loaded above");
        loaded.used = Instant::now();
        Ok(loaded.transcriber.as_mut())
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;
    use crate::{Captured, ModelDescriptor};

    const MODEL: ModelDescriptor = ModelDescriptor {
        file_name: "small.bin",
        url: "",
        // `printf model | sha256sum`
        sha256: "9372c470eeadd5ecd9c3c74c2b3cb633f8e2f2fad799250a0f70d652b6b825e4",
        bytes: 5,
    };

    /// Says how many samples it was handed, and counts its loads.
    struct FakeEngine {
        loads: Arc<AtomicUsize>,
    }

    struct FakeTranscriber(String);

    impl Engine for FakeEngine {
        fn id(&self) -> &'static str {
            "first"
        }
        fn model(&self) -> &'static ModelDescriptor {
            &MODEL
        }
        fn load(&self, model: &[u8]) -> Result<Box<dyn Transcriber>, DictationError> {
            self.loads.fetch_add(1, Ordering::SeqCst);
            Ok(Box::new(FakeTranscriber(
                String::from_utf8_lossy(model).into_owned(),
            )))
        }
    }

    impl Transcriber for FakeTranscriber {
        fn transcribe(&mut self, speech: &Speech, _: &Stop) -> Result<Transcript, DictationError> {
            Ok(Transcript {
                text: format!("  {} heard {} samples \n", self.0, speech.samples().len()),
                language: Some("ko".into()),
            })
        }
    }

    /// Hands over what the test put in, once for each recording.
    struct FakeSource {
        captured: Captured,
        open: Arc<Mutex<usize>>,
        refuse: bool,
    }

    struct FakeRecording {
        captured: Captured,
        open: Arc<Mutex<usize>>,
    }

    impl AudioSource for FakeSource {
        fn start(&mut self, _: &Stop) -> Result<Box<dyn Recording>, DictationError> {
            if self.refuse {
                return Err(DictationError::MicrophoneUnavailable("denied".into()));
            }
            *self.open.lock().unwrap() += 1;
            Ok(Box::new(FakeRecording {
                captured: self.captured.clone(),
                open: self.open.clone(),
            }))
        }
    }

    struct FakeMeter;

    impl Meter for FakeMeter {
        fn level(&self) -> f32 {
            0.25
        }
        fn ended(&self) -> Option<crate::Ended> {
            None
        }
    }

    impl Recording for FakeRecording {
        fn meter(&self) -> Arc<dyn Meter> {
            Arc::new(FakeMeter)
        }
        fn finish(self: Box<Self>) -> Result<Captured, DictationError> {
            Ok(self.captured.clone())
        }
    }

    impl Drop for FakeRecording {
        fn drop(&mut self) {
            *self.open.lock().unwrap() -= 1;
        }
    }

    fn voice() -> Captured {
        let samples = (0..48_000)
            .map(|i| ((i as f32) * 0.05).sin() * 0.3)
            .collect();
        Captured {
            samples,
            channels: 1,
            sample_rate: 48_000,
        }
    }

    struct Bench {
        dictation: Dictation,
        loads: Arc<AtomicUsize>,
        open: Arc<Mutex<usize>>,
        _root: tempfile::TempDir,
    }

    fn bench(captured: Captured, refuse: bool) -> Bench {
        let root = tempfile::tempdir().unwrap();
        let loads = Arc::new(AtomicUsize::new(0));
        let open = Arc::new(Mutex::new(0));
        let engine = Arc::new(FakeEngine {
            loads: loads.clone(),
        });
        let source = Box::new(FakeSource {
            captured,
            open: open.clone(),
            refuse,
        });
        let dictation = Dictation::new(engine, source, ModelStore::new(root.path()));
        Bench {
            dictation,
            loads,
            open,
            _root: root,
        }
    }

    fn put(bench: &Bench) {
        let path = bench.dictation.store.path(bench.dictation.engine.as_ref());
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, b"model").unwrap();
    }

    #[test]
    fn what_was_said_comes_back_trimmed() {
        let mut bench = bench(voice(), false);
        put(&bench);
        let meter = bench.dictation.start(&Stop::default()).unwrap();
        assert!(bench.dictation.recording.is_some());
        assert_eq!(meter.level(), 0.25);
        let transcript = bench.dictation.finish(&Stop::default()).unwrap();
        assert_eq!(transcript.text, "model heard 16000 samples");
        assert_eq!(transcript.language.as_deref(), Some("ko"));
        assert!(!bench.dictation.recording.is_some());
        assert_eq!(*bench.open.lock().unwrap(), 0);
    }

    #[test]
    fn a_model_changed_on_disk_is_never_handed_to_the_engine() {
        let mut bench = bench(voice(), false);
        put(&bench);
        let path = bench.dictation.store.path(bench.dictation.engine.as_ref());
        std::fs::write(&path, b"MODEL").unwrap();
        bench.dictation.start(&Stop::default()).unwrap();
        assert_eq!(
            bench.dictation.finish(&Stop::default()),
            Err(DictationError::ModelMissing)
        );
        assert_eq!(bench.loads.load(Ordering::SeqCst), 0);
        assert!(!path.exists());
    }

    #[test]
    fn the_microphone_stays_closed_while_the_model_is_missing() {
        let mut bench = bench(voice(), false);
        assert_eq!(
            bench.dictation.start(&Stop::default()).err(),
            Some(DictationError::ModelMissing)
        );
        assert!(!bench.dictation.recording.is_some());
        assert_eq!(*bench.open.lock().unwrap(), 0);
    }

    #[test]
    fn a_second_start_is_refused_and_a_stop_without_a_start_too() {
        let mut bench = bench(voice(), false);
        put(&bench);
        assert_eq!(
            bench.dictation.finish(&Stop::default()),
            Err(DictationError::NotRecording)
        );
        bench.dictation.start(&Stop::default()).unwrap();
        assert_eq!(
            bench.dictation.start(&Stop::default()).err(),
            Some(DictationError::AlreadyRecording)
        );
        assert_eq!(*bench.open.lock().unwrap(), 1);
    }

    #[test]
    fn a_cancelled_recording_closes_the_microphone_and_reads_nothing() {
        let mut bench = bench(voice(), false);
        put(&bench);
        bench.dictation.start(&Stop::default()).unwrap();
        bench.dictation.cancel();
        assert_eq!(*bench.open.lock().unwrap(), 0);
        assert_eq!(bench.loads.load(Ordering::SeqCst), 0);
        assert_eq!(
            bench.dictation.finish(&Stop::default()),
            Err(DictationError::NotRecording)
        );
    }

    #[test]
    fn silence_is_an_empty_transcript_and_loads_no_model() {
        let silent = Captured {
            samples: vec![0.0; 48_000],
            channels: 1,
            sample_rate: 48_000,
        };
        let mut bench = bench(silent, false);
        put(&bench);
        bench.dictation.start(&Stop::default()).unwrap();
        let transcript = bench.dictation.finish(&Stop::default()).unwrap();
        assert_eq!(
            transcript,
            Transcript {
                text: String::new(),
                language: None
            }
        );
        assert_eq!(bench.loads.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn a_refused_microphone_says_so() {
        let mut bench = bench(voice(), true);
        put(&bench);
        assert_eq!(
            bench.dictation.start(&Stop::default()).err(),
            Some(DictationError::MicrophoneUnavailable("denied".into()))
        );
        assert!(!bench.dictation.recording.is_some());
    }

    #[test]
    fn a_model_is_loaded_once_kept_while_used_and_let_go_when_idle() {
        let mut bench = bench(voice(), false);
        put(&bench);
        for _ in 0..2 {
            bench.dictation.start(&Stop::default()).unwrap();
            bench.dictation.finish(&Stop::default()).unwrap();
        }
        assert_eq!(bench.loads.load(Ordering::SeqCst), 1);
        bench.dictation.unload_idle(Duration::from_secs(60));
        assert!(bench.dictation.loaded.is_some());
        bench.dictation.unload_idle(Duration::ZERO);
        assert!(!bench.dictation.loaded.is_some());
        bench.dictation.start(&Stop::default()).unwrap();
        bench.dictation.finish(&Stop::default()).unwrap();
        assert_eq!(bench.loads.load(Ordering::SeqCst), 2);
    }

    #[cfg(feature = "microphone")]
    #[test]
    fn what_was_heard_before_a_real_stop_is_still_transcribed() {
        use crate::Listener;
        use crate::heard::{Format, Heard};

        struct StoppedSource(Arc<Heard>);
        struct StoppedRecording(Arc<Heard>);

        impl AudioSource for StoppedSource {
            fn start(&mut self, _: &Stop) -> Result<Box<dyn Recording>, DictationError> {
                Ok(Box::new(StoppedRecording(Arc::clone(&self.0))))
            }
        }
        impl Recording for StoppedRecording {
            fn meter(&self) -> Arc<dyn Meter> {
                self.0.clone()
            }
            fn finish(self: Box<Self>) -> Result<Captured, DictationError> {
                self.0.take()
            }
        }

        let root = tempfile::tempdir().unwrap();
        let loads = Arc::new(AtomicUsize::new(0));
        let engine = Arc::new(FakeEngine {
            loads: loads.clone(),
        });
        let heard = Arc::new(Heard::new(Format {
            channels: 1,
            sample_rate: 48_000,
        }));
        let mut dictation = Dictation::new(
            engine,
            Box::new(StoppedSource(Arc::clone(&heard))),
            ModelStore::new(root.path()),
        );
        let path = dictation.store.path(dictation.engine.as_ref());
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, b"model").unwrap();

        let meter = dictation.start(&Stop::default()).unwrap();
        heard.hear(&voice().samples);
        heard.fail("device_not_available: unplugged".into());
        assert_eq!(meter.ended(), Some(crate::Ended::Gone));

        let transcript = dictation.finish(&Stop::default()).unwrap();
        assert_eq!(transcript.text, "model heard 16000 samples");
    }
}
