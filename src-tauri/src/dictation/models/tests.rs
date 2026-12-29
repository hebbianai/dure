use super::super::{tests::Open, ActiveDownload};
use super::*;
use dure_dictation::{AudioSource, Dictation, Meter, Stop};
use std::time::Duration;

#[test]
fn model_choice_persists_atomically_and_rejects_unknown_or_invalid_files() {
    let directory = tempfile::tempdir().unwrap();
    let store = ModelChoiceStore::in_directory(directory.path());
    assert_eq!(store.read().unwrap(), None);

    store.write(WhisperModel::SmallQ5).unwrap();
    assert_eq!(store.read().unwrap(), Some(WhisperModel::SmallQ5));

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(directory.path().join(MODEL_CHOICE_FILE))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
    }

    let path = directory.path().join(MODEL_CHOICE_FILE);
    std::fs::write(&path, r#"{"schema_version":1,"model_id":"unknown"}"#).unwrap();
    assert!(store.read().unwrap_err().contains("unknown"));

    std::fs::write(
        &path,
        r#"{"schema_version":2,"model_id":"whisper-small-q5_1"}"#,
    )
    .unwrap();
    assert!(store.read().unwrap_err().contains("version"));

    std::fs::write(&path, "x".repeat(MODEL_CHOICE_MAX_BYTES as usize + 1)).unwrap();
    assert!(store.read().unwrap_err().contains("size limit"));

    // Shelf falls back cleanly to the default without clobbering the file.
    let shelf = Shelf::in_directory(directory.path());
    assert_eq!(shelf.active_model(), WhisperModel::default());

    #[cfg(unix)]
    {
        let target = directory.path().join("elsewhere.json");
        std::fs::write(
            &target,
            r#"{"schema_version":1,"model_id":"whisper-small-q5_1"}"#,
        )
        .unwrap();
        std::fs::remove_file(&path).unwrap();
        std::os::unix::fs::symlink(&target, &path).unwrap();
        assert!(store.read().unwrap_err().contains("regular file"));
        assert!(store
            .write(WhisperModel::SmallQ5)
            .unwrap_err()
            .contains("symlink"));
    }
}

fn install_model(directory: &Path, model: WhisperModel) {
    let path = ModelStore::new(directory.join("models")).path(&WhisperEngine::new(model));
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::File::create(path)
        .unwrap()
        .set_len(model.descriptor().bytes)
        .unwrap();
}

#[test]
fn the_first_question_and_only_default_badge_match_the_computer() {
    use WhisperModel::*;
    for default in [BaseQ5, SmallQ5, LargeV3TurboQ5] {
        let dir = tempfile::tempdir().unwrap();
        let shelf = Shelf::with_default(dir.path(), default);
        let download = Download::default();
        let status = composer_model_status(&shelf, &download).unwrap();
        assert_eq!(status.model, "missing");
        assert_eq!(status.model_bytes, default.descriptor().bytes);
        let state = snapshot_models(&shelf, &download, &Mutex::default());
        assert_eq!(state.active_model_id, default.id());
        let badges: Vec<_> = state
            .models
            .iter()
            .filter(|m| m.is_default)
            .map(|m| m.id)
            .collect();
        assert_eq!(badges, [default.id()]);
        assert_eq!(shelf.choice.read().unwrap(), None);
    }
}

#[test]
fn a_saved_choice_wins_over_downloads_and_downloads_win_over_the_hardware_default() {
    use WhisperModel::*;
    let dir = tempfile::tempdir().unwrap();
    let load = || Shelf::with_default(dir.path(), BaseQ5);
    install_model(dir.path(), SmallQ5);
    assert_eq!(load().active_model(), SmallQ5);
    install_model(dir.path(), LargeV3Q5);
    assert_eq!(load().active_model(), LargeV3Q5);
    install_model(dir.path(), LargeV3TurboQ5);
    let shelf = load();
    assert_eq!(shelf.active_model(), LargeV3TurboQ5);
    assert_eq!(shelf.choice.read().unwrap(), None);
    let state = snapshot_models(&shelf, &Download::default(), &Mutex::default());
    assert_eq!(
        state.models.iter().find(|m| m.is_default).unwrap().id,
        BaseQ5.id()
    );
    shelf.choice.write(SmallQ5).unwrap();
    assert_eq!(load().active_model(), SmallQ5);
    // Even a removed file must not silently change an explicit choice.
    shelf.store.remove(&WhisperEngine::new(SmallQ5)).unwrap();
    assert_eq!(load().active_model(), SmallQ5);
}

#[test]
fn a_faster_model_belongs_only_to_the_window_reading_that_turn() {
    use WhisperModel::*;
    let mut turns = Turns::default();
    turns.begin("quick", 7, SmallQ5).unwrap();
    assert!(turns.listen(7, Arc::new(Open)));
    assert_eq!(turns.faster_for("quick", 7, SmallQ5), None);
    let reading = turns.read(7).unwrap();
    assert_eq!(turns.faster_for("quick", 7, SmallQ5), Some(BaseQ5));
    assert_eq!(turns.faster_for("other", 7, SmallQ5), None);
    assert_eq!(turns.faster_for("quick", 8, SmallQ5), None);
    assert_eq!(turns.faster_for("quick", 7, LargeV3Q5), None);
    turns.end(7);
    assert_eq!(turns.faster_for("quick", 7, SmallQ5), None);
    assert!(!reading.stopped());
}

#[test]
fn a_composer_cannot_substitute_another_download_for_the_offer() {
    use WhisperModel::*;
    let state = DictationState::default();
    let dir = tempfile::tempdir().unwrap();
    let shelf = Shelf::with_default(dir.path(), SmallQ5);
    lock(&state.turns).begin("quick", 7, SmallQ5).unwrap();
    assert!(lock(&state.turns).listen(7, Arc::new(Open)));
    lock(&state.turns).read(7).unwrap();
    let request = |id| state.faster_target(&shelf, "quick", 7, id);
    assert_eq!(request(Some(LargeV3Q5.id())), Err("unknown_model".into()));
    assert_eq!(request(Some(BaseQ5.id())), Ok(BaseQ5));
    assert_eq!(request(None), Err("model_missing".into()));
    install_model(dir.path(), BaseQ5);
    assert_eq!(request(None), Ok(BaseQ5));
    shelf.select_installed(BaseQ5).unwrap();
    assert_eq!(request(Some(BaseQ5.id())), Err("not_recording".into()));
}

#[test]
fn the_composer_wire_keeps_its_original_fields_and_omits_an_absent_offer() {
    let dir = tempfile::tempdir().unwrap();
    let shelf = Shelf::with_default(dir.path(), WhisperModel::BaseQ5);
    let status = super::super::DictationStatus {
        model_status: composer_model_status(&shelf, &Download::default()).unwrap(),
        faster_model: None,
        recording: None,
        words: None,
        level: 0.0,
        ended: None,
    };
    let wire = serde_json::to_value(status).unwrap();
    assert_eq!(wire["model"], "missing");
    assert_eq!(wire["modelBytes"], 59_707_625);
    assert_eq!(wire["receivedBytes"], 0);
    assert!(wire["onGraphicsChip"].is_boolean());
    assert!(wire.get("downloadFailure").unwrap().is_null());
    assert!(wire.get("fasterModel").is_none());
}

#[test]
fn downloading_and_activating_a_faster_model_preserves_the_reading_and_its_words() {
    use dure_dictation::{
        Captured, ModelDescriptor, Reading, Recording, Speech, Transcriber, Transcript,
    };
    use WhisperModel::*;

    // Hold a real Dictation::finish inside a transcriber until the switch completes.
    struct Voice;
    impl AudioSource for Voice {
        fn start(&mut self, _: &Stop) -> Result<Box<dyn Recording>, DictationError> {
            Ok(Box::new(Voice))
        }
    }
    impl Recording for Voice {
        fn meter(&self) -> Arc<dyn Meter> {
            Arc::new(Open)
        }
        fn finish(self: Box<Self>) -> Result<Captured, DictationError> {
            Ok(Captured {
                samples: (0..16000)
                    .map(|i| ((i as f32) * 0.05).sin() * 0.3)
                    .collect(),
                channels: 1,
                sample_rate: 16000,
            })
        }
    }
    #[derive(Clone)]
    struct Reader(
        std::sync::mpsc::Sender<()>,
        Arc<Mutex<std::sync::mpsc::Receiver<()>>>,
    );
    impl Engine for Reader {
        fn id(&self) -> &'static str {
            "reader"
        }
        fn model(&self) -> &'static ModelDescriptor {
            &ModelDescriptor {
                file_name: "test.bin",
                url: "",
                bytes: 5,
                sha256: "9372c470eeadd5ecd9c3c74c2b3cb633f8e2f2fad799250a0f70d652b6b825e4",
            }
        }
        fn load(&self, _: &[u8]) -> Result<Box<dyn Transcriber>, DictationError> {
            Ok(Box::new(self.clone()))
        }
    }
    impl Transcriber for Reader {
        fn transcribe(
            &mut self,
            _: &Speech,
            _: Reading,
            stop: &Stop,
        ) -> Result<Transcript, DictationError> {
            self.0.send(()).unwrap();
            lock(&self.1).recv_timeout(Duration::from_secs(5)).unwrap();
            assert!(!stop.stopped());
            Ok(Transcript {
                text: "still here".into(),
                language: None,
            })
        }
    }

    let dir = tempfile::tempdir().unwrap();
    install_model(dir.path(), SmallQ5);
    let shelf = Shelf::with_default(dir.path(), BaseQ5);
    let state = DictationState::default();
    let (started, reading) = std::sync::mpsc::channel();
    let (resume, paused) = std::sync::mpsc::channel();
    let engine = Reader(started, Arc::new(Mutex::new(paused)));
    let path = shelf.store.path(&engine);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, b"model").unwrap();
    let mut session = Dictation::new(Arc::new(engine), Box::new(Voice), shelf.store.clone());
    let stop = lock(&state.turns)
        .begin("main", 7, shelf.active_model())
        .unwrap();
    let meter = session.start(&stop).unwrap();
    assert!(lock(&state.turns).listen(7, meter));
    *lock(&state.dictation) = Some(session);
    let stop = lock(&state.turns).read(7).unwrap();
    std::thread::scope(|scope| {
        let result = scope.spawn(|| lock(&state.dictation).as_mut().unwrap().finish(&stop));
        reading.recv_timeout(Duration::from_secs(5)).unwrap();
        let offer = || state.faster_model(&shelf, "main", 7);
        let faster = offer().unwrap();
        assert_eq!(faster.id, BaseQ5.id());
        assert_eq!(faster.bytes, BaseQ5.descriptor().bytes);
        assert!(!faster.installed);
        lock(&state.download.state).active = Some(ActiveDownload {
            model: BaseQ5,
            activate_when_ready: true,
            stop: Arc::new(Stop::default()),
            cancel_notify: Arc::new(tokio::sync::Notify::new()),
        });
        state.download.received.store(42, Ordering::Relaxed);
        let progress = offer().unwrap();
        assert!(progress.downloading);
        assert_eq!(progress.received_bytes, 42);
        install_model(dir.path(), BaseQ5);
        lock(&state.download.state).active = None;
        assert!(offer().unwrap().installed);
        activate_installed_model(&shelf, &state.download, BaseQ5).unwrap();
        state.sync_engine_if_idle(BaseQ5);
        assert!(offer().is_none());
        assert_eq!(shelf.active_model(), BaseQ5);
        assert!(lock(&state.turns).using(SmallQ5));
        resume.send(()).unwrap();
        assert_eq!(result.join().unwrap().unwrap().text, "still here");
    });
}

#[test]
fn non_full_windows_cannot_choose_a_specific_download_model() {
    assert_eq!(
        resolve_download_target(
            Some("whisper-small-q5_1"),
            false,
            WhisperModel::LargeV3TurboQ5
        ),
        Err("full_window_required".to_owned())
    );
    assert_eq!(
        resolve_download_target(None, false, WhisperModel::LargeV3TurboQ5),
        Ok((WhisperModel::LargeV3TurboQ5, false))
    );
    assert_eq!(
        resolve_download_target(
            Some("whisper-small-q5_1"),
            true,
            WhisperModel::LargeV3TurboQ5
        ),
        Ok((WhisperModel::SmallQ5, true))
    );
    assert_eq!(
        resolve_download_target(Some("unknown"), true, WhisperModel::LargeV3TurboQ5),
        Err("unknown_model".to_owned())
    );
}

#[test]
fn composer_status_keeps_previous_installed_model_ready_during_other_download_and_after_cancel() {
    let directory = tempfile::tempdir().unwrap();
    let shelf = Shelf::with_default(directory.path(), WhisperModel::LargeV3TurboQ5);
    let default_path = shelf
        .store
        .path(&WhisperEngine::new(WhisperModel::LargeV3TurboQ5));
    std::fs::create_dir_all(default_path.parent().unwrap()).unwrap();
    std::fs::File::create(&default_path)
        .unwrap()
        .set_len(WhisperModel::LargeV3TurboQ5.descriptor().bytes)
        .unwrap();

    let download = Download::default();
    let stop = Arc::new(Stop::default());
    lock(&download.state).active = Some(ActiveDownload {
        model: WhisperModel::LargeV3Q5,
        activate_when_ready: true,
        stop: Arc::clone(&stop),
        cancel_notify: Arc::new(tokio::sync::Notify::new()),
    });

    let during = composer_model_status(&shelf, &download).unwrap();
    assert_eq!(during.model, "ready");
    assert_eq!(
        during.model_bytes,
        WhisperModel::LargeV3TurboQ5.descriptor().bytes
    );
    assert_eq!(during.download_failure, None);

    assert!(download.cancel_active());
    assert!(stop.stopped());
    assert!(
        !lock(&download.state)
            .active
            .as_ref()
            .unwrap()
            .activate_when_ready
    );
    let after_cancel = composer_model_status(&shelf, &download).unwrap();
    assert_eq!(after_cancel.model, "ready");
    assert_eq!(after_cancel.download_failure, None);

    // Fresh install: cancelling while no model is installed immediately
    // reports `model_download_cancelled` (never a bogus failure) while
    // `snapshot_models` keeps `downloading: true` until the worker clears `active`.
    let fresh_dir = tempfile::tempdir().unwrap();
    let fresh_shelf = Shelf::in_directory(fresh_dir.path());
    let fresh_download = Download::default();
    lock(&fresh_download.state).active = Some(ActiveDownload {
        model: WhisperModel::LargeV3TurboQ5,
        activate_when_ready: true,
        stop: Arc::new(Stop::default()),
        cancel_notify: Arc::new(tokio::sync::Notify::new()),
    });
    assert!(fresh_download.cancel_active());
    let fresh_composer = composer_model_status(&fresh_shelf, &fresh_download).unwrap();
    assert_eq!(fresh_composer.model, "missing");
    assert_eq!(
        fresh_composer.download_failure,
        Some(DictationError::ModelDownloadCancelled.code())
    );
    let fresh_turns = Mutex::new(Turns::default());
    let fresh_settings = snapshot_models(&fresh_shelf, &fresh_download, &fresh_turns);
    assert!(
        fresh_settings
            .models
            .iter()
            .find(|entry| entry.id == WhisperModel::LargeV3TurboQ5.id())
            .unwrap()
            .downloading
    );
}

#[test]
fn shelf_refuses_selecting_an_uninstalled_model_and_keeps_the_previous_one_active() {
    let directory = tempfile::tempdir().unwrap();
    let shelf = Shelf::with_default(directory.path(), WhisperModel::LargeV3TurboQ5);
    assert_eq!(shelf.active_model(), WhisperModel::LargeV3TurboQ5);

    let default_path = shelf
        .store
        .path(&WhisperEngine::new(WhisperModel::LargeV3TurboQ5));
    std::fs::create_dir_all(default_path.parent().unwrap()).unwrap();
    std::fs::File::create(&default_path)
        .unwrap()
        .set_len(WhisperModel::LargeV3TurboQ5.descriptor().bytes)
        .unwrap();

    // Uninstalled target cannot become active.
    assert_eq!(
        shelf.select_installed(WhisperModel::SmallQ5),
        Err(DictationError::ModelMissing.code().to_owned())
    );
    assert_eq!(shelf.active_model(), WhisperModel::LargeV3TurboQ5);

    // Once installed, selecting persists and survives reload.
    let small_path = shelf.store.path(&WhisperEngine::new(WhisperModel::SmallQ5));
    std::fs::File::create(&small_path)
        .unwrap()
        .set_len(WhisperModel::SmallQ5.descriptor().bytes)
        .unwrap();
    shelf.select_installed(WhisperModel::SmallQ5).unwrap();
    assert_eq!(shelf.active_model(), WhisperModel::SmallQ5);

    let reloaded = Shelf::in_directory(directory.path());
    assert_eq!(reloaded.active_model(), WhisperModel::SmallQ5);
}

#[test]
fn snapshot_reports_downloading_and_failure_per_model_without_clearing_the_active_one() {
    let directory = tempfile::tempdir().unwrap();
    let shelf = Shelf::with_default(directory.path(), WhisperModel::LargeV3TurboQ5);
    let default_path = shelf
        .store
        .path(&WhisperEngine::new(WhisperModel::LargeV3TurboQ5));
    std::fs::create_dir_all(default_path.parent().unwrap()).unwrap();
    std::fs::File::create(&default_path)
        .unwrap()
        .set_len(WhisperModel::LargeV3TurboQ5.descriptor().bytes)
        .unwrap();

    let download = Download::default();
    download.received.store(42_000, Ordering::Relaxed);
    lock(&download.state).active = Some(ActiveDownload {
        model: WhisperModel::LargeV3Q5,
        activate_when_ready: true,
        stop: Arc::new(Stop::default()),
        cancel_notify: Arc::new(tokio::sync::Notify::new()),
    });

    let turns = Mutex::new(Turns::default());
    lock(&turns)
        .begin("main", 1, WhisperModel::LargeV3TurboQ5)
        .unwrap();
    let during = snapshot_models(&shelf, &download, &turns);
    assert_eq!(during.active_model_id, WhisperModel::LargeV3TurboQ5.id());
    assert!(during.busy);
    assert_eq!(
        during.recording_model_id,
        Some(WhisperModel::LargeV3TurboQ5.id())
    );
    let turbo = during
        .models
        .iter()
        .find(|entry| entry.id == WhisperModel::LargeV3TurboQ5.id())
        .unwrap();
    assert!(turbo.installed && !turbo.downloading && turbo.is_default);
    assert_eq!(turbo.file_name, "ggml-large-v3-turbo-q5_0.bin");
    let large = during
        .models
        .iter()
        .find(|entry| entry.id == WhisperModel::LargeV3Q5.id())
        .unwrap();
    assert!(!large.installed && large.downloading && large.received_bytes == 42_000);
    assert_eq!(large.file_name, "ggml-large-v3-q5_0.bin");

    {
        let mut state = lock(&download.state);
        state.active = None;
        state.failure = Some((WhisperModel::LargeV3Q5, "model_download_failed"));
    }
    lock(&turns).end(1);
    let after_failure = snapshot_models(&shelf, &download, &turns);
    assert_eq!(
        after_failure.active_model_id,
        WhisperModel::LargeV3TurboQ5.id()
    );
    let failed = after_failure
        .models
        .iter()
        .find(|entry| entry.id == WhisperModel::LargeV3Q5.id())
        .unwrap();
    assert_eq!(failed.download_failure, Some("model_download_failed"));
    let turbo_after = after_failure
        .models
        .iter()
        .find(|entry| entry.id == WhisperModel::LargeV3TurboQ5.id())
        .unwrap();
    assert_eq!(turbo_after.download_failure, None);
}

#[test]
fn removing_a_model_deletes_unused_files_and_refuses_active_recording_or_downloading_ones() {
    let directory = tempfile::tempdir().unwrap();
    let shelf = Shelf::in_directory(directory.path());
    for model in [WhisperModel::SmallQ5, WhisperModel::LargeV3TurboQ5] {
        let path = shelf.store.path(&WhisperEngine::new(model));
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::File::create(&path)
            .unwrap()
            .set_len(model.descriptor().bytes)
            .unwrap();
    }
    shelf
        .select_installed(WhisperModel::LargeV3TurboQ5)
        .unwrap();

    let download = Download::default();
    let turns = Mutex::new(Turns::default());

    // Active model cannot be removed.
    assert_eq!(
        remove_unused_model(&shelf, &download, &turns, WhisperModel::LargeV3TurboQ5)
            .err()
            .as_deref(),
        Some("model_in_use")
    );
    assert!(shelf
        .store
        .installed(&WhisperEngine::new(WhisperModel::LargeV3TurboQ5)));

    // A model currently recording cannot be removed even after another model
    // is selected for the next turn.
    lock(&turns)
        .begin("main", 1, WhisperModel::SmallQ5)
        .expect("recording turn");
    assert_eq!(
        remove_unused_model(&shelf, &download, &turns, WhisperModel::SmallQ5)
            .err()
            .as_deref(),
        Some("model_in_use")
    );
    assert!(shelf
        .store
        .installed(&WhisperEngine::new(WhisperModel::SmallQ5)));
    lock(&turns).end(1);

    // A downloading model cannot be removed.
    lock(&download.state).active = Some(ActiveDownload {
        model: WhisperModel::LargeV3Q5,
        activate_when_ready: true,
        stop: Arc::new(Stop::default()),
        cancel_notify: Arc::new(tokio::sync::Notify::new()),
    });
    assert_eq!(
        remove_unused_model(&shelf, &download, &turns, WhisperModel::LargeV3Q5)
            .err()
            .as_deref(),
        Some("model_in_use")
    );
    // A failed switch to an uninstalled model must not clear an unrelated
    // download's pending activation.
    assert_eq!(
        activate_installed_model(&shelf, &download, WhisperModel::BaseQ5),
        Err(DictationError::ModelMissing.code().to_owned())
    );
    assert!(
        lock(&download.state)
            .active
            .as_ref()
            .unwrap()
            .activate_when_ready
    );
    lock(&download.state).active = None;

    // An installed model not in use is removed cleanly without touching the
    // active model or saved choice.
    let after = remove_unused_model(&shelf, &download, &turns, WhisperModel::SmallQ5).unwrap();
    assert!(!shelf
        .store
        .installed(&WhisperEngine::new(WhisperModel::SmallQ5)));
    assert!(shelf
        .store
        .installed(&WhisperEngine::new(WhisperModel::LargeV3TurboQ5)));
    assert_eq!(shelf.active_model(), WhisperModel::LargeV3TurboQ5);
    assert_eq!(
        shelf.choice.read().unwrap(),
        Some(WhisperModel::LargeV3TurboQ5)
    );
    assert!(
        !after
            .models
            .iter()
            .find(|entry| entry.id == WhisperModel::SmallQ5.id())
            .unwrap()
            .installed
    );

    // Idempotent when already absent.
    assert!(remove_unused_model(&shelf, &download, &turns, WhisperModel::SmallQ5).is_ok());
}
