//! Taking someone else's message down needs the person there (contract D0,
//! section 7), as everything else that manages an organization does.

mod support;

use dure_team::conversation::Visibility;
use dure_team::host::{Command, HostFacts, Refusal, Reply};
use dure_team::policy::{Attested, DenyReason};
use support::member::Team;
use support::world::conversation;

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
    let moderate = Command::Moderate {
        conversation: conversation("general"),
        seq: 1,
    };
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
