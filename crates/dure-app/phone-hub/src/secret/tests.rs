//! The real listener, relay and device registry, with a local holder stand-in.
use super::*;
use crate::test_hub::{PhoneStream, TestHub};
use dure_hub_protocol::hello::HubRequest;
use dure_hub_protocol::secret::{Action, Header, Lifetime, Outgoing, Preview, Source, Submission};
use std::sync::{Arc, Mutex, mpsc};

const NOW: i64 = 1_000_000;
const WEEK: i64 = 7 * 24 * 60 * 60 * 1000;

#[derive(Default)]
struct State {
    last: Option<(String, Submission, String)>,
    held: bool,
    full: bool,
}

#[derive(Default)]
struct Holder {
    state: Mutex<State>,
    before_write: Mutex<Option<(mpsc::Sender<()>, mpsc::Receiver<()>)>>,
}

fn refused(reason: Refusal) -> Reply {
    Reply::Refused { reason }
}

impl LocalSecrets for Holder {
    fn request(&self, phone: &SecretPhone<'_>, request: Request) -> super::Outcome {
        if let Some((ready, wait)) = self.before_write.lock().unwrap().take() {
            ready.send(()).unwrap();
            wait.recv_timeout(Duration::from_secs(5)).unwrap();
        }
        phone.at_write(|origin| {
            let mut state = self.state.lock().unwrap();
            match request {
            Request::Inspect { conversation, agent_id, seq, until } if conversation == "direct" && agent_id == "local" => {
                let card = match seq {
                    None => Preview::Offer {},
                    Some(9) if state.held => Preview::Held {
                        label: "Example".into(),
                        source: Source::Phone { name: state.last.as_ref().unwrap().2.clone() }, deadline_ms:None, repeated:false,
                    },
                    Some(9) if state.last.is_none() => Preview::Asked {
                        label: "Example".into(), name: "EXAMPLE".into(),
                        command: "example --check".into(), folder: "/project".into(),
                    },
                    _ => return refused(Refusal::SettledCard),
                };
                Reply::Preview { agent: "Builder".into(), card, now_ms: NOW, until }
            }
            Request::TakeBack { conversation, seq: 9 } if conversation == "direct" && state.held => {
                state.held = false;
                Reply::TakenBack {}
            }
            Request::Give(give, value) if give.conversation == "direct" && give.agent_id == "local" => {
                drop(value);
                let accepted = Reply::Accepted { submission_id: give.submission_id.clone(), conversation: give.conversation.clone(), seq: 9 };
                if let Some((device, previous, _)) = &state.last {
                    if device == origin.device_id && previous == &give && state.held {
                        return accepted;
                    }
                    return refused(Refusal::SettledCard);
                }
                if state.full { return refused(Refusal::NoRoom); }
                if matches!(give.action, Action::Answer { seq } if seq != 9) {
                    return refused(Refusal::SettledCard);
                }
                if matches!(give.lifetime, Lifetime::Until { deadline_ms } if deadline_ms <= NOW || deadline_ms > NOW + WEEK) {
                    return refused(Refusal::UnsupportedLifetime);
                }
                state.last = Some((origin.device_id.into(), give, origin.name.into()));
                state.held = true;
                accepted
            }
            _ => refused(Refusal::TargetUnavailable),
            }
        })
    }
}

fn give() -> Submission {
    Submission {
        submission_id: "one".into(),
        conversation: "direct".into(),
        agent_id: "local".into(),
        action: Action::Answer { seq: 9 },
        lifetime: Lifetime::Once {},
    }
}

fn take() -> Header {
    Header::TakeBack {
        conversation: "direct".into(),
        seq: 9,
    }
}

fn start() -> (TestHub, Arc<Holder>) {
    let holder = Arc::new(Holder::default());
    (
        TestHub::start(|s| s.serving_local_secrets(holder.clone())),
        holder,
    )
}

fn ready(hub: &TestHub) -> PhoneStream {
    let mut stream = hub.ask(HubRequest::SecretV1);
    assert!(secret::read_reply(&mut stream).unwrap() == Reply::Ready {});
    stream
}

fn send(mut stream: PhoneStream, header: Header) -> Reply {
    let bytes = if matches!(header, Header::Give(_)) {
        vec![b'x'; 29]
    } else {
        vec![]
    };
    Outgoing::new(&header, &bytes)
        .unwrap()
        .send(&mut stream)
        .unwrap();
    let reply = secret::read_reply(&mut stream).unwrap();
    assert!(
        secret::read_reply(&mut stream).is_err(),
        "one request per connection"
    );
    reply
}

#[test]
fn a_missing_port_and_a_phone_denied_at_greeting_never_get_ready() {
    let old = TestHub::start(|s| s);
    assert!(
        secret::read_reply(&mut old.ask(HubRequest::SecretV1)).unwrap()
            == refused(Refusal::Unsupported)
    );
    let (hub, _) = start();
    hub.registry()
        .decide_answers(hub.phone_id(), false)
        .unwrap();
    assert!(
        secret::read_reply(&mut hub.ask(HubRequest::SecretV1)).unwrap()
            == refused(Refusal::PermissionRequired)
    );
}

#[test]
fn card_details_and_named_source_only_on_the_session_and_same_id_only_once() {
    let (hub, holder) = start();
    let call = |header| send(ready(&hub), header);
    let inspect = || Header::Inspect {
        conversation: "direct".into(),
        agent_id: "local".into(),
        seq: Some(9),
        until: true,
    };
    assert!(
        matches!(call(inspect()),Reply::Preview { agent, card: Preview::Asked { name, command, folder, .. }, .. }
        if agent == "Builder" && name == "EXAMPLE" && command == "example --check" && folder == "/project")
    );
    // The ordinary question alert still only identifies the episode. Its
    // text and the card's private fields require a paired session.
    let alert = crate::alerts::Alert {
        event_id: "ask:direct:9".into(),
        about: Some(crate::alerts::Subject {
            key: "local".to_string().try_into().unwrap(),
            provider: None,
        }),
        occasion: crate::alerts::Occasion::Question,
    };
    assert_eq!(
        serde_json::to_value(alert.push_event()).unwrap(),
        serde_json::json!({"kind":"input", "eventId":"ask:direct:9", "sessionId":"local"})
    );
    let accepted = call(Header::Give(give()));
    assert!(matches!(accepted, Reply::Accepted { seq: 9, .. }));
    assert!(call(Header::Give(give())) == accepted);
    assert!(
        matches!(call(inspect()), Reply::Preview { card: Preview::Held { source: Source::Phone { name }, .. }, .. } if name == "test phone")
    );
    let second = Submission {
        submission_id: "two".into(),
        ..give()
    };
    assert!(call(Header::Give(second)) == refused(Refusal::SettledCard));
    assert!(call(take()) == Reply::TakenBack {});
    assert!(call(Header::Give(give())) == refused(Refusal::SettledCard));
    assert!(!holder.state.lock().unwrap().held);
}

#[test]
fn backend_time_and_capacity_decide_send_first() {
    let (hub, holder) = start();
    let offer = send(
        ready(&hub),
        Header::Inspect {
            conversation: "direct".into(),
            agent_id: "local".into(),
            seq: None,
            until: true,
        },
    );
    assert!(
        matches!(offer, Reply::Preview { agent, card: Preview::Offer {}, .. } if agent == "Builder")
    );
    let call = |deadline_ms| {
        send(
            ready(&hub),
            Header::Give(Submission {
                action: Action::SendFirst {
                    label: "Example".into(),
                },
                lifetime: Lifetime::Until { deadline_ms },
                ..give()
            }),
        )
    };
    for deadline in [NOW - 1, NOW, NOW + WEEK + 1] {
        assert!(call(deadline) == refused(Refusal::UnsupportedLifetime));
    }
    holder.state.lock().unwrap().full = true;
    assert!(call(NOW + WEEK) == refused(Refusal::NoRoom));
    holder.state.lock().unwrap().full = false;
    assert!(matches!(call(NOW + WEEK), Reply::Accepted { .. }));
}

#[test]
fn both_writes_recheck_pairing_and_consent_before_the_holder_lock() {
    for revoke in [false, true] {
        for taking in [false, true] {
            let (hub, holder) = start();
            let header = if taking {
                assert!(matches!(
                    send(ready(&hub), Header::Give(give())),
                    Reply::Accepted { .. }
                ));
                take()
            } else {
                Header::Give(give())
            };
            let (arrived, wait) = mpsc::channel();
            let (resume, blocked) = mpsc::channel();
            *holder.before_write.lock().unwrap() = Some((arrived, blocked));
            let stream = ready(&hub);
            let result = std::thread::spawn(move || send(stream, header));
            wait.recv_timeout(Duration::from_secs(5)).unwrap();
            if revoke {
                hub.remove_phone();
            } else {
                assert!(
                    hub.registry()
                        .decide_answers(hub.phone_id(), false)
                        .unwrap()
                );
            }
            resume.send(()).unwrap();
            assert!(result.join().unwrap() == refused(Refusal::PermissionRequired));
            assert_eq!(holder.state.lock().unwrap().held, taking);
        }
    }
}

#[test]
fn a_short_or_late_body_ends_without_a_request_or_an_answer() {
    let mut frame = Vec::new();
    Outgoing::new(&Header::Give(give()), &vec![b'x'; 1024])
        .unwrap()
        .send(&mut frame)
        .unwrap();
    assert!(receive(&mut frame.as_slice(), Instant::now()).is_none());
    frame.pop();
    assert!(
        receive(
            &mut frame.as_slice(),
            Instant::now() + Duration::from_secs(2)
        )
        .is_none()
    );
}

/// Hold the real registry writer after the greeting.
enum Contention {
    Brief,
    Before,
    After,
    Removal,
}

impl LocalSecrets for Contention {
    fn request(&self, phone: &SecretPhone<'_>, request: Request) -> Outcome {
        let Request::Give(_, value) = request else {
            panic!("expected a give")
        };
        if !matches!(self, Self::Before) {
            phone.authorized(|_| ())?;
        }
        let install = |phone: &SecretPhone<'_>| {
            phone.at_write(move |_| {
                drop(value);
                Reply::Accepted {
                    submission_id: "one".into(),
                    conversation: "direct".into(),
                    seq: 9,
                }
            })
        };
        match self {
            Self::Before | Self::After => {
                let _busy = phone.registry.writer().unwrap();
                // Expire only the operation under test. For After, preparation
                // has already succeeded on the original request budget.
                let expired = SecretPhone {
                    until: Instant::now(),
                    ..*phone
                };
                if matches!(self, Self::Before) {
                    expired.authorized(|_| ())?;
                    panic!("a busy registry admitted the preparation")
                }
                install(&expired)
            }
            Self::Brief | Self::Removal => std::thread::scope(|scope| {
                // Observe contention on a separate open of the real writer
                // before letting the current writer finish.
                let probe = phone.registry.writer().unwrap();
                probe.unlock().unwrap();
                let busy = phone.registry.writer().unwrap();
                let (blocked, wait) = mpsc::channel();
                scope.spawn(move || {
                    wait.recv().unwrap();
                    drop(busy);
                });
                assert!(matches!(
                    probe.try_lock(),
                    Err(std::fs::TryLockError::WouldBlock)
                ));
                blocked.send(()).unwrap();
                if matches!(self, Self::Removal) {
                    // File locks need not be FIFO. Let the pending removal
                    // finish before the give rechecks the prepared device.
                    assert!(
                        phone
                            .registry
                            .revoke(&phone.device.device_id)
                            .unwrap()
                            .is_some()
                    );
                }
                install(phone)
            }),
        }
    }
}

#[test]
fn a_brief_registry_write_finishes_before_a_give_and_removal_still_takes_priority() {
    let run = |mode: Contention| {
        let hub = TestHub::start(|s| s.serving_local_secrets(Arc::new(mode)));
        send(ready(&hub), Header::Give(give()))
    };
    assert!(matches!(run(Contention::Brief), Reply::Accepted { .. }));
    assert!(run(Contention::Removal) == refused(Refusal::PermissionRequired));
}

#[test]
fn a_registry_deadline_before_preparation_refuses_but_during_installation_leaves_no_receipt() {
    let hub = TestHub::start(|s| s.serving_local_secrets(Arc::new(Contention::Before)));
    assert!(send(ready(&hub), Header::Give(give())) == refused(Refusal::TargetUnavailable));
    let hub = TestHub::start(|s| s.serving_local_secrets(Arc::new(Contention::After)));
    let mut stream = ready(&hub);
    Outgoing::new(&Header::Give(give()), &[b'x'; 29])
        .unwrap()
        .send(&mut stream)
        .unwrap();
    assert!(secret::read_reply(&mut stream).is_err());
}
