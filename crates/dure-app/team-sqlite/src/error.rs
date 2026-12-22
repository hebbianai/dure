//! Why the store could not answer. What the rules refuse is not here: that
//! is an answer.

use std::fmt;

use dure_team::id::OrgId;
use rusqlite::ErrorCode;

/// Whatever it says, nothing of the request was stored.
#[derive(Debug)]
pub enum StoreError {
    /// There is no organization in the directory.
    Missing,
    /// There already is one, and a new one never replaces it.
    Exists,
    /// Another process, or another handle of this one, has it open.
    InUse,
    /// The file is not one this store made.
    NotATeamStore,
    /// The file is another organization's.
    WrongOrganization {
        found: OrgId,
    },
    /// A newer build wrote the file in a form this one does not know.
    TooNew {
        found: i64,
        known: i64,
    },
    /// The store was asked to keep, or to look through, something it has
    /// no tables for.
    NotKept(&'static str),
    /// Something of another organization, or of none, was to be written.
    Foreign(&'static str),
    /// A change names a record that is not there, or does not follow what
    /// is.
    Conflict(&'static str),
    /// A stored value is not one this store would have written.
    Corrupt {
        what: &'static str,
        why: String,
    },
    /// The store was closed before it came to the request.
    Closed,
    /// The request itself failed, by a fault in the rules or this store.
    /// Others are still served.
    Failed,
    Sqlite(rusqlite::Error),
    Io(std::io::Error),
}

impl StoreError {
    pub(crate) fn corrupt(what: &'static str, why: impl fmt::Display) -> Self {
        Self::Corrupt {
            what,
            why: why.to_string(),
        }
    }

    /// The kind of failure, in a word that holds nothing of what is stored.
    pub fn code(&self) -> &'static str {
        match self {
            Self::Missing => "missing",
            Self::Exists => "exists",
            Self::InUse => "in_use",
            Self::NotATeamStore => "not_a_team_store",
            Self::WrongOrganization { .. } => "wrong_organization",
            Self::TooNew { .. } => "too_new",
            Self::NotKept(_) => "not_kept",
            Self::Foreign(_) => "foreign",
            Self::Conflict(_) => "conflict",
            Self::Corrupt { .. } => "corrupt",
            Self::Closed => "closed",
            Self::Failed => "failed",
            Self::Sqlite(error) => match error.sqlite_error_code() {
                Some(ErrorCode::DiskFull) => "sqlite_disk_full",
                Some(ErrorCode::SystemIoFailure) => "sqlite_io",
                Some(ErrorCode::DatabaseCorrupt) => "sqlite_corrupt",
                Some(ErrorCode::ReadOnly) => "sqlite_read_only",
                Some(ErrorCode::CannotOpen) => "sqlite_cannot_open",
                _ => "sqlite",
            },
            Self::Io(_) => "io",
        }
    }
}

impl fmt::Display for StoreError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Missing => write!(formatter, "no organization is stored here"),
            Self::Exists => write!(formatter, "an organization is already stored here"),
            Self::InUse => write!(formatter, "the organization is open elsewhere"),
            Self::NotATeamStore => write!(formatter, "the file is not a team store"),
            Self::WrongOrganization { found } => {
                write!(formatter, "the file belongs to organization {found}")
            }
            Self::TooNew { found, known } => write!(
                formatter,
                "the file has schema {found}, and this build knows up to {known}"
            ),
            Self::NotKept(what) => write!(formatter, "this store keeps no {what}"),
            Self::Foreign(what) => write!(formatter, "a {what} of another scope"),
            Self::Conflict(what) => {
                write!(formatter, "the change does not fit what is stored: {what}")
            }
            Self::Corrupt { what, why } => write!(formatter, "stored {what} is invalid: {why}"),
            Self::Closed => write!(formatter, "the store is closed"),
            Self::Failed => write!(formatter, "the request failed"),
            Self::Sqlite(error) => write!(formatter, "sqlite: {error}"),
            Self::Io(error) => write!(formatter, "io: {error}"),
        }
    }
}

impl std::error::Error for StoreError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Sqlite(error) => Some(error),
            Self::Io(error) => Some(error),
            _ => None,
        }
    }
}

impl From<rusqlite::Error> for StoreError {
    fn from(error: rusqlite::Error) -> Self {
        match error.sqlite_error_code() {
            Some(ErrorCode::DatabaseBusy | ErrorCode::DatabaseLocked) => Self::InUse,
            Some(ErrorCode::NotADatabase) => Self::NotATeamStore,
            _ => Self::Sqlite(error),
        }
    }
}

impl From<std::io::Error> for StoreError {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error)
    }
}
