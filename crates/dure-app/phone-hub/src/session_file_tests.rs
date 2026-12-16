use super::*;
use crate::test_hub::{BOX_ID, TestHub};
use dure_hub_protocol::frame;
use dure_hub_protocol::hello::HubRequest;
use dure_hub_protocol::prompt_image::test_pictures::{jpeg, png};
use dure_hub_protocol::prompt_image::{MAX_MEDIA_TYPE_BYTES, MAX_PROMPT_IMAGE_BYTES, write_image};
use hmux_client::{ClientError, LocalSessionCatalog, SessionDescriptor};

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

/// What the hub pastes with: `pastes`, and a fresh budget.
fn pasting(pastes: Arc<Recorded>) -> Pasting {
    Pasting {
        pastes,
        budget: Arc::default(),
    }
}

const DEVICE: &str = "device-1";

/// The answer, and how many of the bytes sent were left unread.
fn paste(
    pasting: Option<&Pasting>,
    route: BoxRoute,
    target: &PasteTarget,
    image: &PromptImageHeader,
    picture: &[u8],
) -> (SessionFileResult, usize) {
    let sent = framed(picture);
    let mut stream = sent.as_slice();
    let result = receive_picture(&mut stream, route, pasting, DEVICE, target, image);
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
    let pastes = Arc::new(Recorded::default());
    let with = pasting(Arc::clone(&pastes));
    let picture = png(640, 480);
    let (result, unread) = paste(
        Some(&with),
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
    let pastes = Arc::new(Recorded::default());
    let with = pasting(Arc::clone(&pastes));
    let picture = jpeg(1024, 768);
    let image = header("image/jpeg", &picture);
    let mut unnamed = target();
    unnamed.expected_terminal_epoch = "terminal\n1".into();
    let cases: [(Option<&Pasting>, BoxRoute, PasteTarget); 4] = [
        (Some(&with), BoxRoute::Remote, target()),
        (Some(&with), BoxRoute::Unknown, target()),
        (Some(&with), BoxRoute::Local, unnamed),
        (None, BoxRoute::Local, target()),
    ];
    for (hub, route, named) in cases {
        let (result, unread) = paste(hub, route, &named, &image, &picture);
        assert!(!refused(&result).is_empty(), "{route:?}");
        assert_eq!(unread, 0, "{route:?}");
    }
    let (result, unread) = paste(
        Some(&with),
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
/// and nothing saved. Only a paste everything else would take counts, and
/// each phone has its own budget.
#[test]
fn a_paste_past_the_phones_budget_is_refused_by_code() {
    let pastes = Arc::new(Recorded::default());
    let with = pasting(Arc::clone(&pastes));
    let picture = png(640, 480);
    let image = header("image/png", &picture);
    for _ in 0..3 {
        let (result, _) = paste(Some(&with), BoxRoute::Remote, &target(), &image, &picture);
        refused(&result);
    }
    let burst = PASTE_PACE.burst as usize;
    for _ in 0..burst {
        let (result, _) = paste(Some(&with), BoxRoute::Local, &target(), &image, &picture);
        assert!(
            matches!(result, SessionFileResult::Saved { .. }),
            "{result:?}"
        );
    }
    let (result, unread) = paste(Some(&with), BoxRoute::Local, &target(), &image, &picture);
    let SessionFileResult::Refused {
        detail,
        code: Some(SessionFileRefusal::RateLimited),
    } = &result
    else {
        panic!("not refused by its budget: {result:?}");
    };
    assert!(detail.contains("Try again in 10 seconds"), "{detail}");
    assert_eq!(unread, 0);
    assert_eq!(pastes.pastes.lock().unwrap().len(), burst);
    assert_eq!(with.budget.take("device-2", Instant::now()), Ok(()));
}

/// A header past its bounds says nothing a frame after it could be read
/// by: refused at once, nothing read.
#[test]
fn a_header_past_its_bounds_is_refused_before_anything_is_read() {
    let pastes = Arc::new(Recorded::default());
    let with = pasting(Arc::clone(&pastes));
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
        let (result, unread) = paste(Some(&with), BoxRoute::Local, &target(), &image, &picture);
        refused(&result);
        assert_eq!(unread, framed(&picture).len());
    }
    assert!(pastes.pastes.lock().unwrap().is_empty());
}

/// The picture is checked by its bytes, as a prompt's are: its header's
/// type, and a size in pixels within the limit.
#[test]
fn a_picture_that_is_not_what_its_header_says_is_refused() {
    let pastes = Arc::new(Recorded::default());
    let with = pasting(Arc::clone(&pastes));
    let shot = jpeg(640, 480);
    let (result, _) = paste(
        Some(&with),
        BoxRoute::Local,
        &target(),
        &header("image/png", &shot),
        &shot,
    );
    assert!(refused(&result).contains("not the type or length"));

    let huge = png(8000, 6000);
    let (result, _) = paste(
        Some(&with),
        BoxRoute::Local,
        &target(),
        &header("image/png", &huge),
        &huge,
    );
    assert!(refused(&result).contains("megapixels"));
    assert!(pastes.pastes.lock().unwrap().is_empty());
}

/// The whole way: the greeting, the picture after it, and the answer, up to
/// the phone's budget, which the hub keeps by its device.
#[test]
fn a_phone_pastes_a_picture_after_the_greeting() {
    let pastes = Arc::new(Recorded::default());
    let served = Arc::clone(&pastes);
    let hub = TestHub::start(|services| services.saving_pastes_with(served, Arc::default()));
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
    let burst = PASTE_PACE.burst as usize;
    for _ in 0..burst {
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
    assert_eq!(pasted.len(), burst);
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

/// The paste folders of this test process: each name holds its maker's
/// process id. Another process that once had this id may have left some, so
/// a test compares them before and after.
fn own_paste_folders() -> Vec<std::path::PathBuf> {
    let own = format!(
        "{}{}-",
        dure_private_files::PASTE_FOLDER_PREFIX,
        std::process::id()
    );
    let mut folders: Vec<_> = std::fs::read_dir(dure_private_files::paste_root())
        .unwrap()
        .map(|entry| entry.unwrap())
        .filter(|entry| entry.file_name().to_string_lossy().starts_with(&own))
        .map(|entry| entry.path())
        .collect();
    folders.sort();
    folders
}

/// A picture the session's Host could not take is not kept: its folder
/// goes with it. No other test here makes a paste folder.
#[test]
fn a_paste_the_session_does_not_take_leaves_no_folder() {
    let pastes = LocalPastes::new(Arc::new(EmptyBox(tempfile::tempdir().unwrap())));
    let picture = png(64, 64);
    let before = own_paste_folders();
    let result = pastes.paste(&target(), PromptImageType::Png, &picture);
    assert!(
        refused(&result).contains("could not be given to the session"),
        "{result:?}"
    );
    assert_eq!(own_paste_folders(), before);
}
