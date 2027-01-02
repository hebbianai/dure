//! 폰과 그 노트북을 만나게 해 주는 것. 그 이상은 하지 않는다.
//!
//! 두 소켓을 잇고 나면 흐르는 것을 해석하지 않는다 — **해석할 수도 없다.**
//! 그 위에서 폰과 허브가 지문 고정 TLS 를 세우고, 이 프로세스는 허브의
//! 개인키를 가진 적이 없다. 우리가 이 릴레이를 직접 운영하기 때문에 그 구분이
//! 중요하다: "안 본다" 가 아니라 "볼 수 없다" 가 근거여야 한다.
//!
//! 프로토콜과 그 이유: [`dure_hub_protocol::relay`].
//!
//! # 이 프로세스가 아는 것
//!
//! `server_id`, 각 허브의 인증서 지문(등록 검증에 필요하고 어차피 공개값이다),
//! 양쪽 IP, 연결 시각과 오간 바이트 수. 그게 전부다. 세션 바이트, 터미널 내용,
//! 세션 제목, 기기 토큰은 전부 안쪽 TLS 안이다.
//!
//! 연결 로그를 영속화하지 않는다. 라우팅에 필요한 것만 메모리에 두고, 끊기면
//! 사라진다.
//!
//! To count how often one source dials one computer ([`DIAL_RATE`]), it also
//! keeps a client's address, or its IPv6 `/56`, with the `server_id` it dialled
//! until that count runs out: a few seconds after its last dial.

mod deadline;
mod dials;
mod places;
pub mod proof;
mod rates;
mod sources;

pub use rates::DialRate;
pub use sources::Sources;

use deadline::ReadUntil;
use dials::Dials;
use dure_hub_protocol::frame::{self, FrameError};
use dure_hub_protocol::relay::{
    MAX_RELAY_FRAME_BYTES, RELAY_PROTOCOL_VERSION, RelayAnswer, RelayChallenge, RelayControlEvent,
    RelayHello, RelayProof, RelayRejection, RelayRole, RelayUnavailable, encode_nonce,
};
use places::ClientPlaces;
use rates::DialRates;
use ring::rand::{SecureRandom as _, SystemRandom};
use sources::Source;
use std::collections::HashMap;
use std::io::{ErrorKind, Read, Write};
use std::net::{Ipv4Addr, Shutdown, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak, mpsc};
use std::thread::{Builder, JoinHandle};
use std::time::{Duration, Instant};

/// 동시에 다루는 연결의 상한.
///
/// 넘으면 **받자마자 닫는다**. 대기열에 쌓지 않는 이유: 쌓아 두면 메모리로 같은
/// 문제가 되고, 폰은 다시 붙으면 그만이다. 데스크탑 허브의 accept 루프가 같은
/// 이유로 같은 모양을 쓴다.
pub const MAX_CONNECTIONS: usize = 512;

/// How many clients one server may have here, waiting for its hub and paired
/// with it together.
///
/// Without it, anyone who knows one `server_id`, or one app that reconnects in
/// a loop, can take all of [`MAX_CONNECTIONS`] and lock every other computer's
/// phones out.
///
/// It stays above what a hub serves at once. The relay can't tell a paired
/// device from a stranger and the hub can, so the hub has to run out of places
/// first and choose whom it lets go.
pub const MAX_CLIENTS_PER_SERVER: usize = 64;

// One server's clients never hold more than an eighth of the relay.
const _: () = assert!(MAX_CLIENTS_PER_SERVER * 8 <= MAX_CONNECTIONS);

/// How many computers may be connected here at once.
///
/// Each of them holds one connection for as long as it is on. The rest of
/// [`MAX_CONNECTIONS`] stays for the clients that want to reach them. A
/// computer that is already connected may always register again.
pub const MAX_LIVE_SERVERS: usize = 384;

// Two crowded servers still find room next to every computer.
const _: () = assert!(MAX_LIVE_SERVERS + 2 * MAX_CLIENTS_PER_SERVER <= MAX_CONNECTIONS);

/// How often one source may dial one server here: 120 dials at once, then 20
/// a second.
///
/// A source is one address, or one IPv6 `/56`. Every dial is a caller the hub
/// has to take in before it knows who it is, and the relay can see where a dial
/// comes from where the hub can't. So the relay keeps any one source from
/// dialling a hub without end, and a member who dials from another source is
/// still put through. A dial over the rate hears that the server is busy, and
/// its hub never hears of it.
///
/// It fits an office of about twenty desks behind one address. Every team call
/// opens a connection of its own: opening the app makes a few at once, and
/// each desk in a busy channel marks every new message read.
pub const DIAL_RATE: DialRate = DialRate {
    burst: 120,
    every: Duration::from_millis(50),
};

/// How many sources and servers the dial rate keeps count of at once.
///
/// A source is forgotten within [`FORGET_RESTED_EVERY`] of having its whole
/// burst again. When every one still counts, the eighth that gets its burst
/// back first goes: a source that keeps dialling is the last one forgotten.
pub const MAX_DIAL_SOURCES: usize = 2048;

/// How often the relay lets go of the sources that may make their whole burst
/// again, so that a quiet relay keeps no address it no longer counts.
pub const FORGET_RESTED_EVERY: Duration = Duration::from_secs(1);

// At most 16 MiB, even if every server id is as long as a frame allows.
const _: () = assert!(MAX_DIAL_SOURCES * MAX_RELAY_FRAME_BYTES <= 16 * 1024 * 1024);

/// 등록을 마치기까지 주는 시간. 인증 전 연결이 살아 있을 수 있는 총 시간이다.
pub const REGISTRATION_BUDGET: Duration = Duration::from_secs(15);

/// 지문을 고정해 둘 수 있는 `server_id` 의 수.
///
/// **이 표는 연결이 끊겨도 지워지지 않는다.** 그래야 노트북이 잠깐 꺼진 사이에
/// 다른 인증서가 그 자리를 가져가지 못한다. 그런데 등록에 필요한 것은 자기가
/// 만든 자체 서명 인증서와 서명뿐이라 — 인증이 아니라 소지 증명이다 — 아무나
/// 임의의 `server_id` 로 항목을 하나씩 영구히 더할 수 있다. 배포된 머신은
/// 256MB 다(`crates/dure-relay/fly.toml`).
///
/// Refuse new server IDs at capacity without evicting existing pins. Eviction
/// could let another registrant claim a pinned identity. This limit bounds
/// memory; it does not grant retirement authority.
///
/// 값은 실제 사용량보다 훨씬 크고 메모리로는 몇 MB 수준이다. 여기에 닿는다는
/// 것은 남용이거나 이 제품이 예상보다 훨씬 커졌다는 뜻이고, 둘 다 사람이 봐야
/// 하는 일이라 로그를 남긴다.
pub const MAX_PINNED_SERVERS: usize = 10_000;

// 배포되는 값이 실제 규모보다 훨씬 크고, 256MB 안에 머무는지.
//
// 시험이 아니라 컴파일 타임 단언이다 — 상수에 대한 사실이라 실행할 것이 없고,
// 잘못 고치면 시험이 빨개지는 것보다 빌드가 멈추는 편이 빠르다. 가득 찬 표의
// **동작**은 `a_full_pin_table_refuses_a_new_server` 가 상한 1 로 확인한다.
const _: () = assert!(MAX_PINNED_SERVERS >= 1_000);
const _: () = assert!(MAX_PINNED_SERVERS <= 100_000);

/// 폰이 왔다고 알린 뒤 허브의 데이터 연결을 기다리는 시간.
///
/// 노트북이 깨어나는 시간이 아니라 **이미 control 연결을 들고 있는** 허브가
/// 소켓 하나를 여는 시간이다. 길게 잡으면 잠든 노트북 뒤에서 폰이 오래 멈춘다.
pub const PAIR_TIMEOUT: Duration = Duration::from_secs(10);

/// control 연결에 쓸 때의 상한. 막힌 허브가 폰의 스레드를 잡아 두지 못하게.
const CONTROL_WRITE_TIMEOUT: Duration = Duration::from_secs(5);

/// 조용한 control 연결에 아무 일도 없다는 말을 보내는 주기.
///
/// 프록시의 유휴 타임아웃보다 넉넉히 짧아야 한다. PaaS 들이 흔히 쓰는 값이
/// 분 단위라 60초로 잡았다 — 이 값을 늘리려면 어느 플랫폼 뒤에 두는지 알고
/// 늘려야 하고, 모르면 줄이는 쪽이 안전하다.
pub const CONTROL_PING_INTERVAL: Duration = Duration::from_secs(60);

/// 이어진 뒤 한 방향이 조용할 수 있는 시간.
///
/// 붙어서 보고만 있는 폰은 조용한 것이 정상이므로 넉넉하다. 그래도 상한이
/// 있어야 반쯤 열린 소켓(iOS 는 앱을 정지시키면서 소켓을 닫지 않는다)이 이
/// 프로세스의 스레드를 영원히 잡지 않는다.
pub const PIPE_IDLE_TIMEOUT: Duration = Duration::from_secs(15 * 60);

/// What one relay allows. The default is what the deployed relay runs with.
///
/// Tests change one of these and keep the rest, because reaching the real
/// values takes ten thousand registrations or a quarter of an hour.
#[derive(Clone, Copy, Debug)]
pub struct RelayLimits {
    /// See [`MAX_LIVE_SERVERS`].
    pub live_servers: usize,
    /// See [`MAX_PINNED_SERVERS`].
    pub pinned_servers: usize,
    /// See [`MAX_CLIENTS_PER_SERVER`].
    pub clients_per_server: usize,
    /// See [`DIAL_RATE`].
    pub dial_rate: DialRate,
    /// See [`REGISTRATION_BUDGET`].
    pub registration: Duration,
    /// See [`CONTROL_PING_INTERVAL`].
    pub control_ping: Duration,
    /// See [`PIPE_IDLE_TIMEOUT`].
    pub pipe_idle: Duration,
}

impl Default for RelayLimits {
    fn default() -> Self {
        Self {
            live_servers: MAX_LIVE_SERVERS,
            pinned_servers: MAX_PINNED_SERVERS,
            clients_per_server: MAX_CLIENTS_PER_SERVER,
            dial_rate: DIAL_RATE,
            registration: REGISTRATION_BUDGET,
            control_ping: CONTROL_PING_INTERVAL,
            pipe_idle: PIPE_IDLE_TIMEOUT,
        }
    }
}

/// 릴레이 하나의 상태 전부.
pub struct Relay {
    /// 지금 control 연결을 들고 있는 허브들.
    live: Mutex<HashMap<String, LiveHub>>,
    /// `server_id` 에 처음 등록한 인증서의 지문. 허브가 끊겨도 남는다 —
    /// 남지 않으면 잠깐 꺼진 사이에 다른 인증서가 그 자리를 가져간다.
    pins: Mutex<HashMap<String, String>>,
    /// The clients that wait for their hub's answer.
    dials: Dials,
    places: ClientPlaces,
    dial_rates: DialRates,
    sources: Sources,
    connections: AtomicUsize,
    /// 등록마다 하나씩 나가는 번호. 아래 `LiveHub::generation` 참조.
    generations: AtomicUsize,
    limits: RelayLimits,
    /// [`Relay::close`] was called. Set while `live` is held, so a registration
    /// either sees it or is in `live` for the close to end.
    closed: AtomicBool,
}

impl Default for Relay {
    fn default() -> Self {
        Self::with_limits(RelayLimits::default())
    }
}

struct LiveHub {
    control: Arc<Control>,
    /// Which registration this is, so that a thread removes only its own.
    ///
    /// The thread of a replaced connection wakes up when the new registration is
    /// already in this place. If it removed by `server_id`, the hub would go on
    /// believing it is registered, its phones would hear that the computer is
    /// off, and nothing would repair that until the app is restarted.
    generation: usize,
}

/// The sending side of a hub's control connection, which other threads use to
/// call the hub.
struct Control {
    socket: TcpStream,
    /// Held for one whole frame. It is beside the socket and not around it,
    /// because [`Self::close`] can't wait for a writer that is stuck.
    writing: Mutex<()>,
}

impl Control {
    fn new(stream: &TcpStream) -> std::io::Result<Self> {
        Ok(Self {
            socket: stream.try_clone()?,
            writing: Mutex::default(),
        })
    }

    fn hold_writing(&self) -> MutexGuard<'_, ()> {
        self.writing.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn send(&self, event: &RelayControlEvent) -> Result<(), FrameError> {
        let _writing = self.hold_writing();
        write_frame(&self.socket, event)
    }

    /// End the connection. Its own thread wakes up and cleans up after it.
    fn close(&self) {
        let _ = self.socket.shutdown(Shutdown::Both);
    }
}

/// One of the [`MAX_CONNECTIONS`], given back when it is dropped.
struct ConnectionSlot(Arc<Relay>);

impl ConnectionSlot {
    fn take(relay: &Arc<Relay>) -> Option<Self> {
        // Made first, so a refused one gives its count back as well.
        let slot = Self(Arc::clone(relay));
        (relay.connections.fetch_add(1, Ordering::AcqRel) < MAX_CONNECTIONS).then_some(slot)
    }
}

impl Drop for ConnectionSlot {
    fn drop(&mut self) {
        self.0.connections.fetch_sub(1, Ordering::AcqRel);
    }
}

impl Relay {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// A relay with other limits than the deployed one, for tests.
    #[must_use]
    pub fn with_limits(limits: RelayLimits) -> Self {
        Self {
            live: Mutex::default(),
            pins: Mutex::default(),
            dials: Dials::default(),
            places: ClientPlaces::new(limits.clients_per_server),
            dial_rates: DialRates::new(limits.dial_rate, MAX_DIAL_SOURCES),
            sources: Sources::default(),
            connections: AtomicUsize::default(),
            generations: AtomicUsize::default(),
            limits,
            closed: AtomicBool::new(false),
        }
    }

    /// This relay, with `sources` saying where its connections come from.
    #[must_use]
    pub fn with_sources(mut self, sources: Sources) -> Self {
        self.sources = sources;
        self
    }

    /// 지금 등록되어 있는 기계 수. 운영 확인용.
    #[must_use]
    pub fn live_hub_count(&self) -> usize {
        self.live.lock().map_or(0, |live| live.len())
    }

    /// 이 `server_id` 에 고정된 지문. 시험과 운영 확인용.
    #[must_use]
    pub fn pinned_fingerprint(&self, server_id: &str) -> Option<String> {
        self.pins
            .lock()
            .ok()
            .and_then(|pins| pins.get(server_id).cloned())
    }

    /// Stop: [`serve`] takes no connection after its next one, and every hub
    /// registered here is let go, as when its connection drops. A pair already
    /// joined runs until one of its ends closes. The deployed relay never
    /// stops; a test's does ([`OnLoopback`]).
    pub fn close(&self) {
        let live = self.live.lock().unwrap_or_else(PoisonError::into_inner);
        self.closed.store(true, Ordering::Release);
        for hub in live.values() {
            hub.control.close();
        }
    }

    fn is_closed(&self) -> bool {
        self.closed.load(Ordering::Acquire)
    }
}

/// A relay served on a loopback port of its own until this is dropped, which
/// closes it ([`Relay::close`]), wakes [`serve`] and waits until it has
/// returned. So a test that ends takes its relay's port and hubs with it.
pub struct OnLoopback {
    endpoint: String,
    relay: Arc<Relay>,
    /// Ends once [`serve`] has returned and let go of its port.
    serving: Mutex<mpsc::Receiver<()>>,
}

impl OnLoopback {
    /// # Errors
    ///
    /// When no loopback port or thread is free.
    pub fn serve(relay: Relay) -> std::io::Result<Self> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        let endpoint = listener.local_addr()?.to_string();
        let relay = Arc::new(relay);
        let served = Arc::clone(&relay);
        let (serves, serving) = mpsc::channel();
        Builder::new()
            .name("relay-on-loopback".to_string())
            .spawn(move || {
                let _ = serves.send(());
                serve(&listener, &served);
                drop((listener, served, serves));
            })?;
        // A thread that only starts while another one ends waits for it on Windows.
        let _ = serving.recv();
        Ok(Self {
            endpoint,
            relay,
            serving: Mutex::new(serving),
        })
    }

    /// The `host:port` a hub and its phones dial.
    #[must_use]
    pub fn endpoint(&self) -> &str {
        &self.endpoint
    }

    #[must_use]
    pub fn relay(&self) -> &Arc<Relay> {
        &self.relay
    }

    /// Keep serving until the calling thread ends, and give its endpoint and
    /// relay. A test runs on a thread of its own, so its relay ends with it,
    /// whichever helper asked for the relay.
    #[must_use]
    pub fn for_this_thread(self) -> (String, Arc<Relay>) {
        thread_local! {
            static KEPT: std::cell::RefCell<Vec<OnLoopback>> =
                const { std::cell::RefCell::new(Vec::new()) };
        }
        let handles = (self.endpoint.clone(), Arc::clone(&self.relay));
        KEPT.with_borrow_mut(|kept| kept.push(self));
        handles
    }
}

impl Drop for OnLoopback {
    fn drop(&mut self) {
        self.relay.close();
        // `accept` wakes only for a connection. When none can be made (no file
        // or port left), `serve` goes on waiting, and is not waited for.
        if TcpStream::connect(&self.endpoint).is_ok() {
            // Not for the thread to end: this may run as another one ends
            // ([`Self::for_this_thread`]), and Windows ends one at a time.
            let serving = self.serving.get_mut();
            let _ = serving.unwrap_or_else(PoisonError::into_inner).recv();
        }
    }
}

/// Accept and serve each connection, until the relay is closed
/// ([`Relay::close`]).
pub fn serve(listener: &TcpListener, relay: &Arc<Relay>) {
    let counting = Arc::downgrade(relay);
    let forgetting = Builder::new()
        .name("relay-forget-rested".to_string())
        .spawn(move || forget_rested_dials(&counting));
    if let Err(error) = forgetting {
        log(&format!("No thread to forget rested dial counts: {error}"));
    }

    for incoming in listener.incoming() {
        if relay.is_closed() {
            return;
        }
        let Ok(stream) = incoming else { continue };

        let Some(slot) = ConnectionSlot::take(relay) else {
            // 받자마자 닫는다. 이유를 말해 주려면 프레임을 하나 써야 하고,
            // 그것은 상한에 걸린 상황에서 하려는 일이 아니다.
            let _ = stream.shutdown(Shutdown::Both);
            continue;
        };

        let relay = Arc::clone(relay);
        spawn(Builder::new(), move || {
            let _slot = slot;
            serve_one(stream, &relay);
        });
    }
}

/// Let the dial rates forget rested sources every [`FORGET_RESTED_EVERY`], for
/// as long as the relay lives.
fn forget_rested_dials(relay: &Weak<Relay>) {
    while let Some(live) = relay.upgrade() {
        live.dial_rates.forget_rested(Instant::now());
        drop(live);
        std::thread::sleep(FORGET_RESTED_EVERY);
    }
}

/// Run `work` on a thread of its own.
///
/// When the system has no thread to give, `work` is dropped unrun with all it
/// holds: its sockets close and its place is free again. That costs one
/// connection, where a panic here would cost everyone theirs.
fn spawn(thread: Builder, work: impl FnOnce() + Send + 'static) -> Option<JoinHandle<()>> {
    thread
        .spawn(work)
        .inspect_err(|error| log(&format!("Dropped a connection, no thread for it: {error}")))
        .ok()
}

/// Unlike `eprintln!`, this doesn't panic when nobody reads the log.
fn log(message: &str) {
    let _ = writeln!(std::io::stderr(), "[relay] {message}");
}

/// 붙은 소켓 하나. 인사를 읽고 역할에 따라 갈린다.
fn serve_one(stream: TcpStream, relay: &Arc<Relay>) {
    // BSD 계열에서 `accept` 는 리스너의 논블로킹을 물려받는다. 되돌리지 않으면
    // 첫 `read` 가 `WouldBlock` 으로 즉시 실패하고, 저쪽에서는 "붙자마자
    // 끊긴다" 로만 보인다 — 데스크탑 허브가 같은 함정을 적어 두었다.
    if stream.set_nonblocking(false).is_err() {
        return;
    }
    let _ = stream.set_write_timeout(Some(CONTROL_WRITE_TIMEOUT));
    let deadline = Instant::now() + relay.limits.registration;

    let Ok(source) = relay.sources.read(&stream, deadline) else {
        return;
    };
    let Ok(hello) = read_frame::<RelayHello>(&stream, deadline) else {
        return;
    };
    if hello.relay_protocol_version != RELAY_PROTOCOL_VERSION {
        let _ = write_frame(
            &stream,
            &RelayControlEvent::Rejected {
                reason: RelayRejection::UnsupportedVersion,
            },
        );
        return;
    }

    match hello.role {
        RelayRole::HubControl => serve_hub_control(stream, &hello.server_id, relay, deadline),
        // The hub's answers to a client it was told of. They hand over a socket
        // or nothing, and say nothing back.
        RelayRole::HubData => relay.dials.accept(&hello, stream),
        RelayRole::HubDecline => relay.dials.decline(&hello),
        RelayRole::Client => serve_client(stream, &hello.server_id, source, relay),
    }
}

/// 허브의 control 연결. 등록하고, 끊길 때까지 산다.
fn serve_hub_control(stream: TcpStream, server_id: &str, relay: &Arc<Relay>, deadline: Instant) {
    let mut nonce = [0u8; 32];
    if SystemRandom::new().fill(&mut nonce).is_err() {
        return;
    }
    if write_frame(
        &stream,
        &RelayChallenge {
            relay_protocol_version: RELAY_PROTOCOL_VERSION,
            nonce: encode_nonce(&nonce),
        },
    )
    .is_err()
    {
        return;
    }

    let Ok(submitted) = read_frame::<RelayProof>(&stream, deadline) else {
        return;
    };
    let verified = match proof::verify(server_id, &nonce, &submitted) {
        Ok(verified) => verified,
        Err(reason) => {
            let _ = write_frame(&stream, &RelayControlEvent::Rejected { reason });
            return;
        }
    };

    let Ok(control) = Control::new(&stream).map(Arc::new) else {
        return;
    };
    // Held until the hub has its answer: a client that finds the registration
    // before that waits here, and its call can't overtake the answer.
    let writing = control.hold_writing();
    let registered = register(relay, server_id, verified.fingerprint, &control);
    let answer = match registered {
        Ok(_) => RelayControlEvent::Registered,
        Err(reason) => RelayControlEvent::Rejected { reason },
    };
    let answered = write_frame(&stream, &answer);
    drop(writing);
    let Ok(generation) = registered else {
        return;
    };

    // 이 스레드의 남은 일은 **끊김을 알아채는 것**과, 조용한 연결에 주기적으로 말을
    // 거는 것이다. 이유는 `CONTROL_PING_INTERVAL` 과 `RelayControlEvent::Ping` 에 있다.
    if answered.is_ok() {
        while is_quiet(&stream, relay.limits.control_ping)
            && control.send(&RelayControlEvent::Ping).is_ok()
        {}
    }
    let gone = remove_live(relay, server_id, generation);
    // Dropping the socket isn't enough: the clients this connection brought hold
    // on to `control` for as long as their pairs live.
    control.close();
    // After the close: a client that found this registration before it was
    // removed either opened its dial before this and is told here, or calls the
    // hub after the close and fails. Either way it hears that the computer is
    // offline.
    if gone {
        relay.dials.hub_left(server_id, generation);
    }
}

/// Wait for one ping `interval`. `false` when the connection is over.
///
/// The hub never sends on control, so this wakes up for the interval, for the
/// end of the connection, or for bytes the protocol doesn't have, which end it
/// as well. Silence after the registration is normal: the deadline before it is
/// for proving who it is, as the desktop hub decides at its own authentication
/// boundary.
///
/// A signal is none of these. On Linux a read that waits with a timeout is
/// never restarted after one, nor after the process was stopped and continued,
/// so it reads again for what is left of the interval.
fn is_quiet(control: &TcpStream, interval: Duration) -> bool {
    let mut waiting = ReadUntil {
        stream: control,
        deadline: Instant::now() + interval,
    };
    loop {
        match waiting.read(&mut [0u8; 64]) {
            Err(error) if error.kind() == ErrorKind::Interrupted => {}
            outcome => {
                return outcome.is_err_and(|error| {
                    matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut)
                });
            }
        }
    }
}

/// Make `control` the one connection of its server, and end the one it replaces.
/// Returns the generation that [`remove_live`] asks for.
fn register(
    relay: &Relay,
    server_id: &str,
    fingerprint: String,
    control: &Arc<Control>,
) -> Result<usize, RelayRejection> {
    let mut pins = relay.pins.lock().unwrap_or_else(PoisonError::into_inner);
    let mut live = relay.live.lock().unwrap_or_else(PoisonError::into_inner);

    // TOFU. 처음 등록한 인증서가 그 `server_id` 를 갖는다.
    let pinned = pins.get(server_id);
    if pinned.is_some_and(|pinned| *pinned != fingerprint) {
        return Err(RelayRejection::FingerprintChanged);
    }
    let has_room = (pinned.is_some() || pins.len() < relay.limits.pinned_servers)
        && (live.contains_key(server_id) || live.len() < relay.limits.live_servers);
    if !has_room {
        let full = format!(
            "Refused a new computer: {} pinned, {} connected",
            pins.len(),
            live.len()
        );
        drop((pins, live));
        // 조용히 거절하지 않는다. 이 상한에 닿는 것은 남용이거나 이 제품이 예상보다
        // 커졌다는 뜻이고, 둘 다 사람이 봐야 한다 — 그리고 이 프로세스의 상태는
        // 전부 휘발성이라 로그 말고는 나중에 알아낼 방법이 없다.
        log(&full);
        return Err(RelayRejection::TooManyConnections);
    }

    pins.entry(server_id.to_string()).or_insert(fingerprint);
    let generation = relay.generations.fetch_add(1, Ordering::Relaxed);
    let replaced = live.insert(
        server_id.to_string(),
        LiveHub {
            control: Arc::clone(control),
            generation,
        },
    );
    if let Some(replaced) = replaced {
        replaced.control.close();
    }
    // Registered after the relay closed: let go at once, as the close let go of
    // the others.
    if relay.is_closed() {
        control.close();
    }
    Ok(generation)
}

/// Remove this registration, unless another one has taken its place. See
/// [`LiveHub::generation`]. `true` when `server_id` has no registration left.
fn remove_live(relay: &Arc<Relay>, server_id: &str, generation: usize) -> bool {
    let Ok(mut live) = relay.live.lock() else {
        return false;
    };
    if live
        .get(server_id)
        .is_some_and(|hub| hub.generation == generation)
    {
        live.remove(server_id);
    }
    !live.contains_key(server_id)
}

/// 폰. 자리를 하나 만들고 허브를 부른 뒤 기다린다.
fn serve_client(stream: TcpStream, server_id: &str, source: Source, relay: &Arc<Relay>) {
    let registered = {
        let Ok(live) = relay.live.lock() else { return };
        live.get(server_id)
            .map(|hub| (Arc::clone(&hub.control), hub.generation))
    };
    let Some((control, generation)) = registered else {
        // 등록된 적조차 없는 것과 지금 꺼져 있는 것을 구별해 답한다. 구별하지
        // 않으면 폰이 "컴퓨터가 꺼져 있습니다" 를 말할 수 없다 — 그 문장은
        // 밖에서 폰을 꺼낸 사람이 가장 먼저 알아야 하는 것이다.
        let known = relay.pinned_fingerprint(server_id).is_some();
        let reason = if known {
            RelayUnavailable::Offline
        } else {
            RelayUnavailable::Unknown
        };
        turn_away(&stream, reason);
        return;
    };
    // Before the dial takes a place, and before the hub hears of it.
    if !relay.dial_rates.admit(source, server_id, Instant::now()) {
        turn_away(&stream, RelayUnavailable::Busy);
        return;
    }
    let Some(_place) = relay.places.take(server_id) else {
        turn_away(&stream, RelayUnavailable::Busy);
        return;
    };

    let Some(dial) = relay.dials.open(server_id, generation) else {
        return;
    };

    let called = control.send(&RelayControlEvent::Incoming {
        connection_id: dial.connection_id().to_string(),
    });
    if called.is_err() {
        turn_away(&stream, RelayUnavailable::Offline);
        return;
    }

    let hub_stream = match dial.wait(PAIR_TIMEOUT) {
        Ok(hub_stream) => hub_stream,
        Err(reason) => {
            turn_away(&stream, reason);
            return;
        }
    };

    // 양쪽에 "여기부터 바이트다" 를 알린다. 순서가 중요하다 — 허브 쪽을 먼저
    // 풀어 주면 폰이 아직 이 프레임을 읽기 전에 TLS 첫 바이트가 도착한다.
    // 그래도 깨지지 않지만(스트림이므로), 폰의 파서가 프레임 하나를 읽고
    // 넘어가는 모양이라 경계가 흐려진다.
    if write_frame(&stream, &RelayAnswer::Paired).is_err()
        || write_frame(&hub_stream, &RelayAnswer::Paired).is_err()
    {
        return;
    }

    pipe(stream, hub_stream, relay.limits.pipe_idle);
}

/// Tell a client why it isn't paired. Its connection ends with this.
fn turn_away(client: &TcpStream, reason: RelayUnavailable) {
    let _ = write_frame(client, &RelayAnswer::Unavailable { reason });
}

/// 두 소켓을 잇는다. 여기서부터 이 프로세스는 내용을 보지 않는다.
fn pipe(client: TcpStream, hub: TcpStream, idle: Duration) {
    let (Ok(client_read), Ok(hub_read)) = (client.try_clone(), hub.try_clone()) else {
        return;
    };
    for stream in [&client, &hub, &client_read, &hub_read] {
        let _ = stream.set_read_timeout(Some(idle));
        let _ = stream.set_write_timeout(Some(idle));
    }

    let Some(upward) = spawn(Builder::new(), move || {
        copy_until_done(client_read, hub);
    }) else {
        return;
    };
    copy_until_done(hub_read, client);
    let _ = upward.join();
}

/// 한 방향. 끝나면 **양쪽을 닫는다**.
///
/// 한쪽만 닫으면 반대 방향 스레드가 상한까지 살아 있고, 그동안 이 쌍이 자리를
/// 차지한다. 터미널 연결은 한 방향이 끝나면 반대도 쓸모가 없다.
///
/// It ends at the end of `from`, an error or the idle timeout, never at a signal:
/// `io::copy` reads again after one. On Linux a read that waits with a timeout is
/// never restarted after a signal, and ending there cut a pair off before the
/// hub's answer had come through (#2948).
fn copy_until_done(mut from: TcpStream, mut to: TcpStream) {
    let _ = std::io::copy(&mut from, &mut to);
    let _ = from.shutdown(Shutdown::Both);
    let _ = to.shutdown(Shutdown::Both);
}

fn read_frame<T: serde::de::DeserializeOwned>(
    stream: &TcpStream,
    deadline: Instant,
) -> Result<T, FrameError> {
    frame::read(&mut ReadUntil { stream, deadline }, MAX_RELAY_FRAME_BYTES)
}

fn write_frame<T: serde::Serialize>(mut stream: &TcpStream, value: &T) -> Result<(), FrameError> {
    let framed = frame::encode(value, MAX_RELAY_FRAME_BYTES)?;
    stream
        .write_all(&framed)
        .and_then(|()| stream.flush())
        .map_err(|_| FrameError::Truncated("The document was not sent whole"))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// No system has a stack of this size to give.
    const NO_SUCH_STACK: usize = 1 << 50;

    #[test]
    fn work_that_gets_no_thread_lets_go_of_what_it_holds() {
        let relay = Arc::new(Relay::new());
        let listener = TcpListener::bind(("127.0.0.1", 0)).expect("binds");
        let mut peer = TcpStream::connect(listener.local_addr().expect("address")).expect("dials");
        let (stream, _) = listener.accept().expect("accepts");
        let slot = ConnectionSlot::take(&relay).expect("a free slot");

        let spawned = spawn(Builder::new().stack_size(NO_SUCH_STACK), move || {
            let _held = (slot, stream);
        });

        assert!(spawned.is_none());
        assert_eq!(relay.connections.load(Ordering::Acquire), 0);
        peer.set_read_timeout(Some(Duration::from_secs(5)))
            .expect("deadline");
        assert_eq!(peer.read(&mut [0u8; 1]).expect("the end"), 0);
    }

    /// A quiet relay keeps no address it no longer counts.
    #[test]
    fn a_served_relay_forgets_rested_dial_counts_on_its_own() {
        let relay = Arc::new(Relay::with_limits(RelayLimits {
            dial_rate: DialRate {
                burst: 1,
                every: Duration::from_millis(10),
            },
            ..RelayLimits::default()
        }));
        let localhost = Source::of(std::net::Ipv4Addr::LOCALHOST.into());
        assert!(relay.dial_rates.admit(localhost, "server", Instant::now()));
        let listener = TcpListener::bind(("127.0.0.1", 0)).expect("binds");
        let served = Arc::clone(&relay);
        std::thread::spawn(move || serve(&listener, &served));

        let deadline = Instant::now() + FORGET_RESTED_EVERY * 5;
        while relay.dial_rates.len() > 0 && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }

        assert_eq!(relay.dial_rates.len(), 0);
    }

    /// A hub whose registration lands after the close is let go as the close
    /// let go of the others.
    #[test]
    fn a_hub_registered_after_the_close_is_let_go() {
        let relay = Relay::new();
        relay.close();
        let listener = TcpListener::bind(("127.0.0.1", 0)).expect("binds");
        let mut hub = TcpStream::connect(listener.local_addr().expect("address")).expect("dials");
        let (stream, _) = listener.accept().expect("accepts");
        let control = Arc::new(Control::new(&stream).expect("a control"));

        register(&relay, "server", "fingerprint".to_string(), &control).expect("registered");

        hub.set_read_timeout(Some(Duration::from_secs(5)))
            .expect("deadline");
        assert_eq!(hub.read(&mut [0u8; 1]).expect("the end"), 0);
    }

    #[test]
    fn a_connection_over_the_limit_takes_no_slot() {
        let relay = Arc::new(Relay::new());
        let mut held: Vec<_> = (0..MAX_CONNECTIONS)
            .map(|_| ConnectionSlot::take(&relay).expect("a free slot"))
            .collect();
        assert!(ConnectionSlot::take(&relay).is_none());

        held.pop();
        assert!(ConnectionSlot::take(&relay).is_some());
    }
}
