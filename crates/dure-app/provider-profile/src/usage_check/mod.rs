//! The account usage check: when it reads each account, what it reads and
//! what it keeps in the Dure home, shared by the desktop app and a backend
//! that holds logins of its own (#3202).

pub mod antigravity_reader;
pub mod claude;
pub mod claude_reader;
pub mod codex_reader;
pub mod collector;
pub mod grok_reader;
pub mod launch;
mod pace;
mod snapshot;
mod stored_login;

pub use pace::UsageComparison;
pub use snapshot::{
    AccountUsageSnapshot, AntigravityUsageBucket, AntigravityUsageReading, ClaudeExtraUsage,
    ClaudeUsageReading, ClaudeUsageWindow, ClaudeUsageWindowKind, CodexCredits,
    CodexRateLimitUsage, CodexUsageReading, GrokUsageReading, LoginRenewal, LoginRenewalOutcome,
    SignedOutObservation, SnapshotSignedOut,
};
pub use stored_login::{
    MAX_CREDENTIAL_BYTES, StoredLoginStamp, StoredLoginUnreadable, claude_login_present,
    credential_file_stamp, read_credential_file, sign_in_renews_itself,
};
