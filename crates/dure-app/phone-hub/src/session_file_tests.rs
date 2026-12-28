use super::*;
use crate::test_hub::{BOX_ID, TestHub};
use dure_hub_protocol::frame;
use dure_hub_protocol::hello::HubRequest;
use dure_hub_protocol::prompt_image::test_pictures::{jpeg, png};
use dure_hub_protocol::prompt_image::{MAX_MEDIA_TYPE_BYTES, MAX_PROMPT_IMAGE_BYTES, write_image};
use dure_hub_protocol::session_file::{self, released_phone};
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
        _: &PhonePermission,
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

/// A hub of this box ([`BOX_ID`]) that also reaches the remote box the
/// remote-box tests list, saving this box's pastes with `pastes`, if any,
/// within a fresh budget.
fn hub(pastes: Option<Arc<Recorded>>) -> crate::server::HubServices {
    use crate::host::remote_box_fixtures::sessions_reaching;
    let services = crate::server::HubServices::with_gateway(
        Arc::new(sessions_reaching(Arc::new(PastedBox::default()))),
        crate::server::GatewayProcess::new(
            BOX_ID.into(),
            std::path::PathBuf::new(),
            std::path::PathBuf::new(),
        ),
    );
    match pastes {
        Some(pastes) => services.saving_pastes_with(pastes, Arc::default()),
        None => services,
    }
}

const DEVICE: &str = "device-1";

/// The answer, and how many of the bytes sent were left unread.
fn paste(
    hub: &crate::server::HubServices,
    box_id: &str,
    target: &PasteTarget,
    image: &PromptImageHeader,
    picture: &[u8],
) -> (SessionFileResult, usize) {
    let sent = framed(picture);
    let mut stream = sent.as_slice();
    let result = receive_picture(
        &mut stream,
        &hub.reaching(PhonePermission::always()),
        box_id,
        DEVICE,
        target,
        image,
    );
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
    let with = hub(Some(Arc::clone(&pastes)));
    let picture = png(640, 480);
    let (result, unread) = paste(
        &with,
        BOX_ID,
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
    let with = hub(Some(Arc::clone(&pastes)));
    let picture = jpeg(1024, 768);
    let image = header("image/jpeg", &picture);
    let mut unnamed = target();
    unnamed.expected_terminal_epoch = "terminal\n1".into();
    let without = hub(None);
    let cases: [(&crate::server::HubServices, &str, PasteTarget); 3] = [
        (&with, "nowhere", target()),
        (&with, BOX_ID, unnamed),
        (&without, BOX_ID, target()),
    ];
    for (served, box_id, named) in cases {
        let (result, unread) = paste(served, box_id, &named, &image, &picture);
        assert!(!refused(&result).is_empty(), "{box_id}");
        assert_eq!(unread, 0, "{box_id}");
    }
    let (result, unread) = paste(
        &with,
        BOX_ID,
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
    let with = hub(Some(Arc::clone(&pastes)));
    let picture = png(640, 480);
    let image = header("image/png", &picture);
    for _ in 0..3 {
        let (result, _) = paste(&with, "nowhere", &target(), &image, &picture);
        refused(&result);
    }
    let burst = PASTE_PACE.burst as usize;
    for _ in 0..burst {
        let (result, _) = paste(&with, BOX_ID, &target(), &image, &picture);
        assert!(
            matches!(result, SessionFileResult::Saved { .. }),
            "{result:?}"
        );
    }
    let (result, unread) = paste(&with, BOX_ID, &target(), &image, &picture);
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
    let budget = &with.pastes.as_ref().unwrap().budget;
    assert_eq!(budget.take("device-2", Instant::now()), Ok(()));
}

/// A header past its bounds says nothing a frame after it could be read
/// by: refused at once, nothing read.
#[test]
fn a_header_past_its_bounds_is_refused_before_anything_is_read() {
    let pastes = Arc::new(Recorded::default());
    let with = hub(Some(Arc::clone(&pastes)));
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
        let (result, unread) = paste(&with, BOX_ID, &target(), &image, &picture);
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
    let with = hub(Some(Arc::clone(&pastes)));
    let shot = jpeg(640, 480);
    let (result, _) = paste(&with, BOX_ID, &target(), &header("image/png", &shot), &shot);
    assert!(refused(&result).contains("not the type or length"));

    let huge = png(8000, 6000);
    let (result, _) = paste(&with, BOX_ID, &target(), &header("image/png", &huge), &huge);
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
    let always = PhonePermission::always();
    let result = pastes.paste(&target(), PromptImageType::Png, &picture, &always);
    assert!(
        refused(&result).contains("could not be given to the session"),
        "{result:?}"
    );
    assert!(!refused(&result).contains(PHONE_REMOVED), "{result:?}");
    assert_eq!(own_paste_folders(), before);

    // Nor one whose phone was removed: before it is saved, or before the session
    // gets it.
    for passes in 0..2 {
        let asks = std::sync::atomic::AtomicUsize::new(0);
        let asks = Arc::new(asks);
        let count = Arc::clone(&asks);
        let asked = PhonePermission::given_while(move || {
            count.fetch_add(1, std::sync::atomic::Ordering::SeqCst) < passes
        });
        let result = pastes.paste(&target(), PromptImageType::Png, &picture, &asked);
        assert!(refused(&result).contains(PHONE_REMOVED), "{result:?}");
        assert_eq!(asks.load(std::sync::atomic::Ordering::SeqCst), passes + 1);
        assert_eq!(own_paste_folders(), before);
    }
}

const PHONE_REMOVED: &str = "(session_file_phone_removed)";

/// A removed phone's picture is saved nowhere: not here, not on a server, and not for
/// an older phone.
#[test]
fn the_paste_of_a_removed_phone_is_not_saved() {
    use crate::host::remote_box_fixtures::REMOTE_BOX;
    let (pastes, remote) = (
        Arc::new(Recorded::default()),
        Arc::new(PastedBox::default()),
    );
    let with = listing("local", &pastes, &remote);
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let _peer = std::net::TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    let connections = Arc::new(crate::server::LiveConnections::default());
    let connection = connections
        .register(&listener.accept().unwrap().0, Duration::from_secs(60))
        .unwrap();
    assert!(connection.prove_phone(DEVICE));
    let picture = png(64, 64);
    let sent = framed(&picture);
    let image = header("image/png", &picture);
    let paste = |box_id: &str, target: &PasteTarget| {
        let hub = with.served(&connection);
        receive_picture(&mut sent.as_slice(), &hub, box_id, DEVICE, target, &image)
    };
    let on_server = PasteTarget {
        workspace_id: "workspace".into(),
        session_id: "seated".into(),
        ..target()
    };
    assert!(matches!(
        paste(BOX_ID, &target()),
        SessionFileResult::Saved { .. }
    ));
    assert!(matches!(
        paste(REMOTE_BOX, &on_server),
        SessionFileResult::Saved { .. }
    ));

    connections.close_device(DEVICE);
    for result in [paste(BOX_ID, &target()), paste(REMOTE_BOX, &on_server)] {
        assert!(refused(&result).contains(PHONE_REMOVED), "{result:?}");
    }
    // Not even its session is looked for, which may ask every server.
    struct NeverListed;
    impl crate::server::CatalogSource for NeverListed {
        fn catalog(&self) -> crate::catalog::HubCatalog {
            unreachable!("nothing is listed for a removed phone's paste")
        }
    }
    let hub = crate::server::ServedHub {
        source: &NeverListed,
        ..with.served(&connection)
    };
    let older = older_paste("picture.png", &picture);
    let result = receive_file(&mut older.as_slice(), &hub, DEVICE, "local");
    assert!(refused(&result).contains(PHONE_REMOVED), "{result:?}");
    assert_eq!(pastes.pastes.lock().unwrap().len(), 1);
    assert_eq!(remote.pasted.lock().unwrap().len(), 1);
}

/// A remote box that records each paste it is handed, as it would save it.
#[derive(Default)]
struct PastedBox {
    pasted: Mutex<Vec<(String, PasteTarget, Vec<u8>)>>,
}

impl crate::host::RemoteBoxes for PastedBox {
    fn catalog(
        &self,
        host: &RemoteHost,
        _within: Duration,
    ) -> Result<crate::host::ListedBox, String> {
        crate::host::remote_box_fixtures::rows_of(&host.id).map(Into::into)
    }

    fn gateway(
        &self,
        _: &RemoteHost,
        _: bool,
        _: &crate::permission::PhonePermission,
    ) -> Result<crate::host::RemoteGateway, crate::host::GatewayError> {
        Err("not opened here".to_string().into())
    }

    fn takes_pastes(&self) -> bool {
        true
    }

    fn paste(
        &self,
        host: &RemoteHost,
        target: &PasteTarget,
        image: &PromptImageHeader,
        picture: &[u8],
        until: Instant,
        _: &crate::permission::PhonePermission,
    ) -> SessionFileResult {
        assert_eq!(image.bytes, picture.len() as u64);
        // As long as the phone waits for the answer, at most.
        let left = until.saturating_duration_since(Instant::now());
        assert!(left > Duration::from_secs(5), "{left:?}");
        assert!(left <= crate::roundtrip::ROUND_TRIP_DEADLINE, "{left:?}");
        self.pasted
            .lock()
            .unwrap()
            .push((host.id.clone(), target.clone(), picture.to_vec()));
        SessionFileResult::Saved {
            path: "/tmp/hmux-paste.1/0-pasted-image.png".into(),
        }
    }
}

/// A paste into a session on a remote box goes to that box, at the terminal
/// the phone is attached to, within the phone's budget; one for a box this
/// hub does not reach goes nowhere.
#[test]
fn a_remote_boxs_paste_goes_to_that_box() {
    use crate::host::remote_box_fixtures::{REMOTE_BOX, sessions_reaching};
    let remote = Arc::new(PastedBox::default());
    let sessions = sessions_reaching(Arc::clone(&remote) as Arc<dyn crate::host::RemoteBoxes>);
    let hub = TestHub::start(|services| {
        crate::server::HubServices {
            source: Arc::new(sessions),
            ..services
        }
        .saving_pastes_with(Arc::new(Recorded::default()), Arc::default())
    });
    let picture = png(320, 200);
    let paste = |box_id: &str| {
        let mut phone = hub.ask(HubRequest::StageSessionFileV2 {
            box_id: box_id.into(),
            workspace_id: "workspace".into(),
            session_id: "seated".into(),
            expected_terminal_epoch: "attached-terminal".into(),
            image: header("image/png", &picture),
        });
        write_image(&mut phone, &picture).unwrap();
        let result: SessionFileResult =
            frame::read(&mut phone, session_file::MAX_RESULT_BYTES).unwrap();
        result
    };

    assert_eq!(
        paste(REMOTE_BOX),
        SessionFileResult::Saved {
            path: "/tmp/hmux-paste.1/0-pasted-image.png".into()
        }
    );
    let target = PasteTarget {
        workspace_id: "workspace".into(),
        session_id: "seated".into(),
        expected_terminal_epoch: "attached-terminal".into(),
    };
    assert_eq!(
        *remote.pasted.lock().unwrap(),
        [(REMOTE_BOX.to_string(), target, picture.clone())]
    );

    assert!(refused(&paste("nowhere")).contains("no such session"));
    // The same budget as this box's own sessions.
    for _ in 1..PASTE_PACE.burst {
        assert!(matches!(paste(REMOTE_BOX), SessionFileResult::Saved { .. }));
    }
    assert!(matches!(
        paste(REMOTE_BOX),
        SessionFileResult::Refused {
            code: Some(SessionFileRefusal::RateLimited),
            ..
        }
    ));
    assert_eq!(
        remote.pasted.lock().unwrap().len(),
        PASTE_PACE.burst as usize
    );
}

/// A remote box's rows offer a paste only on a hub whose host pastes there.
#[test]
fn a_remote_boxs_rows_offer_a_paste_only_where_its_host_pastes() {
    use crate::host::remote_box_fixtures::{REMOTE_BOX, sessions_reaching};
    use crate::server::CatalogSource as _;
    let offered = |remotes: Arc<dyn crate::host::RemoteBoxes>| {
        sessions_reaching(remotes)
            .catalog()
            .sessions
            .iter()
            .filter(|row| row.box_id == REMOTE_BOX)
            .map(|row| row.paste_images)
            .collect::<Vec<_>>()
    };
    assert_eq!(offered(Arc::new(PastedBox::default())), [true, true]);
    assert_eq!(
        offered(Arc::new(crate::host::remote_box_fixtures::RowsOnly)),
        [false, false]
    );
}

/// A paste names its session by the row it was pasted from: the same
/// workspace and session, and a generation that reads.
#[test]
fn a_listed_fence_is_the_rows_own_at_the_attached_terminal() {
    let rows =
        crate::host::remote_box_fixtures::rows_of(crate::host::remote_box_fixtures::REMOTE_BOX)
            .unwrap();
    let target = |workspace_id: &str, session_id: &str| PasteTarget {
        workspace_id: workspace_id.into(),
        session_id: session_id.into(),
        expected_terminal_epoch: "attached-terminal".into(),
    };
    let fence = listed_fence(&rows, &target("workspace", "seated")).unwrap();
    assert_eq!(fence.runner_principal, "user");
    assert_eq!(fence.channel_epoch, 1);
    assert_eq!(fence.terminal_epoch, "attached-terminal");
    assert_eq!(listed_fence(&rows, &target("other", "seated")), None);
    assert_eq!(listed_fence(&rows, &target("workspace", "gone")), None);
    let mut unreadable = rows.clone();
    unreadable[0].channel_epoch = "not a number".into();
    assert_eq!(
        listed_fence(&unreadable, &target("workspace", "seated")),
        None
    );
}

/// This box with one session, `test_hub::descriptor` under `session_id`:
/// counted for the catalog, never opened, since [`Recorded`] saves without
/// routing.
pub(crate) struct OneSession(pub(crate) &'static str);

impl LocalBox for OneSession {
    fn catalog(&self) -> Result<LocalSessionCatalog, ClientError> {
        unreachable!("the recorded writer opens no session")
    }

    fn census(&self, _: Duration) -> Result<Vec<SessionDescriptor>, String> {
        let mut session = crate::test_hub::descriptor();
        session.session_id = self.0.into();
        Ok(vec![session])
    }

    fn process_started_unix_ms(&self, _: u32) -> Option<u64> {
        None
    }
}

/// A hub of this box listing its session `local` and the remote box's two
/// (`seated`, `unseated`), saving this box's pastes with `pastes` and the
/// remote box's with `remote`.
fn listing(
    local: &'static str,
    pastes: &Arc<Recorded>,
    remote: &Arc<PastedBox>,
) -> crate::server::HubServices {
    use crate::host::remote_box_fixtures::sessions_reaching;
    let mut sessions = sessions_reaching(Arc::clone(remote) as Arc<dyn crate::host::RemoteBoxes>);
    sessions.local = Arc::new(OneSession(local));
    crate::server::HubServices::with_gateway(
        Arc::new(sessions),
        crate::server::GatewayProcess::new(
            BOX_ID.into(),
            std::path::PathBuf::new(),
            std::path::PathBuf::new(),
        ),
    )
    .saving_pastes_with(Arc::clone(pastes) as Arc<dyn SessionPastes>, Arc::default())
}

/// What an older phone sends to paste `bytes` as a file called `name`.
pub(crate) fn older_paste(name: &str, bytes: &[u8]) -> Vec<u8> {
    use base64::Engine as _;
    let mut sent = Vec::new();
    session_file::write_file(
        &mut sent,
        &session_file::SessionFile {
            file_name: name.into(),
            data_b64: base64::engine::general_purpose::STANDARD.encode(bytes),
        },
    )
    .unwrap();
    sent
}

/// An older phone's paste of `bytes` as a file called `name`: its answer as
/// that phone reads it on the wire, and how many bytes were left unread.
fn paste_file(
    hub: &crate::server::HubServices,
    session_id: &str,
    name: &str,
    bytes: &[u8],
) -> (released_phone::Answer, usize) {
    let sent = older_paste(name, bytes);
    let mut stream = sent.as_slice();
    let result = receive_file(
        &mut stream,
        &hub.reaching(PhonePermission::always()),
        DEVICE,
        session_id,
    );
    let framed = frame::encode(&result, session_file::MAX_RESULT_BYTES).unwrap();
    let read = released_phone::read(&mut framed.as_slice())
        .unwrap_or_else(|| panic!("the released phone reads no answer in {result:?}"));
    (read, stream.len())
}

fn saved_at(path: &str) -> released_phone::Answer {
    released_phone::Answer::Saved { path: path.into() }
}

fn refusal(answer: &released_phone::Answer) -> &str {
    match answer {
        released_phone::Answer::Refused { detail } => detail,
        released_phone::Answer::Saved { path } => panic!("saved at {path}"),
    }
}

/// An older phone names its session by id alone: the picture goes to the
/// one row of the hub's catalog with that id, on this box or a remote one,
/// at that row's current terminal, whatever the file was called.
#[test]
fn an_older_phones_paste_goes_to_its_listed_session_at_the_current_terminal() {
    use crate::host::remote_box_fixtures::REMOTE_BOX;
    let pastes = Arc::new(Recorded::default());
    let remote = Arc::new(PastedBox::default());
    let with = listing("standalone_abc", &pastes, &remote);

    let picture = png(640, 480);
    let (answer, unread) = paste_file(&with, "standalone_abc", "Screenshot.jpg", &picture);
    assert_eq!(answer, saved_at("/private/paste/0-pasted-image.png"));
    assert_eq!(unread, 0);
    let here = PasteTarget {
        workspace_id: "workspace_1".into(),
        session_id: "standalone_abc".into(),
        expected_terminal_epoch: "terminal_1".into(),
    };
    assert_eq!(
        *pastes.pastes.lock().unwrap(),
        [(here, PromptImageType::Png, picture)]
    );

    let picture = jpeg(800, 600);
    let (answer, _) = paste_file(&with, "seated", "pasted.png", &picture);
    assert_eq!(answer, saved_at("/tmp/hmux-paste.1/0-pasted-image.png"));
    let there = PasteTarget {
        workspace_id: "workspace".into(),
        session_id: "seated".into(),
        expected_terminal_epoch: "terminal".into(),
    };
    assert_eq!(
        *remote.pasted.lock().unwrap(),
        [(REMOTE_BOX.to_string(), there, picture)]
    );
}

/// A session the hub does not list once, an id that is none, a hub that
/// saves no paste and a file that is no picture are refused, the file read
/// off first, and nothing is saved.
#[test]
fn an_older_phones_paste_the_hub_cannot_place_is_refused() {
    let pastes = Arc::new(Recorded::default());
    let remote = Arc::new(PastedBox::default());
    let with = listing("standalone_abc", &pastes, &remote);
    let picture = png(64, 64);

    for (session_id, expected) in [
        ("missing", "serves no such session"),
        ("standalone\nabc", "does not name a valid session"),
    ] {
        let (answer, unread) = paste_file(&with, session_id, "pasted.png", &picture);
        assert!(refusal(&answer).contains(expected), "{answer:?}");
        assert_eq!(unread, 0);
    }
    let (answer, _) = paste_file(&with, "standalone_abc", "notes.txt", b"plain text");
    assert!(
        refusal(&answer).contains("PNG, JPEG, GIF or WebP"),
        "{answer:?}"
    );

    let (answer, _) = paste_file(&hub(None), "standalone_abc", "pasted.png", &picture);
    assert!(
        refusal(&answer).contains("cannot receive pasted pictures"),
        "{answer:?}"
    );

    assert!(pastes.pastes.lock().unwrap().is_empty());
    assert!(remote.pasted.lock().unwrap().is_empty());
}

/// A session listed both here and on a server that reaches back here is
/// pasted into here: the same session, without a hop.
#[test]
fn an_older_phones_paste_for_a_session_listed_twice_goes_here() {
    let pastes = Arc::new(Recorded::default());
    let remote = Arc::new(PastedBox::default());
    let twice = listing("seated", &pastes, &remote);
    let (answer, _) = paste_file(&twice, "seated", "pasted.png", &png(64, 64));
    assert_eq!(answer, saved_at("/private/paste/0-pasted-image.png"));
    assert_eq!(
        pastes.pastes.lock().unwrap()[0].0.workspace_id,
        "workspace_1"
    );
    assert!(remote.pasted.lock().unwrap().is_empty());
}

/// An older phone pastes within the same budget as a newer one, and the
/// refusal past it is one that phone reads: no code.
#[test]
fn an_older_phones_paste_past_its_budget_is_refused_without_a_code() {
    let pastes = Arc::new(Recorded::default());
    let with = listing("standalone_abc", &pastes, &Arc::default());
    let picture = png(64, 64);
    for _ in 0..PASTE_PACE.burst {
        let (answer, _) = paste_file(&with, "standalone_abc", "pasted.png", &picture);
        assert_eq!(answer, saved_at("/private/paste/0-pasted-image.png"));
    }
    let (answer, unread) = paste_file(&with, "standalone_abc", "pasted.png", &picture);
    assert!(refusal(&answer).contains("Try again in"), "{answer:?}");
    assert_eq!(unread, 0);
    assert_eq!(
        pastes.pastes.lock().unwrap().len(),
        PASTE_PACE.burst as usize
    );
}

/// An older phone pastes a file after the greeting, over the hub's own
/// link, and reads the answer as it reads one; a frame past the file's
/// bound is refused before it is read, and nothing more is saved.
#[test]
fn an_older_phone_pastes_a_file_after_the_greeting() {
    use base64::Engine as _;
    use std::io::Write as _;
    let pastes = Arc::new(Recorded::default());
    let served = Arc::clone(&pastes);
    let hub = TestHub::start(|services| {
        let mut sessions =
            crate::host::remote_box_fixtures::sessions_reaching(Arc::new(PastedBox::default()));
        sessions.local = Arc::new(OneSession("standalone_abc"));
        crate::server::HubServices {
            source: Arc::new(sessions),
            ..services
        }
        .saving_pastes_with(served, Arc::default())
    });
    let ask = || {
        hub.ask(HubRequest::StageSessionFileV1 {
            session_id: "standalone_abc".into(),
        })
    };

    let picture = png(320, 200);
    let mut phone = ask();
    session_file::write_file(
        &mut phone,
        &session_file::SessionFile {
            file_name: "pasted-image.png".into(),
            data_b64: base64::engine::general_purpose::STANDARD.encode(&picture),
        },
    )
    .unwrap();
    assert_eq!(
        released_phone::read(&mut phone),
        Some(saved_at("/private/paste/0-pasted-image.png"))
    );

    let mut phone = ask();
    let past = u32::try_from(session_file::MAX_FILE_FRAME_BYTES + 1).unwrap();
    phone.write_all(&past.to_be_bytes()).unwrap();
    phone.flush().unwrap();
    let answer = released_phone::read(&mut phone).unwrap();
    assert!(!refusal(&answer).is_empty());
    assert_eq!(pastes.pastes.lock().unwrap().len(), 1);
}

/// A prompt's pictures are handed to the session only while the phone is paired. Each
/// copy to another machine asks again (`hmux_client::session_files`).
#[test]
fn a_removed_phones_pictures_are_not_handed_on() {
    use dure_hub_conversation::paste::NotRouted;
    let empty = EmptyBox(tempfile::tempdir().unwrap());
    let catalog = empty.catalog().unwrap();
    let route = |permission: &PhonePermission| {
        let paths =
            ["a.png", "b.png"].map(|name| empty.0.path().join(name).to_string_lossy().into_owned());
        crate::session_route::route_files(&catalog, "w", "s", "t", paths.into(), permission)
    };
    let refused = |result| match result {
        Err(NotRouted::Failed(code)) => code == crate::session_route::NOT_PAIRED,
        _ => false,
    };
    assert!(refused(route(&PhonePermission::given_while(|| false))));
    assert!(
        !refused(route(&PhonePermission::always())),
        "the session is not there"
    );
}
