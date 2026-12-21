//! 폰이 붙는 허브. 이 앱이 서버다.
//!
//! SSH 가 아니라 앱이 리스너를 띄우는 이유는 제품이 시스템 스위치(원격 로그인)를
//! 켜라고 요구하지 않기 위해서다. 대신 sshd 가 공짜로 주던 두 가지를 우리가
//! 진다 — 기계의 신원과 기기의 인증. 둘 다 [`identity`] 에 있다.
//!
//! HTTP 를 쓰지 않는다. 터미널은 스트림이고, 우리에게는 이미 어떤 바이트
//! 스트림 위에서든 도는 프레임 프로토콜이 있다(전송 계층 attestation 작업의
//! 결과다). TLS 소켓 위에 그 프레임을 그대로 얹는 것이 HTTP 나 WebSocket 을
//! 하나 더 배우는 것보다 단순하고, 폰 쪽 파서도 이미 있다.
//!
//! This crate is the hub itself: its identity, the paired devices, the
//! listener, the relay link and the answer to each request. The process that
//! hosts it gives it what it reaches on that machine ([`host`]): this box's
//! sessions, where its agents' transcripts are, the remote boxes, the screen
//! and the push service. The desktop app gives them in `src-tauri/src/hub`.

pub mod agent_chat;
mod agent_chat_delivery;
mod agent_chat_files;
mod agent_chat_request;
pub mod agent_mute;
pub mod agent_read;
pub mod agent_setting;
pub mod alerts;
mod allow;
pub mod app_host;
mod attach;
mod attached_pictures;
pub mod attention;
pub mod box_access;
pub mod catalog;
pub mod conversation;
pub mod conversation_watch;
pub mod devices;
mod dispatch;
pub mod file_diff;
pub mod folder_browser;
pub mod git_status;
pub mod host;
pub mod identity;
pub mod layout;
pub mod listener;
pub mod notice;
pub mod open_files;
pub mod own_boxes;
pub mod pairing;
pub mod pairing_codes;
pub mod permission;
pub mod personal;
mod places;
mod prompt_images;
pub mod push;
mod record_images;
pub mod relay_dial;
pub mod remote_rows;
pub mod roundtrip;
pub mod row_state;
pub mod screen_link;
pub mod seats;
pub mod server;
pub mod session_account;
pub mod session_file;
mod session_route;
mod shown_text;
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
pub mod untold;
pub mod watched_rows;

pub mod agent_spawn;
