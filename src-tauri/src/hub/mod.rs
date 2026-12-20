//! The desktop app as the phone hub's host (`dure_phone_hub`): the Tauri
//! commands the screen drives it with, the round trips the screen answers,
//! and what the hub reaches on this desktop. While the backend hosts the hub,
//! the app answers it as its screen (`screen_answers`).

mod autostart;
mod backend_hub;
/// The backend's phone hub and the team space's hosting over it, as the
/// team space's end-to-end test reaches them over a transport of its own.
#[cfg(test)]
pub(crate) use backend_hub::{BackendHosting, BackendHub, BackendHubError, PhoneHubRequests};
pub mod commands;
pub mod desktop_host;
pub mod host;
mod host_account;
pub mod host_commands;
mod host_hub;
pub mod host_state;
mod kept;
mod last_phone;
mod linked;
mod open_codes;
pub mod personal;
mod phones;
mod removed_phones;
mod screen;
mod screen_answers;
mod server_messages;
mod server_workspace;
pub mod team_commands;
pub mod team_switch;
