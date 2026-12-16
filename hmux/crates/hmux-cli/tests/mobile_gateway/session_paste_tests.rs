//! The phone's Terminal tab for a session on this server: a picture pasted
//! into it (`stage_session_file`, #1779), served by the real gateway binary
//! for a real Host, saved in a disposable temporary folder.

use super::*;
use hmux_client::{
    ManagedCreateRequest, ManagedSessionCreator, ManagedSessionStopper, ManagedStopRequest,
    PermissionMode,
};

/// A PNG's signature and the header of a `width`×`height` image: as much of
/// a picture as the gateway reads its type and size from.
fn png(width: u32, height: u32) -> Vec<u8> {
    let mut bytes = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
    bytes.extend_from_slice(&width.to_be_bytes());
    bytes.extend_from_slice(&height.to_be_bytes());
    bytes.extend_from_slice(&[8, 6, 0, 0, 0]);
    bytes
}

/// A JPEG's start: a picture whose bytes are not the PNG a header names.
const JPEG_START: &[u8] = &[0xff, 0xd8, 0xff, 0xe0, 0, 16, b'J', b'F', b'I', b'F', 0];

const SESSION: &str = "paste-session";
const WORKSPACE: &str = "paste-workspace";

struct PasteFixture {
    state: tempfile::TempDir,
    discovery_root: PathBuf,
    descriptor: SessionDescriptor,
}

impl PasteFixture {
    /// A managed session whose program waits, and a temporary folder of its
    /// own for the pastes.
    fn start() -> Self {
        let state = tempfile::tempdir().unwrap();
        let discovery_root = state.path().join("discovery");
        std::fs::create_dir(state.path().join("tmp")).unwrap();
        let cwd = std::env::current_dir().unwrap().canonicalize().unwrap();
        let created = ManagedSessionCreator::new(runtime_executable())
            .with_discovery_root(&discovery_root)
            .create(
                ManagedCreateRequest::new(
                    "paste-create",
                    SESSION,
                    WORKSPACE,
                    "claude",
                    PermissionMode::Default,
                    &cwd,
                    vec!["/bin/sh".into(), "-c".into(), "sleep 60".into()],
                    24,
                    80,
                )
                .unwrap(),
            )
            .unwrap();
        Self {
            state,
            discovery_root,
            descriptor: created.session().descriptor().clone(),
        }
    }

    fn temporary(&self) -> PathBuf {
        self.state.path().join("tmp")
    }

    fn fence(&self) -> SessionFence {
        SessionFence {
            workspace_id: self.descriptor.workspace_id.clone(),
            session_id: self.descriptor.session_id.clone(),
            runner_principal: self.descriptor.runner_principal.clone(),
            runner_instance: self.descriptor.runner_instance.clone(),
            channel_epoch: self.descriptor.channel_epoch.parse().unwrap(),
            host_instance_id: self.descriptor.host_instance_id.clone(),
            terminal_epoch: self.descriptor.terminal_epoch.clone(),
        }
    }

    /// Paste `picture` announced as `media_type`, as `role`, at `version`:
    /// the gateway's documents and whether it exited cleanly.
    fn paste(
        &self,
        role: &str,
        version: u16,
        fence: &SessionFence,
        media_type: &str,
        picture: &[u8],
    ) -> (Vec<serde_json::Value>, bool) {
        let document = serde_json::json!({
            "gateway_request_version": version,
            "request": { "stage_session_file": {
                "expected_fence": fence,
                "image": { "media_type": media_type, "bytes": picture.len() },
            } },
        });
        let payload = serde_json::to_vec(&document).unwrap();
        let mut sent = u32::try_from(payload.len()).unwrap().to_be_bytes().to_vec();
        sent.extend_from_slice(&payload);
        sent.extend_from_slice(&u32::try_from(picture.len()).unwrap().to_be_bytes());
        sent.extend_from_slice(picture);
        let mut child = Command::new(env!("CARGO_BIN_EXE_hmux"))
            .arg("--discovery-root")
            .arg(&self.discovery_root)
            .arg("mobile-gateway")
            .arg("--role")
            .arg(role)
            .env("TMPDIR", self.temporary())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(&sent).unwrap();
        let output = child.wait_with_output().unwrap();
        (catalog_documents(&output.stdout), output.status.success())
    }

    /// The folders pastes made in this fixture's temporary folder.
    fn pasted(&self) -> Vec<PathBuf> {
        std::fs::read_dir(self.temporary())
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .collect()
    }
}

impl Drop for PasteFixture {
    fn drop(&mut self) {
        let cwd = std::env::current_dir().unwrap();
        let fence = self.fence();
        let Ok(request) =
            ManagedStopRequest::new("paste-stop", SESSION, WORKSPACE).and_then(|request| {
                request.with_expected_fence(
                    fence.runner_principal,
                    fence.runner_instance,
                    fence.channel_epoch,
                    fence.host_instance_id,
                    fence.terminal_epoch,
                )
            })
        else {
            return;
        };
        let _ = ManagedSessionStopper::new(runtime_executable(), cwd)
            .with_discovery_root(&self.discovery_root)
            .stop(request);
    }
}

const VERSION: u16 = hmux_ssh_transport::session_paste::STAGE_SESSION_FILE_REQUEST_VERSION;

/// A controller's paste is saved privately in a new folder of the temporary
/// folder, named by the type its bytes show, and answered by the path the
/// session's program reads it by: here the same path, since the session
/// runs on this box.
#[test]
fn a_controllers_paste_is_saved_and_answered_by_its_path() {
    let fixture = PasteFixture::start();
    let picture = png(640, 480);
    let (documents, clean) = fixture.paste(
        "controller",
        VERSION,
        &fixture.fence(),
        "image/png",
        &picture,
    );
    assert!(clean, "{documents:?}");
    assert_eq!(documents.len(), 1, "{documents:?}");
    assert_eq!(documents[0]["kind"], "saved", "{documents:?}");
    let path = PathBuf::from(documents[0]["path"].as_str().unwrap());
    assert_eq!(path.file_name().unwrap(), "0-pasted-image.png");
    let folder = path.parent().unwrap();
    assert_eq!(
        folder.parent().unwrap().canonicalize().unwrap(),
        fixture.temporary().canonicalize().unwrap()
    );
    assert_eq!(std::fs::read(&path).unwrap(), picture);
    let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(folder), 0o700);
    assert_eq!(mode(&path), 0o600);
}

/// What the gateway refuses leaves nothing behind: an observer's paste, a
/// paste on another process, and a picture that is not what its header says.
#[test]
fn a_refused_paste_leaves_no_folder() {
    let fixture = PasteFixture::start();
    let picture = png(64, 64);

    let (documents, clean) =
        fixture.paste("observer", VERSION, &fixture.fence(), "image/png", &picture);
    assert!(!clean);
    let refusal = documents[0].to_string();
    assert!(refusal.contains("authorization_denied"), "{refusal}");

    let mut stale = fixture.fence();
    stale.terminal_epoch = "another-terminal".into();
    let (documents, clean) = fixture.paste("controller", VERSION, &stale, "image/png", &picture);
    assert!(clean);
    assert_eq!(documents[0]["kind"], "refused");
    assert!(documents[0]["detail"].as_str().unwrap().contains("changed"));

    let (documents, clean) = fixture.paste(
        "controller",
        VERSION,
        &fixture.fence(),
        "image/png",
        JPEG_START,
    );
    assert!(clean);
    assert_eq!(documents[0]["kind"], "refused");

    assert!(fixture.pasted().is_empty(), "{:?}", fixture.pasted());
}

/// A gateway refuses the paste at any other version as one it does not
/// serve, so a client tells "update that server" from a failure.
#[test]
fn a_paste_at_another_version_is_refused_as_unsupported() {
    let fixture = PasteFixture::start();
    let picture = png(64, 64);
    for version in [VERSION - 1, VERSION + 1] {
        let (documents, clean) = fixture.paste(
            "controller",
            version,
            &fixture.fence(),
            "image/png",
            &picture,
        );
        assert!(!clean);
        let refusal = documents[0].to_string();
        assert!(
            refusal.contains("unsupported_protocol_version"),
            "{refusal}"
        );
    }
    assert!(fixture.pasted().is_empty());
}
