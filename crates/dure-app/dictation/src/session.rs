use std::sync::{Arc, Mutex, Weak, mpsc};
use std::time::{Duration, Instant};

use crate::{
    AudioSource, DictationError, Engine, LiveText, Meter, ModelStore, Recording, Stop, Transcriber,
    Transcript,
};

/// How long to retain the model and any preparation for another recording.
pub const MODEL_IDLE: Duration = Duration::from_secs(5 * 60);

/// One dictation at a time for the whole app. A cold model starts loading
/// alongside the microphone. A warm model is reused across turns.
pub struct Dictation {
    engine: Arc<dyn Engine>,
    source: Box<dyn AudioSource>,
    store: ModelStore,
    recording: Option<Box<dyn Recording>>,
    model: Option<Arc<Mutex<Model>>>,
    // The last completed turn keeps the model warm until its idle timer fires.
    used: Option<Instant>,
    live: crate::live::Live,
    /// A quick retry can rejoin a load that is still in progress. A cancelled
    /// turn alone never keeps the result alive.
    pending: Weak<Mutex<Model>>,
    // Each worker keeps a sender until even an unclaimed model is dropped.
    // The receiver disconnects once shutdown and all workers let go.
    workers: (mpsc::Sender<()>, mpsc::Receiver<()>),
}

type Loaded = Result<Box<dyn Transcriber>, DictationError>;

enum Model {
    Loading(mpsc::Receiver<Loaded>),
    Ready(Loaded),
}

impl Model {
    // Only the reading worker or finish takes this lock, never a meter poll.
    fn acquire(&mut self) -> Result<&mut (dyn Transcriber + 'static), DictationError> {
        if let Model::Loading(load) = self {
            *self = Model::Ready(
                load.recv()
                    .map_err(|_| DictationError::EngineFailed("model loader stopped".into()))?,
            );
        }
        match self {
            Model::Ready(result) => result.as_deref_mut().map_err(|error| error.clone()),
            Model::Loading(_) => unreachable!(),
        }
    }
}

impl Dictation {
    pub fn new(engine: Arc<dyn Engine>, source: Box<dyn AudioSource>, store: ModelStore) -> Self {
        Self {
            engine,
            source,
            store,
            recording: None,
            model: None,
            used: None,
            live: Default::default(),
            pending: Weak::new(),
            workers: mpsc::channel(),
        }
    }

    /// Replaces the engine used for future recordings. Refuses while a
    /// recording is open so switching never disrupts an active dictation.
    /// Keeps the loaded model warm when the engine and model are unchanged.
    pub fn set_engine(&mut self, engine: Arc<dyn Engine>) -> Result<(), DictationError> {
        if self.recording.is_some() {
            return Err(DictationError::AlreadyRecording);
        }
        if self.engine.id() == engine.id() && self.engine.model() == engine.model() {
            return Ok(());
        }
        self.source.keep_warm(false);
        self.engine = engine;
        self.model = None;
        self.used = None;
        self.pending = Weak::new();
        Ok(())
    }

    /// Starts listening. Refused before the microphone opens when the model
    /// that would read the speech is not here, so nobody talks to no one.
    /// The meter shows the recording without waiting for the model, and
    /// `stop` ends one that is still opening.
    pub fn start(&mut self, stop: &Stop) -> Result<Arc<dyn Meter>, DictationError> {
        if self.recording.is_some() {
            return Err(DictationError::AlreadyRecording);
        }
        if !self.engine.supported() {
            return Err(DictationError::EngineUnsupported);
        }
        if !self.store.installed(self.engine.as_ref()) {
            return Err(DictationError::ModelMissing);
        }
        if self.model.is_none() {
            self.model = Some(self.load()?);
        }
        let recording = self
            .source
            .start(stop)
            .inspect_err(|_| self.discard_unused_model())?;
        let meter = recording.meter();
        self.recording = Some(recording);
        Ok(meter)
    }

    fn load(&mut self) -> Result<Arc<Mutex<Model>>, DictationError> {
        if let Some(pending) = self.pending.upgrade() {
            return Ok(pending);
        }
        let engine = Arc::clone(&self.engine);
        let store = self.store.clone();
        let (send, receive) = mpsc::channel();
        let model = Arc::new(Mutex::new(Model::Loading(receive)));
        self.run(model.clone(), move |_| {
            let result = store
                .read(engine.as_ref())
                .and_then(|bytes| engine.load(&bytes));
            let _ = send.send(result);
        })?;
        self.pending = Arc::downgrade(&model);
        Ok(model)
    }

    fn run(
        &self,
        model: Arc<Mutex<Model>>,
        work: impl FnOnce(&Mutex<Model>) + Send + 'static,
    ) -> Result<(), DictationError> {
        let worker = self.workers.0.clone();
        std::thread::Builder::new()
            .name("dictation-reader".into())
            .spawn(move || {
                work(&model);
                drop(model);
                drop(worker);
            })
            .map_err(|error| DictationError::EngineFailed(error.to_string()))?;
        Ok(())
    }

    /// Poll beside the level meter. Returns the current words immediately,
    /// starting at most one new reading. Without a follower, finish reads
    /// the whole recording as usual.
    pub fn progress(&mut self) -> Result<LiveText, DictationError> {
        let recording = self
            .recording
            .as_deref()
            .ok_or(DictationError::NotRecording)?;
        if let Some(read) = self.live.poll(|| recording.drain()) {
            let model = self.model.as_ref().expect("start supplied the model");
            self.pending = Arc::downgrade(model);
            // A failed spawn disconnects this guess. The session still owns
            // all the sound and the same model for the final reading.
            let _ = self.run(model.clone(), move |model| {
                let mut guard = model.lock().unwrap_or_else(|lost| lost.into_inner());
                if let Ok(engine) = guard.acquire() {
                    read.run(engine);
                }
            });
        }
        Ok(self.live.text())
    }

    /// Stops listening without waiting for model I/O.
    pub fn cancel(&mut self) {
        self.live = Default::default();
        self.recording = None;
        self.discard_unused_model();
    }

    fn discard_unused_model(&mut self) {
        if self.used.is_none() {
            self.model = None;
        }
    }

    /// Release graphics resources before process exit, within the caller's
    /// remaining shutdown budget. Only shutdown and transcription ever wait.
    pub fn shutdown(self, deadline: Instant) {
        drop(self.live);
        drop(self.recording);
        drop(self.source);
        drop(self.model);
        let (workers, done) = self.workers;
        drop(workers);
        let _ = done.recv_timeout(deadline.saturating_duration_since(Instant::now()));
    }

    /// Stops listening and reads what was heard. Silence needs no decoding.
    pub fn finish(&mut self, stop: &Stop) -> Result<Transcript, DictationError> {
        let recording = self.recording.take().ok_or(DictationError::NotRecording)?;
        let mut live = std::mem::take(&mut self.live);
        let tail = recording
            .finish()
            .inspect_err(|_| self.discard_unused_model())?;
        let speech = live.end(tail, stop);
        let has_voice = speech.has_voice();
        if !has_voice && !live.has_settled() {
            self.discard_unused_model();
            return Ok(live.finish(None));
        }
        self.pending = Weak::new();
        let model = self.model.take().expect("start supplied the model");
        let mut guard = model.lock().unwrap_or_else(|lost| lost.into_inner());
        let transcriber = guard.acquire()?;
        let result = if stop.stopped() {
            Err(DictationError::NotRecording)
        } else if has_voice {
            transcriber
                .transcribe(&speech, live.phrase(crate::PhraseEnd::Cut), stop)
                .map(Some)
        } else {
            Ok(None)
        };
        drop(guard);
        // A launch must not compete with the final read.
        if !stop.stopped() {
            self.source.keep_warm(true);
        }
        self.model = Some(model);
        self.used = Some(Instant::now());
        Ok(live.finish(result?))
    }

    /// The previous turn's idle timer can fire while this one is recording.
    pub fn unload_idle(&mut self, idle: Duration) {
        if self.used.take_if(|last| last.elapsed() >= idle).is_some() {
            self.source.keep_warm(false);
        }
        if self.recording.is_none() {
            self.discard_unused_model();
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;
    use crate::{Captured, ModelDescriptor, Speech};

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
        fn transcribe(
            &mut self,
            speech: &Speech,
            _: crate::Reading,
            _: &Stop,
        ) -> Result<Transcript, DictationError> {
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
        warm: Arc<Mutex<bool>>,
        refuse: bool,
        wait_for_load: Option<mpsc::Receiver<()>>,
    }

    struct FakeRecording {
        captured: Mutex<Captured>,
        open: Arc<Mutex<usize>>,
    }

    impl AudioSource for FakeSource {
        fn keep_warm(&mut self, warm: bool) {
            if warm {
                assert_eq!(*self.open.lock().unwrap(), 0);
            }
            *self.warm.lock().unwrap() = warm;
        }

        fn start(&mut self, _: &Stop) -> Result<Box<dyn Recording>, DictationError> {
            *self.warm.lock().unwrap() = false;
            if let Some(loading) = self.wait_for_load.take() {
                loading.recv_timeout(Duration::from_secs(5)).unwrap();
            }
            if self.refuse {
                return Err(DictationError::MicrophoneUnavailable("denied".into()));
            }
            *self.open.lock().unwrap() += 1;
            Ok(Box::new(FakeRecording {
                captured: Mutex::new(self.captured.clone()),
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
        fn drain(&self) -> Option<Captured> {
            let mut captured = self.captured.lock().unwrap();
            Some(Captured {
                samples: std::mem::take(&mut captured.samples),
                ..*captured
            })
        }
        fn finish(self: Box<Self>) -> Result<Captured, DictationError> {
            Ok(self.drain().unwrap())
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
        warm: Arc<Mutex<bool>>,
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
        let warm = Arc::new(Mutex::new(false));
        let source = Box::new(FakeSource {
            warm: warm.clone(),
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
            warm,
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
    fn progress_never_waits_for_loading_and_a_retry_inherits_no_old_words() {
        let (mut bench, resume) = loading_bench(voice(), false);
        let dictation = &mut bench.dictation;
        assert_eq!(dictation.progress(), Err(DictationError::NotRecording));
        dictation.start(&Stop::default()).unwrap();
        assert_eq!(dictation.progress().unwrap(), LiveText::default());
        assert_eq!(dictation.progress().unwrap(), LiveText::default());
        dictation.cancel();
        dictation.start(&Stop::default()).unwrap();
        resume.send(()).unwrap();
        assert_eq!(
            dictation.finish(&Stop::default()).unwrap().text,
            "model heard 16000 samples"
        );
        assert_eq!(bench.loads.load(Ordering::SeqCst), 1);
        assert_eq!(bench.readings.load(Ordering::SeqCst), 1);
    }

    fn wait_for_words(dictation: &mut Dictation) -> LiveText {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let text = dictation.progress().unwrap();
            if text != LiveText::default() {
                return text;
            }
            assert!(Instant::now() < deadline);
            std::thread::yield_now();
        }
    }

    #[test]
    fn cancelling_after_a_preview_keeps_only_a_still_warm_model() {
        let mut bench = bench(voice());
        put(&bench);
        let dictation = &mut bench.dictation;
        dictation.start(&Stop::default()).unwrap();
        dictation.finish(&Stop::default()).unwrap();
        for expired in [false, true] {
            dictation.start(&Stop::default()).unwrap();
            let text = wait_for_words(dictation);
            assert!(text.settled.is_empty());
            assert_eq!(text.provisional, "model heard 16000 samples");
            if expired {
                dictation.unload_idle(Duration::ZERO);
            }
            dictation.cancel();
            assert_eq!(dictation.model.is_some(), !expired);
            assert_eq!(bench.loads.load(Ordering::SeqCst), 1);
        }
    }

    #[test]
    fn the_reader_can_finish_a_phrase_during_capture_without_rereading_it_at_stop() {
        let mut captured = voice();
        captured.samples.extend(vec![0.0; 28_800]);
        let mut bench = bench(captured);
        put(&bench);
        let dictation = &mut bench.dictation;
        dictation.start(&Stop::default()).unwrap();
        let settled = wait_for_words(dictation).settled;
        assert_eq!(settled, "model heard 24000 samples");
        assert_eq!(*bench.open.lock().unwrap(), 1);
        assert_eq!(dictation.finish(&Stop::default()).unwrap().text, settled);
        assert_eq!(bench.readings.load(Ordering::SeqCst), 1);
        assert_eq!(*bench.open.lock().unwrap(), 0);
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
    fn unsupported_engines_do_not_open_the_device_or_prompt_for_a_model() {
        struct Unsupported;
        impl Engine for Unsupported {
            fn id(&self) -> &'static str {
                "unsupported"
            }
            fn model(&self) -> &'static ModelDescriptor {
                &MODEL
            }
            fn supported(&self) -> bool {
                false
            }
            fn load(&self, _: &[u8]) -> Result<Box<dyn Transcriber>, DictationError> {
                panic!("unsupported engine must not load")
            }
        }
        let mut bench = bench(voice());
        bench.dictation.set_engine(Arc::new(Unsupported)).unwrap();
        for installed in [false, true] {
            if installed {
                put(&bench);
            }
            assert_eq!(
                bench.dictation.start(&Stop::default()).err(),
                Some(DictationError::EngineUnsupported)
            );
            assert_eq!(*bench.open.lock().unwrap(), 0);
        }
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
    fn preparation_waits_for_the_final_read_even_when_it_fails() {
        struct Read {
            warm: Arc<Mutex<bool>>,
            fail: bool,
        }
        impl Transcriber for Read {
            fn transcribe(
                &mut self,
                _: &Speech,
                _: crate::Reading,
                _: &Stop,
            ) -> Result<Transcript, DictationError> {
                assert!(!*self.warm.lock().unwrap());
                if self.fail {
                    return Err(DictationError::EngineFailed("read failed".into()));
                }
                Ok(Transcript {
                    text: "done".into(),
                    language: None,
                })
            }
        }

        let mut bench = bench(voice());
        put(&bench);
        for fail in [false, true] {
            let read = Read {
                warm: bench.warm.clone(),
                fail,
            };
            let dictation = &mut bench.dictation;
            dictation.model = Some(Arc::new(Mutex::new(Model::Ready(Ok(Box::new(read))))));
            dictation.start(&Stop::default()).unwrap();
            assert_eq!(dictation.finish(&Stop::default()).is_err(), fail);
            assert!(*bench.warm.lock().unwrap());
        }
    }

    #[test]
    fn only_a_completed_reading_prepares_a_start_and_only_while_the_model_is_warm() {
        let mut bench = bench(voice());
        put(&bench);
        let prepared = || *bench.warm.lock().unwrap();
        let dictation = &mut bench.dictation;
        let stop = Stop::default();
        assert!(!prepared());
        dictation.start(&stop).unwrap();
        dictation.cancel();
        assert!(!prepared());
        for _ in 0..2 {
            dictation.start(&stop).unwrap();
            assert!(!prepared());
            dictation.finish(&stop).unwrap();
            assert!(prepared());
            dictation.unload_idle(MODEL_IDLE);
            assert!(prepared());
        }
        dictation.unload_idle(Duration::ZERO);
        assert!(!prepared());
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

    #[test]
    fn switching_models_while_idle_applies_to_the_next_turn_and_never_disrupts_an_active_recording()
    {
        const OTHER_MODEL: ModelDescriptor = ModelDescriptor {
            file_name: "other.bin",
            url: "",
            // `printf other | sha256sum`
            sha256: "d9298a10d1b0735837dc4bd85dac641b0f3cef27a47e5d53a54f2f3f5b2fcffa",
            bytes: 5,
        };
        struct OtherEngine {
            loads: Arc<AtomicUsize>,
            readings: Arc<AtomicUsize>,
        }
        impl Engine for OtherEngine {
            fn id(&self) -> &'static str {
                "first"
            }
            fn model(&self) -> &'static ModelDescriptor {
                &OTHER_MODEL
            }
            fn load(&self, model: &[u8]) -> Result<Box<dyn Transcriber>, DictationError> {
                self.loads.fetch_add(1, Ordering::SeqCst);
                Ok(Box::new(FakeTranscriber(
                    String::from_utf8_lossy(model).into_owned(),
                    self.readings.clone(),
                )))
            }
        }

        let mut bench = bench(voice());
        put(&bench);
        let other_loads = Arc::new(AtomicUsize::new(0));
        let other = Arc::new(OtherEngine {
            loads: other_loads.clone(),
            readings: bench.readings.clone(),
        });
        let other_path = bench.dictation.store.path(other.as_ref());
        std::fs::write(&other_path, b"other").unwrap();

        // Warm the first model and confirm setting the same model keeps it warm.
        bench.dictation.start(&Stop::default()).unwrap();
        assert_eq!(
            bench.dictation.finish(&Stop::default()).unwrap().text,
            "model heard 16000 samples"
        );
        let same_engine = Arc::clone(&bench.dictation.engine);
        bench.dictation.set_engine(same_engine).unwrap();
        assert!(bench.dictation.model.is_some());

        // Switching while recording is refused without disrupting the active turn.
        bench.dictation.start(&Stop::default()).unwrap();
        assert_eq!(
            bench.dictation.set_engine(other.clone()),
            Err(DictationError::AlreadyRecording)
        );
        assert_eq!(
            bench.dictation.finish(&Stop::default()).unwrap().text,
            "model heard 16000 samples"
        );
        assert_eq!(bench.loads.load(Ordering::SeqCst), 1);

        // Switching once idle unloads the old model and loads the new one on next start.
        bench.dictation.set_engine(other).unwrap();
        assert!(bench.dictation.model.is_none());
        bench.dictation.start(&Stop::default()).unwrap();
        assert_eq!(
            bench.dictation.finish(&Stop::default()).unwrap().text,
            "other heard 16000 samples"
        );
        assert_eq!(other_loads.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn switching_models_after_cancel_does_not_rejoin_the_previous_models_load() {
        const OTHER_MODEL: ModelDescriptor = ModelDescriptor {
            file_name: "other.bin",
            url: "",
            sha256: "d9298a10d1b0735837dc4bd85dac641b0f3cef27a47e5d53a54f2f3f5b2fcffa",
            bytes: 5,
        };
        struct OtherEngine {
            readings: Arc<AtomicUsize>,
        }
        impl Engine for OtherEngine {
            fn id(&self) -> &'static str {
                "first"
            }
            fn model(&self) -> &'static ModelDescriptor {
                &OTHER_MODEL
            }
            fn load(&self, model: &[u8]) -> Result<Box<dyn Transcriber>, DictationError> {
                Ok(Box::new(FakeTranscriber(
                    String::from_utf8_lossy(model).into_owned(),
                    self.readings.clone(),
                )))
            }
        }

        let (mut bench, resume) = loading_bench(voice(), false);
        bench.dictation.start(&Stop::default()).unwrap();
        bench.dictation.cancel();

        let other = Arc::new(OtherEngine {
            readings: bench.readings.clone(),
        });
        let other_path = bench.dictation.store.path(other.as_ref());
        std::fs::write(&other_path, b"other").unwrap();
        bench.dictation.set_engine(other).unwrap();

        bench.dictation.start(&Stop::default()).unwrap();
        assert_eq!(
            bench.dictation.finish(&Stop::default()).unwrap().text,
            "other heard 16000 samples"
        );
        resume.send(()).unwrap();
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
            fn drain(&self) -> Option<Captured> {
                self.0.pending()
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
        assert_eq!(dictation.progress().unwrap(), LiveText::default());
        heard.fail("device_not_available: unplugged".into());
        assert_eq!(meter.ended(), Some(crate::Ended::Gone));

        let transcript = dictation.finish(&Stop::default()).unwrap();
        assert_eq!(transcript.text, "model heard 16000 samples");
    }
}
