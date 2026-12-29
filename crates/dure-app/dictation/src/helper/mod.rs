//! macOS only: the microphone behind a small app with an identity of its own.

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
