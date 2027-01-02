//! The desktop app beside the phone hub its backend hosts (`dure_phone_hub`):
//! the Tauri commands the windows drive it with, the round trips the screen
//! answers, and what the hub reaches on this desktop. The app answers the hub
//! as its screen (`screen_answers`); it hosts no hub of its own (#1246).

mod autostart;
mod backend_hub;
#[cfg(test)]
mod handshake_tests;
mod held_watches;
pub(crate) use backend_hub::{ask, BackendHubError};
/// The backend's phone hub and the team space's hosting over it, as the
/// team space's end-to-end test reaches them over a transport of its own.
#[cfg(all(test, unix))]
pub(crate) use backend_hub::{BackendHosting, BackendHub, PhoneHubRequests};
pub(crate) use host_hub::HostHubFailure;
pub mod commands;
pub mod desktop_host;
pub mod host;
mod host_account;
pub mod host_commands;
mod host_hub;
mod host_key;
pub mod host_state;
mod kept;
pub mod kept_values;
mod linked;
mod open_codes;
pub mod personal;
pub(crate) mod phone_answers;
pub(crate) mod phone_servers;
mod phones;
pub(crate) mod removed_keys;
mod removed_phones;
mod screen;
mod screen_answers;
pub(crate) mod server_ids;
mod server_messages;
mod server_workspace;
pub mod team_commands;
pub mod team_switch;
pub(crate) mod work_video;
