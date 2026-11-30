//! What `git` says about a working tree, in the shapes both of its readers
//! share.
//!
//! Two readers answer the phone's source-control screens: the desktop
//! (`src-tauri/src/diff.rs`) for its own worktrees, and `hmux mobile-gateway`
//! (`hmux/crates/hmux-cli/src/source_control.rs`) on a server. Each keeps its
//! own orchestration — the desktop's private index and review targets, the
//! gateway's per-tab budget. What they must agree on lives here once: the argv
//! they ask git with, how git's answer is parsed, the guard on a revision a
//! caller supplies, and the limits on what travels. One screen must not render
//! differently depending on which side answered.
//!
//! This crate never runs a program. It names the argv and reads the output;
//! spawning git, and bounding it, stays with each caller.

mod commits;
mod numstat;
mod revision;

pub use commits::{Commit, CommitLog, MAX_COMMITS, log_arguments, parse_log};
pub use numstat::{FileChange, parse_raw_numstat};
pub use revision::is_argv_safe_sha;
