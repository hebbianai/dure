//! What a native provider's hook events say about its agent, read once for
//! every reporter.
//!
//! The desktop reads the hooks of local sessions and the Hmux runtime's
//! state-report broker reads those of remote ones, with these same rules, so
//! a session reports the same state wherever its provider runs.

pub mod claude;
mod claude_config;
pub mod claude_continuation;
pub mod conpty;
pub mod first_run_prompt;
pub mod native_approval;
pub mod native_question;
pub mod program_status;
pub mod start;
