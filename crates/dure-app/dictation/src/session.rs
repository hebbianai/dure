use std::sync::{Arc, Mutex, Weak, mpsc};
use std::time::{Duration, Instant};

use crate::{
    AudioSource, DictationError, Engine, Meter, ModelStore, Recording, Speech, Stop, Transcriber,
    Transcript,
};

/// One dictation at a time for the whole app. A cold model starts loading
/// alongside the microphone. A warm model is reused across turns.
pub struct Dictation {
    engine: Arc<dyn Engine>,
    source: Box<dyn AudioSource>,
    store: ModelStore,
    recording: Option<Box<dyn Recording>>,
    model: Option<Model>,
    /// A quick retry can rejoin a load that is still in progress. A cancelled
    /// turn alone never keeps the result alive.
    pending: Weak<Load>,
    // Each worker keeps a sender until even an unclaimed model is dropped.
    // The receiver disconnects once shutdown and all workers let go.
    workers: (mpsc::Sender<()>, mpsc::Receiver<()>),
}

// The worker holds the receiver alive for a retry, but never locks it.
// Only the session consumes the result, once.
type Load = Mutex<mpsc::Receiver<Result<Box<dyn Transcriber>, DictationError>>>;

enum Model {
    Loading(Arc<Load>),
    Ready {
        transcriber: Box<dyn Transcriber>,
        // None when the last turn's idle timer expired during this turn.
        used: Option<Instant>,
    },
}

impl Dictation {
    pub fn new(engine: Arc<dyn Engine>, source: Box<dyn AudioSource>, store: ModelStore) -> Self {
        Self {
            engine,
            source,
            store,
            recording: None,
            model: None,
            pending: Weak::new(),
            workers: mpsc::channel(),
        }
    }

    /// Starts listening. Refused before the microphone opens when the model
    /// that would read the speech is not here, so nobody talks to no one.
    /// The meter shows the recording without waiting for the model, and
    /// `stop` ends one that is still opening.
    pub fn start(&mut self, stop: &Stop) -> Result<Arc<dyn Meter>, DictationError> {
        if self.recording.is_some() {
            return Err(DictationError::AlreadyRecording);
        }
        if !self.store.installed(self.engine.as_ref()) {
            return Err(DictationError::ModelMissing);
        }
        if self.model.is_none() {
            self.model = Some(Model::Loading(self.load()?));
        }
        let recording = self
            .source
            .start(stop)
            .inspect_err(|_| self.discard_unused_model())?;
        let meter = recording.meter();
        self.recording = Some(recording);
        Ok(meter)
    }

    fn load(&mut self) -> Result<Arc<Load>, DictationError> {
        if let Some(pending) = self.pending.upgrade() {
            return Ok(pending);
        }
        let engine = Arc::clone(&self.engine);
        let store = self.store.clone();
        let (send, receive) = mpsc::channel();
        let load = Arc::new(Mutex::new(receive));
        let pending = Arc::clone(&load);
        let worker = self.workers.0.clone();
        std::thread::Builder::new()
            .name("dictation-model-load".into())
            .spawn(move || {
                let result = store
                    .read(engine.as_ref())
                    .and_then(|bytes| engine.load(&bytes));
                let _ = send.send(result);
                drop(pending);
                drop(worker);
            })
            .map_err(|error| DictationError::EngineFailed(error.to_string()))?;
        self.pending = Arc::downgrade(&load);
        Ok(load)
    }

    /// Stops listening without waiting for model I/O.
    pub fn cancel(&mut self) {
        self.recording = None;
        self.discard_unused_model();
    }

    fn discard_unused_model(&mut self) {
        self.model
            .take_if(|model| !matches!(model, Model::Ready { used: Some(_), .. }));
    }

    /// Release graphics resources before process exit, within the caller's
    /// remaining shutdown budget. Only shutdown and transcription ever wait.
    pub fn shutdown(self, deadline: Instant) {
        drop(self.recording);
        drop(self.model);
        let (workers, done) = self.workers;
        drop(workers);
        let _ = done.recv_timeout(deadline.saturating_duration_since(Instant::now()));
    }

    /// Stops listening and reads what was heard. Silence needs no decoding.
    pub fn finish(&mut self, stop: &Stop) -> Result<Transcript, DictationError> {
        let recording = self.recording.take().ok_or(DictationError::NotRecording)?;
        let speech = Speech::from_captured(
            &recording
                .finish()
                .inspect_err(|_| self.discard_unused_model())?,
        );
        if !speech.has_voice() {
            self.discard_unused_model();
            return Ok(Transcript {
                text: String::new(),
                language: None,
            });
        }
        let mut transcriber = match self.model.take().expect("start supplied the model") {
            Model::Loading(load) => {
                self.pending = Weak::new();
                load.lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .recv()
                    .map_err(|_| DictationError::EngineFailed("model loader stopped".into()))??
            }
            Model::Ready { transcriber, .. } => transcriber,
        };
        let result = if stop.stopped() {
            Err(DictationError::NotRecording)
        } else {
            transcriber.transcribe(&speech, stop)
        };
        self.model = Some(Model::Ready {
            transcriber,
            used: Some(Instant::now()),
        });
        let transcript = result?;
        Ok(Transcript {
            text: transcript.text.trim().to_string(),
            ..transcript
        })
    }

    /// The previous turn's idle timer can fire while this one is recording.
    pub fn unload_idle(&mut self, idle: Duration) {
        if let Some(Model::Ready { used, .. }) = &mut self.model {
            used.take_if(|last| last.elapsed() >= idle);
            if used.is_none() && self.recording.is_none() {
                self.model = None;
            }
        }
    }
}

#[cfg(test)]
mod tests {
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
        on_load: Option<Box<dyn Fn() + Send + Sync>>,
        loads: Arc<AtomicUsize>,
        readings: Arc<AtomicUsize>,
    }

    struct FakeTranscriber(String, Arc<AtomicUsize>);

    impl Engine for FakeEngine {
        fn id(&self) -> &'static str {
            "first"
        }
        fn model(&self) -> &'static ModelDescriptor {
            &MODEL
        }
        fn load(&self, model: &[u8]) -> Result<Box<dyn Transcriber>, DictationError> {
            self.loads.fetch_add(1, Ordering::SeqCst);
            if let Some(on_load) = &self.on_load {
                on_load();
            }
            Ok(Box::new(FakeTranscriber(
                String::from_utf8_lossy(model).into_owned(),
                self.readings.clone(),
            )))
        }
    }

    impl Transcriber for FakeTranscriber {
        fn transcribe(&mut self, speech: &Speech, _: &Stop) -> Result<Transcript, DictationError> {
            self.1.fetch_add(1, Ordering::SeqCst);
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
        wait_for_load: Option<mpsc::Receiver<()>>,
    }

    struct FakeRecording {
        captured: Captured,
        open: Arc<Mutex<usize>>,
    }

    impl AudioSource for FakeSource {
        fn start(&mut self, _: &Stop) -> Result<Box<dyn Recording>, DictationError> {
            if let Some(loading) = self.wait_for_load.take() {
                loading.recv_timeout(Duration::from_secs(5)).unwrap();
            }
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
        readings: Arc<AtomicUsize>,
        loads: Arc<AtomicUsize>,
        open: Arc<Mutex<usize>>,
        _root: tempfile::TempDir,
    }

    fn bench(captured: Captured) -> Bench {
        setup(captured, false, None, None)
    }

    fn setup(
        captured: Captured,
        refuse: bool,
        on_load: Option<Box<dyn Fn() + Send + Sync>>,
        wait_for_load: Option<mpsc::Receiver<()>>,
    ) -> Bench {
        let root = tempfile::tempdir().unwrap();
        let loads = Arc::new(AtomicUsize::new(0));
        let open = Arc::new(Mutex::new(0));
        let readings = Arc::new(AtomicUsize::new(0));
        let engine = Arc::new(FakeEngine {
            on_load,
            loads: loads.clone(),
            readings: readings.clone(),
        });
        let source = Box::new(FakeSource {
            captured,
            open: open.clone(),
            refuse,
            wait_for_load,
        });
        let dictation = Dictation::new(engine, source, ModelStore::new(root.path()));
        Bench {
            dictation,
            loads,
            readings,
            open,
            _root: root,
        }
    }

    fn put(bench: &Bench) {
        let path = bench.dictation.store.path(bench.dictation.engine.as_ref());
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, b"model").unwrap();
    }

    fn loading_bench(captured: Captured, refuse: bool) -> (Bench, mpsc::Sender<()>) {
        let (loading, started) = mpsc::channel();
        let (resume, waiting) = mpsc::channel();
        let waiting = Mutex::new(waiting);
        let hold_load = move || {
            loading.send(()).unwrap();
            waiting
                .lock()
                .unwrap()
                .recv_timeout(Duration::from_secs(5))
                .unwrap();
        };
        let bench = setup(captured, refuse, Some(Box::new(hold_load)), Some(started));
        put(&bench);
        (bench, resume)
    }

    #[test]
    fn the_model_loads_while_the_source_opens_and_does_not_hold_up_capture() {
        let (mut bench, resume) = loading_bench(voice(), false);
        let meter = bench.dictation.start(&Stop::default()).unwrap();
        assert_eq!(meter.level(), 0.25);
        assert_eq!(*bench.open.lock().unwrap(), 1);
        assert_eq!(bench.readings.load(Ordering::SeqCst), 0);
        resume.send(()).unwrap();
        let said = bench.dictation.finish(&Stop::default()).unwrap();
        assert_eq!(said.text, "model heard 16000 samples");
        assert_eq!(bench.loads.load(Ordering::SeqCst), 1);
        assert_eq!(bench.readings.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn a_retry_after_cancel_can_use_the_same_unfinished_load() {
        let (mut bench, resume) = loading_bench(voice(), false);
        let dictation = &mut bench.dictation;
        dictation.start(&Stop::default()).unwrap();
        dictation.cancel();
        assert_eq!(*bench.open.lock().unwrap(), 0);
        dictation.start(&Stop::default()).unwrap();
        resume.send(()).unwrap();
        assert_eq!(
            dictation.finish(&Stop::default()).unwrap().text,
            "model heard 16000 samples"
        );
        assert_eq!(bench.loads.load(Ordering::SeqCst), 1);
        assert_eq!(bench.readings.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn a_cancelled_load_releases_its_transcriber_before_reporting_completion() {
        let (mut bench, resume) = loading_bench(voice(), false);
        bench.dictation.start(&Stop::default()).unwrap();
        bench.dictation.cancel();
        let (workers, done) = bench.dictation.workers;
        drop(workers);
        assert_eq!(done.try_recv(), Err(mpsc::TryRecvError::Empty));
        resume.send(()).unwrap();
        assert_eq!(
            done.recv_timeout(Duration::from_secs(5)),
            Err(mpsc::RecvTimeoutError::Disconnected)
        );
        // Only the bench and its engine still own the counter.
        assert_eq!(Arc::strong_count(&bench.readings), 2);
    }

    #[test]
    fn shutdown_closes_capture_even_when_loading_outlasts_the_deadline() {
        let (mut bench, resume) = loading_bench(voice(), false);
        bench.dictation.start(&Stop::default()).unwrap();
        bench.dictation.shutdown(Instant::now());
        assert_eq!(*bench.open.lock().unwrap(), 0);
        resume.send(()).unwrap();
    }

    #[test]
    fn what_was_said_comes_back_trimmed() {
        let mut bench = bench(voice());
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
        let mut bench = bench(voice());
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
        put(&bench);
        bench.dictation.start(&Stop::default()).unwrap();
        assert!(bench.dictation.finish(&Stop::default()).is_ok());
        assert_eq!(bench.loads.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn the_microphone_stays_closed_while_the_model_is_missing() {
        let mut bench = bench(voice());
        assert_eq!(
            bench.dictation.start(&Stop::default()).err(),
            Some(DictationError::ModelMissing)
        );
        assert!(!bench.dictation.recording.is_some());
        assert_eq!(*bench.open.lock().unwrap(), 0);
    }

    #[test]
    fn a_second_start_is_refused_and_a_stop_without_a_start_too() {
        let mut bench = bench(voice());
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
        let (mut bench, resume) = loading_bench(voice(), false);
        bench.dictation.start(&Stop::default()).unwrap();
        bench.dictation.cancel();
        resume.send(()).unwrap();
        assert_eq!(*bench.open.lock().unwrap(), 0);
        assert_eq!(bench.loads.load(Ordering::SeqCst), 1);
        assert_eq!(bench.readings.load(Ordering::SeqCst), 0);
        assert!(bench.dictation.model.is_none());
        assert_eq!(
            bench.dictation.finish(&Stop::default()),
            Err(DictationError::NotRecording)
        );
    }

    #[test]
    fn silence_is_an_empty_transcript_and_never_decoded() {
        let silent = Captured {
            samples: vec![0.0; 48_000],
            channels: 1,
            sample_rate: 48_000,
        };
        let (mut bench, resume) = loading_bench(silent, false);
        bench.dictation.start(&Stop::default()).unwrap();
        let transcript = bench.dictation.finish(&Stop::default()).unwrap();
        resume.send(()).unwrap();
        assert_eq!(
            transcript,
            Transcript {
                text: String::new(),
                language: None
            }
        );
        assert_eq!(bench.loads.load(Ordering::SeqCst), 1);
        assert_eq!(bench.readings.load(Ordering::SeqCst), 0);
        assert!(bench.dictation.model.is_none());
    }

    #[test]
    fn a_refused_microphone_says_so() {
        let (mut bench, resume) = loading_bench(voice(), true);
        assert_eq!(
            bench.dictation.start(&Stop::default()).err(),
            Some(DictationError::MicrophoneUnavailable("denied".into()))
        );
        resume.send(()).unwrap();
        assert!(!bench.dictation.recording.is_some());
        assert!(bench.dictation.model.is_none());
        assert_eq!(bench.readings.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn an_idle_timer_during_capture_defers_release_until_cancel_or_next_idle() {
        let mut bench = bench(voice());
        put(&bench);
        let dictation = &mut bench.dictation;
        for _ in 0..2 {
            dictation.start(&Stop::default()).unwrap();
            dictation.unload_idle(Duration::ZERO);
            dictation.finish(&Stop::default()).unwrap();
        }
        assert_eq!(bench.loads.load(Ordering::SeqCst), 1);
        dictation.start(&Stop::default()).unwrap();
        dictation.cancel();
        assert!(dictation.model.is_some());
        dictation.start(&Stop::default()).unwrap();
        dictation.unload_idle(Duration::ZERO);
        dictation.cancel();
        assert!(dictation.model.is_none());
    }

    #[test]
    fn a_model_is_loaded_once_kept_while_used_and_let_go_when_idle() {
        let mut bench = bench(voice());
        put(&bench);
        for _ in 0..2 {
            bench.dictation.start(&Stop::default()).unwrap();
            bench.dictation.finish(&Stop::default()).unwrap();
        }
        assert_eq!(bench.loads.load(Ordering::SeqCst), 1);
        bench.dictation.unload_idle(Duration::from_secs(60));
        assert!(bench.dictation.model.is_some());
        bench.dictation.unload_idle(Duration::ZERO);
        assert!(!bench.dictation.model.is_some());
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
        let readings = Arc::new(AtomicUsize::new(0));
        let engine = Arc::new(FakeEngine {
            on_load: None,
            loads: loads.clone(),
            readings,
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
