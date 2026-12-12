//! What an invite link says (contract D0 5.1).

use dure_team::invite_link::{BadLink, InviteLink, InviteSeed};
use serde_json::Value;

fn vectors() -> Value {
    serde_json::from_str(include_str!("../testdata/invite-link-v1.json")).expect("the vectors")
}

fn bytes(value: &Value) -> Vec<u8> {
    serde_json::to_vec(value).expect("a document")
}

#[test]
fn a_link_reads_and_writes_as_the_vectors_say() {
    let vectors = vectors();
    for link in vectors["links"].as_array().expect("links") {
        let name = &link["name"];
        let read = InviteLink::read(&bytes(&link["document"]))
            .unwrap_or_else(|why| panic!("{name}: {why:?}"));
        let written: Value = serde_json::from_slice(&read.written()).expect("written");
        let expected = link.get("writes").unwrap_or(&link["document"]);
        assert_eq!(&written, expected, "{name}");
    }
}

#[test]
fn what_is_no_link_is_refused_by_what_is_wrong() {
    let vectors = vectors();
    for refused in vectors["refused"].as_array().expect("refused") {
        let name = &refused["name"];
        let why = match refused["why"].as_str().expect("why") {
            "unreadable" => BadLink::Unreadable,
            "organization name" => BadLink::Field("organization name"),
            "inviter name" => BadLink::Field("inviter name"),
            "relay" => BadLink::Field("relay"),
            "server" => BadLink::Field("server"),
            "fingerprint" => BadLink::Field("fingerprint"),
            other => panic!("{other}"),
        };
        let read = InviteLink::read(&bytes(&refused["document"]));
        assert_eq!(read, Err(why), "{name}");
    }
}

/// The seed is the invite: no `{:?}` of a link shows it.
#[test]
fn a_link_s_seed_is_shown_nowhere() {
    let vectors = vectors();
    let document = &vectors["links"][0]["document"];
    let link = InviteLink::read(&bytes(document)).expect("a link");
    let seed = document["inviteKey"].as_str().expect("a seed");
    assert!(!format!("{link:?}").contains(seed));
    assert!(!format!("{link:?}").contains(&seed[..8]));
    assert_eq!(format!("{:?}", link.invite_key), "InviteSeed(..)");
    assert_eq!(
        link.invite_key,
        InviteSeed::new(*link.invite_key.as_bytes())
    );
}
