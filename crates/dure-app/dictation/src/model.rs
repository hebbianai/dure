use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};

use sha2::{Digest, Sha256};

use crate::{DictationError, Engine, Stop};

/// Supported local Whisper models from one pinned revision of whisper.cpp.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum WhisperModel {
    BaseQ5,
    SmallQ5,
    LargeV3TurboQ5,
    LargeV3Q5,
}

const WHISPER_BASE_Q5: ModelDescriptor = ModelDescriptor {
    file_name: "ggml-base-q5_1.bin",
    url: "https://huggingface.co/ggerganov/whisper.cpp/resolve/5359861c739e955e79d9a303bcbc70fb988958b1/ggml-base-q5_1.bin",
    sha256: "422f1ae452ade6f30a004d7e5c6a43195e4433bc370bf23fac9cc591f01a8898",
    bytes: 59_707_625,
};

const WHISPER_SMALL_Q5: ModelDescriptor = ModelDescriptor {
    file_name: "ggml-small-q5_1.bin",
    url: "https://huggingface.co/ggerganov/whisper.cpp/resolve/5359861c739e955e79d9a303bcbc70fb988958b1/ggml-small-q5_1.bin",
    sha256: "ae85e4a935d7a567bd102fe55afc16bb595bdb618e11b2fc7591bc08120411bb",
    bytes: 190_085_487,
};

const WHISPER_LARGE_V3_TURBO_Q5: ModelDescriptor = ModelDescriptor {
    file_name: "ggml-large-v3-turbo-q5_0.bin",
    url: "https://huggingface.co/ggerganov/whisper.cpp/resolve/5359861c739e955e79d9a303bcbc70fb988958b1/ggml-large-v3-turbo-q5_0.bin",
    sha256: "394221709cd5ad1f40c46e6031ca61bce88931e6e088c188294c6d5a55ffa7e2",
    bytes: 574_041_195,
};

const WHISPER_LARGE_V3_Q5: ModelDescriptor = ModelDescriptor {
    file_name: "ggml-large-v3-q5_0.bin",
    url: "https://huggingface.co/ggerganov/whisper.cpp/resolve/5359861c739e955e79d9a303bcbc70fb988958b1/ggml-large-v3-q5_0.bin",
    sha256: "d75795ecff3f83b5faa89d1900604ad8c780abd5739fae406de19f23ecd98ad1",
    bytes: 1_081_140_203,
};

impl Default for WhisperModel {
    fn default() -> Self {
        Self::default_for(
            Self::ON_GRAPHICS_CHIP,
            std::thread::available_parallelism().map_or(4, usize::from),
        )
    }
}

impl WhisperModel {
    // The Whisper build enables Metal only on macOS.
    pub(crate) const ON_GRAPHICS_CHIP: bool = cfg!(target_os = "macos");

    /// The first download to offer on a computer with no models yet.
    pub const fn default_for(on_graphics_chip: bool, cpu_cores: usize) -> Self {
        if on_graphics_chip {
            Self::LargeV3TurboQ5
        } else if cpu_cores >= 8 {
            Self::SmallQ5
        } else {
            Self::BaseQ5
        }
    }

    pub const fn next_faster(self) -> Option<Self> {
        match self {
            Self::LargeV3Q5 => Some(Self::LargeV3TurboQ5),
            Self::LargeV3TurboQ5 => Some(Self::SmallQ5),
            Self::SmallQ5 => Some(Self::BaseQ5),
            Self::BaseQ5 => None,
        }
    }

    /// Every supported local Whisper model, ordered from smallest to largest.
    pub const ALL: &'static [Self] = &[
        Self::BaseQ5,
        Self::SmallQ5,
        Self::LargeV3TurboQ5,
        Self::LargeV3Q5,
    ];

    /// Stable across releases: persisted in desktop settings and passed over IPC.
    pub const fn id(self) -> &'static str {
        match self {
            Self::BaseQ5 => "whisper-base-q5_1",
            Self::SmallQ5 => "whisper-small-q5_1",
            Self::LargeV3TurboQ5 => "whisper-large-v3-turbo-q5_0",
            Self::LargeV3Q5 => "whisper-large-v3-q5_0",
        }
    }

    pub fn parse(id: &str) -> Option<Self> {
        Self::ALL.iter().copied().find(|model| model.id() == id)
    }

    pub const fn descriptor(self) -> &'static ModelDescriptor {
        match self {
            Self::BaseQ5 => &WHISPER_BASE_Q5,
            Self::SmallQ5 => &WHISPER_SMALL_Q5,
            Self::LargeV3TurboQ5 => &WHISPER_LARGE_V3_TURBO_Q5,
            Self::LargeV3Q5 => &WHISPER_LARGE_V3_Q5,
        }
    }

    pub fn is_default(self) -> bool {
        self == Self::default()
    }
}

/// The model file an engine runs, and how to tell it arrived whole.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ModelDescriptor {
    pub file_name: &'static str,
    /// Names one fixed revision, so that the publisher's next upload is
    /// not what a person downloads.
    pub url: &'static str,
    /// Lowercase hex SHA-256 of the file.
    pub sha256: &'static str,
    /// The file's length: what a person is told before the download, the
    /// scale of its progress, and where a longer body is cut off.
    pub bytes: u64,
}

/// How a model's bytes arrive: HTTPS in the app, a fixture in a test.
pub trait Fetch: Send + Sync {
    /// Hands the body at `url` to `sink` in order, stopping at its first error.
    fn fetch(
        &self,
        url: &str,
        sink: &mut dyn FnMut(&[u8]) -> Result<(), DictationError>,
    ) -> Result<(), DictationError>;
}

/// The directory models are kept in, one folder for each engine.
#[derive(Debug, Clone)]
pub struct ModelStore {
    root: PathBuf,
}

impl ModelStore {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    pub fn path(&self, engine: &dyn Engine) -> PathBuf {
        self.root.join(engine.id()).join(engine.model().file_name)
    }

    /// Whether a file of the model's length has its name. What is in it counts
    /// when it is read.
    pub fn installed(&self, engine: &dyn Engine) -> bool {
        fs::metadata(self.path(engine))
            .is_ok_and(|found| found.is_file() && found.len() == engine.model().bytes)
    }

    /// The model's bytes, checked against its digest. The caller loads these
    /// and not the file, which any program of the person's may change. A file
    /// that is not the model is removed, as if it had never been fetched.
    pub fn read(&self, engine: &dyn Engine) -> Result<Vec<u8>, DictationError> {
        let model = engine.model();
        if !self.installed(engine) {
            return Err(DictationError::ModelMissing);
        }
        let path = self.path(engine);
        let mut bytes = Vec::with_capacity(usize::try_from(model.bytes).unwrap_or_default());
        File::open(&path)
            .and_then(|file| file.take(model.bytes + 1).read_to_end(&mut bytes))
            .map_err(|error| DictationError::EngineFailed(error.to_string()))?;
        if hex(Sha256::digest(&bytes)) != model.sha256 {
            let _ = fs::remove_file(&path);
            return Err(DictationError::ModelMissing);
        }
        Ok(bytes)
    }

    /// Fetches the model beside its final place, checks its digest, and only
    /// then gives it its name. `progress` hears the bytes received so far.
    /// Stopping via `stop` or failing the check removes the partial file
    /// without disturbing other installed models.
    pub fn install(
        &self,
        engine: &dyn Engine,
        fetch: &dyn Fetch,
        stop: &Stop,
        progress: &dyn Fn(u64),
    ) -> Result<PathBuf, DictationError> {
        let model = engine.model();
        let path = self.path(engine);
        if self.installed(engine) {
            return Ok(path);
        }
        if stop.stopped() {
            return Err(DictationError::ModelDownloadCancelled);
        }
        let failed = |error: std::io::Error| DictationError::ModelDownloadFailed(error.to_string());
        let dir = path.parent().unwrap_or(Path::new("."));
        fs::create_dir_all(dir).map_err(failed)?;
        let partial = dir.join(format!("{}.part", model.file_name));
        let result = fetch_checked(&partial, model, fetch, stop, progress).and_then(|()| {
            if stop.stopped() {
                return Err(DictationError::ModelDownloadCancelled);
            }
            fs::rename(&partial, &path).map_err(failed)
        });
        if result.is_err() {
            let _ = fs::remove_file(&partial);
        }
        result.map(|()| path)
    }

    /// Removes one engine's installed model file without touching other
    /// installed models, partial downloads, or anything behind a symlink.
    /// Already-absent files succeed idempotently.
    pub fn remove(&self, engine: &dyn Engine) -> std::io::Result<()> {
        if !is_single_normal_component(engine.id())
            || !is_single_normal_component(engine.model().file_name)
        {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "model store path component must be a single normal name",
            ));
        }
        let path = self.path(engine);
        let Some(dir) = path.parent() else {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "model path has no parent directory",
            ));
        };
        for (candidate, label) in [
            (self.root.as_path(), "model store"),
            (dir, "engine model directory"),
        ] {
            match fs::symlink_metadata(candidate) {
                Ok(meta) if meta.file_type().is_symlink() || !meta.is_dir() => {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::InvalidInput,
                        format!("{label} is not a real directory"),
                    ));
                }
                Ok(_) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
                Err(error) => return Err(error),
            }
        }
        match fs::symlink_metadata(&path) {
            Ok(meta) if meta.file_type().is_symlink() || !meta.is_file() => {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    "model path is not a regular file",
                ));
            }
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(error),
        }
        match fs::remove_file(&path) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error),
        }
    }
}

fn fetch_checked(
    partial: &Path,
    model: &ModelDescriptor,
    fetch: &dyn Fetch,
    stop: &Stop,
    progress: &dyn Fn(u64),
) -> Result<(), DictationError> {
    let failed = |error: std::io::Error| DictationError::ModelDownloadFailed(error.to_string());
    let mut file = File::create(partial).map_err(failed)?;
    let mut digest = Sha256::new();
    let mut received = 0u64;
    fetch.fetch(model.url, &mut |chunk| {
        if stop.stopped() {
            return Err(DictationError::ModelDownloadCancelled);
        }
        received += chunk.len() as u64;
        // A longer body is not the model: stop before the disk fills with it.
        if received > model.bytes {
            return Err(DictationError::ModelCorrupt);
        }
        digest.update(chunk);
        file.write_all(chunk).map_err(failed)?;
        progress(received);
        Ok(())
    })?;
    if stop.stopped() {
        return Err(DictationError::ModelDownloadCancelled);
    }
    file.sync_all().map_err(failed)?;
    if hex(digest.finalize()) != model.sha256 {
        return Err(DictationError::ModelCorrupt);
    }
    Ok(())
}

fn is_single_normal_component(segment: &str) -> bool {
    let mut components = Path::new(segment).components();
    matches!(components.next(), Some(Component::Normal(_))) && components.next().is_none()
}

fn hex(digest: impl AsRef<[u8]>) -> String {
    digest
        .as_ref()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use super::*;

    const BODY: &[u8] = b"hello dictation";
    const MODEL: ModelDescriptor = ModelDescriptor {
        file_name: "test.bin",
        url: "https://models.invalid/test.bin",
        // `printf "hello dictation" | sha256sum`
        sha256: "bd5cd9f3d688aa07c8d1800eddc68c1ad73a67816bbfeb6ed4509d749ddc6d19",
        bytes: BODY.len() as u64,
    };

    struct Fake;

    impl Engine for Fake {
        fn id(&self) -> &'static str {
            "fake"
        }
        fn model(&self) -> &'static ModelDescriptor {
            &MODEL
        }
        fn load(&self, _: &[u8]) -> Result<Box<dyn crate::Transcriber>, DictationError> {
            unreachable!("a store loads nothing")
        }
    }

    struct Serves(&'static [u8]);

    impl Fetch for Serves {
        fn fetch(
            &self,
            url: &str,
            sink: &mut dyn FnMut(&[u8]) -> Result<(), DictationError>,
        ) -> Result<(), DictationError> {
            assert_eq!(url, MODEL.url);
            self.0.chunks(4).try_for_each(sink)
        }
    }

    struct Refuses;

    impl Fetch for Refuses {
        fn fetch(
            &self,
            _: &str,
            _: &mut dyn FnMut(&[u8]) -> Result<(), DictationError>,
        ) -> Result<(), DictationError> {
            Err(DictationError::ModelDownloadFailed("offline".into()))
        }
    }

    fn files_in(dir: &Path) -> Vec<String> {
        fs::read_dir(dir)
            .map(|entries| {
                entries
                    .map(|e| e.unwrap().file_name().into_string().unwrap())
                    .collect()
            })
            .unwrap_or_default()
    }

    #[test]
    fn a_model_that_arrives_whole_is_installed_under_its_engine() {
        let root = tempfile::tempdir().unwrap();
        let store = ModelStore::new(root.path());
        assert!(!store.installed(&Fake));
        let seen = RefCell::new(Vec::new());
        let path = store
            .install(&Fake, &Serves(BODY), &Stop::default(), &|n| {
                seen.borrow_mut().push(n)
            })
            .unwrap();
        assert_eq!(path, root.path().join("fake").join("test.bin"));
        assert_eq!(fs::read(&path).unwrap(), BODY);
        assert!(store.installed(&Fake));
        assert_eq!(*seen.borrow(), vec![4, 8, 12, 15]);
        // Installed already: nothing is fetched again.
        store
            .install(&Fake, &Refuses, &Stop::default(), &|_| {})
            .unwrap();
    }

    #[test]
    fn a_model_that_was_changed_or_cut_after_its_download_is_not_read_and_is_fetched_again() {
        let root = tempfile::tempdir().unwrap();
        let store = ModelStore::new(root.path());
        let path = store
            .install(&Fake, &Serves(BODY), &Stop::default(), &|_| {})
            .unwrap();
        assert_eq!(store.read(&Fake).unwrap(), BODY);
        // Same length, one byte changed.
        fs::write(&path, b"hello dictatioN").unwrap();
        assert_eq!(store.read(&Fake), Err(DictationError::ModelMissing));
        assert!(!path.exists());
        store
            .install(&Fake, &Serves(BODY), &Stop::default(), &|_| {})
            .unwrap();
        fs::write(&path, b"hello").unwrap();
        assert!(!store.installed(&Fake));
        assert_eq!(store.read(&Fake), Err(DictationError::ModelMissing));
        store
            .install(&Fake, &Serves(BODY), &Stop::default(), &|_| {})
            .unwrap();
        assert_eq!(store.read(&Fake).unwrap(), BODY);
    }

    #[test]
    fn a_file_with_another_digest_is_refused_and_leaves_nothing() {
        let root = tempfile::tempdir().unwrap();
        let store = ModelStore::new(root.path());
        // Same length, other bytes.
        let result = store.install(
            &Fake,
            &Serves(b"HELLO DICTATION"),
            &Stop::default(),
            &|_| {},
        );
        assert_eq!(result, Err(DictationError::ModelCorrupt));
        assert!(files_in(&root.path().join("fake")).is_empty());
    }

    #[test]
    fn a_cut_body_and_one_that_never_ends_are_refused() {
        let root = tempfile::tempdir().unwrap();
        let store = ModelStore::new(root.path());
        // The second is past the model's length before it ends.
        for body in [
            &b"hello"[..],
            &b"hello dictation and a great deal more than that"[..],
        ] {
            let result = store.install(&Fake, &Serves(body), &Stop::default(), &|_| {});
            assert_eq!(result, Err(DictationError::ModelCorrupt));
            assert!(files_in(&root.path().join("fake")).is_empty());
        }
    }

    #[test]
    fn a_fetch_that_fails_says_so_and_leaves_nothing() {
        let root = tempfile::tempdir().unwrap();
        let store = ModelStore::new(root.path());
        let result = store.install(&Fake, &Refuses, &Stop::default(), &|_| {});
        assert_eq!(
            result,
            Err(DictationError::ModelDownloadFailed("offline".into()))
        );
        assert!(files_in(&root.path().join("fake")).is_empty());
        assert!(!store.installed(&Fake));
    }

    #[test]
    fn cancelling_or_failing_a_second_model_leaves_the_installed_one_intact() {
        const SECOND_BODY: &[u8] = b"second model";
        const SECOND_MODEL: ModelDescriptor = ModelDescriptor {
            file_name: "second.bin",
            url: "https://models.invalid/second.bin",
            // `printf "second model" | sha256sum`
            sha256: "bd7a78c523db9d65b1c1dac69e1b42936b96eabb46cb7384d072dba0cf689431",
            bytes: SECOND_BODY.len() as u64,
        };
        struct Second;
        impl Engine for Second {
            fn id(&self) -> &'static str {
                "fake"
            }
            fn model(&self) -> &'static ModelDescriptor {
                &SECOND_MODEL
            }
            fn load(&self, _: &[u8]) -> Result<Box<dyn crate::Transcriber>, DictationError> {
                unreachable!("a store loads nothing")
            }
        }
        struct ServesSecond(&'static [u8]);
        impl Fetch for ServesSecond {
            fn fetch(
                &self,
                url: &str,
                sink: &mut dyn FnMut(&[u8]) -> Result<(), DictationError>,
            ) -> Result<(), DictationError> {
                assert_eq!(url, SECOND_MODEL.url);
                self.0.chunks(4).try_for_each(sink)
            }
        }

        let root = tempfile::tempdir().unwrap();
        let store = ModelStore::new(root.path());
        store
            .install(&Fake, &Serves(BODY), &Stop::default(), &|_| {})
            .unwrap();

        let stop = Stop::default();
        let cancelled = store.install(&Second, &ServesSecond(SECOND_BODY), &stop, &|_| {
            stop.stop();
        });
        assert_eq!(cancelled, Err(DictationError::ModelDownloadCancelled));
        assert!(!store.installed(&Second));
        assert!(store.installed(&Fake));
        assert_eq!(store.read(&Fake).unwrap(), BODY);
        assert_eq!(files_in(&root.path().join("fake")), vec!["test.bin"]);
    }

    #[test]
    fn first_use_fits_the_computers_graphics_and_available_cores() {
        use WhisperModel::*;
        assert_eq!(WhisperModel::default_for(true, 4), LargeV3TurboQ5);
        assert_eq!(WhisperModel::default_for(true, 16), LargeV3TurboQ5);
        assert_eq!(WhisperModel::default_for(false, 16), SmallQ5);
        assert_eq!(WhisperModel::default_for(false, 8), SmallQ5);
        assert_eq!(WhisperModel::default_for(false, 7), BaseQ5);
        assert_eq!(WhisperModel::default_for(false, 4), BaseQ5);
        assert_eq!(WhisperModel::default_for(false, 1), BaseQ5);
    }

    #[test]
    fn a_faster_model_is_one_step_smaller_and_stops_at_base() {
        use WhisperModel::*;
        assert_eq!(LargeV3Q5.next_faster(), Some(LargeV3TurboQ5));
        assert_eq!(LargeV3TurboQ5.next_faster(), Some(SmallQ5));
        assert_eq!(SmallQ5.next_faster(), Some(BaseQ5));
        assert_eq!(BaseQ5.next_faster(), None);
    }

    #[test]
    fn every_whisper_model_has_unique_id_file_pinned_url_and_valid_digest() {
        let mut ids = std::collections::HashSet::new();
        let mut files = std::collections::HashSet::new();
        let mut defaults = 0usize;
        for model in WhisperModel::ALL.iter().copied() {
            assert!(ids.insert(model.id()), "duplicate id {}", model.id());
            assert_eq!(WhisperModel::parse(model.id()), Some(model));
            let descriptor = model.descriptor();
            assert!(
                files.insert(descriptor.file_name),
                "duplicate file {}",
                descriptor.file_name
            );
            assert!(descriptor.bytes > 0);
            assert!(
                descriptor.url.starts_with(
                    "https://huggingface.co/ggerganov/whisper.cpp/resolve/5359861c739e955e79d9a303bcbc70fb988958b1/"
                ),
                "unpinned url {}",
                descriptor.url
            );
            assert!(descriptor.url.ends_with(descriptor.file_name));
            assert_eq!(descriptor.sha256.len(), 64);
            assert!(
                descriptor
                    .sha256
                    .bytes()
                    .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f')),
                "invalid sha256 {}",
                descriptor.sha256
            );
            if model.is_default() {
                defaults += 1;
            }
        }
        assert_eq!(defaults, 1);
        assert!(WhisperModel::default().is_default());
        assert_eq!(WhisperModel::parse("unknown"), None);
    }

    #[test]
    fn removing_a_model_deletes_only_its_file_and_is_idempotent() {
        const OTHER_BODY: &[u8] = b"second model";
        const OTHER_MODEL: ModelDescriptor = ModelDescriptor {
            file_name: "other.bin",
            url: "https://models.invalid/other.bin",
            sha256: "bd7a78c523db9d65b1c1dac69e1b42936b96eabb46cb7384d072dba0cf689431",
            bytes: OTHER_BODY.len() as u64,
        };
        struct Other;
        impl Engine for Other {
            fn id(&self) -> &'static str {
                "fake"
            }
            fn model(&self) -> &'static ModelDescriptor {
                &OTHER_MODEL
            }
            fn load(&self, _: &[u8]) -> Result<Box<dyn crate::Transcriber>, DictationError> {
                unreachable!("a store loads nothing")
            }
        }

        let root = tempfile::tempdir().unwrap();
        let store = ModelStore::new(root.path());
        store
            .install(&Fake, &Serves(BODY), &Stop::default(), &|_| {})
            .unwrap();
        fs::write(store.path(&Other), OTHER_BODY).unwrap();
        assert!(store.installed(&Fake));
        assert!(store.installed(&Other));

        store.remove(&Other).unwrap();
        assert!(!store.installed(&Other));
        assert!(store.installed(&Fake));
        assert_eq!(store.read(&Fake).unwrap(), BODY);
        // Removing an already-absent file succeeds cleanly.
        store.remove(&Other).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn removing_refuses_symlinks_and_leaves_the_target_intact() {
        let root = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let victim = outside.path().join("victim.bin");
        fs::write(&victim, BODY).unwrap();

        // Symlinked model file is refused without touching the target.
        let store = ModelStore::new(root.path().join("store-file"));
        let model_path = store.path(&Fake);
        fs::create_dir_all(model_path.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(&victim, &model_path).unwrap();
        assert_eq!(
            store.remove(&Fake).unwrap_err().kind(),
            std::io::ErrorKind::InvalidInput
        );
        assert!(victim.exists());
        assert!(fs::symlink_metadata(&model_path).is_ok());

        // Symlinked engine directory is refused without touching its contents.
        let outside_dir = outside.path().join("dir");
        fs::create_dir_all(&outside_dir).unwrap();
        let outside_model = outside_dir.join(MODEL.file_name);
        fs::write(&outside_model, BODY).unwrap();
        let dir_store = ModelStore::new(root.path().join("store-dir"));
        fs::create_dir_all(root.path().join("store-dir")).unwrap();
        std::os::unix::fs::symlink(&outside_dir, root.path().join("store-dir").join("fake"))
            .unwrap();
        assert_eq!(
            dir_store.remove(&Fake).unwrap_err().kind(),
            std::io::ErrorKind::InvalidInput
        );
        assert!(outside_model.exists());

        // Symlinked store root is refused without touching its contents.
        let root_target = outside.path().join("root-target");
        fs::create_dir_all(root_target.join("fake")).unwrap();
        let root_victim = root_target.join("fake").join(MODEL.file_name);
        fs::write(&root_victim, BODY).unwrap();
        let linked_root = root.path().join("linked-root");
        std::os::unix::fs::symlink(&root_target, &linked_root).unwrap();
        let root_store = ModelStore::new(&linked_root);
        assert_eq!(
            root_store.remove(&Fake).unwrap_err().kind(),
            std::io::ErrorKind::InvalidInput
        );
        assert!(root_victim.exists());
    }

    #[test]
    fn removing_refuses_traversal_or_multi_segment_engine_paths() {
        const TRAVERSAL: ModelDescriptor = ModelDescriptor {
            file_name: "../escape.bin",
            url: "https://models.invalid/escape.bin",
            sha256: MODEL.sha256,
            bytes: BODY.len() as u64,
        };
        struct BadFile;
        impl Engine for BadFile {
            fn id(&self) -> &'static str {
                "fake"
            }
            fn model(&self) -> &'static ModelDescriptor {
                &TRAVERSAL
            }
            fn load(&self, _: &[u8]) -> Result<Box<dyn crate::Transcriber>, DictationError> {
                unreachable!("a store loads nothing")
            }
        }
        struct BadId;
        impl Engine for BadId {
            fn id(&self) -> &'static str {
                "../outside"
            }
            fn model(&self) -> &'static ModelDescriptor {
                &MODEL
            }
            fn load(&self, _: &[u8]) -> Result<Box<dyn crate::Transcriber>, DictationError> {
                unreachable!("a store loads nothing")
            }
        }

        let root = tempfile::tempdir().unwrap();
        let store = ModelStore::new(root.path().join("models"));
        let escape = root.path().join("models").join("escape.bin");
        fs::create_dir_all(escape.parent().unwrap()).unwrap();
        fs::write(&escape, BODY).unwrap();
        assert_eq!(
            store.remove(&BadFile).unwrap_err().kind(),
            std::io::ErrorKind::InvalidInput
        );
        assert!(escape.exists());

        let outside = root.path().join("outside").join(MODEL.file_name);
        fs::create_dir_all(outside.parent().unwrap()).unwrap();
        fs::write(&outside, BODY).unwrap();
        assert_eq!(
            store.remove(&BadId).unwrap_err().kind(),
            std::io::ErrorKind::InvalidInput
        );
        assert!(outside.exists());
    }
}
