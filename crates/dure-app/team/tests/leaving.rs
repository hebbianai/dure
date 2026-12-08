//! Who is no longer in an organization: removed by its owner, or gone by
//! themselves. Either way there is a proof of it that a key signed.

mod support;

use dure_team::conversation::{Range, Visibility};
use dure_team::host::{Command, Effect, Query, Refusal, Reply};
use dure_team::id::{ResourceId, ResourceKind};
use dure_team::identity::{Departure, DepartureKind, Trust};
use dure_team::policy::{Attested, DenyReason, PolicyFacts};
use dure_team::resource::{ResourceRef, Scope};
use support::keys::TestKeys;
use support::member::Team;
use support::world::{HARBOR, conversation, org};

/// A team in which Theo is in a private channel, with a message of his in
/// it.
fn team() -> Team {
    let mut team = Team::founded("mina");
    team.channel("mina", "plans", Visibility::Private);
    team.add_to("theo", "organization.member", &["plans"]);
    team.add("vera", "organization.viewer");
    team.post("theo", "plans", "I'll write it up")
        .expect("posted");
    team
}

fn timeline() -> Query {
    Query::Timeline {
        conversation: conversation("plans"),
        range: Range::Latest,
        limit: 10,
    }
}

/// The proof someone is told they are gone with. Their own app believes it
/// and nothing else.
fn proof_for(team: &Team, name: &str, refusal: Refusal) -> Departure {
    let Refusal::Revoked { proof } = refusal else {
        panic!("{name} is told they are gone: {refusal:?}");
    };
    let trust = Trust {
        organization: &org(HARBOR),
        owner_key: &team.owner_key(),
        keys: &TestKeys::default(),
    };
    let key = TestKeys::public(&format!("{name} person"));
    assert_eq!(trust.departure(&team.id(name), &key, &proof), Ok(()));
    *proof
}

#[test]
fn a_removed_member_is_told_so_with_a_proof_and_reaches_nothing() {
    let mut team = team();
    assert!(team.ask("theo", &timeline()).is_ok());

    let outcome = team.decide("mina", &team.removal("theo")).expect("removed");
    assert_eq!(outcome.reply, Reply::Done);
    let closes = Effect::CloseConnections {
        devices: vec![team.device("theo")],
    };
    assert_eq!(outcome.effects, [closes]);
    assert_eq!(team.run("mina", &team.removal("theo")), Ok(Reply::Done));

    let asked = team.ask("theo", &timeline()).unwrap_err();
    let proof = proof_for(&team, "theo", asked);
    assert_eq!(proof.statement.kind, DepartureKind::Removal);
    let leave = Command::Leave {
        conversation: conversation("plans"),
    };
    let ran = team.run("theo", &leave).unwrap_err();
    assert_eq!(proof_for(&team, "theo", ran), proof);

    // Nothing says any more that they are a member here.
    let organization = ResourceRef::new(
        Scope::Organization(org(HARBOR)),
        ResourceKind::new("organization").expect("valid"),
        ResourceId::of_organization(&org(HARBOR)),
    );
    assert!(
        team.host
            .own_rows(&team.id("theo"), &organization)
            .is_empty()
    );

    // What they wrote is still there, under a name that is still certified,
    // beside the proof of when they were gone.
    assert!(team.ask("mina", &timeline()).is_ok());
    let members = team.members("mina");
    let theo = members
        .iter()
        .find(|member| member.certificate.statement.principal == team.id("theo"))
        .expect("still listed");
    assert_eq!(theo.departure.as_ref(), Some(&proof));
    assert_eq!(theo.devices.len(), 1);
    // The others are as they were.
    for name in ["mina", "vera"] {
        let here = members
            .iter()
            .find(|member| member.certificate.statement.principal == team.id(name))
            .expect("listed");
        assert_eq!(here.departure, None, "{name}");
    }
}

#[test]
fn removing_someone_twice_changes_nothing_more() {
    let mut team = team();
    assert_eq!(team.run("mina", &team.removal("theo")), Ok(Reply::Done));
    let written = team.host.written();
    let again = team.decide("mina", &team.removal("theo")).expect("done");
    assert!(again.changes.is_empty() && again.effects.is_empty());
    assert_eq!(team.run("mina", &team.removal("theo")), Ok(Reply::Done));
    assert_eq!(team.host.written(), written);
}

#[test]
fn only_an_owner_who_is_there_removes_anyone() {
    let mut team = team();
    let vera = team.removal("vera");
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
    let mut nobody = team.departure(DepartureKind::Removal, "vera", "mina person");
    nobody.statement.principal = support::world::principal("prn-nobody");
    let nobody = Command::RemoveMember { statement: nobody };
    assert_eq!(
        team.run("theo", &nobody),
        Err(Refusal::Denied(DenyReason::NoGrant))
    );
    assert_eq!(team.run("mina", &nobody), Err(Refusal::UnknownPrincipal));
}

#[test]
fn a_removal_is_what_the_owner_signed_about_that_person() {
    let mut team = team();
    let unsigned = team.departure(DepartureKind::Removal, "vera", "theo person");
    // Signed by the person themselves, it is no removal.
    let left = team.departure(DepartureKind::Leave, "vera", "vera person");
    // About another key than the one that person has.
    let mut another_key = team.departure(DepartureKind::Removal, "vera", "mina person");
    another_key.statement.person_key = TestKeys::public("theo person");
    let another_key = team.signed_by_owner(another_key.statement);
    // About another time than the one that was signed.
    let mut another_time = team.departure(DepartureKind::Removal, "vera", "mina person");
    another_time.statement.at_ms += 1;
    for statement in [unsigned, left, another_key, another_time] {
        assert_eq!(
            team.run("mina", &Command::RemoveMember { statement }),
            Err(Refusal::InvalidSignature("removal".into()))
        );
    }
    assert!(team.ask("vera", &timeline()).is_err());
    assert_eq!(team.run("mina", &team.removal("vera")), Ok(Reply::Done));
}

#[test]
fn a_member_and_a_viewer_leave_by_themselves() {
    let mut team = team();
    for name in ["theo", "vera"] {
        let leaving = team.leaving(name);
        // It only takes away, so a device that attests nothing does it too.
        let caller = team.caller(name, Attested::No);
        let outcome = team
            .host
            .decide(&team.policy, &caller, &leaving)
            .expect("left");
        let closes = Effect::CloseConnections {
            devices: vec![team.device(name)],
        };
        assert_eq!(outcome.effects, [closes]);
        assert_eq!(
            team.run_attested(name, Attested::No, &leaving),
            Ok(Reply::Done)
        );
        // Their own word is the proof.
        let gone = team.ask(name, &timeline()).unwrap_err();
        let proof = proof_for(&team, name, gone);
        assert_eq!(proof.statement.kind, DepartureKind::Leave);
    }
    assert_eq!(team.members("mina").len(), 3);
}

#[test]
fn nobody_leaves_in_another_persons_name() {
    let mut team = team();
    // Vera's words, sent by Theo; Theo's, signed with another key; and a
    // removal, which is not his to sign.
    let about_vera = team.departure(DepartureKind::Leave, "vera", "vera person");
    let not_his_key = team.departure(DepartureKind::Leave, "theo", "vera person");
    let removal = team.departure(DepartureKind::Removal, "theo", "theo person");
    for statement in [about_vera, not_his_key, removal] {
        assert_eq!(
            team.run("theo", &Command::LeaveOrganization { statement }),
            Err(Refusal::InvalidSignature("leave".into()))
        );
    }
    assert!(team.ask("theo", &timeline()).is_ok());
}

/// Every certificate goes back to the owner's key, and without the owner
/// nobody could invite, confirm or remove anyone again.
#[test]
fn the_owner_neither_leaves_nor_is_removed() {
    let mut team = team();
    // Nothing lets her leave, so her app shows no way to. Removing is hers to
    // do, and not to herself.
    assert_eq!(
        team.run("mina", &team.leaving("mina")),
        Err(Refusal::Denied(DenyReason::NoGrant))
    );
    assert_eq!(
        team.run("mina", &team.removal("mina")),
        Err(Refusal::OwnerStays)
    );
    assert!(team.ask("mina", &timeline()).is_ok());
}

#[test]
fn someone_who_comes_back_is_someone_new_and_nobody_takes_their_old_handle() {
    let mut team = team();
    let first = team.id("theo");
    assert_eq!(team.run("mina", &team.removal("theo")), Ok(Reply::Done));

    // Invited again with new keys, they are someone new.
    let mut again = team.invite("theo", "organization.member", &[]);
    again.newcomer.person_key = TestKeys::public("theo again person");
    again.newcomer.device_key = TestKeys::public("theo again device");
    again.name = "theo again".to_string();
    team.join(&again);
    assert_eq!(team.confirm("theo again"), Ok(Reply::Done));
    assert_ne!(team.id("theo again"), first);
    // What the first one wrote is still there, under their handle.
    assert_eq!(team.handle("theo again"), "theo-2");
    assert_eq!(team.handle("theo"), "theo");
    assert_eq!(
        team.ask("theo again", &timeline()),
        Err(Refusal::Denied(DenyReason::NoGrant))
    );
}
