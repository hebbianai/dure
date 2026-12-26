use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};

use sha1::{Digest, Sha1};

use crate::DictationError;

/// One model file an engine can run, and how to tell it arrived whole.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ModelDescriptor {
    /// Stable across releases: settings name a model by it.
    pub id: &'static str,
    pub file_name: &'static str,
    pub url: &'static str,
    /// Lowercase hex SHA-1 of the file, the digest its publisher lists.
    pub sha1: &'static str,
    /// About how long the file is, as its publisher rounds it: what a person
    /// is told before the download, and the scale of its progress. The digest
    /// decides whether the file is the model, not this.
    pub about_bytes: u64,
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

    pub fn path(&self, engine: &str, model: &ModelDescriptor) -> PathBuf {
        self.root.join(engine).join(model.file_name)
    }

    /// A file takes its final name only once its digest matched, so its
    /// presence is the whole question.
    pub fn installed(&self, engine: &str, model: &ModelDescriptor) -> bool {
        self.path(engine, model).is_file()
    }

    /// Fetches the model beside its final place, checks its digest, and only
    /// then gives it its name. `progress` hears the bytes
    /// received so far. A file that fails the check is removed.
    pub fn install(
        &self,
        engine: &str,
        model: &ModelDescriptor,
        fetch: &dyn Fetch,
        progress: &dyn Fn(u64),
    ) -> Result<PathBuf, DictationError> {
        let path = self.path(engine, model);
        if self.installed(engine, model) {
            return Ok(path);
        }
        let failed = |error: std::io::Error| DictationError::ModelDownloadFailed(error.to_string());
        let dir = path.parent().unwrap_or(Path::new("."));
        fs::create_dir_all(dir).map_err(failed)?;
        let partial = dir.join(format!("{}.part", model.file_name));
        let result = fetch_checked(&partial, model, fetch, progress)
            .and_then(|()| fs::rename(&partial, &path).map_err(failed));
        if result.is_err() {
            let _ = fs::remove_file(&partial);
        }
        result.map(|()| path)
    }

    pub fn remove(&self, engine: &str, model: &ModelDescriptor) -> Result<(), DictationError> {
        match fs::remove_file(self.path(engine, model)) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(DictationError::ModelDownloadFailed(error.to_string())),
        }
    }
}

fn fetch_checked(
    partial: &Path,
    model: &ModelDescriptor,
    fetch: &dyn Fetch,
    progress: &dyn Fn(u64),
) -> Result<(), DictationError> {
    let failed = |error: std::io::Error| DictationError::ModelDownloadFailed(error.to_string());
    let mut file = File::create(partial).map_err(failed)?;
    let mut digest = Sha1::new();
    let mut received = 0u64;
    fetch.fetch(model.url, &mut |chunk| {
        received += chunk.len() as u64;
        // Far more than the model's length is not the model: stop before
        // the disk fills with it.
        if received > model.about_bytes.saturating_mul(2) {
            return Err(DictationError::ModelCorrupt);
        }
        digest.update(chunk);
        file.write_all(chunk).map_err(failed)?;
        progress(received);
        Ok(())
    })?;
    file.sync_all().map_err(failed)?;
    let hex: String = digest
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    if hex != model.sha1 {
        return Err(DictationError::ModelCorrupt);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use super::*;

    const BODY: &[u8] = b"hello dictation";
    const MODEL: ModelDescriptor = ModelDescriptor {
        id: "test",
        file_name: "test.bin",
        url: "https://models.invalid/test.bin",
        // `printf "hello dictation" | sha1sum`
        sha1: "0d6aef81ab95d8ef2b0d49c5b1d5e0fd2da58ec9",
        about_bytes: BODY.len() as u64,
    };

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
        assert!(!store.installed("fake", &MODEL));
        let seen = RefCell::new(Vec::new());
        let path = store
            .install("fake", &MODEL, &Serves(BODY), &|n| {
                seen.borrow_mut().push(n)
            })
            .unwrap();
        assert_eq!(path, root.path().join("fake").join("test.bin"));
        assert_eq!(fs::read(&path).unwrap(), BODY);
        assert!(store.installed("fake", &MODEL));
        assert_eq!(*seen.borrow(), vec![4, 8, 12, 15]);
        // Installed already: nothing is fetched again.
        store.install("fake", &MODEL, &Refuses, &|_| {}).unwrap();
        store.remove("fake", &MODEL).unwrap();
        assert!(!store.installed("fake", &MODEL));
        store.remove("fake", &MODEL).unwrap();
    }

    #[test]
    fn a_file_with_another_digest_is_refused_and_leaves_nothing() {
        let root = tempfile::tempdir().unwrap();
        let store = ModelStore::new(root.path());
        // Same length, other bytes.
        let result = store.install("fake", &MODEL, &Serves(b"HELLO DICTATION"), &|_| {});
        assert_eq!(result, Err(DictationError::ModelCorrupt));
        assert!(files_in(&root.path().join("fake")).is_empty());
    }

    #[test]
    fn a_cut_body_and_one_that_never_ends_are_refused() {
        let root = tempfile::tempdir().unwrap();
        let store = ModelStore::new(root.path());
        // The second is past twice the model's length before it ends.
        for body in [
            &b"hello"[..],
            &b"hello dictation and a great deal more than that"[..],
        ] {
            let result = store.install("fake", &MODEL, &Serves(body), &|_| {});
            assert_eq!(result, Err(DictationError::ModelCorrupt));
            assert!(files_in(&root.path().join("fake")).is_empty());
        }
    }

    #[test]
    fn a_fetch_that_fails_says_so_and_leaves_nothing() {
        let root = tempfile::tempdir().unwrap();
        let store = ModelStore::new(root.path());
        let result = store.install("fake", &MODEL, &Refuses, &|_| {});
        assert_eq!(
            result,
            Err(DictationError::ModelDownloadFailed("offline".into()))
        );
        assert!(files_in(&root.path().join("fake")).is_empty());
        assert!(!store.installed("fake", &MODEL));
    }
}
