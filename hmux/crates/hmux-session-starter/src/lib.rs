//! The program behind Dure's sessions on macOS (#4060).
//!
//! macOS gives a session the permissions of the program it holds responsible
//! for it. For a session that the app starts, that is the app, and only until
//! the app ends. This program is responsible instead: launchd runs it, one for
//! each session, it has the app's identifier, and it stays as long as the
//! session's Host. Its signed file is the same in every release, because macOS
//! asks the person again for each new build of it.
//!
//! So it does one thing. It asks the Mach service it is told what to start,
//! checks who answers ([`caller`]), starts that and waits. Its argument, its
//! environment and files decide nothing else.
#![cfg(unix)]

#[cfg(target_os = "macos")]
pub mod app_loader;
#[cfg(target_os = "macos")]
pub mod caller;
#[cfg(target_os = "macos")]
pub mod client;
#[cfg(target_os = "macos")]
pub mod desk;
pub mod order;
#[cfg(target_os = "macos")]
mod program;

#[cfg(target_os = "macos")]
pub use caller::is_released_starter_self;
#[cfg(target_os = "macos")]
pub use program::{drop_inherited_files, serve};
