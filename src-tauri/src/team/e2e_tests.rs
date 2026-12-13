//! The team space end to end (#1402 with #1422, evidence for #1286): this
//! computer's real backend hosts a team organization behind a relay this
//! test runs on 127.0.0.1, and two devices on this app's real Rust side,
//! each in a home of its own with the test keystore, take it through
//! create, invite, join, admit, chat, take down and remove.
//!
//! Ignored: it needs a debug `dure-control-plane` and real Hmux binaries, and
//! it runs only inside a disposable root. The runner sets:
//! - `DURE_QA_TEAM_E2E_ROOT`: the disposable root; `HOME` is inside it,
//!   `DURE_HOME` inside `HOME`, and `HMUX_DISCOVERY_ROOT` is
//!   `$HOME/hmux-discovery`;
//! - `DURE_QA_CONTROL_PLANE`: a debug `dure-control-plane`, which offers team
//!   chat only with `DURE_QA_TEAM_LINK=1`; this turns it on as Settings does;
//! - `DURE_QA_HMUX`, `DURE_QA_HMUX_RUNTIME`: the Hmux the backend is served
//!   with.
//!
//! No deployed or shared relay is ever dialed: the relay is this process's.

use std::net::{SocketAddr, TcpListener};
use std::path::{Path, PathBuf};
use std::process::{Child, Command as Process, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

use dure_phone_hub::host::LOCAL_PROFILE;
use serde_json::{json, Value};

use crate::dure_backend_transport::DureBackendTransportState;
use crate::hub::{BackendHosting, BackendHub, BackendHubError, PhoneHubRequests};

/// The roots the runner made, checked before anything is started: nothing
/// here ever reaches the person's own app, hub or hosts.
struct Roots {
    home: PathBuf,
    dure_home: PathBuf,
    discovery: PathBuf,
}

impl Roots {
    fn checked() -> Self {
        let var = |name: &str| {
            std::env::var_os(name)
                .map(PathBuf::from)
                .unwrap_or_else(|| panic!("{name} is set by the runner"))
        };
        let root = var("DURE_QA_TEAM_E2E_ROOT");
        let home = var("HOME");
        let dure_home = var("DURE_HOME");
        let discovery = var("HMUX_DISCOVERY_ROOT");
        assert!(
            home.starts_with(&root),
            "HOME is inside the disposable root"
        );
        assert!(dure_home.starts_with(&home), "DURE_HOME is inside HOME");
        assert_eq!(discovery, home.join("hmux-discovery"));
        if let Some(account) = crate::app_home::account_app_root() {
            assert!(
                !dure_home.starts_with(&account),
                "never the account's own app root"
            );
        }
        for path in [&dure_home, &discovery] {
            std::fs::create_dir_all(path).unwrap();
        }
        // One scenario to a root: a second would find the first one's
        // backend and organizations in its home. The runner runs each
        // scenario alone, in a root of its own.
        let taken = root.join("scenario");
        let this = std::thread::current()
            .name()
            .unwrap_or("a scenario")
            .to_owned();
        if let Ok(earlier) = std::fs::read_to_string(&taken) {
            panic!("this root was used by {earlier}: run {this} through the runner, which gives it its own");
        }
        std::fs::write(&taken, &this).unwrap();
        Self {
            home,
            dure_home,
            discovery,
        }
    }

    /// A device's own app root, as a second app on this computer has.
    fn device(&self, name: &str) -> PathBuf {
        let root = self.home.join("devices").join(name);
        std::fs::create_dir_all(&root).unwrap();
        root
    }
}

/// A relay of this process's own, on a loopback port.
fn relay() -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let relay = Arc::new(dure_relay::Relay::new());
    std::thread::Builder::new()
        .name("qa-relay".into())
        .spawn(move || dure_relay::serve(&listener, &relay))
        .unwrap();
    address
}

/// The real backend, started for this test and stopped with it: only the
/// process it started.
struct Backend {
    child: Child,
}

impl Backend {
    /// Serves a fresh home and turns team chat on, as a person does in
    /// Settings. One served again keeps it on by itself.
    fn start(roots: &Roots) -> Self {
        let backend = Self::serve(roots, None);
        tauri::async_runtime::block_on(hub().team_link(true)).unwrap();
        backend
    }

    /// Starts the backend on `roots`; for a home a backend served before, as
    /// the app does, naming the generation that served it last (#1425).
    fn serve(roots: &Roots, expected_generation: Option<&str>) -> Self {
        let var = |name: &str| {
            std::env::var_os(name).unwrap_or_else(|| panic!("{name} is set by the runner"))
        };
        let descriptor = roots.dure_home.join("backend/control-plane.json");
        let mut process = Process::new(var("DURE_QA_CONTROL_PLANE"));
        process.arg("serve");
        if let Some(generation) = expected_generation {
            process.arg("--expected-generation").arg(generation);
        }
        let child = process
            .arg("--home")
            .arg(&roots.dure_home)
            .arg("--hmux-bin")
            .arg(var("DURE_QA_HMUX"))
            .arg("--hmux-runtime-bin")
            .arg(var("DURE_QA_HMUX_RUNTIME"))
            .arg("--hmux-discovery-root")
            .arg(&roots.discovery)
            .env("HOME", &roots.home)
            .env("DURE_HOME", &roots.dure_home)
            .env("HMUX_DISCOVERY_ROOT", &roots.discovery)
            // A host started for a test takes the devices' file keys (D0 7).
            .env("DURE_TEAM_QA_KEYS", "1")
            .env("DURE_QA_TEAM_LINK", "1")
            .stdin(Stdio::null())
            .spawn()
            .unwrap();
        let mut backend = Self { child };
        let deadline = Instant::now() + Duration::from_secs(30);
        while !descriptor.exists() {
            if let Some(status) = backend.child.try_wait().unwrap() {
                panic!("the backend exited before it served: {status}");
            }
            assert!(
                Instant::now() < deadline,
                "the backend did not serve in time"
            );
            std::thread::sleep(Duration::from_millis(100));
        }
        backend.write_profile(&descriptor, &roots.dure_home);
        // It hosts its phone hub a moment after it serves, once it holds the
        // hub's lock; until then the hub answers that it is not hosted.
        until(
            "the backend hosts its phone hub",
            || match tauri::async_runtime::block_on(hub().status()) {
                Err(BackendHubError::NotHosted) => None,
                Err(other) => panic!("the backend's phone hub answers: {other:?}"),
                Ok(_) => Some(()),
            },
        );
        backend
    }

    /// This app's local profile, toward the backend just started.
    fn write_profile(&self, descriptor: &Path, dure_home: &Path) {
        let deadline = Instant::now() + Duration::from_secs(30);
        // An earlier test's backend may have left its descriptor: only the
        // one that names this backend's process is read.
        let served: Value = loop {
            if let Ok(text) = std::fs::read_to_string(descriptor) {
                if let Ok(value) = serde_json::from_str::<Value>(&text) {
                    if value["processId"] == json!(self.child.id()) {
                        break value;
                    }
                }
            }
            assert!(Instant::now() < deadline, "this backend's descriptor reads");
            std::thread::sleep(Duration::from_millis(50));
        };
        // What the backend declares, as the app's own profile would carry it.
        let capabilities = served
            .get("capabilities")
            .filter(|listed| listed.is_array())
            .cloned()
            .unwrap_or_else(|| json!(["phone_hub.v1", "backend.connection.persistent"]));
        let profiles = json!({
            "schemaVersion": 1,
            "kind": "dure.backend_profiles",
            "profiles": [{
                "id": LOCAL_PROFILE,
                "default": true,
                "transport": {
                    "kind": "local",
                    "endpoint": { "kind": "unix_socket", "path": served["socketPath"] }
                },
                "auth": { "kind": "peer" },
                "trust": { "kind": "local_peer" },
                "expected": {
                    "backendId": served["backendId"],
                    "generation": served["generation"],
                    "protocol": {
                        "minimum": { "major": 1, "minor": 0 },
                        "maximum": { "major": 1, "minor": 0 }
                    },
                    "capabilities": capabilities
                },
                "deadlineMs": 10_000
            }]
        });
        let path = dure_home.join("backend-profiles.json");
        std::fs::write(&path, format!("{profiles}\n")).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        }
    }
}

impl Drop for Backend {
    /// Stops the backend as a person's computer would, so that whatever it
    /// started stops with it, and kills it only if it is still there after.
    fn drop(&mut self) {
        // A child already reaped is gone, and its pid may name another
        // process by now: nothing is sent. One not reaped keeps its pid,
        // even once it exits, until it is waited for.
        if !matches!(self.child.try_wait(), Ok(None)) {
            return;
        }
        if let Ok(pid) = libc::pid_t::try_from(self.child.id()) {
            // SAFETY: the pid is this test's own child, not reaped yet, so
            // it names no other process.
            unsafe { libc::kill(pid, libc::SIGTERM) };
            let deadline = Instant::now() + Duration::from_secs(10);
            while Instant::now() < deadline {
                if matches!(self.child.try_wait(), Ok(Some(_))) {
                    return;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// The backend's phone hub, over this app's own transport on the local
/// profile, as the app reaches it.
struct Transport(DureBackendTransportState);

impl PhoneHubRequests for Transport {
    async fn request(
        &self,
        operation: &'static str,
        body: Value,
    ) -> Result<Value, BackendHubError> {
        self.0
            .request_result(LOCAL_PROFILE, operation, body)
            .await
            .map_err(|error| BackendHubError::from_transport(&error))
    }
}

fn hub() -> BackendHub<Transport> {
    BackendHub::new(
        Transport(DureBackendTransportState::default()),
        "stable".into(),
    )
}

// --- the scenario ------------------------------------------------------------

use dure_team::conversation::{Range, Visibility};
use dure_team::host::{Command, Query, Reply};
use dure_team::id::{DeviceKind, OrgId, ResourceId, RoleName};
use dure_team::names::role;

use super::client::{host_fingerprint, ClientError, DeviceClient};
use super::hosting::{self, Founding};
use super::join::{self, JoinState, Stage, Stepped};
use super::join_record::{self, InviteDraft, Sent};
use super::keystore::{Class, Keystore};
use super::membership::Reading;
use super::messages::{Shown, Target};
use super::pending::fresh_client_id;
use super::record::{Kept, Organizations};

/// A device on this app's real Rust side, in an app root of its own, with
/// the test keystore: the system's is never touched.
fn device(roots: &Roots, name: &str) -> DeviceClient {
    let root = roots.device(name);
    let keystore = Keystore::for_app_root(&root).unwrap();
    assert_eq!(
        keystore.class(),
        Class::File,
        "a test keystore, never the system's"
    );
    DeviceClient::new(Organizations::new(&root, keystore))
}

fn now_ms() -> u64 {
    let since = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
    u64::try_from(since.unwrap().as_millis()).unwrap()
}

/// Asks `look` again until it gives something, as a person who waits does.
fn until<T>(what: &str, mut look: impl FnMut() -> Option<T>) -> T {
    let deadline = Instant::now() + Duration::from_secs(90);
    loop {
        if let Some(found) = look() {
            eprintln!("qa: {what}");
            return found;
        }
        assert!(Instant::now() < deadline, "timed out: {what}");
        std::thread::sleep(Duration::from_millis(500));
    }
}

fn current(client: &DeviceClient, organization: &OrgId) -> Kept {
    client
        .organizations
        .find(organization)
        .unwrap()
        .expect("the organization's record")
}

/// Every file under `directory`, by its path below it.
fn files_under(directory: &std::path::Path) -> Vec<String> {
    let mut found = Vec::new();
    let mut waiting = vec![directory.to_path_buf()];
    while let Some(next) = waiting.pop() {
        let Ok(entries) = std::fs::read_dir(&next) else {
            continue;
        };
        for path in entries.flatten().map(|entry| entry.path()) {
            if path.is_dir() {
                waiting.push(path);
            } else {
                let below = path.strip_prefix(directory).unwrap();
                found.push(below.display().to_string());
            }
        }
    }
    found.sort();
    found
}

/// A post, as a window sends it: it lists the conversations first, and the
/// app signs it.
fn post(client: &DeviceClient, kept: &Kept, conversation: &ResourceId, body: &str) {
    let listed = client.conversations(kept, None, 50).unwrap().document;
    assert!(
        listed
            .items
            .iter()
            .any(|item| item.conversation.id == *conversation),
        "the conversation is listed"
    );
    let command = Command::Post {
        conversation: conversation.clone(),
        thread: None,
        body: body.into(),
        mentions: Vec::new(),
        attachments: Vec::new(),
        client_id: fresh_client_id().unwrap(),
        signed: None,
    };
    let (replied, _) = client
        .send_change(kept, command, None, None, now_ms())
        .unwrap();
    assert!(
        matches!(replied.document, Reply::Posted { .. }),
        "{:?}",
        replied.document
    );
}

/// What a window is shown of a conversation's timeline: each message checked
/// against the log this app followed. (author's display name, body).
fn shown(client: &DeviceClient, kept: &Kept, conversation: &ResourceId) -> Vec<(String, String)> {
    shown_messages(client, kept, conversation)
        .into_iter()
        .map(|(name, message)| (name, message.body))
        .collect()
}

/// As [`shown`], with each message as the app checked it.
fn shown_messages(
    client: &DeviceClient,
    kept: &Kept,
    conversation: &ResourceId,
) -> Vec<(String, dure_team::conversation::Message)> {
    let listed = client.conversations(kept, None, 50).unwrap().document;
    let listed = listed
        .items
        .into_iter()
        .find(|item| item.conversation.id == *conversation)
        .expect("the conversation is listed");
    let query = Query::Timeline {
        conversation: conversation.clone(),
        range: Range::After(0),
        limit: 50,
    };
    let messages = client.messages_page(kept, &query).unwrap().document;
    let checked = client
        .check_messages(kept, &listed.conversation, messages, None)
        .unwrap();
    let followed = client.followed(kept).unwrap();
    let log = super::lock(&followed).log.clone();
    checked
        .shown
        .into_iter()
        .map(|shown| match shown {
            Shown::Signed { message, author } => {
                use dure_team::identity::Membership as _;
                let name = log
                    .person(&author.principal)
                    .map(|person| person.member.display_name)
                    .unwrap_or_default();
                (name, message)
            }
            Shown::Agent { message } => ("an agent".into(), message),
            Shown::Removed { message } => ("removed".into(), message),
        })
        .collect()
}

/// Ada and Zoe in Harbor on this computer's backend, mid-chat: what
/// [`chatting`] leaves for a scenario to go on from.
struct Chatting {
    /// Hosts Harbor for as long as it lives.
    backend: Backend,
    owner: DeviceClient,
    joiner: DeviceClient,
    organization: OrgId,
    plans: ResourceId,
    /// Zoe's record of Harbor, as her app kept it on joining.
    zoe: Kept,
}

/// Ada creates Harbor on this computer's backend and invites Zoe, Zoe
/// joins, Ada admits her at the code both apps compute (asserted equal), and
/// both post in plans: each app shows both messages, signed.
fn chatting(roots: &Roots) -> Chatting {
    let relay = relay();
    let backend = Backend::start(roots);
    let status = tauri::async_runtime::block_on(hub().enable(&relay.to_string())).unwrap();
    assert_eq!(
        status.relay.endpoint.as_deref(),
        Some(relay.to_string().as_str()),
        "the backend hosts toward this test's relay"
    );
    let hosted = tauri::async_runtime::block_on(hub().team_list()).unwrap();
    assert!(hosted.is_empty(), "a new backend hosts nothing: {hosted:?}");

    // Create: Ada's device founds Harbor, as Settings → Workspaces does.
    let owner = device(roots, "owner");
    let founding = Founding {
        name: "Harbor".into(),
        display_name: "Ada".into(),
        device_kind: DeviceKind::new("desktop").unwrap(),
        client_id: fresh_client_id().unwrap(),
    };
    let hosting = BackendHosting(hub());
    let kept = hosting::found(&owner, &hosting, &founding, hosting::seal_window()).unwrap();
    let organization = kept.joined().organization.clone();
    eprintln!("qa: Harbor is {organization}");
    // The team link registers once the backend has a route: Ada's first
    // reading of her log waits for it.
    until("Ada reads Harbor's log through the relay", || {
        matches!(owner.follow(&kept), Ok(Reading::Read { .. })).then_some(())
    });

    // A channel the invite takes Zoe into.
    let create = Command::CreateChannel {
        name: "plans".into(),
        visibility: Visibility::Open,
        client_id: fresh_client_id().unwrap(),
    };
    let kept = current(&owner, &organization);
    let (made, _) = owner
        .send_change(&kept, create, None, None, now_ms())
        .unwrap();
    let Reply::Conversation { id: plans } = made.document else {
        panic!("a channel: {:?}", made.document);
    };

    // Invite: a link Ada gives Zoe out of band.
    let kept = current(&owner, &organization);
    let draft = InviteDraft {
        role: RoleName::new(role::ORGANIZATION_MEMBER).unwrap(),
        conversations: vec![plans.clone()],
        expires_at_ms: now_ms() + 60 * 60 * 1_000,
    };
    let invited = owner
        .with_sealed_state(&kept, |state| {
            join_record::invite(&owner, &kept, state, "Ada", draft, now_ms())
        })
        .unwrap()
        .unwrap();

    // Join: Zoe's device runs the three frames with the host.
    let joiner = device(roots, "joiner");
    let joins = JoinState::default();
    let record = join::start(&joiner, &join::Hub, &joins, &invited.link, "Zoe", now_ms()).unwrap();
    let id = record.id().to_owned();

    // Ada's app answers the join it reads (4.7 rule 1).
    let answers = Sent::default();
    until("Ada's app answers Zoe's join", || {
        let kept = current(&owner, &organization);
        owner.follow(&kept).ok()?;
        let waiting = join_record::pending(&owner, &kept).ok()?;
        let devices = owner.devices(&kept).ok()?;
        owner
            .with_sealed_state(&kept, |state| {
                let now = now_ms();
                join_record::answer_all(&owner, &kept, state.log, &devices, &waiting, &answers, now)
            })
            .ok()?
            .ok()?;
        (!waiting.is_empty()).then_some(())
    });
    // Zoe's app keeps the answer that holds, and shows the host its random.
    until("Zoe's app holds the answer and revealed", || {
        join::step(&joiner, &joins, &id, now_ms()).ok()?;
        let record = joiner.organizations.find_joining(&id).ok()?;
        matches!(
            record.joining().stage,
            Stage::Answered { revealed: true, .. }
        )
        .then_some(())
    });
    let zoes_code = joiner
        .organizations
        .find_joining(&id)
        .unwrap()
        .joining()
        .code()
        .unwrap();

    // Admit: Ada's prompt shows the code from what her app kept.
    let (admitted, adas_code) = until("Ada admits Zoe", || {
        let kept = current(&owner, &organization);
        owner.follow(&kept).ok()?;
        let waiting = join_record::pending(&owner, &kept).ok()?;
        let join = waiting.into_iter().find(|join| join.random.is_some())?;
        let revealed = join.random?;
        let principal = join.request.statement.principal.clone();
        let host = host_fingerprint(&kept.joined().host.fingerprint).ok()?;
        let code = join_record::answered_by(&kept, &principal, now_ms())?
            .admitted(revealed)?
            .code(revealed, &host, &organization, &kept.joined().root_key)?;
        let reply = owner
            .with_sealed_state(&kept, |state| {
                join_record::admit(&owner, &kept, state, &join, now_ms())
            })
            .ok()?
            .ok()?;
        Some((reply, code))
    });
    assert!(matches!(admitted, Reply::Confirmed { .. }), "{admitted:?}");
    assert_eq!(zoes_code, adas_code, "both apps compute one code");

    // Zoe says Ada heard the same number; her app joins once her own
    // certificate holds in the log it followed.
    join::confirm_match(&joiner, &joins, &id, |_, _| Ok(())).unwrap();
    let zoe = until("Zoe's app holds Harbor", || {
        if let Ok(Some(kept)) = joiner.organizations.find(&organization) {
            return Some(kept);
        }
        let stepped = join::step(&joiner, &joins, &id, now_ms()).ok()?;
        matches!(stepped, Stepped::Joined).then_some(())?;
        joiner.organizations.find(&organization).ok().flatten()
    });
    assert_eq!(zoe.joined().name, "Harbor");

    // Chat: both post in plans, and each app shows both, signed.
    post(
        &owner,
        &current(&owner, &organization),
        &plans,
        "hello from Ada",
    );
    post(&joiner, &zoe, &plans, "hello from Zoe");
    let expected = [
        ("Ada".to_owned(), "hello from Ada".to_owned()),
        ("Zoe".to_owned(), "hello from Zoe".to_owned()),
    ];
    let adas = until("Ada's app shows both messages", || {
        let kept = current(&owner, &organization);
        owner.follow(&kept).ok()?;
        let shown = shown(&owner, &kept, &plans);
        (shown.len() == 2).then_some(shown)
    });
    assert_eq!(adas, expected);
    let zoes = until("Zoe's app shows both messages", || {
        let kept = current(&joiner, &organization);
        joiner.follow(&kept).ok()?;
        let shown = shown(&joiner, &kept, &plans);
        (shown.len() == 2).then_some(shown)
    });
    assert_eq!(zoes, expected);

    Chatting {
        backend,
        owner,
        joiner,
        organization,
        plans,
        zoe,
    }
}

/// The scenario, end to end: Ada creates Harbor on this computer's backend,
/// invites Zoe, and admits her at the code both apps compute; both chat with
/// signed messages each app checks; Ada takes Zoe's message down, then
/// removes her, and Zoe's app is left with nothing of Harbor.
#[test]
#[ignore = "needs a debug dure-control-plane, Hmux and a disposable root"]
fn two_devices_create_invite_join_admit_and_chat_through_the_real_host() {
    let roots = Roots::checked();
    let Chatting {
        backend: _backend,
        owner,
        joiner,
        organization,
        plans,
        zoe,
        ..
    } = chatting(&roots);

    // Take down: Ada, an owner, takes Zoe's message down, named as her app
    // shows it. Neither app shows its words any more.
    let kept = current(&owner, &organization);
    let (_, zoes_message) = shown_messages(&owner, &kept, &plans)
        .into_iter()
        .find(|(_, message)| message.body == "hello from Zoe")
        .expect("Ada's app shows Zoe's message");
    let target = Target {
        author: zoes_message.author.clone(),
        client_id: zoes_message.client_id.clone(),
    };
    let client_id = fresh_client_id().unwrap();
    let seq = zoes_message.seq;
    let taken = owner
        .take_down(&kept, &plans, seq, None, &target, &client_id)
        .unwrap();
    eprintln!("qa: the host took the take-down: {:?}", taken.document);
    let without_zoes_words = |shown: &[(String, String)]| {
        shown
            .iter()
            .any(|(name, body)| name == "Ada" && body == "hello from Ada")
            && !shown.iter().any(|(_, body)| body == "hello from Zoe")
            && shown.iter().any(|(name, _)| name == "removed")
    };
    let adas = until("Ada's app no longer shows Zoe's words", || {
        let kept = current(&owner, &organization);
        let shown = shown(&owner, &kept, &plans);
        without_zoes_words(&shown).then_some(shown)
    });
    let zoes = until("Zoe's app no longer shows her words", || {
        let kept = current(&joiner, &organization);
        joiner.follow(&kept).ok()?;
        let shown = shown(&joiner, &kept, &plans);
        without_zoes_words(&shown).then_some(shown)
    });
    eprintln!("qa: after the take-down Ada's app shows {adas:?}, Zoe's {zoes:?}");
    // Taken down, a message shows in its place as removed, with nothing of
    // what it said, in either app.
    let removed_line = [
        ("Ada".to_owned(), "hello from Ada".to_owned()),
        ("removed".to_owned(), String::new()),
    ];
    assert_eq!(adas, removed_line);
    assert_eq!(zoes, removed_line);

    // Remove: Ada removes Zoe. Zoe's app, reading its log, finds her
    // removed and drops Harbor: its record, its keys and what it held.
    let zoes_team = roots.device("joiner").join("team");
    let held = files_under(&zoes_team);
    eprintln!("qa: Zoe's team files before the removal: {held:?}");
    let keys = |files: &[String]| {
        files
            .iter()
            .filter(|file| file.starts_with("qa-keys/"))
            .count()
    };
    assert!(
        keys(&held) > 0,
        "Zoe's keys are in her test keystore: {held:?}"
    );
    let kept = current(&owner, &organization);
    let principal = zoe.joined().principal.clone();
    let client_id = fresh_client_id().unwrap();
    let removed = owner
        .remove_member(&kept, principal, now_ms(), &client_id)
        .unwrap();
    eprintln!("qa: the host took the removal: {:?}", removed.document);
    until("Zoe's app finds her removed", || {
        match joiner.follow(&zoe) {
            Ok(Reading::Removed) => Some(()),
            Err(failed) if matches!(failed.error, ClientError::Removed) => Some(()),
            _ => None,
        }
    });
    assert!(
        joiner.organizations.find(&organization).unwrap().is_none(),
        "Zoe's app holds no Harbor"
    );
    let left = files_under(&zoes_team);
    eprintln!("qa: Zoe's team files after the removal: {left:?}");
    // Nothing of Harbor is left: no key, no record, no journal. Only the
    // lock of the app's records stays, which every app root has.
    assert_eq!(keys(&left), 0, "no key of Zoe's is left: {left:?}");
    assert_eq!(left, ["organizations/.lock"], "nothing of Harbor is left");
}

// --- the host restarts -------------------------------------------------------

use super::pending::Again;
use super::watch::{WatchNews, WatchStop};
use dure_team::id::PrincipalId;
use dure_team::identity::{LogHead, Membership as _};
use std::sync::Mutex;

impl Backend {
    /// The generation this backend's descriptor names.
    fn generation(&self, roots: &Roots) -> String {
        let descriptor = roots.dure_home.join("backend/control-plane.json");
        let text = std::fs::read_to_string(descriptor).unwrap();
        let served: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(
            served["processId"],
            json!(self.child.id()),
            "its descriptor"
        );
        served["generation"]
            .as_str()
            .expect("a generation")
            .to_owned()
    }

    /// Stops this backend, the one process it started and no other, with
    /// `signal`, and waits until it has ended.
    fn stop(&mut self, signal: &str) {
        let pid = self.child.id().to_string();
        let sent = Process::new("kill")
            .arg("-s")
            .arg(signal)
            .arg(&pid)
            .status();
        assert!(sent.unwrap().success(), "kill -s {signal} {pid}");
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                eprintln!("qa: the backend ended on {signal}: {status}");
                return;
            }
            assert!(Instant::now() < deadline, "the backend ended on {signal}");
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

/// What one device's watch told, each with when it came.
#[derive(Clone)]
struct Told(&'static str, Arc<Mutex<Vec<(Instant, WatchNews)>>>);

impl Told {
    fn new(whose: &'static str) -> Self {
        Self(whose, Arc::default())
    }

    fn hear(&self, news: WatchNews) {
        let said = match &news {
            WatchNews::KeyUse(_) => "a stream opened".to_owned(),
            WatchNews::Watched(page) => {
                format!("a page, gap {}, {} events", page.gap, page.events.len())
            }
            WatchNews::Silent => "the host's silence".to_owned(),
        };
        eprintln!("qa: {}'s watch: {said}", self.0);
        super::lock(&self.1).push((Instant::now(), news));
    }

    /// How long after `since` a stream first opened, if one did.
    fn opened_since(&self, since: Instant) -> Option<Duration> {
        super::lock(&self.1).iter().find_map(|(at, news)| {
            (*at >= since && matches!(news, WatchNews::KeyUse(_))).then(|| *at - since)
        })
    }

    /// Whether each page watched at `since` or later was a gap.
    fn gaps_since(&self, since: Instant) -> Vec<bool> {
        super::lock(&self.1)
            .iter()
            .filter(|(at, _)| *at >= since)
            .filter_map(|(_, news)| match news {
                WatchNews::Watched(page) => Some(page.gap),
                _ => None,
            })
            .collect()
    }

    /// Whether the host's silence was heard at `since` or later.
    fn silent_since(&self, since: Instant) -> bool {
        super::lock(&self.1)
            .iter()
            .any(|(at, news)| *at >= since && matches!(news, WatchNews::Silent))
    }

    /// Whether a page watched at `since` or later told of a message.
    fn posted_since(&self, since: Instant) -> bool {
        super::lock(&self.1).iter().any(|(at, news)| {
            *at >= since
                && matches!(news, WatchNews::Watched(page)
                    if page.events.iter().any(|event| format!("{event:?}").contains("Posted")))
        })
    }
}

/// Stops the watches when the scenario ends, also when it fails, so that
/// the threads that run them end.
struct Stops(Vec<WatchStop>);

impl Drop for Stops {
    fn drop(&mut self) {
        for stop in &self.0 {
            stop.stop();
        }
    }
}

/// The newest entry of the log `client` follows, once it read it again.
fn head(client: &DeviceClient, kept: &Kept) -> LogHead {
    until("the log reads", || client.follow(kept).ok());
    let followed = client.followed(kept).unwrap();
    let head = super::lock(&followed).log.head();
    head
}

/// Sends a post while the host cannot be reached: the app keeps it unsent.
fn post_unsent(client: &DeviceClient, kept: &Kept, conversation: &ResourceId, body: &str) {
    let command = Command::Post {
        conversation: conversation.clone(),
        thread: None,
        body: body.into(),
        mentions: Vec::new(),
        attachments: Vec::new(),
        client_id: fresh_client_id().unwrap(),
        signed: None,
    };
    match client.send_change(kept, command, None, None, now_ms()) {
        Err(failed) if matches!(failed.error, ClientError::NotSent(_)) => {}
        other => panic!("kept unsent while the host is down: {other:?}"),
    }
    assert_eq!(client.all_unsent(kept).unwrap().len(), 1, "one kept");
}

/// The number Ada's app computes for a join it answered whose random opened.
fn adas_number(owner: &DeviceClient, organization: &OrgId, joiner: &PrincipalId) -> Option<String> {
    let kept = current(owner, organization);
    owner.follow(&kept).ok()?;
    let waiting = join_record::pending(owner, &kept).ok()?;
    let join = waiting
        .into_iter()
        .find(|join| join.request.statement.principal == *joiner)?;
    let revealed = join.random?;
    let host = host_fingerprint(&kept.joined().host.fingerprint).ok()?;
    let code = join_record::answered_by(&kept, joiner, now_ms())?
        .admitted(revealed)?
        .code(revealed, &host, organization, &kept.joined().root_key)?;
    Some(code.to_string())
}

/// What one restart must leave as it was: the log both apps follow, what
/// each shows of plans, and Kai's join, waiting with its number.
#[derive(Debug, PartialEq)]
struct AsItWas {
    heads: [LogHead; 2],
    shown: [Vec<(String, String)>; 2],
    kais_number: Option<String>,
    adas_number_for_kai: Option<String>,
}

/// With Ada and Zoe mid-chat, a take-down done and Kai's join waiting, the
/// host's backend stops (TERM, then KILL) and starts again on the same home,
/// as the app starts it. Each time:
/// 1. both apps reach Harbor again by themselves, and their watches come
///    back on their own;
/// 2. a post sent while the host was down is kept unsent, then sent once, and
///    nothing is lost or shown twice;
/// 3. each watch goes on from its cursor, with no gap;
/// 4. the log, the take-down and, the last time, a freeze are as they were;
/// 5. Kai's join still waits, with the same number on both sides.
///
/// How long each app took to reach the host again is printed (`qa:`).
#[test]
#[ignore = "needs a debug dure-control-plane, Hmux and a disposable root"]
fn two_devices_go_on_through_host_restarts() {
    let roots = Roots::checked();
    let Chatting {
        mut backend,
        owner,
        joiner,
        organization,
        plans,
        zoe,
    } = chatting(&roots);
    let relay = tauri::async_runtime::block_on(hub().status())
        .unwrap()
        .relay
        .endpoint
        .expect("the hub's relay");

    // Ada takes Zoe's message down.
    let kept = current(&owner, &organization);
    let (_, zoes_message) = shown_messages(&owner, &kept, &plans)
        .into_iter()
        .find(|(_, message)| message.body == "hello from Zoe")
        .expect("Ada's app shows Zoe's message");
    let target = Target {
        author: zoes_message.author.clone(),
        client_id: zoes_message.client_id.clone(),
    };
    owner
        .take_down(
            &kept,
            &plans,
            zoes_message.seq,
            None,
            &target,
            &fresh_client_id().unwrap(),
        )
        .unwrap();

    // Kai asks to join; Ada's app answers, Kai's reveals, and nobody admits.
    let draft = InviteDraft {
        role: RoleName::new(role::ORGANIZATION_MEMBER).unwrap(),
        conversations: Vec::new(),
        expires_at_ms: now_ms() + 60 * 60 * 1_000,
    };
    let kept = current(&owner, &organization);
    let invited = owner
        .with_sealed_state(&kept, |state| {
            join_record::invite(&owner, &kept, state, "Ada", draft, now_ms())
        })
        .unwrap()
        .unwrap();
    let kai = device(&roots, "kai");
    let kai_joins = JoinState::default();
    let record = join::start(&kai, &join::Hub, &kai_joins, &invited.link, "Kai", now_ms()).unwrap();
    let kai_join = record.id().to_owned();
    let answers = Sent::default();
    until("Ada's app answers Kai's join", || {
        let kept = current(&owner, &organization);
        owner.follow(&kept).ok()?;
        let waiting = join_record::pending(&owner, &kept).ok()?;
        let devices = owner.devices(&kept).ok()?;
        owner
            .with_sealed_state(&kept, |state| {
                let now = now_ms();
                join_record::answer_all(&owner, &kept, state.log, &devices, &waiting, &answers, now)
            })
            .ok()?
            .ok()?;
        (!waiting.is_empty()).then_some(())
    });
    let kai_principal = until("Kai's app holds the answer and revealed", || {
        join::step(&kai, &kai_joins, &kai_join, now_ms()).ok()?;
        let record = kai.organizations.find_joining(&kai_join).ok()?;
        match &record.joining().stage {
            Stage::Answered {
                named,
                revealed: true,
                ..
            } => Some(named.principal.clone()),
            _ => None,
        }
    });

    let as_it_is = |owner: &DeviceClient, joiner: &DeviceClient| {
        let ada = current(owner, &organization);
        let zoe = current(joiner, &organization);
        AsItWas {
            heads: [head(owner, &ada), head(joiner, &zoe)],
            shown: [shown(owner, &ada, &plans), shown(joiner, &zoe, &plans)],
            kais_number: kai
                .organizations
                .find_joining(&kai_join)
                .unwrap()
                .joining()
                .code()
                .map(|code| code.to_string()),
            adas_number_for_kai: until("Ada's app computes Kai's number", || {
                adas_number(owner, &organization, &kai_principal).map(Some)
            }),
        }
    };

    let (adas, zoes) = (Told::new("Ada"), Told::new("Zoe"));
    let stops = [WatchStop::default(), WatchStop::default()];
    std::thread::scope(|scope| {
        let _stopping = Stops(stops.to_vec());
        for (client, stop, told) in [(&owner, &stops[0], &adas), (&joiner, &stops[1], &zoes)] {
            let kept = current(client, &organization);
            scope.spawn(move || client.watch(&kept, stop, &mut |news| told.hear(news)));
        }
        let start = Instant::now();
        until("both watches are on", || {
            let on = |told: &Told| !told.gaps_since(start).is_empty();
            (on(&adas) && on(&zoes)).then_some(())
        });

        let mut sent = 0;
        for (signal, freezes) in [("TERM", false), ("KILL", false), ("KILL", true)] {
            if freezes {
                let freeze = json!({ "schemaVersion": 1, "organizationId": organization });
                tauri::async_runtime::block_on(hub().team("phone_hub.team_freeze", freeze))
                    .unwrap();
            } else {
                sent += 1;
                let ada = current(&owner, &organization);
                post(&owner, &ada, &plans, &format!("Ada before {signal} {sent}"));
            }
            until("both apps show what was sent", || {
                let ada = current(&owner, &organization);
                let zoe = current(&joiner, &organization);
                (shown(&owner, &ada, &plans) == shown(&joiner, &zoe, &plans)).then_some(())
            });
            let before = as_it_is(&owner, &joiner);
            let listed = tauri::async_runtime::block_on(hub().team_list()).unwrap();

            let generation = backend.generation(&roots);
            backend.stop(signal);
            let unsent = format!("Zoe while down {signal} {sent}");
            if !freezes {
                post_unsent(&joiner, &zoe, &plans, &unsent);
            }
            // From here on, every time is counted from the restart.
            let served = Instant::now();
            backend = Backend::serve(&roots, Some(&generation));
            let status = tauri::async_runtime::block_on(hub().status()).unwrap();
            eprintln!(
                "qa: after {signal}: the backend serves and hosts its hub in {:?}",
                served.elapsed()
            );
            assert_eq!(
                status.relay.endpoint.as_deref(),
                Some(relay.as_str()),
                "{signal}"
            );

            // 1: each watch comes back by itself.
            let ada_back = until("Ada's watch is back", || adas.opened_since(served));
            let zoe_back = until("Zoe's watch is back", || zoes.opened_since(served));
            let queried = until("Zoe's app reads Harbor again", || {
                joiner
                    .conversations(&zoe, None, 50)
                    .ok()
                    .map(|_| served.elapsed())
            });
            eprintln!(
                "qa: after {signal}: Ada's watch back in {ada_back:?}, Zoe's in {zoe_back:?}, \
                 Zoe's first read in {queried:?}"
            );

            // 3: from its cursor: no page since is a gap.
            let gapless = |told: &Told| !told.gaps_since(served).contains(&true);
            assert!(gapless(&adas) && gapless(&zoes), "{signal}: no gap");
            assert!(
                !adas.silent_since(served) && !zoes.silent_since(served),
                "{signal}"
            );

            // 4 and 5: as it was.
            let after = as_it_is(&owner, &joiner);
            if freezes {
                assert_eq!(after, before, "{signal}: frozen, nothing moved");
                let again = tauri::async_runtime::block_on(hub().team_list()).unwrap();
                assert_eq!(again, listed, "{signal}: the host lists Harbor as it did");
                let row = again
                    .iter()
                    .find(|row| row["organizationId"] == json!(organization));
                let row = row.expect("Harbor is listed");
                assert_eq!(row["state"], "frozen");
                assert_eq!(row["freeze"], 1);
                let refused = joiner.send_change(
                    &zoe,
                    Command::Post {
                        conversation: plans.clone(),
                        thread: None,
                        body: "while frozen".into(),
                        mentions: Vec::new(),
                        attachments: Vec::new(),
                        client_id: fresh_client_id().unwrap(),
                        signed: None,
                    },
                    None,
                    None,
                    now_ms(),
                );
                // Refused by the host; the app keeps it to send once the
                // organization is open again.
                let refused = refused.expect_err("refused while frozen");
                let document = match &refused.error {
                    ClientError::NotSent(error) => match error.as_ref() {
                        ClientError::Refused(document) => document,
                        _ => panic!("refused while frozen: {refused:?}"),
                    },
                    ClientError::Refused(document) => document,
                    _ => panic!("refused while frozen: {refused:?}"),
                };
                assert_eq!(document["refused"], "frozen", "{document}");
                continue;
            }
            // 2: what Zoe's app kept goes once.
            let again: Again = until("Zoe's app sends what it kept", || {
                let again = joiner.send_all_again(&zoe, &[]).ok()?;
                (again.answered == 1).then_some(again)
            });
            assert_eq!(again.refused.len() + again.unsent, 0, "{again:?}");
            assert!(joiner.all_unsent(&zoe).unwrap().is_empty());
            assert_eq!(joiner.send_all_again(&zoe, &[]).unwrap(), Again::default());
            until("Ada's watch tells of Zoe's post", || {
                adas.posted_since(served).then_some(())
            });
            assert!(
                gapless(&adas) && gapless(&zoes),
                "{signal}: no gap, also with the post"
            );
            let mut expected = before;
            for shown in &mut expected.shown {
                shown.push(("Zoe".into(), unsent.clone()));
            }
            let after = until("both apps show Zoe's post once", || {
                let after = as_it_is(&owner, &joiner);
                (after.shown == expected.shown).then_some(after)
            });
            assert_eq!(after, expected, "{signal}");
        }
    });
}

// --- the computer restarts ---------------------------------------------------

use dure_phone_hub::app_host::{self, AppFacts, BackendStatus, Decision, Home};

/// macOS may give the volume of `DURE_HOME` another device number when the
/// computer starts again. The backend that starts then has its phones back at
/// the relay with nobody opening Settings, and this app decides to attach to
/// it: the folder is the one it was.
#[test]
#[ignore = "needs a debug dure-control-plane, Hmux and a disposable root"]
fn phones_are_reached_again_after_a_restart_renumbers_the_volume() {
    let roots = Roots::checked();
    let relay = relay().to_string();
    let mut backend = Backend::start(&roots);
    let on = tauri::async_runtime::block_on(hub().enable(&relay)).unwrap();
    until("the phones' hub is at the relay", registered);
    let generation = backend.generation(&roots);
    backend.stop("TERM");

    let record = roots.dure_home.join("phone-hub/hub-autostart.json");
    let mut said: Value = serde_json::from_slice(&std::fs::read(&record).unwrap()).unwrap();
    let device = said["home"]["device"].as_u64().unwrap();
    said["home"]["device"] = json!(device.wrapping_add(1));
    // In place: it stays readable by its owner alone, as it was written.
    std::fs::write(&record, said.to_string()).unwrap();

    let _restarted = Backend::serve(&roots, Some(&generation));
    let (hub, endpoint) = until("the phones' hub is at the relay again", registered);
    assert_eq!(hub.home, Home::Hosted);
    assert_eq!(endpoint, Some(relay));
    assert_eq!(hub.server_id, on.hub.server_id);
    let app = AppFacts {
        channel: "stable".into(),
        stable: true,
        handed_over: true,
        ..AppFacts::default()
    };
    let decided = app_host::decide(&app, &app_host::BackendHub::Status(hub));
    assert_eq!(decided, Decision::Attach);
}

/// The hub as it says it is and the relay it is at, once it is registered.
fn registered() -> Option<(BackendStatus, Option<String>)> {
    let status = tauri::async_runtime::block_on(hub().status()).ok()?;
    let endpoint = status.relay.endpoint;
    status.relay.registered.then_some((status.hub, endpoint))
}
