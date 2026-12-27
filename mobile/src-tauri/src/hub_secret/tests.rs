use super::*;
use crate::hub_conversation::tests::{ack, Duplex, End};
use dure_hub_protocol::secret::Request;
use zeroize::Zeroize;

pub(super) fn submission() -> Submission {
    Submission {
        submission_id: "one".into(),
        conversation: "direct".into(),
        agent_id: "local".into(),
        action: Action::Answer { seq: 7 },
        lifetime: Lifetime::Once {},
    }
}

pub(super) fn marker() -> Zeroizing<Vec<u8>> {
    let mut bytes = Zeroizing::new(vec![0; 42]);
    SystemRandom::new().fill(&mut bytes).unwrap();
    for b in bytes.iter_mut() {
        *b = b'A' + *b % 26;
    }
    bytes
}

#[test]
fn a_hub_without_ready_never_receives_a_body() {
    let mut stream = Duplex::new(ack(), End::Closed);
    let packet = Flight::start(marker());
    packet.prepare(&Header::Give(submission())).unwrap();
    assert!(matches!(
        on_stream(&mut stream, "", &packet),
        Ok(Reply::Refused {
            reason: Refusal::Unsupported
        })
    ));
    let mut sent = stream.written.as_slice();
    assert!(matches!(
        dure_hub_protocol::hello::read_hello(&mut sent)
            .unwrap()
            .request,
        HubRequest::SecretV1
    ));
    assert!(sent.is_empty());
}

#[test]
fn one_transport_retry_keeps_the_same_id_target_and_bytes() {
    for lifetime in [
        Lifetime::Once {},
        Lifetime::Until {
            deadline_ms: 123456,
        },
    ] {
        let mut expected = submission();
        expected.lifetime = lifetime;
        let mut attempts = 0;
        let generated = marker();
        let result = submit(
            expected.clone(),
            Flight::start(generated.clone()),
            |packet| {
                attempts += 1;
                let mut response = ack();
                secret::write_reply(&mut response, &Reply::Ready {}).unwrap();
                if attempts == 2 {
                    secret::write_reply(
                        &mut response,
                        &Reply::Accepted {
                            submission_id: "one".into(),
                            conversation: "direct".into(),
                            seq: 7,
                        },
                    )
                    .unwrap();
                }
                let mut stream = Duplex::new(response, End::Dropped);
                let outcome = on_stream(&mut stream, "", packet);
                let mut sent = stream.written.as_slice();
                dure_hub_protocol::hello::read_hello(&mut sent).unwrap();
                let Request::Give(give, value) = secret::read_request(&mut sent).unwrap() else {
                    panic!()
                };
                assert!(give == expected && value.text().as_bytes() == generated.as_slice());
                assert!(sent.is_empty());
                stream.written.zeroize();
                outcome
            },
        );
        assert!(result == Outcome::Accepted { seq: 7 });
        assert_eq!(attempts, 2);
    }
}

#[test]
fn send_first_returns_the_new_card_sequence_without_claiming_it_is_held() {
    let mut first = submission();
    first.action = Action::SendFirst {
        label: "Example".into(),
    };
    let result = submit(first, Flight::start(marker()), |_| {
        Ok(Reply::Accepted {
            submission_id: "one".into(),
            conversation: "direct".into(),
            seq: 9,
        })
    });
    assert_eq!(
        serde_json::to_value(result).unwrap(),
        serde_json::json!({"result":"accepted", "seq":9})
    );
}

#[test]
fn no_retry_of_a_refusal_and_no_false_certainty_after_a_lost_receipt() {
    let mut attempts = 0;
    let result = submit(submission(), Flight::start(marker()), |_| {
        attempts += 1;
        Ok(Reply::Refused {
            reason: Refusal::NoRoom,
        })
    });
    assert_eq!(attempts, 1);
    assert!(result == refused(Refusal::NoRoom));
    for retry in [
        Err(Lost),
        Ok(Reply::Refused {
            reason: Refusal::PermissionRequired,
        }),
        Ok(Reply::Accepted {
            submission_id: "other".into(),
            conversation: "direct".into(),
            seq: 7,
        }),
    ] {
        let mut replies = [Err(Lost), retry].into_iter();
        assert!(
            submit(submission(), Flight::start(marker()), |_| replies
                .next()
                .unwrap())
                == Outcome::Unknown
        );
        assert!(replies.next().is_none());
    }
}

#[test]
fn a_removed_phone_never_sends_or_retries_the_body() {
    let mut attempts = 0;
    let result = submit(submission(), Flight::start(marker()), |packet| {
        attempts += 1;
        let mut stream = Duplex::new(Vec::new(), End::Closed);
        let result = on_stream(&mut stream, "", packet);
        let mut sent = stream.written.as_slice();
        dure_hub_protocol::hello::read_hello(&mut sent).unwrap();
        assert!(sent.is_empty());
        result
    });
    assert!(result == refused(Refusal::PermissionRequired));
    assert_eq!(attempts, 1);
}
