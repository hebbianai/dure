use dure_source_control::GitReader;
use std::path::{Path, PathBuf};

/// Patch headers stay aligned with the raw, NUL-delimited paths the listing
/// gave, whatever the owner configured; diff's stat-only refresh does not
/// honor optional-lock suppression, so it is turned off too.
const DIFF_SHAPE: &[&str] = &[
    "-c",
    "diff.autoRefreshIndex=false",
    "-c",
    "diff.noprefix=false",
    "-c",
    "diff.mnemonicprefix=false",
    "-c",
    "core.quotepath=false",
];

/// Only a private snapshot admits intent-to-add. Advisory tracked-only reads
/// borrow the real index without optional writes; reviews always take a copy.
pub(super) enum DiffIndex {
    Worktree,
    Snapshot(tempfile::TempPath),
}

impl DiffIndex {
    pub(super) fn observe(git: &GitReader) -> Result<Self, String> {
        let untracked = super::read(
            git,
            &[
                "ls-files",
                "--others",
                "--exclude-standard",
                "--directory",
                "--no-empty-directory",
                "-z",
            ],
        )?;
        if untracked.is_empty() {
            Ok(Self::Worktree)
        } else {
            Self::create(git)
        }
    }

    pub(super) fn create(git: &GitReader) -> Result<Self, String> {
        let real = super::read(git, &["rev-parse", "--git-path", "index"])?;
        let real = real.trim();
        let real_path = if Path::new(real).is_absolute() {
            PathBuf::from(real)
        } else {
            git.directory().join(real)
        };
        let temporary = tempfile::Builder::new()
            .prefix("dure-diff-index-")
            .tempfile()
            .map_err(|error| format!("temporary index: {error}"))?
            .into_temp_path();
        if real_path.exists() {
            let copied = std::fs::copy(&real_path, &temporary)
                .map_err(|error| format!("index copy: {error}"))?;
            #[cfg(test)]
            super::observation_tests::record_index_copy(copied);
            let _ = copied;
        } else {
            // Git accepts a missing index, but not the empty tempfile header.
            std::fs::remove_file(&temporary).map_err(|error| format!("empty index: {error}"))?;
        }
        let index = Self::Snapshot(temporary);
        index.read(
            git,
            &["add", "--intent-to-add", "--ignore-errors", "--", "."],
        )?;
        Ok(index)
    }

    /// Run `git <arguments>` against this index, in the diff's shape.
    pub(super) fn read(&self, git: &GitReader, arguments: &[&str]) -> Result<String, String> {
        let arguments: Vec<&str> = DIFF_SHAPE.iter().chain(arguments).copied().collect();
        match self {
            Self::Worktree => super::read(git, &arguments),
            Self::Snapshot(index) => {
                super::read(&git.with_index_file(index.to_path_buf()), &arguments)
            }
        }
    }
}
