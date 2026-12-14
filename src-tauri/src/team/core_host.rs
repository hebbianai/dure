//! A team host for tests, which the app reaches as it reaches a real one:
//! through a relay, with TLS and the hub client. The team core decides what it
//! answers, from a store in memory, so it is honest until a test gives it a
//! [`Lie`] to tell.

use std::net::TcpListener;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use dure_hub_protocol::hello::HubRequest;
use dure_hub_protocol::team::{MAX_TEAM_PAGE_BYTES, MAX_TEAM_REQUEST_BYTES, MAX_TEAM_SMALL_BYTES};
use dure_relay::{DialRate, Relay, RelayLimits};
use dure_team::frame::{FromHost, ToHost};
use dure_team::host::{
    Answer, Caller, Command, Founding, HostFacts as _, Newcomer, Query, Refusal, Reply, Route,
};
use dure_team::id::{ClientId, InviteId, KeystoreClass, OrgId};
use dure_team::identity::{
    Attestation, Credential, HostFingerprint, IdentityKeys, KeyUnavailable, Opener, PublicKey,
    SentCommand, Session, Signature, SigningInput,
};
use dure_team::member::Device;
use dure_team::memory::MemoryHost;
use dure_team::policy::{Attested, Context, Policy};
use dure_team_qa::host::{HostIdentity, Incoming, ScriptedHost, Session as Line};
use serde::Serialize;
use serde_json::{json, Value};

use super::client::host_fingerprint;
use super::hosting::{HostingError, HostingHub};
use super::{keys, lock};

/// How long the host waits for a frame that has to come.
const WAIT: Duration = Duration::from_secs(20);

/// How long a watch says nothing before it says so (D0 9.3).
const QUIET_AFTER: Duration = Duration::from_secs(8);

/// How often a watch looks for something new.
const LOOK_EVERY: Duration = Duration::from_millis(20);

/// One question or command as the host read it.
pub(super) struct Asked<'a> {
    /// The device that asks.
    pub(super) by: &'a Device,
    pub(super) frame: &'a Value,
}

impl Asked<'_> {
    /// The query's name, when this is one.
    pub(super) fn reads(&self) -> Option<&str> {
        self.frame.pointer("/document/read").and_then(Value::as_str)
    }

    /// The command's name, when this is one.
    pub(super) fn does(&self) -> Option<&str> {
        self.frame.pointer("/document/do").and_then(Value::as_str)
    }

    pub(super) fn watches(&self) -> bool {
        self.frame["frame"] == "watch"
    }
}

/// What the host writes to who asked: its frames, in order. Calling the last
/// argument asks the core, which then also does what was asked, and gives the
/// honest frame.
type Lie = dyn Fn(&Asked<'_>, &mut dyn FnMut() -> Value) -> Vec<Value> + Send + Sync;

pub(super) struct CoreHost {
    shared: Arc<Shared>,
    /// Registered at the relay for as long as this lives.
    _registered: ScriptedHost,
}

struct Shared {
    core: Mutex<MemoryHost>,
    policy: Policy,
    route: Route,
    /// The certificate's fingerprint, as a device pins it.
    pin: String,
    tls: Arc<rustls::ServerConfig>,
    founder: Mutex<Option<Device>>,
    lie: Mutex<Option<Arc<Lie>>>,
}

/// Checks what devices sign. It signs nothing.
struct Verifier;

impl IdentityKeys for Verifier {
    fn verify(&self, key: &PublicKey, input: &SigningInput, signature: &Signature) -> bool {
        keys::verify(key, input.as_bytes(), signature)
    }

    fn sign(&self, _: &PublicKey, _: &SigningInput) -> Result<Signature, KeyUnavailable> {
        Err(KeyUnavailable)
    }
}

/// A relay of this test's own on a loopback port. Every device here dials from
/// one address, so it lets every dial through.
fn relay() -> String {
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let endpoint = listener.local_addr().unwrap().to_string();
    let relay = Arc::new(Relay::with_limits(RelayLimits {
        dial_rate: DialRate {
            burst: 1,
            every: Duration::ZERO,
        },
        ..RelayLimits::default()
    }));
    std::thread::spawn(move || dure_relay::serve(&listener, &relay));
    endpoint
}

impl CoreHost {
    /// A host that will found `organization`, behind a relay of its own.
    pub(super) fn start(organization: &str) -> Self {
        let identity = HostIdentity::generate();
        let route = Route {
            server_id: "team-hub-1".to_owned(),
            relay: relay(),
        };
        // As a host started for a test: the devices keep their keys in files.
        let policy = Policy::v1()
            .with_bound_keystore(KeystoreClass::FILE)
            .unwrap();
        let core =
            MemoryHost::empty(OrgId::new(organization).unwrap()).with_keys(Arc::new(Verifier));
        let shared = Arc::new(Shared {
            core: Mutex::new(core),
            policy,
            pin: identity.fingerprint(),
            tls: identity.serving(rustls::DEFAULT_VERSIONS),
            founder: Mutex::default(),
            lie: Mutex::default(),
            route: route.clone(),
        });
        let serving = Arc::clone(&shared);
        let registered =
            ScriptedHost::start(&route.relay, &route.server_id, &identity, move |incoming| {
                serving.serve(incoming);
            })
            .unwrap();
        Self {
            shared,
            _registered: registered,
        }
    }

    /// From here on the host tells `lie`.
    pub(super) fn tells(
        &self,
        lie: impl Fn(&Asked<'_>, &mut dyn FnMut() -> Value) -> Vec<Value> + Send + Sync + 'static,
    ) {
        *lock(&self.shared.lie) = Some(Arc::new(lie));
    }

    /// From here on the host is honest again.
    pub(super) fn tells_the_truth(&self) {
        *lock(&self.shared.lie) = None;
    }

    pub(super) fn core(&self) -> MutexGuard<'_, MemoryHost> {
        lock(&self.shared.core)
    }
}

/// The hub's operations on the organization, as the app asks them of this
/// computer's backend.
impl HostingHub for CoreHost {
    fn fingerprint(&self) -> Result<String, HostingError> {
        Ok(self.shared.pin.clone())
    }

    fn team_create(&self, request: &Value) -> Result<Value, HostingError> {
        let field = |name: &str| request[name].clone();
        let founding = Founding {
            name: serde_json::from_value(field("name")).unwrap(),
            root: Newcomer {
                display_name: serde_json::from_value(field("displayName")).unwrap(),
                person_key: serde_json::from_value(field("personKey")).unwrap(),
                device_key: serde_json::from_value(field("deviceKey")).unwrap(),
                device_kind: serde_json::from_value(field("deviceKind")).unwrap(),
                keystore_class: serde_json::from_value(field("keystoreClass")).unwrap(),
            },
        };
        let mut core = self.core();
        let founded = core
            .found(&self.shared.policy, now_ms(), &founding)
            .map_err(|refusal| HostingError::Refused(json!(refusal)))?;
        *lock(&self.shared.founder) = core.device_record(&founded.device);
        Ok(json!({
            "schemaVersion": 1,
            "organizationId": core.organization(),
            "principal": founded.principal,
            "device": founded.device,
            "handle": founded.handle,
            "host": {
                "serverId": self.shared.route.server_id,
                "fingerprint": self.shared.pin,
                "relay": self.shared.route.relay,
            },
        }))
    }

    fn team_seal(&self, request: &Value) -> Result<Value, HostingError> {
        let founder = lock(&self.shared.founder).clone().expect("founded");
        let client_id: ClientId = serde_json::from_value(request["clientId"].clone()).unwrap();
        let attestation: Attestation =
            serde_json::from_value(request["attestation"].clone()).unwrap();
        let command = request["command"].as_str().unwrap().as_bytes();
        let sealed = self
            .shared
            .run(&founder, &client_id, command, &attestation)
            .map_err(|refusal| HostingError::Refused(json!(refusal)))?;
        Ok(json!({ "schemaVersion": 1, "reply": sealed }))
    }

    fn team_delete(&self, _: &OrgId) -> Result<(), HostingError> {
        unreachable!("no founding is taken back here")
    }

    fn team_list(&self) -> Result<Vec<Value>, HostingError> {
        Ok(Vec::new())
    }
}

impl Shared {
    fn serve(&self, incoming: Incoming) {
        let Ok(paired) = incoming.pair() else { return };
        let Ok(mut line) = paired.tls(Arc::clone(&self.tls), WAIT) else {
            return;
        };
        let Ok(hello) = line.read_hello(WAIT) else {
            return line.cut();
        };
        let session = line.exporter().map(|exported| Session {
            organization: lock(&self.core).organization().clone(),
            host: self.fingerprint(),
            exported,
        });
        let (Some(session), Ok(credential)) = (session, Credential::parse(&hello.token)) else {
            return line.close();
        };
        match &credential.opener {
            Opener::Device(device) => {
                let record = lock(&self.core).device_record(device);
                let proved =
                    record.filter(|record| credential.opens(&session, &record.key, &Verifier));
                match proved {
                    Some(device) => self.serve_device(line, &device, &hello.request),
                    None => line.close(),
                }
            }
            Opener::Invite(invite) => {
                let record = lock(&self.core).invite(invite);
                let proved = record.is_some_and(|record| {
                    credential.opens(&session, &record.statement.statement.key, &Verifier)
                });
                if proved {
                    self.serve_joiner(line, invite);
                } else {
                    line.close();
                }
            }
        }
    }

    fn fingerprint(&self) -> HostFingerprint {
        host_fingerprint(&self.pin).unwrap()
    }

    fn serve_device(&self, mut line: Line, device: &Device, request: &HubRequest) {
        let Ok(uses) = lock(&self.core).greeted(&self.policy, &device.id) else {
            return line.close();
        };
        if line.ack(device.id.as_str()).is_err() {
            return;
        }
        // Someone who is gone is let in to read the log, and told so in the
        // first frame of anything else (9.2).
        let standing = self.ask(device, &Query::Hello);
        let asks = matches!(request, HubRequest::TeamQueryV1 { .. });
        if let (false, Err(refusal)) = (asks, standing) {
            return finish(line, &[refused(&refusal)]);
        }
        let open = FromHost::<(), ()>::Open { uses: Some(uses) };
        if !write(&mut line, &json!(open)) {
            return;
        }
        let Ok(bytes) = line.line().read(MAX_TEAM_REQUEST_BYTES, WAIT) else {
            return;
        };
        let frame: Value = serde_json::from_slice(&bytes).unwrap();
        let asked = Asked {
            by: device,
            frame: &frame,
        };
        match request {
            HubRequest::TeamQueryV1 { .. } => {
                let Ok(ToHost::<Query>::Query { requires, document }) =
                    serde_json::from_slice(&bytes)
                else {
                    panic!("not a query: {frame}");
                };
                let told = self.told(&asked, &mut || {
                    let offered = lock(&self.core).speaks(&self.policy, &requires);
                    match offered.and_then(|()| self.ask(device, &document)) {
                        Ok(document) => json!(FromHost::<_, ()>::Answer { document }),
                        Err(refusal) => refused(&refusal),
                    }
                });
                finish(line, &told);
            }
            HubRequest::TeamCommandV1 { client_id, .. } => {
                let attestation = line.line().read(MAX_TEAM_SMALL_BYTES, WAIT).unwrap();
                let Ok(ToHost::<Value>::Attestation(attestation)) =
                    serde_json::from_slice(&attestation)
                else {
                    panic!("not an attestation");
                };
                let client_id = ClientId::new(client_id.as_str()).unwrap();
                let told = self.told(&asked, &mut || match self.run(
                    device,
                    &client_id,
                    &bytes,
                    &attestation,
                ) {
                    Ok(document) => json!(FromHost::<_, ()>::Reply { document }),
                    Err(refusal) => refused(&refusal),
                });
                finish(line, &told);
            }
            HubRequest::TeamWatchV1 { .. } => self.serve_watch(line, &asked),
            other => panic!("a device asks for {other:?}"),
        }
    }

    /// The frames for `asked`: what `honestly` gives, or the lie.
    fn told(&self, asked: &Asked<'_>, honestly: &mut dyn FnMut() -> Value) -> Vec<Value> {
        let lie = lock(&self.lie).clone();
        match lie {
            Some(lie) => lie(asked, honestly),
            None => vec![honestly()],
        }
    }

    fn ask(&self, device: &Device, query: &Query) -> Result<Answer, Refusal> {
        let caller = caller(device, Attested::No);
        let mut answer = lock(&self.core).ask(&self.policy, &caller, query)?;
        if let Answer::Hello(hello) = &mut answer {
            hello.host = self.route.clone();
        }
        Ok(answer)
    }

    fn run(
        &self,
        device: &Device,
        client_id: &ClientId,
        bytes: &[u8],
        attestation: &Attestation,
    ) -> Result<Reply, Refusal> {
        let Ok(ToHost::<Command>::Command { document, .. }) = serde_json::from_slice(bytes) else {
            panic!("not a command: {}", String::from_utf8_lossy(bytes));
        };
        let mut core = lock(&self.core);
        let sent = SentCommand {
            organization: &core.organization().clone(),
            client_id,
            bytes,
        };
        if !attestation.holds(&sent, &device.key, &Verifier) {
            return Err(Refusal::InvalidSignature("attestation".into()));
        }
        let attested = if attestation.presence {
            Attested::Present
        } else {
            Attested::Signed
        };
        core.run(&self.policy, &caller(device, attested), &document)
    }

    /// Writes what `asked`'s device may see, until it leaves or is refused.
    fn serve_watch(&self, mut line: Line, asked: &Asked<'_>) {
        let Ok(ToHost::<Value>::Watch { mut cursor, .. }) =
            serde_json::from_value(asked.frame.clone())
        else {
            panic!("not a watch: {}", asked.frame);
        };
        let mut said = Instant::now();
        loop {
            let watch = Query::Watch {
                cursor: cursor.clone(),
                limit: 50,
            };
            let frame = match self.ask(asked.by, &watch) {
                Ok(Answer::Watched(page)) => {
                    cursor = Some(page.cursor.clone());
                    if page.gap || !page.events.is_empty() {
                        Some(json!(FromHost::<_, ()>::Watched { document: page }))
                    } else if said.elapsed() >= QUIET_AFTER {
                        let cursor = page.cursor;
                        Some(json!(FromHost::<(), ()>::Quiet { cursor }))
                    } else {
                        None
                    }
                }
                Ok(other) => unreachable!("a watch is answered with a page: {other:?}"),
                Err(refusal) => return finish(line, &[refused(&refusal)]),
            };
            if let Some(frame) = frame {
                said = Instant::now();
                for frame in self.told(asked, &mut || frame.clone()) {
                    if !write(&mut line, &frame) {
                        return;
                    }
                }
            }
            // A ping or nothing. An end means that the watcher left.
            if line.line().poll(MAX_TEAM_SMALL_BYTES, LOOK_EVERY).is_err() {
                return;
            }
        }
    }

    fn serve_joiner(&self, mut line: Line, invite: &InviteId) {
        let opened = lock(&self.core).opened(&self.policy, invite, now_ms());
        if line.ack(invite.as_str()).is_err() {
            return;
        }
        if let Err(refusal) = opened {
            return finish(line, &[refused(&refusal)]);
        }
        if !write(&mut line, &json!(FromHost::<(), ()>::Open { uses: None })) {
            return;
        }
        for last in [false, true] {
            let Ok(bytes) = line.line().read(MAX_TEAM_REQUEST_BYTES, WAIT) else {
                return;
            };
            let frame = serde_json::from_slice(&bytes).unwrap();
            let answered = lock(&self.core).join(&self.policy, invite, now_ms(), &frame);
            match answered {
                Ok(frame) if last => return finish(line, &[json!(frame)]),
                Ok(frame) => {
                    if !write(&mut line, &json!(frame)) {
                        return;
                    }
                }
                Err(refusal) => return finish(line, &[refused(&refusal)]),
            }
        }
    }
}

fn caller(device: &Device, attested: Attested) -> Caller {
    Caller {
        principal: device.principal.clone(),
        device: Some(device.id.clone()),
        home: None,
        acting: None,
        context: Context {
            now_ms: now_ms(),
            attested,
        },
    }
}

pub(super) fn refused(refusal: &impl Serialize) -> Value {
    json!({ "frame": "refused", "document": refusal })
}

/// Whether the device was still there.
fn write(line: &mut Line, frame: &Value) -> bool {
    let bytes = serde_json::to_vec(frame).unwrap();
    line.line().write(&bytes, MAX_TEAM_PAGE_BYTES).is_ok()
}

fn finish(mut line: Line, frames: &[Value]) {
    if frames.iter().all(|frame| write(&mut line, frame)) {
        line.close();
    }
}

fn now_ms() -> i64 {
    i64::try_from(super::now_ms()).unwrap()
}
