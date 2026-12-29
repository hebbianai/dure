//! The computer's local speech models, selections and download status.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{atomic::Ordering, Arc, Mutex};

use dure_dictation::{DictationError, Engine, ModelStore, WhisperEngine, WhisperModel};

use super::{lock, refused, DictationState, Download, Turns};

const MODEL_CHOICE_FILE: &str = "model.json";
const MODEL_CHOICE_SCHEMA_VERSION: u32 = 1;
const MODEL_CHOICE_MAX_BYTES: u64 = 1024;

#[derive(serde::Serialize, serde::Deserialize)]
struct ModelChoiceDocument {
    schema_version: u32,
    model_id: String,
}

/// Persisted speech-to-text model choice on this computer (`model.json` under
/// `$DURE_HOME/dictation`), written atomically with owner-only permissions.
#[derive(Clone)]
struct ModelChoiceStore {
    path: PathBuf,
}

impl ModelChoiceStore {
    fn in_directory(directory: &Path) -> Self {
        Self {
            path: directory.join(MODEL_CHOICE_FILE),
        }
    }

    fn read(&self) -> Result<Option<WhisperModel>, String> {
        let metadata = match std::fs::symlink_metadata(&self.path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error.to_string()),
        };
        if metadata.file_type().is_symlink() || !metadata.is_file() {
            return Err("dictation model choice path is not a regular file".into());
        }
        if metadata.len() > MODEL_CHOICE_MAX_BYTES {
            return Err("dictation model choice file exceeds the size limit".into());
        }
        let mut bytes = Vec::with_capacity(metadata.len() as usize);
        std::fs::File::open(&self.path)
            .map_err(|error| error.to_string())?
            .take(MODEL_CHOICE_MAX_BYTES + 1)
            .read_to_end(&mut bytes)
            .map_err(|error| error.to_string())?;
        if bytes.len() as u64 > MODEL_CHOICE_MAX_BYTES {
            return Err("dictation model choice file exceeds the size limit".into());
        }
        let document: ModelChoiceDocument =
            serde_json::from_slice(&bytes).map_err(|error| error.to_string())?;
        if document.schema_version != MODEL_CHOICE_SCHEMA_VERSION {
            return Err("dictation model choice document version is not supported".into());
        }
        WhisperModel::parse(&document.model_id)
            .map(Some)
            .ok_or_else(|| format!("unknown dictation model id: {}", document.model_id))
    }

    fn write(&self, model: WhisperModel) -> Result<(), String> {
        let directory = self
            .path
            .parent()
            .ok_or_else(|| "dictation model choice path has no directory".to_string())?;
        std::fs::create_dir_all(directory).map_err(|error| error.to_string())?;
        if std::fs::symlink_metadata(&self.path)
            .is_ok_and(|metadata| metadata.file_type().is_symlink())
        {
            return Err("dictation model choice path cannot be a symlink".into());
        }
        let document = ModelChoiceDocument {
            schema_version: MODEL_CHOICE_SCHEMA_VERSION,
            model_id: model.id().to_owned(),
        };
        let mut bytes = serde_json::to_vec_pretty(&document).map_err(|error| error.to_string())?;
        bytes.push(b'\n');
        let mut temporary = tempfile::Builder::new()
            .prefix(&format!(".{MODEL_CHOICE_FILE}."))
            .suffix(".tmp")
            .tempfile_in(directory)
            .map_err(|error| error.to_string())?;
        temporary
            .as_file_mut()
            .write_all(&bytes)
            .map_err(|error| error.to_string())?;
        temporary
            .as_file()
            .sync_all()
            .map_err(|error| error.to_string())?;
        temporary
            .persist(&self.path)
            .map(|_| ())
            .map_err(|error| error.error.to_string())
    }
}

/// Where dictation models and the chosen model live on this computer.
pub(super) struct Shelf {
    pub(super) store: ModelStore,
    choice: ModelChoiceStore,
    default_model: WhisperModel,
    active: Mutex<WhisperModel>,
}

impl Shelf {
    pub(super) fn in_directory(directory: &Path) -> Self {
        Self::with_default(directory, WhisperModel::default())
    }

    fn with_default(directory: &Path, default_model: WhisperModel) -> Self {
        let store = ModelStore::new(directory.join("models"));
        let choice = ModelChoiceStore::in_directory(directory);
        let saved = choice.read().unwrap_or_else(|error| {
            eprintln!("[dictation] ignoring saved model choice: {error}");
            None
        });
        let active = saved.unwrap_or_else(|| {
            // Before model choices were saved, the only download was Turbo.
            let installed = |model| store.installed(&WhisperEngine::new(model));
            if installed(WhisperModel::LargeV3TurboQ5) {
                return WhisperModel::LargeV3TurboQ5;
            }
            WhisperModel::ALL
                .iter()
                .rev()
                .copied()
                .find(|&model| installed(model))
                .unwrap_or(default_model)
        });
        Self {
            store,
            choice,
            default_model,
            active: Mutex::new(active),
        }
    }

    pub(super) fn active_model(&self) -> WhisperModel {
        *lock(&self.active)
    }

    pub(super) fn engine_for(model: WhisperModel) -> Arc<dyn Engine> {
        Arc::new(WhisperEngine::new(model))
    }

    pub(super) fn active_engine(&self) -> Arc<dyn Engine> {
        Self::engine_for(self.active_model())
    }

    /// Switches the active model once its verified file is already installed.
    pub(super) fn select_installed(&self, model: WhisperModel) -> Result<(), String> {
        let engine = WhisperEngine::new(model);
        if !engine.supported() {
            return Err(refused(DictationError::EngineUnsupported));
        }
        if !self.store.installed(&engine) {
            return Err(refused(DictationError::ModelMissing));
        }
        if let Err(error) = self.choice.write(model) {
            eprintln!("[dictation] failed to save model choice: {error}");
            return Err("model_choice_save_failed".to_owned());
        }
        *lock(&self.active) = model;
        Ok(())
    }
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DictationModelEntry {
    id: &'static str,
    file_name: &'static str,
    is_default: bool,
    bytes: u64,
    installed: bool,
    downloading: bool,
    received_bytes: u64,
    download_failure: Option<&'static str>,
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DictationModelsState {
    supported: bool,
    on_graphics_chip: bool,
    busy: bool,
    recording_model_id: Option<&'static str>,
    active_model_id: &'static str,
    models: Vec<DictationModelEntry>,
}

// Capture the worker's state under its lock. Check files after releasing
// the locks, both for Settings and for the single offer in the composer.
struct DownloadSnapshot {
    downloading: Option<WhisperModel>,
    received_bytes: u64,
    failure: Option<(WhisperModel, &'static str)>,
}

impl DownloadSnapshot {
    fn entry(&self, shelf: &Shelf, model: WhisperModel) -> DictationModelEntry {
        let downloading = self.downloading == Some(model);
        DictationModelEntry {
            id: model.id(),
            file_name: model.descriptor().file_name,
            is_default: model == shelf.default_model,
            bytes: model.descriptor().bytes,
            installed: shelf.store.installed(&WhisperEngine::new(model)),
            downloading,
            received_bytes: if downloading { self.received_bytes } else { 0 },
            download_failure: self
                .failure
                .filter(|(failed_model, _)| *failed_model == model)
                .map(|(_, code)| code),
        }
    }
}

impl Download {
    fn snapshot(&self, state: &super::DownloadState) -> DownloadSnapshot {
        DownloadSnapshot {
            downloading: state.active.as_ref().map(|entry| entry.model),
            received_bytes: self.received.load(Ordering::Relaxed),
            failure: state.failure,
        }
    }
}

pub(super) fn snapshot_models(
    shelf: &Shelf,
    download: &Download,
    turns: &Mutex<Turns>,
) -> DictationModelsState {
    // Acquire locks in global order (download.state -> turns -> shelf.active).
    let (active_model, recording_model, snapshot) = {
        let state = lock(&download.state);
        let turns = lock(turns);
        (
            shelf.active_model(),
            turns.active_model(),
            download.snapshot(&state),
        )
    };
    let engine = WhisperEngine::new(active_model);
    DictationModelsState {
        supported: engine.supported(),
        on_graphics_chip: engine.on_graphics_chip(),
        busy: recording_model.is_some(),
        recording_model_id: recording_model.map(WhisperModel::id),
        active_model_id: active_model.id(),
        models: WhisperModel::ALL
            .iter()
            .map(|&model| snapshot.entry(shelf, model))
            .collect(),
    }
}

impl DictationState {
    pub(super) fn faster_model(
        &self,
        shelf: &Shelf,
        window: &str,
        turn: u64,
    ) -> Option<DictationModelEntry> {
        let (target, snapshot) = {
            let state = lock(&self.download.state);
            let target = lock(&self.turns).faster_for(window, turn, shelf.active_model())?;
            (target, self.download.snapshot(&state))
        };
        let entry = snapshot.entry(shelf, target);
        // Only one download at a time. Installed alternatives remain selectable.
        (entry.installed || entry.downloading || snapshot.downloading.is_none()).then_some(entry)
    }

    pub(super) fn faster_target(
        &self,
        shelf: &Shelf,
        window: &str,
        turn: u64,
        download_id: Option<&str>,
    ) -> Result<WhisperModel, String> {
        let target = lock(&self.turns)
            .faster_for(window, turn, shelf.active_model())
            .ok_or_else(|| DictationError::NotRecording.code().to_owned())?;
        match download_id {
            Some(id) if id != target.id() => Err("unknown_model".to_owned()),
            None if !shelf.store.installed(&WhisperEngine::new(target)) => {
                Err(DictationError::ModelMissing.code().to_owned())
            }
            _ => Ok(target),
        }
    }
}

/// Switches to an installed model under `download.state` so an earlier
/// background download cannot overwrite a newer explicit choice. Mutates
/// download state only after `select_installed` succeeds so a failed switch
/// never silently cancels another download's pending activation.
pub(super) fn activate_installed_model(
    shelf: &Shelf,
    download: &Download,
    target: WhisperModel,
) -> Result<(), String> {
    let mut download_state = lock(&download.state);
    shelf.select_installed(target)?;
    if let Some(active) = download_state.active.as_mut() {
        if active.model != target {
            active.activate_when_ready = false;
        }
    }
    if download_state
        .failure
        .is_some_and(|(failed_model, _)| failed_model == target)
    {
        download_state.failure = None;
    }
    download_state.cancelled = false;
    Ok(())
}

/// Removes one installed local model that is neither the active selection,
/// nor used by an active recording, nor downloading.
pub(super) fn remove_unused_model(
    shelf: &Shelf,
    download: &Download,
    turns: &Mutex<Turns>,
    target: WhisperModel,
) -> Result<DictationModelsState, String> {
    {
        let mut download_state = lock(&download.state);
        let turns_guard = lock(turns);
        if shelf.active_model() == target
            || turns_guard.using(target)
            || download_state
                .active
                .as_ref()
                .is_some_and(|entry| entry.model == target)
        {
            return Err("model_in_use".to_owned());
        }
        let engine = WhisperEngine::new(target);
        if let Err(error) = shelf.store.remove(&engine) {
            eprintln!(
                "[dictation] failed to remove model {}: {error}",
                target.id()
            );
            return Err("model_remove_failed".to_owned());
        }
        if download_state
            .failure
            .is_some_and(|(failed_model, _)| failed_model == target)
        {
            download_state.failure = None;
        }
    }
    Ok(snapshot_models(shelf, download, turns))
}

pub(super) fn resolve_download_target(
    model_id: Option<&str>,
    is_full_window: bool,
    active_model: WhisperModel,
) -> Result<(WhisperModel, bool), String> {
    match model_id {
        Some(id) => {
            if !is_full_window {
                return Err("full_window_required".to_owned());
            }
            let target = WhisperModel::parse(id).ok_or_else(|| "unknown_model".to_owned())?;
            Ok((target, true))
        }
        None => Ok((active_model, false)),
    }
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ComposerModelStatus {
    /// Missing, downloading or ready.
    model: &'static str,
    /// Size of the file to offer or track.
    model_bytes: u64,
    received_bytes: u64,
    download_failure: Option<&'static str>,
    pub(super) on_graphics_chip: bool,
}

pub(super) fn composer_model_status(
    shelf: &Shelf,
    download: &Download,
) -> Result<ComposerModelStatus, String> {
    // Lock `download.state` before reading `shelf.active` and check the store
    // afterward: the download worker renames the file to disk before clearing
    // `download.state.active` and switching `shelf.active`, so a completing
    // download can never transiently appear as `missing` with no failure.
    let (active_model, downloading_target, failure_code, cancelled, received_bytes) = {
        let download_state = lock(&download.state);
        let active_model = shelf.active_model();
        let downloading_target = download_state
            .active
            .as_ref()
            .filter(|entry| {
                !entry.stop.stopped() && (entry.model == active_model || entry.activate_when_ready)
            })
            .map(|entry| entry.model);
        let failure_code = download_state.failure.map(|(_, code)| code);
        let cancelled = download_state.cancelled;
        let received_bytes = download.received.load(Ordering::Relaxed);
        (
            active_model,
            downloading_target,
            failure_code,
            cancelled,
            received_bytes,
        )
    };
    let engine = WhisperEngine::new(active_model);
    if !engine.supported() {
        return Err(refused(DictationError::EngineUnsupported));
    }
    let active_installed = shelf.store.installed(&engine);
    let download_failure = if active_installed {
        None
    } else if let Some(code) = failure_code {
        Some(code)
    } else if cancelled {
        Some(DictationError::ModelDownloadCancelled.code())
    } else {
        None
    };
    let (model, model_bytes, received_bytes) = if active_installed {
        ("ready", active_model.descriptor().bytes, 0)
    } else if let Some(target) = downloading_target {
        ("downloading", target.descriptor().bytes, received_bytes)
    } else {
        ("missing", active_model.descriptor().bytes, 0)
    };
    Ok(ComposerModelStatus {
        model,
        model_bytes,
        received_bytes,
        download_failure,
        on_graphics_chip: engine.on_graphics_chip(),
    })
}

#[cfg(test)]
mod tests;
