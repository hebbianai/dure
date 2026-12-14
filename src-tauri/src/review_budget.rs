//! How long one diff review read may take and how much it may print, wherever
//! its git runs: on this computer (`diff.rs`), or on an SSH Host, where the
//! frontend runs the review's script with the `git_read` exec budget
//! (`ssh::ExecBudgetName`). One pair, so a review on a Host is as large and as
//! patient as one here.

use std::time::Duration;

/// The whole read. A bound so a stalled git cannot hold a thread forever, not a
/// cut for large repositories.
pub(crate) const REVIEW_READ_TIMEOUT: Duration = Duration::from_secs(120);

/// What a read may print. The review pane draws the whole patch at once, so a
/// larger diff is not readable there anyway.
pub(crate) const REVIEW_READ_OUTPUT_LIMIT: usize = 128 * 1024 * 1024;
