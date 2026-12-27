//! Joining an organization: an invite, three frames with the host, two steps
//! between the two apps, and an owner who confirms.

mod support;

use dure_team::conversation::{Range, Visibility};
use dure_team::host::{
    Answer, Command, Disk, Effect, HostFacts, HostFrame, JoinerFrame, MAX_INVITE_CONVERSATIONS,
    Query, Refusal, Reply, RequestFrame,
};
use dure_team::id::{DeviceKind, KeystoreClass, LimitKind, PrincipalId, ResourceId, ResourceKind};
use dure_team::identity::{
    Change, CommittedJoin, Invitation, JoinAnswer, LogEntry, Member, Membership,
};
use dure_team::member::MAX_INVITE_HELLOS;
use dure_team::memory::LinkRefusal;
use dure_team::policy::{Attested, DenyReason, MAX_PAGE, PolicyFacts, Subject};
use dure_team::principal::{OrganizationKind, Standing};
use dure_team::resource::{ResourceRef, Scope};
use support::keys::TestKeys;
use support::member::{DAY, Joining, Team, newcomer, on_device, random, role, signed};
use support::world::{HARBOR, NOW, World, conversation, org, principal};

const MINUTE: i64 = 60 * 1_000;

fn request(frame: RequestFrame) -> JoinerFrame {
    JoinerFrame::Request(Box::new(frame))
}

fn members() -> Query {
    Query::Members {
        after: 0,
        superseded_after: 0,
        limit: 50,
    }
}

fn harbor() -> ResourceRef {
    ResourceRef::new(
        Scope::Organization(org(HARBOR)),
        ResourceKind::new("organization").expect("valid"),
        ResourceId::of_organization(&org(HARBOR)),
    )
}

#[test]
fn someone_invited_joins_compares_a_code_and_is_confirmed() {
    let mut team = Team::founded("mina");
    team.channel("mina", "plans", Visibility::Private);
    team.channel("mina", "secrets", Visibility::Private);
    let theo = team.invite("Theo", "organization.member", &["plans"]);
    let challenge = team.ask_to_join(&theo);

    // Waiting, they are greeted, and hear nothing of who the members are.
    assert_eq!(team.standing("Theo"), Some(Standing::Pending));
    let hello = team.hello("Theo").expect("greeted");
    assert_eq!(hello.you.standing, Standing::Pending);
    assert_eq!(hello.you.principal, team.id("Theo"));
    assert_eq!(hello.you.device, team.device("Theo"));
    assert_eq!(hello.join, None);
    assert_eq!(hello.certificate, None);
    assert_eq!(
        team.ask("Theo", &members()),
        Err(Refusal::Denied(DenyReason::Standing))
    );

    // Both apps come to the same six digits, each from what it knows.
    let code = team.meet("mina", &theo, &challenge);
    assert_eq!(code.to_string().len(), 6);
    assert_eq!(team.waiting_join("mina", "Theo").handle.as_str(), "theo");

    assert_eq!(team.confirm("mina", "Theo"), []);
    assert!(team.waiting("mina").is_empty());
    assert_eq!(team.conversations("Theo"), [conversation("plans")]);
    assert!(team.post("Theo", "plans", "hello").is_ok());

    // Their own app is told with an owner's word, which is in the log.
    let hello = team.hello("Theo").expect("greeted");
    assert_eq!(hello.you.standing, Standing::Active);
    assert_eq!(hello.organization.name, "Harbor");
    assert_eq!(hello.organization.id, org(HARBOR));
    assert_eq!(hello.join, None);
    assert_eq!(hello.log, 2);
    let certificate = hello.certificate.expect("certified");
    let log = team.log_read_by("Theo");
    assert_eq!(certificate.hash(&org(HARBOR)), log.hash_at(2));
    let theo = log.person(&team.id("Theo")).expect("in the log");
    assert!(theo.is_in());
    assert_eq!(theo.member.role, role("organization.member"));
}

/// What a pending device is told is the route the host keeps, and what the
/// host speaks.
#[test]
fn a_hello_says_how_the_host_is_reached_and_what_it_speaks() {
    let team = Team::founded("mina");
    let hello = team.hello("mina").expect("greeted");
    assert_eq!(hello.host, team.host.route().clone());
    for feature in ["signatures.v1", "members.v1", "join.v1"] {
        assert!(
            hello.features.iter().any(|spoken| spoken == feature),
            "{feature}"
        );
    }
    // What nothing here does yet is not promised.
    for feature in ["agents.v1", "files.v1"] {
        assert!(
            !hello.features.iter().any(|spoken| spoken == feature),
            "{feature}"
        );
    }
    // On another person's device nobody is greeted.
    let mut caller = team.caller("mina", Attested::No);
    caller.device = None;
    assert_eq!(
        team.host.ask(&team.policy, &caller, &Query::Hello),
        Err(Refusal::Denied(DenyReason::Device))
    );
}

/// Not even a list with nothing in it, whatever they ask.
#[test]
fn someone_who_waits_is_answered_hello_and_their_reveal_and_nothing_else() {
    let mut team = Team::founded("mina");
    team.channel("mina", "acquisition", Visibility::Private);
    team.channel("mina", "general", Visibility::Open);
    let eve = team.invite("eve", "organization.member", &["general"]);
    team.ask_to_join(&eve);
    let general = || conversation("general");
    let search = |conversation| Query::Search {
        text: "plans".to_string(),
        kinds: Vec::new(),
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
        members(),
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
        Query::Messages {
            conversation: general(),
            range: Range::Latest,
            limit: 1,
        },
        search(None),
        search(Some(general())),
        Query::Notifications,
        Query::Granted { resource: harbor() },
        Query::Watch {
            cursor: None,
            limit: 1,
        },
        Query::Audit { after: 0, limit: 1 },
    ] {
        assert_eq!(team.ask("eve", &query), Err(waits.clone()), "{query:?}");
    }
    let join = Command::Join {
        conversation: general(),
    };
    let extend = Command::ExtendLog {
        entry: Box::new(team.certificate("mina", "eve")),
        device_certificate: None,
    };
    let keep = Command::KeepSuperseded {
        entry: Box::new(team.certificate("mina", "eve")),
    };
    let unknown = Command::Unsupported;
    for command in [
        join,
        team.leaving("eve"),
        team.refusal("eve"),
        extend,
        keep,
        unknown,
    ] {
        assert_eq!(team.run("eve", &command), Err(waits.clone()), "{command:?}");
    }
    assert!(team.hello("eve").is_ok());

    // Confirmed, they are answered like anyone.
    team.confirm("mina", "eve");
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

// ---- the invite

#[test]
fn an_invite_is_spent_by_the_first_frame() {
    let mut team = Team::founded("mina");
    let theo = team.invite("theo", "organization.member", &[]);
    let mut other = theo.clone();
    other.newcomer = newcomer("ada", "ada");
    other.random = random(99);
    // Whoever begins first has spent it, whether or not they go on.
    let challenge = team.challenge(&theo);
    for late in [&theo, &other] {
        assert_eq!(team.send(late, &late.commit()), Err(Refusal::InviteUsed));
    }
    assert_eq!(
        team.host.opened(&team.policy, &theo.invite, NOW),
        Err(Refusal::InviteUsed)
    );
    let asks = request(theo.request(&challenge));
    assert!(matches!(
        team.send(&theo, &asks),
        Ok(HostFrame::Joined { .. })
    ));
    // Nor does it bring anyone a second time.
    assert_eq!(team.send(&theo, &asks), Err(Refusal::InviteUsed));
    assert_eq!(team.waiting("mina").len(), 1);
}

#[test]
fn an_invite_is_spent_by_its_tenth_hello() {
    let mut team = Team::founded("mina");
    let theo = team.invite("theo", "organization.member", &[]);
    let ada = team.invite("ada", "organization.member", &[]);
    for _ in 0..MAX_INVITE_HELLOS {
        assert_eq!(team.host.opened(&team.policy, &theo.invite, NOW), Ok(()));
    }
    assert_eq!(
        team.host.opened(&team.policy, &theo.invite, NOW),
        Err(Refusal::InviteUsed)
    );
    // The connection its tenth hello opened may still go on. Another invite
    // is none the worse.
    assert!(team.send(&theo, &theo.commit()).is_ok());
    assert_eq!(team.host.opened(&team.policy, &ada.invite, NOW), Ok(()));
}

#[test]
fn an_invite_is_spent_when_its_maker_cancels_it() {
    let mut team = Team::founded("mina");
    team.add("ada", "organization.owner");
    let theo = team.invite("theo", "organization.member", &[]);
    let cancel = |key: &str| Command::CancelInvite {
        key: TestKeys::public(key),
    };
    let theirs = cancel(&theo.invite_key);
    // Another owner has no say in it, and neither has who is not there.
    assert_eq!(team.run("ada", &theirs), Err(Refusal::UnknownInvite));
    assert_eq!(
        team.run_attested("mina", Attested::Signed, &theirs),
        Err(Refusal::Denied(DenyReason::NeedsPresence))
    );
    assert_eq!(
        team.run("mina", &cancel("no invite")),
        Err(Refusal::UnknownInvite)
    );
    assert_eq!(team.run("mina", &theirs), Ok(Reply::Done));
    assert_eq!(
        team.host.opened(&team.policy, &theo.invite, NOW),
        Err(Refusal::InviteUsed)
    );
    assert_eq!(team.send(&theo, &theo.commit()), Err(Refusal::InviteUsed));
    let written = team.host.written();
    assert_eq!(team.run("mina", &theirs), Ok(Reply::Done));
    assert_eq!(team.host.written(), written);

    // Once a join was begun with it, it is spent already. Whoever joins is
    // hers to refuse.
    let zoe = team.invite("zoe", "organization.member", &[]);
    let challenge = team.challenge(&zoe);
    let written = team.host.written();
    assert_eq!(team.run("mina", &cancel(&zoe.invite_key)), Ok(Reply::Done));
    assert_eq!(team.host.written(), written);
    let asks = request(zoe.request(&challenge));
    assert!(team.send(&zoe, &asks).is_ok());
}

#[test]
fn an_invite_goes_with_the_owner_who_made_it() {
    let mut team = Team::founded("mina");
    team.add("ada", "organization.owner");
    let theo = team.invite_by("ada", "theo", "organization.member", &[]);
    let zoe = team.invite_by("ada", "zoe", "organization.member", &[]);
    let challenge = team.challenge(&zoe);
    for index in 2..20 {
        team.invite_by("ada", &format!("p{index}"), "organization.member", &[]);
    }
    team.remove("mina", "ada");
    assert_eq!(
        team.host.opened(&team.policy, &theo.invite, NOW),
        Err(Refusal::InviteUsed)
    );
    assert_eq!(team.send(&theo, &theo.commit()), Err(Refusal::InviteUsed));
    let asks = request(zoe.request(&challenge));
    assert_eq!(team.send(&zoe, &asks), Err(Refusal::InviteUsed));
    // Nor do they keep the owner who stays from inviting.
    for index in 0..20 {
        team.invite(&format!("q{index}"), "organization.member", &[]);
    }
}

/// Making one and taking it back could go on for ever, and each is in the
/// audit. Taking one back is never refused for it.
#[test]
fn an_owner_makes_only_so_many_invites_in_a_while() {
    let mut team = Team::founded("mina");
    let cancel = |index: usize| Command::CancelInvite {
        key: TestKeys::public(&format!("key {index}")),
    };
    let mut made = 0;
    let refused = loop {
        let key = format!("key {made}");
        let statement = team.invitation("mina", &key, "organization.member", &[]);
        if let Err(refusal) = team.run("mina", &Command::Invite { statement }) {
            break refusal;
        }
        if made > 0 {
            assert_eq!(team.run("mina", &cancel(made - 1)), Ok(Reply::Done));
        }
        made += 1;
        assert!(made < 1_000, "never limited");
    };
    assert!(matches!(
        refused,
        Refusal::Limited { limit, until_ms: Some(_), .. } if limit.as_str() == "member.changes"
    ));
    let written = team.host.written();
    assert_eq!(team.run("mina", &cancel(made - 1)), Ok(Reply::Done));
    assert!(team.host.written() > written);
}

#[test]
fn an_invite_ends_with_its_time_at_every_step() {
    let after = NOW + DAY;
    let mut team = Team::founded("mina");
    let theo = team.invite("theo", "organization.member", &[]);
    assert_eq!(
        team.host.opened(&team.policy, &theo.invite, after),
        Err(Refusal::InviteExpired)
    );
    assert_eq!(
        team.send_at(&theo, after, &theo.commit()),
        Err(Refusal::InviteExpired)
    );
    let challenge = team.challenge(&theo);
    let asks = request(theo.request(&challenge));
    assert_eq!(
        team.send_at(&theo, after, &asks),
        Err(Refusal::InviteExpired)
    );
    assert!(team.send_at(&theo, after - 1, &asks).is_ok());
    let ids = (challenge.principal, challenge.device);
    team.people.insert("theo".to_string(), ids);
    let answering = team.answering("mina", "theo");
    let confirming = team.confirming("mina", "theo");
    for command in [&answering, &confirming] {
        assert_eq!(
            team.run_at("mina", after, command),
            Err(Refusal::InviteExpired),
            "{command:?}"
        );
    }
    assert_eq!(team.run_at("mina", after - 1, &answering), Ok(Reply::Done));
    assert!(team.run_at("mina", after - 1, &confirming).is_ok());
    // A member does not end with the invite that brought them.
    assert!(team.ask_at("theo", NOW + 100 * DAY, &members()).is_ok());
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
fn only_an_owner_who_is_there_invites() {
    let mut team = Team::founded("mina");
    team.add("theo", "organization.member");
    let invite = Command::Invite {
        statement: team.invitation("mina", "a key", "organization.member", &[]),
    };
    assert_eq!(
        team.run("theo", &invite),
        Err(Refusal::Denied(DenyReason::NoGrant))
    );
    for (attested, reason) in [
        (Attested::No, DenyReason::NeedsAttestation),
        (Attested::Signed, DenyReason::NeedsPresence),
    ] {
        assert_eq!(
            team.run_attested("mina", attested, &invite),
            Err(Refusal::Denied(reason))
        );
    }
}

#[test]
fn an_invite_is_what_its_sender_signed_and_gives_no_more_than_one_may() {
    let mut team = Team::founded("mina");
    team.add("ada", "organization.owner");
    let right = team.invitation("mina", "a key", "organization.member", &[]);
    let mut another_role = right.clone();
    another_role.statement.role = role("organization.viewer");
    let by_theo = signed(&org(HARBOR), "theo person", right.statement.clone());
    // Another owner's word, sent by Mina, is theirs to send.
    let by_ada = team.invitation("ada", "a key", "organization.member", &[]);
    for statement in [another_role, by_theo, by_ada] {
        assert_eq!(
            team.run("mina", &Command::Invite { statement }),
            Err(Refusal::InvalidSignature("invite".into()))
        );
    }

    // Channels she could each bring someone into.
    let many: Vec<ResourceId> = (0..=MAX_INVITE_CONVERSATIONS)
        .map(|index| {
            let id = format!("c-{index}");
            team.channel("mina", &id, Visibility::Private);
            conversation(&id)
        })
        .collect();
    let later = |ms: i64| (NOW + ms) as u64;
    let with = |change: &dyn Fn(&mut Invitation)| {
        let mut invitation = right.statement.clone();
        change(&mut invitation);
        team.sign_invitation("mina", invitation)
    };
    let wrong = [
        (with(&|it| it.role = role("conversation.member")), "role"),
        (with(&|it| it.role = role("invite.join")), "role"),
        (with(&|it| it.expires_at_ms = later(0)), "expiry"),
        (
            with(&|it| it.expires_at_ms = later(DAY + MINUTE + 1)),
            "expiry",
        ),
        (with(&|it| it.expires_at_ms = u64::MAX), "expiry"),
        (with(&|it| it.conversations = many.clone()), "conversations"),
    ];
    let most = with(&|it| it.conversations = many[1..].to_vec());
    // Two clocks may differ a little.
    let longest = with(&|it| it.expires_at_ms = later(DAY + MINUTE));
    for (statement, why) in wrong {
        assert_eq!(
            team.run("mina", &Command::Invite { statement }),
            Err(Refusal::InvalidInvite(why.into()))
        );
    }
    for statement in [longest, most] {
        let mut statement = statement;
        statement.statement.key = TestKeys::public(&format!("key {}", team.next()));
        let statement = team.sign_invitation("mina", statement.statement);
        let invited = team.run("mina", &Command::Invite { statement });
        assert!(matches!(invited, Ok(Reply::Invited { .. })), "{invited:?}");
    }
}

/// The same answer whether a conversation is closed to the inviter or does
/// not exist.
#[test]
fn an_owner_invites_only_where_they_could_bring_someone() {
    let mut team = Team::founded("mina");
    team.add("theo", "organization.member");
    team.channel("theo", "his", Visibility::Private);
    team.channel("theo", "open", Visibility::Open);
    team.channel("mina", "hers", Visibility::Private);
    let open = Command::Join {
        conversation: conversation("open"),
    };
    assert_eq!(team.run("mina", &open), Ok(Reply::Done));
    let dm = Command::OpenDm {
        with: team.id("theo"),
        via: Some(conversation("open")),
    };
    let Ok(Reply::Conversation { id: dm }) = team.run("mina", &dm) else {
        panic!("the direct conversation is opened");
    };
    let leave = Command::Leave {
        conversation: conversation("open"),
    };
    assert_eq!(team.run("mina", &leave), Ok(Reply::Done));
    for id in ["his", "nowhere", dm.as_str()] {
        let statement = team.invitation("mina", "a key", "organization.member", &["hers", id]);
        assert_eq!(
            team.run("mina", &Command::Invite { statement }),
            Err(Refusal::InvalidInvite("conversations".into())),
            "{id}"
        );
    }
    // An open channel is open to whoever comes, in it or not.
    let to = ["hers", "open"];
    let statement = team.invitation("mina", "a key", "organization.member", &to);
    let invited = team.run("mina", &Command::Invite { statement });
    assert!(matches!(invited, Ok(Reply::Invited { .. })), "{invited:?}");
}

#[test]
fn inviting_twice_with_one_key_makes_one_invite() {
    let mut team = Team::founded("mina");
    let statement = team.invitation("mina", "a key", "organization.member", &[]);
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
    let statement = team.sign_invitation("mina", other);
    assert_eq!(
        team.run("mina", &Command::Invite { statement }),
        Err(Refusal::KeyInUse)
    );
    for taken in ["mina person", "mina device"] {
        let statement = team.invitation("mina", taken, "organization.member", &[]);
        assert_eq!(
            team.run("mina", &Command::Invite { statement }),
            Err(Refusal::KeyInUse),
            "{taken}"
        );
    }
}

#[test]
fn only_so_many_invites_are_open_at_once() {
    let mut team = Team::founded("mina");
    let invite = |team: &Team, index: usize| Command::Invite {
        statement: team.invitation("mina", &format!("key {index}"), "organization.member", &[]),
    };
    let limited = Refusal::Limited {
        limit: LimitKind::new("organization.invites").expect("valid"),
        digest: false,
        until_ms: None,
    };
    let theo = team.invite("theo", "organization.member", &[]);
    for index in 1..20 {
        let more = invite(&team, index);
        team.run("mina", &more).expect("invited");
    }
    let one_more = invite(&team, 20);
    assert_eq!(team.run("mina", &one_more), Err(limited.clone()));
    // One that was spent is open no more: used, tried too often, cancelled,
    // or past its time.
    team.challenge(&theo);
    assert!(team.run("mina", &one_more).is_ok());
    let one_more = invite(&team, 21);
    assert_eq!(team.run("mina", &one_more), Err(limited.clone()));
    let tried = team
        .host
        .invite_by_key(&TestKeys::public("key 2"))
        .expect("an invite");
    for _ in 0..MAX_INVITE_HELLOS {
        assert_eq!(team.host.opened(&team.policy, &tried.id, NOW), Ok(()));
    }
    assert!(team.run("mina", &one_more).is_ok());
    let one_more = invite(&team, 22);
    assert_eq!(team.run("mina", &one_more), Err(limited));
    let cancel = Command::CancelInvite {
        key: TestKeys::public("key 1"),
    };
    assert_eq!(team.run("mina", &cancel), Ok(Reply::Done));
    assert!(team.run("mina", &one_more).is_ok());
    let mut tomorrow = team.invitation("mina", "key 23", "organization.member", &[]);
    tomorrow.statement.expires_at_ms += DAY as u64;
    let statement = team.sign_invitation("mina", tomorrow.statement);
    assert!(
        team.run_at("mina", NOW + DAY, &Command::Invite { statement })
            .is_ok()
    );
}

// ---- the three frames

#[test]
fn every_key_belongs_to_one_thing() {
    // The names of the two keys someone comes with. The invite's goes by
    // "invite 3" here: Rosa came with the first.
    let taken = [
        ("one key for both", "theo person", "theo person"),
        ("a member's person key", "mina person", "theo device"),
        ("a member's device key", "theo person", "mina device"),
        ("someone's who was removed", "rosa person", "theo device"),
        ("the invite's own", "theo person", "invite 3"),
    ];
    for (what, person, device) in taken {
        let mut team = Team::founded("mina");
        team.add("rosa", "organization.member");
        team.remove("mina", "rosa");
        let mut theo = team.invite("theo", "organization.member", &[]);
        assert_eq!(theo.invite_key, "invite 3");
        theo.newcomer.person_key = TestKeys::public(person);
        theo.newcomer.device_key = TestKeys::public(device);
        let challenge = team.challenge(&theo);
        assert_eq!(
            team.send(&theo, &request(theo.request(&challenge))),
            Err(Refusal::KeyInUse),
            "{what}"
        );
    }
}

/// Whoever waits has their keys as a member has.
#[test]
fn a_key_of_someone_who_waits_is_in_use() {
    let mut team = Team::founded("mina");
    let ada = team.invite("ada", "organization.member", &[]);
    team.ask_to_join(&ada);
    let mut theo = team.invite("theo", "organization.member", &[]);
    theo.newcomer.device_key = TestKeys::public("ada device");
    let challenge = team.challenge(&theo);
    assert_eq!(
        team.send(&theo, &request(theo.request(&challenge))),
        Err(Refusal::KeyInUse)
    );
}

#[test]
fn a_joiner_proves_both_the_keys_they_show_and_the_link_they_have() {
    let mut team = Team::founded("mina");
    let theo = team.invite("theo", "organization.member", &[]);
    // Nothing is asked before anything was committed to.
    let mut elsewhere = Team::founded("mina");
    let same = elsewhere.invite("theo", "organization.member", &[]);
    let early = theo.request(&elsewhere.challenge(&same));
    assert_eq!(
        team.send(&theo, &request(early)),
        Err(Refusal::CommitmentMismatch)
    );

    let challenge = team.challenge(&theo);
    let right = theo.request(&challenge);
    // Their device certified by someone else.
    let mut other = theo.clone();
    other.name = "ada".to_string();
    let certified_by_ada = RequestFrame {
        device_certificate: other.request(&challenge).device_certificate,
        ..right.clone()
    };
    assert_eq!(
        team.send(&theo, &request(certified_by_ada)),
        Err(Refusal::InvalidSignature("device_certificate".into()))
    );
    // A request the invite's key did not sign, and one about another name.
    let mut other = theo.clone();
    other.invite_key = "another invite".to_string();
    let no_link = other.request(&challenge).join_request;
    let mut other = theo.clone();
    other.newcomer.display_name = "Mina".to_string();
    let another_name = other.request(&challenge).join_request;
    for join_request in [no_link, another_name] {
        let shown = RequestFrame {
            join_request,
            ..right.clone()
        };
        assert_eq!(
            team.send(&theo, &request(shown)),
            Err(Refusal::InvalidSignature("join_request".into()))
        );
    }
    // Who signed it is asked before what it says.
    let mut unseen = right.clone();
    unseen.joiner.display_name = "\u{2063}".to_string();
    assert_eq!(
        team.send(&theo, &request(unseen)),
        Err(Refusal::InvalidSignature("join_request".into()))
    );
    assert!(team.waiting("mina").is_empty());
    assert!(team.send(&theo, &request(right)).is_ok());
}

#[test]
fn what_a_joiner_says_of_themselves_is_checked() {
    let mut team = Team::founded("mina");
    let mut unseen = team.invite("theo", "organization.member", &[]);
    unseen.newcomer.display_name = "Mina\u{2063}".to_string();
    let challenge = team.challenge(&unseen);
    assert_eq!(
        team.send(&unseen, &request(unseen.request(&challenge))),
        Err(Refusal::InvalidName("invisible_character".into()))
    );
    let mut backend = team.invite("ada", "organization.member", &[]);
    backend.newcomer.device_kind = DeviceKind::new("backend").expect("valid");
    let challenge = team.challenge(&backend);
    assert_eq!(
        team.send(&backend, &request(backend.request(&challenge))),
        Err(Refusal::Unsupported)
    );
    let unknown = JoinerFrame::Unsupported;
    assert_eq!(team.send(&backend, &unknown), Err(Refusal::Unsupported));
}

/// The joiner sees who leads from the key in their link to whoever invited
/// them, however many owners made one another.
#[test]
fn a_joiner_is_shown_how_the_inviter_came_to_be_an_owner() {
    let mut team = Team::founded("mina");
    team.add("theo", "organization.member");
    team.add("ada", "organization.owner");
    // Ada makes Bea an owner, and Bea invites.
    let bea = team.invite_by("ada", "bea", "organization.owner", &[]);
    let challenge = team.ask_to_join(&bea);
    team.meet("ada", &bea, &challenge);
    team.confirm("ada", "bea");
    let zoe = team.invite_by("bea", "zoe", "organization.member", &[]);
    let challenge = team.ask_to_join(&zoe);
    let named: Vec<PrincipalId> = challenge
        .owners
        .iter()
        .map(|entry| match &entry.statement.change {
            Change::Member { member, .. } => member.principal.clone(),
            other => panic!("{other:?}"),
        })
        .collect();
    assert_eq!(named, [team.id("mina"), team.id("ada"), team.id("bea")]);
    // `meet` checks them as the joiner's app does.
    team.meet("bea", &zoe, &challenge);
    team.confirm("bea", "zoe");
    assert!(team.log().person(&team.id("zoe")).is_some());
}

#[test]
fn two_people_of_one_name_have_two_handles() {
    let mut team = Team::founded("mina");
    for (name, handle) in [("first", "theo"), ("second", "theo-2"), ("third", "theo-3")] {
        let mut joining = team.invite(name, "organization.member", &[]);
        joining.newcomer.display_name = "Theo".to_string();
        team.ask_to_join(&joining);
        assert_eq!(team.handle(name), handle);
        // One who waits holds theirs as well as one who is confirmed.
        if name == "first" {
            team.confirm("mina", name);
        }
    }
}

// ---- the two steps between the two apps

#[test]
fn only_the_owner_who_invited_answers_on_a_device_of_theirs_and_once() {
    let mut team = Team::founded("mina");
    team.add("ada", "organization.owner");
    team.add("zoe", "organization.member");
    let theo = team.invite("theo", "organization.member", &[]);
    team.ask_to_join(&theo);
    // Another owner neither sees the join nor answers it.
    assert!(team.waiting("ada").is_empty());
    let right = team.answering("mina", "theo");
    assert_eq!(team.run("ada", &right), Err(Refusal::UnknownPrincipal));
    assert_eq!(
        team.run("zoe", &right),
        Err(Refusal::Denied(DenyReason::NoGrant))
    );
    // It admits nobody, so it needs the device's word and nobody there.
    assert_eq!(
        team.run_attested("mina", Attested::No, &right),
        Err(Refusal::Denied(DenyReason::NeedsAttestation))
    );

    // An answer to something else, or from another device, is none.
    let Command::AnswerJoin { principal, answer } = right.clone() else {
        panic!("an answer");
    };
    let mut other_random = answer.clone();
    other_random.random = random(1);
    let mut other_owner = answer.clone();
    other_owner.by = team.id("ada");
    let mut other_device = answer.clone();
    other_device.device = team.device_certificate("ada");
    // One she certified and is not on: it is on record nowhere.
    let elsewhere = {
        let pending = team.waiting_join("mina", "theo");
        let mut mina = newcomer("mina", "mina");
        mina.device_key = TestKeys::public("mina other");
        let device = support::member::device_certificate(
            &team.id("mina"),
            &team.device("mina"),
            &mina,
            "mina person",
        );
        let mut keys = TestKeys::default();
        keys.make("mina other");
        let join = CommittedJoin {
            invite_key: &TestKeys::public(&theo.invite_key),
            commitment: &pending.commitment,
            joiner: &pending.request.statement,
        };
        let answer = JoinAnswer::sign(&join, random(1), device, &org(HARBOR), &keys);
        Box::new(answer.expect("a key that was just made"))
    };
    for answer in [other_random, other_owner, other_device, elsewhere] {
        let wrong = Command::AnswerJoin {
            principal: principal.clone(),
            answer,
        };
        assert_eq!(
            team.run("mina", &wrong),
            Err(Refusal::InvalidSignature("join_answer".into()))
        );
    }
    assert_eq!(team.hello("theo").expect("greeted").join, None);

    assert_eq!(
        team.run_attested("mina", Attested::Signed, &right),
        Ok(Reply::Done)
    );
    let written = team.host.written();
    assert_eq!(team.run("mina", &right), Ok(Reply::Done));
    assert_eq!(team.host.written(), written);
    // There is one answer, and no second one takes its place.
    let another = team.answering("mina", "theo");
    assert_eq!(team.run("mina", &another), Err(Refusal::AlreadyAnswered));
    let told = team.hello("theo").expect("greeted").join.expect("answered");
    assert_eq!(told.answer, *answer_of(&right));
}

fn answer_of(command: &Command) -> &dure_team::identity::JoinAnswer {
    match command {
        Command::AnswerJoin { answer, .. } => answer,
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_joiner_shows_what_they_committed_to_once_there_is_an_answer() {
    let mut team = Team::founded("mina");
    let theo = team.invite("theo", "organization.member", &[]);
    team.ask_to_join(&theo);
    // Before there is one, the host takes nothing it could show the owner.
    assert_eq!(team.run("theo", &theo.reveal()), Err(Refusal::NotAnswered));
    let answering = team.answering("mina", "theo");
    assert_eq!(team.run("mina", &answering), Ok(Reply::Done));
    let wrong = Command::RevealJoin { random: random(99) };
    assert_eq!(team.run("theo", &wrong), Err(Refusal::CommitmentMismatch));
    assert_eq!(team.waiting_join("mina", "theo").random, None);
    // On a device of theirs, and not as anyone else.
    let mut elsewhere = team.caller("theo", Attested::No);
    elsewhere.device = Some(team.device("mina"));
    assert_eq!(
        team.host.run(&team.policy, &elsewhere, &theo.reveal()),
        Err(Refusal::Denied(DenyReason::Device))
    );
    assert_eq!(
        team.run_attested("theo", Attested::No, &theo.reveal()),
        Ok(Reply::Done)
    );
    assert_eq!(team.waiting_join("mina", "theo").random, Some(theo.random));
    let written = team.host.written();
    assert_eq!(team.run("theo", &theo.reveal()), Ok(Reply::Done));
    assert_eq!(team.host.written(), written);
    // Someone who is a member has nothing to show.
    assert_eq!(
        team.run("mina", &theo.reveal()),
        Err(Refusal::AlreadyMember)
    );
}

/// A page at a time, only those who still wait, and nothing of those who wait
/// for another owner: not even where a page ends.
#[test]
fn who_waits_is_read_a_page_at_a_time() {
    let mut team = Team::founded("mina");
    team.add("ada", "organization.owner");
    for (owner, name) in [
        ("mina", "a"),
        ("mina", "b"),
        ("ada", "v"),
        ("mina", "c"),
        ("ada", "w"),
        ("mina", "d"),
        ("ada", "x"),
    ] {
        let joining = team.invite_by(owner, name, "organization.member", &[]);
        team.ask_to_join(&joining);
    }
    let mut short = team.invitation("mina", "a short key", "organization.member", &[]);
    short.statement.expires_at_ms = (NOW + MINUTE) as u64;
    let statement = team.sign_invitation("mina", short.statement);
    let e = team
        .invited("mina", "e", "a short key", statement)
        .expect("invited");
    team.ask_to_join(&e);
    let refuse = team.refusal("b");
    assert_eq!(team.run("mina", &refuse), Ok(Reply::Done));

    let pages = |owner: &str, limit: usize| {
        let mut pages = Vec::new();
        let mut after = None;
        loop {
            let query = Query::PendingJoins { after, limit };
            let page = match team.ask_at(owner, NOW + MINUTE, &query) {
                Ok(Answer::PendingJoins(page)) => page,
                other => panic!("{other:?}"),
            };
            let joins = page.joins.into_iter();
            let ids: Vec<_> = joins.map(|join| join.request.statement.principal).collect();
            if let Some(next) = &page.next {
                assert_eq!(ids.last(), Some(next));
            }
            pages.push(ids);
            match page.next {
                Some(next) => after = Some(next),
                None => return pages,
            }
        }
    };
    let in_order = |names: [&str; 3]| {
        let mut ids = names.map(|name| team.id(name));
        ids.sort();
        ids
    };
    let (minas, adas) = (in_order(["a", "c", "d"]), in_order(["v", "w", "x"]));
    assert_eq!(pages("mina", 2), [&minas[..2], &minas[2..]]);
    assert_eq!(pages("mina", 3), [&minas[..]]);
    assert_eq!(pages("ada", 1), [&adas[..1], &adas[1..2], &adas[2..]]);
}

// ---- confirming and refusing

#[test]
fn a_confirmation_is_the_inviters_word_on_exactly_who_waits() {
    let mut team = Team::founded("mina");
    team.add("ada", "organization.owner");
    let theo = team.invite("theo", "organization.member", &[]);
    team.ask_to_join(&theo);
    let certified = |team: &Team, change: &dyn Fn(&mut Member)| {
        let mut member = team.member("mina", "theo");
        change(&mut member);
        let by = team.id("mina");
        team.next_entry("mina", Change::Member { by, member })
    };
    let wrong = [
        // More than they were invited to be.
        certified(&team, &|it| it.role = role("organization.owner")),
        certified(&team, &|it| it.person_key = TestKeys::public("another")),
        certified(&team, &|it| it.display_name = "Mina".to_string()),
        certified(&team, &|it| {
            it.handle = dure_team::id::Handle::new("mina").expect("valid");
        }),
        // Signed by someone else, in her name.
        team.next_entry(
            "theo",
            Change::Member {
                by: team.id("mina"),
                member: team.member("mina", "theo"),
            },
        ),
        // Another owner's word, sent by her.
        team.next_entry(
            "ada",
            Change::Member {
                by: team.id("ada"),
                member: team.member("mina", "theo"),
            },
        ),
        // No certificate at all.
        team.next_entry(
            "mina",
            Change::Removal {
                by: team.id("mina"),
                departed: team.departed("theo"),
            },
        ),
    ];
    for certificate in wrong {
        let confirm = Command::ConfirmMember {
            certificate: Box::new(certificate),
        };
        assert_eq!(
            team.run("mina", &confirm),
            Err(Refusal::InvalidSignature("member_certificate".into())),
            "{confirm:?}"
        );
    }
    assert_eq!(team.standing("theo"), Some(Standing::Pending));

    // The right one, and again: it has one place in the log.
    let confirm = team.confirming("mina", "theo");
    let done = Ok(Reply::Confirmed {
        left_out: Vec::new(),
    });
    assert_eq!(team.run("mina", &confirm), done);
    let written = team.host.written();
    assert_eq!(team.run("mina", &confirm), done);
    assert_eq!(team.host.written(), written);
}

#[test]
fn only_the_owner_who_invited_and_is_there_decides_on_a_join() {
    let mut team = Team::founded("mina");
    team.add("theo", "organization.member");
    team.add("ada", "organization.owner");
    let zoe = team.invite("zoe", "organization.member", &[]);
    team.ask_to_join(&zoe);
    let decisions = [team.confirming("mina", "zoe"), team.refusal("zoe")];
    // To another owner there is no such join, whatever she signs about it.
    let by = team.id("ada");
    let member = team.member("mina", "zoe");
    let hers = Command::ConfirmMember {
        certificate: Box::new(team.next_entry("ada", Change::Member { by, member })),
    };
    for command in [&hers, &decisions[1]] {
        assert_eq!(team.run("ada", command), Err(Refusal::UnknownPrincipal));
    }
    for command in &decisions {
        assert_eq!(
            team.run("theo", command),
            Err(Refusal::Denied(DenyReason::NoGrant))
        );
        for (attested, reason) in [
            (Attested::No, DenyReason::NeedsAttestation),
            (Attested::Signed, DenyReason::NeedsPresence),
        ] {
            assert_eq!(
                team.run_attested("mina", attested, command),
                Err(Refusal::Denied(reason))
            );
        }
    }
    let waiting = Query::PendingJoins {
        after: None,
        limit: 10,
    };
    assert_eq!(
        team.ask("theo", &waiting),
        Err(Refusal::Denied(DenyReason::NoGrant))
    );
    assert!(team.waiting("ada").is_empty());
    assert_eq!(team.waiting("mina").len(), 1);
    let nobody = Command::RefuseJoin {
        principal: principal("prn-nobody"),
    };
    assert_eq!(team.run("mina", &nobody), Err(Refusal::UnknownPrincipal));
    assert_eq!(team.standing("zoe"), Some(Standing::Pending));
}

/// An owner who could not pass the presence check could do nothing.
#[test]
fn an_owner_is_confirmed_only_on_a_keystore_that_binds_their_keys() {
    let mut team = Team::founded("mina");
    let mut ada = team.invite("ada", "organization.owner", &[]);
    ada.newcomer.keystore_class = KeystoreClass::new(KeystoreClass::OS_UNBOUND).expect("valid");
    team.ask_to_join(&ada);
    let confirm = team.confirming("mina", "ada");
    assert_eq!(
        team.run("mina", &confirm),
        Err(Refusal::InvalidInvite("role".into()))
    );
    // As a member they come on any.
    team.add_with_keystore("theo", "organization.member", KeystoreClass::OS_UNBOUND);
}

/// What an invite promised is given by whoever confirms, only as far as they
/// still can, and they are told what is left out.
#[test]
fn a_confirmed_member_enters_only_where_the_owner_still_brings_people() {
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
    team.channel("theo", "open", Visibility::Open);
    let to = ["design", "open", "plans"];
    let ada = team.invite("ada", "organization.member", &to);
    team.ask_to_join(&ada);
    let leave = Command::Leave {
        conversation: conversation("plans"),
    };
    assert_eq!(team.run("mina", &leave), Ok(Reply::Done));
    let confirm = team.confirming("mina", "ada");
    let told = Ok(Reply::Confirmed {
        left_out: vec![conversation("plans")],
    });
    assert_eq!(team.run("mina", &confirm), told);
    // Asked again, she is told the same, whatever happened in a channel
    // since. Another owner who has the entry from the log is told nothing.
    for id in ["design", "open"] {
        let leave = Command::Leave {
            conversation: conversation(id),
        };
        assert_eq!(team.run("ada", &leave), Ok(Reply::Done));
    }
    assert_eq!(team.run("mina", &confirm), told);
    team.add("bea", "organization.owner");
    assert_eq!(
        team.run("bea", &confirm),
        Err(Refusal::InvalidSignature("member_certificate".into()))
    );
}

#[test]
fn a_channel_named_twice_is_entered_once() {
    let mut team = Team::founded("mina");
    team.channel("mina", "design", Visibility::Private);
    team.add_to("ada", "organization.member", &["design", "design"]);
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
    team.ask_to_join(&theo);
    let confirm = team.confirming("mina", "theo");
    let answering = team.answering("mina", "theo");
    let outcome = team.decide("mina", &team.refusal("theo")).expect("refused");
    let closes = Effect::CloseConnections {
        devices: vec![team.device("theo")],
    };
    assert_eq!(outcome.effects, [closes]);
    let refuse = team.refusal("theo");
    assert_eq!(team.run("mina", &refuse), Ok(Reply::Done));
    assert!(team.waiting("mina").is_empty());
    for command in [&confirm, &answering] {
        assert_eq!(
            team.run("mina", command),
            Err(Refusal::NotInOrganization),
            "{command:?}"
        );
    }

    // They are told, and nothing anyone signed says so.
    assert_eq!(team.hello("theo"), Err(Refusal::JoinRefused));
    assert_eq!(team.run("theo", &theo.reveal()), Err(Refusal::JoinRefused));
    assert_eq!(team.log().head().seq, 1);

    // Refusing twice changes nothing, and the handle is free at once.
    let written = team.host.written();
    assert_eq!(team.run("mina", &refuse), Ok(Reply::Done));
    assert_eq!(team.host.written(), written);
    let mut next = team.invite("theo two", "organization.member", &[]);
    next.newcomer.display_name = "theo".to_string();
    team.ask_to_join(&next);
    assert_eq!(team.handle("theo two"), "theo");
    assert_eq!(
        team.ask_at("theo", NOW + DAY, &Query::Hello),
        Err(Refusal::Denied(DenyReason::UnknownPrincipal))
    );
}

#[test]
fn a_member_is_not_refused() {
    let mut team = Team::founded("mina");
    team.add("theo", "organization.member");
    for name in ["theo", "mina"] {
        let refuse = team.refusal(name);
        assert_eq!(
            team.run("mina", &refuse),
            Err(Refusal::AlreadyMember),
            "{name}"
        );
    }
    assert!(team.ask("theo", &members()).is_ok());
}

#[test]
fn someone_nobody_confirmed_is_forgotten_with_their_invite() {
    let mut team = Team::founded("mina");
    for name in ["theo", "ada"] {
        let joining = team.invite(name, "organization.member", &[]);
        team.ask_to_join(&joining);
    }
    let refuse = team.refusal("ada");
    assert_eq!(team.run("mina", &refuse), Ok(Reply::Done));
    team.add("zoe", "organization.member");

    assert_eq!(team.host.forget(&team.policy, NOW + DAY - 1), 0);
    assert_eq!(team.host.forget(&team.policy, NOW + DAY), 2);
    for name in ["theo", "ada"] {
        assert_eq!(team.standing(name), None, "{name}");
        assert!(team.host.person_record(&team.id(name)).is_none(), "{name}");
        assert!(team.host.devices_of(&team.id(name), NOW, 10).is_empty());
        assert!(team.host.device_record(&team.device(name)).is_none());
    }
    // Whoever is a member stays, and so does the owner.
    assert_eq!(team.log().people().count(), 2);
    assert_eq!(team.host.forget(&team.policy, NOW + 100 * DAY), 0);
}

/// However many still wait before them in the list.
#[test]
fn someone_out_of_time_is_forgotten_behind_everyone_who_is_not() {
    let mut team = Team::founded("mina");
    team.without_hurry();
    let many = 2 * MAX_PAGE;
    for index in 0..many {
        let joining = team.invite(&format!("p{index}"), "organization.member", &[]);
        team.ask_to_join(&joining);
    }
    // Some with little time, until one of them is read after the first page.
    let mut short = 0;
    loop {
        let name = format!("short {short}");
        let mut invitation = team.invitation("mina", &name, "organization.member", &[]);
        invitation.statement.expires_at_ms = (NOW + MINUTE) as u64;
        let statement = team.sign_invitation("mina", invitation.statement);
        let joining = team
            .invited("mina", &name, &name, statement)
            .expect("invited");
        team.ask_to_join(&joining);
        short += 1;
        let others = (0..many).map(|index| team.id(&format!("p{index}")));
        if others.filter(|id| id < &team.id(&name)).count() > MAX_PAGE {
            break;
        }
    }
    assert_eq!(team.host.forget(&team.policy, NOW + MINUTE), short);
    for index in 0..short {
        let id = team.id(&format!("short {index}"));
        assert!(team.host.person_record(&id).is_none());
    }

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
    team.ask_to_join(&first);
    let tomorrow = NOW + DAY;
    let mut invitation = team.invitation("mina", "tomorrow's key", "organization.member", &[]);
    invitation.statement.expires_at_ms += DAY as u64;
    let statement = team.sign_invitation("mina", invitation.statement);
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
    let joined = team.send_at(&second, tomorrow, &request(second.request(&challenge)));
    let Ok(HostFrame::Joined { handle }) = joined else {
        panic!("{joined:?}");
    };
    assert_eq!(handle.as_str(), "theo");
    assert!(team.host.person_record(&team.id("first")).is_none());
}

// ---- who may do none of it

#[test]
fn a_personal_organization_takes_nobody_in_and_lets_nobody_out() {
    let mut personal = support::world::organization(
        "org-mina",
        OrganizationKind::Personal,
        &[("prn-mina", &["organization.owner", "organization.member"])],
    );
    let mut team = Team::founded("mina");
    let theo = team.invite("theo", "organization.member", &[]);
    team.ask_to_join(&theo);
    let mina = support::world::caller("prn-mina");
    let refused = Refusal::Denied(DenyReason::PersonalOrganization);
    let policy = team.policy.clone();
    for command in membership_commands(&mut team) {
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
    // Its membership is its one person, and there is no log of it.
    let Ok(Answer::Members(page)) = personal.ask(&policy, &mina, &members()) else {
        panic!("a page");
    };
    assert!(page.entries.is_empty() && !page.more);
    assert_eq!(
        personal.join(&policy, &theo.invite, NOW, &theo.commit()),
        Err(Refusal::Denied(DenyReason::UnknownPrincipal))
    );
    assert_eq!(
        personal.opened(&policy, &theo.invite, NOW),
        Err(Refusal::Denied(DenyReason::UnknownPrincipal))
    );
}

/// On a full disk nobody comes in, and nobody's invite is spent for nothing.
/// Whoever has to go goes, what is open can be closed, and the counts that
/// show a key used elsewhere still rise.
#[test]
fn on_a_full_disk_nobody_comes_in_and_whoever_has_to_go_goes() {
    let mut team = Team::founded("mina");
    for member in ["theo", "zoe"] {
        team.add(member, "organization.member");
    }
    let [eve, ines, vera, spare] =
        ["eve", "ines", "vera", "spare"].map(|name| team.invite(name, "organization.member", &[]));
    let shown = team.challenge(&ines);
    team.ask_to_join(&vera);
    let another = Command::Invite {
        statement: team.invitation("mina", "a key", "organization.member", &[]),
    };

    team.host.set_disk(Disk::Full);
    let before = team.host.written();
    let asks = request(ines.request(&shown));
    assert_eq!(team.send(&eve, &eve.commit()), Err(Refusal::DiskLow));
    assert_eq!(team.send(&ines, &asks), Err(Refusal::DiskLow));
    assert_eq!(team.run("mina", &another), Err(Refusal::DiskLow));
    assert_eq!(team.host.written(), before);

    let policy = team.policy.clone();
    assert_eq!(team.host.opened(&policy, &eve.invite, NOW), Ok(()));
    let theo = team.device("theo");
    assert_eq!(team.host.greeted(&policy, &theo), Ok(1));
    let cancel = Command::CancelInvite {
        key: TestKeys::public(&spare.invite_key),
    };
    let turned_away = team.refusal("vera");
    for command in [cancel, turned_away] {
        assert_eq!(team.run("mina", &command), Ok(Reply::Done));
    }
    team.remove("mina", "theo");
    let leaving = team.leaving("zoe");
    assert_eq!(team.run("zoe", &leaving), Ok(Reply::Done));

    // Once there is room, both go on where they were.
    team.host.set_disk(Disk::Low);
    assert!(team.send(&eve, &eve.commit()).is_ok());
    assert!(team.send(&ines, &asks).is_ok());
}

/// Each device has a count of its own, which rises whatever its person is
/// answered then. It is no one else's, and nothing of it is in the audit.
#[test]
fn every_use_of_a_devices_key_is_counted() {
    let mut team = Team::founded("mina");
    team.add("theo", "organization.member");
    let eve = team.invite("eve", "organization.member", &[]);
    team.ask_to_join(&eve);
    let zoe = team.invite("zoe", "organization.member", &[]);
    team.ask_to_join(&zoe);
    let refuse = team.refusal("zoe");
    assert_eq!(team.run("mina", &refuse), Ok(Reply::Done));
    let recorded = team.host.audit().len();

    let policy = team.policy.clone();
    let uses = |team: &mut Team, name: &str| {
        let device = team.device(name);
        team.host.greeted(&policy, &device)
    };
    for count in 1..=3 {
        assert_eq!(uses(&mut team, "theo"), Ok(count));
    }
    for name in ["mina", "eve", "zoe"] {
        assert_eq!(uses(&mut team, name), Ok(1), "{name}");
    }
    assert_eq!(team.host.audit().len(), recorded);
    // Nothing else it does changes the count, and neither does its end.
    assert!(team.hello("theo").is_ok());
    team.remove("mina", "theo");
    assert_eq!(uses(&mut team, "theo"), Ok(4));
    let unknown = dure_team::id::DeviceId::new("mdev-nobody").expect("valid");
    assert_eq!(
        team.host.greeted(&policy, &unknown),
        Err(Refusal::Denied(DenyReason::Device))
    );
}

/// Every command that says who is in an organization, as Mina would send it
/// while Theo waits.
fn membership_commands(team: &mut Team) -> Vec<Command> {
    let answering = team.answering("mina", "theo");
    let first: LogEntry = match team.ask("mina", &members()) {
        Ok(Answer::Members(page)) => page.entries[0].entry.clone(),
        other => panic!("{other:?}"),
    };
    vec![
        Command::Seal {
            certificate: Box::new(first.clone()),
            device_certificate: Box::new(team.device_certificate("mina")),
        },
        Command::Invite {
            statement: team.invitation("mina", "a key", "organization.member", &[]),
        },
        Command::CancelInvite {
            key: TestKeys::public("invite 1"),
        },
        answering,
        team.confirming("mina", "theo"),
        team.refusal("theo"),
        team.removal("mina", "theo"),
        team.leaving("mina"),
        Command::ExtendLog {
            entry: Box::new(first.clone()),
            device_certificate: None,
        },
        Command::KeepSuperseded {
            entry: Box::new(first),
        },
    ]
}

/// Who is in an organization is for people to say. An agent says none of
/// it, not even for the owner it belongs to.
#[test]
fn no_agent_changes_who_is_in_an_organization() {
    let mut world = World::harbor();
    world.register("prn-mina", "lead", None);
    let mut team = Team::founded("mina");
    let theo = team.invite("theo", "organization.member", &[]);
    team.ask_to_join(&theo);
    for command in membership_commands(&mut team) {
        let refused = world.as_agent("prn-mina", "lead", NOW, command.clone());
        let as_person = matches!(
            refused,
            Err(LinkRefusal::Host(
                Refusal::PersonOnly | Refusal::Denied(DenyReason::NoGrant)
            ))
        );
        assert!(as_person, "{command:?}: {refused:?}");
    }
    let greeted =
        world
            .link("prn-mina")
            .ask_as_agent(&support::world::agent("lead"), &Query::Hello, NOW);
    assert_eq!(greeted, Err(LinkRefusal::Host(Refusal::PersonOnly)));
}

/// Who came, who went and who decided it is in the audit, and so is whoever
/// asks after they have no place here.
#[test]
fn every_change_of_who_is_here_is_recorded() {
    let mut team = Team::founded("mina");
    let theo = team.invite("theo", "organization.member", &[]);
    let challenge = team.ask_to_join(&theo);
    team.meet("mina", &theo, &challenge);
    team.confirm("mina", "theo");
    let ada = team.invite("ada", "organization.member", &[]);
    team.ask_to_join(&ada);
    let refuse = team.refusal("ada");
    assert_eq!(team.run("mina", &refuse), Ok(Reply::Done));
    team.remove("mina", "theo");
    team.add("zoe", "organization.member");
    let leaving = team.leaving("zoe");
    assert_eq!(team.run("zoe", &leaving), Ok(Reply::Done));
    let unused = team.invite("bea", "organization.member", &[]);
    let cancel = Command::CancelInvite {
        key: TestKeys::public(&unused.invite_key),
    };
    assert_eq!(team.run("mina", &cancel), Ok(Reply::Done));
    // One with a proof, one without: both were told, and both are seen.
    for name in ["theo", "ada"] {
        assert!(team.ask(name, &members()).is_err(), "{name}");
    }
    let names: std::collections::BTreeMap<_, _> = team
        .people
        .iter()
        .map(|(name, (id, _))| (id.clone(), name.clone()))
        .collect();
    let recorded: Vec<String> = team
        .host
        .audit()
        .into_iter()
        .map(|entry| {
            let record = entry.record;
            let denied = if record.denied.is_some() {
                " denied"
            } else {
                ""
            };
            format!("{} {}{denied}", names[&record.principal], record.action)
        })
        .collect();
    assert_eq!(
        recorded,
        [
            "mina organization.manage",
            "mina member.invite",
            "mina member.answer",
            "mina member.confirm",
            "mina member.invite",
            "mina member.confirm",
            "mina member.revoke",
            "mina member.invite",
            "mina member.answer",
            "mina member.confirm",
            "zoe organization.leave",
            "mina member.invite",
            "mina member.invite",
            "theo organization.read denied",
            "ada organization.read denied",
        ]
    );
}

#[test]
fn whoever_is_no_member_reads_no_log() {
    let team = Team::founded("mina");
    let stranger = on_device(&principal("prn-nobody"), &team.device("mina"), Attested::No);
    for query in [members(), Query::Hello] {
        assert_eq!(
            team.host.ask(&team.policy, &stranger, &query),
            Err(Refusal::Denied(DenyReason::UnknownPrincipal)),
            "{query:?}"
        );
    }
}
