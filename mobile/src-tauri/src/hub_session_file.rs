//! Pasted bytes use the paired Hub transport; terminal input, the path the
//! computer answers included, still uses the original controller attachment
//! and its Host input fence.
//!
//! Where the computer saves a paste itself (the catalog entry's
//! `paste_images`, #1779), the paste names the session at the terminal this
//! phone is attached to and sends the picture as a prompt's picture is sent
//! (`StageSessionFileV2`), checked here as the computer will check it.
//! Elsewhere it stages the file by the session's id (`StageSessionFileV1`).
use crate::hub_client::{self, HubClientError};
use base64::Engine as _;
use dure_hub_protocol::{
    frame,
    hello::HubRequest,
    prompt_image::{self, PromptImageHeader, PromptImageType, MAX_PROMPT_IMAGE_BYTES},
    session_file::{self, SessionFile, SessionFileRefusal, SessionFileResult},
};
use serde::Deserialize;
use std::io::{Read, Write};

/// The session a paste names, at the terminal this phone is attached to:
/// given where the catalog entry carries `paste_images`.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PasteAt {
    box_id: String,
    workspace_id: String,
    /// The attachment's `terminal_epoch`.
    terminal_epoch: String,
}

/// What follows the greeting.
#[derive(Debug, PartialEq, Eq)]
enum Staged {
    File(SessionFile),
    Picture(Vec<u8>),
}

/// The longest base64 a picture within [`MAX_PROMPT_IMAGE_BYTES`] takes.
const MAX_PICTURE_BASE64_BYTES: usize = (MAX_PROMPT_IMAGE_BYTES as usize).div_ceil(3) * 4;

/// The greeting and what follows it. A picture for the computer that saves
/// it is checked first as the computer will check it, its type read from its
/// bytes, so one it would refuse never leaves.
fn staging(
    session_id: String,
    file: SessionFile,
    at: Option<PasteAt>,
) -> Result<(HubRequest, Staged), String> {
    let Some(at) = at else {
        return Ok((
            HubRequest::StageSessionFileV1 { session_id },
            Staged::File(file),
        ));
    };
    if file.data_b64.len() > MAX_PICTURE_BASE64_BYTES {
        return Err(prompt_image::PromptImageError::Size {
            bytes: (file.data_b64.len() / 4 * 3) as u64,
        }
        .to_string());
    }
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(file.data_b64.as_bytes())
        .map_err(|_| "The picture's bytes could not be read".to_string())?;
    let kind = PromptImageType::sniff(&bytes)
        .ok_or_else(|| "Pictures can be PNG, JPEG, GIF or WebP".to_string())?;
    let image = PromptImageHeader {
        media_type: kind.media_type().to_string(),
        bytes: bytes.len() as u64,
    };
    prompt_image::check_bounds(std::slice::from_ref(&image))
        .and_then(|()| prompt_image::check_image(&bytes, &image, kind))
        .map_err(|error| error.to_string())?;
    Ok((
        HubRequest::StageSessionFileV2 {
            box_id: at.box_id,
            workspace_id: at.workspace_id,
            session_id,
            expected_terminal_epoch: at.terminal_epoch,
            image,
        },
        Staged::Picture(bytes),
    ))
}

fn stage_on_stream(
    stream: &mut (impl Read + Write),
    token: &str,
    request: HubRequest,
    staged: &Staged,
) -> Result<SessionFileResult, HubClientError> {
    hub_client::handshake_for(stream, token, request)?;
    match staged {
        Staged::File(file) => session_file::write_file(stream, file),
        Staged::Picture(bytes) => prompt_image::write_image(stream, bytes),
    }
    .map_err(HubClientError::Protocol)?;
    frame::read(stream, session_file::MAX_RESULT_BYTES)
        .map_err(|error| HubClientError::Protocol(error.to_string()))
}

fn refused(message: String) -> crate::CommandError {
    crate::CommandError {
        code: "session_file_refused".into(),
        message,
    }
}

#[tauri::command]
pub async fn hub_stage_session_file(
    app: tauri::AppHandle,
    id: String,
    session_id: String,
    file: SessionFile,
    at: Option<PasteAt>,
) -> Result<Vec<String>, crate::CommandError> {
    let (request, staged) = staging(session_id, file, at).map_err(refused)?;
    let entry = crate::hub_target(&app, &id)?;
    let result = tauri::async_runtime::spawn_blocking(move || {
        let relay = entry
            .relay_endpoint
            .as_deref()
            .zip(entry.server_id.as_deref());
        let mut stream = hub_client::dial_tls(&entry.endpoint, relay, &entry.fingerprint)?;
        stage_on_stream(&mut stream, &entry.token, request, &staged)
    })
    .await
    .map_err(|error| crate::CommandError {
        code: "hub_join".into(),
        message: error.to_string(),
    })?
    .map_err(|error| crate::CommandError {
        code: error.code().into(),
        message: error.to_string(),
    })?;
    answer(result)
}

/// The path to type, or why not: a refusal the computer names by code is
/// told apart, so the screen can say it plainly.
fn answer(result: SessionFileResult) -> Result<Vec<String>, crate::CommandError> {
    match result {
        SessionFileResult::Saved { path } => Ok(vec![path]),
        SessionFileResult::Refused {
            detail,
            code: Some(SessionFileRefusal::RateLimited),
        } => Err(crate::CommandError {
            code: "session_file_rate_limited".into(),
            message: detail,
        }),
        SessionFileResult::Refused { detail, .. } => Err(refused(detail)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dure_hub_protocol::prompt_image::test_pictures::{jpeg, png};

    fn file(bytes: &[u8]) -> SessionFile {
        SessionFile {
            file_name: "pasted-image.png".into(),
            data_b64: base64::engine::general_purpose::STANDARD.encode(bytes),
        }
    }

    fn at() -> PasteAt {
        PasteAt {
            box_id: "this-laptop".into(),
            workspace_id: "workspace-1".into(),
            terminal_epoch: "terminal-2".into(),
        }
    }

    /// A computer that saves pastes is told the session at this terminal,
    /// and the picture's type comes from its bytes, never from its name.
    #[test]
    fn a_paste_for_a_computer_that_saves_it_names_the_terminal_and_the_type() {
        let picture = jpeg(640, 480);
        let (request, staged) = staging("session-1".into(), file(&picture), Some(at())).unwrap();
        assert_eq!(
            request,
            HubRequest::StageSessionFileV2 {
                box_id: "this-laptop".into(),
                workspace_id: "workspace-1".into(),
                session_id: "session-1".into(),
                expected_terminal_epoch: "terminal-2".into(),
                image: PromptImageHeader {
                    media_type: "image/jpeg".into(),
                    bytes: picture.len() as u64,
                },
            }
        );
        assert_eq!(staged, Staged::Picture(picture));
    }

    /// Elsewhere the file goes by the session's id, as before.
    #[test]
    fn a_paste_for_any_other_computer_stages_the_file() {
        let pasted = file(&png(64, 64));
        let (request, staged) = staging("session-1".into(), pasted.clone(), None).unwrap();
        assert_eq!(
            request,
            HubRequest::StageSessionFileV1 {
                session_id: "session-1".into()
            }
        );
        assert_eq!(staged, Staged::File(pasted));
    }

    /// What the computer would refuse never leaves the phone, and says why.
    #[test]
    fn a_picture_the_computer_would_refuse_is_refused_here() {
        let not_a_picture = staging("s".into(), file(b"%PDF-1.7"), Some(at())).unwrap_err();
        assert!(not_a_picture.contains("PNG, JPEG, GIF or WebP"));

        let huge = staging("s".into(), file(&png(8000, 6000)), Some(at())).unwrap_err();
        assert!(huge.contains("megapixels"), "{huge}");

        let long = SessionFile {
            file_name: "pasted-image.png".into(),
            data_b64: "A".repeat(MAX_PICTURE_BASE64_BYTES + 4),
        };
        let long = staging("s".into(), long, Some(at())).unwrap_err();
        assert!(long.contains("10 MB"), "{long}");
    }

    /// A computer's refusal by code keeps its code; any other keeps its words.
    #[test]
    fn a_refusal_by_code_is_told_apart() {
        let limited = answer(SessionFileResult::refused_with(
            SessionFileRefusal::RateLimited,
            "Try again in a minute",
        ))
        .unwrap_err();
        assert_eq!(limited.code, "session_file_rate_limited");
        assert_eq!(limited.message, "Try again in a minute");
        let other = answer(SessionFileResult::refused("No such session")).unwrap_err();
        assert_eq!(other.code, "session_file_refused");
        assert_eq!(other.message, "No such session");
    }

    /// The computer's side of one connection: what it answers, and what the
    /// phone wrote.
    struct Computer {
        answer: std::io::Cursor<Vec<u8>>,
        written: Vec<u8>,
    }

    impl Read for Computer {
        fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
            self.answer.read(buffer)
        }
    }

    impl Write for Computer {
        fn write(&mut self, buffer: &[u8]) -> std::io::Result<usize> {
            self.written.extend_from_slice(buffer);
            Ok(buffer.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    /// The whole exchange: the greeting, the picture after it, and the
    /// computer's answer.
    #[test]
    fn a_staged_picture_follows_the_greeting() {
        let picture = png(320, 200);
        let (request, staged) = staging("session-1".into(), file(&picture), Some(at())).unwrap();
        let mut answer = dure_hub_protocol::hello::encode_ack("device-1", "phone").unwrap();
        answer.extend(
            frame::encode(
                &SessionFileResult::Saved {
                    path: "/tmp/agent-ide-drop-1/0-pasted-image.png".into(),
                },
                session_file::MAX_RESULT_BYTES,
            )
            .unwrap(),
        );
        let mut stream = Computer {
            answer: std::io::Cursor::new(answer),
            written: Vec::new(),
        };
        let result = stage_on_stream(&mut stream, "token-1", request.clone(), &staged).unwrap();
        assert_eq!(
            result,
            SessionFileResult::Saved {
                path: "/tmp/agent-ide-drop-1/0-pasted-image.png".into()
            }
        );
        let mut written = stream.written.as_slice();
        let hello = dure_hub_protocol::hello::read_hello(&mut written).unwrap();
        assert_eq!(hello.request, request);
        assert_eq!(
            prompt_image::read_image(
                &mut written,
                &PromptImageHeader {
                    media_type: "image/png".into(),
                    bytes: picture.len() as u64,
                },
                PromptImageType::Png,
            )
            .unwrap(),
            picture
        );
        assert!(written.is_empty());
    }
}
