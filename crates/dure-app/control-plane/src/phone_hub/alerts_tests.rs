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
    /// Only the events whose id starts with this are held at the gate.
    gated: Mutex<String>,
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
        // Asked after a 403 whether it still takes the phone: it does.
        if message["event"].is_null() {
            return Ok(Answer::from(200));
        }
        let event = message["event"]["eventId"].as_str().unwrap().to_string();
        let gate = self.gate.lock().unwrap().clone();
        if let Some((arrived, release)) = gate
            && event.starts_with(self.gated.lock().unwrap().as_str())
        {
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
            .cloned()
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
        Self::with_endpoint(Some("https://push.invalid/".into()))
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
            .set_push(&device.token, Some(subscription.clone()))
            .unwrap();
        self.registry
            .note_registration(&device.device_id, &subscription, true)
            .unwrap();
    }

    fn owner(&self) -> Arc<AlertOwner> {
        let clock = Arc::clone(&self.clock);
        let owner = AlertOwner::with_clock(
            self.home.path(),
            Box::new(move || clock.load(Ordering::SeqCst)),
        );
        owner.tend(Switch::On, true);
        owner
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
                &[],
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

/// The owner says who it told once the alert being sent has landed, and only
/// for the phones the push service took it for. Nothing of it is kept for the
/// next host, whose computers then send their own.
#[tokio::test(flavor = "multi_thread")]
async fn who_was_told_is_known_once_the_alert_landed() {
    let hub = Arc::new(Hub::new());
    hub.phone("aa");
    hub.phone("bb");
    let owner = hub.owner();
    let phones: Vec<String> = hub
        .registry
        .load()
        .unwrap()
        .into_iter()
        .map(|device| device.device_id)
        .collect();
    hub.service.answer("bb", Ok(Answer::from(503)));
    let event = finished("1").event_id;
    assert_eq!(owner.told(&event, &phones).await, Vec::<String>::new());
    let (arrives, arrived) = mpsc::channel();
    let (release, released) = mpsc::channel();
    *hub.service.gate.lock().unwrap() = Some((arrives, Arc::new(Mutex::new(released))));
    let sending = tokio::spawn({
        let (hub, owner) = (Arc::clone(&hub), Arc::clone(&owner));
        async move { hub.raise(&owner, finished("1")).await }
    });
    // Kept for the other phone's send, which says it arrived too.
    let _arrived = tokio::task::spawn_blocking(move || {
        arrived.recv_timeout(Duration::from_secs(5)).unwrap();
        arrived
    })
    .await
    .unwrap();
    let asking = tokio::spawn({
        let (owner, event, phones) = (Arc::clone(&owner), event.clone(), phones.clone());
        async move { owner.told(&event, &phones).await }
    });
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(!asking.is_finished(), "it is still being sent");
    // One for each phone.
    release.send(()).unwrap();
    release.send(()).unwrap();
    assert_eq!(asking.await.unwrap(), phones[..1]);
    sending.await.unwrap();
    assert_eq!(owner.told_by_now(&event, &phones), phones[..1]);
    assert_eq!(
        hub.owner().told(&event, &phones).await,
        Vec::<String>::new()
    );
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
    owner.close(true);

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

#[tokio::test]
async fn an_unsupported_failure_is_counted_once_and_stays_settled() {
    let hub = Hub::new();
    hub.phone("aa");
    hub.service
        .answer("aa", Ok(Answer::saying(422, "unsupported_kind")));
    let owner = hub.owner();
    let failed = alert("hmux:s:7:attention:f-1", Occasion::Failure);
    let _ = backend_log::take_recorded();
    assert!(matches!(
        hub.raise(&owner, failed.clone()).await,
        Raised::Failed(_)
    ));
    assert_eq!(hub.service.take(), [sent("aa", &failed)]);
    hub.later(Duration::from_secs(120));
    assert_eq!(hub.raise(&owner, failed).await, Raised::AlreadySent);
    assert!(hub.service.take().is_empty());
    let recorded = backend_log::take_recorded();
    let dropped = recorded.iter().filter(|event| {
        event.name() == "phone_alert_not_sent"
            && event.field("why") == Some(&serde_json::json!("unsupported_kind"))
    });
    assert_eq!(dropped.count(), 1);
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
            retry_after: Some(Duration::from_secs(120)),
            ..Answer::from(429)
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
        let _ = crate::backend_log::take_recorded();
        let owner = hub.owner();
        let told: Vec<_> = crate::backend_log::take_recorded()
            .iter()
            .map(|event| {
                let field = |name| event.field(name).cloned().unwrap_or_default();
                (event.name(), field("file"), field("step"))
            })
            .collect();
        assert_eq!(
            told,
            [("own_file_failed", "phone_alerts".into(), "read".into())],
            "case {number}"
        );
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
    owner.close(true);
    let before = std::fs::read(hub.file()).unwrap();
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
async fn a_phone_that_comes_after_the_last_one_begins_with_nothing_sent() {
    let hub = Hub::new();
    hub.phone("aa");
    let owner = hub.owner();
    hub.raise(&owner, finished("1")).await;
    owner.tend(Switch::Off, true);
    owner.tend(Switch::On, true);
    assert_eq!(
        hub.raise(&owner, finished("1")).await,
        Raised::Sent { phones: 1 }
    );
}

/// The watch's alert is held by the person's rules, and is not recorded as
/// sent: the screen, which applied the rules itself, may still send that
/// episode. That the watch does not raise it again is its ledger's.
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
    assert!(!owner.was_sent(&finished("1").event_id));
    assert_eq!(
        hub.raise_as(&owner, finished("1"), Producer::Screen, muted)
            .await,
        Raised::Sent { phones: 1 },
        "the screen applied the rules itself"
    );
}

/// The person's rules the screen told are written at once, so the next host
/// in this home follows them, also after a crash. Until a screen tells
/// them, they are off.
#[tokio::test]
async fn the_persons_rules_are_the_next_hosts() {
    let hub = Hub::new();
    hub.phone("aa");
    let owner = hub.owner();
    assert_eq!(
        hub.notice_by_held_rules(&owner, notice("1")).await,
        Raised::Held(Held::MessagesOff)
    );
    owner.follow_rules(MESSAGES_ON);

    // The host stops without closing the record.
    let next = hub.owner();
    assert_eq!(
        hub.notice_by_held_rules(&next, notice("1")).await,
        Raised::Sent { phones: 1 }
    );
}

/// A record a build before the rules wrote is read, with the rules off.
#[tokio::test]
async fn a_record_from_before_the_rules_reads_them_as_off() {
    let hub = Hub::new();
    hub.phone("aa");
    hub.write_record(&format!(
        r#"{{"alerts_version":1,"seeded":true,"sent":["{}"]}}"#,
        finished("0").event_id
    ));
    let owner = hub.owner();
    assert_eq!(
        hub.raise(&owner, finished("0")).await,
        Raised::AlreadySent,
        "the record was read"
    );
    assert_eq!(
        hub.notice_by_held_rules(&owner, notice("1")).await,
        Raised::Held(Held::MessagesOff)
    );
}

/// A record an older build wrote with the rule for the finished turns of
/// managed agents is read, its other rules kept (#3124).
#[tokio::test]
async fn a_record_with_the_retired_rule_keeps_the_others() {
    let hub = Hub::new();
    hub.phone("aa");
    hub.write_record(
        r#"{"alerts_version":1,"seeded":true,"rules":{"managed_agent_done":true,"agent_messages":true}}"#,
    );
    let owner = hub.owner();
    assert_eq!(owner.rules(), MESSAGES_ON);
    assert_eq!(
        hub.notice_by_held_rules(&owner, notice("1")).await,
        Raised::Sent { phones: 1 }
    );
}

/// The person's rules outlive their last phone while the screen that told them
/// is there: the record goes, and the next phone's holds them, though the screen
/// that tells them again changes nothing.
#[tokio::test]
async fn the_persons_rules_outlive_their_last_phone() {
    let hub = Hub::new();
    hub.phone("aa");
    let owner = hub.owner();
    owner.follow_rules(MESSAGES_ON);
    owner.tend(Switch::Off, true);
    assert!(!hub.file().exists());
    owner.tend(Switch::On, true);
    owner.follow_rules(MESSAGES_ON);
    owner.close(true);

    let next = hub.owner();
    assert_eq!(
        hub.notice_by_held_rules(&next, notice("1")).await,
        Raised::Sent { phones: 1 }
    );
}

/// Rules the record could not be written with are written with what the
/// watch heard next, so a host that stops without closing leaves them.
#[tokio::test]
async fn rules_that_could_not_be_written_are_written_with_what_the_watch_heard() {
    let hub = Hub::new();
    hub.phone("aa");
    let owner = hub.owner();
    std::fs::create_dir_all(hub.file().join("in-the-way")).unwrap();
    owner.follow_rules(MESSAGES_ON);
    std::fs::remove_dir_all(hub.file()).unwrap();
    owner.keep_heard().await;

    // The host stops without closing the record.
    let next = hub.owner();
    assert_eq!(
        hub.notice_by_held_rules(&next, notice("1")).await,
        Raised::Sent { phones: 1 }
    );
}

/// Rules the record could not be written with hold here all the same, as
/// any change of the record does.
#[tokio::test]
async fn rules_that_could_not_be_written_hold_here() {
    let hub = Hub::new();
    hub.phone("aa");
    let owner = hub.owner();
    std::fs::create_dir_all(hub.file().join("in-the-way")).unwrap();
    owner.follow_rules(MESSAGES_ON);
    assert!(hub.file().is_dir());
    assert_eq!(
        hub.notice_by_held_rules(&owner, notice("1")).await,
        Raised::Sent { phones: 1 }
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

/// A phone the push service has not taken is sent nothing, and the others are
/// sent theirs once. It is told what is still open once it is taken.
#[tokio::test]
async fn a_phone_the_service_has_not_taken_is_told_once_it_is() {
    let hub = Hub::new();
    hub.phone("aa");
    hub.phone("bb");
    let phone = hub.registry.load().unwrap().remove(1);
    let subscription = phone.push.clone().unwrap();
    let taken = |taken: bool| {
        hub.registry
            .note_registration(&phone.device_id, &subscription, taken)
            .unwrap();
    };
    let owner = hub.owner();
    taken(false);
    let wait = approval("attention-1");
    assert!(matches!(
        hub.raise(&owner, wait.clone()).await,
        Raised::Failed(_)
    ));
    assert_eq!(hub.service.take(), [sent("aa", &wait)]);
    hub.later(Duration::from_secs(5));
    assert!(matches!(
        hub.raise(&owner, wait.clone()).await,
        Raised::Failed(_)
    ));
    assert_eq!(hub.service.take(), []);
    taken(true);
    hub.later(Duration::from_secs(10));
    assert_eq!(
        hub.raise(&owner, wait.clone()).await,
        Raised::Sent { phones: 1 }
    );
    assert_eq!(hub.service.take(), [sent("bb", &wait)]);
    assert_eq!(hub.raise(&owner, wait).await, Raised::AlreadySent);
}

/// A finished turn no phone could be sent is no news once it is old.
#[tokio::test]
async fn a_phone_taken_late_is_not_told_an_old_turn() {
    let hub = Hub::new();
    hub.phone("aa");
    let phone = hub.registry.load().unwrap().remove(0);
    let subscription = phone.push.clone().unwrap();
    let taken = |taken: bool| {
        hub.registry
            .note_registration(&phone.device_id, &subscription, taken)
            .unwrap();
    };
    let owner = hub.owner();
    taken(false);
    assert!(matches!(
        hub.raise(&owner, finished("1")).await,
        Raised::Failed(_)
    ));
    hub.later(Duration::from_secs(5 * 60));
    taken(true);
    assert_eq!(hub.raise(&owner, finished("1")).await, Raised::AlreadySent);
    assert_eq!(hub.service.take(), []);
}

fn heard(epoch: &str, turns: u64, waits: &[&str]) -> Heard {
    Heard {
        epoch: epoch.to_string(),
        turns,
        waits: waits.iter().map(|wait| (*wait).to_string()).collect(),
    }
}

fn keys(keys: &[&str]) -> BTreeSet<String> {
    keys.iter().map(|key| (*key).to_string()).collect()
}

/// The agent bound to the session `key`, in these tests.
fn agent(key: &str) -> AgentIdV1 {
    AgentIdV1::new(format!("agent-{key}")).unwrap()
}

/// A pass that listed the agents bound to the sessions `bound` and read
/// those of `read`.
fn pass(bound: BTreeSet<String>) -> WatchPass {
    WatchPass {
        agents: bound.iter().map(|key| agent(key)).collect(),
        bound,
        binding_unread: false,
    }
}

/// What the watch heard is kept for the newest agents by their last change,
/// each with its newest waits, also by the next host (change 5).
#[tokio::test]
async fn the_record_keeps_what_was_heard_of_the_newest_agents() {
    let hub = Hub::new();
    let owner = hub.owner();
    owner.watch_starts();
    let every: Vec<String> = (0..MAX_AGENTS + 2)
        .map(|number| format!("session-{number:03}"))
        .collect();
    for key in &every {
        hub.later(Duration::from_millis(1));
        owner.hear(Runtime::Terminal, key, &agent(key), heard("e1", 1, &[]));
    }
    // Hearing the same again is no change; a new turn is.
    hub.later(Duration::from_millis(1));
    owner.hear(
        Runtime::Terminal,
        "session-001",
        &agent("session-001"),
        heard("e1", 1, &[]),
    );
    owner.hear(
        Runtime::Terminal,
        "session-000",
        &agent("session-000"),
        heard("e1", 2, &[]),
    );
    let listed = every.iter().cloned().collect();
    owner.end_pass(true, pass(listed)).await;
    owner.close(true);

    let next = hub.owner();
    assert_eq!(
        next.heard(Runtime::Terminal, "session-000"),
        Some(heard("e1", 2, &[]))
    );
    for dropped in ["session-001", "session-002"] {
        assert_eq!(next.heard(Runtime::Terminal, dropped), None, "{dropped}");
    }
    assert_eq!(
        next.heard(Runtime::Terminal, "session-003"),
        Some(heard("e1", 1, &[]))
    );
    let waits: Vec<String> = (0..HEARD_WAITS + 2)
        .map(|wait| format!("attention-{wait}"))
        .collect();
    let record = serde_json::json!({
        "alerts_version": 1,
        "agents": { "session-a": { "epoch": "e1", "turns": 0, "waits": waits } },
    });
    let later = Hub::new();
    later.write_record(&record.to_string());
    let newest: Vec<&str> = waits[2..].iter().map(String::as_str).collect();
    assert_eq!(
        later.owner().heard(Runtime::Terminal, "session-a"),
        Some(heard("e1", 0, &newest))
    );
}

/// A complete pass forgets the agents it did not list: their session is no
/// longer the binding of an open agent. A pass cut short forgets nothing
/// (change 5).
#[tokio::test]
async fn a_complete_pass_forgets_the_sessions_it_did_not_list() {
    let hub = Hub::new();
    let owner = hub.owner();
    owner.watch_starts();
    owner.hear(
        Runtime::Terminal,
        "session-a",
        &agent("session-a"),
        heard("e1", 1, &[]),
    );
    owner.hear(
        Runtime::Terminal,
        "session-b",
        &agent("session-b"),
        heard("e1", 1, &[]),
    );
    owner.end_pass(false, pass(keys(&["session-a"]))).await;
    assert!(owner.heard(Runtime::Terminal, "session-b").is_some());
    owner.end_pass(true, pass(keys(&["session-a"]))).await;
    assert!(owner.heard(Runtime::Terminal, "session-a").is_some());
    assert_eq!(owner.heard(Runtime::Terminal, "session-b"), None);
}

/// A pass that could not read some agent's binding does not know which
/// sessions are bound now: it forgets nothing, and an agent it could not read
/// is still owed its first look (change 5).
#[tokio::test]
async fn a_binding_that_cannot_be_read_keeps_what_was_heard_and_the_first_look() {
    let hub = Hub::new();
    let owner = hub.owner();
    owner.watch_starts();
    for key in ["session-a", "session-b"] {
        owner.hear(Runtime::Terminal, key, &agent(key), heard("e1", 1, &[]));
    }
    let mut unread = pass(keys(&["session-a"]));
    unread
        .agents
        .extend([agent("session-b"), agent("session-c")]);
    unread.binding_unread = true;
    owner.end_pass(true, unread).await;
    assert!(owner.heard(Runtime::Terminal, "session-b").is_some());
    assert_eq!(
        owner.first_look(Runtime::Terminal, &agent("session-c")),
        FirstLook::Seed
    );
    assert_eq!(
        owner.first_look(Runtime::Terminal, &agent("session-d")),
        FirstLook::Record
    );
    owner.end_pass(true, pass(keys(&["session-a"]))).await;
    assert_eq!(owner.heard(Runtime::Terminal, "session-b"), None);
}

/// A build before the watch reads the record this one writes: what the watch
/// adds has a default, under the same version.
#[tokio::test]
async fn a_build_before_the_watch_reads_its_record() {
    #[derive(Deserialize)]
    struct Before {
        alerts_version: u32,
        #[serde(default)]
        sent: VecDeque<String>,
        #[serde(default)]
        pending: BTreeMap<String, serde_json::Value>,
    }
    let hub = Hub::new();
    hub.phone("aa");
    let owner = hub.owner();
    owner.watch_starts();
    hub.raise(&owner, finished("1")).await;
    owner.hear(
        Runtime::Terminal,
        "session-a",
        &agent("session-a"),
        heard("e1", 1, &["attention-1"]),
    );
    owner.end_pass(true, pass(keys(&["session-a"]))).await;
    owner.close(true);
    let written: serde_json::Value =
        serde_json::from_slice(&std::fs::read(hub.file()).unwrap()).unwrap();
    assert!(written["agents"]["session-a"].is_object());
    assert!(written["closed_at_ms"].is_u64());
    let before: Before = serde_json::from_value(written).unwrap();
    assert_eq!(before.alerts_version, VERSION);
    assert_eq!(before.sent, [finished("1").event_id]);
    assert!(before.pending.is_empty());
}

/// How the watch first looks at an agent follows how current the record is
/// (design 7.2, change 5).
#[tokio::test]
async fn the_first_look_follows_how_current_the_record_is() {
    let hub = Hub::new();
    // No record: what is pending was told before. An agent that pass listed
    // and did not hear is still owed that look; one listed later is new.
    let first = hub.owner();
    first.watch_starts();
    assert_eq!(
        first.first_look(Runtime::Terminal, &agent("session-a")),
        FirstLook::Seed
    );
    first.hear(
        Runtime::Terminal,
        "session-a",
        &agent("session-a"),
        heard("e1", 1, &[]),
    );
    assert_eq!(
        first.first_look(Runtime::Terminal, &agent("session-a")),
        FirstLook::Record
    );
    first
        .end_pass(true, pass(keys(&["session-a", "session-b"])))
        .await;
    assert_eq!(
        first.first_look(Runtime::Terminal, &agent("session-b")),
        FirstLook::Seed
    );
    assert_eq!(
        first.first_look(Runtime::Terminal, &agent("session-c")),
        FirstLook::Record
    );
    // b closed before its Host answered: no agent is owed its first look.
    first.end_pass(true, pass(keys(&["session-a"]))).await;
    first.close(true);

    // Closed just now, with the watch's last complete pass: a handover.
    let next = hub.owner();
    next.watch_starts();
    assert_eq!(
        next.first_look(Runtime::Terminal, &agent("session-c")),
        FirstLook::Record
    );
    // It writes, and stops without closing.
    next.hear(
        Runtime::Terminal,
        "session-a",
        &agent("session-a"),
        heard("e1", 2, &[]),
    );
    next.end_pass(true, pass(keys(&["session-a"]))).await;
    drop(next);
    let after_crash = hub.owner();
    after_crash.watch_starts();
    assert_eq!(
        after_crash.first_look(Runtime::Terminal, &agent("session-c")),
        FirstLook::WaitsOnly
    );

    // A clean close more than a minute before the watch starts.
    let clean = hub.owner();
    clean.watch_starts();
    clean.hear(
        Runtime::Terminal,
        "session-a",
        &agent("session-a"),
        heard("e1", 2, &[]),
    );
    clean.end_pass(true, pass(keys(&["session-a"]))).await;
    clean.close(true);
    hub.later(Duration::from_secs(61));
    let late = hub.owner();
    late.watch_starts();
    assert_eq!(
        late.first_look(Runtime::Terminal, &agent("session-c")),
        FirstLook::WaitsOnly
    );

    // A record that cannot be read is not no record.
    let unreadable = Hub::new();
    unreadable.write_record("{ not json");
    let owner = unreadable.owner();
    owner.watch_starts();
    assert_eq!(
        owner.first_look(Runtime::Terminal, &agent("session-a")),
        FirstLook::WaitsOnly
    );
    // A phone that comes after the last one went has none.
    owner.tend(Switch::Off, true);
    owner.tend(Switch::On, true);
    assert_eq!(
        owner.first_look(Runtime::Terminal, &agent("session-a")),
        FirstLook::Seed
    );
}

/// The chat agents' first look follows the record's own word on them. Where a
/// build before them left a current record, the terminal agents are compared
/// with it while the chat agents are seeded, and a host that went through
/// only one of the two hands over that one alone.
#[tokio::test]
async fn the_chats_first_look_is_their_own() {
    let hub = Hub::new();
    let chats = |agents: &[&str]| ListedChats {
        agents: agents.iter().map(|name| agent(name)).collect(),
        complete: true,
    };
    let looks = |owner: &AlertOwner| {
        owner.watch_starts();
        [Runtime::Terminal, Runtime::Chat].map(|on| owner.first_look(on, &agent("new")))
    };
    let terminals = |owner: Arc<AlertOwner>| async move {
        owner.end_pass(true, pass(keys(&[]))).await;
        owner.close(true);
    };
    let first = hub.owner();
    assert_eq!(looks(&first), [FirstLook::Seed, FirstLook::Seed]);
    terminals(first).await;
    // It never went through the chat agents, as the build before them.
    let next = hub.owner();
    assert_eq!(looks(&next), [FirstLook::Record, FirstLook::Seed]);
    next.hear(
        Runtime::Chat,
        "agent-c",
        &agent("c"),
        heard("e1", 1, &["w-1"]),
    );
    next.end_chats(chats(&["c"])).await;
    assert_eq!(
        next.first_look(Runtime::Chat, &agent("new")),
        FirstLook::Record
    );
    terminals(next).await;
    // Both are current: a handover of both, with what was heard.
    let handed = hub.owner();
    assert_eq!(looks(&handed), [FirstLook::Record, FirstLook::Record]);
    assert_eq!(
        handed.heard(Runtime::Chat, "agent-c"),
        Some(heard("e1", 1, &["w-1"]))
    );
    assert_eq!(handed.heard(Runtime::Terminal, "agent-c"), None);
    handed.chat_left(&agent("c"));
    assert_eq!(handed.heard(Runtime::Chat, "agent-c"), None);
    terminals(handed).await;
    hub.later(Duration::from_secs(61));
    let late = hub.owner();
    assert_eq!(looks(&late), [FirstLook::WaitsOnly, FirstLook::WaitsOnly]);
    late.tend(Switch::Off, true);
    late.tend(Switch::On, true);
    assert_eq!(
        late.first_look(Runtime::Chat, &agent("new")),
        FirstLook::Seed
    );

    let unreadable = Hub::new();
    unreadable.write_record("{ not json");
    assert_eq!(
        looks(&unreadable.owner()),
        [FirstLook::WaitsOnly, FirstLook::WaitsOnly]
    );
}

/// An agent still owed its first look keeps it when the watch starts again
/// here, however current the record is then. A host that closes while one is
/// owed does not hand the next a current record.
#[tokio::test]
async fn an_agent_owed_its_first_look_keeps_it_when_the_watch_starts_again() {
    let hub = Hub::new();
    let owner = hub.owner();
    owner.watch_starts();
    owner.hear(
        Runtime::Terminal,
        "session-a",
        &agent("session-a"),
        heard("e1", 1, &[]),
    );
    owner
        .end_pass(true, pass(keys(&["session-a", "session-b", "session-c"])))
        .await;
    owner.watch_stops();
    owner.watch_starts();
    assert_eq!(
        owner.first_look(Runtime::Terminal, &agent("session-b")),
        FirstLook::Seed
    );
    assert_eq!(
        owner.first_look(Runtime::Terminal, &agent("session-d")),
        FirstLook::Record
    );
    owner.hear(
        Runtime::Terminal,
        "session-b",
        &agent("session-b"),
        heard("e1", 4, &[]),
    );
    owner.close(true);

    let next = hub.owner();
    next.watch_starts();
    assert_eq!(
        next.first_look(Runtime::Terminal, &agent("session-c")),
        FirstLook::WaitsOnly
    );
    next.close(true);

    // Owed as the record was then, it stays so when the watch starts again
    // with a record current now.
    let after = hub.owner();
    after.watch_starts();
    after.end_pass(true, pass(keys(&["session-c"]))).await;
    after.watch_stops();
    after.watch_starts();
    assert_eq!(
        after.first_look(Runtime::Terminal, &agent("session-c")),
        FirstLook::WaitsOnly
    );
    assert_eq!(
        after.first_look(Runtime::Terminal, &agent("session-d")),
        FirstLook::Record
    );
}

/// The watch seeds a record it never ended a complete pass on, as one a
/// build before it wrote. A record nobody could read is compared, by this
/// host and by the next, even when this one writes nothing else (change 5).
#[tokio::test]
async fn only_a_record_the_watch_never_compared_with_is_seeded() {
    let hub = Hub::new();
    hub.write_record(r#"{ "alerts_version": 1, "sent": ["hmux:s:e1:turn:1"] }"#);
    let owner = hub.owner();
    owner.watch_starts();
    assert_eq!(
        owner.first_look(Runtime::Terminal, &agent("session-a")),
        FirstLook::Seed
    );
    owner.hear(
        Runtime::Terminal,
        "session-a",
        &agent("session-a"),
        heard("e1", 1, &[]),
    );
    owner.end_pass(true, pass(keys(&["session-a"]))).await;
    owner.close(true);
    let next = hub.owner();
    next.watch_starts();
    assert_eq!(
        next.first_look(Runtime::Terminal, &agent("session-b")),
        FirstLook::Record
    );

    let unreadable = Hub::new();
    unreadable.write_record("{ not json");
    unreadable.owner().close(true);
    let next = unreadable.owner();
    next.watch_starts();
    assert_eq!(
        next.first_look(Runtime::Terminal, &agent("session-a")),
        FirstLook::WaitsOnly
    );
}

/// The owner sends the screen's alert as it comes, whether the watch runs or
/// not: the hub holds one for the watch before it asks. What the screen sent
/// first the watch does not send again, and once the lock went the watch
/// raises nothing more.
#[tokio::test]
async fn the_owner_sends_the_screens_alert_as_it_comes() {
    let hub = Hub::new();
    hub.phone("aa");
    let owner = hub.owner();
    owner.watch_starts();
    owner.end_pass(true, pass(keys(&["managed_1"]))).await;
    assert!(owner.watch_runs());
    assert_eq!(
        hub.raise(&owner, finished("1")).await,
        Raised::Sent { phones: 1 }
    );
    assert_eq!(hub.service.take(), [sent("aa", &finished("1"))]);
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
    owner.watch_stops();
    assert!(!owner.watch_runs());

    owner.close(true);
    assert_eq!(
        hub.raise_as(
            &owner,
            finished("5"),
            Producer::Watch,
            AgentFacts::default()
        )
        .await,
        Raised::NotHosted
    );
}

fn notice(id: &str) -> Alert {
    alert(
        &format!("notify:n.{id}"),
        Occasion::Notice(Some(PushId::try_from(format!("n.{id}")).unwrap())),
    )
}

/// The person's rules with messages from agents on, as the desktop's switch
/// is by default.
const MESSAGES_ON: AlertRules = AlertRules {
    agent_messages: true,
};

impl Hub {
    /// Raise a notice, with messages from agents on.
    async fn notify(&self, owner: &Arc<AlertOwner>, alert: Alert) -> Raised {
        owner.follow_rules(MESSAGES_ON);
        owner
            .raise_notice(
                Arc::clone(&self.registry),
                Arc::clone(&self.push),
                alert,
                AgentFacts::default(),
                &[],
            )
            .await
    }

    /// Raise a notice by the rules the owner holds now.
    async fn notice_by_held_rules(&self, owner: &Arc<AlertOwner>, alert: Alert) -> Raised {
        owner
            .raise_notice(
                Arc::clone(&self.registry),
                Arc::clone(&self.push),
                alert,
                AgentFacts::default(),
                &[],
            )
            .await
    }

    fn record_bytes(&self) -> Option<Vec<u8>> {
        std::fs::read(self.file()).ok()
    }
}

/// A notice goes to each phone that takes messages once, and the owner
/// sends it only through its own budget (#1246 S3 PR 7, design 6).
#[tokio::test]
async fn a_notice_is_sent_once_and_only_as_a_notice() {
    let hub = Hub::new();
    hub.phone("aa");
    hub.phone("bb");
    let owner = hub.owner();
    assert_eq!(
        hub.notify(&owner, notice("1")).await,
        Raised::Sent { phones: 2 }
    );
    assert_eq!(
        hub.service.take(),
        [sent("aa", &notice("1")), sent("bb", &notice("1"))]
    );
    assert_eq!(hub.notify(&owner, notice("1")).await, Raised::AlreadySent);
    // Neither the screen nor the watch can send one outside the budget, and
    // the budget's path sends nothing else.
    for from in [Producer::Screen, Producer::Watch] {
        assert!(matches!(
            hub.raise_as(&owner, notice("2"), from, AgentFacts::default())
                .await,
            Raised::Failed(_)
        ));
    }
    assert!(matches!(
        hub.notify(&owner, approval("attention-1")).await,
        Raised::Failed(_)
    ));
    assert_eq!(hub.service.take(), []);
}

#[tokio::test]
async fn a_muted_agents_notice_and_a_phone_for_approvals_only_take_none() {
    let hub = Hub::new();
    let device = hub.registry.register("phone".into()).unwrap();
    let approvals_only = PushSubscription {
        token: "aa".repeat(32).try_into().unwrap(),
        environment: ApnsEnvironment::Sandbox,
        preference: PushPreference::Approvals,
        language: PushLanguage::En,
    };
    hub.registry
        .set_push(&device.token, Some(approvals_only))
        .unwrap();
    let owner = hub.owner();
    assert_eq!(hub.notify(&owner, notice("1")).await, Raised::NoPhone);
    hub.phone("bb");
    let muted = AgentFacts {
        muted: true,
        ..AgentFacts::default()
    };
    let raised = owner
        .raise_notice(
            Arc::clone(&hub.registry),
            Arc::clone(&hub.push),
            notice("2"),
            muted,
            &[],
        )
        .await;
    assert_eq!(raised, Raised::Held(Held::Muted));
    assert_eq!(hub.service.take(), []);
}

/// Only the phone that failed is tried again, at the owner's backoff, and
/// for five minutes at most: tries at 0, 5, 15, 35, 75 and 155 s.
#[tokio::test(start_paused = true)]
async fn a_notice_is_tried_again_only_for_the_phone_that_failed_for_five_minutes() {
    let hub = Hub::new();
    hub.phone("aa");
    hub.phone("bb");
    hub.service.answer("bb", Err(Unreachable));
    let owner = hub.owner();
    let started = tokio::time::Instant::now();
    assert!(matches!(
        hub.notify(&owner, notice("1")).await,
        Raised::Failed(_)
    ));
    assert_eq!(started.elapsed(), Duration::from_secs(155));
    let sent = hub.service.take();
    assert_eq!(sent.iter().filter(|(to, _)| to == "aa").count(), 1);
    assert_eq!(sent.iter().filter(|(to, _)| to == "bb").count(), 6);
    assert_eq!(hub.notify(&owner, notice("1")).await, Raised::AlreadySent);
}

#[tokio::test(start_paused = true)]
async fn a_notice_is_tried_again_when_the_service_asks_and_a_refusal_is_final() {
    let hub = Hub::new();
    hub.phone("aa");
    hub.phone("bb");
    hub.service.answer(
        "aa",
        Ok(Answer {
            retry_after: Some(Duration::from_secs(120)),
            ..Answer::from(429)
        }),
    );
    hub.service.answer("bb", Ok(Answer::from(422)));
    let owner = hub.owner();
    let started = tokio::time::Instant::now();
    assert!(matches!(
        hub.notify(&owner, notice("1")).await,
        Raised::Failed(_)
    ));
    // At 0, 120 and 240 s; 360 s is past the five minutes.
    assert_eq!(started.elapsed(), Duration::from_secs(240));
    let sent = hub.service.take();
    assert_eq!(sent.iter().filter(|(to, _)| to == "aa").count(), 3);
    assert_eq!(sent.iter().filter(|(to, _)| to == "bb").count(), 1);

    // Taken on a later try, the notice still names the phone that refused.
    hub.service.answer(
        "aa",
        Ok(Answer {
            retry_after: Some(Duration::from_secs(1)),
            ..Answer::from(429)
        }),
    );
    let owner_for_later = Arc::clone(&owner);
    let (registry, push) = (Arc::clone(&hub.registry), Arc::clone(&hub.push));
    let later = tokio::spawn(async move {
        owner_for_later
            .raise_notice(registry, push, notice("2"), AgentFacts::default(), &[])
            .await
    });
    while hub.service.sent.lock().unwrap().len() < 2 {
        tokio::task::yield_now().await;
    }
    hub.service.answer("aa", Ok(Answer::from(202)));
    assert!(matches!(later.await.unwrap(), Raised::Failed(why) if why.contains("422")));
}

/// Nothing of a notice is recorded: sent, tried again, held or sent twice,
/// the record stays byte for byte as it was, and a home without one gets
/// none.
#[tokio::test(start_paused = true)]
async fn notices_leave_the_record_as_it_was() {
    let empty = Hub::new();
    empty.phone("aa");
    let owner = empty.owner();
    owner.follow_rules(MESSAGES_ON);
    let rules_only = empty.record_bytes().expect("the rules are written");
    assert_eq!(
        empty.notify(&owner, notice("1")).await,
        Raised::Sent { phones: 1 }
    );
    assert_eq!(empty.record_bytes(), Some(rules_only));

    let hub = Hub::new();
    hub.phone("aa");
    hub.phone("bb");
    hub.service.answer("bb", Err(Unreachable));
    let owner = hub.owner();
    owner.follow_rules(MESSAGES_ON);
    assert!(matches!(
        hub.raise(&owner, approval("attention-1")).await,
        Raised::Failed(_)
    ));
    let before = hub.record_bytes().expect("the approval is pending");
    hub.service.take();

    assert!(matches!(
        hub.notify(&owner, notice("1")).await,
        Raised::Failed(_)
    ));
    let muted = AgentFacts {
        muted: true,
        ..AgentFacts::default()
    };
    let held = owner
        .raise_notice(
            Arc::clone(&hub.registry),
            Arc::clone(&hub.push),
            notice("2"),
            muted,
            &[],
        )
        .await;
    assert_eq!(held, Raised::Held(Held::Muted));
    assert_eq!(hub.notify(&owner, notice("1")).await, Raised::AlreadySent);
    assert_eq!(hub.record_bytes(), Some(before));
}

/// A notice cannot push an approval out of `pending`: twenty notices that
/// fail beside 64 pending approvals, and every approval stays.
#[tokio::test(start_paused = true)]
async fn approvals_stay_pending_beside_notices_that_fail() {
    let hub = Arc::new(Hub::new());
    hub.phone("aa");
    hub.service.answer("aa", Err(Unreachable));
    let owner = hub.owner();
    for id in 0..64 {
        let raised = hub
            .raise(&owner, approval(&format!("attention-{id}")))
            .await;
        assert!(matches!(raised, Raised::Failed(_)));
    }
    let notices: Vec<_> = (0..20)
        .map(|id| {
            let (hub, owner) = (Arc::clone(&hub), Arc::clone(&owner));
            tokio::spawn(async move { hub.notify(&owner, notice(&id.to_string())).await })
        })
        .collect();
    let mut refused = 0;
    for raised in notices {
        match raised.await.unwrap() {
            Raised::Failed(why) if why.contains("Too many") => refused += 1,
            Raised::Failed(_) => {}
            other => panic!("{other:?}"),
        }
    }
    assert_eq!(refused, 20 - super::notices::MAX_WAITING);
    let pending: BTreeSet<String> = owner.state().record.pending.keys().cloned().collect();
    let approvals: BTreeSet<String> = (0..64)
        .map(|id| approval(&format!("attention-{id}")).event_id)
        .collect();
    assert_eq!(pending, approvals);
}

/// Notices stuck in a slow service leave the other send slots free: with
/// eight of them, as many as the hub's slots, an approval raised then goes at
/// once, and a third notice waits its turn.
#[tokio::test(flavor = "multi_thread")]
async fn notices_stuck_in_a_slow_service_do_not_hold_an_approval_back() {
    let hub = Arc::new(Hub::new());
    hub.phone("aa");
    let (arrived, sending) = mpsc::channel();
    let (release, released) = mpsc::channel();
    *hub.service.gated.lock().unwrap() = "notify:".into();
    *hub.service.gate.lock().unwrap() = Some((arrived, Arc::new(Mutex::new(released))));
    let owner = hub.owner();
    let notices: Vec<_> = (0..8)
        .map(|id| {
            let (hub, owner) = (Arc::clone(&hub), Arc::clone(&owner));
            tokio::spawn(async move { hub.notify(&owner, notice(&id.to_string())).await })
        })
        .collect();
    let sending = Arc::new(Mutex::new(sending));
    let arrival = |within: Duration| {
        let sending = Arc::clone(&sending);
        tokio::task::spawn_blocking(move || sending.lock().unwrap().recv_timeout(within))
    };
    for _ in 0..super::notices::SENDS_AT_ONCE {
        arrival(Duration::from_secs(5))
            .await
            .unwrap()
            .expect("a notice reached the service");
    }
    assert_eq!(
        hub.raise(&owner, approval("attention-1")).await,
        Raised::Sent { phones: 1 }
    );
    assert!(
        arrival(Duration::from_millis(300)).await.unwrap().is_err(),
        "the third notice waits for one of the two"
    );
    for _ in 0..8 {
        release.send(()).unwrap();
    }
    for raised in notices {
        assert_eq!(raised.await.unwrap(), Raised::Sent { phones: 1 });
    }
}

/// The desktop's "Messages from agents" off holds every agent's notice: a
/// sender's name is its own claim, so a mute by name cannot.
#[tokio::test]
async fn messages_from_agents_off_holds_every_notice() {
    let hub = Hub::new();
    hub.phone("aa");
    let owner = hub.owner();
    let raised = owner
        .raise_notice(
            Arc::clone(&hub.registry),
            Arc::clone(&hub.push),
            notice("1"),
            AgentFacts::default(),
            &[],
        )
        .await;
    assert_eq!(raised, Raised::Held(Held::MessagesOff));
    assert_eq!(hub.service.take(), []);
    assert_eq!(
        hub.notify(&owner, notice("1")).await,
        Raised::Sent { phones: 1 },
        "held is not dealt with: the same notice goes once the switch is on"
    );
}

/// A command's notice names no agent. This computer's own keeps no words, so
/// it goes to the phones that take messages as the push service's own
/// sentence, without a notice id (#1246 S3 PR 10). One relayed from a server
/// is kept, so its alert names the notice a phone reads it by, still without
/// an agent (#1297).
#[tokio::test]
async fn a_command_s_notice_names_no_agent_and_its_id_only_when_its_words_are_kept() {
    let hub = Hub::new();
    hub.phone("aa");
    let owner = hub.owner();
    let command = Alert {
        about: None,
        occasion: Occasion::Notice(None),
        ..notice("1")
    };
    assert_eq!(
        serde_json::to_value(command.push_event()).unwrap(),
        serde_json::json!({ "kind": "message", "eventId": "notify:n.1" })
    );
    assert_eq!(
        hub.notify(&owner, command.clone()).await,
        Raised::Sent { phones: 1 }
    );
    assert_eq!(hub.service.take(), [sent("aa", &command)]);
    let relayed = Alert {
        about: None,
        ..notice("3")
    };
    assert_eq!(
        serde_json::to_value(relayed.push_event()).unwrap(),
        serde_json::json!({ "kind": "message", "eventId": "notify:n.3", "notice": "n.3" })
    );
    assert_eq!(
        hub.notify(&owner, relayed.clone()).await,
        Raised::Sent { phones: 1 }
    );
    assert_eq!(hub.service.take(), [sent("aa", &relayed)]);
    // An agent's names both.
    let event = serde_json::to_value(notice("2").push_event()).unwrap();
    assert!(
        event.get("sessionId").is_some() && event["notice"] == "n.2",
        "{event}"
    );
}

/// A `Retry-After` of zero waits the backoff, and phones asked to wait
/// differently all wait the longest.
#[tokio::test(start_paused = true)]
async fn a_notice_waits_at_least_the_backoff_and_the_longest_wait_asked() {
    let hub = Hub::new();
    hub.phone("aa");
    hub.service.answer(
        "aa",
        Ok(Answer {
            retry_after: Some(Duration::ZERO),
            ..Answer::from(429)
        }),
    );
    let owner = hub.owner();
    let started = tokio::time::Instant::now();
    assert!(matches!(
        hub.notify(&owner, notice("1")).await,
        Raised::Failed(_)
    ));
    assert_eq!(started.elapsed(), Duration::from_secs(155));
    assert_eq!(hub.service.take().len(), 6);
    // Nor does one shorter than the backoff hurry it.
    hub.service.answer(
        "aa",
        Ok(Answer {
            retry_after: Some(Duration::from_secs(1)),
            ..Answer::from(429)
        }),
    );
    let started = tokio::time::Instant::now();
    assert!(matches!(
        hub.notify(&owner, notice("1b")).await,
        Raised::Failed(_)
    ));
    assert_eq!(started.elapsed(), Duration::from_secs(155));
    assert_eq!(hub.service.take().len(), 6);

    hub.phone("bb");
    hub.service.answer("aa", Err(Unreachable));
    hub.service.answer(
        "bb",
        Ok(Answer {
            retry_after: Some(Duration::from_secs(120)),
            ..Answer::from(429)
        }),
    );
    let started = tokio::time::Instant::now();
    assert!(matches!(
        hub.notify(&owner, notice("2")).await,
        Raised::Failed(_)
    ));
    assert_eq!(started.elapsed(), Duration::from_secs(240));
    let sent = hub.service.take();
    for to in ["aa", "bb"] {
        assert_eq!(
            sent.iter().filter(|(phone, _)| phone == to).count(),
            3,
            "{to}"
        );
    }
}

/// A notice stops trying once this backend no longer holds the host lock.
#[tokio::test(start_paused = true)]
async fn a_notice_stops_trying_once_the_owner_closes() {
    let hub = Arc::new(Hub::new());
    hub.phone("aa");
    hub.service.answer("aa", Err(Unreachable));
    let owner = hub.owner();
    let trying = tokio::spawn({
        let (hub, owner) = (Arc::clone(&hub), Arc::clone(&owner));
        async move { hub.notify(&owner, notice("1")).await }
    });
    while hub.service.sent.lock().unwrap().is_empty() {
        tokio::task::yield_now().await;
    }
    owner.close(true);
    assert_eq!(trying.await.unwrap(), Raised::NotHosted);
    assert_eq!(hub.service.take().len(), 1);
}

/// A phone whose subscription changes while its notice waits is sent it
/// under the new one.
#[tokio::test(start_paused = true)]
async fn a_notice_reaches_a_phone_under_its_new_subscription() {
    let hub = Arc::new(Hub::new());
    let device = hub.registry.register("phone".into()).unwrap();
    let subscription = |to: &str| PushSubscription {
        token: to.repeat(32).try_into().unwrap(),
        environment: ApnsEnvironment::Sandbox,
        preference: PushPreference::All,
        language: PushLanguage::En,
    };
    hub.registry
        .set_push(&device.token, Some(subscription("aa")))
        .unwrap();
    hub.registry
        .note_registration(&device.device_id, &subscription("aa"), true)
        .unwrap();
    hub.service.answer("aa", Err(Unreachable));
    let owner = hub.owner();
    let trying = tokio::spawn({
        let (hub, owner) = (Arc::clone(&hub), Arc::clone(&owner));
        async move { hub.notify(&owner, notice("1")).await }
    });
    while hub.service.sent.lock().unwrap().is_empty() {
        tokio::task::yield_now().await;
    }
    hub.registry
        .set_push(&device.token, Some(subscription("cc")))
        .unwrap();
    hub.registry
        .note_registration(&device.device_id, &subscription("cc"), true)
        .unwrap();
    assert_eq!(trying.await.unwrap(), Raised::Sent { phones: 1 });
    assert_eq!(
        hub.service.take(),
        [sent("aa", &notice("1")), sent("cc", &notice("1"))]
    );
}

/// Without a phone nothing of the alerts is on the disk, whatever is told or
/// heard meanwhile. The choices go from memory with whoever told them.
#[tokio::test]
async fn without_a_phone_nothing_is_recorded() {
    let hub = Hub::new();
    hub.phone("aa");
    hub.write_record("{ not json");
    let owner = hub.owner();
    let aside = hub.home.path().join(format!("{FILE}.unreadable-1"));
    assert!(aside.exists() && hub.file().exists());
    owner.tend(Switch::Off, true);
    assert!(!aside.exists() && !hub.file().exists());

    owner.follow_rules(MESSAGES_ON);
    hub.raise(&owner, finished("1")).await;
    assert!(!hub.file().exists());
    assert_eq!(owner.rules(), MESSAGES_ON);
    owner.tend(Switch::Off, false);
    assert_eq!(owner.rules(), MESSAGES_ON, "a screen may just have come");
    owner.screen_left();
    assert_eq!(owner.rules(), AlertRules::default());
    owner.close(true);
    assert!(!hub.file().exists());
}

/// A record that had to go and could not be deleted is not read when a phone
/// comes: it is deleted first.
#[tokio::test]
async fn a_record_that_had_to_go_is_not_read_again() {
    use std::os::unix::fs::PermissionsExt as _;
    let hub = Hub::new();
    hub.phone("aa");
    let owner = hub.owner();
    hub.raise(&owner, finished("1")).await;
    let mode = |mode| {
        std::fs::set_permissions(hub.home.path(), std::fs::Permissions::from_mode(mode)).unwrap();
    };
    let left = || std::fs::read_to_string(hub.file()).unwrap();
    mode(0o500);
    owner.tend(Switch::Off, true);
    assert_eq!(left(), "", "emptied, for a next host that does not know");
    owner.tend(Switch::On, true);
    mode(0o700);
    assert_eq!(
        hub.raise(&owner, finished("1")).await,
        Raised::Sent { phones: 1 },
        "it went by what had to go"
    );
    assert!(left().contains(&finished("1").event_id), "it records again");
}

/// A home that is a link to another is not this hub's to clear.
#[test]
fn a_linked_homes_record_is_left_alone() {
    let hub = Hub::new();
    std::fs::write(hub.file(), "{}").unwrap();
    let beside = tempfile::tempdir().unwrap();
    let link = beside.path().join("phone-hub");
    std::os::unix::fs::symlink(hub.home.path(), &link).unwrap();
    AlertOwner::new(&link).tend(Switch::Off, false);
    assert!(hub.file().exists());
}

/// One file that can't be deleted keeps none of the others.
#[tokio::test]
async fn everything_beside_the_record_goes_with_it() {
    let hub = Hub::new();
    hub.phone("aa");
    let owner = hub.owner();
    hub.raise(&owner, finished("1")).await;
    let beside = |name: &str| hub.home.path().join(name);
    std::fs::create_dir(beside(&format!("{FILE}.unreadable-1"))).unwrap();
    for name in [
        "alerts.json.unreadable-3",
        "alerts.tmp-1-2",
        "screen-layout.json",
    ] {
        std::fs::write(beside(name), "x").unwrap();
    }
    owner.tend(Switch::Off, true);
    assert!(!hub.file().exists());
    assert!(!beside("alerts.json.unreadable-3").exists());
    assert!(!beside("alerts.tmp-1-2").exists());
    assert!(beside("screen-layout.json").exists(), "another's");
    std::fs::remove_dir(beside(&format!("{FILE}.unreadable-1"))).unwrap();
}

/// A host that begins with no phone deletes the record without going by it.
#[tokio::test]
async fn a_host_without_a_phone_deletes_the_last_ones_record() {
    let hub = Hub::new();
    hub.phone("aa");
    let last = hub.owner();
    last.follow_rules(MESSAGES_ON);
    last.close(true);
    let next = AlertOwner::new(hub.home.path());
    next.tend(Switch::Off, false);
    assert!(!hub.file().exists());
    assert_eq!(next.rules(), AlertRules::default());
}
