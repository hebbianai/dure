//! The hub phones connect to, through the relay.
//!
//! Phones don't reach this computer over SSH, so the product asks for no
//! system switch (Remote Login). The hub carries instead the two things sshd
//! gave for free: the machine's identity and the devices' authentication. Both
//! are in [`identity`].
//!
//! HTTP 를 쓰지 않는다. 터미널은 스트림이고, 우리에게는 이미 어떤 바이트
//! 스트림 위에서든 도는 프레임 프로토콜이 있다(전송 계층 attestation 작업의
//! 결과다). TLS 소켓 위에 그 프레임을 그대로 얹는 것이 HTTP 나 WebSocket 을
//! 하나 더 배우는 것보다 단순하고, 폰 쪽 파서도 이미 있다.
//!
//! This crate is the hub itself: its identity, the paired devices, the relay
//! link and the answer to each request. The process that hosts it gives it
//! what it reaches on that machine ([`host`]): this box's sessions, where its
//! agents' transcripts are, the remote boxes, the screen and the push service.
//! The backend hosts it (`phone_hub` in `dure-control-plane`).

// What goes wrong is reported (`trouble`): the backend's error output is discarded.
#![cfg_attr(not(test), deny(clippy::print_stderr))]
// A test writes a row with every field it can have in one `json!`.
#![cfg_attr(test, recursion_limit = "256")]

pub mod agent_chat;
mod agent_chat_context;
mod agent_chat_delivery;
mod agent_chat_files;
mod agent_chat_request;
pub mod agent_context;
pub mod agent_follow_pr;
pub mod agent_mute;
pub mod agent_read;
pub mod agent_remove;
pub mod agent_setting;
pub mod agent_unfinished;
pub mod alerts;
mod allow;
// Only the app runs this, and it keeps no such log.
#[allow(clippy::print_stderr)]
pub mod app_host;
mod attach;
mod attached_pictures;
pub mod attention;
pub mod box_access;
pub mod catalog;
mod catalog_history;
pub mod conversation;
pub mod conversation_watch;
pub mod devices;
mod dispatch;
pub mod fault_choice;
pub mod file_diff;
// The control plane's tests write their fixtures the same way.
#[cfg(all(test, unix))]
#[path = "../../control-plane/src/fixture_executable.rs"]
mod fixture_executable;
pub mod folder_browser;
pub mod folder_questions;
pub mod git_status;
pub mod host;
pub mod identity;
pub mod layout;
pub mod listener;
mod may_answer;
pub mod notice;
#[cfg(unix)]
pub mod open_files;
#[cfg(windows)]
#[path = "open_files_windows.rs"]
pub mod open_files;
pub mod own_boxes;
pub mod pairing;
pub mod pairing_codes;
pub mod permission;
pub mod personal;
pub mod phone_activity;
mod places;
mod prompt_images;
pub mod provider_move;
pub mod push;
pub mod questions;
mod record_images;
pub mod relay_dial;
pub mod remote_rows;
pub mod roundtrip;
pub mod row_state;
pub mod screen_link;
pub mod seats;
pub mod secret;
pub mod server;
pub mod session_account;
pub mod session_file;
pub mod session_resume;
mod session_route;
mod shown_text;
pub mod signed_answers;
pub mod ssh_key_asks;
pub mod start_agent;
pub mod team_gate;
pub mod terminal_width;
#[cfg(test)]
mod test_hub;
#[cfg(any(test, feature = "test-support"))]
pub mod test_phone;
#[cfg(test)]
mod test_relay;
pub mod trouble;
pub mod untold;
pub mod watched_rows;

pub mod agent_spawn;
