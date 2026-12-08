//! The documents of founding, joining and leaving an organization, as
//! `testdata/join-v1.json` states them.

use dure_team::host::{Answer, Command, Founding, HostFrame, JoinerFrame, Query, Refusal, Reply};
use dure_team::id::OrgId;
use dure_team::identity::{
    EntryHash, HostFingerprint, JoinAnswer, JoinCode, JoinerKeys, PublicKey, Random,
};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Deserialize)]
struct Fixture {
    documents: Vec<Document>,
    exchange: Exchange,
}

#[derive(Deserialize)]
struct Document {
    name: String,
    kind: String,
    document: Value,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Exchange {
    organization: OrgId,
    /// The digest alone. A document elsewhere writes it with its prefix.
    host_fingerprint: Random,
    root_key: PublicKey,
    invite_key: PublicKey,
    first_entry_hash: EntryHash,
    frames: Vec<Frame>,
    reveal: Command,
    answer: JoinAnswer,
    code: String,
}

#[derive(Deserialize)]
struct Frame {
    from: String,
    document: Value,
}

fn fixture() -> Fixture {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/testdata/join-v1.json");
    let body = std::fs::read_to_string(path).expect("read the join vectors");
    serde_json::from_str(&body).expect("the join vectors decode")
}

/// Decodes a document as a `T`, and encodes it again.
fn through<T: DeserializeOwned + Serialize>(name: &str, document: &Value) -> Value {
    let decoded: T = serde_json::from_value(document.clone())
        .unwrap_or_else(|error| panic!("{name} decodes: {error}"));
    serde_json::to_value(&decoded).expect("encodes")
}

#[test]
fn each_document_decodes_and_encodes_to_itself() {
    for Document {
        name,
        kind,
        document,
    } in fixture().documents
    {
        let again = match kind.as_str() {
            "founding" => through::<Founding>(&name, &document),
            "command" => through::<Command>(&name, &document),
            "reply" => through::<Reply>(&name, &document),
            "query" => through::<Query>(&name, &document),
            "answer" => through::<Answer>(&name, &document),
            "refusal" => through::<Refusal>(&name, &document),
            other => panic!("{name}: no kind of document is called {other}"),
        };
        assert_eq!(again, document, "{name}");
    }
}

#[test]
fn the_frames_of_the_worked_example_come_to_its_commitment_and_its_code() {
    let exchange = fixture().exchange;
    let mut commitment = None;
    let mut challenge = None;
    let mut shown = None;
    for Frame { from, document } in &exchange.frames {
        if from == "joiner" {
            assert_eq!(&through::<JoinerFrame>(from, document), document);
            match serde_json::from_value(document.clone()).expect("decodes") {
                JoinerFrame::Commit { commitment: fixed } => commitment = Some(fixed),
                JoinerFrame::Request(request) => shown = Some(request),
                JoinerFrame::Unsupported => panic!("a frame this build knows"),
            }
        } else {
            assert_eq!(&through::<HostFrame>(from, document), document);
            if let HostFrame::Challenge(second) =
                serde_json::from_value(document.clone()).expect("decodes")
            {
                challenge = Some(second);
            }
        }
    }
    // The second frame names the invite, and begins with the root's word.
    let challenge = challenge.expect("a second frame");
    assert_eq!(challenge.invite.statement.key, exchange.invite_key);
    assert_eq!(
        challenge.owners[0].hash(&exchange.organization),
        Some(exchange.first_entry_hash)
    );

    let shown = shown.expect("a third frame");
    let Command::RevealJoin { random } = exchange.reveal else {
        panic!("a reveal");
    };
    let joiner = JoinerKeys {
        invite_key: exchange.invite_key,
        person_key: shown.joiner.person_key,
        device_key: shown.joiner.device_key,
        random,
    };
    assert_eq!(Some(joiner.commitment()), commitment);
    let code = JoinCode::of(
        &HostFingerprint::new(*exchange.host_fingerprint.as_bytes()),
        &exchange.organization,
        &exchange.root_key,
        &joiner,
        &exchange.answer.random,
    );
    assert_eq!(code.to_string(), exchange.code);
}

#[test]
fn a_frame_a_newer_peer_sends_is_read_as_one_this_build_does_not_know() {
    let joiner: JoinerFrame =
        serde_json::from_value(json!({"frame": "sing", "song": "la"})).expect("decodes");
    assert_eq!(joiner, JoinerFrame::Unsupported);
    let host: HostFrame =
        serde_json::from_value(json!({"frame": "applaud", "for": "a while"})).expect("decodes");
    assert_eq!(host, HostFrame::Unknown);
}

/// An app drops its keys on a proof and on nothing that only says so.
#[test]
fn being_told_to_go_without_a_proof_is_not_read_as_a_proof() {
    for unproved in [
        json!({"refused": "revoked"}),
        json!({"refused": "revoked", "why": {}}),
        json!({"refused": "revoked", "why": {"proof": {"entry": "removal"}}}),
    ] {
        let read = serde_json::from_value::<Refusal>(unproved.clone());
        assert!(
            !matches!(read, Ok(Refusal::Revoked { .. })),
            "{unproved}: {read:?}"
        );
    }
}
