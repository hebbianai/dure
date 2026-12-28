//! 허브가 릴레이로 **나가** 붙는 쪽.
//!
//! The hub's only way to its phones: it dials out to the relay, and a phone
//! reaches it there. A listener would not do. A phone behind a carrier's NAT
//! has no way to it, and opening a port on a home router is the very thing this
//! product asks nobody to do.
//!
//! # 이 파일이 새 프로토콜을 만들지 않는다
//!
//! The socket of a phone the relay pairs with this hub goes to
//! [`super::server::serve_one`]. TLS, the device token, the catalog's allow
//! list and the attach rules exist there once; the relay only carries the TLS.
//!
//! The link itself does not know whom it serves: [`start_link`] takes that as a
//! value. Team members come on a link of their own (`team_gate`).
//!
//! # 무엇을 릴레이에게 주는가
//!
//! `server_id` 와 인증서(공개값), 그리고 릴레이가 낸 난수에 대한 서명. 기기
//! 토큰도, 세션 목록도, 개인키도 가지 않는다 — 그것들은 폰과 이 프로세스 사이의
//! TLS 안에서만 흐르고, 그 TLS 는 릴레이를 **통과**할 뿐이다.

mod redial;

use super::devices::DeviceRegistry;
use super::identity::HubCertificate;
use super::places::{self, Budget};
use super::server::{
    CatalogSource, ConnectionRegistration, HubServices, LiveConnections, PRE_AUTH_BUDGET, Place,
    serve_one,
};
use dure_hub_protocol::frame::{self, FrameError};
use dure_hub_protocol::relay::{
    MAX_RELAY_FRAME_BYTES, RELAY_PROTOCOL_VERSION, RelayAnswer, RelayChallenge, RelayControlEvent,
    RelayHello, RelayProof, RelayRole, decode_nonce, encode_bytes, registration_transcript,
};
use redial::{REDIAL, Redial, RedialTimes, RoundEnd};
use ring::rand::SystemRandom;
use ring::signature::{ECDSA_P256_SHA256_ASN1_SIGNING, EcdsaKeyPair};
use serde::{Deserialize, Serialize};
use std::io::Write as _;
use std::net::TcpStream;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

/// 등록을 마치기까지 기다리는 시간.
pub(super) const REGISTER_TIMEOUT: Duration = Duration::from_secs(15);

/// 등록 뒤 릴레이가 조용해도 되는 시간.
///
/// 릴레이의 ping 주기(60초)의 세 배다. 한 번 놓친 것으로 끊으면 잠깐 밀린
/// 네트워크에서 멀쩡한 연결이 계속 재설정되고, 재설정마다 폰이 못 붙는 창이
/// 생긴다. 두 번까지 봐주고 세 번째에 다시 붙는다.
const CONTROL_SILENCE_LIMIT: Duration = Duration::from_secs(180);

/// How many refusals the hub may be dialling at a time. Each is one connection to
/// the relay, and a flood of calls must not become a flood of those. A caller it
/// has no hand free for waits for the relay's own timeout.
pub(super) const MAX_DECLINES: usize = 4;

/// How long a removed member's device may still be told so. Longer than a watch waits
/// for its gate ([`crate::team_gate`]), so that one that is waiting gets to it.
pub(super) const LAST_WORDS: Duration = Duration::from_secs(10);

/// 화면이 보는 릴레이 상태.
///
/// `running` 과 `registered` 를 나누는 것이 요점이다. 스위치가 켜져 있다는 것과
/// 릴레이가 이 기계를 안다는 것은 다른 사실이고, 하나로 묶으면 사용자는 폰에서
/// 왜 안 보이는지 알 수 없다.
///
/// The desktop app also reads it back from `phone_hub.status`, where the
/// backend reports its own link.
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
pub struct RelayStatus {
    pub running: bool,
    pub registered: bool,
    pub endpoint: Option<String>,
    pub server_id: Option<String>,
    /// 마지막으로 알려진 실패 이유. 등록되면 지워진다.
    pub detail: Option<String>,
}

#[derive(Debug)]
pub enum RelayLinkError {
    /// 인증서 개인키로 서명할 수 없다. rcgen 기본값이 아닌 키다.
    UnusableKey(String),
    Io(String),
    Protocol(String),
    /// 릴레이가 등록을 거절했다.
    Rejected(String),
    /// The relay closed the control connection after registering it, as it
    /// does when another registration of this server id replaces it.
    Ended,
}

impl std::fmt::Display for RelayLinkError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::UnusableKey(detail) => {
                write!(
                    formatter,
                    "Could not sign with the certificate key: {detail}"
                )
            }
            Self::Io(detail) => write!(formatter, "Could not connect to the relay: {detail}"),
            Self::Protocol(detail) => {
                write!(formatter, "Unexpected relay protocol response: {detail}")
            }
            Self::Rejected(detail) => {
                write!(formatter, "The relay rejected registration: {detail}")
            }
            Self::Ended => write!(formatter, "The relay ended the registration"),
        }
    }
}

impl std::error::Error for RelayLinkError {}

impl From<FrameError> for RelayLinkError {
    fn from(error: FrameError) -> Self {
        Self::Protocol(error.to_string())
    }
}

/// A dial loop's stop: a flag the loop reads, and a wait it sleeps in that a
/// stop cuts short, so a stopped loop never sits out its backoff.
#[derive(Default)]
struct StopSignal {
    raised: Mutex<bool>,
    woken: Condvar,
}

impl StopSignal {
    fn raise(&self) {
        *self
            .raised
            .lock()
            .unwrap_or_else(|error| error.into_inner()) = true;
        self.woken.notify_all();
    }

    fn is_raised(&self) -> bool {
        *self
            .raised
            .lock()
            .unwrap_or_else(|error| error.into_inner())
    }

    /// Sleep for `duration`, or less when the loop is stopped first.
    fn sleep(&self, duration: Duration) {
        let raised = self
            .raised
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let _ = self
            .woken
            .wait_timeout_while(raised, duration, |raised| !*raised);
    }
}

/// 릴레이와의 연결 하나. Tauri 상태로 관리된다.
#[derive(Default)]
pub struct RelayLink {
    status: Mutex<RelayStatus>,
    /// 살아 있는 다이얼 루프에게 그만두라고 말하는 깃발.
    stop: Mutex<Option<Arc<StopSignal>>>,
    /// The current control socket, for a stop to close: the loop may be
    /// blocked reading it for as long as `CONTROL_SILENCE_LIMIT`.
    control: Mutex<Option<TcpStream>>,
    /// The loop of the latest `start`, with the phones it serves, for
    /// [`RelayLink::join`].
    worker: Mutex<Option<Worker>>,
    /// `start` 한 번마다 하나씩 나가는 번호. 아래 [`RelayLink::set`] 참조.
    generations: AtomicUsize,
    /// 지금 상태를 쓸 자격이 있는 세대.
    current: AtomicUsize,
    connections: Mutex<Option<Arc<LiveConnections>>>,
    /// How many times the relay accepted a registration of this link.
    #[cfg(test)]
    registrations: AtomicUsize,
}

/// One `start`'s dial thread and the phones it is serving.
struct Worker {
    thread: std::thread::JoinHandle<()>,
    in_flight: Arc<AtomicUsize>,
}

/// Serves one connection the relay paired with this hub, until it ends.
pub(super) type ServePaired = dyn Fn(TcpStream, ConnectionRegistration) + Send + Sync;

/// What one link does with the connections the relay announces on it.
#[derive(Clone)]
struct PairedService {
    serve: Arc<ServePaired>,
    connections: Arc<LiveConnections>,
    in_flight: Arc<AtomicUsize>,
    declining: Arc<AtomicUsize>,
    limits: LinkLimits,
}

/// What a link allows the connections it serves.
#[derive(Clone, Copy)]
pub(super) struct LinkLimits {
    /// How many at a time, of whom.
    places: Budget,
    /// How long one has to prove itself, counted from the moment the relay
    /// paired it with this hub.
    pre_auth: Duration,
    /// How long the relay may take to do that once the hub has dialled.
    pairing: Duration,
    /// When the hub registers again after the relay let it go.
    redial: RedialTimes,
}

impl LinkLimits {
    pub(super) fn new(places: Budget, pre_auth: Duration, pairing: Duration) -> Self {
        Self {
            places,
            pre_auth,
            pairing,
            redial: REDIAL,
        }
    }
}

pub(super) struct RelayRegistration {
    pub(super) endpoint: String,
    pub(super) server_id: String,
    pub(super) certificate: Arc<HubCertificate>,
}

impl RelayLink {
    #[must_use]
    pub fn status(&self) -> RelayStatus {
        self.status
            .lock()
            .map(|status| status.clone())
            .unwrap_or_default()
    }

    /// 이 세대의 상태를 기록한다. **지난 세대의 쓰기는 버린다.**
    ///
    /// A stop wakes the loop's wait and closes its control socket, but the loop
    /// may be connecting, for up to `REGISTER_TIMEOUT`. If the person turns the
    /// switch on again meanwhile, a new loop runs, and the old one then wakes
    /// and writes `RelayStatus::default()`.
    ///
    /// Not only would the screen go back to "off": pairing reads `registered`
    /// before it draws a code, and would wait for a link that is in fact
    /// registered.
    fn set_for(&self, generation: usize, status: RelayStatus) {
        if self.current.load(Ordering::Acquire) != generation {
            return;
        }
        if let Ok(mut current) = self.status.lock() {
            *current = status;
        }
    }

    /// 세대를 따지지 않는 쓰기. 새 세대를 여는 `start` 와 `stop` 만 쓴다.
    fn set(&self, status: RelayStatus) {
        if let Ok(mut current) = self.status.lock() {
            *current = status;
        }
    }

    /// 이 링크의 다음 세대를 연다. 이전 세대의 쓰기는 이 시점부터 무시된다.
    fn open_generation(&self) -> usize {
        let generation = self.generations.fetch_add(1, Ordering::Relaxed) + 1;
        self.current.store(generation, Ordering::Release);
        generation
    }

    /// 돌고 있으면 멈춘다.
    ///
    /// It raises the flag, which also cuts the loop's wait short, and closes the
    /// control socket the loop may be reading and the phones it serves.
    ///
    /// 세대도 함께 올린다. 늦게 깨어난 옛 루프가 그때부터 아무것도 못 쓴다.
    pub fn stop(&self) {
        if let Ok(mut stop) = self.stop.lock()
            && let Some(signal) = stop.take()
        {
            signal.raise();
        }
        if let Ok(mut control) = self.control.lock()
            && let Some(control) = control.take()
        {
            let _ = control.shutdown(std::net::Shutdown::Both);
        }
        if let Ok(mut connections) = self.connections.lock()
            && let Some(connections) = connections.take()
        {
            connections.close_all();
        }
        self.open_generation();
        self.set(RelayStatus::default());
    }

    /// Wait until the loop of the latest `start` has ended and the phones it
    /// served are let go. Call it after [`RelayLink::stop`].
    ///
    /// A host that hands its identity to another one joins before it lets go:
    /// the relay keeps the *last* registration per `server_id`, so a stopped
    /// loop still registering could take the route back from the new host.
    /// `stop` closes the control socket and the phones' sockets, and the loop
    /// checks its stop between connecting and registering, so on the hub's side
    /// the wait is bounded by one connect (`REGISTER_TIMEOUT`) and the lookup of
    /// the relay's name before it, for which only the system has a limit. It also
    /// waits for what a connection is being answered with: a team gate's call in
    /// progress.
    pub fn join(&self) {
        let worker = self
            .worker
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .take();
        let Some(worker) = worker else {
            return;
        };
        let _ = worker.thread.join();
        while worker.in_flight.load(Ordering::Acquire) > 0 {
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// Hold this control socket for a stop to close, unless the link has
    /// moved on to another `start`.
    fn hold_control(&self, generation: usize, control: &TcpStream) {
        if self.current.load(Ordering::Acquire) != generation {
            return;
        }
        if let (Ok(mut slot), Ok(clone)) = (self.control.lock(), control.try_clone()) {
            *slot = Some(clone);
        }
    }

    /// A member's device was removed from `organization_id`, which this team link
    /// serves. From here on the hub hands the gate nothing more from it and writes it no
    /// more events. A call the gate is answering still gets its answer, and its watch
    /// the refusal the gate gives when it is asked once more
    /// ([`crate::team_gate::TeamEvents::next`]). Whatever is left after [`LAST_WORDS`]
    /// is cut. The same goes for a hello that was let in before and has no place yet.
    /// One that is let in as a removed device's is not ended: it is told so, and may
    /// make the one query that a removed device has.
    ///
    /// Remove the device first. For any thread, also from a call of the gate's: it takes
    /// a few short locks, waits for nothing and never calls the gate.
    pub fn close_team_device(&self, organization_id: &str, device_id: &str) {
        if let Ok(connections) = self.connections.lock()
            && let Some(connections) = connections.as_ref()
        {
            connections.end_team_device(organization_id, device_id, LAST_WORDS);
        }
    }

    /// For tests of a hub's host: whether a phone's permission to write ends as its
    /// request comes ([`crate::permission`]).
    #[cfg(any(test, feature = "test-support"))]
    pub fn permit_nothing(&self, nothing: bool) {
        let connections = self.connections.lock().unwrap();
        connections
            .as_ref()
            .expect("a link")
            .permit_nothing(nothing);
    }

    /// What the latest `start` holds open.
    #[cfg(test)]
    pub(crate) fn connections(&self) -> Arc<LiveConnections> {
        let connections = self.connections.lock().unwrap();
        Arc::clone(connections.as_ref().expect("a link"))
    }

    /// Cut the connections of a paired phone.
    pub fn disconnect_device(&self, device_id: &str) {
        if let Ok(connections) = self.connections.lock()
            && let Some(connections) = connections.as_ref()
        {
            connections.close_device(device_id);
        }
    }
}

/// 릴레이와 계속 붙어 있는 루프를 띄운다.
///
/// 스레드는 끊길 때마다 후퇴하며 다시 붙는다. 노트북 잠자기·네트워크 전환·릴레이
/// 재시작이 전부 같은 경로다.
pub fn start(
    link: &Arc<RelayLink>,
    endpoint: String,
    server_id: String,
    certificate: Arc<HubCertificate>,
    tls: Arc<rustls::ServerConfig>,
    registry: Arc<DeviceRegistry>,
    source: Arc<dyn CatalogSource>,
) {
    start_inner(
        link,
        RelayRegistration {
            endpoint,
            server_id,
            certificate,
        },
        tls,
        registry,
        HubServices::catalog_only(source),
        PRE_AUTH_BUDGET,
        REDIAL,
    );
}

pub fn start_with_gateway(
    link: &Arc<RelayLink>,
    endpoint: String,
    server_id: String,
    certificate: Arc<HubCertificate>,
    tls: Arc<rustls::ServerConfig>,
    registry: Arc<DeviceRegistry>,
    services: HubServices,
) {
    start_inner(
        link,
        RelayRegistration {
            endpoint,
            server_id,
            certificate,
        },
        tls,
        registry,
        services,
        PRE_AUTH_BUDGET,
        REDIAL,
    );
}

/// `pre_auth_budget` is [`PRE_AUTH_BUDGET`] outside tests.
fn start_inner(
    link: &Arc<RelayLink>,
    registration: RelayRegistration,
    tls: Arc<rustls::ServerConfig>,
    registry: Arc<DeviceRegistry>,
    services: HubServices,
    pre_auth_budget: Duration,
    redial_times: RedialTimes,
) {
    let limits = LinkLimits {
        redial: redial_times,
        ..LinkLimits::new(places::PHONES, pre_auth_budget, REGISTER_TIMEOUT)
    };
    let serve = move |paired, connection: ConnectionRegistration| {
        serve_one(
            paired,
            Arc::clone(&tls),
            &registry,
            services.served(&connection),
            &connection,
        );
    };
    start_link(link, registration, limits, Arc::new(serve));
}

/// Register with the relay and serve what it announces with `serve`.
pub(super) fn start_link(
    link: &Arc<RelayLink>,
    registration: RelayRegistration,
    limits: LinkLimits,
    serve: Arc<ServePaired>,
) {
    link.stop();
    let generation = link.open_generation();
    let stop = Arc::new(StopSignal::default());
    if let Ok(mut slot) = link.stop.lock() {
        *slot = Some(Arc::clone(&stop));
    }
    let connections = Arc::new(LiveConnections::new(limits.places));
    if let Ok(mut slot) = link.connections.lock() {
        *slot = Some(Arc::clone(&connections));
    }
    // Without the sweeper nothing would end a connection that proves nothing, so
    // the link does not start.
    if let Err(error) = connections.enforce_deadlines() {
        link.set(RelayStatus {
            detail: Some(format!(
                "Could not enforce the connection deadline: {error}"
            )),
            ..RelayStatus::default()
        });
        return;
    }
    link.set(RelayStatus {
        running: true,
        registered: false,
        endpoint: Some(registration.endpoint.clone()),
        server_id: Some(registration.server_id.clone()),
        detail: None,
    });

    let link = Arc::clone(link);
    let in_flight = Arc::new(AtomicUsize::new(0));
    let service = PairedService {
        serve,
        connections,
        in_flight: Arc::clone(&in_flight),
        declining: Arc::default(),
        limits,
    };
    let worker_link = Arc::clone(&link);
    let thread = std::thread::spawn(move || {
        let mut redial = Redial::new(limits.redial);
        while !stop.is_raised() {
            let mut registered_at = None;
            let outcome = run_once(
                &stop,
                &link,
                generation,
                &registration,
                &service,
                &mut registered_at,
            );
            if let Err(error) = &outcome {
                let mut status = link.status();
                status.registered = false;
                status.detail = Some(error.to_string());
                link.set_for(generation, status);
            }
            if stop.is_raised() {
                break;
            }
            // `run_once` returns `Ok` only for a stop, so whether this round
            // registered, and for how long, is told apart from its error.
            let end = match registered_at {
                None => RoundEnd::Unregistered,
                Some(at) => RoundEnd::Registered {
                    lasted: at.elapsed(),
                    by_relay: matches!(outcome, Err(RelayLinkError::Ended)),
                },
            };
            stop.sleep(redial.wait_after(end));
        }
        link.set_for(generation, RelayStatus::default());
    });
    *worker_link
        .worker
        .lock()
        .unwrap_or_else(|error| error.into_inner()) = Some(Worker { thread, in_flight });
}

/// 붙어서 등록하고, 끊길 때까지 폰을 받는다. `registered_at` says when the
/// relay accepted the registration, if it did.
fn run_once(
    stop: &StopSignal,
    link: &Arc<RelayLink>,
    generation: usize,
    registration: &RelayRegistration,
    service: &PairedService,
    registered_at: &mut Option<Instant>,
) -> Result<(), RelayLinkError> {
    let mut control = connect_within(&registration.endpoint, REGISTER_TIMEOUT)
        .map_err(|error| RelayLinkError::Io(error.to_string()))?;
    // Held before the stop is checked: a stop from here on closes this
    // socket, and one before it is seen below, so a stopped loop never
    // registers.
    link.hold_control(generation, &control);
    if stop.is_raised() {
        return Ok(());
    }
    control
        .set_read_timeout(Some(REGISTER_TIMEOUT))
        .and_then(|()| control.set_write_timeout(Some(REGISTER_TIMEOUT)))
        .map_err(|error| RelayLinkError::Io(error.to_string()))?;

    write_frame(
        &mut control,
        &RelayHello {
            relay_protocol_version: RELAY_PROTOCOL_VERSION,
            role: RelayRole::HubControl,
            server_id: registration.server_id.clone(),
            connection_id: None,
        },
    )?;

    let challenge: RelayChallenge = frame::read(&mut control, MAX_RELAY_FRAME_BYTES)?;
    let nonce = decode_nonce(&challenge.nonce)?;
    let signature = sign_registration(&registration.certificate, &registration.server_id, &nonce)?;
    write_frame(
        &mut control,
        &RelayProof {
            certificate_der: encode_bytes(&registration.certificate.der),
            signature,
        },
    )?;

    match frame::read::<RelayControlEvent, _>(&mut control, MAX_RELAY_FRAME_BYTES)? {
        RelayControlEvent::Registered => {}
        RelayControlEvent::Rejected { reason } => {
            return Err(RelayLinkError::Rejected(format!("{reason:?}")));
        }
        other => return Err(RelayLinkError::Protocol(format!("{other:?}"))),
    }

    *registered_at = Some(Instant::now());
    #[cfg(test)]
    link.registrations.fetch_add(1, Ordering::AcqRel);
    {
        let mut status = link.status();
        status.registered = true;
        status.detail = None;
        link.set_for(generation, status);
    }

    // 등록 뒤에도 마감을 **남긴다**. 릴레이가 조용한 연결에 주기적으로 ping 을
    // 보내므로(`RelayControlEvent::Ping`), 그보다 오래 아무것도 오지 않는 것은
    // 정상이 아니다 — 릴레이가 죽었거나 경로가 끊겼다는 뜻이다.
    //
    // 마감을 벗기면 그 상태를 영원히 못 알아챈다. FIN 없이 끊긴 소켓 위에서
    // 노트북은 자기가 등록돼 있다고 믿은 채 앉아 있고, 폰은 밖에서 "컴퓨터가
    // 꺼져 있습니다" 를 본다.
    control
        .set_read_timeout(Some(CONTROL_SILENCE_LIMIT))
        .map_err(|error| RelayLinkError::Io(error.to_string()))?;

    while !stop.is_raised() {
        let event: RelayControlEvent = match frame::read(&mut control, MAX_RELAY_FRAME_BYTES) {
            Ok(event) => event,
            // A clean close between frames: how the relay closes a
            // registration another one of this server id replaced. A relay
            // restart or a proxy on the way may close one the same way.
            Err(FrameError::Closed) => return Err(RelayLinkError::Ended),
            Err(error) => return Err(error.into()),
        };
        let RelayControlEvent::Incoming { connection_id } = event else {
            continue;
        };
        accept_phone(
            &registration.endpoint,
            &registration.server_id,
            &connection_id,
            service,
        );
    }
    Ok(())
}

/// 폰 하나를 받으려고 데이터 연결을 연다.
///
/// **스레드를 띄운다.** 여기서 동기로 하면 이 폰이 붙어 있는 동안 control 연결의
/// `read` 가 돌지 않는다. `serve_one` 이 읽기마다 20초를 주므로, 핸드셰이크
/// 도중에 멈춘 폰 하나가 control 루프를 20~40초 막고 — 그 사이 릴레이의 페어링
/// 대기는 10초에 끝나므로 — 그동안 도착한 **다른 폰은 전부 `Timeout` 을 받는다.**
/// 세션을 오래 보고 있는 폰이 있으면 그동안 아무도 붙지 못한다.
///
/// 연결을 여는 것까지 스레드 안이다. 느린 `connect` 도 같은 자리를 막는다.
fn accept_phone(endpoint: &str, server_id: &str, connection_id: &str, service: &PairedService) {
    // 상한 없이 스레드로 옮기면 릴레이가 보내는 `Incoming` 하나당 스레드 하나가
    // 무한히 생긴다. 못 받는 전화는 그렇다고 릴레이에 말한다.
    let Some(place) = Place::take(&service.in_flight, service.limits.places.threads()) else {
        return decline(endpoint, server_id, connection_id, service);
    };

    let endpoint = endpoint.to_string();
    let server_id = server_id.to_string();
    let connection_id = connection_id.to_string();
    let service = service.clone();

    // 스레드를 못 만들면 클로저가 버려지면서 자리도 돌아온다.
    let _ = std::thread::Builder::new()
        .name("hub-relay-phone".to_string())
        .spawn(move || {
            let _place = place;
            serve_relayed_phone(&endpoint, &server_id, &connection_id, &service);
        });
}

/// Tell the relay that this hub will not serve a caller, so that the caller hears
/// "busy" at once. A relay that does not know the word drops it, and the caller
/// waits for its timeout.
fn decline(endpoint: &str, server_id: &str, connection_id: &str, service: &PairedService) {
    let Some(place) = Place::take(&service.declining, MAX_DECLINES) else {
        return;
    };
    let hello = RelayHello {
        relay_protocol_version: RELAY_PROTOCOL_VERSION,
        role: RelayRole::HubDecline,
        server_id: server_id.to_string(),
        connection_id: Some(connection_id.to_string()),
    };
    let endpoint = endpoint.to_string();
    let pairing = service.limits.pairing;
    let _ = std::thread::Builder::new()
        .name("hub-relay-decline".to_string())
        .spawn(move || {
            let _place = place;
            if let Ok(mut relay) = connect_within(&endpoint, pairing) {
                let _ = relay.set_write_timeout(Some(pairing));
                let _ = write_frame(&mut relay, &hello);
            }
        });
}

/// 데이터 연결 하나를 열어 폰을 서빙한다. 스레드 위에서 돈다.
fn serve_relayed_phone(
    endpoint: &str,
    server_id: &str,
    connection_id: &str,
    service: &PairedService,
) {
    let pairing = service.limits.pairing;
    let Ok(mut data) = connect_within(endpoint, pairing) else {
        return;
    };
    // Tracked from here: a relay that does not answer, or answers a byte at a
    // time, is cut at the deadline, and a stop reaches this socket too.
    let Some(connection) = service.connections.register(&data, pairing) else {
        return;
    };
    let hello = RelayHello {
        relay_protocol_version: RELAY_PROTOCOL_VERSION,
        role: RelayRole::HubData,
        server_id: server_id.to_string(),
        connection_id: Some(connection_id.to_string()),
    };
    if write_frame(&mut data, &hello).is_err() {
        return;
    }
    #[cfg(not(windows))]
    let accepted = matches!(
        frame::read(&mut data, MAX_RELAY_FRAME_BYTES),
        Ok(RelayAnswer::Paired)
    );
    #[cfg(windows)]
    let accepted = paired(&mut data, &connection);
    if !accepted {
        return;
    }

    connection.allow(service.limits.pre_auth);
    (service.serve)(data, connection);
}

/// Winsock can leave an outstanding receive pending after shutdown on the
/// registry's socket. Wait for room to read on the dial's own thread, where
/// eviction and stop can wake it even halfway through the relay's frame.
#[cfg(any(windows, test))]
fn paired(data: &mut TcpStream, connection: &ConnectionRegistration) -> bool {
    struct Answer<'a>(&'a mut TcpStream, &'a ConnectionRegistration);

    impl std::io::Read for Answer<'_> {
        fn read(&mut self, bytes: &mut [u8]) -> std::io::Result<usize> {
            loop {
                match self.0.read(bytes) {
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        if !self.1.wait_for_answer(Duration::from_millis(10)) {
                            return Err(std::io::ErrorKind::ConnectionAborted.into());
                        }
                    }
                    result => return result,
                }
            }
        }
    }

    if data.set_nonblocking(true).is_err() {
        return false;
    }
    let answer = frame::read(&mut Answer(data, connection), MAX_RELAY_FRAME_BYTES);
    matches!(answer, Ok(RelayAnswer::Paired))
        && connection.wait_for_answer(Duration::ZERO)
        && data.set_nonblocking(false).is_ok()
}

/// A connection to the first of `endpoint`'s addresses that answers, with
/// `budget` for all of them together. One budget each would let a name with many
/// dead addresses hold a place, and [`RelayLink::join`], as many times as long.
fn connect_within(endpoint: &str, budget: Duration) -> std::io::Result<TcpStream> {
    use std::net::ToSocketAddrs as _;
    let addresses: Vec<_> = endpoint.to_socket_addrs()?.collect();
    first_to_answer(&addresses, budget, TcpStream::connect_timeout)
}

/// Each address may take an equal share of what is left, so a dead one does not
/// use up the time of a live one behind it.
fn first_to_answer<T>(
    addresses: &[std::net::SocketAddr],
    budget: Duration,
    connect: impl Fn(&std::net::SocketAddr, Duration) -> std::io::Result<T>,
) -> std::io::Result<T> {
    let deadline = Instant::now() + budget;
    let mut last = std::io::Error::new(
        std::io::ErrorKind::InvalidInput,
        "the relay endpoint names no address",
    );
    for (address, waiting) in addresses.iter().zip((1..=addresses.len()).rev()) {
        let left = deadline.saturating_duration_since(Instant::now());
        let share = left / u32::try_from(waiting).unwrap_or(u32::MAX);
        if share.is_zero() {
            break;
        }
        match connect(address, share) {
            Ok(connected) => return Ok(connected),
            Err(error) => last = error,
        }
    }
    Err(last)
}

/// 등록 증명. 인증서 개인키로 릴레이가 낸 난수에 서명한다.
fn sign_registration(
    certificate: &HubCertificate,
    server_id: &str,
    nonce: &[u8],
) -> Result<String, RelayLinkError> {
    let random = SystemRandom::new();
    let key = EcdsaKeyPair::from_pkcs8(
        &ECDSA_P256_SHA256_ASN1_SIGNING,
        &certificate.private_key_der,
        &random,
    )
    .map_err(|error| RelayLinkError::UnusableKey(error.to_string()))?;
    let signature = key
        .sign(&random, &registration_transcript(server_id, nonce))
        .map_err(|error| RelayLinkError::UnusableKey(error.to_string()))?;
    Ok(encode_bytes(signature.as_ref()))
}

fn write_frame<T: Serialize>(stream: &mut TcpStream, value: &T) -> Result<(), RelayLinkError> {
    let framed = frame::encode(value, MAX_RELAY_FRAME_BYTES)?;
    stream
        .write_all(&framed)
        .and_then(|()| stream.flush())
        .map_err(|error| RelayLinkError::Io(error.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::{HUB_CATALOG_VERSION, HubCatalog};
    use crate::identity::{load_or_create_certificate, load_or_create_server_id};
    use crate::listener::server_config;
    use crate::team_gate::{self, Admission, TeamGate, TeamHello};
    use crate::test_phone::wait_registered;
    use dure_hub_protocol::hello;
    use std::net::TcpListener;

    struct EmptyCatalog;

    impl CatalogSource for EmptyCatalog {
        fn catalog(&self) -> HubCatalog {
            HubCatalog {
                boxes: Vec::new(),
                held_hosts: false,
                chat_sessions: Vec::new(),
                hub_catalog_version: HUB_CATALOG_VERSION,
                now_unix_ms: None,
                layout: None,
                push_registration: None,
                sessions: Vec::new(),
                unreachable: Vec::new(),
                ssh_key_asks: Vec::new(),
                ssh_key_answer: false,
                folder_questions: Vec::new(),
                server_folder_questions: Vec::new(),
                folder_answer: false,
                personal: None,
                agent_spawn: None,
            }
        }
    }

    #[test]
    fn a_stored_server_id_survives_a_restart() {
        let root = tempfile::tempdir().unwrap();
        let first = load_or_create_server_id(root.path()).unwrap();
        let second = load_or_create_server_id(root.path()).unwrap();
        assert_eq!(first, second);
        assert!(!first.is_empty());
    }

    /// 빈 파일을 조용히 새 값으로 덮으면 릴레이에 등록된 이름이 바뀌고, 폰들은
    /// 이유 없이 못 붙는다.
    #[test]
    fn an_empty_server_id_file_is_named_rather_than_replaced() {
        let root = tempfile::tempdir().unwrap();
        let existing = load_or_create_server_id(root.path()).unwrap();
        std::fs::write(root.path().join("hub-server-id"), "").unwrap();

        assert!(load_or_create_server_id(root.path()).is_err());
        // 원본이 덮이지 않았어야 다음 복구가 가능하다.
        assert!(!existing.is_empty());
    }

    #[test]
    fn the_certificate_key_can_sign_a_registration() {
        let root = tempfile::tempdir().unwrap();
        let certificate = load_or_create_certificate(root.path()).unwrap();

        let signature = sign_registration(&certificate, "server-1", b"nonce").expect("서명");

        // 릴레이의 검증자가 같은 증명을 받아들여야 한다 — 이 저장소 안에서
        // 서명하는 쪽과 검사하는 쪽이 갈리지 않는다는 것.
        let verified = dure_relay::proof::verify(
            "server-1",
            b"nonce",
            &RelayProof {
                certificate_der: encode_bytes(&certificate.der),
                signature,
            },
        )
        .expect("릴레이가 받아들인다");
        assert_eq!(verified.fingerprint, certificate.fingerprint());
    }

    /// 관통. 진짜 릴레이를 띄우고, 이 허브가 등록하고, 폰 흉내가 릴레이를 지나
    /// 붙어 목록을 받는다.
    #[test]
    fn a_phone_reaches_this_hub_through_a_real_relay() {
        let root = tempfile::tempdir().unwrap();
        let certificate = Arc::new(load_or_create_certificate(root.path()).unwrap());
        let server_id = load_or_create_server_id(root.path()).unwrap();
        let registry = Arc::new(DeviceRegistry::new(root.path()));
        let device = registry.register("내 폰".to_string()).expect("기기 등록");

        let relay_endpoint = real_relay();

        let link = Arc::new(RelayLink::default());
        start(
            &link,
            relay_endpoint.clone(),
            server_id.clone(),
            Arc::clone(&certificate),
            server_config(&certificate).unwrap(),
            registry,
            Arc::new(EmptyCatalog),
        );

        wait_registered(&link);

        let (ack, catalog) = phone_catalog(
            &relay_endpoint,
            &server_id,
            &certificate.fingerprint(),
            &device.token,
        );
        assert_eq!(ack.device_label, "내 폰");
        assert_eq!(catalog.hub_catalog_version, HUB_CATALOG_VERSION);

        link.stop();
    }

    /// 폰 흉내: 릴레이에 붙어 Paired 를 받고, 그 위에서 허브와 TLS 로 목록을 받는다.
    fn phone_catalog(
        relay_endpoint: &str,
        server_id: &str,
        fingerprint: &str,
        token: &str,
    ) -> (hello::HubHelloAck, HubCatalog) {
        let (ack, mut tls) = crate::test_phone::ask(
            relay_endpoint,
            server_id,
            fingerprint,
            token,
            hello::HubRequest::Catalog,
        )
        .expect("허브가 이 기기를 받아들인다");
        let catalog = dure_hub_protocol::catalog::read(&mut tls).expect("목록이 건너온다");
        (ack, catalog)
    }

    /// Stopping cuts a phone that is already connected.
    ///
    /// The failure this catches: `stop` ends the link's loop and leaves the
    /// connections it serves alone. A phone whose access was taken back would
    /// then be served after its hub was turned off, until the process ended.
    ///
    /// The phone does no TLS: what is checked is whether a stop closes an open
    /// socket, however far its handshake got.
    #[test]
    fn stopping_closes_a_connection_that_is_already_open() {
        let root = tempfile::tempdir().unwrap();
        let certificate = Arc::new(load_or_create_certificate(root.path()).unwrap());
        let server_id = load_or_create_server_id(root.path()).unwrap();
        let relay_endpoint = real_relay();
        let link = Arc::new(RelayLink::default());
        start(
            &link,
            relay_endpoint.clone(),
            server_id.clone(),
            Arc::clone(&certificate),
            server_config(&certificate).unwrap(),
            Arc::new(DeviceRegistry::new(root.path())),
            Arc::new(EmptyCatalog),
        );
        wait_registered(&link);

        let mut phone = crate::test_phone::through_relay(&relay_endpoint, &server_id).unwrap();
        // Watched until the hub holds it. A stop before that would close
        // nothing of the hub's, and the read below would prove nothing.
        let connections = link.connections();
        let until = Instant::now() + Duration::from_secs(5);
        while connections.len() == 0 {
            assert!(Instant::now() < until, "the hub never held the connection");
            std::thread::sleep(Duration::from_millis(10));
        }

        link.stop();

        // A closed socket reads 0 (EOF) or an error. An open one blocks until
        // the read timeout.
        phone
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let outcome = std::io::Read::read(&mut phone, &mut [0_u8; 1]);
        let closed = match &outcome {
            Ok(read) => *read == 0,
            Err(error) => !matches!(
                error.kind(),
                std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
            ),
        };
        assert!(closed, "the connection is open after the stop: {outcome:?}");
        link.join();
    }

    /// A phone through the relay has its 30 s pre-auth budget from the moment
    /// the relay paired it with this hub, never from its first byte. A phone
    /// on a slow link that authenticates inside the budget is served. One that
    /// has not authenticated when the budget ends is closed, however early its
    /// first bytes came: silent, or with its TLS handshake done and no hello.
    /// The budget is shortened to 2 s here, through the same path.
    #[test]
    fn a_relayed_phone_has_its_budget_from_pairing_and_a_slow_one_inside_it_is_served() {
        let budget = Duration::from_secs(2);
        let root = tempfile::tempdir().unwrap();
        let certificate = Arc::new(load_or_create_certificate(root.path()).unwrap());
        let server_id = load_or_create_server_id(root.path()).unwrap();
        let registry = Arc::new(DeviceRegistry::new(root.path()));
        let device = registry.register("phone".to_string()).unwrap();
        let relay_endpoint = real_relay();
        let link = Arc::new(RelayLink::default());
        start_inner(
            &link,
            RelayRegistration {
                endpoint: relay_endpoint.clone(),
                server_id: server_id.clone(),
                certificate: Arc::clone(&certificate),
            },
            server_config(&certificate).unwrap(),
            registry,
            HubServices::catalog_only(Arc::new(EmptyCatalog)),
            budget,
            REDIAL,
        );
        wait_registered(&link);
        let fingerprint = certificate.fingerprint();
        let greet = |tls: &mut crate::test_phone::PhoneStream| {
            tls.write_all(&hello::encode_hello(&device.token).unwrap())
                .and_then(|()| tls.flush())
                .map_err(|error| error.to_string())
                .and_then(|()| hello::read_ack(tls).map_err(|error| error.to_string()))
        };

        // A slow link: nothing for 1.2 s after pairing, then the handshake
        // and the hello, inside the 2 s budget.
        let mut slow = crate::test_phone::pinned(
            crate::test_phone::through_relay(&relay_endpoint, &server_id).unwrap(),
            &fingerprint,
        );
        std::thread::sleep(Duration::from_millis(1200));
        greet(&mut slow).expect("a phone that authenticates inside the budget is served");
        dure_hub_protocol::catalog::read(&mut slow).expect("and gets its answer");

        // Silent past the budget: closed before its first byte arrives.
        let mut silent = crate::test_phone::pinned(
            crate::test_phone::through_relay(&relay_endpoint, &server_id).unwrap(),
            &fingerprint,
        );
        std::thread::sleep(Duration::from_millis(2600));
        assert!(
            greet(&mut silent).is_err(),
            "the budget counted from the first byte"
        );

        // Early bytes do not extend it: the handshake at once, the hello late.
        let mut early = crate::test_phone::pinned(
            crate::test_phone::through_relay(&relay_endpoint, &server_id).unwrap(),
            &fingerprint,
        );
        early.conn.complete_io(&mut early.sock).unwrap();
        std::thread::sleep(Duration::from_millis(2600));
        assert!(
            greet(&mut early).is_err(),
            "the handshake extended the budget"
        );

        link.stop();
        link.join();
    }

    /// A relay's name may have many addresses, and a dead one takes all the time
    /// it is given. They share one budget, and each still gets its turn.
    #[test]
    fn dead_addresses_of_a_relay_share_one_budget_and_leave_time_for_a_live_one() {
        fn dead<T>(share: Duration) -> std::io::Result<T> {
            std::thread::sleep(share);
            Err(std::io::ErrorKind::TimedOut.into())
        }

        let addresses: Vec<_> = (1..=10)
            .map(|port| std::net::SocketAddr::from(([127, 0, 0, 1], port)))
            .collect();
        let budget = Duration::from_millis(500);

        let tried = Mutex::new(Vec::new());
        let started = Instant::now();
        let outcome = first_to_answer(
            &addresses,
            budget,
            |address, share| -> std::io::Result<()> {
                tried.lock().unwrap().push(address.port());
                dead(share)
            },
        );
        let took = started.elapsed();
        assert_eq!(outcome.unwrap_err().kind(), std::io::ErrorKind::TimedOut);
        // One budget each would take five seconds.
        assert!(took < Duration::from_secs(3), "took {took:?}");
        assert_eq!(tried.lock().unwrap().first(), Some(&1));

        let live = first_to_answer(&addresses[..2], Duration::from_secs(2), |address, share| {
            if address.port() == 2 {
                Ok("live")
            } else {
                dead(share)
            }
        });
        assert_eq!(live.unwrap(), "live");

        // What an address that fails at once does not use is the next one's.
        let shares = Mutex::new(Vec::new());
        let budget = Duration::from_secs(60);
        let _ = first_to_answer(&addresses[..3], budget, |_, share| -> std::io::Result<()> {
            shares.lock().unwrap().push(share.as_secs());
            Err(std::io::ErrorKind::ConnectionRefused.into())
        });
        let shares = shares.into_inner().unwrap();
        assert!(shares[0] <= 20 && shares[2] >= 50, "{shares:?}");
    }

    /// A hub that answers no list until it is let.
    struct HeldCatalog(Mutex<std::sync::mpsc::Receiver<()>>);

    impl CatalogSource for HeldCatalog {
        fn catalog(&self) -> HubCatalog {
            let _ = self.0.lock().unwrap().recv();
            EmptyCatalog.catalog()
        }
    }

    /// The phones have eight places. The ninth phone is cut off, and never closed in
    /// order: a phone takes that for "this computer removed me" and deletes its
    /// pairing. A place that is free again is the next phone's.
    #[test]
    fn a_phone_beyond_the_phones_places_is_cut_off_and_not_told_it_was_removed() {
        let root = tempfile::tempdir().unwrap();
        let certificate = Arc::new(load_or_create_certificate(root.path()).unwrap());
        let server_id = load_or_create_server_id(root.path()).unwrap();
        let registry = Arc::new(DeviceRegistry::new(root.path()));
        let token = registry.register("phone".to_string()).unwrap().token;
        let endpoint = real_relay();
        let (answer, held) = std::sync::mpsc::channel();
        let link = Arc::new(RelayLink::default());
        start(
            &link,
            endpoint.clone(),
            server_id.clone(),
            Arc::clone(&certificate),
            server_config(&certificate).unwrap(),
            registry,
            Arc::new(HeldCatalog(Mutex::new(held))),
        );
        wait_registered(&link);
        let greet = || {
            let stream = crate::test_phone::through_relay(&endpoint, &server_id).unwrap();
            let mut tls = crate::test_phone::pinned(stream, &certificate.fingerprint());
            // As a phone that asks to be told when it was removed.
            let greeting = hello::encode_phone_hello_for(&token, hello::HubRequest::Catalog);
            tls.write_all(&greeting.unwrap()).unwrap();
            tls.flush().unwrap();
            hello::read_ack(&mut tls).map(|_| tls)
        };
        let mut phones: Vec<_> = (0..places::PHONES.main)
            .map(|_| greet().expect("a place"))
            .collect();
        for _ in 0..3 {
            let ninth = greet().map(|_| ());
            let cut = matches!(
                ninth,
                Err(hello::HelloError::Frame(FrameError::Truncated(_)))
            );
            assert!(cut, "{ninth:?}");
        }

        answer.send(()).unwrap();
        phones.clear();
        let deadline = Instant::now() + Duration::from_secs(20);
        while greet().is_err() {
            assert!(Instant::now() < deadline, "no place came back");
            std::thread::sleep(Duration::from_millis(50));
        }
        drop(answer);
        link.stop();
        link.join();
    }

    /// A refusal is a dial too. While as many as may are under way, the next caller
    /// is left to the relay's timeout.
    #[test]
    fn the_hub_dials_only_a_few_refusals_at_a_time() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        listener.set_nonblocking(true).unwrap();
        let endpoint = listener.local_addr().unwrap().to_string();
        let full = LinkLimits::new(places::PHONES, PRE_AUTH_BUDGET, REGISTER_TIMEOUT);
        let service = PairedService {
            serve: Arc::new(|_, _| panic!("there was no place")),
            connections: Arc::default(),
            in_flight: Arc::new(AtomicUsize::new(full.places.threads())),
            declining: Arc::new(AtomicUsize::new(MAX_DECLINES)),
            limits: full,
        };
        let dialled_within = |wait| {
            accept_phone(&endpoint, "server-1", "caller-1", &service);
            let deadline = Instant::now() + wait;
            while Instant::now() < deadline {
                if listener.accept().is_ok() {
                    return true;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            false
        };
        assert!(!dialled_within(Duration::from_millis(500)));
        service.declining.fetch_sub(1, Ordering::AcqRel);
        assert!(dialled_within(Duration::from_secs(20)));
    }

    /// Model a pending receive that shutdown on the registry handle never wakes.
    /// Even a partial answer must give the worker back when its place is taken.
    #[test]
    fn a_quiet_dial_releases_its_worker_without_a_socket_wakeup() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let connect = || {
            let dial = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
            (dial, listener.accept().unwrap().0)
        };
        let (registered, _peer) = connect();
        let (mut data, mut relay) = connect();
        let connections = Arc::new(LiveConnections::new(Budget {
            unproved: 1,
            main: 0,
            aside: 0,
        }));
        let first = connections.register(&registered, REGISTER_TIMEOUT).unwrap();
        relay.write_all(&[0]).unwrap();
        let (done, result) = std::sync::mpsc::channel();
        let worker = std::thread::spawn(move || {
            let answer = paired(&mut data, &first);
            drop(first);
            let _ = done.send(answer);
        });
        assert!(result.recv_timeout(Duration::from_millis(50)).is_err());
        let (next, _next_peer) = connect();
        let _second = connections.register(&next, REGISTER_TIMEOUT).unwrap();
        assert_eq!(result.recv_timeout(Duration::from_secs(1)), Ok(false));
        worker.join().unwrap();
        assert_eq!(connections.len(), 1);
    }

    #[test]
    fn a_split_pairing_answer_leaves_the_stream_blocking_for_tls() {
        use std::io::Read as _;
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let mut data = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let mut relay = listener.accept().unwrap().0;
        let connections = Arc::new(LiveConnections::default());
        let connection = connections.register(&data, REGISTER_TIMEOUT).unwrap();
        let answer = frame::encode(&RelayAnswer::Paired, MAX_RELAY_FRAME_BYTES).unwrap();
        relay.write_all(&answer[..1]).unwrap();
        let worker = std::thread::spawn(move || {
            assert!(paired(&mut data, &connection));
            let mut byte = [0];
            data.read_exact(&mut byte).unwrap();
            byte
        });
        std::thread::sleep(Duration::from_millis(30));
        relay.write_all(&answer[1..]).unwrap();
        std::thread::sleep(Duration::from_millis(30));
        relay.write_all(&[42]).unwrap();
        assert_eq!(worker.join().unwrap(), [42]);
    }

    /// Every thread serves someone who can't be let go. The next callers are told
    /// so through the relay, by the id the relay announced them with.
    #[test]
    fn a_caller_the_hub_has_no_hand_free_for_is_declined() {
        // Wide enough that whoever is let go is already being served.
        let places = Budget {
            unproved: 8,
            main: 0,
            aside: 0,
        };
        let relay = crate::test_relay::OddRelay::start(places.threads() + 2, true);
        let home = tempfile::tempdir().unwrap();
        let (release, released) = std::sync::mpsc::channel::<()>();
        let released = Mutex::new(released);
        let link = Arc::new(RelayLink::default());
        start_link(
            &link,
            RelayRegistration {
                endpoint: relay.endpoint.clone(),
                server_id: "server-1".to_string(),
                certificate: Arc::new(load_or_create_certificate(home.path()).unwrap()),
            },
            LinkLimits::new(places, PRE_AUTH_BUDGET, REGISTER_TIMEOUT),
            Arc::new(move |_, _| {
                let _ = released.lock().unwrap().recv();
            }),
        );
        let dials: Vec<_> = (0..places.threads() + 2)
            .map(|_| relay.dials.recv_timeout(Duration::from_secs(30)).unwrap())
            .collect();
        let by_role = |role| {
            let mut ids: Vec<_> = dials
                .iter()
                .filter(|(hello, _)| hello.role == role)
                .map(|(hello, _)| hello.connection_id.clone().unwrap())
                .collect();
            ids.sort();
            ids
        };
        assert_eq!(by_role(RelayRole::HubData).len(), places.threads());
        assert_eq!(by_role(RelayRole::HubDecline), ["caller-12", "caller-13"]);
        drop(release);
        link.stop();
        link.join();
    }

    /// A phone removed on the computer hears it through the relay too: the
    /// hub's clean close crosses the pipe as bytes, ahead of the relay's own
    /// close of the phone's socket.
    #[test]
    fn a_removed_phone_hears_its_refusal_through_a_real_relay() {
        let root = tempfile::tempdir().unwrap();
        let certificate = Arc::new(load_or_create_certificate(root.path()).unwrap());
        let server_id = load_or_create_server_id(root.path()).unwrap();
        let registry = Arc::new(DeviceRegistry::new(root.path()));
        let device = registry.register("phone".to_string()).unwrap();
        assert!(registry.revoke(&device.device_id).unwrap().is_some());
        let relay_endpoint = real_relay();
        let link = Arc::new(RelayLink::default());
        start(
            &link,
            relay_endpoint.clone(),
            server_id.clone(),
            Arc::clone(&certificate),
            server_config(&certificate).unwrap(),
            registry,
            Arc::new(EmptyCatalog),
        );
        wait_registered(&link);

        let mut phone = crate::test_phone::pinned(
            crate::test_phone::through_relay(&relay_endpoint, &server_id).unwrap(),
            &certificate.fingerprint(),
        );
        phone
            .write_all(
                &hello::encode_phone_hello_for(&device.token, hello::HubRequest::Catalog).unwrap(),
            )
            .unwrap();
        phone.flush().unwrap();
        assert_eq!(
            hello::read_ack(&mut phone),
            Err(hello::HelloError::Frame(FrameError::Closed))
        );

        link.stop();
        link.join();
    }

    /// The other side of a decline. Without it the relay answers `Timeout`, ten
    /// seconds later.
    #[test]
    fn a_declined_caller_hears_from_a_real_relay_that_the_computer_is_busy() {
        let places = Budget {
            unproved: 8,
            main: 0,
            aside: 0,
        };
        let home = tempfile::tempdir().unwrap();
        let endpoint = real_relay();
        let (release, released) = std::sync::mpsc::channel::<()>();
        let released = Mutex::new(released);
        let link = Arc::new(RelayLink::default());
        start_link(
            &link,
            RelayRegistration {
                endpoint: endpoint.clone(),
                server_id: "server-1".to_string(),
                certificate: Arc::new(load_or_create_certificate(home.path()).unwrap()),
            },
            LinkLimits::new(places, PRE_AUTH_BUDGET, REGISTER_TIMEOUT),
            Arc::new(move |_, _| {
                let _ = released.lock().unwrap().recv();
            }),
        );
        wait_registered(&link);
        let dial = || crate::test_phone::through_relay(&endpoint, "server-1");
        let _served: Vec<_> = (0..places.threads()).map(|_| dial().unwrap()).collect();
        let declined = dial().unwrap_err();
        assert!(declined.contains("Busy"), "{declined}");
        drop(release);
        link.stop();
        link.join();
    }

    /// A real relay on a loopback port, serving until the test process ends.
    fn real_relay() -> String {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let endpoint = listener.local_addr().unwrap().to_string();
        let relay = Arc::new(dure_relay::Relay::new());
        std::thread::spawn(move || dure_relay::serve(&listener, &relay));
        endpoint
    }

    /// A catalog that names which host answered it.
    struct Answering(&'static str);

    impl CatalogSource for Answering {
        fn catalog(&self) -> HubCatalog {
            HubCatalog {
                boxes: Vec::new(),
                held_hosts: false,
                chat_sessions: Vec::new(),
                hub_catalog_version: HUB_CATALOG_VERSION,
                now_unix_ms: None,
                layout: None,
                push_registration: None,
                sessions: Vec::new(),
                unreachable: vec![crate::catalog::UnreachableBox {
                    box_id: self.0.to_string(),
                    box_label: self.0.to_string(),
                    detail: String::new(),
                }],
                ssh_key_asks: Vec::new(),
                ssh_key_answer: false,
                folder_questions: Vec::new(),
                server_folder_questions: Vec::new(),
                folder_answer: false,
                personal: None,
                agent_spawn: None,
            }
        }
    }

    /// A host hands the relay route to the next one with the same identity:
    /// `stop` then `join` end its loop promptly though it sat blocked on its
    /// control socket, and once they return the next host's registration is
    /// the route a phone reaches.
    #[test]
    fn a_joined_stop_hands_the_relay_route_to_the_next_host() {
        let root = tempfile::tempdir().unwrap();
        let certificate = Arc::new(load_or_create_certificate(root.path()).unwrap());
        let server_id = load_or_create_server_id(root.path()).unwrap();
        let registry = Arc::new(DeviceRegistry::new(root.path()));
        let device = registry.register("phone".to_string()).unwrap();
        let relay_endpoint = real_relay();
        let host = |name: &'static str| {
            let link = Arc::new(RelayLink::default());
            start(
                &link,
                relay_endpoint.clone(),
                server_id.clone(),
                Arc::clone(&certificate),
                server_config(&certificate).unwrap(),
                Arc::clone(&registry),
                Arc::new(Answering(name)),
            );
            wait_registered(&link);
            link
        };

        let first = host("first");
        let stopping = std::time::Instant::now();
        first.stop();
        first.join();
        assert!(
            stopping.elapsed() < Duration::from_secs(5),
            "the stop waited out the control socket: {:?}",
            stopping.elapsed()
        );
        assert!(!first.status().running);

        let second = host("second");
        let (_, catalog) = phone_catalog(
            &relay_endpoint,
            &server_id,
            &certificate.fingerprint(),
            &device.token,
        );
        assert_eq!(catalog.unreachable[0].box_label, "second");
        second.stop();
        second.join();
    }

    /// A hub's waits, a hundred times shorter.
    const QUICK_REDIAL: RedialTimes = RedialTimes {
        first: Duration::from_millis(10),
        ceiling: Duration::from_millis(600),
        replaced_ceiling: Duration::from_secs(3),
        lasting: Duration::from_millis(300),
    };

    /// Two running computers with one copied identity, against a real relay
    /// that ends the registration a newer one of its server id replaces
    /// (#1412). Each hub reads the relay's close as a replacement, and the two
    /// settle: a few registrations per replaced ceiling instead of one per
    /// first wait, and one of them registered nearly all of the time.
    #[test]
    fn two_hubs_with_one_identity_settle_at_a_real_relay() {
        let root = tempfile::tempdir().unwrap();
        let certificate = Arc::new(load_or_create_certificate(root.path()).unwrap());
        let server_id = load_or_create_server_id(root.path()).unwrap();
        let registry = Arc::new(DeviceRegistry::new(root.path()));
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let relay_endpoint = listener.local_addr().unwrap().to_string();
        let relay = Arc::new(dure_relay::Relay::new());
        std::thread::spawn(move || dure_relay::serve(&listener, &relay));
        let hub = || {
            let link = Arc::new(RelayLink::default());
            start_inner(
                &link,
                RelayRegistration {
                    endpoint: relay_endpoint.clone(),
                    server_id: server_id.clone(),
                    certificate: Arc::clone(&certificate),
                },
                server_config(&certificate).unwrap(),
                Arc::clone(&registry),
                HubServices::catalog_only(Arc::new(EmptyCatalog)),
                PRE_AUTH_BUDGET,
                QUICK_REDIAL,
            );
            link
        };
        let hubs = [hub(), hub()];
        let registrations = || {
            hubs.iter()
                .map(|hub| hub.registrations.load(Ordering::Acquire))
                .sum::<usize>()
        };

        // They settle within about 6 s at these waits (10 minutes at a hub's
        // own), with some 20 registrations.
        std::thread::sleep(Duration::from_secs(8));
        let settled = registrations();
        // Six seconds by the clock, not as a count of short sleeps: a hosted
        // Mac lets a 25 ms sleep last several times as long (#2862).
        let sampling = Instant::now();
        let mut held = [0usize; 2];
        let mut samples = 0;
        while sampling.elapsed() < Duration::from_secs(6) {
            for (hub, held) in hubs.iter().zip(&mut held) {
                *held += usize::from(hub.status().registered);
            }
            samples += 1;
            std::thread::sleep(Duration::from_millis(25));
        }
        let window = registrations() - settled;
        let sampled = sampling.elapsed();
        for hub in &hubs {
            hub.stop();
            hub.join();
        }

        // Fewer samples would make the share below mean nothing.
        assert!(
            samples >= 20,
            "{samples} samples in {sampled:?}: the test barely ran"
        );
        // The copy that waits takes the route and the other takes it back: two
        // registrations every 1.5 s to 3 s.
        assert!(
            window >= 2,
            "no hub replaced the other in {sampled:?}: the relay keeps both"
        );
        assert!(
            window <= 8,
            "{window} registrations in {sampled:?}: the hubs keep replacing each other"
        );
        let most = held.iter().max().copied().unwrap_or_default();
        assert!(
            most * 10 >= samples * 9,
            "neither hub held the route: {held:?} of {samples}"
        );
    }

    /// Hosts nothing.
    struct NobodysGate;

    impl TeamGate for NobodysGate {
        fn admit(&self, _hello: &TeamHello<'_>) -> Admission {
            Admission::Unknown
        }
        fn hosted(&self) -> usize {
            0
        }
        fn busy(&self, _retry_after: Duration) -> Vec<u8> {
            Vec::new()
        }
    }

    /// A relay that restarts lets go of every link it holds at the same instant.
    /// The links of both kinds dial again apart, each at a moment of its own.
    #[test]
    fn links_one_relay_lets_go_together_dial_again_apart() {
        const OF_EACH_KIND: usize = 12;
        let root = tempfile::tempdir().unwrap();
        let certificate = Arc::new(load_or_create_certificate(root.path()).unwrap());
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let endpoint = listener.local_addr().unwrap().to_string();
        let links: Vec<_> = (0..OF_EACH_KIND)
            .flat_map(|computer| {
                let [phones, team] = [(); 2].map(|()| Arc::new(RelayLink::default()));
                start(
                    &phones,
                    endpoint.clone(),
                    format!("phones-{computer}"),
                    Arc::clone(&certificate),
                    server_config(&certificate).unwrap(),
                    Arc::new(DeviceRegistry::new(root.path())),
                    Arc::new(EmptyCatalog),
                );
                team_gate::start(
                    &team,
                    endpoint.clone(),
                    format!("team-{computer}"),
                    Arc::clone(&certificate),
                    server_config(&certificate).unwrap(),
                    Arc::new(NobodysGate),
                    Arc::default(),
                );
                [phones, team]
            })
            .collect();

        let dialled = crate::test_relay::let_go_together(&listener, links.len());
        for link in &links {
            link.stop();
            link.join();
        }

        for kind in ["phones", "team"] {
            let mut after: Vec<_> = dialled
                .iter()
                .filter(|(server_id, _)| server_id.starts_with(kind))
                .map(|(_, after)| *after)
                .collect();
            after.sort();
            assert_eq!(after.len(), OF_EACH_KIND);
            let apart = after[OF_EACH_KIND - 1] - after[0];
            assert!(
                apart >= Duration::from_millis(100),
                "every {kind} link dialled again within {apart:?}: {after:?}"
            );
        }
    }

    /// A relay stand-in that registers every hub that dials and then ends the
    /// control connection after 100 ms: with a clean close, or with a reset
    /// (closed with the hub's proof unread).
    fn scripted_relay(clean: bool) -> String {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let endpoint = listener.local_addr().unwrap().to_string();
        std::thread::spawn(move || {
            for mut control in listener.incoming().flatten() {
                let registered = frame::read::<RelayHello, _>(&mut control, MAX_RELAY_FRAME_BYTES)
                    .map_err(RelayLinkError::from)
                    .and_then(|_| {
                        write_frame(
                            &mut control,
                            &RelayChallenge {
                                relay_protocol_version: RELAY_PROTOCOL_VERSION,
                                nonce: dure_hub_protocol::relay::encode_nonce(&[7; 32]),
                            },
                        )
                    })
                    .and_then(|()| {
                        if clean {
                            frame::read::<RelayProof, _>(&mut control, MAX_RELAY_FRAME_BYTES)?;
                        }
                        write_frame(&mut control, &RelayControlEvent::Registered)
                    });
                std::thread::sleep(Duration::from_millis(100));
                if registered.is_ok() && clean {
                    let _ = control.shutdown(std::net::Shutdown::Both);
                }
            }
        });
        endpoint
    }

    /// Only a clean close is taken for a replacement. Registrations that each
    /// end after 100 ms: the hub whose relay closes them cleanly waits up to
    /// the replaced ceiling, the one whose connection is reset only up to the
    /// ordinary ceiling, as a flaky network does.
    #[test]
    fn only_a_clean_close_after_registering_backs_off_past_the_ordinary_ceiling() {
        let root = tempfile::tempdir().unwrap();
        let certificate = Arc::new(load_or_create_certificate(root.path()).unwrap());
        let server_id = load_or_create_server_id(root.path()).unwrap();
        let registry = Arc::new(DeviceRegistry::new(root.path()));
        let hub = |endpoint: String| {
            let link = Arc::new(RelayLink::default());
            start_inner(
                &link,
                RelayRegistration {
                    endpoint,
                    server_id: server_id.clone(),
                    certificate: Arc::clone(&certificate),
                },
                server_config(&certificate).unwrap(),
                Arc::clone(&registry),
                HubServices::catalog_only(Arc::new(EmptyCatalog)),
                PRE_AUTH_BUDGET,
                QUICK_REDIAL,
            );
            link
        };
        let replaced = hub(scripted_relay(true));
        let reset = hub(scripted_relay(false));
        let registrations = |link: &RelayLink| link.registrations.load(Ordering::Acquire);

        // From about 2 s on, the waits after a reset are at most the ordinary
        // ceiling (0.6 s), and those after a clean close at least half of
        // 1.3 s, 2.6 s and 3 s.
        std::thread::sleep(Duration::from_millis(2500));
        let before = [registrations(&replaced), registrations(&reset)];
        std::thread::sleep(Duration::from_secs(4));
        let window = [
            registrations(&replaced) - before[0],
            registrations(&reset) - before[1],
        ];
        for link in [&replaced, &reset] {
            link.stop();
            link.join();
        }

        assert!(
            window[0] <= 3,
            "{window:?}: a clean close did not back off past the ordinary ceiling"
        );
        assert!(
            window[1] >= 4,
            "{window:?}: a reset backed off past the ordinary ceiling"
        );
    }

    /// **늦게 깨어난 옛 루프가 새 링크의 상태를 덮지 못한다.**
    ///
    /// A stop wakes the loop's wait and closes its control socket, but the
    /// loop may be connecting, for up to `REGISTER_TIMEOUT`. If the person turns
    /// the switch on again meanwhile, a new loop runs, and the old one then
    /// wakes and writes the default.
    ///
    /// Not only would the screen go back to "off": pairing reads `registered`
    /// before it draws a code, and would wait for a link that is in fact
    /// registered.
    #[test]
    fn a_stale_loop_cannot_overwrite_a_newer_links_status() {
        let link = Arc::new(RelayLink::default());

        // 1세대가 살아 있는 상태를 쓴다.
        let stale = link.open_generation();
        link.set_for(
            stale,
            RelayStatus {
                running: true,
                registered: true,
                endpoint: Some("relay:8787".to_string()),
                server_id: Some("server-1".to_string()),
                detail: None,
            },
        );
        assert!(link.status().registered);

        // 껐다 켠다. 새 세대가 열린다.
        let fresh = link.open_generation();
        link.set_for(
            fresh,
            RelayStatus {
                running: true,
                registered: true,
                endpoint: Some("relay:8787".to_string()),
                server_id: Some("server-1".to_string()),
                detail: None,
            },
        );

        // 이제야 옛 루프가 깨어나 정리한다.
        link.set_for(stale, RelayStatus::default());

        assert!(
            link.status().registered,
            "옛 루프가 새 링크를 껐다 — 이 상태로 만든 QR 은 릴레이 주소 없이 나간다"
        );
    }

    /// 그래도 지금 세대의 쓰기는 통해야 한다.
    ///
    /// 위 시험만 있으면 `set_for` 를 아무것도 안 하는 함수로 만들어도 통과한다.
    #[test]
    fn the_current_generation_still_writes() {
        let link = Arc::new(RelayLink::default());
        let generation = link.open_generation();
        link.set_for(
            generation,
            RelayStatus {
                running: true,
                registered: true,
                endpoint: None,
                server_id: None,
                detail: None,
            },
        );
        assert!(link.status().registered);
    }

    /// **멈춘 폰 하나가 다음 폰을 막지 않는다.**
    ///
    /// `accept_phone` 이 동기였을 때의 실패다. `serve_one` 은 읽기마다 20초를
    /// 주므로, 핸드셰이크 도중에 멈춘 폰 하나가 control 루프를 그만큼 막는다.
    /// 그 사이 릴레이의 페어링 대기는 10초에 끝나므로, 그동안 도착한 다른 폰은
    /// 붙는 것이 아니라 `Timeout` 을 받는다. 세션을 오래 보고 있는 폰이 하나
    /// 있으면 그동안 아무도 못 붙는다는 뜻이기도 하다.
    ///
    /// 여기서 첫 폰은 `Paired` 만 받고 **아무것도 보내지 않는다** — TLS 도
    /// 시작하지 않는다. 허브 쪽은 그 연결에서 20초를 기다리게 되고, 그동안 두
    /// 번째 폰이 끝까지 갈 수 있어야 한다.
    #[test]
    fn a_stalled_phone_does_not_block_the_next_one() {
        let root = tempfile::tempdir().unwrap();
        let certificate = Arc::new(load_or_create_certificate(root.path()).unwrap());
        let server_id = load_or_create_server_id(root.path()).unwrap();
        let registry = Arc::new(DeviceRegistry::new(root.path()));
        let device = registry.register("내 폰".to_string()).expect("기기 등록");

        let relay_endpoint = real_relay();

        let link = Arc::new(RelayLink::default());
        start(
            &link,
            relay_endpoint.clone(),
            server_id.clone(),
            Arc::clone(&certificate),
            server_config(&certificate).unwrap(),
            registry,
            Arc::new(EmptyCatalog),
        );

        wait_registered(&link);

        // 첫 폰: 자리를 잡고 조용히 있는다. 끝까지 살려 둔다 — drop 하면 허브
        // 쪽 읽기가 깨어나 버려서 막는 상황 자체가 사라진다.
        let mut stalled = TcpStream::connect(&relay_endpoint).unwrap();
        write_frame(
            &mut stalled,
            &RelayHello {
                relay_protocol_version: RELAY_PROTOCOL_VERSION,
                role: RelayRole::Client,
                server_id: server_id.clone(),
                connection_id: None,
            },
        )
        .unwrap();
        let answer: RelayAnswer = frame::read(&mut stalled, MAX_RELAY_FRAME_BYTES).unwrap();
        assert_eq!(answer, RelayAnswer::Paired, "첫 폰은 이어져야 한다");

        // 두 번째 폰: 끝까지 간다. 동기였다면 여기서 `Timeout` 을 받는다.
        let mut phone = TcpStream::connect(&relay_endpoint).unwrap();
        phone
            .set_read_timeout(Some(Duration::from_secs(20)))
            .unwrap();
        write_frame(
            &mut phone,
            &RelayHello {
                relay_protocol_version: RELAY_PROTOCOL_VERSION,
                role: RelayRole::Client,
                server_id,
                connection_id: None,
            },
        )
        .unwrap();
        let answer: RelayAnswer = frame::read(&mut phone, MAX_RELAY_FRAME_BYTES).unwrap();
        assert_eq!(
            answer,
            RelayAnswer::Paired,
            "멈춘 폰이 릴레이의 페어링 대기를 태워 버렸다"
        );

        let mut tls = crate::test_phone::pinned(phone, &certificate.fingerprint());
        tls.write_all(&hello::encode_hello(&device.token).unwrap())
            .unwrap();
        tls.flush().unwrap();
        let ack = hello::read_ack(&mut tls).expect("허브가 두 번째 폰도 받아들인다");
        assert_eq!(ack.device_label, "내 폰");

        drop(stalled);
        link.stop();
    }

    /// **배포된 진짜 릴레이**를 상대로 등록해 본다.
    ///
    /// 로컬 관통 시험은 이 프로세스가 띄운 릴레이를 상대한다. 그것으로는
    /// 배포가 살아 있는지, 방화벽·프록시·IP 할당이 맞는지 알 수 없다 — 그건
    /// 코드가 아니라 인프라의 성질이고, 인프라는 코드와 따로 깨진다.
    ///
    /// `#[ignore]`: 네트워크와 살아 있는 배포에 의존하므로 기본 스위트에서
    /// 뺀다. CI 가 이것에 기대게 되면 릴레이가 잠깐 내려갔을 때 무관한 변경이
    /// 빨개진다.
    ///
    /// ```sh
    /// DURE_RELAY_LIVE_ENDPOINT=149.248.220.81:8787 cargo test \
    ///   --manifest-path src-tauri/Cargo.toml --lib \
    ///   registers_against_the_live_relay -- --ignored --nocapture
    /// ```
    #[test]
    #[ignore]
    fn registers_against_the_live_relay() {
        let endpoint = std::env::var("DURE_RELAY_LIVE_ENDPOINT")
            .expect("DURE_RELAY_LIVE_ENDPOINT 에 배포된 릴레이 주소를 지정하세요");

        let root = tempfile::tempdir().unwrap();
        let certificate = Arc::new(load_or_create_certificate(root.path()).unwrap());
        // 실제 배포에 이 시험의 흔적을 영구히 남기지 않도록, 매번 새 임시
        // 디렉터리에서 새 server_id 를 만든다. 릴레이의 고정은 메모리에만
        // 있으므로 재시작하면 사라진다.
        let server_id = load_or_create_server_id(root.path()).unwrap();
        let registry = Arc::new(DeviceRegistry::new(root.path()));

        let link = Arc::new(RelayLink::default());
        start(
            &link,
            endpoint.clone(),
            server_id.clone(),
            Arc::clone(&certificate),
            server_config(&certificate).unwrap(),
            registry,
            Arc::new(EmptyCatalog),
        );

        let mut registered = false;
        for _ in 0..100 {
            if link.status().registered {
                registered = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(200));
        }
        let status = link.status();
        link.stop();

        assert!(
            registered,
            "배포된 릴레이({endpoint})에 등록하지 못했습니다: {status:?}"
        );
        println!("등록됨: server_id={server_id} endpoint={endpoint}");
    }
}
