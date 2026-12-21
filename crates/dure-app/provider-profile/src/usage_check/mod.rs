//! The account usage check: what it reads for each account and keeps in the
//! Dure home, shared by the desktop app and a backend that holds logins of
//! its own (#3202).

pub mod claude;
mod snapshot;
mod stored_login;

pub use snapshot::{
    AccountUsageSnapshot, ClaudeExtraUsage, ClaudeUsageReading, ClaudeUsageWindow,
    ClaudeUsageWindowKind, LoginRenewal, LoginRenewalOutcome,
};
pub use stored_login::{
    MAX_CREDENTIAL_BYTES, StoredLoginStamp, StoredLoginUnreadable, claude_login_present,
    credential_file_stamp, read_credential_file,
};
