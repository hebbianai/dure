use super::*;
use crate::personal::HubPersonal;

fn answer() -> Header {
    Header::Give(Submission {
        submission_id: "submission".into(),
        conversation: "direct".into(),
        agent_id: "agent".into(),
        action: Action::Answer { seq: 9 },
        lifetime: Lifetime::Once {},
    })
}

fn marker(n: usize) -> Vec<u8> {
    (0..n).map(|i| b'A' + (i % 26) as u8).collect()
}

#[test]
fn optional_offer_and_closed_hello() {
    let old: HubPersonal = serde_json::from_str(r#"{"version":1,"answers":true}"#).unwrap();
    assert!(!old.secret_v1);
    assert!(!old.secret_until_v1);
    assert_eq!(
        serde_json::to_value(crate::HubRequest::SecretV1).unwrap(),
        serde_json::json!({"kind":"secret_v1"})
    );
}

#[test]
fn the_value_moves_with_the_read_buffer_and_never_enters_json() {
    for n in [4, 511, MAX_VALUE_BYTES] {
        let marker = marker(n);
        let out = Outgoing::new(&answer(), &marker).unwrap();
        let mut wire = Vec::new();
        out.send(&mut wire).unwrap();
        assert_eq!(wire.len(), FRAME);
        assert!(!wire[..VALUE].windows(n).any(|w| w == marker));
        let Request::Give(_, value) = read_request(&mut wire.as_slice()).unwrap() else {
            panic!()
        };
        assert!(value.text().as_bytes() == marker);
        assert!(value.bytes[..VALUE].iter().all(|&b| b == 0));
        assert_eq!(value.bytes.len(), FRAME);
        wipe(&mut wire);
        assert!(wire.iter().all(|&b| b == 0));
    }
}

#[test]
fn rejects_partial_length_bad_padding_values_outside_give_and_extra_fields() {
    let take = Header::TakeBack {
        conversation: "direct".into(),
        seq: 9,
    };
    let inspect = Header::Inspect {
        conversation: "direct".into(),
        agent_id: "agent".into(),
        seq: None,
        until: false,
    };
    let invalid =
        |frame: &SecretValue| matches!(read_request(&mut &*frame.bytes), Err(ReadError::Invalid));
    for header in [
        take,
        inspect,
        Header::Notice {},
        Header::Told {
            conversation: "direct".into(),
            seq: 9,
        },
    ] {
        assert!(Outgoing::new(&header, &marker(4)).is_err());
        let mut frame = Outgoing::new(&header, &[]).unwrap().0;
        assert!(read_request(&mut &*frame.bytes).is_ok());
        frame.bytes[7] = 4;
        frame.bytes[VALUE..VALUE + 4].copy_from_slice(&marker(4));
        assert!(invalid(&frame));
    }
    for index in [0, 4, 6, VALUE - 1, VALUE + 11, FRAME - 1] {
        let mut frame = Outgoing::new(&answer(), &marker(10)).unwrap().0;
        frame.bytes[index] = 255;
        assert!(invalid(&frame));
    }
    let frame = Outgoing::new(&answer(), &marker(4096)).unwrap().0;
    for end in [0, 3, VALUE + 1, FRAME - 1] {
        assert!(matches!(
            read_request(&mut &frame.bytes[..end]),
            Err(ReadError::Incomplete)
        ));
    }
    let mut tampered = SecretValue::empty();
    tampered.prepare(&serde_json::json!({"op":"take_back", "conversation":"direct", "seq":9, "agentId":"other"}), VALUE).unwrap();
    assert!(invalid(&tampered));
}

#[test]
fn only_one_line_of_bounded_untrimmed_utf8() {
    for invalid in [
        marker(3),
        marker(4097),
        vec![255; 4],
        vec![b'\t'; 4],
        vec![b'\n'; 4],
        vec![0; 4],
    ] {
        assert!(Outgoing::new(&answer(), &invalid).is_err());
    }
    let marker = format!(" {} ", "가".repeat(2));
    let packet = Outgoing::new(&answer(), marker.as_bytes()).unwrap();
    let Request::Give(_, value) = read_request(&mut &*packet.0.bytes).unwrap() else {
        panic!()
    };
    assert!(value.text() == marker);
}

#[test]
fn invisible_or_reordered_labels_are_rejected_without_filtering_the_value() {
    let Header::Give(mut give) = answer() else {
        unreachable!()
    };
    for label in ["\u{200b}", "a\u{202e}b", "\u{2800}", "\u{fe0f}"] {
        give.action = Action::SendFirst {
            label: label.into(),
        };
        let header = Header::Give(give.clone());
        assert!(Outgoing::new(&header, &marker(8)).is_err());
        let mut frame = SecretValue::empty();
        frame.len = 8;
        frame.prepare(&header, VALUE).unwrap();
        frame.bytes[VALUE..VALUE + 8].copy_from_slice(&marker(8));
        assert!(matches!(
            read_request(&mut &*frame.bytes),
            Err(ReadError::Invalid)
        ));
    }
    let value = "\u{200b}".repeat(2);
    assert!(Outgoing::new(&answer(), value.as_bytes()).is_ok());
}

#[test]
fn every_reply_is_padded_and_receipts_have_only_identity_or_a_reason() {
    let accepted = Reply::Accepted {
        submission_id: "submission".into(),
        conversation: "direct".into(),
        seq: 9,
    };
    assert_eq!(
        serde_json::to_value(&accepted).unwrap(),
        serde_json::json!({
            "result":"accepted", "submissionId":"submission", "conversation":"direct", "seq":9
        })
    );
    let full = Reply::Refused {
        reason: Refusal::NoRoom,
    };
    assert_eq!(
        serde_json::to_value(&full).unwrap(),
        serde_json::json!({"result":"refused","reason":"no_room"})
    );
    for reply in [
        accepted,
        full,
        Reply::Ready {},
        Reply::TakenBack {},
        Reply::Notice { notice: None },
        Reply::Notice {
            notice: Some(Notice {
                conversation: "direct".into(),
                seq: 1,
                agent: None,
            }),
        },
        Reply::Told {},
        Reply::Preview {
            agent: "Writer".into(),
            card: Preview::Held {
                label: "Example".into(),
                source: Source::Computer {},
                deadline_ms: Some(10),
                repeated: false,
            },
            now_ms: 1,
            until: true,
        },
        Reply::Preview {
            agent: "\\".repeat(256),
            card: Preview::Asked {
                label: "😀".repeat(80),
                name: "\"".repeat(128),
                command: "\\".repeat(1536),
                folder: "\\".repeat(1536),
            },
            now_ms: 253_402_300_799_999 - 7 * 86_400_000,
            until: true,
        },
        Reply::Preview {
            agent: "Builder".into(),
            card: Preview::Offer {},
            now_ms: 1,
            until: true,
        },
        Reply::Preview {
            agent: "Builder".into(),
            card: Preview::Held {
                label: "Example".into(),
                source: Source::Computer {},
                deadline_ms: None,
                repeated: false,
            },
            now_ms: 1,
            until: false,
        },
    ] {
        let mut wire = Vec::new();
        write_reply(&mut wire, &reply).unwrap();
        assert_eq!(wire.len(), FRAME);
        assert!(read_reply(&mut wire.as_slice()).unwrap() == reply);
        wire[FRAME - 1] = 1;
        assert!(read_reply(&mut wire.as_slice()).is_err());
    }
}

#[test]
fn both_ends_check_every_visible_field_before_showing_a_preview() {
    let refused = Reply::Refused {
        reason: Refusal::TargetUnavailable,
    };
    let invalid = |reply: Reply| {
        let mut wire = vec![];
        write_reply(&mut wire, &reply).unwrap();
        assert!(read_reply(&mut wire.as_slice()).unwrap() == refused);
        // Bypass the writer as a nonconforming computer would.
        let mut frame = SecretValue::empty();
        frame.prepare(&reply, FRAME).unwrap();
        assert!(matches!(
            read_reply(&mut &*frame.bytes),
            Err(ReadError::Invalid)
        ));
    };
    for now_ms in [-1, i64::MAX] {
        invalid(Reply::Preview {
            agent: "Example".into(),
            card: Preview::Offer {},
            now_ms,
            until: true,
        });
    }
    for (index, limit) in [256, 80, 128, 1536, 1536, 256].into_iter().enumerate() {
        for bad in [
            " ".into(),
            "bad\nline".into(),
            "bad\u{2028}line".into(),
            "\u{200b}".into(),
            "a\u{202e}b".into(),
            "a".repeat(limit + 1),
        ] {
            let mut fields = std::array::from_fn::<_, 6, _>(|_| "Example".to_owned());
            fields[index] = bad;
            let [agent, label, name, command, folder, phone] = fields;
            let card = if index == 5 {
                Preview::Held {
                    label,
                    source: Source::Phone { name: phone },
                    deadline_ms: None,
                    repeated: false,
                }
            } else {
                Preview::Asked {
                    label,
                    name,
                    command,
                    folder,
                }
            };
            invalid(Reply::Preview {
                agent,
                card,
                now_ms: 1,
                until: false,
            });
        }
    }
}

#[test]
fn variants_without_fields_reject_every_extra_member() {
    let mut body = serde_json::to_value(answer()).unwrap();
    body["lifetime"]["deadlineMs"] = 1.into();
    let mut request = SecretValue::empty();
    request.len = 12;
    request.prepare(&body, VALUE).unwrap();
    request.bytes[VALUE..VALUE + 12].copy_from_slice(&marker(12));
    let once = matches!(read_request(&mut &*request.bytes), Err(ReadError::Invalid));
    let replies = [
        serde_json::json!({"result":"ready", "seq":7}),
        serde_json::json!({"result":"taken_back", "seq":7}),
        serde_json::json!({"result":"preview", "agent":"Builder", "nowMs":1, "until":false,
            "card":{"kind":"offer","label":"Example"}}),
        serde_json::json!({"result":"preview", "agent":"Builder", "nowMs":1, "until":false,
            "card":{"kind":"held","label":"Example","source":{"kind":"computer","name":"Example"}}}),
    ].map(|extra| {
        let mut frame = SecretValue::empty();
        frame.prepare(&extra, FRAME).unwrap();
        matches!(
            read_reply(&mut &*frame.bytes),
            Err(ReadError::Invalid)
        )
    });
    assert_eq!((once, replies), (true, [true; 4]));
}

#[test]
fn an_inspection_opts_in_without_changing_the_older_shape() {
    let old = serde_json::json!({"op":"inspect","conversation":"direct","agentId":"local","seq":1});
    let header: Header = serde_json::from_value(old.clone()).unwrap();
    assert_eq!(serde_json::to_value(header).unwrap(), old);
    let held = serde_json::json!({"kind":"held","label":"Example","source":{"kind":"computer"}});
    let card: Preview = serde_json::from_value(held.clone()).unwrap();
    assert_eq!(serde_json::to_value(card).unwrap(), held);
    let mut wire = Vec::new();
    let reply = Reply::Preview {
        agent: "Writer".into(),
        card: Preview::Held {
            label: "Example".into(),
            source: Source::Computer {},
            deadline_ms: Some(10),
            repeated: false,
        },
        now_ms: 1,
        until: false,
    };
    write_reply(&mut wire, &reply).unwrap();
    assert!(matches!(
        read_reply(&mut wire.as_slice()).unwrap(),
        Reply::Refused { .. }
    ));
}
