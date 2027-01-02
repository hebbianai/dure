//! What `git` and the code host say about a working tree, in the shapes both
//! of its readers share.
//!
//! Two readers answer the phone's source-control screens: the desktop
//! (`src-tauri/src/diff.rs`) for its own worktrees, and `hmux mobile-gateway`
//! (`hmux/crates/hmux-cli/src/source_control.rs`) on a server. Each keeps its
//! own orchestration — the desktop's private index and review targets, the
//! gateway's per-tab budget and untracked walk. What they must agree on lives
//! here once: how git is run ([`GitReader`]: hardened, bounded, owned), the
//! argv they ask it with, how its answer is parsed, the guard on a revision a
//! caller supplies, and the limits on what travels. The same goes for asking
//! the code host through `gh` ([`forge`]). One screen must not render
//! differently, or be safer, depending on which side answered.
//!
//! Each caller chooses its own [`Budget`]; how a [`ReadFailure`] reaches a
//! person (a closed set of reasons on the phone, git's own words on the
//! desktop) stays with the caller too.

pub mod addresses;
mod commits;
// The control plane's tests write their fixtures the same way.
#[cfg(all(test, unix))]
#[path = "../../control-plane/src/fixture_executable.rs"]
mod fixture_executable;
pub mod forge;
mod numstat;
pub mod push;
mod reader;
mod revision;

pub use commits::{Commit, CommitLog, MAX_COMMITS, log_arguments, parse_log};
pub use numstat::{FileChange, parse_raw_numstat};
pub use reader::{Budget, GitReader, ReadFailure};
pub use revision::is_argv_safe_sha;
