//! The desktop app as the phone hub's host (`dure_phone_hub`): the Tauri
//! commands the screen drives it with, the round trips the screen answers,
//! and what the hub reaches on this desktop.

mod autostart;
pub mod commands;
pub mod desktop_host;
mod screen;
#[cfg(test)]
mod session_file_tests;
