//! hebbianai/dure#1252: a backend update starts a control plane of another
//! build, whose host runs another Claude Agent SDK pin. Every new Query binds
//! on the updated build's own host, while the Queries an earlier build's host
//! runs are still reached there until that host runs nothing and exits.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::CStr;
use std::fs;
use std::io::{Read, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use dure_app_sqlite::SqliteDomainStore;
use dure_control_plane::agent_conversation::AgentConversationService;
use dure_control_plane::agent_conversation_api::{
    AgentConversationApi, AgentConversationRuntimeRegistry, START_TURN_OPERATION,
};
use dure_control_plane::claude_conversation_host::{
    ClaudeConversationAttachmentReceiptV1, ClaudeConversationAttachmentV1, ClaudeConversationHost,
    ClaudeConversationHostErrorV1, ClaudeConversationProcessBindingV1,
};
use dure_control_plane::claude_sdk_host_client::ClaudeDch1ProviderRetirementPhase;
use dure_control_plane::claude_sdk_host_supervisor::ClaudeSdkHostSupervisorConfiguration;
use hmux_client::{
    LocalProcessGenerationStatus, ProcessDescriptor, exact_local_process_generation,
    probe_local_process_generation,
};

use super::{binding, seed, start_turn_intent, wait_for_assistant};

/// The one lease name builds from before keyed leases read and wrote.
const LEGACY_RECORD: &str = "current-host.json";

/// One backend's host state, shared by the control planes of successive
/// builds, as a backend update leaves it.
struct BuildUpdate {
    node: PathBuf,
    temporary: tempfile::TempDir,
    state_root: PathBuf,
    runtime_root: PathBuf,
    store: Arc<SqliteDomainStore>,
    service: Arc<AgentConversationService<SqliteDomainStore>>,
    /// Every host this test saw, stopped when it ends however it ends.
    hosts: Mutex<Vec<ProcessDescriptor>>,
}

/// One build's control plane.
struct Controller {
    registry: Arc<AgentConversationRuntimeRegistry>,
    host: ClaudeConversationHost<SqliteDomainStore>,
}

impl BuildUpdate {
    async fn new(node: PathBuf) -> Self {
        let temporary = tempfile::Builder::new()
            .prefix("dure-claude-update-")
            .tempdir_in("/tmp")
            .unwrap();
        fs::set_permissions(temporary.path(), fs::Permissions::from_mode(0o700)).unwrap();
        let state_root = temporary.path().join("host-state");
        let runtime_root = temporary.path().join("runtime");
        for directory in [&state_root, &runtime_root] {
            fs::create_dir(directory).unwrap();
            fs::set_permissions(directory, fs::Permissions::from_mode(0o700)).unwrap();
        }
        let store = Arc::new(
            SqliteDomainStore::open(temporary.path().join("timeline.sqlite3"))
                .await
                .unwrap(),
        );
        seed(&store, temporary.path()).await;
        let service = Arc::new(AgentConversationService::new(Arc::clone(&store)));
        Self {
            node,
            temporary,
            state_root,
            runtime_root,
            store,
            service,
            hosts: Mutex::new(Vec::new()),
        }
    }

    async fn with_pinned_node() -> Self {
        let node = PathBuf::from(std::env::var_os("DURE_NODE_BIN").expect("DURE_NODE_BIN"))
            .canonicalize()
            .unwrap();
        Self::new(node).await
    }

    /// A build whose host entrypoint lives at its own path, as each installed
    /// build's does, serving the fixture host.
    fn build(&self, name: &str) -> PathBuf {
        let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/claude-conversation-host-fixture.mjs")
            .canonicalize()
            .unwrap();
        self.entrypoint(
            name,
            &format!("await import(\"file://{}\");\n", fixture.display()),
        )
    }

    /// A build whose host dies before it is ready.
    fn broken_build(&self, name: &str) -> PathBuf {
        self.entrypoint(name, "process.exit(7);\n")
    }

    fn entrypoint(&self, name: &str, source: &str) -> PathBuf {
        let directory = self.temporary.path().join(name);
        fs::create_dir(&directory).unwrap();
        let entrypoint = directory.join("shared-sdk-host-entrypoint.mjs");
        fs::write(&entrypoint, source).unwrap();
        fs::set_permissions(&entrypoint, fs::Permissions::from_mode(0o600)).unwrap();
        entrypoint
    }

    fn controller(&self, entrypoint: &Path, generation: &str) -> Controller {
        let registry = Arc::new(AgentConversationRuntimeRegistry::default());
        let host = ClaudeConversationHost::new(
            ClaudeSdkHostSupervisorConfiguration::new(
                &self.node,
                entrypoint,
                &self.state_root,
                &self.runtime_root,
                format!("host-{generation}"),
                Vec::new(),
            )
            .unwrap(),
            format!("client-{generation}"),
            Arc::clone(&self.service),
            Arc::clone(&registry),
        )
        .unwrap();
        Controller { registry, host }
    }

    /// Attaches a Query some host may already run, as a restarted control
    /// plane reattaches a Run whose relay a host already took.
    async fn attach(
        &self,
        controller: &Controller,
        index: usize,
    ) -> Result<ClaudeConversationAttachmentReceiptV1, ClaudeConversationHostErrorV1> {
        self.attach_with(controller, index, None).await
    }

    /// Starts a new Query, whose relay still waits for its first host. The
    /// fixture host never dials the relay.
    async fn launch(
        &self,
        controller: &Controller,
        index: usize,
    ) -> Result<ClaudeConversationAttachmentReceiptV1, ClaudeConversationHostErrorV1> {
        let relay = ClaudeConversationProcessBindingV1 {
            relay_capability: "0".repeat(64),
            relay_endpoint: self.temporary.path().join(format!("relay-{index}.sock")),
        };
        self.attach_with(controller, index, Some(relay)).await
    }

    async fn attach_with(
        &self,
        controller: &Controller,
        index: usize,
        process: Option<ClaudeConversationProcessBindingV1>,
    ) -> Result<ClaudeConversationAttachmentReceiptV1, ClaudeConversationHostErrorV1> {
        let receipt = controller
            .host
            .attach(ClaudeConversationAttachmentV1 {
                binding: binding(index),
                cwd: self.temporary.path().to_path_buf(),
                launch_settings: Default::default(),
                environment: BTreeMap::new(),
                permission_mode: dure_app::ProviderPermissionModeV1::Default,
                model: None,
                effort: None,
                process,
                relay_id: format!("relay-claude-shared-{index}"),
                replacement_authority: None,
                conversation_observer: None,
            })
            .await?;
        let process = exact_local_process_generation(receipt.host_process_id).unwrap();
        let mut hosts = self.hosts.lock().unwrap();
        if !hosts.contains(&process) {
            hosts.push(process);
        }
        Ok(receipt)
    }

    /// Sends one input and waits until the Query answers it.
    async fn converse(&self, controller: &Controller, index: usize, suffix: &str) {
        let api =
            AgentConversationApi::new(Arc::clone(&self.service), Arc::clone(&controller.registry));
        let response = api
            .dispatch(
                START_TURN_OPERATION,
                &start_turn_intent(index, suffix, &format!("input {suffix}")),
            )
            .await
            .unwrap()
            .unwrap();
        assert_eq!(response["receipt"]["state"], "accepted");
        wait_for_assistant(&self.service, index).await;
    }

    /// The lease names in the host state directory.
    fn records(&self) -> BTreeSet<String> {
        fs::read_dir(&self.state_root)
            .unwrap()
            .filter_map(|entry| entry.unwrap().file_name().into_string().ok())
            .filter(|name| {
                name == LEGACY_RECORD || name.starts_with("host-") && name.ends_with(".json")
            })
            .collect()
    }

    /// The endpoint a lease names.
    fn endpoint(&self, record: &str) -> PathBuf {
        let lease: serde_json::Value =
            serde_json::from_slice(&fs::read(self.state_root.join(record)).unwrap()).unwrap();
        PathBuf::from(lease["endpoint"].as_str().unwrap())
    }

    /// The one build-keyed lease there, as a build launching its first host
    /// leaves it.
    fn keyed_record(&self) -> String {
        let records = self
            .records()
            .into_iter()
            .filter(|record| record != LEGACY_RECORD)
            .collect::<Vec<_>>();
        assert_eq!(records.len(), 1, "{records:?}");
        records.into_iter().next().unwrap()
    }

    async fn wait_until_exited(&self, process_id: u32) {
        let process = self.recorded(process_id);
        let deadline = Instant::now() + Duration::from_secs(5);
        while is_live(&process) {
            assert!(
                Instant::now() < deadline,
                "host {process_id} outlived its last Query"
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    fn is_live(&self, process_id: u32) -> bool {
        is_live(&self.recorded(process_id))
    }

    fn recorded(&self, process_id: u32) -> ProcessDescriptor {
        self.hosts
            .lock()
            .unwrap()
            .iter()
            .find(|process| process.process_id == process_id)
            .cloned()
            .unwrap()
    }

    async fn finish(self) {
        self.store.close().await;
    }
}

impl Drop for BuildUpdate {
    /// Stops each host this test started, by its exact process generation.
    fn drop(&mut self) {
        let hosts = std::mem::take(&mut *self.hosts.lock().unwrap_or_else(|e| e.into_inner()));
        for process in hosts {
            if is_live(&process) {
                // SAFETY: the exact generation was live a moment ago; SIGTERM
                // lets the host close its server and state directory.
                unsafe { libc::kill(process.process_id as libc::pid_t, libc::SIGTERM) };
            }
        }
    }
}

/// Another client attached to an earlier build's host, as the earlier control
/// plane still is while an activation overlaps. The host takes one client at a
/// time, so the updated control plane cannot reach it meanwhile.
struct HostHold {
    /// Open while held: the host serves only this client.
    _client: UnixStream,
}

impl HostHold {
    /// Waits until the host takes this client once the one before it left.
    async fn take(update: &BuildUpdate, record: &str) -> Self {
        let lease: serde_json::Value =
            serde_json::from_slice(&fs::read(update.state_root.join(record)).unwrap()).unwrap();
        let attach = serde_json::json!({
            "capability": lease["capability"],
            "clientGeneration": "client-holder",
            "cursors": {},
            "hostGeneration": lease["hostGeneration"],
            "kind": "attach",
            "requestSequence": 1,
        });
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let mut stream = UnixStream::connect(lease["endpoint"].as_str().unwrap()).unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let body = serde_json::to_vec(&attach).unwrap();
            let mut frame = b"DCH1".to_vec();
            frame.extend_from_slice(&u32::try_from(body.len()).unwrap().to_be_bytes());
            frame.extend_from_slice(&body);
            stream.write_all(&frame).unwrap();
            if read_frame(&mut stream).is_some_and(|response| response["ok"] == true) {
                return Self { _client: stream };
            }
            assert!(
                Instant::now() < deadline,
                "the earlier host never took another client"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }
}

fn read_frame(stream: &mut UnixStream) -> Option<serde_json::Value> {
    let mut header = [0_u8; 8];
    stream.read_exact(&mut header).ok()?;
    let length = u32::from_be_bytes(header[4..].try_into().unwrap());
    let mut body = vec![0_u8; usize::try_from(length).unwrap()];
    stream.read_exact(&mut body).ok()?;
    serde_json::from_slice(&body).ok()
}

/// The updated control plane's first contact with an earlier build's host.
/// The earlier control plane's connection closes in its own time and the host
/// takes one client at a time, so this retries as the runtime would.
async fn eventually<T, F>(operation: impl Fn() -> F) -> T
where
    F: Future<Output = Result<T, ClaudeConversationHostErrorV1>>,
{
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        match operation().await {
            Ok(value) => return value,
            Err(error) => assert!(Instant::now() < deadline, "{}", error.reason()),
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

fn is_live(process: &ProcessDescriptor) -> bool {
    probe_local_process_generation(process).unwrap() == LocalProcessGenerationStatus::Live
}

/// Shuts this process's own connections to the host listening at `endpoint`,
/// as a dropped socket would, while that host process lives on.
fn drop_connections_to(endpoint: &Path) -> usize {
    let mut dropped = 0;
    for descriptor in 0..4096 {
        // SAFETY: an all-zero sockaddr_un is a valid empty address.
        let mut address: libc::sockaddr_un = unsafe { std::mem::zeroed() };
        let mut length = std::mem::size_of::<libc::sockaddr_un>() as libc::socklen_t;
        // SAFETY: getpeername writes at most `length` bytes into `address`.
        let named =
            unsafe { libc::getpeername(descriptor, (&raw mut address).cast(), &raw mut length) };
        if named != 0 || i32::from(address.sun_family) != libc::AF_UNIX {
            continue;
        }
        // SAFETY: sun_path is plain bytes however the platform types c_char.
        let path = unsafe {
            std::slice::from_raw_parts(
                address.sun_path.as_ptr().cast::<u8>(),
                address.sun_path.len(),
            )
        };
        let peer = CStr::from_bytes_until_nul(path).map_or(path, CStr::to_bytes);
        if peer == endpoint.as_os_str().as_bytes() {
            // SAFETY: shutting down a connected socket this process owns.
            unsafe { libc::shutdown(descriptor, libc::SHUT_RDWR) };
            dropped += 1;
        }
    }
    dropped
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires the channel-pinned Node executable and Claude driver dependencies"]
async fn an_updated_build_binds_new_queries_on_its_own_host() {
    let update = BuildUpdate::with_pinned_node().await;
    let earlier = update.controller(&update.build("earlier"), "earlier-build");
    let running = update.attach(&earlier, 2).await.unwrap();
    let earlier_host = running.host_process_id;
    // The earlier control plane exits; its host keeps the Query.
    drop(earlier);
    assert!(update.is_live(earlier_host));

    let updated = update.controller(&update.build("updated"), "updated-build");
    let adopted = eventually(|| update.attach(&updated, 2)).await;
    assert_eq!(adopted.identity, running.identity);
    assert_eq!(
        adopted.host_process_id, earlier_host,
        "the running Query stays on the host that runs it"
    );
    let fresh = update.attach(&updated, 4).await.unwrap();
    assert_ne!(
        fresh.host_process_id, earlier_host,
        "a new Query never binds on another build's host"
    );
    assert_eq!(updated.host.host_launch_count().unwrap(), 1);

    // Input still reaches the Query on the earlier build's host.
    update.converse(&updated, 2, "after-update").await;

    // Once it runs nothing, the earlier build's host is let go at the next
    // attach and exits by itself.
    updated
        .host
        .retire(&binding(2), &running.identity, None)
        .await
        .unwrap();
    let reattached = update.attach(&updated, 4).await.unwrap();
    assert_eq!(reattached.host_process_id, fresh.host_process_id);
    update.wait_until_exited(earlier_host).await;

    drop(updated);
    update.finish().await;
}

/// A build from before keyed leases published its host under the legacy name
/// only, and adopts whatever live host that name gives for every Query. An
/// update still reaches the Queries of the host it names; this build never
/// writes it, so a rolled-back build finds no newer host there and launches
/// its own.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires the channel-pinned Node executable and Claude driver dependencies"]
async fn the_legacy_lease_is_read_for_an_update_and_never_written_for_a_rollback() {
    let update = BuildUpdate::with_pinned_node().await;
    let pre_fix = update.controller(&update.build("pre-fix"), "pre-fix-build");
    let running = update.attach(&pre_fix, 2).await.unwrap();
    let pre_fix_host = running.host_process_id;
    drop(pre_fix);
    assert_eq!(
        update.records(),
        BTreeSet::from([update.keyed_record()]),
        "a build never names its host under the legacy lease"
    );
    fs::rename(
        update.state_root.join(update.keyed_record()),
        update.state_root.join(LEGACY_RECORD),
    )
    .unwrap();
    let pre_fix_endpoint = update.endpoint(LEGACY_RECORD);

    let updated = update.controller(&update.build("updated"), "updated-build");
    let adopted = eventually(|| update.attach(&updated, 2)).await;
    assert_eq!(adopted.host_process_id, pre_fix_host);
    let fresh = update.attach(&updated, 4).await.unwrap();
    assert_ne!(fresh.host_process_id, pre_fix_host);
    assert_eq!(update.endpoint(LEGACY_RECORD), pre_fix_endpoint);
    let own_record = update
        .records()
        .into_iter()
        .find(|record| record != LEGACY_RECORD)
        .unwrap();

    updated
        .host
        .retire(&binding(2), &running.identity, None)
        .await
        .unwrap();
    update.attach(&updated, 4).await.unwrap();
    update.wait_until_exited(pre_fix_host).await;
    // The next survey removes the lease of the host that is gone.
    update.attach(&updated, 4).await.unwrap();
    assert_eq!(update.records(), BTreeSet::from([own_record]));

    drop(updated);
    update.finish().await;
}

/// The earlier build retired a Query for a replacement whose target it bound
/// on its own host, and was updated before it committed that replacement.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires the channel-pinned Node executable and Claude driver dependencies"]
async fn a_replacement_commit_reaches_a_target_on_an_earlier_builds_host() {
    let update = BuildUpdate::with_pinned_node().await;
    let earlier = update.controller(&update.build("earlier"), "earlier-build");
    let source = update.attach(&earlier, 2).await.unwrap();
    let target = update.attach(&earlier, 4).await.unwrap();
    let authority = earlier
        .host
        .retire(&binding(2), &source.identity, Some(&target.identity))
        .await
        .unwrap();
    drop(earlier);

    let updated = update.controller(&update.build("updated"), "updated-build");
    let committed = eventually(|| {
        updated
            .host
            .commit_replacement(&authority, &target.identity)
    })
    .await;
    assert_eq!(
        committed.phase,
        ClaudeDch1ProviderRetirementPhase::TargetBound
    );
    assert_eq!(committed.allowed_target.as_ref(), Some(&target.identity));
    assert_eq!(updated.host.host_launch_count().unwrap(), 0);

    drop(updated);
    update.finish().await;
}

/// The updated build's own host cannot start. The Queries an earlier build's
/// host runs are still attached, reached and retired there; only a new Query
/// needs this build's host, and says why it has none.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires the channel-pinned Node executable and Claude driver dependencies"]
async fn an_earlier_host_serves_its_queries_while_this_builds_host_cannot_start() {
    let update = BuildUpdate::with_pinned_node().await;
    let earlier = update.controller(&update.build("earlier"), "earlier-build");
    let running = update.attach(&earlier, 2).await.unwrap();
    drop(earlier);

    let broken = update.controller(&update.broken_build("broken"), "broken-build");
    let adopted = eventually(|| update.attach(&broken, 2)).await;
    assert_eq!(adopted.host_process_id, running.host_process_id);
    update.converse(&broken, 2, "without-own-host").await;
    assert_eq!(broken.host.host_launch_count().unwrap(), 0);

    let error = update.attach(&broken, 4).await.unwrap_err();
    assert_eq!(error.reason(), "supervisor_host_exited_before_ready");
    broken
        .host
        .retire(&binding(2), &running.identity, None)
        .await
        .unwrap();

    drop(broken);
    update.finish().await;
}

/// The connection to an earlier build's host drops while its process lives.
/// Its Query is attached again over a new connection, never bound a second
/// time on this build's host.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires the channel-pinned Node executable and Claude driver dependencies"]
async fn a_dropped_connection_to_an_earlier_host_is_reconnected_not_released() {
    let update = BuildUpdate::with_pinned_node().await;
    let earlier = update.controller(&update.build("earlier"), "earlier-build");
    let running = update.attach(&earlier, 2).await.unwrap();
    let earlier_host = running.host_process_id;
    drop(earlier);
    let earlier_endpoint = update.endpoint(&update.keyed_record());

    let updated = update.controller(&update.build("updated"), "updated-build");
    let adopted = eventually(|| update.attach(&updated, 2)).await;
    assert_eq!(adopted.host_process_id, earlier_host);
    update.attach(&updated, 4).await.unwrap();
    assert_eq!(drop_connections_to(&earlier_endpoint), 1);
    assert!(update.is_live(earlier_host));

    // Until the host answers again, attaching fails rather than binding the
    // Query here.
    let reattached = eventually(|| update.attach(&updated, 2)).await;
    assert_eq!(reattached.host_process_id, earlier_host);
    update.converse(&updated, 2, "after-reconnect").await;

    drop(updated);
    update.finish().await;
}

/// An earlier build's host answers no one else while another client holds it.
/// A new Chat still starts on this build's host at once; only the Query that
/// host may run waits for it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires the channel-pinned Node executable and Claude driver dependencies"]
async fn a_new_query_starts_on_this_builds_host_while_an_earlier_host_cannot_be_reached() {
    let update = BuildUpdate::with_pinned_node().await;
    let earlier = update.controller(&update.build("earlier"), "earlier-build");
    let running = update.attach(&earlier, 2).await.unwrap();
    let earlier_host = running.host_process_id;
    drop(earlier);
    let hold = HostHold::take(&update, &update.keyed_record()).await;

    let updated = update.controller(&update.build("updated"), "updated-build");
    let fresh = update.launch(&updated, 4).await.unwrap();
    assert_ne!(fresh.host_process_id, earlier_host);
    assert_eq!(updated.host.host_launch_count().unwrap(), 1);
    update
        .converse(&updated, 4, "beside-an-unreachable-host")
        .await;
    let error = update.attach(&updated, 2).await.unwrap_err();
    assert_eq!(error.reason(), "predecessor_host_unreachable");

    // Once the host answers again, its Query is adopted there.
    drop(hold);
    let adopted = eventually(|| update.attach(&updated, 2)).await;
    assert_eq!(adopted.host_process_id, earlier_host);

    drop(updated);
    update.finish().await;
}

/// A lease this build cannot read may name a live host that runs any Query a
/// host already took. Those wait for it; a new Query still starts on this
/// build's host, which here fails to start for its own reason.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unreadable_lease_holds_back_only_queries_a_host_may_run() {
    let update = BuildUpdate::new(PathBuf::from("/bin/sh").canonicalize().unwrap()).await;
    let lease = update.state_root.join("host-00000000000000ff.json");
    fs::write(&lease, b"{\"schemaVersion\":2}\n").unwrap();
    fs::set_permissions(&lease, fs::Permissions::from_mode(0o600)).unwrap();
    let updated = update.controller(&update.broken_build("updated"), "updated-build");

    let error = update.attach(&updated, 2).await.unwrap_err();
    assert_eq!(error.reason(), "predecessor_host_unreachable");
    let error = update.launch(&updated, 4).await.unwrap_err();
    assert_eq!(error.reason(), "supervisor_host_exited_before_ready");

    drop(updated);
    update.finish().await;
}
