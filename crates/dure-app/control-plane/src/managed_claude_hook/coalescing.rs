//! Preserve the existing 60-second PreToolUse report coalescing. A stamp is
//! only a transport optimization after successful delivery, never readiness,
//! and anything else the main thread reports forgets it.

use std::{
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    time::Duration,
};

use sha2::{Digest, Sha256};

/// Where the hook keeps its stamps: `DURE_HOME`, else `~/.dure`. A home that
/// has only the legacy `~/.hebbian` gets none, so the hook never creates
/// `~/.dure` before the app moves the legacy home; its tool calls are then
/// reported each time.
pub(super) fn stamp_root() -> Option<PathBuf> {
    if let Some(root) = std::env::var_os("DURE_HOME").filter(|root| !root.is_empty()) {
        let root = PathBuf::from(root);
        return root.is_absolute().then_some(root);
    }
    let home = PathBuf::from(std::env::var_os(crate::person_home::VARIABLE)?);
    if !home.is_absolute() {
        return None;
    }
    let canonical = home.join(".dure");
    (canonical.is_dir() || !home.join(".hebbian").is_dir()).then_some(canonical)
}

fn owned_directory(path: &Path) -> bool {
    dure_private_files::assert_owner_directory(path).is_ok()
}

pub(super) struct Stamp {
    path: PathBuf,
    fence: Vec<u8>,
}

impl Stamp {
    pub fn new(root: &Path, conversation: &str, generation: &hmux_client::SessionFence) -> Self {
        let identity = Sha256::digest(conversation.as_bytes());
        let mut fence = Sha256::new();
        for field in [
            generation.session_id.as_str(),
            generation.workspace_id.as_str(),
            generation.runner_principal.as_str(),
            generation.runner_instance.as_str(),
            &generation.channel_epoch.to_string(),
            generation.host_instance_id.as_str(),
            generation.terminal_epoch.as_str(),
        ] {
            fence.update(field.as_bytes());
            fence.update([0]);
        }
        Self {
            path: root
                .join("hook-throttle")
                .join(format!("pretooluse-{identity:x}.stamp")),
            fence: format!("{:x}", fence.finalize()).into_bytes(),
        }
    }

    pub fn recent(&self) -> bool {
        let Some(directory) = self.path.parent() else {
            return false;
        };
        if !owned_directory(directory) {
            return false;
        }
        let Ok(mut file) = crate::private_record::open_for_read(&self.path) else {
            return false;
        };
        let Ok(entry) = dure_private_files::Entry::of(&file) else {
            return false;
        };
        let metadata = entry.metadata();
        if !crate::private_record::private_file(&entry)
            || metadata.len() != self.fence.len() as u64
            || !metadata
                .modified()
                .ok()
                .and_then(|time| time.elapsed().ok())
                .is_some_and(|elapsed| elapsed < Duration::from_secs(60))
        {
            return false;
        }
        let mut contents = Vec::new();
        (&mut file).take(65).read_to_end(&mut contents).is_ok() && contents == self.fence
    }

    /// Forgets the stamp: the thread's next tool call reports again.
    pub fn forget(&self) {
        let Some(directory) = self.path.parent() else {
            return;
        };
        if owned_directory(directory) {
            // Removes the entry itself, never what a substituted link names.
            let _ = fs::remove_file(&self.path);
        }
    }

    pub fn record(&self) {
        let Some(directory) = self.path.parent() else {
            return;
        };
        let _ = dure_private_files::create_private_directory(directory);
        if !owned_directory(directory) {
            return;
        }
        // Replacing our own private stamp atomically avoids following a link or
        // truncating another file if the previous entry has been substituted.
        let result = (|| -> std::io::Result<()> {
            let mut temporary = tempfile::Builder::new()
                .make_in(directory, dure_private_files::create_private_file)?;
            temporary.write_all(&self.fence)?;
            #[cfg(unix)]
            temporary
                .persist(&self.path)
                .map_err(std::io::Error::other)?;
            #[cfg(windows)]
            crate::private_record::replace(temporary.path(), &self.path)?;
            Ok(())
        })();
        let _ = result;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn only_successful_same_generation_reports_coalesce() {
        let root = tempfile::tempdir().unwrap();
        let mut fence = super::super::session_fence(&super::super::tests::environment()).unwrap();
        let stamp = Stamp::new(root.path(), "../conversation", &fence);
        assert!(!stamp.recent());
        stamp.record();
        assert!(stamp.recent());
        fence.terminal_epoch = "next-generation".into();
        let changed = Stamp::new(root.path(), "../conversation", &fence);
        assert!(!changed.recent());
        changed.record();
        assert!(changed.recent());
        assert!(!stamp.recent());
        assert_eq!(
            fs::read_dir(root.path().join("hook-throttle"))
                .unwrap()
                .count(),
            1
        );
    }

    #[test]
    fn a_forgotten_stamp_coalesces_nothing() {
        let root = tempfile::tempdir().unwrap();
        let fence = super::super::session_fence(&super::super::tests::environment()).unwrap();
        let stamp = Stamp::new(root.path(), "conversation", &fence);
        stamp.forget();
        stamp.record();
        assert!(stamp.recent());
        stamp.forget();
        assert!(!stamp.recent());
    }
}
