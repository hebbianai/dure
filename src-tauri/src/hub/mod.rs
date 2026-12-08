//! The desktop app as the phone hub's host (`dure_phone_hub`): the Tauri
//! commands the screen drives it with, the round trips the screen answers,
//! and what the hub reaches on this desktop.

mod autostart;
mod backend_hub;
pub mod commands;
pub mod desktop_host;
pub mod host;
pub mod host_state;
#[cfg_attr(
    not(test),
    expect(dead_code, reason = "the app attaches as the screen in #1246 S2b PR 6")
)]
mod linked;
mod phones;
mod screen;
#[cfg(test)]
mod session_file_tests;
