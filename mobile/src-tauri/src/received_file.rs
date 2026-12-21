//! A file that came with a message (#2824), in the phone's own viewer: Quick
//! Look on iOS, on Android the app the person has for its kind.
//!
//! The viewer reads a copy in the app's cache, each in a folder of its own. On
//! iOS the copy goes when the viewer closes. Android doesn't say when the other
//! app is done with it, so there it goes at the app's next start, as does one
//! that a closed app left behind.

#[cfg(target_os = "android")]
#[path = "received_file_android.rs"]
mod viewer;
#[cfg(target_os = "ios")]
#[path = "received_file_ios.rs"]
mod viewer;

use base64::engine::general_purpose::STANDARD;
use base64::Engine as _;
use serde::Deserialize;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::{fs, io};
use tauri::Manager;

/// Nothing on this phone opens a file of this kind.
const NO_APP: &str = "no_app";
/// It could not be shown, for a reason that may pass.
const NOT_SHOWN: &str = "not_shown";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReceivedFile {
    name: String,
    media_type: String,
    data_b64: String,
}

#[tauri::command]
pub async fn show_received_file(
    window: tauri::WebviewWindow,
    file: ReceivedFile,
) -> Result<(), &'static str> {
    let showing = tauri::async_runtime::spawn_blocking(move || {
        let folder = folder(&window).ok_or(NOT_SHOWN)?;
        let bytes = STANDARD.decode(file.data_b64).map_err(|_| NOT_SHOWN)?;
        let copy = keep(&folder, &file.name, &bytes).map_err(|_| NOT_SHOWN)?;
        let shown = viewer::show(&window, &copy, &file.media_type);
        if shown.is_err() {
            forget(&copy);
        }
        shown
    });
    showing.await.map_err(|_| NOT_SHOWN)?
}

/// Remove the copies an earlier run left.
pub fn clear(app: &impl Manager<tauri::Wry>) {
    if let Some(folder) = folder(app) {
        let _ = fs::remove_dir_all(folder);
    }
}

/// Where the copies are, which a reset of this phone empties too.
pub fn folder(app: &impl Manager<tauri::Wry>) -> Option<PathBuf> {
    let cache = app.path().app_cache_dir().ok()?;
    Some(cache.join("received-files"))
}

/// A copy of the file under its own name, which the viewer shows and reads the
/// kind from.
fn keep(folder: &Path, name: &str, bytes: &[u8]) -> io::Result<PathBuf> {
    static COPIES: AtomicU64 = AtomicU64::new(0);
    if Path::new(name).file_name() != Some(name.as_ref()) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let own = folder.join(COPIES.fetch_add(1, Ordering::Relaxed).to_string());
    fs::create_dir_all(&own)?;
    let copy = own.join(name);
    fs::write(&copy, bytes).inspect_err(|_| forget(&copy))?;
    Ok(copy)
}

/// The kinds to open a file as, until there is an app for one. A computer goes
/// by the bytes, where a film is only bytes and a spreadsheet only an archive
/// or text: there its name says more. Text stays text, as `.ts` names a program
/// here and a film elsewhere, and what no app opens by name one for text does.
#[cfg(any(target_os = "android", test))]
fn kinds<'a>(by_bytes: &'a str, by_name: Option<&'a str>) -> Vec<&'a str> {
    match (by_bytes, by_name) {
        // The system's installer, which closes without a word for an app that
        // may not install others.
        (_, Some("application/vnd.android.package-archive")) => vec![by_bytes],
        ("application/octet-stream" | "application/zip", Some(named)) => vec![named],
        ("text/plain", Some(named)) if named != by_bytes && named.starts_with("text/") => {
            vec![named, by_bytes]
        }
        _ => vec![by_bytes],
    }
}

/// Remove a copy that [`keep`] made, and its folder.
fn forget(copy: &Path) {
    let _ = fs::remove_file(copy);
    if let Some(own) = copy.parent() {
        let _ = fs::remove_dir(own);
    }
}

/// A computer has no such viewer. This one lets the app's tests build there.
#[cfg(not(any(target_os = "ios", target_os = "android")))]
mod viewer {
    use std::path::Path;

    pub(super) fn show(_: &tauri::WebviewWindow, _: &Path, _: &str) -> Result<(), &'static str> {
        Err(super::NO_APP)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_copy_has_its_own_name_and_folder_and_goes_whole() {
        let root = tempfile::tempdir().unwrap();
        let folder = root.path().join("received-files");
        let [first, second] =
            [b"one", b"two"].map(|bytes| keep(&folder, "계획 v2.pdf", bytes).unwrap());
        assert_ne!(first, second);
        assert_eq!(first.file_name().unwrap(), "계획 v2.pdf");
        assert_eq!(fs::read(&first).unwrap(), b"one");
        forget(&first);
        assert!(!first.parent().unwrap().exists());
        assert_eq!(fs::read(&second).unwrap(), b"two");
    }

    #[test]
    fn a_name_says_the_kind_where_the_bytes_say_little() {
        const BYTES: &str = "application/octet-stream";
        const ARCHIVE: &str = "application/zip";
        const WORDS: &str = "application/msword";
        const APP: &str = "application/vnd.android.package-archive";
        for (by_bytes, by_name, opened_as) in [
            (BYTES, Some("video/mp4"), vec!["video/mp4"]),
            (ARCHIVE, Some(WORDS), vec![WORDS]),
            (ARCHIVE, None, vec![ARCHIVE]),
            (ARCHIVE, Some(APP), vec![ARCHIVE]),
            (
                "text/plain",
                Some("text/csv"),
                vec!["text/csv", "text/plain"],
            ),
            ("text/plain", Some("text/plain"), vec!["text/plain"]),
            ("text/plain", Some("video/mp2ts"), vec!["text/plain"]),
            (
                "application/pdf",
                Some("text/plain"),
                vec!["application/pdf"],
            ),
        ] {
            assert_eq!(kinds(by_bytes, by_name), opened_as);
        }
    }

    /// Nothing is written outside the copy's own folder, whatever a computer
    /// calls the file.
    #[test]
    fn a_name_that_is_a_path_is_not_kept() {
        let root = tempfile::tempdir().unwrap();
        for name in [
            "../plan.pdf",
            "/plan.pdf",
            "a/plan.pdf",
            "plan.pdf/",
            "..",
            ".",
            "",
        ] {
            assert!(keep(root.path(), name, b"one").is_err(), "{name}");
        }
        assert_eq!(fs::read_dir(root.path()).unwrap().count(), 0);
    }
}
