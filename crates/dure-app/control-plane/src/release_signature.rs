//! The code signature of a Dure release of this backend, on macOS: what a
//! keychain item's access list names (#1799), and what the backend that
//! replaces this one asks of it before it takes what this one carries over
//! (#2843).

/// A release of the backend: Developer ID, this team, this program.
pub(crate) const RELEASE: &str = concat!(
    "identifier \"dure-control-plane\" and anchor apple generic",
    " and certificate 1[field.1.2.840.113635.100.6.2.6]",
    " and certificate leaf[field.1.2.840.113635.100.6.1.13]",
    " and certificate leaf[subject.OU] = \"8L5WFHS4F9\"",
);
