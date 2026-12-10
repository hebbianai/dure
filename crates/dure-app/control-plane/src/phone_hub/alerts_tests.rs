use super::*;
use base64::Engine as _;
use dure_hub_protocol::push::{
    ApnsEnvironment, PushId, PushLanguage, PushPreference, PushSubscription,
};
use dure_phone_hub::alerts::{Held, Occasion, Subject};
use dure_phone_hub::push::{Answer, PushHttp, SignedRequest, Unreachable};
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc;
use std::time::Duration;

/// Where a held send says it arrived, and what lets it through.
type Gate = (mpsc::Sender<()>, Arc<Mutex<mpsc::Receiver<()>>>);

/// A push service that answers each phone as it is told to, 202 by default,
/// and keeps what it was sent: the phone's token and the event id.
#[derive(Default)]
struct Service {
    answers: Mutex<HashMap<String, Result<Answer, Unreachable>>>,
    sent: Mutex<Vec<(String, String)>>,
    /// While set, each send says it arrived and waits, at most 5 s, to be
    /// let through.
    gate: Mutex<Option<Gate>>,
}

impl Service {
    fn answer(&self, to: &str, answer: Result<Answer, Unreachable>) {
        self.answers.lock().unwrap().insert(to.repeat(32), answer);
    }

    /// What was sent since the last time this was asked, by token's first
    /// two letters and event id.
    fn take(&self) -> Vec<(String, String)> {
        let mut sent = std::mem::take(&mut *self.sent.lock().unwrap());
        sent.sort();
        sent
    }
}

impl PushHttp for Service {
    fn post(&self, _: &reqwest::Url, request: &SignedRequest) -> Result<Answer, Unreachable> {
        let request = serde_json::to_value(request).unwrap();
        let message = base64::engine::general_purpose::STANDARD
            .decode(request["message"].as_str().unwrap())
            .unwrap();
        let message: serde_json::Value = serde_json::from_slice(&message).unwrap();
        let token = message["subscription"]["token"]
            .as_str()
            .unwrap()
            .to_string();
        let event = message["event"]["eventId"].as_str().unwrap().to_string();
        let gate = self.gate.lock().unwrap().clone();
        if let Some((arrived, release)) = gate {
            arrived.send(()).unwrap();
            let _ = release.lock().unwrap().recv_timeout(Duration::from_secs(5));
        }
        self.sent
            .lock()
            .unwrap()
            .push((token[..2].to_string(), event));
        self.answers
            .lock()
            .unwrap()
            .get(&token)
            .copied()
            .unwrap_or(Ok(Answer::from(202)))
    }
}

/// A hub's home with its identity and registry, the service its alerts go
/// to, and a clock the test moves.
struct Hub {
    home: tempfile::TempDir,
    registry: Arc<DeviceRegistry>,
    service: Arc<Service>,
    push: Arc<PushService>,
    clock: Arc<AtomicU64>,
}

impl Hub {
    fn new() -> Self {
        Self::with_endpoint(Some("https://push.invalid/v1/".into()))
    }

    fn with_endpoint(endpoint: Option<String>) -> Self {
        let home = tempfile::tempdir().unwrap();
        dure_phone_hub::identity::load_or_create_certificate(home.path()).unwrap();
        let service = Arc::new(Service::default());
        Self {
            registry: Arc::new(DeviceRegistry::new(home.path())),
            push: Arc::new(PushService::reached_through(endpoint, service.clone())),
            service,
            home,
            clock: Arc::new(AtomicU64::new(1_000_000)),
        }
    }

    /// Pair a phone whose alerts go to `to`, repeated.
    fn phone(&self, to: &str) {
        let device = self.registry.register("phone".into()).unwrap();
        let subscription = PushSubscription {
            token: to.repeat(32).try_into().unwrap(),
            environment: ApnsEnvironment::Sandbox,
            preference: PushPreference::All,
            language: PushLanguage::En,
        };
        self.registry
            .set_push(&device.token, Some(subscription))
            .unwrap();
    }

    fn owner(&self) -> Arc<AlertOwner> {
        let clock = Arc::clone(&self.clock);
        AlertOwner::with_clock(
            self.home.path(),
            Box::new(move || clock.load(Ordering::SeqCst)),
        )
    }

    fn later(&self, by: Duration) {
        self.clock
            .fetch_add(u64::try_from(by.as_millis()).unwrap(), Ordering::SeqCst);
    }

    async fn raise(&self, owner: &Arc<AlertOwner>, alert: Alert) -> Raised {
        self.raise_as(owner, alert, Producer::Screen, AgentFacts::default())
            .await
    }

    async fn raise_as(
        &self,
        owner: &Arc<AlertOwner>,
        alert: Alert,
        from: Producer,
        facts: AgentFacts,
    ) -> Raised {
        owner
            .raise(
                Arc::clone(&self.registry),
                Arc::clone(&self.push),
                alert,
                from,
                facts,
            )
            .await
    }

    fn file(&self) -> PathBuf {
        self.home.path().join(FILE)
    }

    /// Put `bytes` where the record is, owner-only as the hub writes it.
    fn write_record(&self, bytes: &str) {
        use std::io::Write as _;
        use std::os::unix::fs::OpenOptionsExt as _;
        std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(self.file())
            .unwrap()
            .write_all(bytes.as_bytes())
            .unwrap();
    }
}

fn alert(event_id: &str, occasion: Occasion) -> Alert {
    Alert {
        event_id: event_id.to_string(),
        about: Some(Subject {
            key: PushId::try_from("managed_1".to_string()).unwrap(),
            provider: None,
        }),
        occasion,
    }
}

fn finished(turn: &str) -> Alert {
    alert(
        &format!("hmux:s:7:turn:{turn}"),
        Occasion::TurnFinished { reply: None },
    )
}

fn approval(id: &str) -> Alert {
    alert(
        &format!("hmux:s:7:attention:{id}"),
        Occasion::Approval { answer: None },
    )
}

fn sent(to: &str, event: &Alert) -> (String, String) {
    (to.to_string(), event.event_id.clone())
}

#[tokio::test]
async fn an_episode_goes_to_each_phone_once_also_after_a_restart() {
    let hub = Hub::new();
    hub.phone("aa");
    hub.phone("bb");
    let owner = hub.owner();
    assert_eq!(
        hub.raise(&owner, finished("1")).await,
        Raised::Sent { phones: 2 }
    );
    assert_eq!(
        hub.service.take(),
        [sent("aa", &finished("1")), sent("bb", &finished("1"))]
    );
    assert_eq!(hub.raise(&owner, finished("1")).await, Raised::AlreadySent);
    owner.close();

    let next = hub.owner();
    assert_eq!(hub.raise(&next, finished("1")).await, Raised::AlreadySent);
    assert_eq!(hub.service.take(), []);
}

/// A phone the service took an alert for is not sent it again while another
/// phone is tried again (#1246 S3 review, change 1).
#[tokio::test]
async fn only_the_phone_that_failed_is_tried_again() {
    let hub = Hub::new();
    hub.phone("aa");
    hub.phone("bb");
    hub.service.answer("aa", Ok(Answer::from(500)));
    let owner = hub.owner();
    assert!(matches!(
        hub.raise(&owner, finished("1")).await,
        Raised::Failed(_)
    ));
    assert_eq!(hub.service.take().len(), 2);

    assert!(matches!(
        hub.raise(&owner, finished("1")).await,
        Raised::Failed(_)
    ));
    assert_eq!(hub.service.take(), [], "not before its wait");

    hub.later(Duration::from_secs(5));
    hub.service.answer("aa", Ok(Answer::from(202)));
    assert_eq!(
        hub.raise(&owner, finished("1")).await,
        Raised::Sent { phones: 1 }
    );
    assert_eq!(hub.service.take(), [sent("aa", &finished("1"))]);
    assert_eq!(hub.raise(&owner, finished("1")).await, Raised::AlreadySent);
}

/// 403 and 422 are final for that phone; 429 is tried again when the
/// service says, not sooner.
#[tokio::test]
async fn a_refusal_is_final_and_a_busy_service_is_tried_when_it_says() {
    let hub = Hub::new();
    for (to, status) in [("aa", 403), ("bb", 422)] {
        hub.phone(to);
        hub.service.answer(to, Ok(Answer::from(status)));
    }
    hub.phone("cc");
    hub.service.answer(
        "cc",
        Ok(Answer {
            status: 429,
            retry_after: Some(Duration::from_secs(120)),
        }),
    );
    let owner = hub.owner();
    assert!(matches!(
        hub.raise(&owner, approval("attention-1")).await,
        Raised::Failed(_)
    ));
    assert_eq!(hub.service.take().len(), 3);

    hub.later(Duration::from_secs(60));
    hub.raise(&owner, approval("attention-1")).await;
    assert_eq!(hub.service.take(), [], "the service asked for 120 s");

    hub.later(Duration::from_secs(60));
    hub.service.answer("cc", Ok(Answer::from(202)));
    assert_eq!(
        hub.raise(&owner, approval("attention-1")).await,
        Raised::Sent { phones: 1 }
    );
    assert_eq!(hub.service.take(), [sent("cc", &approval("attention-1"))]);
}

/// A nudge and a pass that raise one episode at the same time send it once
/// (change 4).
#[tokio::test(flavor = "multi_thread")]
async fn one_episode_raised_twice_at_once_is_sent_once() {
    let hub = Arc::new(Hub::new());
    hub.phone("aa");
    let (arrived, sending) = mpsc::channel();
    let (release, released) = mpsc::channel();
    *hub.service.gate.lock().unwrap() = Some((arrived, Arc::new(Mutex::new(released))));
    let owner = hub.owner();
    let first = tokio::spawn({
        let (hub, owner) = (Arc::clone(&hub), Arc::clone(&owner));
        async move { hub.raise(&owner, finished("1")).await }
    });
    tokio::task::spawn_blocking(move || sending.recv_timeout(Duration::from_secs(5)))
        .await
        .unwrap()
        .expect("the first send reached the service");

    assert_eq!(hub.raise(&owner, finished("1")).await, Raised::AlreadySent);
    release.send(()).unwrap();
    assert_eq!(first.await.unwrap(), Raised::Sent { phones: 1 });
    assert_eq!(hub.service.take(), [sent("aa", &finished("1"))]);
}

/// Unreadable is not absent: such a record is moved aside, never read as no
/// record, and the hub goes on with an empty one (change 5).
#[tokio::test]
async fn a_record_that_cannot_be_read_is_set_aside() {
    let other_version = serde_json::json!({ "alerts_version": 2, "sent": [] }).to_string();
    let too_large = format!(
        "{{\"alerts_version\":1,\"sent\":[\"{}\"]}}",
        "a".repeat(usize::try_from(MAX_FILE_BYTES).unwrap())
    );
    let fine = serde_json::json!({ "alerts_version": 1, "sent": [] }).to_string();
    for (number, (unreadable, owner_only)) in [
        ("{ not json", true),
        (other_version.as_str(), true),
        (too_large.as_str(), true),
        (fine.as_str(), false),
    ]
    .into_iter()
    .enumerate()
    {
        let hub = Hub::new();
        hub.phone("aa");
        if owner_only {
            hub.write_record(unreadable);
        } else {
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::write(hub.file(), unreadable).unwrap();
            std::fs::set_permissions(hub.file(), std::fs::Permissions::from_mode(0o644)).unwrap();
        }
        let owner = hub.owner();
        let aside = hub.home.path().join(format!("{FILE}.unreadable-1"));
        assert_eq!(
            std::fs::read_to_string(aside).unwrap(),
            unreadable,
            "case {number}"
        );
        assert_eq!(
            hub.raise(&owner, finished("1")).await,
            Raised::Sent { phones: 1 }
        );
    }
}

#[tokio::test]
async fn the_record_keeps_the_newest_episodes() {
    let hub = Hub::new();
    hub.phone("aa");
    let ids: Vec<String> = (0..MAX_SENT + 88)
        .map(|turn| finished(&turn.to_string()).event_id)
        .collect();
    let record = serde_json::json!({ "alerts_version": 1, "sent": ids });
    hub.write_record(&record.to_string());
    let owner = hub.owner();
    assert_eq!(
        hub.raise(&owner, finished(&(MAX_SENT + 87).to_string()))
            .await,
        Raised::AlreadySent
    );
    assert_eq!(
        hub.raise(&owner, finished("0")).await,
        Raised::Sent { phones: 1 }
    );
}

/// After the host lock goes nothing is written, so a late send of the old
/// host never undoes what the next one wrote.
#[tokio::test]
async fn nothing_is_written_once_the_lock_goes() {
    let hub = Hub::new();
    hub.phone("aa");
    let owner = hub.owner();
    hub.raise(&owner, finished("1")).await;
    let before = std::fs::read(hub.file()).unwrap();
    owner.close();
    assert_eq!(
        hub.raise(&owner, finished("2")).await,
        Raised::Sent { phones: 1 }
    );
    assert_eq!(std::fs::read(hub.file()).unwrap(), before);

    let next = hub.owner();
    assert_eq!(
        hub.raise(&next, finished("2")).await,
        Raised::Sent { phones: 1 }
    );
}

#[tokio::test]
async fn a_new_home_begins_with_nothing_sent() {
    let hub = Hub::new();
    hub.phone("aa");
    let owner = hub.owner();
    hub.raise(&owner, finished("1")).await;
    owner.home_is_new();
    assert_eq!(
        hub.raise(&owner, finished("1")).await,
        Raised::Sent { phones: 1 }
    );
}

/// The watch's alert is held by the person's rules, and a held episode is
/// heard: unmuting does not announce it later.
#[tokio::test]
async fn the_watch_is_held_by_the_rules_and_the_screen_is_not() {
    let hub = Hub::new();
    hub.phone("aa");
    let owner = hub.owner();
    let muted = AgentFacts {
        muted: true,
        ..AgentFacts::default()
    };
    assert_eq!(
        hub.raise_as(&owner, finished("1"), Producer::Watch, muted)
            .await,
        Raised::Held(Held::Muted)
    );
    assert_eq!(
        hub.raise_as(
            &owner,
            finished("1"),
            Producer::Watch,
            AgentFacts::default()
        )
        .await,
        Raised::AlreadySent
    );
    assert_eq!(
        hub.raise_as(&owner, finished("2"), Producer::Screen, muted)
            .await,
        Raised::Sent { phones: 1 },
        "the screen applied the rules itself"
    );
}

#[tokio::test]
async fn an_episode_no_phone_takes_is_not_sent_later() {
    let hub = Hub::new();
    let owner = hub.owner();
    assert_eq!(hub.raise(&owner, finished("1")).await, Raised::NoPhone);
    hub.phone("aa");
    assert_eq!(hub.raise(&owner, finished("1")).await, Raised::AlreadySent);
}

/// A finished turn is news while its push lives; a wait is tried for as long
/// as it is raised.
#[tokio::test]
async fn a_finished_turn_is_given_up_once_its_push_expires() {
    let hub = Hub::new();
    hub.phone("aa");
    hub.service.answer("aa", Err(Unreachable));
    let owner = hub.owner();
    hub.raise(&owner, finished("1")).await;
    hub.raise(&owner, approval("attention-1")).await;
    hub.service.take();

    hub.later(Duration::from_secs(6 * 60));
    assert_eq!(hub.raise(&owner, finished("1")).await, Raised::AlreadySent);
    assert!(matches!(
        hub.raise(&owner, approval("attention-1")).await,
        Raised::Failed(_)
    ));
    assert_eq!(hub.service.take(), [sent("aa", &approval("attention-1"))]);
}

/// With no push service nothing reaches a phone, and trying again changes
/// nothing (change 1).
#[tokio::test]
async fn no_push_service_is_final() {
    let hub = Hub::with_endpoint(None);
    hub.phone("aa");
    let owner = hub.owner();
    assert!(matches!(
        hub.raise(&owner, finished("1")).await,
        Raised::Failed(_)
    ));
    assert_eq!(hub.raise(&owner, finished("1")).await, Raised::AlreadySent);
    assert_eq!(hub.service.take(), []);
}
