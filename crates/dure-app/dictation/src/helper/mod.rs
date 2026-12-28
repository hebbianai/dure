//! macOS only: the microphone behind a small app with an identity of its own.

/// The code requirement of one released program: Developer ID, this team, this
/// identifier. Dure and its helper ask it of each other.
#[cfg(target_os = "macos")]
macro_rules! released {
    ($identifier:literal) => {
        concat!(
            "identifier \"",
            $identifier,
            "\" and anchor apple generic",
            " and certificate 1[field.1.2.840.113635.100.6.2.6]",
            " and certificate leaf[field.1.2.840.113635.100.6.1.13]",
            " and certificate leaf[subject.OU] = \"8L5WFHS4F9\"",
        )
    };
}

#[cfg(all(target_os = "macos", feature = "helper-program"))]
mod caller;
pub mod copy;
#[cfg(target_os = "macos")]
mod handover;
#[cfg(target_os = "macos")]
mod launch;
#[cfg(all(target_os = "macos", feature = "helper-program"))]
pub mod program;
pub mod recording;
pub mod wire;

#[cfg(target_os = "macos")]
pub use launch::{HELPER_BUNDLE_ID, HelperMicrophone};
