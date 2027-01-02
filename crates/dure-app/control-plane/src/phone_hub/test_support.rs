//! A hub turned on at a real relay, and a phone paired with it, for the tests
//! of what the backend's hub serves.

use super::PhoneHubService;
use super::home::HubHome;
pub(crate) use super::home::host_lock;
use dure_hub_protocol::catalog::HubCatalog;
use dure_hub_protocol::hello::{self, HelloError, HubHelloAck, HubRequest};
use dure_hub_protocol::redemption::KnownAs;
use dure_phone_hub::screen_link::screen::{self, Answers, AttachError, Attachment};
use dure_phone_hub::test_phone;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use std::io::Write as _;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

/// What the phone's chat sends this computer's backend through, as the hub
/// gives it: it waits on the runtime it was made on, so call it off that
/// runtime's threads.
pub(crate) fn chat_backend(
    backend: std::sync::Weak<crate::ServiceState>,
) -> impl dure_phone_hub::agent_chat::ChatBackend + dure_phone_hub::session_resume::SessionResumes {
    super::chats::BackendChats::new(backend)
}

/// What the person's phones read and answer their agents through, as the hub
/// gives it. Call it off the runtime's threads, as [`chat_backend`].
pub(crate) async fn personal_phones(
    state: &Arc<crate::ServiceState>,
) -> impl dure_phone_hub::personal::PersonalBackend + use<> {
    let hosting = state.phone_hub.hosting.lock().await;
    let workspace = Arc::clone(&hosting.as_ref().expect("it hosts").personal);
    let phones = super::chats::BackendChats::new(Arc::downgrade(state));
    super::personal_phones::PersonalPhones::new(Arc::new(phones), workspace)
}

pub(crate) async fn phone_registry(
    hub: &PhoneHubService,
) -> Arc<dure_phone_hub::devices::DeviceRegistry> {
    let hosting = hub.hosting.lock().await;
    let identity = super::hosted(hosting.as_ref().expect("hosting"))
        .ok()
        .unwrap();
    Arc::clone(&identity.registry)
}

/// Whether the hub offers them to its phones.
pub(crate) fn offers_personal() -> bool {
    super::personal_phones::kept()
}

/// The feed of the chat agents, writing the hub's rows as its own reader does
/// while a phone looks, until this is dropped.
#[cfg(unix)]
pub(crate) fn chat_feed(state: &crate::ServiceState) -> impl Sized + use<> {
    super::chat_watch::ChatFeed::open(
        Arc::clone(&state.store),
        Arc::clone(&state.agent_conversation_runtimes),
        state.agent_conversations.state_notifications(),
        Some((
            state.phone_hub.alerting().expect("it hosts").rows,
            dure_phone_hub::watched_rows::Writer::Rows,
        )),
    )
}

/// The hub as whoever turns it on or off holds it, until this is dropped.
pub(crate) async fn held(hub: &PhoneHubService) -> impl Sized + '_ {
    hub.hosting.lock().await
}

pub(crate) fn host_lock_held(dure_home: &std::path::Path) -> bool {
    HubHome::in_dure_home(dure_home)
        .try_lock_host()
        .unwrap()
        .is_none()
}

/// A real relay on loopback until the test that asked for it ends, whichever
/// helper did (#2346). The hub tests run under the open-file limit the backend
/// raises itself to when it starts (`open_files::raise_at_startup`), not the
/// lower default a test process is given.
pub(crate) fn relay() -> String {
    static RAISED: std::sync::Once = std::sync::Once::new();
    RAISED.call_once(dure_phone_hub::open_files::raise_at_startup);
    let served = dure_relay::OnLoopback::serve(dure_relay::Relay::new()).unwrap();
    served.for_this_thread().0
}

pub(crate) async fn operation(hub: &PhoneHubService, name: &str, body: Value) -> Value {
    hub.dispatch(name, &body)
        .await
        .unwrap_or_else(|error| panic!("{name}: {}", error.code))
}

/// The hub's status once the relay took its registration.
pub(crate) async fn wait_registered(hub: &PhoneHubService) -> Value {
    for _ in 0..200 {
        let status = operation(hub, super::STATUS, json!({ "schemaVersion": 1 })).await;
        if status["relay"]["registered"] == true {
            return status;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("the hub never registered with the relay");
}

/// Turn `hub` on at `relay`, as the person does.
pub(crate) async fn turn_on(hub: &PhoneHubService, relay: &str) -> Value {
    operation(
        hub,
        super::ENABLE,
        json!({ "schemaVersion": 1, "relayEndpoint": relay, "ownerChannel": "stable" }),
    )
    .await;
    wait_registered(hub).await
}

/// The path of a screen's socket, for `screen::attach`.
pub(crate) struct Socket(pub(crate) PathBuf);

impl screen::Dial for Socket {
    fn dial(&self) -> std::io::Result<dure_phone_hub::screen_link::LinkStream> {
        dure_phone_hub::screen_link::LinkStream::connect(&self.0)
    }
}

/// Attach to `hub` as the app of `channel` does, at the address
/// `phone_hub.status` gives now, with `answers` as its screen.
pub(crate) async fn attach_as(
    hub: &PhoneHubService,
    channel: &str,
    answers: Arc<dyn Answers>,
) -> Result<Attachment, AttachError> {
    let status = operation(hub, super::STATUS, json!({ "schemaVersion": 1 })).await;
    let socket = PathBuf::from(status["screen"]["socket"].as_str().expect("a socket"));
    let generation = status["screen"]["generation"].as_str().unwrap().to_string();
    let channel = channel.to_string();
    tokio::task::spawn_blocking(move || {
        screen::attach(
            Arc::new(Socket(socket)),
            &channel,
            &generation,
            answers,
            |_| {},
        )
    })
    .await
    .unwrap()
}

/// A paired phone, from the pair operation's answer.
#[derive(Clone)]
pub(crate) struct Phone(Value);

impl Phone {
    pub(crate) async fn pair(hub: &PhoneHubService) -> Self {
        Self::pair_named(hub, "phone").await
    }

    pub(crate) async fn pair_named(hub: &PhoneHubService, label: &str) -> Self {
        let body = json!({ "schemaVersion": 1, "label": label });
        // Windows registers no phone ahead of it: it comes with a drawn code.
        if cfg!(windows) {
            let code = operation(hub, super::DRAW_CODE, body).await;
            return Self::redeeming(&code, label).await.expect("a phone pairs");
        }
        Self(operation(hub, super::PAIR, body).await)
    }

    /// The phone that redeems `code`, the answer of the operation that drew
    /// it, as `name`, through the relay; or what it read instead.
    pub(crate) async fn redeeming(code: &Value, name: &str) -> Result<Self, HelloError> {
        Self::redeeming_as(code, name, None).await
    }

    /// [`Self::redeeming`], by a phone that says it is `known_as` at the
    /// computer that drew the code.
    pub(crate) async fn redeeming_as(
        code: &Value,
        name: &str,
        known_as: Option<KnownAs>,
    ) -> Result<Self, HelloError> {
        Self::redeeming_with_key(code, name, known_as, None).await
    }

    pub(crate) async fn redeeming_with_key(
        code: &Value,
        name: &str,
        known_as: Option<KnownAs>,
        public_key: Option<dure_hub_protocol::server_key::ServerKey>,
    ) -> Result<Self, HelloError> {
        let (phone, name) = (Self(code.clone()), name.to_string());
        let token = phone
            .blocking(move |phone| {
                let request = HubRequest::RedeemOfferV1 {
                    redemption_id: name.clone().into(),
                    device_label: name,
                    known_as,
                    public_key,
                };
                let transport = test_phone::through_relay(
                    phone.field("relayEndpoint"),
                    phone.field("serverId"),
                )
                .expect("the relay pairs the phone");
                let mut tls = test_phone::pinned(transport, phone.field("fingerprint"));
                let greeting = hello::encode_hello_for(phone.field("secret"), request).unwrap();
                tls.write_all(&greeting).and_then(|()| tls.flush()).unwrap();
                let ack = hello::read_ack(&mut tls)?;
                assert_eq!(ack.device_id, phone.field("deviceId"));
                dure_hub_protocol::redemption::read(&mut tls)
            })
            .await?;
        let mut paired = code.clone();
        paired["token"] = json!(token);
        Ok(Self(paired))
    }

    pub(crate) fn field(&self, name: &str) -> &str {
        self.0[name].as_str().unwrap()
    }

    /// Send `request` and return the stream the hub answers on.
    pub(crate) fn connect(&self, request: HubRequest) -> test_phone::PhoneStream {
        let (_, stream) = self
            .greet("token", request)
            .expect("the hub accepts the paired phone");
        stream
    }

    /// Greet the hub through the relay with the credential in field `with`.
    fn greet(
        &self,
        with: &str,
        request: HubRequest,
    ) -> Result<(HubHelloAck, test_phone::PhoneStream), String> {
        test_phone::ask(
            self.field("relayEndpoint"),
            self.field("serverId"),
            self.field("fingerprint"),
            self.field(with),
            request,
        )
    }

    /// What this phone reads as the hub lets it go without a word.
    pub(crate) async fn refused(&self) -> String {
        self.blocking(|phone| {
            let Err(heard) = phone.greet("token", HubRequest::Catalog) else {
                panic!("the hub let the phone in");
            };
            heard
        })
        .await
    }

    /// The same phone, holding `token`.
    pub(crate) fn holding(&self, token: &str) -> Self {
        let mut phone = self.clone();
        phone.0["token"] = json!(token);
        phone
    }

    pub(crate) async fn catalog(&self) -> HubCatalog {
        self.blocking(|phone| {
            dure_hub_protocol::catalog::read(&mut phone.connect(HubRequest::Catalog)).unwrap()
        })
        .await
    }

    pub(crate) async fn ask<T: DeserializeOwned + Send + 'static>(&self, request: HubRequest) -> T {
        self.blocking(|phone| test_phone::answer(&mut phone.connect(request)).unwrap())
            .await
    }

    async fn blocking<T: Send + 'static>(&self, run: impl FnOnce(Self) -> T + Send + 'static) -> T {
        let phone = self.clone();
        tokio::task::spawn_blocking(move || run(phone))
            .await
            .unwrap()
    }
}

/// The New bridge, admitted on the same phone slots as conversation commands.
pub(crate) fn new_agents(
    state: &Arc<crate::ServiceState>,
) -> impl dure_phone_hub::agent_spawn::AgentSpawnBackend + use<> {
    super::new_agents::NewAgents::new(Arc::new(super::chats::BackendChats::new(Arc::downgrade(
        state,
    ))))
}
