//! The file through which a managed provider says how the program it ran
//! ended (see `hmux_session_protocol::provider_exit_diagnostic`).
//!
//! The Host names one private file per provider launch, in its runtime
//! directory, and passes its path in `HMUX_PROVIDER_EXIT_DIAGNOSTIC_FILE`.
//! After the provider exits, the Host reads it once, deletes it, and holds
//! what it read to the diagnostic's bounds. A file that is missing, too
//! large, not a regular file or not a diagnostic gives none.

use hmux_host::provider_epoch::ProviderExitDiagnostic;
use hmux_runtime_contract::HMUX_PROVIDER_EXIT_DIAGNOSTIC_FILE_ENV;
use portable_pty::CommandBuilder;
use std::fs::{self, OpenOptions};
use std::io::Read;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use uuid::Uuid;

/// Room for a bounded diagnostic in JSON, whose escapes can double its text.
const MAX_FILE_BYTES: u64 = 32 * 1024;

pub(crate) struct ProviderExitDiagnosticFile {
    path: PathBuf,
}

impl ProviderExitDiagnosticFile {
    pub(crate) fn prepare(runtime_directory: &Path) -> Self {
        let nonce = Uuid::new_v4().simple().to_string();
        Self {
            path: runtime_directory.join(format!("provider-exit-{nonce}.json")),
        }
    }

    /// What the provider left, read once; the file is gone afterwards.
    pub(crate) fn take(self) -> Option<ProviderExitDiagnostic> {
        let mut file = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(&self.path)
            .ok()?;
        if !file.metadata().ok()?.is_file() {
            return None;
        }
        let mut bytes = Vec::new();
        file.by_ref()
            .take(MAX_FILE_BYTES + 1)
            .read_to_end(&mut bytes)
            .ok()?;
        if bytes.len() as u64 > MAX_FILE_BYTES {
            return None;
        }
        serde_json::from_slice::<ProviderExitDiagnostic>(&bytes)
            .ok()
            .map(ProviderExitDiagnostic::bounded)
    }
}

/// Names the file, if this launch has one, to the provider. A provider
/// without one does not keep the path of an enclosing session's.
pub(crate) fn offer(file: Option<&ProviderExitDiagnosticFile>, command: &mut CommandBuilder) {
    match file {
        Some(file) => command.env(HMUX_PROVIDER_EXIT_DIAGNOSTIC_FILE_ENV, &file.path),
        None => command.env_remove(HMUX_PROVIDER_EXIT_DIAGNOSTIC_FILE_ENV),
    }
}

impl Drop for ProviderExitDiagnosticFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    fn prepared() -> (tempfile::TempDir, ProviderExitDiagnosticFile, PathBuf) {
        let directory = tempfile::tempdir().unwrap();
        let file = ProviderExitDiagnosticFile::prepare(directory.path());
        let path = file.path.clone();
        (directory, file, path)
    }

    #[test]
    fn offers_its_path_to_the_provider_and_no_other() {
        let (_directory, file, path) = prepared();
        let mut command = CommandBuilder::new("/bin/true");
        offer(Some(&file), &mut command);
        assert_eq!(
            command.get_env(HMUX_PROVIDER_EXIT_DIAGNOSTIC_FILE_ENV),
            Some(path.as_os_str())
        );
        offer(None, &mut command);
        assert_eq!(
            command.get_env(HMUX_PROVIDER_EXIT_DIAGNOSTIC_FILE_ENV),
            None
        );
    }

    #[test]
    fn takes_what_the_provider_wrote_once_and_bounds_it() {
        let (_directory, file, path) = prepared();
        let stderr = (1..=40).map(|n| format!("line {n}\n")).collect::<String>();
        fs::write(
            &path,
            serde_json::json!({
                "exit_code": 0,
                "signal": null,
                "stderr_tail": stderr,
                "stderr_truncated": false,
            })
            .to_string(),
        )
        .unwrap();
        let diagnostic = file.take().unwrap();
        assert_eq!(diagnostic.exit_code, Some(0));
        assert!(diagnostic.stderr_tail.starts_with("line 9\n"));
        assert!(diagnostic.stderr_truncated);
        assert!(!path.exists());
    }

    #[test]
    fn gives_none_for_a_missing_oversized_linked_or_invalid_file() {
        let (_directory, missing, _) = prepared();
        assert_eq!(missing.take(), None);

        let (_directory, oversized, path) = prepared();
        fs::write(&path, vec![b' '; MAX_FILE_BYTES as usize + 1]).unwrap();
        assert_eq!(oversized.take(), None);
        assert!(!path.exists());

        let (directory, linked, path) = prepared();
        let target = directory.path().join("target.json");
        fs::write(
            &target,
            r#"{"exit_code":1,"signal":null,"stderr_tail":"x","stderr_truncated":false}"#,
        )
        .unwrap();
        symlink(&target, &path).unwrap();
        assert_eq!(linked.take(), None);
        assert!(target.exists());

        let (_directory, invalid, path) = prepared();
        fs::write(&path, "not json").unwrap();
        assert_eq!(invalid.take(), None);
    }

    #[test]
    fn an_untaken_file_is_removed() {
        let (_directory, file, path) = prepared();
        fs::write(&path, "{}").unwrap();
        drop(file);
        assert!(!path.exists());
    }
}
