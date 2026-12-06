//! The desktop's side of following provider transcripts
//! (`dure_agent_transcripts::follow`, the process's one registry): a window's
//! conversation view is told through its IPC channel, and a window's page
//! ends its follows when it reloads or the window closes.

use dure_agent_transcripts::follow::{end_page, FollowMessage, FollowSink};

/// A conversation view's channel: delivery fails once its window stops
/// listening.
pub struct WindowChannel(pub tauri::ipc::Channel<FollowMessage>);

impl FollowSink for WindowChannel {
    fn deliver(&self, message: FollowMessage) -> bool {
        self.0.send(message).is_ok()
    }
}

pub(crate) fn configure_window_lifecycle(
    builder: tauri::Builder<tauri::Wry>,
) -> tauri::Builder<tauri::Wry> {
    builder
        .plugin(
            tauri::plugin::Builder::<tauri::Wry>::new("dure-transcript-follows")
                .on_page_load(|webview, payload| {
                    if payload.event() == tauri::webview::PageLoadEvent::Started {
                        end_page(webview.label(), true);
                    }
                })
                .build(),
        )
        .on_window_event(|window, event| {
            if matches!(event, tauri::WindowEvent::Destroyed) {
                end_page(window.label(), false);
            }
        })
}
