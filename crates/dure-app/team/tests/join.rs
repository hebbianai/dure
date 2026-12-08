//! Joining an organization: one invite, three frames, and an owner who
//! confirms.

mod support;

use dure_team::conversation::{Range, Visibility};
use dure_team::host::{
    Answer, Command, Effect, HostFacts, HostFrame, JoinerFrame, MAX_INVITE_CONVERSATIONS, Query,
    Refusal, Reply, Reveal,
};
use dure_team::id::{DeviceKind, LimitKind, PrincipalId, ResourceId, ResourceKind};
use dure_team::identity::{HostFingerprint, JoinCode, Member, Trust};
use dure_team::memory::LinkRefusal;
use dure_team::policy::{Attested, DenyReason, MAX_PAGE, PolicyFacts, Subject};
use dure_team::principal::{OrganizationKind, Standing};
use dure_team::resource::{ResourceRef, Scope};
use support::keys::TestKeys;
use support::member::{DAY, Joining, Team, newcomer, on_device, random, role, signed};
use support::world::{HARBOR, NOW, World, conversation, org, principal};

const MINUTE: i64 = 60 * 1_000;

fn reveal(frame: Reveal) -> JoinerFrame {
    JoinerFrame::Reveal(Box::new(frame))
}

fn everyone() -> Query {
    Query::Members {
        after: None,
        limit: 50,
    }
}

/// The fingerprint both apps pinned.
fn host() -> HostFingerprint {
    HostFingerprint::new([7; 32])
}

#[test]
fn someone_invited_joins_waits_and_is_confirmed() {
    let mut team = Team::founded("mina");
    team.channel("mina", "plans", Visibility::Private);
    team.channel("mina", "secrets", Visibility::Private);
    let theo = team.invite("Theo", "organization.member", &["plans"]);
    let challenge = team.join(&theo);

    // The joiner believes the host only as far as the owner signed, with the
    // key that came in the link.
    let invite_key = TestKeys::public(&theo.invite_key);
    let keys = TestKeys::default();
    let trust = Trust {
        organization: &org(HARBOR),
        owner_key: &team.owner_key(),
        keys: &keys,
    };
    assert!(challenge.holds(&trust, &invite_key));

    // Waiting, they reach nothing, and the members do not see them.
    assert_eq!(team.standing("Theo"), Some(Standing::Pending));
    assert_eq!(
        team.ask("Theo", &everyone()),
        Err(Refusal::Denied(DenyReason::Standing))
    );
    assert_eq!(team.members("mina").len(), 1);

    // Both apps come to the same six digits, each from what it knows.
    let waiting = team.waiting();
    assert_eq!(waiting.len(), 1);
    let hers = waiting[0]
        .code(&trust, &host(), &invite_key)
        .expect("a join of hers");
    let his = JoinCode::of(
        &host(),
        &org(HARBOR),
        &team.owner_key(),
        &theo.keys(),
        &challenge.random,
    );
    assert_eq!(hers, his);
    assert_eq!(waiting[0].handle.as_str(), "theo");

    assert_eq!(team.confirm("Theo"), Ok(Reply::Done));
    assert!(team.waiting().is_empty());
    assert_eq!(team.conversations("Theo"), [conversation("plans")]);
    assert!(team.post("Theo", "plans", "hello").is_ok());
    let members = team.members("Theo");
    let listed = members
        .iter()
        .find(|member| member.certificate.statement.principal == team.id("Theo"))
        .expect("listed");
    assert_eq!(trust.member(&listed.certificate), Ok(()));
    assert_eq!(
        listed.certificate.statement.role,
        role("organization.member")
    );
    assert_eq!(listed.devices[0].statement.device, team.device("Theo"));
}

/// Not even a list with nothing in it, whatever they ask.
#[test]
fn someone_who_waits_is_answered_nothing() {
    let mut team = Team::founded("mina");
    for id in ["acquisition", "layoffs"] {
        team.channel("mina", id, Visibility::Private);
    }
    team.channel("mina", "general", Visibility::Open);
    let eve = team.invite("eve", "organization.member", &["general"]);
    team.join(&eve);
    let general = || conversation("general");
    let organization = ResourceRef::new(
        Scope::Organization(org(HARBOR)),
        ResourceKind::new("organization").expect("valid"),
        ResourceId::of_organization(&org(HARBOR)),
    );
    let search = |conversation| Query::Search {
        text: "plans".to_string(),
        conversation,
        before: None,
        limit: 10,
    };
    let waits = Refusal::Denied(DenyReason::Standing);
    for query in [
        Query::Conversations {
            after: None,
            limit: 1,
        },
        everyone(),
        Query::PendingJoins {
            after: None,
            limit: 1,
        },
        Query::Timeline {
            conversation: general(),
            range: Range::Latest,
            limit: 1,
        },
        Query::Thread {
            conversation: general(),
            root: 1,
            range: Range::Latest,
            limit: 1,
        },
        search(None),
        search(Some(general())),
        Query::Notifications,
        Query::Granted {
            resource: organization,
        },
        Query::Watch { after: 0, limit: 1 },
        Query::Audit { after: 0, limit: 1 },
    ] {
        assert_eq!(team.ask("eve", &query), Err(waits.clone()), "{query:?}");
    }
    let join = Command::Join {
        conversation: general(),
    };
    for command in [join, team.leaving("eve"), team.refusal("eve")] {
        assert_eq!(team.run("eve", &command), Err(waits.clone()), "{command:?}");
    }
    // Confirmed, they are answered like anyone.
    assert_eq!(team.confirm("eve"), Ok(Reply::Done));
    assert_eq!(team.conversations("eve"), [general()]);
}

#[test]
fn someone_invited_to_view_only_views() {
    let mut team = Team::founded("mina");
    team.channel("mina", "plans", Visibility::Private);
    team.add_to("vera", "organization.viewer", &["plans"]);
    assert_eq!(team.conversations("vera"), [conversation("plans")]);
    assert_eq!(
        team.post("vera", "plans", "hello"),
        Err(Refusal::Denied(DenyReason::NoGrant))
    );
}

#[test]
fn an_invite_has_one_attempt() {
    let mut team = Team::founded("mina");
    let theo = team.invite("theo", "organization.member", &[]);
    let mut other = theo.clone();
    other.newcomer = newcomer("ada", "ada");
    other.random = random(99);
    // Whoever begins first has used it up, whether or not they go on.
    let challenge = team.challenge(&theo);
    for late in [&theo, &other] {
        assert_eq!(team.send(late, &late.commit()), Err(Refusal::InviteUsed));
    }
    let shown = reveal(theo.reveal(&challenge));
    assert!(matches!(
        team.send(&theo, &shown),
        Ok(HostFrame::Joined { .. })
    ));
    // Nor does it bring anyone a second time.
    assert_eq!(team.send(&theo, &shown), Err(Refusal::InviteUsed));
    assert_eq!(team.waiting().len(), 1);
}

/// The policy lets an invite join, by the one row it was given.
#[test]
fn an_invite_without_its_row_brings_nobody() {
    let mut team = Team::founded("mina");
    let theo = team.invite("theo", "organization.member", &[]);
    let invite = PrincipalId::of_invite(&theo.invite);
    let rows: Vec<_> = team
        .host
        .rows()
        .iter()
        .filter(|row| matches!(&row.subject, Subject::Principal { id } if id == &invite))
        .cloned()
        .collect();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].role, role("invite.join"));
    team.host.policy_facts().remove_row(&rows[0].id);
    assert_eq!(
        team.send(&theo, &theo.commit()),
        Err(Refusal::Denied(DenyReason::NoGrant))
    );
}

#[test]
fn an_invite_ends_with_its_time_at_every_step() {
    let after = NOW + DAY;
    let mut team = Team::founded("mina");
    let theo = team.invite("theo", "organization.member", &[]);
    assert_eq!(
        team.send_at(&theo, after, &theo.commit()),
        Err(Refusal::InviteExpired)
    );
    let challenge = team.challenge(&theo);
    let shown = reveal(theo.reveal(&challenge));
    assert_eq!(
        team.send_at(&theo, after, &shown),
        Err(Refusal::InviteExpired)
    );
    assert!(team.send_at(&theo, after - 1, &shown).is_ok());

    let ids = (challenge.principal, challenge.device);
    team.people.insert("theo".to_string(), ids);
    let certificate = Box::new(team.certificate("theo"));
    let confirm = Command::ConfirmMember { certificate };
    assert_eq!(
        team.run_at("mina", after, &confirm),
        Err(Refusal::InviteExpired)
    );
    assert_eq!(team.run_at("mina", after - 1, &confirm), Ok(Reply::Done));
    // A member does not end with the invite that brought them.
    let mut caller = team.caller("theo", Attested::No);
    caller.context.now_ms = NOW + 100 * DAY;
    assert!(team.host.ask(&team.policy, &caller, &everyone()).is_ok());
}

#[test]
fn the_third_frame_shows_what_the_first_one_fixed() {
    let changes: [&dyn Fn(&mut Joining); 3] = [
        &|joining| joining.newcomer.person_key = TestKeys::public("another person"),
        &|joining| joining.newcomer.device_key = TestKeys::public("another device"),
        &|joining| joining.random = random(99),
    ];
    for change in changes {
        let mut team = Team::founded("mina");
        let theo = team.invite("theo", "organization.member", &[]);
        let challenge = team.challenge(&theo);
        let mut changed = theo.clone();
        change(&mut changed);
        assert_eq!(
            team.send(&theo, &reveal(changed.reveal(&challenge))),
            Err(Refusal::CommitmentMismatch)
        );
        assert!(team.waiting().is_empty());
    }
    // Nor is anything shown that nothing was fixed for.
    let mut team = Team::founded("mina");
    let theo = team.invite("theo", "organization.member", &[]);
    let mut elsewhere = Team::founded("mina");
    let same = elsewhere.invite("theo", "organization.member", &[]);
    let challenge = elsewhere.challenge(&same);
    assert_eq!(
        team.send(&theo, &reveal(theo.reveal(&challenge))),
        Err(Refusal::CommitmentMismatch)
    );
}

#[test]
fn every_key_belongs_to_one_thing() {
    // The names of the two keys someone comes with. The invite's goes by
    // "invite 2" here: Rosa came with the first.
    let taken = [
        ("one key for both", "theo person", "theo person"),
        ("a member's person key", "mina person", "theo device"),
        ("a member's device key", "theo person", "mina device"),
        ("someone's who was removed", "rosa person", "theo device"),
        ("the invite's own", "theo person", "invite 2"),
    ];
    for (what, person, device) in taken {
        let mut team = Team::founded("mina");
        team.add("rosa", "organization.member");
        assert_eq!(team.run("mina", &team.removal("rosa")), Ok(Reply::Done));
        let mut theo = team.invite("theo", "organization.member", &[]);
        assert_eq!(theo.invite_key, "invite 2");
        theo.newcomer.person_key = TestKeys::public(person);
        theo.newcomer.device_key = TestKeys::public(device);
        let challenge = team.challenge(&theo);
        assert_eq!(
            team.send(&theo, &reveal(theo.reveal(&challenge))),
            Err(Refusal::KeyInUse),
            "{what}"
        );
    }
}

#[test]
fn a_joiner_proves_both_the_keys_they_show_and_the_link_they_have() {
    let mut team = Team::founded("mina");
    let theo = team.invite("theo", "organization.member", &[]);
    let challenge = team.challenge(&theo);
    let right = theo.reveal(&challenge);

    // Their device certified by someone else.
    let mut other = theo.clone();
    other.name = "ada".to_string();
    let certified_by_ada = Reveal {
        device_certificate: other.reveal(&challenge).device_certificate,
        ..right.clone()
    };
    assert_eq!(
        team.send(&theo, &reveal(certified_by_ada)),
        Err(Refusal::InvalidSignature("device_certificate".into()))
    );
    // A request the invite's key did not sign, and one about another name.
    let mut other = theo.clone();
    other.invite_key = "another invite".to_string();
    let no_link = other.reveal(&challenge).join_request;
    let mut other = theo.clone();
    other.newcomer.display_name = "Mina".to_string();
    let another_name = other.reveal(&challenge).join_request;
    for join_request in [no_link, another_name] {
        let shown = Reveal {
            join_request,
            ..right.clone()
        };
        assert_eq!(
            team.send(&theo, &reveal(shown)),
            Err(Refusal::InvalidSignature("join_request".into()))
        );
    }
    assert!(team.waiting().is_empty());
    assert!(team.send(&theo, &reveal(right)).is_ok());
}

#[test]
fn what_a_joiner_says_of_themselves_is_checked() {
    let mut team = Team::founded("mina");
    let mut unseen = team.invite("theo", "organization.member", &[]);
    unseen.newcomer.display_name = "Mina\u{2063}".to_string();
    let challenge = team.challenge(&unseen);
    assert_eq!(
        team.send(&unseen, &reveal(unseen.reveal(&challenge))),
        Err(Refusal::InvalidName("invisible_character".into()))
    );
    let mut backend = team.invite("ada", "organization.member", &[]);
    backend.newcomer.device_kind = DeviceKind::new("backend").expect("valid");
    let challenge = team.challenge(&backend);
    assert_eq!(
        team.send(&backend, &reveal(backend.reveal(&challenge))),
        Err(Refusal::Unsupported)
    );
    let unknown = JoinerFrame::Unsupported;
    assert_eq!(team.send(&backend, &unknown), Err(Refusal::Unsupported));
}

#[test]
fn two_people_of_one_name_have_two_handles() {
    let mut team = Team::founded("mina");
    for (name, handle) in [("first", "theo"), ("second", "theo-2"), ("third", "theo-3")] {
        let mut joining = team.invite(name, "organization.member", &[]);
        joining.newcomer.display_name = "Theo".to_string();
        team.join(&joining);
        assert_eq!(team.handle(name), handle);
        // One who waits holds theirs as well as one who is confirmed.
        if name == "first" {
            assert_eq!(team.confirm(name), Ok(Reply::Done));
        }
    }
}

#[test]
fn only_an_owner_who_is_there_invites() {
    let mut team = Team::founded("mina");
    team.add("theo", "organization.member");
    let invite = |team: &Team| Command::Invite {
        statement: team.invitation("a key", "organization.member", &[]),
    };
    let statement = invite(&team);
    assert_eq!(
        team.run("theo", &statement),
        Err(Refusal::Denied(DenyReason::NoGrant))
    );
    for (attested, reason) in [
        (Attested::No, DenyReason::NeedsAttestation),
        (Attested::Signed, DenyReason::NeedsPresence),
    ] {
        assert_eq!(
            team.run_attested("mina", attested, &statement),
            Err(Refusal::Denied(reason))
        );
    }
}

#[test]
fn an_invite_is_what_the_owner_signed_and_no_more_than_one_may_give() {
    let mut team = Team::founded("mina");
    let right = team.invitation("a key", "organization.member", &[]);
    let mut another_role = right.clone();
    another_role.statement.role = role("organization.viewer");
    let by_theo = signed(&org(HARBOR), "theo person", right.statement.clone());
    for statement in [another_role, by_theo] {
        assert_eq!(
            team.run("mina", &Command::Invite { statement }),
            Err(Refusal::InvalidSignature("invite".into()))
        );
    }

    let later = |ms: i64| (NOW + ms) as u64;
    let many: Vec<_> = (0..=MAX_INVITE_CONVERSATIONS)
        .map(|index| conversation(&format!("c-{index}")))
        .collect();
    let mut owner = right.statement.clone();
    owner.role = role("organization.owner");
    let mut elsewhere = right.statement.clone();
    elsewhere.role = role("conversation.member");
    let mut over = right.statement.clone();
    over.expires_at_ms = later(0);
    let mut long = right.statement.clone();
    long.expires_at_ms = later(DAY + MINUTE + 1);
    let mut never = right.statement.clone();
    never.expires_at_ms = u64::MAX;
    let mut everywhere = right.statement.clone();
    everywhere.conversations = many;
    for (statement, why) in [
        (owner, "role"),
        (elsewhere, "role"),
        (over, "expiry"),
        (long, "expiry"),
        (never, "expiry"),
        (everywhere, "conversations"),
    ] {
        let statement = team.signed_by_owner(statement);
        assert_eq!(
            team.run("mina", &Command::Invite { statement }),
            Err(Refusal::InvalidInvite(why.into()))
        );
    }
    // Two clocks may differ a little.
    let mut longest = right.statement.clone();
    longest.expires_at_ms = later(DAY + MINUTE);
    let statement = team.signed_by_owner(longest);
    let invited = team.run("mina", &Command::Invite { statement });
    assert!(matches!(invited, Ok(Reply::Invited { .. })), "{invited:?}");
}

#[test]
fn an_owner_invites_only_to_channels_they_could_add_someone_to() {
    let mut team = Team::founded("mina");
    team.add("theo", "organization.member");
    team.channel("theo", "his", Visibility::Private);
    team.channel("mina", "hers", Visibility::Open);
    // A private channel she is not in is as closed to her as one that does
    // not exist.
    for id in ["his", "nowhere"] {
        let statement = team.invitation("a key", "organization.member", &["hers", id]);
        assert_eq!(
            team.run("mina", &Command::Invite { statement }),
            Err(Refusal::Denied(DenyReason::NoGrant)),
            "{id}"
        );
    }
    // Nor is anyone invited into a direct conversation.
    let with = team.id("theo");
    team.run(
        "theo",
        &Command::Join {
            conversation: conversation("hers"),
        },
    )
    .expect("joined");
    let open = Command::OpenDm {
        with,
        via: conversation("hers"),
    };
    let Ok(Reply::Conversation { id }) = team.run("mina", &open) else {
        panic!("the direct conversation is opened");
    };
    let statement = team.invitation("a key", "organization.member", &[id.as_str()]);
    assert_eq!(
        team.run("mina", &Command::Invite { statement }),
        Err(Refusal::NotAChannel)
    );
}

#[test]
fn inviting_twice_with_one_key_makes_one_invite() {
    let mut team = Team::founded("mina");
    let statement = team.invitation("a key", "organization.member", &[]);
    let invite = Command::Invite {
        statement: statement.clone(),
    };
    let first = team.run("mina", &invite);
    assert!(matches!(first, Ok(Reply::Invited { .. })), "{first:?}");
    let written = team.host.written();
    assert_eq!(team.run("mina", &invite), first);
    assert_eq!(team.host.written(), written);

    // The same key for something else is a mistake.
    let mut other = statement.statement;
    other.role = role("organization.viewer");
    let statement = team.signed_by_owner(other);
    assert_eq!(
        team.run("mina", &Command::Invite { statement }),
        Err(Refusal::KeyInUse)
    );
    let mut persons = team.invitation("mina person", "organization.member", &[]);
    persons = team.signed_by_owner(persons.statement);
    assert_eq!(
        team.run("mina", &Command::Invite { statement: persons }),
        Err(Refusal::KeyInUse)
    );
}

#[test]
fn only_so_many_invites_are_open_at_once() {
    let mut team = Team::founded("mina");
    let invite = |team: &Team, index: usize| Command::Invite {
        statement: team.invitation(&format!("key {index}"), "organization.member", &[]),
    };
    let mut made = 0;
    let refused = loop {
        match team.run("mina", &invite(&team, made)) {
            Ok(_) => made += 1,
            Err(refusal) => break refusal,
        }
        assert!(made < 1_000, "never limited");
    };
    assert_eq!(made, 20);
    let limited = Refusal::Limited {
        limit: LimitKind::new("organization.invites").expect("valid"),
        digest: false,
        until_ms: None,
    };
    assert_eq!(refused, limited);

    // One that was used is open no more, and neither is one that ended.
    let mut team = Team::founded("mina");
    let theo = team.invite("theo", "organization.member", &[]);
    for index in 1..20 {
        team.run("mina", &invite(&team, index)).expect("invited");
    }
    assert_eq!(team.run("mina", &invite(&team, 20)), Err(limited));
    team.challenge(&theo);
    assert!(team.run("mina", &invite(&team, 20)).is_ok());
    let tomorrow = NOW + DAY;
    let mut next = team.invitation("key 21", "organization.member", &[]);
    next.statement.expires_at_ms += DAY as u64;
    let statement = team.signed_by_owner(next.statement);
    assert!(
        team.run_at("mina", tomorrow, &Command::Invite { statement })
            .is_ok()
    );
}

#[test]
fn a_confirmation_is_the_owners_word_on_exactly_who_waits() {
    let mut team = Team::founded("mina");
    let theo = team.invite("theo", "organization.member", &[]);
    team.join(&theo);
    let right = team.certificate("theo");
    let changes: [&dyn Fn(&mut Member); 5] = [
        // More than they were invited to be.
        &|member| member.role = role("organization.owner"),
        &|member| member.person_key = TestKeys::public("another person"),
        &|member| member.display_name = "Mina".to_string(),
        &|member| member.handle = dure_team::id::Handle::new("mina").expect("valid"),
        &|member| member.serial = 2,
    ];
    let mut wrong: Vec<_> = changes
        .iter()
        .map(|change| {
            let mut statement = right.statement.clone();
            change(&mut statement);
            team.signed_by_owner(statement)
        })
        .collect();
    wrong.push(signed(&org(HARBOR), "theo person", right.statement.clone()));
    for certificate in wrong {
        let certificate = Box::new(certificate);
        assert_eq!(
            team.run("mina", &Command::ConfirmMember { certificate }),
            Err(Refusal::InvalidSignature("member_certificate".into()))
        );
    }
    assert_eq!(team.standing("theo"), Some(Standing::Pending));

    let confirm = Command::ConfirmMember {
        certificate: Box::new(right),
    };
    assert_eq!(team.run("mina", &confirm), Ok(Reply::Done));
    let written = team.host.written();
    assert_eq!(team.run("mina", &confirm), Ok(Reply::Done));
    assert_eq!(team.host.written(), written);
}

#[test]
fn only_an_owner_who_is_there_reads_who_waits_and_confirms_them() {
    let mut team = Team::founded("mina");
    team.add("theo", "organization.member");
    let ada = team.invite("ada", "organization.member", &[]);
    team.join(&ada);
    let confirm = Command::ConfirmMember {
        certificate: Box::new(team.certificate("ada")),
    };
    for name in ["theo", "ada"] {
        let waiting = Query::PendingJoins {
            after: None,
            limit: 10,
        };
        let reason = if name == "ada" {
            DenyReason::Standing
        } else {
            DenyReason::NoGrant
        };
        assert_eq!(
            team.ask(name, &waiting),
            Err(Refusal::Denied(reason)),
            "{name}"
        );
        assert_eq!(
            team.run(name, &confirm),
            Err(Refusal::Denied(reason)),
            "{name}"
        );
    }
    for (attested, reason) in [
        (Attested::No, DenyReason::NeedsAttestation),
        (Attested::Signed, DenyReason::NeedsPresence),
    ] {
        assert_eq!(
            team.run_attested("mina", attested, &confirm),
            Err(Refusal::Denied(reason))
        );
    }
    let mut nobody = team.certificate("ada").statement;
    nobody.principal = principal("prn-nobody");
    let certificate = Box::new(team.signed_by_owner(nobody));
    assert_eq!(
        team.run("mina", &Command::ConfirmMember { certificate }),
        Err(Refusal::UnknownPrincipal)
    );
}

/// What an invite promised is given by whoever confirms, and only as far as
/// they still can.
#[test]
fn a_confirmed_member_enters_only_where_the_owner_still_adds_people() {
    let mut team = Team::founded("mina");
    team.add("theo", "organization.member");
    for id in ["plans", "design"] {
        team.channel("mina", id, Visibility::Private);
        let add = Command::AddMember {
            conversation: conversation(id),
            person: team.id("theo"),
        };
        assert_eq!(team.run("mina", &add), Ok(Reply::Done));
    }
    // One named twice is entered once.
    let ada = team.invite("ada", "organization.member", &["design", "plans", "design"]);
    team.join(&ada);
    let leave = Command::Leave {
        conversation: conversation("plans"),
    };
    assert_eq!(team.run("mina", &leave), Ok(Reply::Done));
    assert_eq!(team.confirm("ada"), Ok(Reply::Done));
    assert_eq!(team.conversations("ada"), [conversation("design")]);
    let design = ResourceRef::new(
        Scope::Organization(org(HARBOR)),
        ResourceKind::new("conversation").expect("valid"),
        conversation("design"),
    );
    assert_eq!(team.host.own_rows(&team.id("ada"), &design).len(), 1);
}

#[test]
fn someone_turned_away_is_told_so_until_their_invite_ends() {
    let mut team = Team::founded("mina");
    let theo = team.invite("theo", "organization.member", &[]);
    team.join(&theo);
    let confirm = Command::ConfirmMember {
        certificate: Box::new(team.certificate("theo")),
    };
    let outcome = team.decide("mina", &team.refusal("theo")).expect("refused");
    let closes = Effect::CloseConnections {
        devices: vec![team.device("theo")],
    };
    assert_eq!(outcome.effects, [closes]);
    assert_eq!(team.run("mina", &team.refusal("theo")), Ok(Reply::Done));
    assert!(team.waiting().is_empty());
    assert_eq!(team.run("mina", &confirm), Err(Refusal::NotInOrganization));

    // They are told, and nothing anyone signed says so: that would prove
    // something about a member.
    assert_eq!(team.ask("theo", &everyone()), Err(Refusal::JoinRefused));
    assert_eq!(
        team.run("theo", &team.leaving("theo")),
        Err(Refusal::JoinRefused)
    );
    assert!(team.host.departure(&team.id("theo")).is_none());
    assert_eq!(team.members("mina").len(), 1);

    // Refusing twice changes nothing, and the handle is free at once.
    let written = team.host.written();
    assert_eq!(team.run("mina", &team.refusal("theo")), Ok(Reply::Done));
    assert_eq!(team.host.written(), written);
    let mut next = team.invite("theo two", "organization.member", &[]);
    next.newcomer.display_name = "theo".to_string();
    team.join(&next);
    assert_eq!(team.handle("theo two"), "theo");

    let mut caller = team.caller("theo", Attested::No);
    caller.context.now_ms = NOW + DAY;
    assert_eq!(
        team.host.ask(&team.policy, &caller, &everyone()),
        Err(Refusal::Denied(DenyReason::UnknownPrincipal))
    );
}

#[test]
fn only_an_owner_who_is_there_turns_anyone_away() {
    let mut team = Team::founded("mina");
    team.add("theo", "organization.member");
    let ada = team.invite("ada", "organization.member", &[]);
    team.join(&ada);
    let refuse = team.refusal("ada");
    assert_eq!(
        team.run("theo", &refuse),
        Err(Refusal::Denied(DenyReason::NoGrant))
    );
    for (attested, reason) in [
        (Attested::No, DenyReason::NeedsAttestation),
        (Attested::Signed, DenyReason::NeedsPresence),
    ] {
        assert_eq!(
            team.run_attested("mina", attested, &refuse),
            Err(Refusal::Denied(reason))
        );
    }
    let nobody = Command::RefuseJoin {
        principal: principal("prn-nobody"),
    };
    assert_eq!(team.run("mina", &nobody), Err(Refusal::UnknownPrincipal));
    assert_eq!(team.standing("ada"), Some(Standing::Pending));
}

/// Someone who is a member is removed with a proof, and someone who only
/// waits is refused without one. Neither is done the other's way.
#[test]
fn a_member_is_not_refused_and_someone_who_waits_is_not_removed() {
    let mut team = Team::founded("mina");
    team.add("theo", "organization.member");
    let ada = team.invite("ada", "organization.member", &[]);
    team.join(&ada);
    for name in ["theo", "mina"] {
        assert_eq!(
            team.run("mina", &team.refusal(name)),
            Err(Refusal::AlreadyMember),
            "{name}"
        );
    }
    assert!(team.ask("theo", &everyone()).is_ok());
    assert_eq!(
        team.run("mina", &team.removal("ada")),
        Err(Refusal::NotInOrganization)
    );
    assert_eq!(team.standing("ada"), Some(Standing::Pending));
}

#[test]
fn someone_nobody_confirmed_is_forgotten_with_their_invite() {
    let mut team = Team::founded("mina");
    let theo = team.invite("theo", "organization.member", &[]);
    team.join(&theo);
    let ada = team.invite("ada", "organization.member", &[]);
    team.join(&ada);
    assert_eq!(team.run("mina", &team.refusal("ada")), Ok(Reply::Done));
    team.add("zoe", "organization.member");

    assert_eq!(team.host.forget(&team.policy, NOW + DAY - 1), 0);
    assert_eq!(team.host.forget(&team.policy, NOW + DAY), 2);
    for name in ["theo", "ada"] {
        assert_eq!(team.standing(name), None, "{name}");
        assert!(team.host.person(&team.id(name)).is_none(), "{name}");
        assert!(team.host.devices_of(&team.id(name), 10).is_empty());
        assert!(team.host.device_record(&team.device(name)).is_none());
    }
    // Whoever is a member stays, and so does the owner.
    assert_eq!(team.members("mina").len(), 2);
    assert_eq!(team.host.forget(&team.policy, NOW + 100 * DAY), 0);
}

/// However many still wait before them in the list.
#[test]
fn someone_out_of_time_is_forgotten_behind_everyone_who_is_not() {
    let mut team = Team::founded("mina");
    let many = MAX_PAGE + 1;
    for index in 0..many {
        let joining = team.invite(&format!("p{index}"), "organization.member", &[]);
        team.join(&joining);
    }
    // The last to come has the least time.
    let mut invitation = team.invitation("a short key", "organization.member", &[]);
    invitation.statement.expires_at_ms = (NOW + MINUTE) as u64;
    let statement = team.signed_by_owner(invitation.statement);
    let Ok(Reply::Invited { invite }) = team.run("mina", &Command::Invite { statement }) else {
        panic!("invited");
    };
    let last = Joining {
        name: "last".to_string(),
        newcomer: newcomer("last", "last"),
        invite,
        invite_key: "a short key".to_string(),
        random: random(7),
    };
    team.join(&last);
    assert!(team.id("last") > team.id(&format!("p{}", many - 1)));
    assert_eq!(team.host.forget(&team.policy, NOW + MINUTE), 1);
    assert!(team.host.person(&team.id("last")).is_none());

    // Everyone else goes with their own time, a bounded number at once
    // however the pages they are read in fall.
    let mut gone = 0;
    loop {
        let now = team.host.forget(&team.policy, NOW + DAY);
        assert!(now <= MAX_PAGE);
        if now == 0 {
            break;
        }
        gone += now;
    }
    assert_eq!(gone, many);
}

/// Someone who comes before that was done is not kept from the name.
#[test]
fn a_name_is_free_again_once_whoever_waited_under_it_ran_out_of_time() {
    let mut team = Team::founded("mina");
    let first = team.invite("first", "organization.member", &[]);
    let first = Joining {
        newcomer: newcomer("first", "Theo"),
        ..first
    };
    team.join(&first);
    let tomorrow = NOW + DAY;
    let mut invitation = team.invitation("tomorrow's key", "organization.member", &[]);
    invitation.statement.expires_at_ms += DAY as u64;
    let statement = team.signed_by_owner(invitation.statement);
    let Ok(Reply::Invited { invite }) =
        team.run_at("mina", tomorrow, &Command::Invite { statement })
    else {
        panic!("invited");
    };
    let second = Joining {
        name: "second".to_string(),
        newcomer: newcomer("second", "Theo"),
        invite,
        invite_key: "tomorrow's key".to_string(),
        random: random(7),
    };
    let Ok(HostFrame::Challenge(challenge)) = team.send_at(&second, tomorrow, &second.commit())
    else {
        panic!("answered");
    };
    let joined = team.send_at(&second, tomorrow, &reveal(second.reveal(&challenge)));
    let Ok(HostFrame::Joined { handle }) = joined else {
        panic!("{joined:?}");
    };
    assert_eq!(handle.as_str(), "theo");
    assert!(team.host.person(&team.id("first")).is_none());
}

/// The owner's app checks a join itself before it shows any digits: a host
/// that puts its own words in one is found out.
#[test]
fn a_host_cannot_put_another_join_in_the_place_of_the_one_invited() {
    let mut team = Team::founded("mina");
    let theo = team.invite("theo", "organization.member", &[]);
    let challenge = team.join(&theo);
    let keys = TestKeys::default();
    let organization = org(HARBOR);
    let owner_key = team.owner_key();
    let trust = Trust {
        organization: &organization,
        owner_key: &owner_key,
        keys: &keys,
    };
    let honest = team.waiting().remove(0);
    // The key of the invite, as her app wrote it down when it made it.
    let invite_key = TestKeys::public(&theo.invite_key);
    assert!(honest.code(&trust, &host(), &invite_key).is_some());

    // Keys of the host's own, with a request it signed as best it can.
    let mut replaced = honest.clone();
    replaced.request.statement.person_key = TestKeys::public("host person");
    let mut resigned = honest.clone();
    resigned.request = signed(
        &organization,
        "host invite",
        replaced.request.statement.clone(),
    );
    // A device the joiner did not certify, and one of someone else.
    let mut device = honest.clone();
    device.device_certificate = signed(
        &organization,
        "host person",
        honest.device_certificate.statement.clone(),
    );
    let mut foreign = honest.clone();
    foreign.device_certificate = signed(&organization, "theo person", {
        let mut certified = honest.device_certificate.statement.clone();
        certified.device_key = TestKeys::public("host device");
        certified
    });
    for (what, join) in [
        ("another key", replaced),
        ("a request of the host's", resigned),
        ("a device the joiner did not certify", device),
        ("another device than the one that asked", foreign),
    ] {
        assert_eq!(join.code(&trust, &host(), &invite_key), None, "{what}");
    }
    // Nor is it a join by an invite other than the one it says.
    let another = TestKeys::public("another invite");
    assert_eq!(honest.code(&trust, &host(), &another), None);

    // The joiner's app does the same with what the host answers it.
    assert!(challenge.holds(&trust, &invite_key));
    assert!(!challenge.holds(&trust, &another));
    let other_owner = Trust {
        owner_key: &TestKeys::public("host person"),
        ..trust
    };
    assert!(!challenge.holds(&other_owner, &invite_key));
    let mut not_owner = challenge.clone();
    not_owner.owner = team.members("mina").remove(0).certificate;
    not_owner.owner.statement.role = role("organization.member");
    not_owner.owner = team.signed_by_owner(not_owner.owner.statement);
    assert!(!not_owner.holds(&trust, &invite_key));
}

#[test]
fn a_personal_organization_takes_nobody_in_and_lets_nobody_out() {
    let mut personal = support::world::organization(
        "org-mina",
        OrganizationKind::Personal,
        &[("prn-mina", &["organization.owner", "organization.member"])],
    );
    let mut team = Team::founded("mina");
    let theo = team.invite("theo", "organization.member", &[]);
    team.join(&theo);
    let commands = [
        Command::Invite {
            statement: team.invitation("a key", "organization.member", &[]),
        },
        Command::ConfirmMember {
            certificate: Box::new(team.certificate("theo")),
        },
        team.refusal("theo"),
        team.removal("theo"),
        team.leaving("mina"),
        Command::Seal {
            owner_certificate: Box::new(team.members("mina").remove(0).certificate),
            device_certificate: Box::new(team.members("mina").remove(0).devices.remove(0)),
        },
    ];
    let mina = support::world::caller("prn-mina");
    let refused = Refusal::Denied(DenyReason::PersonalOrganization);
    let policy = team.policy.clone();
    for command in commands {
        assert_eq!(
            personal.run(&policy, &mina, &command),
            Err(refused.clone()),
            "{command:?}"
        );
    }
    let waiting = Query::PendingJoins {
        after: None,
        limit: 10,
    };
    assert_eq!(personal.ask(&policy, &mina, &waiting), Err(refused));
    assert_eq!(
        personal.join(&policy, &theo.invite, NOW, &theo.commit()),
        Err(Refusal::Denied(DenyReason::UnknownPrincipal))
    );
}

/// Who came, who went and who decided it is in the audit, and so is whoever
/// asks after they have no place here.
#[test]
fn every_change_of_who_is_here_is_recorded() {
    let mut team = Team::founded("mina");
    let theo = team.invite("theo", "organization.member", &[]);
    team.join(&theo);
    assert_eq!(team.confirm("theo"), Ok(Reply::Done));
    let ada = team.invite("ada", "organization.member", &[]);
    team.join(&ada);
    assert_eq!(team.run("mina", &team.refusal("ada")), Ok(Reply::Done));
    assert_eq!(team.run("mina", &team.removal("theo")), Ok(Reply::Done));
    team.add("zoe", "organization.member");
    assert_eq!(team.run("zoe", &team.leaving("zoe")), Ok(Reply::Done));
    // One with a proof, one without: both were told, and both are seen.
    for (name, told) in [("theo", "revoked"), ("ada", "refused")] {
        assert!(team.ask(name, &everyone()).is_err(), "{told}");
    }
    let recorded: Vec<(String, String, bool)> = team
        .host
        .audit()
        .into_iter()
        .map(|entry| {
            let who = team
                .people
                .iter()
                .find(|(_, (id, _))| id == &entry.record.principal)
                .map_or("nobody", |(name, _)| name.as_str());
            (
                who.to_string(),
                entry.record.action.to_string(),
                entry.record.denied.is_some(),
            )
        })
        .collect();
    let recorded: Vec<(&str, &str, bool)> = recorded
        .iter()
        .map(|(who, action, denied)| (who.as_str(), action.as_str(), *denied))
        .collect();
    assert_eq!(
        recorded,
        [
            ("mina", "organization.manage", false),
            ("mina", "member.invite", false),
            ("mina", "member.confirm", false),
            ("mina", "member.invite", false),
            ("mina", "member.confirm", false),
            ("mina", "member.revoke", false),
            ("mina", "member.invite", false),
            ("mina", "member.confirm", false),
            ("zoe", "organization.leave", false),
            ("theo", "organization.read", true),
            ("ada", "organization.read", true),
        ]
    );
}

/// Who is in an organization is for people to say. An agent says none of
/// it, not even for the owner it belongs to.
#[test]
fn no_agent_changes_who_is_in_an_organization() {
    let mut world = World::harbor();
    world.register("prn-mina", "lead", None);
    let mut team = Team::founded("mina");
    let theo = team.invite("theo", "organization.member", &[]);
    team.join(&theo);
    let mina = team.members("mina").remove(0);
    let denied = Refusal::Denied(DenyReason::NoGrant);
    for (command, refusal) in [
        (
            Command::Seal {
                owner_certificate: Box::new(mina.certificate),
                device_certificate: Box::new(mina.devices[0].clone()),
            },
            denied.clone(),
        ),
        (
            Command::Invite {
                statement: team.invitation("a key", "organization.member", &[]),
            },
            denied.clone(),
        ),
        (
            Command::ConfirmMember {
                certificate: Box::new(team.certificate("theo")),
            },
            denied.clone(),
        ),
        (team.refusal("theo"), denied.clone()),
        (team.removal("theo"), denied),
        (team.leaving("mina"), Refusal::PersonOnly),
    ] {
        assert_eq!(
            world.as_agent("prn-mina", "lead", NOW, command.clone()),
            Err(LinkRefusal::Host(refusal)),
            "{command:?}"
        );
    }
}

#[test]
fn the_members_are_read_a_page_at_a_time_by_whoever_is_in_the_organization() {
    let mut team = Team::founded("mina");
    for name in ["theo", "vera", "zoe"] {
        let as_role = if name == "vera" {
            "organization.viewer"
        } else {
            "organization.member"
        };
        team.add(name, as_role);
    }
    let waiting = team.invite("ada", "organization.member", &[]);
    team.join(&waiting);

    // No page is empty for being asked to be, nor longer than any may be.
    for (limit, shown) in [(0, 1), (usize::MAX, 4)] {
        let query = Query::Members { after: None, limit };
        let Ok(Answer::Members(page)) = team.ask("vera", &query) else {
            panic!("a page of {limit}");
        };
        assert_eq!(page.members.len(), shown);
    }

    let mut seen = Vec::new();
    let mut after = None;
    loop {
        let query = Query::Members { after, limit: 2 };
        let Ok(Answer::Members(page)) = team.ask("vera", &query) else {
            panic!("a viewer reads who the members are");
        };
        assert!(page.members.len() <= 2);
        seen.extend(
            page.members
                .iter()
                .map(|member| member.certificate.statement.principal.clone()),
        );
        match page.next {
            Some(next) => after = Some(next),
            None => break,
        }
    }
    let mut expected: Vec<_> = ["mina", "theo", "vera", "zoe"]
        .iter()
        .map(|name| team.id(name))
        .collect();
    expected.sort();
    assert_eq!(seen, expected);

    let stranger = on_device(&principal("prn-nobody"), &team.device("mina"), Attested::No);
    assert_eq!(
        team.host.ask(&team.policy, &stranger, &everyone()),
        Err(Refusal::Denied(DenyReason::UnknownPrincipal))
    );
}
