//! The watch over a real store, a scripted pass and a recorded push service.

#[path = "watch_chat_tests.rs"]
mod chats;

#[path = "watch_live_states_tests.rs"]
mod live_states;

use super::*;
use crate::host_pass::HostPass;
use crate::host_pass::tests::{FakeHosts, OTHER, RECOVERING, probed};
use crate::phone_hub::local_box::NudgedConversations;
use crate::phone_hub::test_support::{attach_as, operation, relay, turn_on};
use crate::phone_hub::{ALERT, ALERT_TOLD, DISABLE, PhoneHubService};
use base64::Engine as _;
use dure_app::{
    AGENT_SPAWN_SCHEMA_VERSION_V1, AgentExecutionProfileV1, AgentNativeTurnFailureV1,
    AgentRecoveryStopV1, AgentSpawnAuthorityV1, AgentSpawnJournalEventBodyV1,
    AgentSpawnJournalEventV1, AgentSpawnJournalStore as _, AgentSpawnLaunchPlanV1,
    AgentSpawnParentAgentV1, AgentSpawnPermissionModeV1, AgentSpawnPlanDraftV1,
    AgentSpawnPreviewRequestV1, AgentSpawnRuntimePlanV1, AgentSpawnWorktreePolicyV1,
    AgentTurnFailureReasonV1, CapabilityIdV1, ChildResultNotifyV1, ChildResultPolicyV1,
    ContributionIdV2, DELEGATE_ONCE_SCHEMA_VERSION_V1, DelegateOnceRequestV1,
    DelegateOnceSessionBindingRequestV1, DelegateOnceTaskSpecV1, OperationEventIdV1, OperationIdV1,
    ProjectIdV1, ProviderIdV1, ProviderRecoveryPolicyPutV1, ProviderRecoveryStore as _,
    RuntimeKindIdV1, WorkflowCoordinatorBindingV1, WorkflowSessionGenerationV1, WorkflowStore as _,
    WorkspaceIdV1, create_agent_spawn_plan_v1,
};
use dure_hub_protocol::background_work::HubAgentBackgroundWorkResult;
use dure_hub_protocol::catalog::SessionPresentation;
use dure_hub_protocol::conversation::{
    AgentPromptState, ConversationRefusal, HubAgentPromptResult, HubConversationImageResult,
    HubConversationTranscriptResult,
};
use dure_hub_protocol::push::{ApnsEnvironment, PushLanguage, PushPreference, PushSubscription};
use dure_hub_protocol::watch::Changes;
use dure_phone_hub::catalog::HubCatalog;
use dure_phone_hub::conversation::{
    ApprovalAnswerRequest, ConversationSink, ImageRequest, PromptRequest, QuestionAnswerRequest,
    Refusal, SessionRequest, TranscriptRequest,
};
use dure_phone_hub::devices::DeviceRegistry;
use dure_phone_hub::host::{ListedBox, LocalBox, NoAgentRecovery, NoUnplacedAgents};
use dure_phone_hub::identity::DeviceToken;
use dure_phone_hub::layout::SessionPlacement;
use dure_phone_hub::push::{Answer, PushHttp, PushService, SignedRequest, Unreachable};
use dure_phone_hub::screen_link::screen::{Answers, Attachment};
use dure_phone_hub::server::CatalogSource as _;
use dure_phone_hub::terminal_width::Snapshot;
use hmux_client::{
    ClientError, EndpointDescriptor, EndpointKind, LocalSessionCatalog, ProcessDescriptor,
    ProtocolVersion, SessionClass, SessionDescriptor, SessionLifecycle, VersionRange,
};
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::Weak;
use std::sync::atomic::{AtomicU16, AtomicU64, AtomicUsize, Ordering};
use std::time::Duration;

/// A push service that keeps each alert it is sent, by the phone's token's
/// first two letters, and answers it with `status`.
struct Pushes {
    sent: Mutex<Vec<(String, Value)>>,
    status: AtomicU16,
    /// What a registration is answered, and how many there were.
    registers: AtomicU16,
    registrations: AtomicUsize,
    /// While set, each alert is held before it is answered ([`Self::hold`]).
    gate: Mutex<Option<Gate>>,
}

/// Holds each alert until a word on `open`, and says on `held` that one is
/// held.
struct Gate {
    open: std::sync::mpsc::Receiver<()>,
    held: tokio::sync::mpsc::UnboundedSender<()>,
}

impl Pushes {
    /// Hold each alert until a word on the first, which the second hears
    /// each time one reaches the service.
    fn hold(
        &self,
    ) -> (
        std::sync::mpsc::Sender<()>,
        tokio::sync::mpsc::UnboundedReceiver<()>,
    ) {
        let (open, gate) = std::sync::mpsc::channel();
        let (held, heard) = tokio::sync::mpsc::unbounded_channel();
        *self.gate.lock().unwrap() = Some(Gate { open: gate, held });
        (open, heard)
    }

    /// What was sent since the last time this was asked: each alert's phone,
    /// kind and event id.
    fn take(&self) -> Vec<(String, String, String)> {
        let mut sent: Vec<_> = self
            .take_events()
            .into_iter()
            .map(|(to, event)| {
                let field = |name: &str| event[name].as_str().unwrap().to_owned();
                (to, field("kind"), field("eventId"))
            })
            .collect();
        sent.sort();
        sent
    }

    fn take_events(&self) -> Vec<(String, Value)> {
        std::mem::take(&mut *self.sent.lock().unwrap())
    }
}

impl PushHttp for Pushes {
    fn post(&self, _: &reqwest::Url, request: &SignedRequest) -> Result<Answer, Unreachable> {
        let request = serde_json::to_value(request).unwrap();
        let message = base64::engine::general_purpose::STANDARD
            .decode(request["message"].as_str().unwrap())
            .unwrap();
        let message: Value = serde_json::from_slice(&message).unwrap();
        if message["event"].is_null() {
            self.registrations.fetch_add(1, Ordering::SeqCst);
            return Ok(Answer::from(self.registers.load(Ordering::SeqCst)));
        }
        if let Some(gate) = &*self.gate.lock().unwrap() {
            let _ = gate.held.send(());
            gate.open.recv_timeout(Duration::from_secs(60)).unwrap();
        }
        let token = message["subscription"]["token"].as_str().unwrap();
        self.sent
            .lock()
            .unwrap()
            .push((token[..2].to_owned(), message["event"].clone()));
        Ok(Answer::from(self.status.load(Ordering::SeqCst)))
    }
}

/// `device` takes alerts at `subscription`, and the push service took it.
fn takes_alerts(registry: &DeviceRegistry, device: &DeviceToken, subscription: PushSubscription) {
    registry
        .set_push(&device.token, Some(subscription.clone()))
        .unwrap();
    registry
        .note_registration(&device.device_id, &subscription, true)
        .unwrap();
}

/// This backend hosting a hub in a home of its own, the hub's watch, the
/// pass it reads and what the push service was sent. The Agent named `a`
/// runs in session `a-session` (`FakeHosts`).
struct Watched {
    hosts: FakeHosts,
    home: tempfile::TempDir,
    pushes: Arc<Pushes>,
    watch: AlertWatch,
    pass: HostPass,
    /// The watch's clock.
    clock: Arc<AtomicU64>,
}

impl Watched {
    /// With a phone that takes every alert, past the watch's first look: an
    /// agent added now is new.
    async fn new() -> Self {
        let mut watched = Self::hosting().await;
        watched.phone("aa", PushPreference::All);
        assert_eq!(watched.pass().await, []);
        watched
    }

    /// With no phone, and no record of alerts in the home.
    async fn hosting() -> Self {
        Self::hosting_through(Some("https://push.invalid/")).await
    }

    /// As [`Self::hosting`], with the push service at `endpoint`, or none.
    async fn hosting_through(endpoint: Option<&str>) -> Self {
        let mut hosts = FakeHosts::new().await;
        let home = tempfile::tempdir().unwrap();
        let pushes = Arc::new(Pushes {
            sent: Mutex::default(),
            status: AtomicU16::new(202),
            registers: AtomicU16::new(200),
            registrations: AtomicUsize::new(0),
            gate: Mutex::default(),
        });
        let push = PushService::reached_through(endpoint.map(str::to_owned), pushes.clone());
        hosts.state.phone_hub = PhoneHubService::new(
            home.path(),
            hosts.state.hmux_identity.clone(),
            dure_agent_transcripts::TranscriptLocations {
                roots: dure_provider_profile::transcript::TranscriptRoots::resolve(
                    std::path::Path::new("/nonexistent-home"),
                    |_| None,
                ),
                home: None,
            },
            push,
            crate::ensure_backend_root(home.path()).unwrap(),
            "generation-1",
        );
        // One clock for the watch and the rows it keeps with the hub.
        let clock = Arc::new(AtomicU64::new(1_000_000));
        let read_clock = {
            let clock = Arc::clone(&clock);
            move || clock.load(Ordering::SeqCst)
        };
        hosts
            .state
            .phone_hub
            .time_rows_by(Arc::new(read_clock.clone()));
        hosts.state.phone_hub.host(Weak::new()).await.unwrap();
        turn_on(&hosts.state.phone_hub, &relay()).await;
        let watch = AlertWatch::start(&hosts.state, std::sync::Weak::new(), Arc::new(read_clock));
        Self {
            hosts,
            home,
            pushes,
            watch,
            pass: HostPass::default(),
            clock,
        }
    }

    fn alerting(&self) -> Alerting {
        self.hosts
            .state
            .phone_hub
            .alerting()
            .expect("the hub hosts")
    }

    /// Pair a phone whose alerts go to `to`, repeated. Its device id.
    fn phone(&self, to: &str, preference: PushPreference) -> String {
        let registry = self.alerting().registry;
        let device = registry.register("phone".into()).unwrap();
        let subscription = PushSubscription {
            token: to.repeat(32).try_into().unwrap(),
            environment: ApnsEnvironment::Sandbox,
            preference,
            language: PushLanguage::En,
        };
        takes_alerts(&registry, &device, subscription);
        self.hosts.state.phone_hub.sees_its_phones();
        device.device_id
    }

    /// One pass, once the watch dealt with it: what the push service was
    /// sent meanwhile.
    async fn pass(&mut self) -> Vec<(String, String, String)> {
        self.read().await;
        self.pushes.take()
    }

    /// One pass, once the watch dealt with it.
    async fn read(&mut self) {
        self.read_on().await;
        self.watch.settled().await;
    }

    /// One pass, which the watch may still be dealing with.
    async fn read_on(&mut self) {
        self.pass
            .read(
                &self.hosts.state,
                &mut [&mut self.watch as &mut dyn HostReader],
            )
            .await
            .unwrap();
    }

    /// The backend is replaced: its hub closes, and hosts again from its home.
    async fn restart(&self) {
        self.hosts.state.phone_hub.shutdown().await;
        self.hosts.state.phone_hub.host(Weak::new()).await.unwrap();
    }

    /// The backend stops without closing, and starts again: the record is
    /// as it was last written, and `damage` changes it meanwhile.
    async fn crash(&self, damage: impl FnOnce(&std::path::Path)) {
        let written = std::fs::read(self.record()).unwrap();
        self.hosts.state.phone_hub.shutdown().await;
        std::fs::write(self.record(), written).unwrap();
        damage(&self.record());
        self.hosts.state.phone_hub.host(Weak::new()).await.unwrap();
    }

    fn record(&self) -> PathBuf {
        self.home.path().join("phone-hub").join("alerts.json")
    }

    fn later(&self, by: Duration) {
        self.clock
            .fetch_add(u64::try_from(by.as_millis()).unwrap(), Ordering::SeqCst);
    }

    /// A quick read between two passes, once the watch dealt with it: what
    /// the push service was sent meanwhile.
    async fn quickly(&mut self) -> Vec<(String, String, String)> {
        self.pass
            .read_working(
                &self.hosts.state,
                &mut [&mut self.watch as &mut dyn HostReader],
            )
            .await
            .unwrap();
        self.watch.settled().await;
        self.pushes.take()
    }

    /// The read of what the pass was nudged to read, once the watch dealt
    /// with it: what the push service was sent meanwhile.
    async fn nudged(&mut self) -> Vec<(String, String, String)> {
        let nudges = self.hosts.state.phone_hub.nudges();
        self.pass
            .read_nudged(
                &self.hosts.state,
                &mut [&mut self.watch as &mut dyn HostReader],
                &nudges,
            )
            .await
            .unwrap();
        self.watch.settled().await;
        self.pushes.take()
    }

    /// The screen's `alert`, while the pass reads what it is nudged to read
    /// as its loop does, once the watch dealt with it. The hub answers once
    /// the watch looked: its wait did not run out.
    async fn alert_as_the_loop_reads(&mut self, alert: Value) {
        self.ask_as_the_loop_reads(ALERT, alert).await;
    }

    /// What the hub answers `body`, asked as [`Self::alert_as_the_loop_reads`]
    /// alerts.
    async fn ask_as_the_loop_reads(&mut self, asked: &str, body: Value) -> Value {
        let nudges = self.hosts.state.phone_hub.nudges();
        nudges.wait_long();
        let state = &self.hosts.state;
        let started = std::time::Instant::now();
        let dispatched = async {
            let answer = operation(&state.phone_hub, asked, body).await;
            assert!(
                started.elapsed() < Duration::from_secs(30),
                "the hub's wait ran out"
            );
            answer
        };
        tokio::pin!(dispatched);
        let answer = loop {
            tokio::select! {
                answer = &mut dispatched => break answer,
                () = nudges.nudged() => self
                    .pass
                    .read_nudged(state, &mut [&mut self.watch as &mut dyn HostReader], &nudges)
                    .await
                    .unwrap(),
            }
        };
        self.watch.settled().await;
        answer
    }

    /// The desktop app attaches as the hub's screen.
    async fn attach_screen(&self) -> Attachment {
        attach_as(&self.hosts.state.phone_hub, "stable", Arc::new(Quiet))
            .await
            .expect("the owner's screen")
    }

    /// This computer's catalog as a phone lists it, while its census lists
    /// the Host sessions of the Agents `names` (`FakeHosts`): each row's
    /// approval, by session, where it has one.
    async fn approvals(&self, names: &[&str]) -> Vec<(String, Value)> {
        let sessions = {
            let hosting = self.hosts.state.phone_hub.hosting.lock().await;
            let hosting = hosting.as_ref().expect("the hub hosts");
            hosting.local_sessions(
                Arc::new(Census(names.iter().map(|name| listed(name)).collect())),
                hosting.kept.layout(),
                Arc::new(NoUnplacedAgents),
                Arc::new(NoAgentRecovery),
            )
        };
        let catalog: HubCatalog = tokio::task::spawn_blocking(move || sessions.catalog())
            .await
            .unwrap();
        assert_eq!(catalog.sessions.len(), names.len(), "{catalog:?}");
        catalog
            .sessions
            .into_iter()
            .filter_map(|row| {
                let approval = row.presentation?.approval?;
                Some((row.session_id, serde_json::to_value(approval).unwrap()))
            })
            .collect()
    }

    /// Each listed row's whole presentation, as a phone reads it.
    async fn presentations(&self, names: &[&str]) -> Vec<Option<Value>> {
        let sessions = {
            let hosting = self.hosts.state.phone_hub.hosting.lock().await;
            let hosting = hosting.as_ref().expect("the hub hosts");
            hosting.local_sessions(
                Arc::new(Census(names.iter().map(|name| listed(name)).collect())),
                hosting.kept.layout(),
                Arc::new(NoUnplacedAgents),
                Arc::new(NoAgentRecovery),
            )
        };
        let catalog: HubCatalog = tokio::task::spawn_blocking(move || sessions.catalog())
            .await
            .unwrap();
        catalog
            .sessions
            .into_iter()
            .map(|row| {
                row.presentation
                    .map(|presentation| serde_json::to_value(presentation).unwrap())
            })
            .collect()
    }
}

/// This computer's Hmux sessions, as its census lists them.
struct Census(Vec<SessionDescriptor>);

impl LocalBox for Census {
    fn catalog(&self) -> Result<LocalSessionCatalog, ClientError> {
        unreachable!("the list opens no session")
    }

    fn census(&self, _: Duration) -> Result<Vec<SessionDescriptor>, String> {
        Ok(self.0.clone())
    }

    fn process_started_unix_ms(&self, _: u32) -> Option<u64> {
        None
    }
}

/// The Host session of the Agent `name`, as the census lists it: the
/// generation its probe answers for (`FakeHosts::show`).
fn listed(name: &str) -> SessionDescriptor {
    SessionDescriptor {
        schema_version: 1,
        session_id: format!("{name}-session"),
        session_name: None,
        workspace_id: format!("{name}-workspace"),
        session_class: SessionClass::Managed,
        lifecycle: SessionLifecycle::Ready,
        provider_id: OTHER.into(),
        runtime_host: None,
        worktree_alias: None,
        branch: None,
        launch_program: None,
        runner_principal: format!("{name}-runner"),
        runner_instance: format!("{name}-instance"),
        channel_epoch: "1".into(),
        host_instance_id: format!("{name}-host"),
        terminal_epoch: format!("{name}-terminal"),
        output_seq: "9".into(),
        host_build_version: "build-test".into(),
        supported_protocol: VersionRange {
            minimum: ProtocolVersion { major: 1, minor: 0 },
            maximum: ProtocolVersion { major: 1, minor: 0 },
        },
        capabilities: Vec::new(),
        retirement_policy: None,
        host_process: ProcessDescriptor {
            process_id: 1,
            start_marker: "host-process-test".into(),
        },
        provider_process: ProcessDescriptor {
            process_id: 2,
            start_marker: "provider-process-test".into(),
        },
        endpoint: EndpointDescriptor {
            kind: EndpointKind::UnixSocket,
            address: "unused.sock".into(),
        },
        created_unix_ms: "1".into(),
        lifecycle_changed_unix_ms: "1".into(),
        exit: None,
        failure: None,
    }
}

/// A screen that answers nothing.
struct Quiet;

impl Answers for Quiet {
    fn serves(&self) -> Vec<String> {
        Vec::new()
    }

    fn answer(&self, _: &str, _: std::os::unix::net::UnixStream) {}

    fn remote_rows(&self, _: &str, _: Duration) -> Result<ListedBox, String> {
        Err("it reaches nothing".into())
    }

    fn terminal_widths(&self, _: Snapshot) {}
}

/// An agent's running state, as its Host reports it, in `epoch` with `turns`
/// finished: idle, or waiting on `attention` as `id`.
fn state(epoch: &str, turns: u64, wait: Option<(&str, &str)>) -> Value {
    let mut state = json!({
        "terminal_epoch": epoch,
        "revision": "1",
        "observed_through_output_seq": "0",
        "lifecycle": "running",
        "activity": "waiting",
        "attention": "none",
        "source": "provider_event",
        "turn_completed_count": turns.to_string(),
    });
    if let Some((attention, id)) = wait {
        state["attention"] = attention.into();
        state["attention_id"] = id.into();
    }
    state
}

fn approval(epoch: &str, turns: u64, id: &str) -> Value {
    state(epoch, turns, Some(("approval_required", id)))
}

/// Waiting in `epoch` on the question `id` in its terminal.
fn question(epoch: &str, turns: u64, id: &str) -> Value {
    state(epoch, turns, Some(("input_required", id)))
}

/// Both answers of an approval, and one a provider may add.
const BOTH: [&str; 3] = ["approve", "approve_always", "deny"];

/// Waiting in `epoch` on the approval `id` of a request to `tool` that
/// offers `choices` while its dialog is on the terminal.
fn asking(epoch: &str, id: &str, tool: &str, choices: &[&str]) -> Value {
    let mut state = approval(epoch, 0, id);
    state["approval_request"] = json!({ "tool_name": tool, "summary": format!("{tool} for {id}"), "choices": choices,
            "dialog_name": format!("approve {tool}: {id}") });
    state
}

/// The approval a phone reads of that request.
fn asks(id: &str, tool: &str, choices: &[&str]) -> Value {
    json!({
        "attentionId": id,
        "request": { "toolName": tool, "summary": format!("{tool} for {id}"), "choices": choices,
            "dialogName": format!("approve {tool}: {id}") },
    })
}

/// At work in `epoch`, with `turns` finished.
fn working(epoch: &str, turns: u64) -> Value {
    let mut state = state(epoch, turns, None);
    state["activity"] = "working".into();
    state
}

/// The screen's approval alert about the session `key`, as `event_id`.
fn screen_alert(key: &str, event_id: &str) -> Value {
    screen_alert_as("approval", key, event_id)
}

/// The screen's alert of `kind` about the session `key`, as `event_id`. A
/// kind other than the episode's shows which alert reached the phone.
fn screen_alert_as(kind: &str, key: &str, event_id: &str) -> Value {
    json!({
        "schemaVersion": 1,
        "event": { "kind": kind, "eventId": event_id, "sessionId": key },
    })
}

/// The screen's approval alert as the phone `aa` was sent it.
fn screens(event_id: &str) -> (String, String, String) {
    ("aa".to_owned(), "approval".to_owned(), event_id.to_owned())
}

/// Stopped at the provider's sign-in, in the Host of the Agent `r`.
fn signed_out(id: &str) -> Value {
    let mut state = state("r-terminal", 0, Some(("input_required", id)));
    state["startup_gate"] = "login".into();
    state
}

/// The alert of `kind` to the phone `aa` about `agent`'s `episode`.
fn alert(kind: &str, agent: &str, episode: &str) -> (String, String, String) {
    (
        "aa".to_owned(),
        kind.to_owned(),
        format!("hmux:{agent}-session:{episode}"),
    )
}

/// Every case of the shared table, one pass a step, through the real watch:
/// each episode the rule tells reaches the phone once, as its push kind. A
/// case of what recovery does pins only what a row shows.
#[tokio::test(flavor = "multi_thread")]
async fn the_shared_table_through_the_watch() {
    let vectors: Value = serde_json::from_str(include_str!(
        "../../../phone-hub/testdata/host-readings-v1.json"
    ))
    .unwrap();
    let mut watched = Watched::new().await;
    let cases = vectors["cases"].as_array().unwrap().iter();
    for (number, case) in cases
        .filter(|case| case.get("signOutMove").is_none() && case.get("fault").is_none())
        .enumerate()
    {
        let name = format!("case-{number}");
        watched.hosts.add(&name, OTHER).await;
        for (step, expected) in case["steps"].as_array().unwrap().iter().enumerate() {
            let reading = &expected["reading"];
            watched.hosts.show(&name, reading.clone());
            let told: Vec<_> = expected["due"]
                .as_object()
                // A finished turn alerts nothing by itself (#3124).
                .filter(|due| due["kind"] != "turnFinished")
                .map(|due| {
                    let kind = match due["kind"].as_str().unwrap() {
                        "approval" => "approval",
                        "failure" => "failure",
                        "question" | "signIn" => "input",
                        other => panic!("{other}"),
                    };
                    let epoch = reading["terminal_epoch"].as_str().unwrap();
                    let id = due["id"].as_str().unwrap();
                    alert(kind, &name, &format!("{epoch}:{id}"))
                })
                .into_iter()
                .collect();
            assert_eq!(
                watched.pass().await,
                told,
                "{}, step {step}",
                case["name"].as_str().unwrap()
            );
        }
    }
}

/// No record, as on the first start after the update or in a new home: the
/// first complete pass records what it reads and tells nothing, a Host
/// silent in it keeps that look, and what comes after is told. An agent new
/// after that pass is told its first wait (design 7.2).
#[tokio::test(flavor = "multi_thread")]
async fn the_first_start_records_what_it_reads_and_tells_what_comes_after() {
    let mut watched = Watched::hosting().await;
    watched.phone("aa", PushPreference::All);
    for name in ["a", "b", "c"] {
        watched.hosts.add(name, OTHER).await;
    }
    watched.hosts.show("a", approval("e1", 3, "attention-1"));
    watched.hosts.show("b", state("e1", 2, None));
    assert_eq!(watched.pass().await, []);
    // The Host that did not answer then.
    watched.hosts.show("c", state("e1", 5, None));
    assert_eq!(watched.pass().await, []);

    watched.hosts.show("a", approval("e1", 3, "attention-2"));
    watched.hosts.show("b", question("e1", 3, "attention-1"));
    watched.hosts.show("c", question("e1", 6, "attention-1"));
    watched.hosts.add("d", OTHER).await;
    watched.hosts.show("d", approval("e1", 1, "attention-1"));
    assert_eq!(
        watched.pass().await,
        [
            alert("approval", "a", "e1:attention:attention-2"),
            alert("approval", "d", "e1:attention:attention-1"),
            alert("input", "b", "e1:attention:attention-1"),
            alert("input", "c", "e1:attention:attention-1"),
        ]
    );
    assert_eq!(watched.pass().await, []);
}

/// A backend replaced by one that took the record within the minute: what
/// happened between the two is told once, and nothing told before is told
/// again (design 7.2).
#[tokio::test(flavor = "multi_thread")]
async fn a_replacement_tells_what_happened_between_once() {
    let mut watched = Watched::new().await;
    for name in ["a", "b", "c"] {
        watched.hosts.add(name, OTHER).await;
    }
    watched.hosts.show("a", approval("e1", 0, "attention-1"));
    watched.hosts.show("b", question("e1", 1, "attention-1"));
    watched.hosts.show("c", approval("e1", 0, "attention-1"));
    assert_eq!(watched.pass().await.len(), 3);

    watched.restart().await;
    watched.hosts.show("a", approval("e1", 0, "attention-2"));
    watched.hosts.show("b", question("e1", 2, "attention-2"));
    assert_eq!(
        watched.pass().await,
        [
            alert("approval", "a", "e1:attention:attention-2"),
            alert("input", "b", "e1:attention:attention-2"),
        ]
    );
    assert_eq!(watched.pass().await, []);
}

/// After a crash, or with a record that cannot be read: a wait that stands
/// and was never told is told however late, and a wait that ended meanwhile
/// is not. Once looked at, the agent is followed as before (design 7.2,
/// change 5). A finished turn alerts nothing by itself (#3124).
#[tokio::test(flavor = "multi_thread")]
async fn after_a_crash_a_standing_wait_is_told_and_old_waits_are_not() {
    let mut watched = Watched::new().await;
    for name in ["a", "b"] {
        watched.hosts.add(name, OTHER).await;
    }
    watched.hosts.show("a", state("e1", 1, None));
    watched.hosts.show("b", state("e1", 0, None));
    assert_eq!(watched.pass().await, []);

    watched.crash(|_| {}).await;
    watched.hosts.show("a", state("e1", 3, None));
    watched.hosts.show("b", approval("e1", 0, "attention-1"));
    assert_eq!(
        watched.pass().await,
        [alert("approval", "b", "e1:attention:attention-1")]
    );
    watched.hosts.show("a", question("e1", 4, "attention-1"));
    assert_eq!(
        watched.pass().await,
        [alert("input", "a", "e1:attention:attention-1")]
    );

    watched
        .crash(|record| std::fs::write(record, "{ not json").unwrap())
        .await;
    watched.hosts.show("a", state("e1", 6, None));
    watched.hosts.show("b", approval("e1", 0, "attention-2"));
    assert_eq!(
        watched.pass().await,
        [alert("approval", "b", "e1:attention:attention-2")]
    );
}

/// While the watch runs, the screen's alert waits for the watch's look: what
/// the watch tells goes first, as its own alert, and the screen's about the
/// same episode is not sent again. What the watch tells nothing of now, as a
/// wait the Host does not show yet, the screen's alert tells, and the watch
/// does not tell it again; so it does about an agent the watch does not
/// read. Once the watch stopped, every alert of the screen goes out at once
/// (design 4.1, 4.3).
#[tokio::test(flavor = "multi_thread")]
async fn the_watch_tells_first_and_the_screen_tells_the_rest() {
    let mut watched = Watched::new().await;
    watched.hosts.add("a", OTHER).await;
    watched.hosts.show("a", state("e1", 0, None));
    assert_eq!(watched.pass().await, []);
    let event = |session: &str, id: &str| format!("hmux:{session}:e1:attention:{id}");
    let from_screen =
        |session: &str, id: &str| screen_alert_as("input", session, &event(session, id));
    let as_screened =
        |session: &str, id: &str| ("aa".to_owned(), "input".to_owned(), event(session, id));
    watched.hosts.show("a", approval("e1", 0, "attention-1"));
    watched
        .alert_as_the_loop_reads(from_screen("a-session", "attention-1"))
        .await;
    assert_eq!(
        watched.pushes.take(),
        [alert("approval", "a", "e1:attention:attention-1")]
    );

    watched
        .alert_as_the_loop_reads(from_screen("a-session", "attention-2"))
        .await;
    watched
        .alert_as_the_loop_reads(from_screen("remote-session", "attention-1"))
        .await;
    assert_eq!(
        watched.pushes.take(),
        [
            as_screened("a-session", "attention-2"),
            as_screened("remote-session", "attention-1"),
        ]
    );
    watched.hosts.show("a", approval("e1", 0, "attention-2"));
    watched
        .alert_as_the_loop_reads(from_screen("a-session", "attention-2"))
        .await;
    assert_eq!(watched.pushes.take(), []);
    assert_eq!(watched.pass().await, []);

    watched.watch.on = false;
    assert_eq!(watched.pass().await, []);
    let hub = &watched.hosts.state.phone_hub;
    hub.nudges().wait_long();
    let started = std::time::Instant::now();
    operation(hub, ALERT, from_screen("a-session", "attention-3")).await;
    assert!(
        started.elapsed() < Duration::from_secs(30),
        "with the watch off, the screen's alert waits for no read"
    );
    assert_eq!(
        watched.pushes.take(),
        [as_screened("a-session", "attention-3")]
    );
}

/// What the screen told first, the watch does not tell again.
#[tokio::test(flavor = "multi_thread")]
async fn what_the_screen_told_first_is_not_told_again() {
    let mut watched = Watched::new().await;
    watched.hosts.add("a", OTHER).await;
    let event = json!({
        "schemaVersion": 1,
        "event": {
            "kind": "approval",
            "eventId": "hmux:a-session:e1:attention:attention-1",
            "sessionId": "a-session",
        },
    });
    watched.alert_as_the_loop_reads(event).await;
    assert_eq!(watched.pushes.take().len(), 1);
    watched.hosts.show("a", approval("e1", 0, "attention-1"));
    assert_eq!(watched.pass().await, []);
}

/// A Host that does not answer removes nothing: its agent's wait is not told
/// again when it answers. An agent bound to another session since is heard
/// of under that one alone.
#[tokio::test(flavor = "multi_thread")]
async fn a_host_that_does_not_answer_removes_nothing() {
    let mut watched = Watched::new().await;
    let agent_id = watched.hosts.add("a", OTHER).await;
    watched.hosts.show("a", approval("e1", 0, "attention-1"));
    assert_eq!(watched.pass().await.len(), 1);
    watched.hosts.silence("a");
    assert_eq!(watched.pass().await, []);
    let owner = watched.alerting().owner;
    assert!(owner.heard(Runtime::Terminal, "a-session").is_some());
    watched.hosts.show("a", approval("e1", 0, "attention-1"));
    assert_eq!(watched.pass().await, []);

    let mut moved = watched
        .hosts
        .state
        .store
        .agent_checkpoint_binding_authority(&agent_id)
        .await
        .unwrap()
        .unwrap();
    moved.binding.session_id = "a-moved-session".into();
    moved.binding.binding_generation += 1;
    moved.updated_at_ms += 1;
    watched
        .hosts
        .state
        .store
        .upsert_agent_checkpoint_binding_authority(&moved)
        .await
        .unwrap();
    assert_eq!(watched.pass().await, []);
    assert_eq!(owner.heard(Runtime::Terminal, "a-session"), None);
}

/// A pass that cannot read an agent's binding does not know which session it
/// is bound to: what the watch heard of it is kept, and an agent it could
/// not read in its first complete pass keeps its first look. Once they can be
/// read again, nothing old is told late (change 5).
#[tokio::test(flavor = "multi_thread")]
async fn an_agent_whose_binding_cannot_be_read_keeps_what_was_heard() {
    let mut watched = Watched::hosting().await;
    watched.phone("aa", PushPreference::All);
    for name in ["a", "b"] {
        watched.hosts.add(name, OTHER).await;
    }
    watched.hosts.show("a", state("e1", 2, None));
    watched.hosts.show("b", state("e1", 4, None));
    watched.hosts.corrupt_authority("b").await;
    assert_eq!(watched.pass().await, []);
    watched.hosts.corrupt_authority("a").await;
    assert_eq!(watched.pass().await, []);
    assert!(
        watched
            .alerting()
            .owner
            .heard(Runtime::Terminal, "a-session")
            .is_some()
    );

    for name in ["a", "b"] {
        watched.hosts.mend_authority(name).await;
    }
    assert_eq!(watched.pass().await, []);
    watched.hosts.show("a", question("e1", 3, "attention-1"));
    watched.hosts.show("b", question("e1", 5, "attention-1"));
    assert_eq!(
        watched.pass().await,
        [
            alert("input", "a", "e1:attention:attention-1"),
            alert("input", "b", "e1:attention:attention-1")
        ]
    );
}

/// An agent whose Host was silent in the first complete pass keeps its first
/// look when the watch starts again: after the only phone stopped taking
/// alerts for a moment, and in the backend that replaces this one. What it
/// showed then is not told as new (design 7.2).
#[tokio::test(flavor = "multi_thread")]
async fn a_silent_agent_keeps_its_first_look_when_the_watch_starts_again() {
    let mut watched = Watched::hosting().await;
    let registry = watched.alerting().registry;
    let device = registry.register("phone".into()).unwrap();
    let subscription = || PushSubscription {
        token: "aa".repeat(32).try_into().unwrap(),
        environment: ApnsEnvironment::Sandbox,
        preference: PushPreference::All,
        language: PushLanguage::En,
    };
    takes_alerts(&registry, &device, subscription());
    for name in ["a", "b", "c"] {
        watched.hosts.add(name, OTHER).await;
    }
    watched.hosts.show("a", state("e1", 2, None));
    assert_eq!(watched.pass().await, []);

    registry.set_push(&device.token, None).unwrap();
    assert_eq!(watched.pass().await, []);
    takes_alerts(&registry, &device, subscription());
    watched.hosts.show("b", state("e1", 5, None));
    assert_eq!(watched.pass().await, []);

    watched.restart().await;
    watched.hosts.show("c", state("e1", 7, None));
    assert_eq!(watched.pass().await, []);
    watched.hosts.show("b", question("e1", 6, "attention-1"));
    watched.hosts.show("c", question("e1", 8, "attention-1"));
    assert_eq!(
        watched.pass().await,
        [
            alert("input", "b", "e1:attention:attention-1"),
            alert("input", "c", "e1:attention:attention-1")
        ]
    );
}

/// While its task still raises what one pass read, the task sits the next
/// pass out: what it is handed never piles up behind a slow push service.
/// The pass is still read, for the hub's rows alone.
#[tokio::test(flavor = "multi_thread")]
async fn the_watch_sits_a_pass_out_while_it_still_raises_the_last() {
    let mut watched = Watched::new().await;
    watched.hosts.add("a", OTHER).await;
    watched.hosts.show("a", approval("e1", 0, "attention-1"));
    let _ = watched.hosts.probes();
    let (open, _held) = watched.pushes.hold();
    watched.read_on().await;
    assert_eq!(watched.hosts.probes(), [["a"]]);
    watched.hosts.show("a", approval("e1", 0, "attention-2"));
    watched.read_on().await;
    assert_eq!(watched.hosts.probes(), [["a"]], "read for the rows");
    watched.hosts.show("a", approval("e1", 0, "attention-1"));

    // A second word, for an alert the task should never have been told.
    open.send(()).unwrap();
    open.send(()).unwrap();
    watched.watch.settled().await;
    *watched.pushes.gate.lock().unwrap() = None;
    assert_eq!(
        watched.pushes.take(),
        [alert("approval", "a", "e1:attention:attention-1")]
    );
    assert_eq!(watched.pass().await, []);
    assert_eq!(watched.hosts.probes(), [["a"]]);
}

/// A wait the agent was answered on between two passes was never read, and
/// alerts nobody, then or later.
#[tokio::test(flavor = "multi_thread")]
async fn a_wait_answered_between_two_passes_alerts_nobody() {
    let mut watched = Watched::new().await;
    watched.hosts.add("a", OTHER).await;
    watched.hosts.show("a", state("e1", 0, None));
    assert_eq!(watched.pass().await, []);
    // attention-1 came and went: the agent works on.
    let mut working = state("e1", 0, None);
    working["activity"] = "working".into();
    watched.hosts.show("a", working);
    assert_eq!(watched.pass().await, []);
    watched.hosts.show("a", approval("e1", 0, "attention-2"));
    assert_eq!(
        watched.pass().await,
        [alert("approval", "a", "e1:attention:attention-2")]
    );
}

/// A delegate-once Dispatch launched its worker in `session`.
async fn launch_worker_in(store: &SqliteDomainStore, session: &str, workspace: &str) {
    let request = DelegateOnceRequestV1 {
        schema_version: DELEGATE_ONCE_SCHEMA_VERSION_V1,
        contribution_id: ContributionIdV2::new("dure.core.delegate-once").unwrap(),
        coordinator: WorkflowCoordinatorBindingV1 {
            agent_id: AgentIdV1::new("lead").unwrap(),
            session_id: "lead-session".into(),
            binding_generation: 1,
        },
        task: DelegateOnceTaskSpecV1 {
            summary: "Review the change".into(),
            instructions: "Review the change and report.".into(),
        },
        provider_id: ProviderIdV1::new(OTHER).unwrap(),
        runtime_kind_id: RuntimeKindIdV1::new("runtime.hmux").unwrap(),
        target_reference: "backend-profile:local".into(),
        idempotency_key: "delegate-once-watch".into(),
        created_at_ms: 1_000,
    };
    let created = store.create_delegate_once(&request).await.unwrap();
    let binding = DelegateOnceSessionBindingRequestV1 {
        schema_version: DELEGATE_ONCE_SCHEMA_VERSION_V1,
        task_id: created.task_id.clone(),
        dispatch_id: created.dispatch_id.clone(),
        generation: created.generation,
        launch_idempotency_key: created.launch_idempotency_key.clone(),
        effective_launch_idempotency_key: "workflow:effective-watch".into(),
        session: WorkflowSessionGenerationV1 {
            session_id: session.into(),
            workspace_id: workspace.into(),
            provider_id: ProviderIdV1::new(OTHER).unwrap(),
            runner_principal: "worker-runner".into(),
            runner_instance: "worker-instance".into(),
            channel_epoch: "1".into(),
            host_instance_id: "worker-host".into(),
            terminal_epoch: "worker-terminal".into(),
        },
        bound_at_ms: 1_500,
    };
    store.bind_delegate_once_session(&binding).await.unwrap();
}

/// `child` is the agent of a Run that the agent `lead` started.
async fn started_by(watched: &Watched, child: &str, lead: &str) {
    let launch = AgentSpawnLaunchPlanV1::NativeCli {
        session_id: format!("{child}-session"),
        runtime: AgentSpawnRuntimePlanV1 {
            runtime_kind_id: RuntimeKindIdV1::new("runtime.hmux").unwrap(),
            required_capabilities: vec![CapabilityIdV1::new("session.create").unwrap()],
        },
    };
    let here = AgentSpawnWorktreePolicyV1::ProjectRoot;
    started_in(watched, child, lead, OTHER, here, launch).await;
}

/// [`started_by`], for a Run of `provider` in `worktree`.
async fn started_in(
    watched: &Watched,
    child: &str,
    lead: &str,
    provider: &str,
    worktree: AgentSpawnWorktreePolicyV1,
    launch: AgentSpawnLaunchPlanV1,
) {
    let plan = create_agent_spawn_plan_v1(AgentSpawnPlanDraftV1 {
        schema_version: AGENT_SPAWN_SCHEMA_VERSION_V1,
        operation_id: OperationIdV1::new(format!("run-{child}")).unwrap(),
        authority: AgentSpawnAuthorityV1 {
            backend_id: "backend".into(),
            backend_generation: "generation-1".into(),
            project_id: ProjectIdV1::new("project-1").unwrap(),
            root_id: "root_0123456789abcdef0123456789abcdef".into(),
            repository_id: "repo_fedcba9876543210fedcba9876543210".into(),
        },
        request: AgentSpawnPreviewRequestV1 {
            schema_version: AGENT_SPAWN_SCHEMA_VERSION_V1,
            idempotency_key: format!("run-{child}-key"),
            project_id: ProjectIdV1::new("project-1").unwrap(),
            provider_id: ProviderIdV1::new(provider).unwrap(),
            execution_profile: AgentExecutionProfileV1::ProviderDefault,
            agent_name: child.into(),
            worktree,
            provider_conversation_ref: Default::default(),
            permission_mode: AgentSpawnPermissionModeV1::Default,
            prompt_digest: None,
            setup_command: None,
            model: None,
            effort: None,
            interaction_preference: None,
            parent: None,
            parent_agent: Some(AgentSpawnParentAgentV1 {
                agent_id: AgentIdV1::new(lead).unwrap(),
            }),
            parent_client: None,
            send_delivery: None,
            agent_name_supplied: false,
        },
        agent_id: AgentIdV1::new(child).unwrap(),
        workspace_id: WorkspaceIdV1::new("workspace-1").unwrap(),
        launch,
        provider_launch_defaults: None,
    })
    .unwrap();
    let store = &watched.hosts.state.store;
    store
        .append_agent_spawn_event(&AgentSpawnJournalEventV1 {
            event_id: OperationEventIdV1::new(format!("run-{child}-planned")).unwrap(),
            operation_id: plan.operation_id.clone(),
            sequence: 1,
            plan_token: plan.plan_token.clone(),
            body: AgentSpawnJournalEventBodyV1::Planned {
                plan: Box::new(plan),
            },
            recorded_at_ms: 1,
        })
        .await
        .unwrap();
}

const SECOND: Duration = Duration::from_secs(1);

impl Watched {
    /// With the agent `lead` at work, and `worker`, which it started.
    async fn with_a_worker() -> Self {
        let mut watched = Self::new().await;
        for name in ["lead", "worker"] {
            watched.hosts.add(name, OTHER).await;
            watched.hosts.show(name, working("e1", 0));
        }
        started_by(&watched, "worker", "lead").await;
        assert_eq!(watched.pass().await, []);
        watched
    }

    /// `worker` waits now on `attention` as `id`, as its Host dates it.
    fn asks(&mut self, attention: &str, id: &str) {
        let mut state = state("e1", 0, Some((attention, id)));
        state["attention_since_unix_ms"] = self.clock.load(Ordering::SeqCst).into();
        self.hosts.show("worker", state);
    }
}

/// Ten requests of a worker, each answered after two seconds, alert nobody:
/// its lead answers them (#4149).
#[tokio::test(flavor = "multi_thread")]
async fn requests_a_lead_answers_alert_nobody() {
    let mut watched = Watched::with_a_worker().await;
    for number in 0..10 {
        let kind = ["approval_required", "input_required"][number % 2];
        watched.asks(kind, &format!("attention-{number}"));
        assert_eq!(watched.pass().await, []);
        watched.later(2 * SECOND);
        watched.hosts.show("worker", working("e1", 0));
        assert_eq!(watched.pass().await, []);
    }
    watched.later(120 * SECOND);
    assert_eq!(watched.pass().await, []);
}

/// One left open alerts the person once, a minute after it began. The next
/// request has a minute of its own.
#[tokio::test(flavor = "multi_thread")]
async fn a_request_a_lead_leaves_open_alerts_once_after_a_minute() {
    let mut watched = Watched::with_a_worker().await;
    watched.asks("approval_required", "attention-1");
    assert_eq!(watched.pass().await, []);
    watched.later(59 * SECOND);
    assert_eq!(watched.pass().await, []);
    watched.later(SECOND);
    assert_eq!(
        watched.pass().await,
        [alert("approval", "worker", "e1:attention:attention-1")]
    );
    assert_eq!(watched.pass().await, []);

    watched.asks("input_required", "attention-2");
    assert_eq!(watched.pass().await, []);
    watched.later(59 * SECOND);
    assert_eq!(watched.pass().await, []);
    watched.later(SECOND);
    assert_eq!(
        watched.pass().await,
        [alert("input", "worker", "e1:attention:attention-2")]
    );
}

/// The minute's end is no pass's business: the watch has the Host read then.
#[tokio::test(flavor = "multi_thread")]
async fn the_end_of_a_leads_minute_reads_the_worker_between_two_passes() {
    let mut watched = Watched::with_a_worker().await;
    watched.asks("approval_required", "attention-1");
    watched.later(Duration::from_millis(59_900));
    assert_eq!(watched.pass().await, []);
    watched.later(Duration::from_millis(100));
    let nudges = watched.hosts.state.phone_hub.nudges();
    tokio::time::timeout(Duration::from_secs(10), nudges.nudged())
        .await
        .expect("the watch asks for a read");
    assert_eq!(
        watched.nudged().await,
        [alert("approval", "worker", "e1:attention:attention-1")]
    );
}

/// A backend that starts again 40 s into a request counts on from when it
/// began on the Host.
#[tokio::test(flavor = "multi_thread")]
async fn a_restart_does_not_begin_a_leads_minute_again() {
    let mut watched = Watched::with_a_worker().await;
    watched.asks("approval_required", "attention-1");
    assert_eq!(watched.pass().await, []);
    watched.later(40 * SECOND);
    watched.crash(|_| ()).await;
    assert_eq!(watched.pass().await, []);
    watched.later(19 * SECOND);
    assert_eq!(watched.pass().await, []);
    watched.later(SECOND);
    assert_eq!(
        watched.pass().await,
        [alert("approval", "worker", "e1:attention:attention-1")]
    );
}

/// A lead that ended, stands at its sign-in or failed answers nothing: the
/// person is told as soon as the watch reads it.
#[tokio::test(flavor = "multi_thread")]
async fn a_lead_that_can_not_answer_leaves_the_request_to_the_person() {
    let mut at_sign_in = state("e1", 0, Some(("input_required", "lead-attention")));
    at_sign_in["startup_gate"] = "login".into();
    at_sign_in["revision"] = "2".into();
    let mut failed = state("e1", 0, Some(("error", "lead-attention")));
    failed["revision"] = "2".into();
    for lead in [Some(at_sign_in), Some(failed), None] {
        let mut watched = Watched::with_a_worker().await;
        watched.asks("approval_required", "attention-1");
        assert_eq!(watched.pass().await, []);
        match &lead {
            Some(shows) => watched.hosts.show("lead", shows.clone()),
            // Its exact Host exited, which gives no reading of the agent.
            None => watched.hosts.answer("lead", probed("lead", "exited")),
        }
        let told = watched.pass().await;
        let worker = alert("approval", "worker", "e1:attention:attention-1");
        // Which of the two was looked at first is not told.
        let told = [told, watched.pass().await].concat();
        assert!(told.contains(&worker), "{lead:?}: {told:?}");
    }
}

/// What a lead can't resolve, or is told nothing of, reaches the person at
/// once: a sign-in, a dialog in the terminal, an error, and any request of a
/// Run started with `--notify none`.
#[tokio::test(flavor = "multi_thread")]
async fn what_is_not_the_leads_alerts_at_once() {
    let mut watched = Watched::with_a_worker().await;
    let wait = |id: &str, attention: &str, field: Option<(&str, &str)>| {
        let mut state = state("e1", 0, Some((attention, id)));
        if let Some((name, value)) = field {
            state[name] = value.into();
        }
        state
    };
    for (id, kind, reading) in [
        (
            "a-1",
            "input",
            wait("a-1", "input_required", Some(("startup_gate", "login"))),
        ),
        (
            "a-2",
            "input",
            wait(
                "a-2",
                "input_required",
                Some(("input_reason", "terminal_dialog")),
            ),
        ),
        ("a-3", "failure", wait("a-3", "error", None)),
    ] {
        watched.hosts.show("worker", reading);
        assert_eq!(
            watched.pass().await,
            [alert(kind, "worker", &format!("e1:attention:{id}"))]
        );
    }
    watched
        .hosts
        .state
        .store
        .put_child_result_policy(&ChildResultPolicyV1 {
            schema_version: 1,
            operation_id: OperationIdV1::new("run-worker").unwrap(),
            notify: ChildResultNotifyV1::None,
            updated_at_ms: 1,
        })
        .await
        .unwrap();
    watched.asks("approval_required", "a-4");
    assert_eq!(
        watched.pass().await,
        [alert("approval", "worker", "e1:attention:a-4")]
    );
}

/// The person's rules hold back what the desktop holds back from the phone:
/// everything of a muted agent. A dispatched worker's lead is told nothing of
/// its questions, so the person is, at once (#4149). A finished turn alerts nothing by itself, of any agent (#3124). A held
/// episode is heard: unmuting does not tell it later (design 3.2, 7.3).
#[tokio::test(flavor = "multi_thread")]
async fn the_persons_rules_hold_back_what_the_desktop_holds_back() {
    let mut watched = Watched::new().await;
    for name in ["muted", "worker", "plain"] {
        watched.hosts.add(name, OTHER).await;
    }
    let store = &watched.hosts.state.store;
    launch_worker_in(store, "worker-session", "worker-workspace").await;
    // The muted agent's seat names it under the session it ran in before.
    let sidebar = |muted: bool| SidebarLayout {
        placements: [(
            "muted-before-session".to_owned(),
            SessionPlacement {
                desktop: "Workspace".into(),
                project: "dure".into(),
                title: "Muted".into(),
                order: 0,
                branch: None,
                presentation: Some(SessionPresentation {
                    agent_id: Some("muted".into()),
                    notifications_muted: Some(muted),
                    ..SessionPresentation::default()
                }),
            },
        )]
        .into(),
        desktop_order: vec!["Workspace".into()],
        ..SidebarLayout::default()
    };
    let kept = watched.hosts.state.phone_hub.kept_layout().await.unwrap();
    kept.publish(sidebar(true));
    kept.screen_left();
    let ruled = ["muted", "worker", "plain"];
    let owner = watched.alerting().owner;

    for name in ruled {
        watched.hosts.show(name, state("e1", 1, None));
    }
    assert_eq!(watched.pass().await, []);
    // Heard, so it is never told later.
    assert_eq!(
        owner
            .heard(Runtime::Terminal, "plain-session")
            .map(|heard| heard.turns),
        Some(1)
    );
    assert!(!owner.was_sent("hmux:plain-session:e1:turn:1"));
    for name in ruled {
        watched.hosts.show(
            name,
            state("e1", 1, Some(("input_required", "attention-1"))),
        );
    }
    assert_eq!(
        watched.pass().await,
        [
            alert("input", "plain", "e1:attention:attention-1"),
            alert("input", "worker", "e1:attention:attention-1"),
        ]
    );
    for name in ruled {
        watched.hosts.show(name, approval("e1", 1, "attention-2"));
    }
    assert_eq!(
        watched.pass().await,
        [
            alert("approval", "plain", "e1:attention:attention-2"),
            alert("approval", "worker", "e1:attention:attention-2"),
        ]
    );
    kept.publish(sidebar(false));
    assert_eq!(watched.pass().await, []);
}

/// What the person's rules held back is kept as heard at once: a crash before
/// the pass ends, and an unmute after it, do not announce it.
#[tokio::test(flavor = "multi_thread")]
async fn what_the_rules_held_back_is_not_announced_after_a_crash() {
    let mut watched = Watched::new().await;
    for name in ["loud", "quiet"] {
        watched.hosts.add(name, OTHER).await;
        watched.hosts.show(name, state("e1", 0, None));
    }
    let sidebar = |muted: bool| SidebarLayout {
        placements: [(
            "quiet-session".to_owned(),
            SessionPlacement {
                desktop: "Workspace".into(),
                project: "dure".into(),
                title: "Quiet".into(),
                order: 0,
                branch: None,
                presentation: Some(SessionPresentation {
                    agent_id: Some("quiet".into()),
                    notifications_muted: Some(muted),
                    ..SessionPresentation::default()
                }),
            },
        )]
        .into(),
        desktop_order: vec!["Workspace".into()],
        ..SidebarLayout::default()
    };
    let kept = watched.hosts.state.phone_hub.kept_layout().await.unwrap();
    kept.publish(sidebar(true));
    kept.screen_left();
    assert_eq!(watched.pass().await, []);

    // The muted agent's wait is held; the other's alert is still on its way
    // when the backend stops. This pass reads the muted agent first.
    let _ = watched.hosts.probes();
    watched
        .hosts
        .show("quiet", approval("e1", 0, "attention-1"));
    watched.hosts.show("loud", approval("e1", 0, "attention-1"));
    let (open, mut held) = watched.pushes.hold();
    watched.read_on().await;
    assert_eq!(watched.hosts.probes(), [["quiet", "loud"]]);
    tokio::time::timeout(Duration::from_secs(60), held.recv())
        .await
        .expect("the alert reached the service");
    watched.crash(|_| {}).await;
    open.send(()).unwrap();
    watched.watch.settled().await;
    *watched.pushes.gate.lock().unwrap() = None;
    assert_eq!(
        watched.pushes.take(),
        [alert("approval", "loud", "e1:attention:attention-1")]
    );

    let kept = watched.hosts.state.phone_hub.kept_layout().await.unwrap();
    kept.publish(sidebar(false));
    kept.screen_left();
    // After a crash a standing wait not yet heard is told again; the held
    // one was heard.
    assert_eq!(
        watched.pass().await,
        [alert("approval", "loud", "e1:attention:attention-1")]
    );
}

/// An approval's ids ride its alert only when the Host holds its request
/// with both Allow once and Deny and its dialog is on the terminal, whose
/// answer it takes. No alert offers a reply: a finished turn alerts nothing
/// by itself (#3124).
#[tokio::test(flavor = "multi_thread")]
async fn an_approvals_ids_go_only_with_its_request() {
    let mut watched = Watched::new().await;
    let request = |choices: &[&str]| {
        json!({ "tool_name": "Bash", "summary": "ls", "choices": choices,
            "dialog_name": "approve Bash: ls" })
    };
    let mut elsewhere = approval("e1", 0, "attention-1");
    elsewhere["approval_request"] = request(&["approve", "deny"]);
    elsewhere["approval_request"]["dialog_name"] = Value::Null;
    let mut answerable = approval("e1", 0, "attention-1");
    answerable["approval_request"] = request(&["approve", "approve_always", "deny"]);
    let mut without_deny = approval("e1", 0, "attention-1");
    without_deny["approval_request"] = request(&["approve", "approve_always"]);
    let mut failed = state("e1", 0, Some(("error", "attention-1")));
    failed["approval_request"] = request(&["approve", "deny"]);
    let shows = [
        ("answerable", answerable),
        ("unknown", approval("e1", 0, "attention-1")),
        ("without-deny", without_deny),
        ("elsewhere", elsewhere),
        ("failed", failed),
    ];
    for (name, shown) in shows {
        watched.hosts.add(name, OTHER).await;
        watched.hosts.show(name, shown);
    }
    watched.read().await;
    let mut carried: Vec<(String, Value, Value)> = watched
        .pushes
        .take_events()
        .into_iter()
        .map(|(_, event)| {
            let session = event["sessionId"].as_str().unwrap();
            let name = session.strip_suffix("-session").unwrap().to_owned();
            (name, event["approval"].clone(), event["reply"].clone())
        })
        .collect();
    carried.sort_by(|left, right| left.0.cmp(&right.0));
    assert_eq!(
        carried,
        [
            (
                "answerable".to_owned(),
                json!({ "attentionId": "attention-1", "terminalEpoch": "e1" }),
                Value::Null
            ),
            ("elsewhere".to_owned(), Value::Null, Value::Null),
            ("failed".to_owned(), Value::Null, Value::Null),
            ("unknown".to_owned(), Value::Null, Value::Null),
            ("without-deny".to_owned(), Value::Null, Value::Null),
        ]
    );
}

/// The watch reads, and widens the pass, only while it is on and a paired
/// phone takes alerts.
#[tokio::test(flavor = "multi_thread")]
async fn the_watch_runs_only_while_on_and_a_phone_takes_alerts() {
    let mut watched = Watched::hosting().await;
    watched.hosts.add("a", OTHER).await;
    watched.hosts.show("a", approval("e1", 0, "attention-1"));
    let registry = watched.alerting().registry;
    let device = registry.register("phone".into()).unwrap();
    assert_eq!(watched.pass().await, []);
    assert_eq!(watched.hosts.probes(), Vec::<Vec<String>>::new());

    let subscription = PushSubscription {
        token: "aa".repeat(32).try_into().unwrap(),
        environment: ApnsEnvironment::Sandbox,
        preference: PushPreference::All,
        language: PushLanguage::En,
    };
    takes_alerts(&registry, &device, subscription);
    watched.watch.on = false;
    assert_eq!(watched.pass().await, []);
    assert_eq!(watched.hosts.probes(), Vec::<Vec<String>>::new());

    watched.watch.on = true;
    assert_eq!(watched.pass().await, [], "what is pending is recorded");
    assert_eq!(watched.hosts.probes(), [["a"]]);
    watched.hosts.show("a", approval("e1", 0, "attention-2"));
    assert_eq!(
        watched.pass().await,
        [alert("approval", "a", "e1:attention:attention-2")]
    );
}

/// A phone that spoke V2 is never asked about by the hub, whatever its last
/// answer was and however long it waits: asking would register it anew, and
/// the service would send it a challenge, a banner when Dure is not in
/// front. The hub decides by what the device list keeps, so a backend that
/// just started holds to it too (#660 S3).
#[tokio::test(flavor = "multi_thread")]
async fn the_hub_never_asks_about_a_phone_that_spoke_v2() {
    let mut watched = Watched::hosting().await;
    watched.hosts.add("a", OTHER).await;
    watched.hosts.show("a", approval("e1", 0, "attention-1"));
    watched.pushes.registers.store(503, Ordering::SeqCst);
    let alerting = watched.alerting();
    let device = alerting.registry.register("phone".into()).unwrap();
    let subscription = PushSubscription {
        token: "aa".repeat(32).try_into().unwrap(),
        environment: ApnsEnvironment::Sandbox,
        preference: PushPreference::All,
        language: PushLanguage::En,
    };
    let grant = dure_phone_hub::push::test_grant::TestPhoneKey::default().grant(
        "SHA256:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
        &subscription,
        1,
        1,
        u64::MAX / 2,
    );
    alerting
        .registry
        .set_push_v2(&device.token, Some(subscription), Some(grant))
        .unwrap();
    for after in [0, 20, 60 * 60, 24 * 60 * 60] {
        watched.later(Duration::from_secs(after));
        assert_eq!(watched.pass().await, []);
        alerting.registrations.settled().await;
        assert_eq!(
            watched.pushes.registrations.load(Ordering::SeqCst),
            0,
            "{after} s"
        );
    }
    // Nothing reaches the phone, so the watch reads no agent.
    assert_eq!(watched.hosts.probes(), Vec::<Vec<String>>::new());
}

/// A phone's subscription starts no watch until the push service took it.
/// The hub asks again: soon, then later and later, while the service does not
/// answer, and an hour later once it refused. What it took, the watch serves
/// from the next pass.
#[tokio::test(flavor = "multi_thread")]
async fn the_watch_runs_once_the_push_service_took_a_phone() {
    let mut watched = Watched::hosting().await;
    watched.hosts.add("a", OTHER).await;
    watched.hosts.show("a", approval("e1", 0, "attention-1"));
    watched.pushes.registers.store(503, Ordering::SeqCst);
    let alerting = watched.alerting();
    let device = alerting.registry.register("phone".into()).unwrap();
    let subscription = PushSubscription {
        token: "aa".repeat(32).try_into().unwrap(),
        environment: ApnsEnvironment::Sandbox,
        preference: PushPreference::All,
        language: PushLanguage::En,
    };
    alerting
        .registry
        .set_push(&device.token, Some(subscription))
        .unwrap();
    let asked = async |watched: &mut Watched, after: Duration| {
        watched.later(after);
        assert_eq!(watched.pass().await, []);
        alerting.registrations.settled().await;
        watched.pushes.registrations.swap(0, Ordering::SeqCst)
    };
    let secs = Duration::from_secs;
    for wait in [0, 5, 10, 20] {
        let early = secs(wait).saturating_sub(Duration::from_millis(1));
        if wait > 0 {
            assert_eq!(asked(&mut watched, early).await, 0, "{wait} s");
        }
        assert_eq!(asked(&mut watched, secs(wait) - early).await, 1, "{wait} s");
    }
    watched.pushes.registers.store(403, Ordering::SeqCst);
    assert_eq!(asked(&mut watched, secs(40)).await, 1);
    assert_eq!(asked(&mut watched, secs(59 * 60)).await, 0);
    // Refused while the clock was a day ahead: once it is right, no wait is
    // longer than an hour.
    let day = secs(24 * 60 * 60);
    assert_eq!(asked(&mut watched, day).await, 1);
    let day = u64::try_from(day.as_millis()).unwrap();
    watched.clock.fetch_sub(day, Ordering::SeqCst);
    assert_eq!(asked(&mut watched, secs(0)).await, 1);
    assert_eq!(asked(&mut watched, secs(59 * 60)).await, 0);
    watched.pushes.registers.store(200, Ordering::SeqCst);
    assert_eq!(asked(&mut watched, secs(60)).await, 1);
    assert_eq!(watched.hosts.probes(), Vec::<Vec<String>>::new());

    assert_eq!(watched.pass().await, [], "what is pending is recorded");
    assert_eq!(watched.hosts.probes(), [["a"]]);
    watched.hosts.show("a", approval("e1", 0, "attention-2"));
    assert_eq!(
        watched.pass().await,
        [alert("approval", "a", "e1:attention:attention-2")]
    );
    assert_eq!(asked(&mut watched, secs(2 * 60 * 60)).await, 0);

    // The service refuses this computer now. One alert learns it, with the
    // registration asked again, and no other is sent.
    watched.pushes.status.store(403, Ordering::SeqCst);
    watched.pushes.registers.store(403, Ordering::SeqCst);
    watched.hosts.show("a", approval("e1", 0, "attention-3"));
    assert_eq!(
        watched.pass().await,
        [alert("approval", "a", "e1:attention:attention-3")]
    );
    assert_eq!(watched.pushes.registrations.swap(0, Ordering::SeqCst), 1);
    let _ = watched.hosts.probes();
    watched.hosts.show("a", approval("e1", 0, "attention-4"));
    assert_eq!(asked(&mut watched, secs(0)).await, 1);
    assert_eq!(asked(&mut watched, secs(60)).await, 0);
    assert_eq!(watched.hosts.probes(), Vec::<Vec<String>>::new());
}

/// With no push service on this computer, a phone's subscription, kept
/// though no service took it, starts no watch: nothing it raised would go
/// out.
#[tokio::test(flavor = "multi_thread")]
async fn without_a_push_service_the_watch_does_not_run() {
    let mut watched = Watched::hosting_through(None).await;
    watched.hosts.add("a", OTHER).await;
    watched.hosts.show("a", approval("e1", 0, "attention-1"));
    watched.phone("aa", PushPreference::All);
    assert_eq!(watched.pass().await, []);
    assert_eq!(watched.hosts.probes(), Vec::<Vec<String>>::new());
}

/// A sign-in account recovery moves is no wait. One it lists and has not
/// taken waits 45 s from the readers' first sight, and one it stopped on is a
/// wait at once (design 5.4).
#[tokio::test(flavor = "multi_thread")]
async fn a_sign_in_recovery_takes_is_no_wait_until_it_gives_up() {
    let mut watched = Watched::new().await;
    let agent_id = watched.hosts.add("r", RECOVERING).await;
    watched.hosts.converse("r").await;
    watched.hosts.show("r", signed_out("attention-1"));
    assert_eq!(watched.pass().await, []);
    watched.later(Duration::from_secs(44));
    assert_eq!(watched.pass().await, []);
    watched.later(Duration::from_secs(1));
    assert_eq!(
        watched.pass().await,
        [alert("input", "r", "r-terminal:attention:attention-1")]
    );

    let failure = AgentNativeTurnFailureV1 {
        terminal_epoch: "r-terminal".into(),
        attention_id: "attention-2".into(),
        reason: AgentTurnFailureReasonV1::AuthenticationFailed,
        observed_at_ms: 200,
        turn_completed_count: Some(0),
        limit_resets_at_ms: None,
        source_credential_generation: None,
    };
    let store = &watched.hosts.state.store;
    let attempt_id = store
        .prepare_agent_recovery(&agent_id, 300, Some((&failure).into()))
        .await
        .unwrap()
        .unwrap()
        .attempt_id()
        .to_owned();
    watched.hosts.show("r", signed_out("attention-2"));
    assert_eq!(watched.pass().await, []);
    watched.later(Duration::from_secs(60));
    assert_eq!(watched.pass().await, [], "recovery is moving it");

    watched
        .hosts
        .state
        .store
        .stop_agent_recovery(&attempt_id, &AgentRecoveryStopV1::Superseded)
        .await
        .unwrap();
    assert_eq!(
        watched.pass().await,
        [alert("input", "r", "r-terminal:attention:attention-2")]
    );
}

/// Recovery never takes a sign-in on an account its list leaves out, so the
/// person hears of it without the 45 s.
#[tokio::test(flavor = "multi_thread")]
async fn a_sign_in_on_an_unlisted_account_is_a_wait_at_once() {
    let mut watched = Watched::new().await;
    let store = &watched.hosts.state.store;
    let mut policy = store
        .provider_recovery_policy(&ProviderIdV1::new(RECOVERING).unwrap())
        .await
        .unwrap()
        .unwrap();
    policy
        .accounts
        .retain(|account| account.profile.reference_id != "account-a");
    store
        .put_provider_recovery_policy(
            &ProviderRecoveryPolicyPutV1 {
                schema_version: policy.schema_version,
                provider_id: policy.provider_id,
                expected_revision: policy.revision,
                idempotency_key: "leave-account-a-out".into(),
                enabled: policy.enabled,
                accounts: policy.accounts,
                continue_after_reset: policy.continue_after_reset,
                groups: policy.groups,
            },
            150,
        )
        .await
        .unwrap();
    watched.hosts.add("r", RECOVERING).await;
    watched.hosts.converse("r").await;
    watched.hosts.show("r", signed_out("attention-1"));
    assert_eq!(
        watched.pass().await,
        [alert("input", "r", "r-terminal:attention:attention-1")]
    );
}

/// An agent still at its first sign-in has no conversation recovery could
/// move, so the person hears of it without the 45 s (#4102).
#[tokio::test(flavor = "multi_thread")]
async fn a_sign_in_before_any_conversation_is_a_wait_at_once() {
    let mut watched = Watched::new().await;
    watched.hosts.add("r", RECOVERING).await;
    watched.hosts.show("r", signed_out("attention-1"));
    assert_eq!(
        watched.pass().await,
        [alert("input", "r", "r-terminal:attention:attention-1")]
    );
}

/// What did not reach a phone is raised again on a later pass, and to that
/// phone alone. A phone that takes approvals only hears no finished turn,
/// and a removed phone hears nothing (design 3.2, 7.3).
#[tokio::test(flavor = "multi_thread")]
async fn what_did_not_reach_a_phone_is_raised_again() {
    let mut watched = Watched::hosting().await;
    let first = watched.phone("aa", PushPreference::All);
    watched.phone("bb", PushPreference::Approvals);
    assert_eq!(watched.pass().await, []);
    watched.hosts.add("a", OTHER).await;
    watched.pushes.status.store(500, Ordering::SeqCst);
    watched.hosts.show("a", approval("e1", 0, "attention-1"));
    assert_eq!(watched.pass().await.len(), 2);
    let owner = watched.alerting().owner;
    assert_eq!(
        owner.heard(Runtime::Terminal, "a-session"),
        None,
        "not heard while it failed"
    );
    assert_eq!(watched.pass().await, [], "not before its wait");

    watched.pushes.status.store(202, Ordering::SeqCst);
    tokio::time::sleep(Duration::from_millis(5_100)).await;
    assert_eq!(watched.pass().await.len(), 2);
    assert!(owner.heard(Runtime::Terminal, "a-session").is_some());
    assert_eq!(watched.pass().await, []);

    // A finished turn alerts nothing by itself (#3124).
    watched.hosts.show("a", state("e1", 1, None));
    assert_eq!(watched.pass().await, []);
    watched.alerting().registry.revoke(&first).unwrap();
    watched.hosts.show("a", approval("e1", 1, "attention-2"));
    assert_eq!(
        watched.pass().await,
        [(
            "bb".to_owned(),
            "approval".to_owned(),
            "hmux:a-session:e1:attention:attention-2".to_owned()
        )]
    );
}

/// Between two passes the watch reads the agents last read working every
/// 5 s, so a wait shows without the next pass. With nobody working it starts
/// no `hmux`, and with a screen attached it keeps the resting pace (design
/// 6.3, question 2).
#[tokio::test(flavor = "multi_thread")]
async fn the_watch_reads_working_agents_quickly_while_no_screen_is_attached() {
    let mut watched = Watched::new().await;
    for name in ["a", "b"] {
        watched.hosts.add(name, OTHER).await;
    }
    watched.hosts.show("a", working("e1", 0));
    watched.hosts.show("b", state("e1", 0, None));
    assert_eq!(watched.pass().await, []);
    let _ = watched.hosts.probes();
    watched.hosts.show("a", approval("e1", 0, "attention-1"));
    assert_eq!(
        watched.quickly().await,
        [alert("approval", "a", "e1:attention:attention-1")]
    );
    assert_eq!(watched.hosts.probes(), [["a"]]);
    assert_eq!(watched.quickly().await, []);
    assert_eq!(watched.hosts.probes(), Vec::<Vec<String>>::new());

    watched.hosts.show("a", working("e1", 0));
    assert_eq!(watched.pass().await, []);
    let _screen = watched.attach_screen().await;
    let _ = watched.hosts.probes();
    watched.hosts.show("a", approval("e1", 0, "attention-2"));
    assert_eq!(watched.quickly().await, []);
    assert_eq!(watched.hosts.probes(), Vec::<Vec<String>>::new());
}

/// A quick read never counts as a complete pass: what was heard of the
/// agents it did not read is kept, the screen's alerts about them are still
/// the watch's, and an agent owed its first look keeps it (design 7.2).
#[tokio::test(flavor = "multi_thread")]
async fn a_quick_read_drops_nothing_and_ends_no_first_look() {
    let mut watched = Watched::hosting().await;
    watched.phone("aa", PushPreference::All);
    for name in ["a", "b", "c"] {
        watched.hosts.add(name, OTHER).await;
    }
    watched.hosts.show("a", working("e1", 1));
    watched.hosts.show("c", state("e1", 2, None));
    // b's Host is silent in the first complete pass.
    assert_eq!(watched.pass().await, []);
    watched.hosts.show("b", state("e1", 5, None));
    let _ = watched.hosts.probes();
    assert_eq!(watched.quickly().await, []);
    assert_eq!(watched.hosts.probes(), [["a"]]);

    assert!(
        watched
            .alerting()
            .owner
            .heard(Runtime::Terminal, "c-session")
            .is_some()
    );
    watched.hosts.show("c", approval("e1", 2, "attention-1"));
    let event = "hmux:c-session:e1:attention:attention-1";
    watched
        .alert_as_the_loop_reads(screen_alert_as("input", "c-session", event))
        .await;
    assert_eq!(
        watched.pushes.take(),
        [alert("approval", "c", "e1:attention:attention-1")]
    );
    assert_eq!(watched.pass().await, [], "b's old turns are not news");
}

/// The screen's alert about an agent the watch reads is held, and the watch
/// reads that agent at once: its alert comes within one probe of it, not
/// with the next pass (design 4.1).
#[tokio::test(flavor = "multi_thread")]
async fn the_screens_alert_about_a_watched_agent_makes_the_watch_read_it_now() {
    let mut watched = Watched::new().await;
    for name in ["a", "b"] {
        watched.hosts.add(name, OTHER).await;
        watched.hosts.show(name, state("e1", 0, None));
    }
    assert_eq!(watched.pass().await, []);
    let _ = watched.hosts.probes();
    watched.hosts.show("a", approval("e1", 0, "attention-1"));
    let event = "hmux:a-session:e1:attention:attention-1";
    watched
        .alert_as_the_loop_reads(screen_alert_as("input", "a-session", event))
        .await;
    assert_eq!(
        watched.pushes.take(),
        [alert("approval", "a", "e1:attention:attention-1")]
    );
    assert_eq!(watched.hosts.probes(), [["a"]]);
}

/// The screen's alert about a session the watch does not know yet: the pass
/// reads it first. A Host of this computer answers for an agent of this
/// backend, so the watch tells it first, as its own alert, and the screen's
/// is not sent again (design 4.1).
#[tokio::test(flavor = "multi_thread")]
async fn the_screens_alert_about_a_new_agent_here_waits_for_the_watch() {
    let mut watched = Watched::new().await;
    watched.hosts.add("a", OTHER).await;
    watched.hosts.show("a", approval("e1", 0, "attention-1"));
    let event = "hmux:a-session:e1:attention:attention-1";
    watched
        .alert_as_the_loop_reads(screen_alert_as("input", "a-session", event))
        .await;
    assert_eq!(
        watched.pushes.take(),
        [alert("approval", "a", "e1:attention:attention-1")]
    );
    assert_eq!(watched.hosts.probes(), [["a"]]);
}

/// A computer asks, before it alerts a phone about an agent here, whether the
/// phone has that alert from this hub. The watch looks at the agent first, so
/// the hub answers for an alert it was about to send, and only for the phones
/// the push service took it for (#2247).
#[tokio::test(flavor = "multi_thread")]
async fn a_computer_hears_which_phones_this_hub_told() {
    let mut watched = Watched::new().await;
    let approvals = watched.phone("bb", PushPreference::Approvals);
    let all = watched.alerting().registry.load().unwrap()[0]
        .device_id
        .clone();
    watched.hosts.add("a", OTHER).await;
    watched.hosts.show("a", approval("e1", 0, "attention-1"));
    let asked = |event: &str, key: &str, devices: &[&str]| {
        json!({
            "schemaVersion": 1, "eventId": event, "sessionId": key, "devices": devices,
        })
    };
    let event = "hmux:a-session:e1:attention:attention-1";
    let both = [all.as_str(), approvals.as_str(), "device_unknown"];
    let told = watched
        .ask_as_the_loop_reads(ALERT_TOLD, asked(event, "a-session", &both))
        .await;
    assert_eq!(told["devices"], json!([all, approvals]));
    assert_eq!(watched.pushes.take().len(), 2, "its own alert went first");
    let _ = watched.hosts.probes();
    let again = asked(event, "a-session", &[&all]);
    let told = operation(&watched.hosts.state.phone_hub, ALERT_TOLD, again.clone()).await;
    assert_eq!(told["devices"], json!([all]));
    assert!(watched.hosts.probes().is_empty(), "nothing is read again");

    // A phone that takes approvals alone was not told of the question.
    watched.hosts.show("a", question("e1", 1, "question-1"));
    let asking = "hmux:a-session:e1:attention:question-1";
    let told = watched
        .ask_as_the_loop_reads(ALERT_TOLD, asked(asking, "a-session", &both))
        .await;
    assert_eq!(told["devices"], json!([all]));
    watched.pushes.take();

    // Neither was anybody of an agent that is not here, nor of an alert the
    // push service did not take: the computer sends those itself.
    let elsewhere = asked("hmux:b-session:e1:turn:1", "b-session", &both);
    let told = watched.ask_as_the_loop_reads(ALERT_TOLD, elsewhere).await;
    assert_eq!(told["devices"], json!([]));
    assert_eq!(watched.pushes.take(), []);
    watched.pushes.status.store(503, Ordering::SeqCst);
    watched.hosts.show("a", approval("e1", 1, "attention-2"));
    let failed = "hmux:a-session:e1:attention:attention-2";
    let told = watched
        .ask_as_the_loop_reads(ALERT_TOLD, asked(failed, "a-session", &both))
        .await;
    assert_eq!(told["devices"], json!([]));

    // With no relay link a phone could not open the agent here.
    let hub = &watched.hosts.state.phone_hub;
    operation(hub, DISABLE, json!({ "schemaVersion": 1 })).await;
    let told = operation(hub, ALERT_TOLD, again).await;
    assert_eq!(told["devices"], json!([]));
}

/// While the watch owes an agent its first look on a new home, which records
/// what it reads without telling it, the screen's alert about that agent goes
/// out: held, it would be lost.
#[tokio::test(flavor = "multi_thread")]
async fn the_screens_alert_goes_out_while_the_watch_owes_its_agent_a_first_look() {
    let mut watched = Watched::hosting().await;
    watched.phone("aa", PushPreference::All);
    watched.hosts.add("a", OTHER).await;
    // The first pass on a new home finds a's Host silent: a is owed it.
    assert_eq!(watched.pass().await, []);
    let _ = watched.hosts.probes();
    watched.hosts.show("a", approval("e1", 0, "attention-1"));
    watched
        .alert_as_the_loop_reads(screen_alert("a-session", "desktop:a:attention-1"))
        .await;
    assert_eq!(watched.pushes.take(), [screens("desktop:a:attention-1")]);
    assert_eq!(watched.hosts.probes(), [["a"]]);
    // The first look records the wait the screen told: nothing twice.
    assert_eq!(watched.pass().await, []);
}

/// The screen's alert about an agent the watch would tell nothing of goes
/// out: one that exited since the pass last read it, and one whose Host
/// reports a state the watch cannot read. Held, either would be lost.
#[tokio::test(flavor = "multi_thread")]
async fn the_screens_alert_goes_out_when_the_watch_would_tell_nothing() {
    let mut watched = Watched::new().await;
    for name in ["a", "b"] {
        watched.hosts.add(name, OTHER).await;
        watched.hosts.show(name, state("e1", 0, None));
    }
    assert_eq!(watched.pass().await, []);
    let _ = watched.hosts.probes();

    let mut exited = state("e1", 1, None);
    exited["lifecycle"] = "exited".into();
    watched.hosts.show("a", exited);
    let event = "hmux:a-session:e1:turn:1";
    watched
        .alert_as_the_loop_reads(screen_alert("a-session", event))
        .await;
    assert_eq!(watched.pushes.take(), [screens(event)]);

    let mut unknown = approval("e1", 0, "attention-1");
    unknown["startup_gate"] = "a_gate_of_a_later_build".into();
    watched.hosts.show("b", unknown);
    let event = "hmux:b-session:e1:attention:attention-1";
    watched
        .alert_as_the_loop_reads(screen_alert("b-session", event))
        .await;
    assert_eq!(watched.pushes.take(), [screens(event)]);
    assert_eq!(watched.hosts.probes(), [["a"], ["b"]]);
    // What the watch cannot read is remembered as not here a while.
    let event = "hmux:b-session:e1:attention:attention-2";
    watched
        .alert_as_the_loop_reads(screen_alert("b-session", event))
        .await;
    assert_eq!(watched.pushes.take(), [screens(event)]);
    assert_eq!(watched.hosts.probes(), Vec::<Vec<String>>::new());
}

/// The screen's alert about a wait the watch took in without telling it, on
/// its first look at a new home, goes out: the watch finds nothing new.
#[tokio::test(flavor = "multi_thread")]
async fn the_screens_alert_about_a_wait_the_watch_recorded_goes_out() {
    let mut watched = Watched::hosting().await;
    watched.phone("aa", PushPreference::All);
    watched.hosts.add("a", OTHER).await;
    watched.hosts.show("a", approval("e1", 0, "attention-1"));
    assert_eq!(watched.pass().await, [], "the first look records it");
    let event = "hmux:a-session:e1:attention:attention-1";
    watched
        .alert_as_the_loop_reads(screen_alert("a-session", event))
        .await;
    assert_eq!(watched.pushes.take(), [screens(event)]);
}

/// An older screen's alert about a finished turn goes out: the screen
/// applied the person's rules itself, though the hub's own watch tells
/// nothing of a finished turn (#3124). The watch does not tell it again.
#[tokio::test(flavor = "multi_thread")]
async fn an_older_screens_alert_about_a_finished_turn_goes_out() {
    let mut watched = Watched::new().await;
    watched.hosts.add("a", OTHER).await;
    watched.hosts.show("a", state("e1", 0, None));
    assert_eq!(watched.pass().await, []);
    watched.hosts.show("a", state("e1", 1, None));
    let event = "hmux:a-session:e1:turn:1";
    watched
        .alert_as_the_loop_reads(screen_alert_as("done", "a-session", event))
        .await;
    assert_eq!(
        watched.pushes.take(),
        [("aa".to_owned(), "done".to_owned(), event.to_owned())]
    );
    assert_eq!(watched.pass().await, []);
}

/// The screen's sign-in alert goes out when the desktop's grace ended, even
/// while the watch's own grace for it runs, and the watch does not tell it
/// again when its grace ends.
#[tokio::test(flavor = "multi_thread")]
async fn the_screens_sign_in_alert_goes_out_while_the_watch_still_waits() {
    let mut watched = Watched::new().await;
    watched.hosts.add("r", RECOVERING).await;
    watched.hosts.converse("r").await;
    watched.hosts.show("r", signed_out("attention-1"));
    assert_eq!(watched.pass().await, []);
    let event = "hmux:r-session:r-terminal:attention:attention-1";
    watched
        .alert_as_the_loop_reads(screen_alert("r-session", event))
        .await;
    assert_eq!(watched.pushes.take(), [screens(event)]);
    watched.later(Duration::from_secs(45));
    assert_eq!(watched.pass().await, []);
}

/// What the loop did with the watch it reads for.
#[derive(Debug, PartialEq)]
enum Did {
    /// It ended a pass, or a read between two passes the watch took.
    Finished,
    /// It offered the watch a read between two passes, and the watch sat it
    /// out.
    SatOut(Between),
}

/// The watch, telling a test what the loop does with it, so the test waits
/// for that rather than for time.
struct Observed<'a> {
    watch: &'a mut AlertWatch,
    did: tokio::sync::mpsc::UnboundedSender<Did>,
}

impl Observed<'_> {
    /// What the loop does next. Long enough for any load: it only ends a
    /// test that would otherwise hang.
    async fn next(did: &mut tokio::sync::mpsc::UnboundedReceiver<Did>) -> Did {
        tokio::time::timeout(Duration::from_secs(60), did.recv())
            .await
            .expect("the loop did nothing")
            .unwrap()
    }
}

impl HostReader for Observed<'_> {
    fn widens(&mut self, state: &ServiceState) -> bool {
        self.watch.widens(state)
    }

    fn wants(
        &mut self,
        state: &ServiceState,
        agent: &NativeTerminalAgentV1,
        authority: Option<&AgentCheckpointBindingAuthorityV1>,
    ) -> bool {
        self.watch.wants(state, agent, authority)
    }

    fn unread(&mut self, state: &ServiceState, agent: &NativeTerminalAgentV1) {
        self.watch.unread(state, agent);
    }

    fn read(&mut self, state: &ServiceState, reading: &HostReading) {
        self.watch.read(state, reading);
    }

    fn finish(&mut self, complete: bool) {
        self.watch.finish(complete);
        let _ = self.did.send(Did::Finished);
    }

    fn reads_between(&mut self, state: &ServiceState, between: Between) -> bool {
        let reads = self.watch.reads_between(state, between);
        if !reads {
            let _ = self.did.send(Did::SatOut(between));
        }
        reads
    }

    fn acts_on(&self, reading: &HostReading) -> bool {
        self.watch.acts_on(reading)
    }

    fn reads_working(&self) -> bool {
        self.watch.reads_working()
    }
}

/// A nudge that comes while the watch still raises what the loop's last pass
/// read waits, and the loop reads it as soon as the watch caught up, not with
/// the next pass.
#[tokio::test(flavor = "multi_thread")]
async fn a_nudge_that_waited_for_the_watch_is_read_once_it_caught_up() {
    let mut watched = Watched::new().await;
    for name in ["a", "b"] {
        watched.hosts.add(name, OTHER).await;
    }
    watched.hosts.show("a", approval("e1", 0, "attention-1"));
    watched.hosts.show("b", state("e1", 0, None));
    let _ = watched.hosts.probes();
    let (open, _held) = watched.pushes.hold();
    let nudges = watched.hosts.state.phone_hub.nudges();
    let Watched {
        hosts,
        pushes,
        watch,
        pass,
        ..
    } = &mut watched;
    let (did, mut done) = tokio::sync::mpsc::unbounded_channel();
    let mut observed = Observed { watch, did };
    let mut readers = [&mut observed as &mut dyn HostReader];
    let reading = pass.keep_reading(&hosts.state, &mut readers, &nudges);
    let checks = async {
        // The loop's first pass reads both, and a's alert waits to be sent.
        assert_eq!(Observed::next(&mut done).await, Did::Finished);
        assert_eq!(hosts.probes(), [["a", "b"]]);
        nudges.nudge("b-session");
        assert_eq!(
            Observed::next(&mut done).await,
            Did::SatOut(Between::Nudged)
        );
        assert_eq!(hosts.probes(), Vec::<Vec<String>>::new());
        open.send(()).unwrap();
        assert_eq!(Observed::next(&mut done).await, Did::Finished);
        assert_eq!(hosts.probes(), [["b"]]);
    };
    tokio::select! {
        () = reading => unreachable!("the loop reads until it is dropped"),
        () = checks => {}
    }
    *pushes.gate.lock().unwrap() = None;
    assert_eq!(
        pushes.take(),
        [alert("approval", "a", "e1:attention:attention-1")]
    );
}

/// The screen's alert about a session no Host of this computer answers for
/// goes out: an agent of this backend whose Host is silent, and a session
/// that is no agent of this backend at all, which costs no probe. A "not
/// here" is remembered: the next alert about that session within 30 s is
/// sent without a read.
#[tokio::test(flavor = "multi_thread")]
async fn the_screens_alert_about_an_agent_not_here_is_sent_and_not_read_again_soon() {
    let mut watched = Watched::new().await;
    watched.hosts.add("z", OTHER).await;
    watched
        .alert_as_the_loop_reads(screen_alert("z-session", "desktop:z:attention-1"))
        .await;
    watched
        .alert_as_the_loop_reads(screen_alert("remote-session", "desktop:remote:1"))
        .await;
    assert_eq!(
        watched.pushes.take(),
        [
            screens("desktop:remote:1"),
            screens("desktop:z:attention-1")
        ]
    );
    assert_eq!(watched.hosts.probes(), [["z"]]);

    watched
        .alert_as_the_loop_reads(screen_alert("z-session", "desktop:z:attention-2"))
        .await;
    assert_eq!(watched.pushes.take(), [screens("desktop:z:attention-2")]);
    assert_eq!(watched.hosts.probes(), Vec::<Vec<String>>::new());
}

/// A conversation sink whose every write ends as it holds.
struct Writes(HubAgentPromptResult);

impl ConversationSink for Writes {
    fn transcript(&self, _: TranscriptRequest) -> HubConversationTranscriptResult {
        unreachable!()
    }

    fn prompt(
        &self,
        _: PromptRequest,
        _: &dure_phone_hub::permission::PhonePermission,
    ) -> HubAgentPromptResult {
        self.0.clone()
    }

    fn background_work(&self, _: SessionRequest) -> HubAgentBackgroundWorkResult {
        unreachable!()
    }

    fn approval_answer(
        &self,
        _: ApprovalAnswerRequest,
        _: &dure_phone_hub::permission::PhonePermission,
    ) -> HubAgentPromptResult {
        self.0.clone()
    }

    fn question_answer(
        &self,
        _: QuestionAnswerRequest,
        _: &dure_phone_hub::permission::PhonePermission,
    ) -> HubAgentPromptResult {
        self.0.clone()
    }

    fn image(&self, _: ImageRequest) -> HubConversationImageResult {
        unreachable!()
    }

    fn watch(&self, _: SessionRequest) -> Result<Box<dyn Changes>, Refusal> {
        unreachable!()
    }
}

/// An approval answer a phone wrote through this hub makes the watch read
/// that agent soon, so one it set working goes on at the quick pace. One
/// the Host refused wrote nothing, and reads nothing (design 6.3).
#[tokio::test(flavor = "multi_thread")]
async fn a_phones_approval_answer_makes_the_watch_read_that_agent() {
    let mut watched = Watched::new().await;
    for name in ["a", "b"] {
        watched.hosts.add(name, OTHER).await;
        watched.hosts.show(name, approval("e1", 0, "attention-1"));
    }
    assert_eq!(watched.pass().await.len(), 2);
    let _ = watched.hosts.probes();
    let owner = watched.alerting().owner;
    let nudges = watched.hosts.state.phone_hub.nudges();
    let phone = |answer: HubAgentPromptResult| NudgedConversations {
        sink: Writes(answer),
        owner: Arc::clone(&owner),
        nudges: nudges.clone(),
    };
    let answer = || ApprovalAnswerRequest {
        workspace_id: "a-workspace".into(),
        session_id: "a-session".into(),
        expected_terminal_epoch: "e1".into(),
        attention_id: "attention-1".into(),
        choice: "approve".into(),
        shown: None,
    };
    let refused = HubAgentPromptResult::refused(ConversationRefusal::AttentionChanged, "answered");
    phone(refused).approval_answer(
        answer(),
        &dure_phone_hub::permission::PhonePermission::always(),
    );
    assert_eq!(watched.nudged().await, []);
    assert_eq!(watched.hosts.probes(), Vec::<Vec<String>>::new());

    watched.hosts.show("a", working("e1", 0));
    phone(HubAgentPromptResult::written("e1", "record-1")).approval_answer(
        answer(),
        &dure_phone_hub::permission::PhonePermission::always(),
    );
    assert_eq!(watched.nudged().await, []);
    assert_eq!(watched.hosts.probes(), [["a"]]);
    assert_eq!(watched.quickly().await, []);
    assert_eq!(watched.hosts.probes(), [["a"]]);
}

/// What a phone answered, an approval or a question, is in the backend's log
/// by IDs alone, whatever became of it (#2011).
#[tokio::test(flavor = "multi_thread")]
async fn a_phones_answers_are_on_record() {
    use dure_phone_hub::conversation::{AnsweredKind, PhoneAnswered};
    let watched = Watched::new().await;
    let conversations = NudgedConversations {
        sink: Writes(HubAgentPromptResult::written("e1", "record-1")),
        owner: watched.alerting().owner,
        nudges: watched.hosts.state.phone_hub.nudges(),
    };
    let session = format!("session-{}", "0a".repeat(16));
    let _ = crate::backend_log::take_recorded();
    for (kind, state) in [
        (AnsweredKind::Approval, AgentPromptState::WrittenToPty),
        (AnsweredKind::Question, AgentPromptState::Refused),
    ] {
        conversations.answered(PhoneAnswered {
            device_id: "device_0123456789abcdef",
            session_id: &session,
            attention_id: "attention-7",
            kind,
            state,
        });
    }
    let recorded = crate::backend_log::take_recorded();
    let said: Vec<_> = recorded
        .iter()
        .map(|event| {
            assert_eq!(event.name(), "phone_answered");
            ["phone", "session", "ask", "kind", "outcome"]
                .map(|field| event.field(field).unwrap().as_str().unwrap().to_owned())
        })
        .collect();
    let line = |kind: &str, outcome: &str| {
        [
            "device_0123456789abcdef",
            &session,
            "attention-7",
            kind,
            outcome,
        ]
        .map(str::to_owned)
    };
    assert_eq!(
        said,
        [line("approval", "written"), line("question", "refused")]
    );
}

/// Many nudges for one agent before the pass takes them are one read, and
/// nothing waits after it.
#[tokio::test(flavor = "multi_thread")]
async fn many_nudges_for_one_agent_are_one_probe() {
    let mut watched = Watched::new().await;
    for name in ["a", "b"] {
        watched.hosts.add(name, OTHER).await;
        watched.hosts.show(name, state("e1", 0, None));
    }
    assert_eq!(watched.pass().await, []);
    let _ = watched.hosts.probes();
    let nudges = watched.hosts.state.phone_hub.nudges();
    for _ in 0..5 {
        nudges.nudge("a-session");
    }
    nudges.nudge("b-session");
    assert_eq!(watched.nudged().await, []);
    assert_eq!(watched.hosts.probes(), [["a", "b"]]);
    assert_eq!(watched.nudged().await, []);
    assert_eq!(watched.hosts.probes(), Vec::<Vec<String>>::new());
}

/// While the watch's task still raises what a pass read, it sits out the
/// quick reads and the nudges too. A nudge waits for it, and is read once
/// the task caught up.
#[tokio::test(flavor = "multi_thread")]
async fn the_watch_sits_out_quick_reads_and_nudges_while_it_still_raises() {
    let mut watched = Watched::new().await;
    for name in ["a", "b"] {
        watched.hosts.add(name, OTHER).await;
    }
    watched.hosts.show("a", approval("e1", 0, "attention-1"));
    watched.hosts.show("b", working("e1", 0));
    let _ = watched.hosts.probes();
    let (open, _held) = watched.pushes.hold();
    watched.read_on().await;
    assert_eq!(watched.hosts.probes(), [["a", "b"]]);

    let state = &watched.hosts.state;
    state.phone_hub.nudges().nudge("a-session");
    let mut readers = [&mut watched.watch as &mut dyn HostReader];
    watched
        .pass
        .read_working(state, &mut readers)
        .await
        .unwrap();
    watched
        .pass
        .read_nudged(state, &mut readers, &state.phone_hub.nudges())
        .await
        .unwrap();
    assert_eq!(watched.hosts.probes(), Vec::<Vec<String>>::new());

    open.send(()).unwrap();
    watched.watch.settled().await;
    *watched.pushes.gate.lock().unwrap() = None;
    assert_eq!(
        watched.pushes.take(),
        [alert("approval", "a", "e1:attention:attention-1")]
    );
    assert_eq!(watched.nudged().await, []);
    assert_eq!(watched.hosts.probes(), [["a"]]);
}

/// While no screen is attached, the hub's catalog shows the approval the
/// watch last read of an agent on its row, and on no other: what the request
/// Allow once and Deny on the alert answer asks (design 5.5). Another request
/// replaces it. A reading that holds none, of an agent that exited, or in a
/// state the watch cannot read, takes it away: only the attention id the
/// reading holds is shown (question 3).
#[tokio::test(flavor = "multi_thread")]
async fn the_catalog_shows_the_approval_the_watch_last_read() {
    let mut watched = Watched::new().await;
    for name in ["a", "b"] {
        watched.hosts.add(name, OTHER).await;
    }
    watched
        .hosts
        .show("a", asking("e1", "attention-1", "Bash", &BOTH));
    watched.hosts.show("b", state("e1", 0, None));
    assert_eq!(
        watched.pass().await,
        [alert("approval", "a", "e1:attention:attention-1")]
    );
    assert_eq!(
        watched.approvals(&["a", "b"]).await,
        [("a-session".to_owned(), asks("attention-1", "Bash", &BOTH))]
    );

    let answers = ["approve", "deny"];
    watched
        .hosts
        .show("a", asking("e1", "attention-2", "Read", &answers));
    assert_eq!(watched.pass().await.len(), 1);
    assert_eq!(
        watched.approvals(&["a", "b"]).await,
        [(
            "a-session".to_owned(),
            asks("attention-2", "Read", &answers)
        )]
    );

    // Once its dialog is not on the terminal, it is shown without an answer.
    let mut elsewhere = asking("e1", "attention-2", "Read", &answers);
    elsewhere["approval_request"]["dialog_name"] = Value::Null;
    watched.hosts.show("a", elsewhere);
    assert_eq!(watched.pass().await, []);
    let shown = watched.approvals(&["a"]).await;
    assert_eq!(shown[0].1["request"]["choices"], json!([]));

    let mut exited = asking("e1", "attention-3", "Bash", &BOTH);
    exited["lifecycle"] = "exited".into();
    let mut unreadable = asking("e1", "attention-3", "Bash", &BOTH);
    unreadable["startup_gate"] = "a_gate_of_a_later_build".into();
    for gone in [state("e1", 0, None), exited, unreadable] {
        watched
            .hosts
            .show("a", asking("e1", "attention-2", "Read", &answers));
        watched.read().await;
        assert_eq!(watched.approvals(&["a"]).await.len(), 1);
        watched.hosts.show("a", gone.clone());
        watched.read().await;
        assert_eq!(watched.approvals(&["a"]).await, [], "{gone}");
    }
}

/// A request without both Allow once and Deny is never shown, as its alert
/// carries no answer: one without Deny, one with a choice this build does
/// not know, a failed turn, and a wait whose Host carries no request.
#[tokio::test(flavor = "multi_thread")]
async fn a_request_without_both_answers_is_never_shown() {
    let mut watched = Watched::new().await;
    let mut failed = asking("e1", "attention-1", "Bash", &BOTH);
    failed["attention"] = "error".into();
    let shows = [
        (
            "without-deny",
            asking("e1", "attention-1", "Bash", &["approve", "approve_always"]),
        ),
        (
            "unknown-choice",
            asking("e1", "attention-1", "Bash", &["approve", "deny", "later"]),
        ),
        ("failed", failed),
        ("bare", approval("e1", 0, "attention-1")),
    ];
    for (name, shown) in shows {
        watched.hosts.add(name, OTHER).await;
        watched.hosts.show(name, shown);
    }
    assert_eq!(watched.pass().await.len(), 4);
    let names = ["without-deny", "unknown-choice", "failed", "bare"];
    assert_eq!(watched.approvals(&names).await, []);
}

/// What the watch read stands while the agent's Host does not answer, as
/// what it heard does. Once a complete pass lists no agent bound to that
/// session, it is gone.
#[tokio::test(flavor = "multi_thread")]
async fn an_agent_no_pass_lists_any_more_shows_no_approval() {
    let mut watched = Watched::new().await;
    let agent_id = watched.hosts.add("a", OTHER).await;
    watched
        .hosts
        .show("a", asking("e1", "attention-1", "Bash", &BOTH));
    assert_eq!(watched.pass().await.len(), 1);
    watched.hosts.silence("a");
    assert_eq!(watched.pass().await, []);
    assert_eq!(watched.approvals(&["a"]).await.len(), 1);

    let store = &watched.hosts.state.store;
    let mut moved = store
        .agent_checkpoint_binding_authority(&agent_id)
        .await
        .unwrap()
        .unwrap();
    moved.binding.session_id = "a-moved-session".into();
    moved.binding.binding_generation += 1;
    moved.updated_at_ms += 1;
    store
        .upsert_agent_checkpoint_binding_authority(&moved)
        .await
        .unwrap();
    assert_eq!(watched.pass().await, []);
    assert_eq!(watched.approvals(&["a"]).await, []);
}

/// A pass that cannot read an agent's binding does not know which session it
/// is bound to: the approval read of it stands through that pass.
#[tokio::test(flavor = "multi_thread")]
async fn an_approval_stands_while_its_agents_binding_cannot_be_read() {
    let mut watched = Watched::new().await;
    watched.hosts.add("a", OTHER).await;
    watched
        .hosts
        .show("a", asking("e1", "attention-1", "Bash", &BOTH));
    assert_eq!(watched.pass().await.len(), 1);
    watched.hosts.corrupt_authority("a").await;
    assert_eq!(watched.pass().await, []);
    assert_eq!(watched.approvals(&["a"]).await.len(), 1);
}

/// The screen takes an approval's row over at its first published layout,
/// as the rest of the row (#1246 S4): until it publishes, and on a row it
/// does not seat, the approval the watch read is shown. The watch still
/// reads: once the screen left, its latest reading is shown.
#[tokio::test(flavor = "multi_thread")]
async fn the_screens_layout_takes_an_approval_with_its_row() {
    let mut watched = Watched::new().await;
    for name in ["a", "b"] {
        watched.hosts.add(name, OTHER).await;
    }
    watched
        .hosts
        .show("a", asking("e1", "attention-1", "Bash", &BOTH));
    watched
        .hosts
        .show("b", asking("e1", "attention-2", "Bash", &BOTH));
    assert_eq!(watched.pass().await.len(), 2);

    let screen = watched.attach_screen().await;
    assert_eq!(
        watched.approvals(&["a", "b"]).await.len(),
        2,
        "a screen that published nothing yet holds no row"
    );
    let kept = watched.hosts.state.phone_hub.kept_layout().await.unwrap();
    let seat = json!({
        "desktop": "Workspace", "project": "dure", "title": "Agent a", "order": 0,
        "presentation": { "projectName": "dure" },
    });
    kept.publish(SidebarLayout {
        placements: [(
            "a-session".to_owned(),
            serde_json::from_value(seat).unwrap(),
        )]
        .into(),
        desktop_order: vec!["Workspace".into()],
        ..SidebarLayout::default()
    });
    let unseated = ("b-session".to_owned(), asks("attention-2", "Bash", &BOTH));
    assert_eq!(
        watched.approvals(&["a", "b"]).await,
        std::slice::from_ref(&unseated)
    );
    watched
        .hosts
        .show("a", asking("e1", "attention-3", "Bash", &BOTH));
    watched.read().await;
    assert_eq!(
        watched.approvals(&["a", "b"]).await,
        std::slice::from_ref(&unseated)
    );

    drop(screen);
    let latest = [
        ("a-session".to_owned(), asks("attention-3", "Bash", &BOTH)),
        unseated,
    ];
    let deadline = std::time::Instant::now() + Duration::from_secs(60);
    while watched.approvals(&["a", "b"]).await != latest {
        assert!(
            std::time::Instant::now() < deadline,
            "the screen never left"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

/// What an approval asks is in the hub's rows before its alert reaches the
/// push service: a phone reads it as the alert arrives (S4 design 7). It is
/// written as the pass reads it, so an agent whose alert waits behind
/// another's is served too.
#[tokio::test(flavor = "multi_thread")]
async fn an_approval_is_in_the_rows_before_its_alert_goes() {
    let mut watched = Watched::new().await;
    for name in ["a", "b"] {
        watched.hosts.add(name, OTHER).await;
    }
    watched
        .hosts
        .show("a", asking("e1", "attention-1", "Bash", &BOTH));
    watched
        .hosts
        .show("b", asking("e1", "attention-2", "Bash", &BOTH));
    let (open, mut held) = watched.pushes.hold();
    watched.read_on().await;
    held.recv().await.unwrap();
    assert_eq!(
        watched.approvals(&["a", "b"]).await,
        [
            ("a-session".to_owned(), asks("attention-1", "Bash", &BOTH)),
            ("b-session".to_owned(), asks("attention-2", "Bash", &BOTH)),
        ],
        "the first alert is still at the push service"
    );
    open.send(()).unwrap();
    held.recv().await.unwrap();
    open.send(()).unwrap();
    watched.watch.settled().await;
    *watched.pushes.gate.lock().unwrap() = None;
    assert_eq!(
        watched.pushes.take(),
        [
            alert("approval", "a", "e1:attention:attention-1"),
            alert("approval", "b", "e1:attention:attention-2")
        ]
    );
}

/// While the watch's task is behind a slow push service, the approvals the
/// catalog serves still follow the Hosts: each pass is read for them, so
/// none goes stale behind the push service.
#[tokio::test(flavor = "multi_thread")]
async fn approvals_follow_the_hosts_while_the_watch_is_behind() {
    let mut watched = Watched::new().await;
    watched.hosts.add("a", OTHER).await;
    watched
        .hosts
        .show("a", asking("e1", "attention-1", "Bash", &BOTH));
    let (open, mut held) = watched.pushes.hold();
    watched.read_on().await;
    held.recv().await.unwrap();

    watched
        .hosts
        .show("a", asking("e1", "attention-2", "Read", &BOTH));
    watched.read_on().await;
    assert_eq!(
        watched.approvals(&["a"]).await,
        [("a-session".to_owned(), asks("attention-2", "Read", &BOTH))]
    );
    // A second word, for an alert the task should never have been told.
    open.send(()).unwrap();
    open.send(()).unwrap();
    watched.watch.settled().await;
    *watched.pushes.gate.lock().unwrap() = None;
    assert_eq!(
        watched.pushes.take(),
        [alert("approval", "a", "e1:attention:attention-1")],
        "the task sat the second pass out"
    );
}

/// While behind, the watch still writes for the hub as it stands: once the
/// hub no longer lets it reach a phone, it writes the rows no more, though
/// its task is told nothing.
#[tokio::test(flavor = "multi_thread")]
async fn a_watch_behind_stops_writing_once_it_reaches_no_phone() {
    let mut watched = Watched::new().await;
    watched.hosts.add("a", OTHER).await;
    watched
        .hosts
        .show("a", asking("e1", "attention-1", "Bash", &BOTH));
    let (open, mut held) = watched.pushes.hold();
    watched.read_on().await;
    held.recv().await.unwrap();
    assert_eq!(watched.approvals(&["a"]).await.len(), 1);

    watched.watch.on = false;
    watched.read_on().await;
    assert_eq!(watched.approvals(&["a"]).await, []);
    open.send(()).unwrap();
    watched.watch.settled().await;
    *watched.pushes.gate.lock().unwrap() = None;
}

/// With the watch off nothing is shown: what it read before goes with it.
#[tokio::test(flavor = "multi_thread")]
async fn with_the_watch_off_no_approval_is_shown() {
    let mut watched = Watched::new().await;
    watched.hosts.add("a", OTHER).await;
    watched
        .hosts
        .show("a", asking("e1", "attention-1", "Bash", &BOTH));
    assert_eq!(watched.pass().await.len(), 1);
    assert_eq!(watched.approvals(&["a"]).await.len(), 1);

    watched.watch.on = false;
    assert_eq!(watched.pass().await, []);
    assert_eq!(watched.approvals(&["a"]).await, []);

    watched.watch.on = true;
    assert_eq!(watched.pass().await, []);
    assert_eq!(watched.approvals(&["a"]).await.len(), 1);
}

/// What the watch read of an approval is never kept: not in the sidebar
/// layout the hub keeps, nor in `screen-layout.json` or the alert record.
/// After a restart nothing is shown until the watch reads again (question 3).
#[tokio::test(flavor = "multi_thread")]
async fn the_approval_the_watch_read_is_never_kept() {
    let mut watched = Watched::new().await;
    let kept = watched.hosts.state.phone_hub.kept_layout().await.unwrap();
    let seat = json!({
        "desktop": "Workspace", "project": "dure", "title": "Agent a", "order": 0,
        "presentation": { "projectName": "dure" },
    });
    kept.publish(SidebarLayout {
        placements: [(
            "a-session".to_owned(),
            serde_json::from_value(seat).unwrap(),
        )]
        .into(),
        desktop_order: vec!["Workspace".into()],
        ..SidebarLayout::default()
    });
    kept.screen_left();
    watched.hosts.add("a", OTHER).await;
    let mut shown = asking("e1", "attention-1", "Bash", &BOTH);
    shown["approval_request"]["summary"] = "never kept".into();
    watched.hosts.show("a", shown);
    assert_eq!(watched.pass().await.len(), 1);
    let shown = watched.approvals(&["a"]).await;
    assert_eq!(shown[0].1["request"]["summary"], "never kept");
    let seat = kept.layout().get().placements["a-session"].clone();
    assert_eq!(seat.presentation.unwrap().approval, None);

    watched.restart().await;
    let layout_file = watched
        .home
        .path()
        .join("phone-hub")
        .join(super::super::kept_layout::FILE);
    for file in [layout_file, watched.record()] {
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(text.contains("a-session"), "{}: {text}", file.display());
        assert!(
            !text.contains("never kept") && !text.contains("approval"),
            "{}: {text}",
            file.display()
        );
    }
    assert_eq!(watched.approvals(&["a"]).await, []);
    assert_eq!(watched.pass().await, []);
    assert_eq!(watched.approvals(&["a"]).await, shown);
}

#[tokio::test]
async fn grouped_limit_reaches_a_desktop_without_a_hosted_hub() {
    use crate::host_pass::tests::usage_limit;
    let home = tempfile::tempdir().unwrap();
    for round in 0..2 {
        let mut hosts = FakeHosts::new().await;
        for name in ["alpha", "beta", "silent"] {
            let agent_id = hosts.add(name, OTHER).await;
            if name == "silent" {
                hosts
                    .state
                    .agent_mutes
                    .set(
                        dure_app::AgentMuteV1 {
                            agent_id,
                            muted: true,
                        },
                        false,
                    )
                    .await
                    .unwrap();
            }
            let mut failure = usage_limit("stop");
            failure["terminal_epoch"] = format!("{name}-terminal").into();
            hosts.inspect(name, OTHER, &failure);
            hosts.show(name, failure);
        }
        hosts.state.phone_hub.notices = crate::phone_hub::notices::Notices::new(home.path(), true);
        let state = Arc::new(hosts.state);
        let (_, mut events) = state.phone_hub.notices.join().unwrap();
        let agent = AgentIdV1::new("alpha").unwrap();
        let now = crate::now_ms().unwrap();
        assert!(
            owns_limit(
                &state,
                &agent,
                "hmux:alpha-session:alpha-terminal:attention:stop",
                now
            )
            .await
        );
        for stale in [
            "hmux:alpha-session:old:attention:stop",
            "hmux:alpha-session:alpha-terminal:attention:old",
        ] {
            assert!(!owns_limit(&state, &agent, stale, now).await);
        }
        let mut pass = HostPass::default();
        let mut watch = AlertWatch::new(&state);
        pass.read(&state, &mut [&mut watch as &mut dyn HostReader])
            .await
            .unwrap();
        watch.settled().await;
        if round == 0 {
            let event = events.try_recv().expect("one notice for the two agents");
            assert!(
                !serde_json::to_string(&event.limit)
                    .unwrap()
                    .contains("account-a")
            );
            assert_eq!(
                event.text,
                "2 agents stopped. This account is at its usage limit."
            );
        }
        assert!(events.try_recv().is_err());
    }
}

fn claude_terminal_dialog(epoch: &str, attention_id: &str) -> Value {
    let mut state = state(epoch, 0, Some(("input_required", attention_id)));
    state["input_reason"] = "terminal_dialog".into();
    state
}

/// Claude shows its account limit in a `terminal_dialog`, which reaches the
/// Host as `input_required` (#2662, #4724). Once `native_limits` confirms it
/// is a limit (with or without a known reset), the phone receives the limit
/// notice naming the agent instead of "An agent is waiting for your answer.".
/// A non-limit Claude dialog is held until ruled out, then alerts as a question.
#[tokio::test(flavor = "multi_thread")]
async fn claude_limit_dialog_sends_limit_notice_instead_of_question_alert() {
    use crate::agent_recovery::{LimitDecisionV1, ReachedRefreshV1};

    let mut watched = Watched::hosting().await;
    let phone = watched.phone("aa", PushPreference::All);
    watched
        .alerting()
        .owner
        .follow_rules(dure_phone_hub::alerts::AlertRules {
            agent_messages: true,
        });
    watched.hosts.state.phone_hub.notices =
        crate::phone_hub::notices::Notices::new(watched.home.path(), true);

    // Seed baseline working readings for three Claude agents so the next pass
    // sees fresh dialog transitions rather than a first-look seed.
    let agent_reset = watched.hosts.add("reset-agent", "claude").await;
    let agent_no_reset = watched.hosts.add("no-reset-agent", "claude").await;
    let agent_plain = watched.hosts.add("plain-agent", "claude").await;
    for name in ["reset-agent", "no-reset-agent", "plain-agent"] {
        let mut working = state(&format!("{name}-terminal"), 0, None);
        working["activity"] = "working".into();
        watched.hosts.inspect(name, "claude", &working);
        watched.hosts.show(name, working);
    }
    assert_eq!(watched.pass().await, []);

    // All three now show terminal_dialog.
    // - reset-agent: confirmed limit WITH a known reset 1 hour ahead.
    // - no-reset-agent: confirmed limit WITHOUT a known reset (Undecided).
    // - plain-agent: not yet decided (Unread) -> held on Pass 1.
    let d_reset = claude_terminal_dialog("reset-agent-terminal", "dialog-reset");
    let d_no_reset = claude_terminal_dialog("no-reset-agent-terminal", "dialog-no-reset");
    let d_plain = claude_terminal_dialog("plain-agent-terminal", "dialog-plain");
    watched.hosts.inspect("reset-agent", "claude", &d_reset);
    watched.hosts.show("reset-agent", d_reset);
    watched
        .hosts
        .inspect("no-reset-agent", "claude", &d_no_reset);
    watched.hosts.show("no-reset-agent", d_no_reset);
    watched.hosts.inspect("plain-agent", "claude", &d_plain);
    watched.hosts.show("plain-agent", d_plain);

    let now_ms = watched.clock.load(Ordering::SeqCst) as i64;
    let reset_at_ms = now_ms + 3_600_000;
    let state = Arc::new(watched.hosts.state);
    let (_, mut events) = state.phone_hub.notices.join().unwrap();
    let clock = Arc::clone(&watched.clock);
    let read_clock = move || clock.load(Ordering::SeqCst);
    let mut pass = HostPass::default();
    let mut watch = AlertWatch::start(&state, Arc::downgrade(&state), Arc::new(read_clock));

    state.native_limits.decide(
        &agent_reset,
        "reset-agent-terminal",
        "dialog-reset",
        LimitDecisionV1::Reached {
            models: None,
            resets_at_ms: reset_at_ms,
            refresh: ReachedRefreshV1::UntilEpisodeEnds,
        },
        None,
    );
    state.native_limits.decide(
        &agent_no_reset,
        "no-reset-agent-terminal",
        "dialog-no-reset",
        LimitDecisionV1::Undecided { read_at_ms: None },
        None,
    );
    state.native_limits.decide(
        &agent_plain,
        "plain-agent-terminal",
        "dialog-plain",
        LimitDecisionV1::Unread {
            first_looked_at_ms: now_ms,
        },
        None,
    );

    assert!(
        owns_limit(
            &state,
            &agent_reset,
            "hmux:reset-agent-session:reset-agent-terminal:attention:dialog-reset",
            now_ms,
        )
        .await
    );
    assert!(
        owns_limit(
            &state,
            &agent_no_reset,
            "hmux:no-reset-agent-session:no-reset-agent-terminal:attention:dialog-no-reset",
            now_ms,
        )
        .await
    );
    assert!(
        !owns_limit(
            &state,
            &agent_plain,
            "hmux:plain-agent-session:plain-agent-terminal:attention:dialog-plain",
            now_ms,
        )
        .await
    );

    pass.read(&state, &mut [&mut watch as &mut dyn HostReader])
        .await
        .unwrap();
    watch.settled().await;

    // Collect the two desktop/hub limit notices: one with reset, one without.
    let mut noticed = Vec::new();
    while let Ok(event) = events.try_recv() {
        noticed.push(event);
    }
    assert_eq!(
        noticed.len(),
        2,
        "both limit dialogs produce a limit notice"
    );
    let reset_event = noticed
        .iter()
        .find(|e| e.sender.as_ref().map(|s| s.key.as_str()) == Some("reset-agent-session"))
        .expect("limit notice for reset-agent");
    assert!(
        reset_event.text.contains("It stopped.")
            && reset_event.text.contains("at its usage limit.")
            && reset_event.text.contains("It resets in "),
        "unexpected reset text: {}",
        reset_event.text
    );
    let no_reset_event = noticed
        .iter()
        .find(|e| e.sender.as_ref().map(|s| s.key.as_str()) == Some("no-reset-agent-session"))
        .expect("limit notice for no-reset-agent");
    assert_eq!(
        no_reset_event.text,
        "It stopped. This account is at its usage limit."
    );

    // Wait for the two phone notice pushes; verify zero Question ("input") pushes!
    let mut sent = Vec::new();
    for _ in 0..50 {
        sent.extend(watched.pushes.take());
        if sent.len() >= 2 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(sent.len(), 2, "got pushes: {sent:?}");
    assert!(
        sent.iter().all(|(_, kind, _)| kind == "message"),
        "expected only notice ('message') pushes, got: {sent:?}"
    );
    for event in &noticed {
        let answer =
            state
                .phone_hub
                .notices
                .store
                .answer(&event.id, &phone, std::time::Instant::now());
        assert_eq!(answer.limit_count, None);
    }

    // Pass 2: once recovery rules plain-agent out as NeverALimit, its normal
    // Question ("input") alert goes through cleanly. Also verify that a
    // Producer::Screen Question alert for reset-agent is suppressed by
    // owns_limit_for_session, and that forgetting reset-agent's native_limits
    // after it was heard never leaks a spurious Question alert.
    assert!(
        owns_limit_for_session(
            &state,
            "reset-agent-session",
            "hmux:reset-agent-session:reset-agent-terminal:attention:dialog-reset",
            now_ms,
        )
        .await
    );
    state.native_limits.forget(&agent_reset);
    watched.clock.fetch_add(50_000, Ordering::SeqCst);
    state.native_limits.decide(
        &agent_plain,
        "plain-agent-terminal",
        "dialog-plain",
        LimitDecisionV1::NeverALimit,
        None,
    );
    pass.read(&state, &mut [&mut watch as &mut dyn HostReader])
        .await
        .unwrap();
    watch.settled().await;
    assert_eq!(
        watched.pushes.take(),
        [alert(
            "input",
            "plain-agent",
            "plain-agent-terminal:attention:dialog-plain"
        )]
    );
}

/// With automatic recovery active and a Claude limit dialog still waiting on
/// a fresh usage reading (`LimitDecisionV1::Undecided`), `LimitNotices` waits
/// (`AwaitsReading`) rather than alerting prematurely after 30 s.
#[tokio::test(flavor = "multi_thread")]
async fn claude_limit_dialog_with_active_recovery_waits_for_usage_reading() {
    use crate::agent_recovery::LimitDecisionV1;

    let mut watched = Watched::hosting().await;
    let _phone = watched.phone("aa", PushPreference::All);
    watched
        .alerting()
        .owner
        .follow_rules(dure_phone_hub::alerts::AlertRules {
            agent_messages: true,
        });
    watched.hosts.state.phone_hub.notices =
        crate::phone_hub::notices::Notices::new(watched.home.path(), true);

    let agent = watched.hosts.add("waiting-reading", "claude").await;
    let mut working = state("waiting-reading-terminal", 0, None);
    working["activity"] = "working".into();
    watched.hosts.inspect("waiting-reading", "claude", &working);
    watched.hosts.show("waiting-reading", working);
    assert_eq!(watched.pass().await, []);

    let dialog = claude_terminal_dialog("waiting-reading-terminal", "dialog-wait");
    watched.hosts.inspect("waiting-reading", "claude", &dialog);
    watched.hosts.show("waiting-reading", dialog);

    let now_ms = watched.clock.load(Ordering::SeqCst) as i64;
    let state = Arc::new(watched.hosts.state);
    state
        .store
        .put_provider_recovery_policy(
            &ProviderRecoveryPolicyPutV1 {
                schema_version: 1,
                provider_id: ProviderIdV1::new("claude").unwrap(),
                expected_revision: 0,
                idempotency_key: "enable-claude-recovery".into(),
                enabled: true,
                accounts: Vec::new(),
                continue_after_reset: false,
                groups: Vec::new(),
            },
            now_ms,
        )
        .await
        .unwrap();
    state.native_limits.decide(
        &agent,
        "waiting-reading-terminal",
        "dialog-wait",
        LimitDecisionV1::Undecided { read_at_ms: None },
        None,
    );

    let (_, mut events) = state.phone_hub.notices.join().unwrap();
    let clock = Arc::clone(&watched.clock);
    let read_clock = move || clock.load(Ordering::SeqCst);
    let mut pass = HostPass::default();
    let mut watch = AlertWatch::start(&state, Arc::downgrade(&state), Arc::new(read_clock));

    // Pass 1 (t = 0) and Pass 2 (t = +35 s): still settling via AwaitsReading,
    // so neither a Question push nor a premature LimitNotice fires.
    pass.read(&state, &mut [&mut watch as &mut dyn HostReader])
        .await
        .unwrap();
    watch.settled().await;
    watched.clock.fetch_add(35_000, Ordering::SeqCst);
    pass.read(&state, &mut [&mut watch as &mut dyn HostReader])
        .await
        .unwrap();
    watch.settled().await;
    assert_eq!(watched.pushes.take(), []);
    assert!(events.try_recv().is_err());
}

/// While account recovery is moving a Claude agent off its limit dialog to
/// another account, neither a Question alert nor a LimitNotice is sent.
#[tokio::test(flavor = "multi_thread")]
async fn claude_limit_dialog_under_active_recovery_sends_neither_question_nor_limit_notice() {
    use dure_app::{ProviderCredentialProfileV1, ProviderRecoveryAccountV1};

    let mut watched = Watched::hosting().await;
    let _phone = watched.phone("aa", PushPreference::All);
    watched
        .alerting()
        .owner
        .follow_rules(dure_phone_hub::alerts::AlertRules {
            agent_messages: true,
        });
    watched.hosts.state.phone_hub.notices =
        crate::phone_hub::notices::Notices::new(watched.home.path(), true);

    let agent = watched.hosts.add("moving", "claude").await;
    watched.hosts.converse("moving").await;
    let mut working = state("moving-terminal", 0, None);
    working["activity"] = "working".into();
    watched.hosts.inspect("moving", "claude", &working);
    watched.hosts.show("moving", working);
    assert_eq!(watched.pass().await, []);

    let dialog = claude_terminal_dialog("moving-terminal", "dialog-move");
    watched.hosts.inspect("moving", "claude", &dialog);
    watched.hosts.show("moving", dialog);

    let now_ms = watched.clock.load(Ordering::SeqCst) as i64;
    let state = Arc::new(watched.hosts.state);
    let account = |id: &str, name: &str| ProviderRecoveryAccountV1 {
        profile: ProviderCredentialProfileV1 {
            schema_version: 1,
            provider_id: ProviderIdV1::new("claude").unwrap(),
            reference_id: id.into(),
            credential_generation: format!("gen-{id}"),
        },
        name: name.into(),
    };
    state
        .store
        .put_provider_recovery_policy(
            &ProviderRecoveryPolicyPutV1 {
                schema_version: 1,
                provider_id: ProviderIdV1::new("claude").unwrap(),
                expected_revision: 0,
                idempotency_key: "claude-move-pool".into(),
                enabled: true,
                accounts: vec![
                    account("account-a", "Work A"),
                    account("account-b", "Work B"),
                ],
                continue_after_reset: false,
                groups: Vec::new(),
            },
            now_ms,
        )
        .await
        .unwrap();
    let failure = AgentNativeTurnFailureV1 {
        terminal_epoch: "moving-terminal".into(),
        attention_id: "dialog-move".into(),
        reason: AgentTurnFailureReasonV1::UsageLimit,
        observed_at_ms: now_ms,
        turn_completed_count: None,
        limit_resets_at_ms: None,
        source_credential_generation: None,
    };
    assert!(
        state
            .store
            .prepare_agent_recovery(&agent, now_ms, Some((&failure).into()))
            .await
            .unwrap()
            .is_some(),
        "active native recovery attempt should be prepared"
    );

    let (_, mut events) = state.phone_hub.notices.join().unwrap();
    let clock = Arc::clone(&watched.clock);
    let read_clock = move || clock.load(Ordering::SeqCst);
    let mut pass = HostPass::default();
    let mut watch = AlertWatch::start(&state, Arc::downgrade(&state), Arc::new(read_clock));

    pass.read(&state, &mut [&mut watch as &mut dyn HostReader])
        .await
        .unwrap();
    watch.settled().await;
    assert_eq!(watched.pushes.take(), []);
    assert!(events.try_recv().is_err());
}

/// When the phone's "Messages from agents" switch is off (`agent_messages:
/// false`), notices are held back by `held_by_rules`, so the phone receives
/// the old Question/Failure alert instead once recovery is not moving the
/// agent — for both Claude's limit dialog and a failed turn at a usage limit
/// (#4724). The desktop notice feed still receives the limit notices.
#[tokio::test(flavor = "multi_thread")]
async fn with_agent_messages_off_phone_keeps_old_alerts_for_limit_dialog_and_failed_turn() {
    use crate::agent_recovery::{LimitDecisionV1, ReachedRefreshV1};
    use crate::host_pass::tests::usage_limit;
    use dure_app::{ProviderCredentialProfileV1, ProviderRecoveryAccountV1};

    let mut watched = Watched::hosting().await;
    let _phone = watched.phone("aa", PushPreference::All);
    watched
        .alerting()
        .owner
        .follow_rules(dure_phone_hub::alerts::AlertRules {
            agent_messages: false,
        });
    watched.hosts.state.phone_hub.notices =
        crate::phone_hub::notices::Notices::new(watched.home.path(), true);

    let agent_dialog = watched.hosts.add("dialog-stopped", "claude").await;
    let _agent_failed = watched.hosts.add("turn-failed", "gemini").await;
    let agent_moving = watched.hosts.add("dialog-moving", "claude").await;
    watched.hosts.converse("dialog-moving").await;
    for (name, provider) in [
        ("dialog-stopped", "claude"),
        ("turn-failed", "gemini"),
        ("dialog-moving", "claude"),
    ] {
        let mut working = state(&format!("{name}-terminal"), 0, None);
        working["activity"] = "working".into();
        watched.hosts.inspect(name, provider, &working);
        watched.hosts.show(name, working);
    }
    assert_eq!(watched.pass().await, []);

    let d_stopped = claude_terminal_dialog("dialog-stopped-terminal", "dialog-1");
    watched
        .hosts
        .inspect("dialog-stopped", "claude", &d_stopped);
    watched.hosts.show("dialog-stopped", d_stopped);

    let mut failed = usage_limit("limit-1");
    failed["terminal_epoch"] = "turn-failed-terminal".into();
    watched.hosts.inspect("turn-failed", "gemini", &failed);
    watched.hosts.show("turn-failed", failed);

    let d_moving = claude_terminal_dialog("dialog-moving-terminal", "dialog-move-1");
    watched.hosts.inspect("dialog-moving", "claude", &d_moving);
    watched.hosts.show("dialog-moving", d_moving);

    let now_ms = watched.clock.load(Ordering::SeqCst) as i64;
    let state = Arc::new(watched.hosts.state);
    let account = |id: &str, name: &str| ProviderRecoveryAccountV1 {
        profile: ProviderCredentialProfileV1 {
            schema_version: 1,
            provider_id: ProviderIdV1::new("claude").unwrap(),
            reference_id: id.into(),
            credential_generation: format!("gen-{id}"),
        },
        name: name.into(),
    };
    // Enable a Claude recovery pool so `dialog-moving` has an active move
    // attempt; `dialog-stopped` gets a stopped attempt below to simulate
    // recovery leaving it stopped while `dialog-moving` is still underway.
    state
        .store
        .put_provider_recovery_policy(
            &ProviderRecoveryPolicyPutV1 {
                schema_version: 1,
                provider_id: ProviderIdV1::new("claude").unwrap(),
                expected_revision: 0,
                idempotency_key: "claude-pool-messages-off".into(),
                enabled: true,
                accounts: vec![
                    account("account-a", "Work A"),
                    account("account-b", "Work B"),
                ],
                continue_after_reset: false,
                groups: Vec::new(),
            },
            now_ms,
        )
        .await
        .unwrap();

    let stopped_failure = AgentNativeTurnFailureV1 {
        terminal_epoch: "dialog-stopped-terminal".into(),
        attention_id: "dialog-1".into(),
        reason: AgentTurnFailureReasonV1::UsageLimit,
        observed_at_ms: now_ms,
        turn_completed_count: None,
        limit_resets_at_ms: None,
        source_credential_generation: None,
    };
    let stopped_id = state
        .store
        .prepare_agent_recovery(&agent_dialog, now_ms, Some((&stopped_failure).into()))
        .await
        .unwrap()
        .unwrap()
        .attempt_id()
        .to_owned();
    state
        .store
        .stop_agent_recovery(&stopped_id, &AgentRecoveryStopV1::Exhausted)
        .await
        .unwrap();
    state.native_limits.decide(
        &agent_dialog,
        "dialog-stopped-terminal",
        "dialog-1",
        LimitDecisionV1::Reached {
            models: None,
            resets_at_ms: now_ms + 3_600_000,
            refresh: ReachedRefreshV1::UntilEpisodeEnds,
        },
        None,
    );

    let moving_failure = AgentNativeTurnFailureV1 {
        terminal_epoch: "dialog-moving-terminal".into(),
        attention_id: "dialog-move-1".into(),
        reason: AgentTurnFailureReasonV1::UsageLimit,
        observed_at_ms: now_ms,
        turn_completed_count: None,
        limit_resets_at_ms: None,
        source_credential_generation: None,
    };
    let moving_id = state
        .store
        .prepare_agent_recovery(&agent_moving, now_ms, Some((&moving_failure).into()))
        .await
        .unwrap()
        .unwrap()
        .attempt_id()
        .to_owned();

    let (_, mut events) = state.phone_hub.notices.join().unwrap();
    let clock = Arc::clone(&watched.clock);
    let read_clock = move || clock.load(Ordering::SeqCst);
    let mut pass = HostPass::default();
    let mut watch = AlertWatch::start(&state, Arc::downgrade(&state), Arc::new(read_clock));

    // Pass 1: both stopped stops send their old phone alerts (`input` and
    // `failure`), desktop still receives the limit notices, and the moving
    // dialog sends nothing while recovery is underway.
    pass.read(&state, &mut [&mut watch as &mut dyn HostReader])
        .await
        .unwrap();
    watch.settled().await;
    assert_eq!(
        watched.pushes.take(),
        [
            alert(
                "failure",
                "turn-failed",
                "turn-failed-terminal:attention:limit-1"
            ),
            alert(
                "input",
                "dialog-stopped",
                "dialog-stopped-terminal:attention:dialog-1"
            ),
        ]
    );
    let mut desktop_notices = Vec::new();
    while let Ok(event) = events.try_recv() {
        desktop_notices.push(event);
    }
    assert_eq!(
        desktop_notices.len(),
        2,
        "desktop still receives limit notices while phone agent_messages is off"
    );

    // Pass 2: once recovery gives up on `dialog-moving`, the phone now gets
    // the old Question (`input`) alert for it.
    state
        .store
        .stop_agent_recovery(&moving_id, &AgentRecoveryStopV1::Exhausted)
        .await
        .unwrap();
    pass.read(&state, &mut [&mut watch as &mut dyn HostReader])
        .await
        .unwrap();
    watch.settled().await;
    assert_eq!(
        watched.pushes.take(),
        [alert(
            "input",
            "dialog-moving",
            "dialog-moving-terminal:attention:dialog-move-1"
        )]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_subscribed_approval_reaches_the_phone_before_the_next_pass() {
    let mut watched = Watched::new().await;
    let agent = watched.hosts.add("a", OTHER).await;
    watched.hosts.show("a", state("a-terminal", 0, None));
    assert_eq!(watched.pass().await, []);
    let nudges = watched.hosts.state.phone_hub.nudges();
    let change = watched
        .pass
        .subscribed_host(&watched.hosts.state, &agent, &nudges)
        .await;
    watched.hosts.show("a", approval("a-terminal", 0, "ask"));
    change();
    assert_eq!(
        watched.nudged().await,
        [alert("approval", "a", "a-terminal:attention:ask")]
    );
    assert_eq!(watched.hosts.probes(), [["a"], ["a"]]);
    assert_eq!(watched.pass().await, []);
    assert!(watched.hosts.probes().is_empty());
}

// A steady minute after the initial listing and attach. Each agent reports
// progress every two seconds, staggered to give every report its own read.
async fn streaming_minute(phone: bool, subscribe: bool) -> (usize, usize) {
    use crate::host_pass::ProviderConversations;
    use hmux_client::FrameBody;
    let mut watched = if phone {
        Watched::new().await
    } else {
        Watched::hosting().await
    };
    let nudges = watched.hosts.state.phone_hub.nudges();
    let mut streams = Vec::new();
    for name in ["a", "b", "c", "d", "e"] {
        let agent = watched.hosts.add(name, RECOVERING).await;
        let runtime = working(&format!("{name}-terminal"), 0);
        watched.hosts.show(name, runtime.clone());
        if subscribe {
            let send = watched
                .pass
                .host_stream(&watched.hosts.state, &agent, &nudges)
                .await;
            send(FrameBody::AgentRuntimeState(
                serde_json::from_value(runtime.clone()).unwrap(),
            ));
            streams.push((send, runtime));
        }
    }
    let state = &watched.hosts.state;
    let pass = &mut watched.pass;
    let watch = &mut watched.watch;
    let mut listed = ProviderConversations;
    pass.read(state, &mut [&mut listed, watch]).await.unwrap();
    watch.settled().await;
    pass.read_nudged(state, &mut [&mut listed, watch], &nudges)
        .await
        .unwrap();
    watch.settled().await;
    watched.hosts.probes();

    for second in 1..=60 {
        if subscribe {
            for i in (second % 2..5).step_by(2) {
                let (send, runtime) = &mut streams[i];
                runtime["revision"] = (second + 1).to_string().into();
                runtime["observed_through_output_seq"] = second.to_string().into();
                runtime["progress"] = json!({
                    "report": {"source_id":"codex", "sequence":second.to_string(),
                               "phase":"thinking", "message_turns":[]},
                    "last_activity_unix_ms": (second * 1000).to_string(),
                    "quiet_threshold_ms":"300000", "progress_unconfirmed":false,
                });
                send(FrameBody::AgentRuntimeState(
                    serde_json::from_value(runtime.clone()).unwrap(),
                ));
                pass.read_nudged(state, &mut [&mut listed, watch], &nudges)
                    .await
                    .unwrap();
                watch.settled().await;
            }
        }
        if second % 15 == 0 {
            pass.read(state, &mut [&mut listed, watch]).await.unwrap();
        } else if second % 5 == 0 {
            pass.read_working(state, &mut [&mut listed, watch])
                .await
                .unwrap();
        }
        watch.settled().await;
    }
    let probes = watched.hosts.probes();
    (probes.len(), probes.iter().map(Vec::len).sum())
}

#[tokio::test(flavor = "multi_thread")]
async fn progress_only_frames_never_start_a_probe() {
    let mut counts = Vec::new();
    for phone in [false, true] {
        for subscribe in [false, true] {
            counts.push(streaming_minute(phone, subscribe).await);
        }
    }
    assert_eq!(counts, [(4, 20), (4, 20), (12, 60), (4, 20)]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_busy_watch_sitting_out_a_pass_leaves_here_for_its_own_read() {
    use crate::host_pass::Due;
    let mut watched = Watched::new().await;
    let agent = watched.hosts.add("a", OTHER).await;
    watched.hosts.show("a", approval("a-terminal", 0, "ask"));
    let (open, mut held) = watched.pushes.hold();
    watched.read_on().await;
    held.recv().await.unwrap();
    watched.read_on().await;
    assert!(!watched.watch.runs);
    watched.hosts.show("a", state("a-terminal", 1, None));
    let state = &watched.hosts.state;
    let nudges = state.phone_hub.nudges();
    nudges.wait_long();
    let change = watched.pass.subscribed_host(state, &agent, &nudges).await;
    state.child_hosts.watch_uninspected([agent.clone()].into());
    let mut child = state.child_hosts.reader();
    child.finish(true);
    state.child_hosts.take_due();
    state
        .wake_watch
        .watch_session(&WorkflowSessionGenerationV1 {
            session_id: "a-session".into(),
            workspace_id: "a-workspace".into(),
            provider_id: ProviderIdV1::new(OTHER).unwrap(),
            runner_principal: "a-runner".into(),
            runner_instance: "a-instance".into(),
            channel_epoch: "1".into(),
            host_instance_id: "a-host".into(),
            terminal_epoch: "a-terminal".into(),
        });
    let mut wake = state.wake_watch.reader();
    let mut here = std::pin::pin!(nudges.here("a-session"));
    assert!(futures_util::poll!(&mut here).is_pending());
    change();
    watched
        .pass
        .read_nudged(
            state,
            &mut [&mut watched.watch, &mut child, &mut wake],
            &nudges,
        )
        .await
        .unwrap();
    assert_eq!(state.child_hosts.take_due(), Due::These([agent].into()));
    assert_eq!(state.wake_watch.take_flush_due().len(), 1);
    assert_eq!(watched.hosts.probes(), [["a"], ["a"], ["a"]]);
    let answer = futures_util::poll!(&mut here);
    open.send(()).unwrap();
    watched.watch.settled().await;
    assert!(
        answer.is_pending(),
        "the child and wake cannot answer for the phone: {answer:?}"
    );
    watched
        .pass
        .read_nudged(
            state,
            &mut [&mut watched.watch, &mut child, &mut wake],
            &nudges,
        )
        .await
        .unwrap();
    assert_eq!(watched.hosts.probes(), [["a"]]);
    assert_eq!(here.await, Some(true));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_read_without_the_watch_cannot_answer_here_or_cache_a_miss() {
    let mut watched = Watched::new().await;
    watched.hosts.add("a", OTHER).await;
    watched.hosts.show("a", state("a-terminal", 0, None));
    let state = &watched.hosts.state;
    let nudges = state.phone_hub.nudges();
    nudges.wait_long();
    let mut here = std::pin::pin!(nudges.here("a-session"));
    assert!(futures_util::poll!(&mut here).is_pending());
    let mut other = crate::host_pass::tests::between_reader();
    watched
        .pass
        .read_nudged(state, &mut [&mut other], &nudges)
        .await
        .unwrap();
    assert!(futures_util::poll!(&mut here).is_pending());
    let mut again = std::pin::pin!(nudges.here("a-session"));
    assert!(futures_util::poll!(&mut again).is_pending());
    watched
        .pass
        .read_nudged(state, &mut [&mut watched.watch], &nudges)
        .await
        .unwrap();
    assert_eq!(here.await, Some(true));
    assert_eq!(again.await, Some(true));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_screen_does_not_hide_an_alert_when_another_reader_retries_a_change() {
    let mut watched = Watched::new().await;
    let agent = watched.hosts.add("a", OTHER).await;
    watched.hosts.show("a", state("a-terminal", 0, None));
    assert_eq!(watched.pass().await, []);
    let _screen = watched.attach_screen().await;
    let nudges = watched.hosts.state.phone_hub.nudges();
    let change = watched
        .pass
        .subscribed_host(&watched.hosts.state, &agent, &nudges)
        .await;
    let mut other = crate::host_pass::tests::between_reader();
    watched.hosts.silence("a");
    change();
    watched
        .pass
        .read_nudged(
            &watched.hosts.state,
            &mut [&mut watched.watch, &mut other],
            &nudges,
        )
        .await
        .unwrap();
    watched.watch.settled().await;
    assert!(watched.pushes.take().is_empty());
    watched.hosts.show("a", approval("a-terminal", 0, "ask"));
    watched
        .pass
        .read_working(&watched.hosts.state, &mut [&mut watched.watch, &mut other])
        .await
        .unwrap();
    watched.watch.settled().await;
    assert_eq!(watched.hosts.probes(), [["a"], ["a"], ["a"]]);
    assert_eq!(
        watched.pushes.take(),
        [alert("approval", "a", "a-terminal:attention:ask")]
    );
}
