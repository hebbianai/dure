//! A Work invitation creates one private channel for its owner and a single guest.
//! Even older apps can send all the ordinary commands to the same host.

mod support;

use dure_team::conversation::Visibility;
use dure_team::host::{Answer, Command, FoundingName, Query, Refusal, Reply};
use dure_team::id::Handle;
use dure_team::identity::{Change, Member};
use dure_team::policy::{Attested, DenyReason};
use support::keys::TestKeys;
use support::member::{Team, role};
use support::world::{NOW, conversation, principal};

fn workspace() -> Team {
    Team::named(
        "mina",
        FoundingName::Questions {
            name: "Harbor".into(),
        },
    )
}

fn questions() -> Team {
    let mut team = workspace();
    team.channel("mina", "questions", Visibility::Private);
    team
}

#[test]
fn only_an_explicit_work_request_selects_the_restricted_workspace() {
    use serde_json::{from_value, json, to_value};
    let work = json!({ "agentQuestions": "Harbor" });
    let name: FoundingName = from_value(work.clone()).unwrap();
    assert_eq!(
        name.kind(),
        dure_team::principal::OrganizationKind::AgentQuestions
    );
    assert_eq!(to_value(name).unwrap(), work);
    assert!(from_value::<String>(work).is_err());
    let ordinary: FoundingName = from_value(json!("Harbor")).unwrap();
    assert_eq!(ordinary, FoundingName::Team("Harbor".into()));
    assert_eq!(to_value(ordinary).unwrap(), "Harbor");
    for wrong in [
        json!({ "unknown": "Harbor" }),
        json!({ "agentQuestions": "Harbor", "extra": true }),
    ] {
        assert!(from_value::<FoundingName>(wrong).is_err());
    }
}

fn invite(team: &Team, key: &str, role: &str, channels: &[&str]) -> Command {
    Command::Invite {
        statement: team.invitation("mina", key, role, channels),
    }
}

#[test]
fn the_founder_cannot_open_a_public_channel() {
    let mut team = workspace();
    let open = Command::CreateChannel {
        client_id: team.client_id(),
        name: "public".to_string(),
        visibility: Visibility::Open,
    };
    assert!(team.run("mina", &open).is_err());
}

#[test]
fn the_founder_cannot_create_another_private_channel() {
    let mut team = questions();
    let more = Command::CreateChannel {
        client_id: team.client_id(),
        name: "another".to_string(),
        visibility: Visibility::Private,
    };
    assert!(team.run("mina", &more).is_err());
}

#[test]
fn a_link_prevents_overlapping_invitations() {
    let mut team = questions();
    team.invite("Theo", "organization.member", &["questions"]);
    let another = invite(&team, "another", "organization.member", &["questions"]);
    assert!(team.run("mina", &another).is_err());
}

#[test]
fn only_a_live_work_link_without_a_waiting_join_is_offered_for_withdrawal() {
    let read = |team: &Team| {
        let pending = Query::PendingJoins {
            after: None,
            limit: 1,
        };
        let Ok(Answer::PendingJoins(page)) = team.ask("mina", &pending) else {
            panic!("the founder reads pending joins");
        };
        page.withdrawable.map(|signed| signed.statement.key)
    };
    let mut ordinary = Team::founded("mina");
    ordinary.invite("Theo", "organization.member", &[]);
    assert_eq!(read(&ordinary), None);
    let mut team = questions();
    let first = team.invite("Theo", "organization.member", &["questions"]);
    let key = first.keys().invite_key;
    assert_eq!(read(&team), Some(key));
    let cancel = Command::CancelInvite { key };
    assert_eq!(team.run("mina", &cancel), Ok(Reply::Done));
    assert_eq!(read(&team), None);
    let next = team.invite("Ada", "organization.member", &["questions"]);
    assert_eq!(team.run("mina", &cancel), Ok(Reply::Done));
    assert_eq!(read(&team), Some(next.keys().invite_key));
    team.ask_to_join(&next);
    assert_eq!(read(&team), None);
}

#[test]
fn a_join_in_progress_still_holds_the_guest_place() {
    let mut team = questions();
    let theo = team.invite("Theo", "organization.member", &["questions"]);
    team.challenge(&theo);
    let another = invite(&team, "another", "organization.member", &["questions"]);
    assert!(team.run("mina", &another).is_err());
}

#[test]
fn a_new_guest_never_inherits_a_departed_guests_history() {
    let mut team = questions();
    team.add_to("Theo", "organization.member", &["questions"]);
    team.post("Theo", "questions", "for Mina").unwrap();
    team.remove("mina", "Theo");
    let another = invite(&team, "another", "organization.member", &["questions"]);
    assert!(team.run("mina", &another).is_err());
}

#[test]
fn a_link_cannot_create_a_second_owner() {
    let mut team = questions();
    let owner = invite(&team, "owner", "organization.owner", &["questions"]);
    assert_eq!(
        team.run("mina", &owner),
        Err(Refusal::InvalidInvite("role".into()))
    );
    let nowhere = invite(&team, "empty", "organization.member", &[]);
    assert_eq!(
        team.run("mina", &nowhere),
        Err(Refusal::InvalidInvite("conversations".into()))
    );
}

#[test]
fn cancelling_an_unfinished_handshake_or_refusing_a_guest_releases_the_place() {
    let mut team = questions();
    let theo = team.invite("Theo", "organization.member", &["questions"]);
    let challenge = team.challenge(&theo);
    let cancel = Command::CancelInvite {
        key: theo.keys().invite_key,
    };
    assert_eq!(team.run("mina", &cancel), Ok(Reply::Done));
    let ada = team.invite("Ada", "organization.member", &["questions"]);
    let old = dure_team::host::JoinerFrame::Request(Box::new(theo.request(&challenge)));
    assert_eq!(team.send(&theo, &old), Err(Refusal::InviteUsed));
    team.ask_to_join(&ada);
    let another = invite(&team, "more", "organization.member", &["questions"]);
    assert!(team.run("mina", &another).is_err());
    let late = team.confirming("mina", "Ada");
    let refuse = team.refusal("Ada");
    assert_eq!(team.run("mina", &refuse), Ok(Reply::Done));
    team.add_to("Eli", "organization.member", &["questions"]);
    assert!(team.run("mina", &late).is_err());
    assert_eq!(team.conversations("Eli"), [conversation("questions")]);
}

#[test]
fn an_expired_join_cannot_preempt_its_replacement() {
    let mut team = questions();
    let mut brief = team.invitation("mina", "brief", "organization.member", &["questions"]);
    brief.statement.expires_at_ms = NOW as u64 + 10;
    let signed = team.sign_invitation("mina", brief.statement);
    let ada = team.invited("mina", "Ada", "brief", signed).unwrap();
    team.ask_to_join(&ada);
    let late = team.confirming("mina", "Ada");
    let next = invite(&team, "next", "organization.member", &["questions"]);
    assert!(team.run_at("mina", NOW + 9, &next).is_err());
    assert!(team.run_at("mina", NOW + 10, &next).is_ok());
    assert_eq!(
        team.run_at("mina", NOW + 10, &late),
        Err(Refusal::InviteExpired)
    );
    assert_eq!(
        team.run_at("mina", NOW + 9, &late),
        Err(Refusal::NotInOrganization)
    );
}

#[test]
fn a_guest_cannot_open_another_conversation_and_a_retry_reuses_the_first() {
    let mut team = workspace();
    let first = Command::CreateChannel {
        client_id: team.client_id(),
        name: "questions".into(),
        visibility: Visibility::Private,
    };
    let id = team.run("mina", &first).unwrap();
    assert_eq!(team.run("mina", &first), Ok(id));
    let mut team = questions();
    team.add_to("Theo", "organization.member", &["questions"]);
    let dm = Command::OpenDm {
        with: team.id("mina"),
        via: Some(conversation("questions")),
    };
    for command in [first, dm] {
        assert_eq!(
            team.run("Theo", &command),
            Err(Refusal::Denied(DenyReason::NoGrant))
        );
    }
    let extra = invite(&team, "another", "organization.member", &["questions"]);
    assert!(team.run("mina", &extra).is_err());
}

#[test]
fn restoring_a_signed_log_cannot_add_a_second_owner_or_a_later_guest() {
    let extend = |team: &Team, as_role: &str| {
        let by = team.id("mina");
        let member = Member {
            principal: principal("ada"),
            person_key: TestKeys::public("Ada person"),
            display_name: "Ada".into(),
            handle: Handle::new("ada").unwrap(),
            role: role(as_role),
        };
        Command::ExtendLog {
            entry: Box::new(team.next_entry("mina", Change::Member { by, member })),
            device_certificate: None,
        }
    };
    let mut team = questions();
    let owner = extend(&team, "organization.owner");
    assert!(matches!(
        team.run("mina", &owner),
        Err(Refusal::InvalidEntry(_))
    ));
    team.add_to("Theo", "organization.member", &["questions"]);
    team.remove("mina", "Theo");
    let next = extend(&team, "organization.member");
    assert!(matches!(
        team.run("mina", &next),
        Err(Refusal::InvalidEntry(_))
    ));
    // A conventional team still accepts log recovery under the same name.
    let mut ordinary = Team::founded("mina");
    let owner = extend(&ordinary, "organization.owner");
    assert_eq!(ordinary.run("mina", &owner), Ok(Reply::Done));
}

#[test]
fn adding_the_restriction_keeps_device_presence_checks() {
    let mut team = questions();
    let link = invite(&team, "link", "organization.member", &["questions"]);
    assert!(matches!(
        team.run_attested("mina", Attested::No, &link),
        Err(Refusal::Denied(_))
    ));
}
