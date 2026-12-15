use super::*;
use crate::test_hub::{BOX_ID, TestHub};
use dure_hub_protocol::frame;
use dure_hub_protocol::hello::HubRequest;
use dure_hub_protocol::prompt_image::test_pictures::{jpeg, png};
use dure_hub_protocol::prompt_image::{MAX_MEDIA_TYPE_BYTES, MAX_PROMPT_IMAGE_BYTES, write_image};
use hmux_client::{ClientError, LocalSessionCatalog, SessionDescriptor};
use std::sync::Mutex;
use std::time::Duration;

/// A writer that saves nothing: it records what reached it and answers a
/// path of its own.
#[derive(Default)]
struct Recorded {
    pastes: Mutex<Vec<(PasteTarget, PromptImageType, Vec<u8>)>>,
}

impl SessionPastes for Recorded {
    fn paste(
        &self,
        target: &PasteTarget,
        kind: PromptImageType,
        bytes: &[u8],
    ) -> SessionFileResult {
        self.pastes
            .lock()
            .unwrap()
            .push((target.clone(), kind, bytes.to_vec()));
        SessionFileResult::Saved {
            path: "/private/paste/0-pasted-image.png".into(),
        }
    }
}

fn target() -> PasteTarget {
    PasteTarget {
        workspace_id: "workspace-1".into(),
        session_id: "session-1".into(),
        expected_terminal_epoch: "terminal-1".into(),
    }
}

fn header(media_type: &str, bytes: &[u8]) -> PromptImageHeader {
    PromptImageHeader {
        media_type: media_type.into(),
        bytes: bytes.len() as u64,
    }
}

fn framed(picture: &[u8]) -> Vec<u8> {
    let mut stream = Vec::new();
    write_image(&mut stream, picture).unwrap();
    stream
}

/// The answer, and how many of the bytes sent were left unread.
fn paste(
    pastes: Option<&dyn SessionPastes>,
    route: BoxRoute,
    target: &PasteTarget,
    image: &PromptImageHeader,
    picture: &[u8],
) -> (SessionFileResult, usize) {
    paste_within(pastes, route, target, image, picture, |_| Ok(()))
}

/// As [`paste`], within the budget `take` keeps.
fn paste_within(
    pastes: Option<&dyn SessionPastes>,
    route: BoxRoute,
    target: &PasteTarget,
    image: &PromptImageHeader,
    picture: &[u8],
    take: impl FnOnce(u64) -> Result<(), Spent>,
) -> (SessionFileResult, usize) {
    let sent = framed(picture);
    let mut stream = sent.as_slice();
    let result = receive_picture(&mut stream, route, pastes, target, image, take);
    (result, stream.len())
}

fn refused(result: &SessionFileResult) -> &str {
    match result {
        SessionFileResult::Refused { detail, .. } => detail,
        SessionFileResult::Saved { path } => panic!("saved at {path}"),
    }
}

#[test]
fn a_pasted_picture_is_saved_for_the_session_it_names() {
    let pastes = Recorded::default();
    let picture = png(640, 480);
    let (result, unread) = paste(
        Some(&pastes),
        BoxRoute::Local,
        &target(),
        &header("image/png", &picture),
        &picture,
    );
    assert_eq!(
        result,
        SessionFileResult::Saved {
            path: "/private/paste/0-pasted-image.png".into()
        }
    );
    assert_eq!(unread, 0);
    assert_eq!(
        *pastes.pastes.lock().unwrap(),
        [(target(), PromptImageType::Png, picture)]
    );
}

/// What the hub cannot take is said before the picture is kept, and the
/// picture is read off so the phone hears it.
#[test]
fn a_paste_this_hub_does_not_save_is_refused_after_reading_it_off() {
    let pastes = Recorded::default();
    let picture = jpeg(1024, 768);
    let image = header("image/jpeg", &picture);
    let mut unnamed = target();
    unnamed.expected_terminal_epoch = "terminal\n1".into();
    let cases: [(Option<&dyn SessionPastes>, BoxRoute, PasteTarget); 4] = [
        (Some(&pastes), BoxRoute::Remote, target()),
        (Some(&pastes), BoxRoute::Unknown, target()),
        (Some(&pastes), BoxRoute::Local, unnamed),
        (None, BoxRoute::Local, target()),
    ];
    for (with, route, named) in cases {
        let (result, unread) = paste(with, route, &named, &image, &picture);
        assert!(!refused(&result).is_empty(), "{route:?}");
        assert_eq!(unread, 0, "{route:?}");
    }
    let (result, unread) = paste(
        Some(&pastes),
        BoxRoute::Local,
        &target(),
        &header("image/heic", &picture),
        &picture,
    );
    assert!(refused(&result).contains("PNG, JPEG, GIF or WebP"));
    assert_eq!(unread, 0);
    assert!(pastes.pastes.lock().unwrap().is_empty());
}

/// A phone past its budget is told so by code, with the picture read off
/// and nothing saved; the paste is counted by the length its header
/// announces, and only once everything else would take it.
#[test]
fn a_paste_past_the_phones_budget_is_refused_by_code() {
    let pastes = Recorded::default();
    let picture = png(640, 480);
    let image = header("image/png", &picture);
    let (result, unread) = paste_within(
        Some(&pastes),
        BoxRoute::Local,
        &target(),
        &image,
        &picture,
        |bytes| {
            assert_eq!(bytes, picture.len() as u64);
            Err(Spent::Minute)
        },
    );
    assert_eq!(
        result,
        SessionFileResult::refused_with(SessionFileRefusal::RateLimited, Spent::Minute.to_string())
    );
    assert_eq!(unread, 0);
    assert!(pastes.pastes.lock().unwrap().is_empty());

    let (result, _) = paste_within(
        Some(&pastes),
        BoxRoute::Remote,
        &target(),
        &image,
        &picture,
        |_| panic!("a paste this hub refuses anyway is not counted"),
    );
    refused(&result);
}

/// A header past its bounds says nothing a frame after it could be read
/// by: refused at once, nothing read.
#[test]
fn a_header_past_its_bounds_is_refused_before_anything_is_read() {
    let pastes = Recorded::default();
    let picture = png(64, 64);
    for image in [
        PromptImageHeader {
            media_type: "image/png".into(),
            bytes: MAX_PROMPT_IMAGE_BYTES + 1,
        },
        PromptImageHeader {
            media_type: "i".repeat(MAX_MEDIA_TYPE_BYTES + 1),
            bytes: picture.len() as u64,
        },
        PromptImageHeader {
            media_type: "image/png".into(),
            bytes: 0,
        },
    ] {
        let (result, unread) = paste(Some(&pastes), BoxRoute::Local, &target(), &image, &picture);
        refused(&result);
        assert_eq!(unread, framed(&picture).len());
    }
    assert!(pastes.pastes.lock().unwrap().is_empty());
}

/// The picture is checked by its bytes, as a prompt's are: its header's
/// type, and a size in pixels within the limit.
#[test]
fn a_picture_that_is_not_what_its_header_says_is_refused() {
    let pastes = Recorded::default();
    let shot = jpeg(640, 480);
    let (result, _) = paste(
        Some(&pastes),
        BoxRoute::Local,
        &target(),
        &header("image/png", &shot),
        &shot,
    );
    assert!(refused(&result).contains("not the type or length"));

    let huge = png(8000, 6000);
    let (result, _) = paste(
        Some(&pastes),
        BoxRoute::Local,
        &target(),
        &header("image/png", &huge),
        &huge,
    );
    assert!(refused(&result).contains("megapixels"));
    assert!(pastes.pastes.lock().unwrap().is_empty());
}

/// The whole way: the greeting, the picture after it, and the answer, up to
/// the phone's budget for a minute, which the hub keeps by its device.
#[test]
fn a_phone_pastes_a_picture_after_the_greeting() {
    let pastes = Arc::new(Recorded::default());
    let served = Arc::clone(&pastes);
    let hub = TestHub::start(|services| services.saving_pastes_with(served));
    let picture = png(320, 200);
    let send = || {
        let mut phone = hub.ask(HubRequest::StageSessionFileV2 {
            box_id: BOX_ID.into(),
            workspace_id: "workspace-1".into(),
            session_id: "session-1".into(),
            expected_terminal_epoch: "terminal-1".into(),
            image: header("image/png", &picture),
        });
        write_image(&mut phone, &picture).unwrap();
        let result: SessionFileResult =
            frame::read(&mut phone, session_file::MAX_RESULT_BYTES).unwrap();
        result
    };
    for _ in 0..crate::paste_budget::PASTES_A_MINUTE {
        assert!(matches!(send(), SessionFileResult::Saved { .. }));
    }
    assert!(matches!(
        send(),
        SessionFileResult::Refused {
            code: Some(SessionFileRefusal::RateLimited),
            ..
        }
    ));
    let pasted = pastes.pastes.lock().unwrap();
    assert_eq!(pasted.len(), crate::paste_budget::PASTES_A_MINUTE);
    assert_eq!(pasted[0], (target(), PromptImageType::Png, picture));
}

/// This box, whose Host lists no session.
struct EmptyBox(tempfile::TempDir);

impl LocalBox for EmptyBox {
    fn catalog(&self) -> Result<LocalSessionCatalog, ClientError> {
        Ok(LocalSessionCatalog::new(self.0.path()))
    }

    fn census(&self, _budget: Duration) -> Result<Vec<SessionDescriptor>, String> {
        Ok(Vec::new())
    }

    fn process_started_unix_ms(&self, _process_id: u32) -> Option<u64> {
        None
    }
}

/// The folders this test process made for a paste. No other test here
/// makes one, and each name holds its maker's process id.
fn own_paste_folders() -> Vec<std::path::PathBuf> {
    let own = format!(
        "{}{}-",
        dure_private_files::PASTE_FOLDER_PREFIX,
        std::process::id()
    );
    std::fs::read_dir(std::env::temp_dir())
        .unwrap()
        .map(|entry| entry.unwrap())
        .filter(|entry| entry.file_name().to_string_lossy().starts_with(&own))
        .map(|entry| entry.path())
        .collect()
}

/// A picture the session's Host could not take is not kept: its folder
/// goes with it.
#[test]
fn a_paste_the_session_does_not_take_leaves_no_folder() {
    let pastes = LocalPastes::new(Arc::new(EmptyBox(tempfile::tempdir().unwrap())));
    let picture = png(64, 64);
    let result = pastes.paste(&target(), PromptImageType::Png, &picture);
    assert!(
        refused(&result).contains("could not be given to the session"),
        "{result:?}"
    );
    assert!(own_paste_folders().is_empty());
}
