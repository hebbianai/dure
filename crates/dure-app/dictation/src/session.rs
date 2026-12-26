use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::{
    AudioSource, DictationError, Engine, Meter, ModelDescriptor, ModelStore, Recording, Speech,
    Transcriber, Transcript,
};

/// One dictation at a time for the whole app: start, then stop and read what
/// was said. It owns the recording that is going on and the model it loaded
/// last, and holds its parts only through their traits.
pub struct Dictation {
    engines: Vec<Arc<dyn Engine>>,
    source: Box<dyn AudioSource>,
    store: ModelStore,
    recording: Option<Box<dyn Recording>>,
    loaded: Option<Loaded>,
}

struct Loaded {
    engine: &'static str,
    model: &'static str,
    transcriber: Box<dyn Transcriber>,
    used: Instant,
}

impl Dictation {
    /// `engines` in the order to prefer them: the first is the default.
    pub fn new(
        engines: Vec<Arc<dyn Engine>>,
        source: Box<dyn AudioSource>,
        store: ModelStore,
    ) -> Self {
        Self {
            engines,
            source,
            store,
            recording: None,
            loaded: None,
        }
    }

    pub fn engines(&self) -> &[Arc<dyn Engine>] {
        &self.engines
    }

    pub fn store(&self) -> &ModelStore {
        &self.store
    }

    /// The engine and model to use: the ones named, or each one's default.
    pub fn resolve(
        &self,
        engine: Option<&str>,
        model: Option<&str>,
    ) -> Result<(Arc<dyn Engine>, &'static ModelDescriptor), DictationError> {
        let unknown = || {
            DictationError::UnknownEngine(format!(
                "{}/{}",
                engine.unwrap_or("default"),
                model.unwrap_or("default")
            ))
        };
        let found = match engine {
            Some(id) => self.engines.iter().find(|candidate| candidate.id() == id),
            None => self.engines.first(),
        }
        .ok_or_else(unknown)?;
        let models = found.models();
        let descriptor = match model {
            Some(id) => models.iter().find(|candidate| candidate.id == id),
            None => models.first(),
        }
        .ok_or_else(unknown)?;
        Ok((Arc::clone(found), descriptor))
    }

    pub fn recording(&self) -> bool {
        self.recording.is_some()
    }

    /// Starts listening. Refused before the microphone opens when the model
    /// that would read the speech is not here, so nobody talks to no one.
    /// The meter shows the recording without waiting for it.
    pub fn start(
        &mut self,
        engine: Option<&str>,
        model: Option<&str>,
    ) -> Result<Arc<dyn Meter>, DictationError> {
        if self.recording.is_some() {
            return Err(DictationError::AlreadyRecording);
        }
        let (engine, model) = self.resolve(engine, model)?;
        if !self.store.installed(engine.id(), model) {
            return Err(DictationError::ModelMissing);
        }
        let recording = self.source.start()?;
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
    pub fn finish(
        &mut self,
        engine: Option<&str>,
        model: Option<&str>,
    ) -> Result<Transcript, DictationError> {
        let recording = self.recording.take().ok_or(DictationError::NotRecording)?;
        let speech = Speech::from_captured(&recording.finish()?);
        if !speech.has_voice() {
            return Ok(Transcript {
                text: String::new(),
                language: None,
            });
        }
        let transcript = self.transcriber(engine, model)?.transcribe(&speech)?;
        Ok(Transcript {
            text: transcript.text.trim().to_string(),
            ..transcript
        })
    }

    /// Lets go of a loaded model nobody has used for `idle`: it holds as
    /// much memory as its file is long.
    pub fn unload_idle(&mut self, idle: Duration) {
        if self
            .loaded
            .as_ref()
            .is_some_and(|loaded| loaded.used.elapsed() >= idle)
        {
            self.loaded = None;
        }
    }

    pub fn loaded(&self) -> bool {
        self.loaded.is_some()
    }

    fn transcriber(
        &mut self,
        engine: Option<&str>,
        model: Option<&str>,
    ) -> Result<&mut dyn Transcriber, DictationError> {
        let (engine, model) = self.resolve(engine, model)?;
        let same = self
            .loaded
            .as_ref()
            .is_some_and(|loaded| loaded.engine == engine.id() && loaded.model == model.id);
        if !same {
            // Let go of the old model first: two at once is twice the memory.
            self.loaded = None;
            if !self.store.installed(engine.id(), model) {
                return Err(DictationError::ModelMissing);
            }
            let transcriber = engine.load(&self.store.path(engine.id(), model))?;
            self.loaded = Some(Loaded {
                engine: engine.id(),
                model: model.id,
                transcriber,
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
    use std::path::Path;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;
    use crate::Captured;

    const MODELS: [ModelDescriptor; 2] = [
        ModelDescriptor {
            id: "small",
            file_name: "small.bin",
            url: "",
            sha256: "",
            bytes: 5,
        },
        ModelDescriptor {
            id: "large",
            file_name: "large.bin",
            url: "",
            sha256: "",
            bytes: 7,
        },
    ];

    /// Says how many samples it was handed, and counts its loads.
    struct FakeEngine {
        id: &'static str,
        loads: Arc<AtomicUsize>,
    }

    struct FakeTranscriber(String);

    impl Engine for FakeEngine {
        fn id(&self) -> &'static str {
            self.id
        }
        fn models(&self) -> &'static [ModelDescriptor] {
            &MODELS
        }
        fn load(&self, model: &Path) -> Result<Box<dyn Transcriber>, DictationError> {
            self.loads.fetch_add(1, Ordering::SeqCst);
            let name = model.file_name().unwrap().to_string_lossy();
            Ok(Box::new(FakeTranscriber(format!("{}:{name}", self.id))))
        }
    }

    impl Transcriber for FakeTranscriber {
        fn transcribe(&mut self, speech: &Speech) -> Result<Transcript, DictationError> {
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
        fn start(&mut self) -> Result<Box<dyn Recording>, DictationError> {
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
        fn ended(&self) -> bool {
            false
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
        let engines: Vec<Arc<dyn Engine>> = vec![
            Arc::new(FakeEngine {
                id: "first",
                loads: loads.clone(),
            }),
            Arc::new(FakeEngine {
                id: "second",
                loads: loads.clone(),
            }),
        ];
        let source = Box::new(FakeSource {
            captured,
            open: open.clone(),
            refuse,
        });
        let dictation = Dictation::new(engines, source, ModelStore::new(root.path()));
        Bench {
            dictation,
            loads,
            open,
            _root: root,
        }
    }

    fn put(bench: &Bench, engine: &str, model: &ModelDescriptor) {
        let path = bench.dictation.store().path(engine, model);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, b"model").unwrap();
    }

    #[test]
    fn what_was_said_comes_back_trimmed_from_the_default_engine_and_model() {
        let mut bench = bench(voice(), false);
        put(&bench, "first", &MODELS[0]);
        let meter = bench.dictation.start(None, None).unwrap();
        assert!(bench.dictation.recording());
        assert_eq!(meter.level(), 0.25);
        let transcript = bench.dictation.finish(None, None).unwrap();
        assert_eq!(transcript.text, "first:small.bin heard 16000 samples");
        assert_eq!(transcript.language.as_deref(), Some("ko"));
        assert!(!bench.dictation.recording());
        assert_eq!(*bench.open.lock().unwrap(), 0);
    }

    #[test]
    fn the_engine_and_model_that_are_named_are_the_ones_that_run() {
        let mut bench = bench(voice(), false);
        put(&bench, "second", &MODELS[1]);
        bench
            .dictation
            .start(Some("second"), Some("large"))
            .unwrap();
        let transcript = bench
            .dictation
            .finish(Some("second"), Some("large"))
            .unwrap();
        assert_eq!(transcript.text, "second:large.bin heard 16000 samples");
        for (engine, model) in [(Some("third"), None), (None, Some("huge"))] {
            assert!(matches!(
                bench.dictation.start(engine, model),
                Err(DictationError::UnknownEngine(_))
            ));
        }
    }

    #[test]
    fn the_microphone_stays_closed_while_the_model_is_missing() {
        let mut bench = bench(voice(), false);
        assert_eq!(
            bench.dictation.start(None, None).err(),
            Some(DictationError::ModelMissing)
        );
        assert!(!bench.dictation.recording());
        assert_eq!(*bench.open.lock().unwrap(), 0);
    }

    #[test]
    fn a_second_start_is_refused_and_a_stop_without_a_start_too() {
        let mut bench = bench(voice(), false);
        put(&bench, "first", &MODELS[0]);
        assert_eq!(
            bench.dictation.finish(None, None),
            Err(DictationError::NotRecording)
        );
        bench.dictation.start(None, None).unwrap();
        assert_eq!(
            bench.dictation.start(None, None).err(),
            Some(DictationError::AlreadyRecording)
        );
        assert_eq!(*bench.open.lock().unwrap(), 1);
    }

    #[test]
    fn a_cancelled_recording_closes_the_microphone_and_reads_nothing() {
        let mut bench = bench(voice(), false);
        put(&bench, "first", &MODELS[0]);
        bench.dictation.start(None, None).unwrap();
        bench.dictation.cancel();
        assert_eq!(*bench.open.lock().unwrap(), 0);
        assert_eq!(bench.loads.load(Ordering::SeqCst), 0);
        assert_eq!(
            bench.dictation.finish(None, None),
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
        put(&bench, "first", &MODELS[0]);
        bench.dictation.start(None, None).unwrap();
        let transcript = bench.dictation.finish(None, None).unwrap();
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
        put(&bench, "first", &MODELS[0]);
        assert_eq!(
            bench.dictation.start(None, None).err(),
            Some(DictationError::MicrophoneUnavailable("denied".into()))
        );
        assert!(!bench.dictation.recording());
    }

    #[test]
    fn a_model_is_loaded_once_kept_while_used_and_let_go_when_idle() {
        let mut bench = bench(voice(), false);
        put(&bench, "first", &MODELS[0]);
        put(&bench, "first", &MODELS[1]);
        for _ in 0..2 {
            bench.dictation.start(None, None).unwrap();
            bench.dictation.finish(None, None).unwrap();
        }
        assert_eq!(bench.loads.load(Ordering::SeqCst), 1);
        bench.dictation.unload_idle(Duration::from_secs(60));
        assert!(bench.dictation.loaded());
        // Another model takes the first one's place.
        bench.dictation.start(None, Some("large")).unwrap();
        bench.dictation.finish(None, Some("large")).unwrap();
        assert_eq!(bench.loads.load(Ordering::SeqCst), 2);
        bench.dictation.unload_idle(Duration::ZERO);
        assert!(!bench.dictation.loaded());
        bench.dictation.start(None, None).unwrap();
        bench.dictation.finish(None, None).unwrap();
        assert_eq!(bench.loads.load(Ordering::SeqCst), 3);
    }
}
