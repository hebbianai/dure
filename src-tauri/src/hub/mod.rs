//! The desktop app as the phone hub's host (`dure_phone_hub`): the Tauri
//! commands the screen drives it with, the round trips the screen answers,
//! and what the hub reaches on this desktop. While the backend hosts the hub,
//! the app answers it as its screen (`screen_answers`).

mod autostart;
mod backend_hub;
/// The backend's phone hub as the team space's end-to-end test reaches it.
/// The team space's own hosting takes the same names once it is wired.
#[cfg(test)]
pub(crate) use backend_hub::{BackendHub, BackendHubError, PhoneHubRequests};
pub mod commands;
pub mod desktop_host;
pub mod host;
pub mod host_state;
mod linked;
mod phones;
mod screen;
mod screen_answers;
pub mod team_commands;
#[cfg(test)]
mod session_file_tests;
