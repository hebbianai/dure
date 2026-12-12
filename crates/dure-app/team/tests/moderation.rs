//! Taking someone else's message down needs the person there (contract D0,
//! section 7), as everything else that manages an organization does.

mod support;

use dure_team::conversation::Visibility;
use dure_team::host::{Command, HostFacts, Refusal, Reply};
use dure_team::id::ClientId;
use dure_team::identity::RootName;
use dure_team::policy::{Attested, DenyReason};
use support::member::Team;
use support::world::{conversation, take_down};

/// A key that was copied, or an app that was left open, takes nothing down.
#[test]
fn a_message_is_taken_down_only_with_the_person_there() {
    let mut team = Team::founded("mina");
    team.add("theo", "organization.member");
    team.channel("mina", "general", Visibility::Open);
    let join = Command::Join {
        conversation: conversation("general"),
    };
    assert_eq!(team.run("theo", &join), Ok(Reply::Done));
    assert!(team.post("theo", "general", "spam").is_ok());
    let moderate = take_down(&team.host, &conversation("general"), 1);
    let body = |team: &Team| {
        let message = team.host.message(&conversation("general"), 1);
        message.expect("there").body
    };

    // Signed on her device, without her there.
    let written = team.host.written();
    let refused = team.run_attested("mina", Attested::Signed, &moderate);
    assert_eq!(refused, Err(Refusal::Denied(DenyReason::NeedsPresence)));
    // A device whose keystore binds nothing never says that its person is
    // there, and nobody on one is let in as an owner (D0 section 7).
    assert_eq!(team.host.written(), written);
    assert_eq!(body(&team), "spam");

    let done = team.run_attested("mina", Attested::Present, &moderate);
    assert_eq!(done, Ok(Reply::Done));
    assert_eq!(body(&team), "");
}

/// A take-down names the message the moderator was shown. A host that put
/// another at that number has it refused, as one that is not there.
#[test]
fn a_take_down_names_its_message() {
    let mut team = Team::founded("mina");
    team.add("theo", "organization.member");
    team.channel("mina", "general", Visibility::Open);
    let join = Command::Join {
        conversation: conversation("general"),
    };
    assert_eq!(team.run("theo", &join), Ok(Reply::Done));
    for body in ["first", "second"] {
        assert!(team.post("theo", "general", body).is_ok());
    }
    let general = conversation("general");
    let Command::Moderate { name: second, .. } = take_down(&team.host, &general, 2) else {
        unreachable!()
    };
    let shown_first = Command::Moderate {
        conversation: general.clone(),
        seq: 1,
        name: second,
    };
    let written = team.host.written();
    let refused = team.run("mina", &shown_first);
    assert_eq!(refused, Err(Refusal::UnknownMessage));
    let nowhere = take_down(&team.host, &general, 9);
    assert_eq!(team.run("mina", &nowhere), Err(Refusal::UnknownMessage));
    assert_eq!(team.host.written(), written);
    // Every part of the name counts: the author, the device and the client id.
    let Command::Moderate { name: first, .. } = take_down(&team.host, &general, 1) else {
        unreachable!()
    };
    let others = [
        RootName {
            principal: team.id("mina"),
            ..first.clone()
        },
        RootName {
            device: None,
            ..first.clone()
        },
        RootName {
            client_id: ClientId::new("c-other").expect("an id"),
            ..first.clone()
        },
    ];
    for name in others {
        let named = Command::Moderate {
            conversation: general.clone(),
            seq: 1,
            name,
        };
        assert_eq!(team.run("mina", &named), Err(Refusal::UnknownMessage));
    }
    // Who may not take it down learns nothing from the name: the same refusal
    // whatever it says.
    let not_hers = |name| Command::Moderate {
        conversation: general.clone(),
        seq: 1,
        name,
    };
    let denied = Err(Refusal::Denied(DenyReason::NoGrant));
    assert_eq!(team.run("theo", &not_hers(first)), denied);
    assert_eq!(team.run("theo", &shown_first), denied);
    assert_eq!(team.host.written(), written);
    // A moderator's request names what they saw, and nothing else holds it.
    let document = serde_json::json!({"do": "moderate", "conversation": "general", "seq": 1});
    assert!(serde_json::from_value::<Command>(document).is_err());
}
