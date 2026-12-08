//! Who is no longer in an organization: removed by its owner, or gone by
//! themselves.

mod support;

use dure_team::conversation::{Range, Visibility};
use dure_team::host::{Command, Effect, Query, Refusal, Reply};
use dure_team::policy::{Attested, DenyReason};
use dure_team::principal::Standing;
use support::member::{Team, handle};
use support::world::conversation;

fn remove(team: &Team, person: &str) -> Command {
    Command::RemoveMember {
        person: team.id(person),
    }
}

/// A team in which Theo is a member of a private channel, with a message of
/// his in it.
fn team() -> Team {
    let mut team = Team::founded("mina");
    team.add("theo", "organization.member");
    team.add("vera", "organization.viewer");
    team.channel("mina", "plans", Visibility::Private);
    let add = Command::AddMember {
        conversation: conversation("plans"),
        person: team.id("theo"),
    };
    assert_eq!(team.run("mina", &add), Ok(Reply::Done));
    team.post("theo", "plans", "I'll write it up");
    team
}

fn timeline() -> Query {
    Query::Timeline {
        conversation: conversation("plans"),
        range: Range::Latest,
        limit: 10,
    }
}

#[test]
fn a_removed_member_reaches_nothing_and_their_connections_are_closed() {
    let mut team = team();
    assert!(team.ask("theo", &timeline()).is_ok());

    let outcome = team
        .decide("mina", &remove(&team, "theo"))
        .expect("removed");
    assert_eq!(outcome.reply, Reply::Done);
    let closes = Effect::CloseConnections {
        devices: vec![team.device("theo")],
    };
    assert_eq!(outcome.effects, [closes]);
    team.host.apply(outcome.changes);

    let gone = Refusal::Denied(DenyReason::Standing);
    assert_eq!(team.ask("theo", &timeline()), Err(gone.clone()));
    let leave = Command::Leave {
        conversation: conversation("plans"),
    };
    assert_eq!(team.run("theo", &leave), Err(gone.clone()));
    assert_eq!(team.run("theo", &Command::LeaveOrganization), Err(gone));

    // What they wrote is still there, under a name the directory keeps.
    assert!(team.ask("mina", &timeline()).is_ok());
    let listed = team.people("mina");
    let theo = listed
        .iter()
        .find(|member| member.person.id == team.id("theo"))
        .expect("still listed");
    assert_eq!(theo.standing, Standing::Removed);
    assert!(theo.roles.is_empty());
    assert_eq!(theo.person.handle, handle("theo"));
}

#[test]
fn removing_someone_twice_changes_nothing_more() {
    let mut team = team();
    assert_eq!(team.run("mina", &remove(&team, "theo")), Ok(Reply::Done));
    let written = team.host.written();
    let again = team.decide("mina", &remove(&team, "theo")).expect("done");
    assert!(again.changes.is_empty() && again.effects.is_empty());
    assert_eq!(team.run("mina", &remove(&team, "theo")), Ok(Reply::Done));
    assert_eq!(team.host.written(), written);
}

#[test]
fn only_an_owner_who_is_there_removes_anyone() {
    let mut team = team();
    let vera = remove(&team, "vera");
    for someone in ["theo", "vera"] {
        let refused = team.run(someone, &vera);
        assert_eq!(refused, Err(Refusal::Denied(DenyReason::NoGrant)));
    }
    for (attested, reason) in [
        (Attested::No, DenyReason::NeedsAttestation),
        (Attested::Signed, DenyReason::NeedsPresence),
    ] {
        let refused = team.run_attested("mina", attested, &vera);
        assert_eq!(refused, Err(Refusal::Denied(reason)));
    }
    // Leave is asked before anyone is looked for.
    let nobody = Command::RemoveMember {
        person: support::world::principal("prn-nobody"),
    };
    assert_eq!(
        team.run("theo", &nobody),
        Err(Refusal::Denied(DenyReason::NoGrant))
    );
    assert_eq!(team.run("mina", &nobody), Err(Refusal::UnknownPrincipal));
}

#[test]
fn a_member_and_a_viewer_leave_by_themselves() {
    let mut team = team();
    for person in ["theo", "vera"] {
        // It only takes away, so a device that attests nothing does it too.
        let left = team
            .decide_attested(person, Attested::No, &Command::LeaveOrganization)
            .expect("left");
        let closes = Effect::CloseConnections {
            devices: vec![team.device(person)],
        };
        assert_eq!(left.effects, [closes]);
        team.host.apply(left.changes);
        assert_eq!(team.standing(person), Standing::Removed);
        let everyone = Query::People {
            after: None,
            limit: 10,
        };
        assert_eq!(
            team.ask(person, &everyone),
            Err(Refusal::Denied(DenyReason::Standing))
        );
    }
    assert_eq!(team.standing("mina"), Standing::Active);
}

/// Without an owner nobody could invite, confirm or remove again.
#[test]
fn the_last_owner_neither_leaves_nor_is_removed() {
    let mut team = team();
    let herself = remove(&team, "mina");
    for command in [Command::LeaveOrganization, herself] {
        assert_eq!(team.run("mina", &command), Err(Refusal::LastOwner));
    }
    assert_eq!(team.standing("mina"), Standing::Active);
}

#[test]
fn the_last_owner_is_the_last_one_still_there() {
    let mut team = team();
    team.give("theo", "organization.owner");
    assert_eq!(
        team.run("mina", &Command::LeaveOrganization),
        Ok(Reply::Done)
    );
    // Mina's row is still stored, and she is no owner any more.
    assert_eq!(
        team.run("theo", &Command::LeaveOrganization),
        Err(Refusal::LastOwner)
    );
}
