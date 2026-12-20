mod common;

use common::{PREVIOUS, VIEWPORT_PART_0, VIEWPORT_PART_1, frame_mut, viewport_frame_record};
use prost::Message;
use prost::encoding::{WireType, encode_key, encode_varint};
use terminal_state_protocol::{
    BellEvent, ENVELOPE_MAGIC, InputIngressAuthority, InputIntent, MAX_PAYLOAD_BYTES,
    MAX_STATE_REVISION, PROTOCOL_MAJOR, PROTOCOL_MINOR, ProtocolError, RecordKind, TerminalEvent,
    TerminalStateRecord, TextInputIntent, ViewportFrameAssembler, ViewportFrameAssembly,
    decode_record, encode_record, input_intent, terminal_event, terminal_state_record,
    validate_input_ingress, validate_record,
};

const VIEWPORT_FIXTURE_PROTOCOL_MINOR: u8 = 5;
/// Envelope kind byte and oneof field of each retired replica and
/// history-paging record: snapshot, mutation, history page, snapshot part and
/// history request.
const RETIRED_RECORDS: [(u8, u32); 5] = [(1, 10), (2, 11), (3, 12), (6, 15), (7, 16)];

#[test]
fn uint64_identity_survives_an_exact_round_trip() {
    let record = TerminalStateRecord {
        schema_minor: 4,
        terminal_epoch: "epoch-current".into(),
        through_output_seq: 9_007_199_254_740_993,
        state_revision: MAX_STATE_REVISION,
        body: Some(terminal_state_record::Body::Event(TerminalEvent {
            event_id: u64::MAX,
            event: Some(terminal_event::Event::Bell(BellEvent {})),
        })),
    };
    let encoded = encode_record(u64::MAX, &record).unwrap();

    let decoded = decode_record(&encoded).unwrap();
    assert_eq!(decoded.metadata.record_id, u64::MAX);
    assert_eq!(decoded.metadata.kind, RecordKind::Event);
    assert_eq!(decoded.record.through_output_seq, 9_007_199_254_740_993);
    assert_eq!(decoded.record.state_revision, u64::MAX - 1);
    assert_eq!(encode_record(u64::MAX, &decoded.record).unwrap(), encoded);
}

#[test]
fn multipart_viewport_fixture_reencodes_and_assembles_exactly() {
    let first = decode_record(VIEWPORT_PART_0).unwrap();
    let second = decode_record(VIEWPORT_PART_1).unwrap();
    assert_eq!(
        first.metadata.protocol_minor,
        VIEWPORT_FIXTURE_PROTOCOL_MINOR
    );
    assert_eq!(
        second.metadata.protocol_minor,
        VIEWPORT_FIXTURE_PROTOCOL_MINOR
    );
    assert_eq!(first.metadata.record_id, 41);
    assert_eq!(second.metadata.record_id, 42);
    assert_eq!(first.metadata.kind, RecordKind::ViewportFramePart);
    assert_eq!(first.record.terminal_epoch, "epoch-viewport-parts");
    assert_eq!(first.record.through_output_seq, 43);
    assert_eq!(first.record.state_revision, 47);
    let terminal_state_record::Body::ViewportFramePart(part) = first.record.body.as_ref().unwrap()
    else {
        panic!("viewport fixture body is not a part");
    };
    assert_eq!(part.batch_id, b"viewport-fixture-batch");
    assert_eq!(part.part_index, 0);
    assert_eq!(part.part_count, 2);
    assert_eq!(part.projection_revision, 53);
    assert_eq!(part.applied_intent_seq, 59);
    assert_eq!(encode_record(41, &first.record).unwrap(), VIEWPORT_PART_0);
    assert_eq!(encode_record(42, &second.record).unwrap(), VIEWPORT_PART_1);

    let mut assembler = ViewportFrameAssembler::default();
    assert_eq!(
        assembler.push_downstream(first),
        ViewportFrameAssembly::Pending
    );
    let ViewportFrameAssembly::Complete(complete) = assembler.push_downstream(second) else {
        panic!("viewport fixture did not assemble atomically");
    };
    let terminal_state_record::Body::ViewportFrame(frame) = complete.record.body.unwrap() else {
        panic!("viewport fixture did not produce a frame");
    };
    assert_eq!(frame.projection_revision, 53);
    assert_eq!(frame.applied_intent_seq, 59);
    assert_eq!(frame.title, "fixture title");
}

#[test]
fn retired_replica_and_history_kinds_are_unknown_envelope_kinds() {
    for (kind, body_field) in RETIRED_RECORDS {
        assert!(
            matches!(
                decode_record(&retired_record(kind, body_field)),
                Err(ProtocolError::InvalidEnvelope("unknown record kind"))
            ),
            "retired kind {kind} decoded"
        );
    }
}

#[test]
fn retired_body_fields_never_decode_as_a_record_body() {
    for (_, body_field) in RETIRED_RECORDS {
        assert!(
            matches!(
                decode_record(&retired_record(RecordKind::Event as u8, body_field)),
                Err(ProtocolError::InvalidRecord("record body is required"))
            ),
            "retired body field {body_field} decoded"
        );
    }
}

#[test]
fn frame_tables_reuse_full_style_validation() {
    let mut record = viewport_frame_record();
    frame_mut(&mut record).tables.as_mut().unwrap().styles[1].flags = 0x200;

    assert!(matches!(
        validate_record(&record),
        Err(ProtocolError::InvalidRecord(
            "style decoration flags contain unknown bits"
        ))
    ));
}

#[test]
fn frame_rows_reject_duplicate_and_out_of_order_identity() {
    let mut record = viewport_frame_record();
    let rows = frame_mut(&mut record).rows.clone();
    let with_rows = |rows| {
        let mut record = record.clone();
        frame_mut(&mut record).rows = rows;
        record
    };

    assert!(matches!(
        validate_record(&with_rows(vec![rows[0].clone(), rows[0].clone()])),
        Err(ProtocolError::InvalidRecord("duplicate physical row id"))
    ));
    assert!(matches!(
        validate_record(&with_rows(vec![rows[1].clone(), rows[0].clone()])),
        Err(ProtocolError::InvalidRecord(
            "logical line ids are out of order"
        ))
    ));
}

#[test]
fn input_ingress_fences_epoch_without_a_controller_lease_receipt() {
    let record = TerminalStateRecord {
        schema_minor: 2,
        terminal_epoch: "epoch-current".into(),
        through_output_seq: 9,
        state_revision: 7,
        body: Some(terminal_state_record::Body::InputIntent(InputIntent {
            intent: Some(input_intent::Intent::Text(TextInputIntent {
                utf8: b"x".to_vec(),
            })),
        })),
    };

    let current = InputIngressAuthority {
        terminal_epoch: "epoch-current",
        geometry_generation: 1,
    };
    validate_input_ingress(&record, &current).unwrap();
    assert!(matches!(
        validate_input_ingress(
            &record,
            &InputIngressAuthority {
                terminal_epoch: "stale-epoch",
                ..current
            },
        ),
        Err(ProtocolError::InvalidRecord(
            "input terminal epoch is not current"
        ))
    ));
}

#[test]
fn previous_fixture_decodes_with_current_types_and_reencodes_exactly() {
    let decoded = decode_record(PREVIOUS).expect("previous fixture decodes");
    assert_eq!(
        decoded.metadata.protocol_minor,
        VIEWPORT_FIXTURE_PROTOCOL_MINOR
    );
    assert_eq!(decoded.metadata.record_id, 41);
    assert_eq!(decoded.metadata.kind, RecordKind::ViewportFramePart);
    assert_eq!(
        decoded.record.schema_minor,
        u32::from(VIEWPORT_FIXTURE_PROTOCOL_MINOR)
    );
    assert_eq!(decoded.record.terminal_epoch, "epoch-viewport-parts");

    let reencoded = encode_record(decoded.metadata.record_id, &decoded.record).unwrap();
    assert_eq!(reencoded, PREVIOUS);
}

#[test]
fn decoder_ignores_unknown_additive_protobuf_fields() {
    let mut extended = VIEWPORT_PART_0.to_vec();
    extended.extend_from_slice(&[0x98, 0x06, 0x07]); // field 99, varint 7
    let payload_length = u32::from_le_bytes(extended[8..12].try_into().unwrap()) + 3;
    extended[8..12].copy_from_slice(&payload_length.to_le_bytes());

    let decoded = decode_record(&extended).expect("unknown field remains compatible");
    assert_eq!(decoded.record.state_revision, 47);
}

/// A Host and an app update on their own, so either may be the older one.
#[test]
fn a_reduced_frame_differs_only_by_a_field_an_older_app_ignores() {
    #[derive(Clone, PartialEq, prost::Message)]
    struct FrameOfAnOlderApp {
        #[prost(uint32, tag = "3")]
        canonical_columns: u32,
        #[prost(uint32, tag = "4")]
        viewport_rows: u32,
    }

    let mut record = viewport_frame_record();
    let whole = frame_mut(&mut record).encode_to_vec();
    frame_mut(&mut record).content_reduced = true;
    let reduced = frame_mut(&mut record).encode_to_vec();

    let mut added = Vec::new();
    encode_key(24, WireType::Varint, &mut added);
    encode_varint(1, &mut added);
    assert_eq!(reduced, [whole.as_slice(), &added].concat());
    assert_eq!(
        FrameOfAnOlderApp::decode(reduced.as_slice()).unwrap(),
        FrameOfAnOlderApp::decode(whole.as_slice()).unwrap()
    );

    let decoded = decode_record(&encode_record(1, &record).unwrap()).unwrap();
    assert_eq!(decoded.record, record);
    let Some(terminal_state_record::Body::ViewportFrame(older_host)) = viewport_frame_record().body
    else {
        panic!("the record is a viewport frame");
    };
    assert!(!older_host.content_reduced);
}

#[test]
fn semantic_caps_reject_oversized_epoch_after_bounded_decode() {
    let mut record = decode_record(VIEWPORT_PART_0).unwrap().record;
    record.terminal_epoch = "x".repeat(129);

    assert!(matches!(
        validate_record(&record),
        Err(ProtocolError::InvalidRecord(
            "terminal epoch is empty or oversized"
        ))
    ));
}

#[test]
fn peer_declared_payload_cap_is_checked_before_protobuf_decode() {
    let mut header = VIEWPORT_PART_0[..20].to_vec();
    header[8..12].copy_from_slice(&((MAX_PAYLOAD_BYTES + 1) as u32).to_le_bytes());

    assert!(matches!(
        decode_record(&header),
        Err(ProtocolError::FrameTooLarge {
            actual,
            maximum: MAX_PAYLOAD_BYTES,
        }) if actual == MAX_PAYLOAD_BYTES + 1
    ));
}

/// Builds the envelope an old peer would send: a valid record fence whose only
/// body is an empty message in a retired oneof field.
fn retired_record(kind: u8, body_field: u32) -> Vec<u8> {
    let mut payload = TerminalStateRecord {
        schema_minor: 4,
        terminal_epoch: "epoch-retired".into(),
        through_output_seq: 1,
        state_revision: 1,
        body: None,
    }
    .encode_to_vec();
    encode_key(body_field, WireType::LengthDelimited, &mut payload);
    encode_varint(0, &mut payload);

    let mut envelope = ENVELOPE_MAGIC.to_vec();
    envelope.extend_from_slice(&[PROTOCOL_MAJOR, PROTOCOL_MINOR, kind, 0]);
    envelope.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    envelope.extend_from_slice(&1_u64.to_le_bytes());
    envelope.extend_from_slice(&payload);
    envelope
}
