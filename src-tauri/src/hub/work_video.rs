//! A Work player reads only the attachment of the selected message. Each
//! range goes through the same personal workspace request as Open, including
//! its window, person and server checks. No path or whole-file buffer.

use base64::engine::general_purpose::STANDARD;
use base64::Engine as _;
use dure_team::file::{Attachment, MAX_PART_BYTES};
use dure_team::foreign::is_file;
use dure_team::id::ResourceId;
use serde::Deserialize;
use serde_json::json;
use std::sync::{Arc, Mutex};
use tauri::http::{Request, Response, StatusCode};
use tauri::{AppHandle, Manager, Webview};

use super::personal::{hub_personal, PersonalOperation};
use super::server_workspace::{Backend, FilePart};
use crate::presented_media::{empty, serve_ranges, tokens_match};
use crate::team::commands::{caller, TeamError};

#[derive(Deserialize)]
pub(crate) struct Video {
    backend: Backend,
    conversation: ResourceId,
    seq: u64,
    file: Attachment,
}

impl Video {
    async fn read(&self, window: &Webview, offset: u64, length: u64) -> Option<Vec<u8>> {
        let body = json!({
            "conversation": self.conversation, "seq": self.seq, "attachment": self.file.id,
            "offset": offset, "limit": length,
        });
        let answer = hub_personal(
            window.app_handle().clone(),
            window.clone(),
            self.backend.clone(),
            PersonalOperation::File,
            body,
        )
        .await
        .ok()?;
        let part: FilePart = serde_json::from_value(answer).ok()?;
        self.checked(part, offset, length)
    }

    fn checked(&self, part: FilePart, offset: u64, length: u64) -> Option<Vec<u8>> {
        let end = offset.checked_add(length)?;
        if part.file != self.file
            || end > self.file.bytes
            || part.more != (end < self.file.bytes)
            || length > MAX_PART_BYTES as u64
            || part.data.len() > MAX_PART_BYTES * 2
        {
            return None;
        }
        let bytes = STANDARD.decode(part.data).ok()?;
        (bytes.len() as u64 == length).then_some(bytes)
    }
}

struct Grant {
    label: String,
    token: String,
    video: Video,
}

#[derive(Default)]
pub(crate) struct WorkVideos(Mutex<Vec<Arc<Grant>>>);

impl WorkVideos {
    fn offer(&self, label: String, video: Video) -> Result<Arc<Grant>, TeamError> {
        let token = crate::random_token::gen_token().map_err(|_| TeamError::host_error())?;
        let mut grants = self.0.lock().unwrap_or_else(|e| e.into_inner());
        // Multiple columns can each have a player. Never evict another column's grant.
        if grants.iter().filter(|g| g.label == label).count() >= 16 {
            return Err(TeamError::not_allowed());
        }
        let grant = Arc::new(Grant {
            label,
            token,
            video,
        });
        grants.push(grant.clone());
        Ok(grant)
    }

    fn get(&self, label: &str, token: &str) -> Option<Arc<Grant>> {
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .find(|g| g.label == label && tokens_match(&g.token, token))
            .cloned()
    }

    pub(crate) fn revoke(&self, label: &str, token: Option<&str>) {
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|g| g.label != label || token.is_some_and(|t| !tokens_match(&g.token, t)));
    }
}

#[tauri::command]
pub(crate) async fn open_work_video(
    webview: Webview,
    state: tauri::State<'_, WorkVideos>,
    video: Video,
) -> Result<String, TeamError> {
    let label = caller(&webview)?;
    if !is_file(&video.file) || video.file.bytes < 16 || video.seq == 0 {
        return Err(TeamError::not_allowed());
    }
    // Register before the read so closing or reloading the window also cancels an opening.
    let grant = state.offer(label, video)?;
    if let Some(head) = grant.video.read(&webview, 0, 16).await {
        if mp4_header(&head, grant.video.file.bytes)
            && state.get(&grant.label, &grant.token).is_some()
        {
            return Ok(grant.token.clone());
        }
    }
    state.revoke(&grant.label, Some(&grant.token));
    Err(TeamError::host_error())
}

// The host labels existing MP4 uploads as binary. Check the file type box,
// then let the native player decide whether it supports the codecs.
fn mp4_header(head: &[u8], size: u64) -> bool {
    let Some(bytes) = head.first_chunk::<16>() else {
        return false;
    };
    let len = u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) as u64;
    (16..=size).contains(&len) && &bytes[4..8] == b"ftyp"
}

#[tauri::command]
pub(crate) fn close_work_video(
    webview: Webview,
    state: tauri::State<'_, WorkVideos>,
    token: String,
) -> Result<(), TeamError> {
    state.revoke(&caller(&webview)?, Some(&token));
    Ok(())
}

/// Called on the media route's blocking worker. A seek is one bounded read.
pub(crate) fn respond(
    app: &AppHandle,
    label: &str,
    request: &Request<Vec<u8>>,
) -> Response<Vec<u8>> {
    let state = app.state::<WorkVideos>();
    let token = request.uri().path().trim_start_matches('/');
    let Some(grant) = state.get(label, token) else {
        return empty(StatusCode::NOT_FOUND);
    };
    let Some(window) = app.get_webview_window(label) else {
        return empty(StatusCode::NOT_FOUND);
    };
    let limit = MAX_PART_BYTES as u64;
    let response = serve_ranges(
        request,
        grant.video.file.bytes,
        "video/mp4",
        limit,
        limit,
        |start, length| {
            tauri::async_runtime::block_on(grant.video.read(window.as_ref(), start, length))
        },
    );
    if state.get(label, token).is_some() {
        response
    } else {
        empty(StatusCode::NOT_FOUND)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn clip() -> Video {
        serde_json::from_value(json!({
            "backend":{"profile":"local"}, "conversation":"cnv-1", "seq":2,
            "file":{"id":"att-1","name":"clip.mp4","mediaType":"application/octet-stream",
                "bytes": 1_700_000,"sha256":"ab".repeat(32)}
        }))
        .unwrap()
    }

    #[test]
    fn an_attachment_is_per_window_and_per_player_and_ends_on_reload() {
        let state = WorkVideos::default();
        let one = state.offer("main".into(), clip()).unwrap();
        let two = state.offer("main".into(), clip()).unwrap();
        assert!(state.get("win-presentation", &one.token).is_none());
        state.revoke("win-2", Some(&one.token));
        assert!(state.get("main", &one.token).is_some());
        state.revoke("main", Some(&one.token));
        assert!(state.get("main", &one.token).is_none());
        assert!(state.get("main", &two.token).is_some());
        state.revoke("main", None);
        assert!(state.get("main", &two.token).is_none());
    }

    #[test]
    fn only_the_same_attachment_and_an_exact_part_reach_the_player() {
        let video = clip();
        let part = || FilePart {
            file: video.file.clone(),
            data: STANDARD.encode(b"\0\0\0\x18ftypisom\0\0\0\0"),
            more: true,
        };
        let head = video.checked(part(), 0, 16).unwrap();
        assert!(mp4_header(&head, video.file.bytes));
        assert!(!mp4_header(b"<html>not a video</html>", video.file.bytes));
        assert!(!mp4_header(&head, 18));
        let mut wrong = part();
        wrong.file.sha256 = "cd".repeat(32);
        assert!(video.checked(wrong, 0, 16).is_none());
        assert!(video.checked(part(), 0, 17).is_none());
        assert!(video.checked(part(), video.file.bytes - 16, 16).is_none());
        assert!(video.checked(part(), u64::MAX, 16).is_none());
    }

    #[test]
    fn a_seek_reads_one_part_and_a_large_whole_file_is_never_loaded() {
        let size = clip().file.bytes;
        let limit = MAX_PART_BYTES as u64;
        let seek = Request::get("/token")
            .header("range", "bytes=4096-")
            .body(vec![])
            .unwrap();
        let response = serve_ranges(&seek, size, "video/mp4", limit, limit, |offset, len| {
            assert_eq!((offset, len), (4096, limit));
            Some(vec![1; len as usize])
        });
        assert_eq!(response.status(), StatusCode::PARTIAL_CONTENT);
        assert_eq!(
            response.headers()["content-range"],
            "bytes 4096-135167/1700000"
        );
        let head = Request::head("/token").body(vec![]).unwrap();
        let metadata = serve_ranges(&head, size, "video/mp4", limit, limit, |_, _| panic!());
        assert_eq!(metadata.status(), StatusCode::OK);
        assert_eq!(metadata.headers()["content-length"], "1700000");
        assert_eq!(metadata.headers()["accept-ranges"], "bytes");
        assert!(metadata.body().is_empty());
        let whole = Request::get("/token").body(vec![]).unwrap();
        assert_eq!(
            serve_ranges(&whole, size, "video/mp4", limit, limit, |_, _| panic!()).status(),
            StatusCode::PAYLOAD_TOO_LARGE
        );
    }
}
