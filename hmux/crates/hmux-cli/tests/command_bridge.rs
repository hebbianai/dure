#![cfg(unix)]

// The control plane's tests write their fixtures the same way.
#[path = "../../../../crates/dure-app/control-plane/src/fixture_executable.rs"]
mod fixture_executable;

use fixture_executable::write_fixture_executable;
use hmux_client::{
    LocalSessionCatalog, MANAGED_CREATE_BROKER_SUBCOMMAND,
    MANAGED_STOP_CONVERSATION_FENCE_REQUEST_VERSION, ManagedCreateBrokerResponse,
    ManagedCreateRequest, SessionSelector, StandaloneCreateRequest, StandaloneSessionCreator,
};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::Duration;

fn hmux_executable() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_hmux"))
}

fn runtime_executable() -> PathBuf {
    let runtime =
        hmux_executable().with_file_name(format!("hmux-runtime{}", std::env::consts::EXE_SUFFIX));
    assert!(runtime.is_file(), "missing {}", runtime.display());
    runtime
}

struct SourceFixture {
    _state: tempfile::TempDir,
    discovery_root: PathBuf,
    session_id: String,
    workspace_id: String,
}

impl SourceFixture {
    fn start() -> Self {
        let state = tempfile::tempdir().unwrap();
        let discovery_root = state.path().join("discovery");
        let request = StandaloneCreateRequest::new(
            state.path().canonicalize().unwrap(),
            Some("command-bridge-source".into()),
            vec!["/bin/sh".into(), "-c".into(), "sleep 60".into()],
            24,
            80,
        )
        .unwrap();
        let created = StandaloneSessionCreator::new(runtime_executable())
            .with_discovery_root(&discovery_root)
            .create(request)
            .unwrap();
        let descriptor = created.session().descriptor();
        Self {
            _state: state,
            discovery_root,
            session_id: descriptor.session_id.clone(),
            workspace_id: descriptor.workspace_id.clone(),
        }
    }
}

impl Drop for SourceFixture {
    fn drop(&mut self) {
        let catalog = LocalSessionCatalog::new(&self.discovery_root);
        let selector =
            SessionSelector::new(self.session_id.clone(), Some(self.workspace_id.clone()));
        if let Ok(session) = catalog.open(&selector) {
            let _ = session.terminate_standalone(&catalog, Duration::from_secs(3));
        }
    }
}

fn executable(path: &Path, contents: &str) {
    write_fixture_executable(path, contents);
}

fn write_broker_frame(path: &Path, response: &ManagedCreateBrokerResponse) {
    let payload = serde_json::to_vec(response).unwrap();
    let mut frame = (payload.len() as u32).to_be_bytes().to_vec();
    frame.extend(payload);
    fs::write(path, frame).unwrap();
}

fn read_create_request(path: &Path, stderr: &[u8]) -> ManagedCreateRequest {
    let frame = fs::read(path).unwrap();
    assert!(
        frame.len() >= 4,
        "broker received no request: {}",
        String::from_utf8_lossy(stderr)
    );
    let declared = u32::from_be_bytes(frame[..4].try_into().unwrap()) as usize;
    assert_eq!(frame.len(), declared + 4);
    serde_json::from_slice(&frame[4..]).unwrap()
}

/// A bridge directory ahead of a real provider on `PATH`, and a stand-in
/// runtime whose broker records the one create it receives and refuses it.
struct BridgeFixture {
    source: SourceFixture,
    bridge_root: PathBuf,
    path: std::ffi::OsString,
    fake_runtime: PathBuf,
}

impl BridgeFixture {
    fn start() -> Self {
        let source = SourceFixture::start();
        let bridge_root = source._state.path().join("bridge");
        let real_bin = source._state.path().join("real-bin");
        fs::create_dir_all(&bridge_root).unwrap();
        fs::create_dir_all(&real_bin).unwrap();
        executable(
            &real_bin.join("provider"),
            "#!/bin/sh\nprintf 'provider ran:%s\\n' \"$*\"\nexit 7\n",
        );
        let fake_runtime = source._state.path().join("fake-hmux-runtime");
        executable(
            &fake_runtime,
            &format!(
                "#!/bin/sh\n[ \"$2\" = {MANAGED_CREATE_BROKER_SUBCOMMAND} ] || exit 64\ncat > \"$0.request\"\nexec cat \"$0.response\"\n"
            ),
        );
        write_broker_frame(
            &fake_runtime.with_extension("response"),
            &ManagedCreateBrokerResponse::refused("fixture_refused", "request captured"),
        );
        let path = std::env::join_paths([
            bridge_root.as_path(),
            real_bin.as_path(),
            Path::new("/usr/bin"),
            Path::new("/bin"),
        ])
        .unwrap();
        Self {
            source,
            bridge_root,
            path,
            fake_runtime,
        }
    }

    fn run(&self, provider_id: &str, arguments: &[&str]) -> Output {
        Command::new(hmux_executable())
            .arg("--discovery-root")
            .arg(&self.source.discovery_root)
            .args([
                "command-bridge",
                "--bridge-dir",
                self.bridge_root.to_str().unwrap(),
                "--bridge-nonce",
                "bridge-1",
                "--provider-id",
                provider_id,
                "--executable",
                "provider",
                "--",
            ])
            .args(arguments)
            .current_dir(self.source._state.path())
            .env("DURE_HMUX_COMMAND_BRIDGE_NONCE", "bridge-1")
            .env("HMUX_SESSION_ID", &self.source.session_id)
            .env("HMUX_WORKSPACE_ID", &self.source.workspace_id)
            .env("HMUX_RUNTIME", &self.fake_runtime)
            .env("PATH", &self.path)
            .output()
            .unwrap()
    }

    fn broker_request(&self) -> PathBuf {
        self.fake_runtime.with_extension("request")
    }
}

#[test]
fn adopted_command_bridge_sends_a_conversation_fenced_create_to_the_broker() {
    let fixture = BridgeFixture::start();

    let output = fixture.run("codex", &[]);

    assert!(
        !output.status.success(),
        "the fixture broker refuses the create"
    );
    let request = read_create_request(&fixture.broker_request(), &output.stderr);
    assert_eq!(
        request.required_managed_stop_request_version(),
        Some(MANAGED_STOP_CONVERSATION_FENCE_REQUEST_VERSION),
        "the marker target becomes a Native Agent pane and must be stoppable by exact conversation"
    );
}

#[test]
fn a_provider_command_runs_in_the_shell_instead_of_a_managed_session() {
    let fixture = BridgeFixture::start();

    let output = fixture.run("claude", &["auth", "login"]);

    assert_eq!(
        output.status.code(),
        Some(7),
        "the provider's own exit status reaches the shell: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "provider ran:auth login\n"
    );
    assert!(
        !fixture.broker_request().exists(),
        "a login is not a conversation, so no managed Host may be created for it"
    );
}
