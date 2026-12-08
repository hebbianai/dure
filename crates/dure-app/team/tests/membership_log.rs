//! The membership log at the host: what may follow, who goes and with what
//! proof, several owners, and a host that lost its newest entries.

mod support;

use dure_team::conversation::{Range, Visibility};
use dure_team::host::{
    Answer, Command, Effect, HostFacts, JoinerFrame, Logged, Query, Refusal, Reply,
};
use dure_team::id::{DeviceId, DeviceKind, ResourceId, ResourceKind};
use dure_team::identity::{
    Change, DeviceCertificate, LogEntry, LogHead, MemberDevice, Membership, Trust,
};
use dure_team::policy::{Attested, DenyReason, MAX_PAGE, PolicyFacts};
use dure_team::principal::Standing;
use dure_team::resource::{ResourceRef, Scope};
use support::keys::TestKeys;
use support::member::{Team, entry, role, signed};
use support::world::{HARBOR, conversation, org};

fn harbor() -> ResourceRef {
    ResourceRef::new(
        Scope::Organization(org(HARBOR)),
        ResourceKind::new("organization").expect("valid"),
        ResourceId::of_organization(&org(HARBOR)),
    )
}

fn timeline() -> Query {
    Query::Timeline {
        conversation: conversation("plans"),
        range: Range::Latest,
        limit: 10,
    }
}

/// The whole log as the host serves it to `name`.
fn served(team: &Team, name: &str) -> Vec<Logged> {
    let query = Query::Members {
        after: 0,
        limit: usize::MAX,
    };
    match team.ask(name, &query) {
        Ok(Answer::Members(page)) => page.entries,
        other => panic!("{name} reads the log: {other:?}"),
    }
}

fn boxed(entry: &LogEntry) -> Box<LogEntry> {
    Box::new(entry.clone())
}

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

/// The entry someone is told they are gone with. Their own app believes it
/// by the log it had before, and nothing else.
fn proof_for(team: &Team, before: &dyn Membership, name: &str, refusal: Refusal) -> LogEntry {
    let Refusal::Revoked { proof } = refusal else {
        panic!("{name} is told they are gone: {refusal:?}");
    };
    let trust = Trust {
        organization: &org(HARBOR),
        root_key: &team.root_key(),
        log: before,
        keys: &TestKeys::default(),
    };
    assert!(trust.is_gone(&team.id(name), &proof));
    *proof
}

#[test]
fn a_removed_member_is_told_so_with_a_proof_and_reaches_nothing() {
    let mut team = team();
    let before = team.log_read_by("theo");
    assert!(team.ask("theo", &timeline()).is_ok());
    let removal = team.removal("mina", "theo");
    let outcome = team.decide("mina", &removal).expect("removed");
    assert_eq!(outcome.reply, Reply::Done);
    let closes = Effect::CloseConnections {
        devices: vec![team.device("theo")],
    };
    assert_eq!(outcome.effects, [closes]);
    assert_eq!(team.run("mina", &removal), Ok(Reply::Done));

    let asked = team.ask("theo", &timeline()).unwrap_err();
    let proof = proof_for(&team, &before, "theo", asked);
    let leave = Command::Leave {
        conversation: conversation("plans"),
    };
    let ran = team.run("theo", &leave).unwrap_err();
    assert_eq!(proof_for(&team, &before, "theo", ran), proof);
    let greeted = team.hello("theo").unwrap_err();
    assert_eq!(proof_for(&team, &before, "theo", greeted), proof);
    let own_rows = team.host.own_rows(&team.id("theo"), &harbor());
    assert!(own_rows.is_empty(), "{own_rows:?}");

    // What they wrote is still there, and the log still says who wrote it.
    assert!(team.ask("mina", &timeline()).is_ok());
    let log = team.log();
    let theo = log.person(&team.id("theo")).expect("on record");
    assert!(!theo.is_in());
    assert!(log.person(&team.id("vera")).expect("on record").is_in());
}

#[test]
fn a_command_sent_again_has_the_place_it_had() {
    let mut team = team();
    let removal = team.removal("mina", "theo");
    assert_eq!(team.run("mina", &removal), Ok(Reply::Done));
    let written = team.host.written();
    let again = team.decide("mina", &removal).expect("done");
    assert!(again.changes.is_empty() && again.effects.is_empty());
    assert_eq!(team.run("mina", &removal), Ok(Reply::Done));
    assert_eq!(team.host.written(), written);
}

#[test]
fn only_an_owner_who_is_there_removes_anyone() {
    let mut team = team();
    let vera = team.removal("mina", "vera");
    for someone in ["theo", "vera"] {
        assert_eq!(
            team.run(someone, &vera),
            Err(Refusal::Denied(DenyReason::NoGrant))
        );
    }
    for (attested, reason) in [
        (Attested::No, DenyReason::NeedsAttestation),
        (Attested::Signed, DenyReason::NeedsPresence),
    ] {
        assert_eq!(
            team.run_attested("mina", attested, &vera),
            Err(Refusal::Denied(reason))
        );
    }
}

#[test]
fn an_entry_is_taken_for_what_it_says_and_where_it_stands() {
    let mut team = team();
    team.add("ada", "organization.owner");
    let mina = team.id("mina");
    let head = team.host.head();
    let removal = |team: &Team, signer: &str, by: &str, name: &str, head: LogHead| {
        let change = Change::Removal {
            by: team.id(by),
            departed: team.departed(name),
        };
        entry(&format!("{signer} person"), head, change)
    };
    let older = LogHead {
        seq: head.seq - 1,
        hash: team.host.hash_at(head.seq - 1).expect("an earlier one"),
    };
    let ahead = LogHead {
        seq: head.seq + 1,
        ..head
    };
    let forked = LogHead {
        hash: older.hash,
        ..head
    };
    let mut other_key = team.departed("vera");
    other_key.person_key = TestKeys::public("theo person");
    let mut stranger = team.departed("vera");
    stranger.principal = support::world::principal("prn-nobody");
    let says = |departed| {
        let by = mina.clone();
        entry("mina person", head, Change::Removal { by, departed })
    };
    let out_of_order = Refusal::LogOutOfOrder { seq: head.seq };
    let unsigned = Refusal::InvalidSignature("removal".into());
    let invalid = |rule: &'static str| Refusal::InvalidEntry(rule.into());
    let leave = Change::Leave {
        departed: team.departed("vera"),
    };
    for (what, statement, refusal) in [
        (
            "a number that is taken",
            removal(&team, "mina", "mina", "vera", older),
            out_of_order.clone(),
        ),
        (
            "a number too far on",
            removal(&team, "mina", "mina", "vera", ahead),
            out_of_order,
        ),
        (
            "another history",
            removal(&team, "mina", "mina", "vera", forked),
            Refusal::LogConflict(head),
        ),
        (
            "signed by someone else",
            removal(&team, "theo", "mina", "vera", head),
            unsigned.clone(),
        ),
        (
            "another owner's word",
            removal(&team, "ada", "ada", "vera", head),
            unsigned.clone(),
        ),
        (
            "another key than theirs",
            says(other_key),
            invalid("not_in"),
        ),
        ("someone nobody let in", says(stranger), invalid("not_in")),
        (
            "herself",
            removal(&team, "mina", "mina", "mina", head),
            invalid("self"),
        ),
        (
            "a leave is no removal",
            entry("vera person", head, leave),
            unsigned,
        ),
    ] {
        let remove = Command::RemoveMember {
            statement: boxed(&statement),
        };
        assert_eq!(team.run("mina", &remove), Err(refusal), "{what}");
    }
    assert_eq!(team.host.head(), head);
    team.remove("mina", "vera");
}

/// Whoever only waits is not in the log, so nothing there says they are gone.
#[test]
fn someone_who_waits_is_not_removed() {
    let mut team = Team::founded("mina");
    let ada = team.invite("ada", "organization.member", &[]);
    team.ask_to_join(&ada);
    let removal = team.removal("mina", "ada");
    assert_eq!(
        team.run("mina", &removal),
        Err(Refusal::InvalidEntry("not_in".into()))
    );
    assert_eq!(team.standing("ada"), Some(Standing::Pending));
}

#[test]
fn a_member_and_a_viewer_leave_by_themselves() {
    let mut team = team();
    for name in ["theo", "vera"] {
        let before = team.log_read_by(name);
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
        let proof = proof_for(&team, &before, name, gone);
        assert!(matches!(proof.statement.change, Change::Leave { .. }));
    }
    assert_eq!(team.log().people().filter(|one| one.is_in()).count(), 1);
}

#[test]
fn nobody_leaves_in_another_persons_name() {
    let mut team = team();
    let head = team.host.head();
    let leave = |name: &str| Change::Leave {
        departed: team.departed(name),
    };
    // Vera's words, sent by Theo; Theo's, signed with another key; and a
    // removal, which is not his to sign.
    let about_vera = entry("vera person", head, leave("vera"));
    let not_his_key = entry("vera person", head, leave("theo"));
    let removal = entry(
        "theo person",
        head,
        Change::Removal {
            by: team.id("theo"),
            departed: team.departed("theo"),
        },
    );
    for statement in [about_vera, not_his_key, removal] {
        let leaving = Command::LeaveOrganization {
            statement: boxed(&statement),
        };
        assert_eq!(
            team.run("theo", &leaving),
            Err(Refusal::InvalidSignature("leave".into()))
        );
    }
    assert!(team.ask("theo", &timeline()).is_ok());
}

// ---- several owners

/// The host answers what the rules ask of the log as an app does that read
/// it from its first entry.
#[test]
fn the_host_knows_the_log_as_whoever_replays_it() {
    let mut team = Team::founded("mina");
    team.add("ada", "organization.owner");
    team.add("theo", "organization.member");
    team.add("vera", "organization.viewer");
    team.remove("ada", "theo");
    let leaving = team.leaving("mina");
    assert_eq!(team.run("mina", &leaving), Ok(Reply::Done));
    // Someone who waits is on record, and not in the log.
    let zoe = team.invite_by("ada", "zoe", "organization.member", &[]);
    team.ask_to_join(&zoe);

    let (host, app): (&dyn Membership, _) = (&team.host, team.log_read_by("vera"));
    assert_eq!(host.head(), app.head());
    assert_eq!(app.head().seq, 6);
    for seq in 0..8 {
        assert_eq!(host.hash_at(seq), app.hash_at(seq), "{seq}");
    }
    for name in ["mina", "ada", "theo", "vera", "zoe"] {
        let id = team.id(name);
        assert_eq!(host.person(&id), app.person(&id), "{name}");
        let key = TestKeys::public(&format!("{name} person"));
        assert_eq!(host.key_was_given(&key), app.key_was_given(&key), "{name}");
        assert_eq!(
            host.has_other_owner(&id),
            app.has_other_owner(&id),
            "{name}"
        );
    }
}

#[test]
fn owners_are_equal_and_one_always_stays() {
    let mut team = Team::founded("mina");
    let leaving = team.leaving("mina");
    assert_eq!(
        team.run("mina", &leaving),
        Err(Refusal::InvalidEntry("last_owner".into()))
    );
    team.add("ada", "organization.owner");
    team.add("theo", "organization.member");
    // Ada does what Mina does: invites, confirms, removes, and reads every
    // open channel.
    team.channel("theo", "general", Visibility::Open);
    assert_eq!(team.conversations("ada"), [conversation("general")]);
    let zoe = team.invite_by("ada", "zoe", "organization.member", &[]);
    let challenge = team.ask_to_join(&zoe);
    team.meet("ada", &zoe, &challenge);
    team.confirm("ada", "zoe");
    team.remove("ada", "theo");
    // Whoever made the organization leaves like anyone, while another owner
    // remains, and can be removed by one.
    let leaving = team.leaving("mina");
    assert_eq!(team.run("mina", &leaving), Ok(Reply::Done));
    let leaving = team.leaving("ada");
    assert_eq!(
        team.run("ada", &leaving),
        Err(Refusal::InvalidEntry("last_owner".into()))
    );
    // The log still begins with Mina's key, and Ada still manages.
    let log = team.log_read_by("ada");
    assert!(!log.person(&team.id("mina")).expect("on record").is_in());
    let bea = team.invite_by("ada", "bea", "organization.member", &[]);
    team.ask_to_join(&bea);
    team.confirm("ada", "bea");
}

#[test]
fn an_owner_removes_another_who_then_manages_nothing() {
    let mut team = Team::founded("mina");
    team.add("ada", "organization.owner");
    team.add("theo", "organization.member");
    // Both sign for the same place in the log. The host takes the first, and
    // the second is told where the log stands.
    let first = team.removal("ada", "mina");
    let second = team.removal("mina", "theo");
    assert_eq!(team.run("ada", &first), Ok(Reply::Done));
    assert!(matches!(
        team.run("mina", &second),
        Err(Refusal::Revoked { .. })
    ));
    let late = team.removal("ada", "theo");
    let Command::RemoveMember { statement } = &first else {
        panic!("a removal");
    };
    assert_eq!(statement.statement.seq + 1, team.host.head().seq + 1);
    assert_eq!(team.run("ada", &late), Ok(Reply::Done));
}

#[test]
fn of_two_owners_who_sign_at_once_the_later_signs_again() {
    let mut team = Team::founded("mina");
    team.add("ada", "organization.owner");
    for name in ["theo", "zoe"] {
        team.add(name, "organization.member");
    }
    let adas = team.removal("ada", "theo");
    let minas = team.removal("mina", "zoe");
    assert_eq!(team.run("ada", &adas), Ok(Reply::Done));
    let newest = team.host.head().seq;
    assert_eq!(
        team.run("mina", &minas),
        Err(Refusal::LogOutOfOrder { seq: newest })
    );
    team.remove("mina", "zoe");
}

// ---- reading it

#[test]
fn the_log_is_read_from_any_entry_with_each_members_device() {
    let mut team = team();
    team.without_hurry();
    team.remove("mina", "theo");
    let all = served(&team, "vera");
    assert_eq!(all.len(), 4);
    for logged in &all {
        match (&logged.entry.statement.change, &logged.device) {
            (Change::Member { member, .. }, Some(device)) => {
                assert_eq!(device.statement.principal, member.principal);
                assert!(device.holds(&org(HARBOR), &member.person_key, &TestKeys::default()));
            }
            (Change::Removal { .. } | Change::Leave { .. }, None) => {}
            other => panic!("{other:?}"),
        }
    }
    // No page is empty for being asked to be, nor longer than any may be.
    for (after, limit, shown, more) in [
        (0, 0, 1, true),
        (0, 3, 3, true),
        (2, 2, 2, false),
        (0, usize::MAX, 4, false),
        (4, 10, 0, false),
        (u64::MAX, 10, 0, false),
    ] {
        let Ok(Answer::Members(page)) = team.ask("vera", &Query::Members { after, limit }) else {
            panic!("a page");
        };
        assert_eq!((page.entries.len(), page.more), (shown, more), "{after}");
        let from = after as usize;
        assert_eq!(page.entries, all[from.min(4)..(from.min(4) + shown)]);
    }
    for index in 0..MAX_PAGE {
        team.add(&format!("p{index}"), "organization.member");
    }
    assert_eq!(served(&team, "mina").len(), MAX_PAGE);
    assert_eq!(team.log().head(), team.host.head());
}

// ---- a host restored from an older copy

/// A team, and the same host as it was before the last two entries: Theo's
/// admission and Vera's removal.
fn restored() -> (Team, Team, Vec<Logged>) {
    let mut now = Team::founded("mina");
    now.add("ada", "organization.owner");
    now.add("vera", "organization.viewer");
    let older = now.host.clone();
    now.add("theo", "organization.member");
    now.remove("ada", "vera");
    let entries = served(&now, "mina");
    let mut before = Team::founded("mina");
    before.host = older;
    before.people = now.people.clone();
    // Its apps go on with other names for their keys.
    for _ in 0..50 {
        before.next();
    }
    (before, now, entries)
}

fn extend(logged: &Logged) -> Command {
    Command::ExtendLog {
        entry: boxed(&logged.entry),
        device_certificate: logged.device.clone().map(Box::new),
    }
}

#[test]
fn a_restored_host_gets_its_entries_back_from_any_member() {
    let (mut before, now, entries) = restored();
    assert!(before.ask("vera", &Query::Hello).is_ok());
    assert_eq!(
        before.ask("theo", &Query::Hello),
        Err(Refusal::Denied(DenyReason::UnknownPrincipal))
    );
    // Any member's app does it, on any device: the entries prove themselves.
    for logged in &entries[3..] {
        assert_eq!(
            before.run_attested("ada", Attested::No, &extend(logged)),
            Ok(Reply::Done)
        );
    }
    assert_eq!(before.host.head(), now.host.head());
    assert_eq!(served(&before, "mina"), entries);
    // Theo is a member again, on the device he had, and Vera is gone again.
    let hello = before.hello("theo").expect("greeted");
    assert_eq!(hello.you.standing, Standing::Active);
    assert_eq!(hello.certificate.as_ref(), Some(&entries[3].entry));
    let roles: Vec<_> = before
        .host
        .own_rows(&before.id("theo"), &harbor())
        .into_iter()
        .map(|row| row.role)
        .collect();
    assert_eq!(roles, [role("organization.member")]);
    assert!(matches!(before.hello("vera"), Err(Refusal::Revoked { .. })));
    // Who gave an entry back is in the audit, once for each.
    let records = before.host.audit().into_iter().map(|entry| entry.record);
    let given: Vec<_> = records
        .filter(|record| record.action.as_str() == "membership.extend")
        .map(|record| record.principal)
        .collect();
    assert_eq!(given.len() as u64, now.host.head().seq - 3);
    assert!(given.iter().all(|who| who == &before.id("ada")));
    // Sent again, they change nothing.
    let written = before.host.written();
    for logged in &entries {
        assert_eq!(before.run("ada", &extend(logged)), Ok(Reply::Done));
    }
    assert_eq!(before.host.written(), written);
}

#[test]
fn a_host_takes_back_nothing_that_does_not_follow() {
    let (mut before, _, entries) = restored();
    let head = before.host.head();
    let out_of_order = Refusal::LogOutOfOrder { seq: head.seq };
    // A later entry without the one before it.
    assert_eq!(
        before.run("ada", &extend(&entries[4])),
        Err(out_of_order.clone())
    );
    // Another entry at a number it holds: hers came first. And one that
    // follows an entry this host never had.
    let held = |seq| LogHead {
        seq,
        hash: before.host.hash_at(seq).expect("an entry"),
    };
    let elsewhere = LogHead { seq: 2, ..held(1) };
    let (by, vera) = (before.id("ada"), before.id("vera"));
    let departed = before.departed("vera");
    let forged = |after| Command::ExtendLog {
        entry: Box::new(entry(
            "ada person",
            after,
            Change::Removal {
                by: by.clone(),
                departed: departed.clone(),
            },
        )),
        device_certificate: None,
    };
    for (after, refusal) in [
        (held(1), out_of_order),
        (elsewhere, Refusal::LogConflict(held(2))),
    ] {
        let refused = before.decide("ada", &forged(after)).map(|_| ());
        assert_eq!(refused, Err(refusal));
    }
    // A member without their device, on someone else's, or on one that
    // whoever sends the entry made up for them.
    let admits = &entries[3];
    let theirs = admits.device.clone().expect("his device").statement;
    let with = |device: Option<DeviceCertificate>| Logged {
        device,
        ..admits.clone()
    };
    let certified = |key: &str, change: &dyn Fn(&mut MemberDevice)| {
        let mut device = theirs.clone();
        change(&mut device);
        with(Some(signed(&org(HARBOR), key, device)))
    };
    let unsigned = Refusal::InvalidSignature("device_certificate".into());
    let key = |name: &str| TestKeys::public(name);
    for (what, wrong, refusal) in [
        ("no device", with(None), unsigned.clone()),
        (
            "someone else's",
            with(entries[0].device.clone()),
            unsigned.clone(),
        ),
        (
            "one that vera made up",
            certified("vera person", &|device| {
                device.device_key = key("vera other")
            }),
            unsigned.clone(),
        ),
        (
            "his word on someone else's device",
            certified("theo person", &|device| device.principal = vera.clone()),
            unsigned,
        ),
        // What a join would not take either.
        (
            "one key for both",
            certified("theo person", &|device| {
                device.device_key = key("theo person")
            }),
            Refusal::KeyInUse,
        ),
        (
            "a backend",
            certified("theo person", &|device| {
                device.device_kind = DeviceKind::new("backend").expect("valid");
            }),
            Refusal::Unsupported,
        ),
        (
            "an id no member's device has",
            certified("theo person", &|device| {
                device.device = DeviceId::new("device_paired-phone").expect("valid");
            }),
            Refusal::Unsupported,
        ),
    ] {
        assert_eq!(before.run("vera", &extend(&wrong)), Err(refusal), "{what}");
    }
    // Something an owner never signed.
    let mut unsigned = admits.clone();
    let Change::Member { member, .. } = &mut unsigned.entry.statement.change else {
        panic!("a certificate");
    };
    member.role = role("organization.owner");
    assert_eq!(
        before.run("vera", &extend(&unsigned)),
        Err(Refusal::InvalidSignature("member_certificate".into()))
    );
    assert_eq!(before.host.head(), head);
}

/// A host restored to when someone still waited makes them the member the
/// log says they are, and takes a name from whoever only waits under it.
#[test]
fn what_a_restored_host_lets_wait_gives_way_to_the_log() {
    let mut now = Team::founded("mina");
    let theo = now.invite("theo", "organization.member", &[]);
    let challenge = now.ask_to_join(&theo);
    let older = now.host.clone();
    let people = now.people.clone();
    now.meet("mina", &theo, &challenge);
    now.confirm("mina", "theo");
    let entries = served(&now, "mina");
    let mut before = Team::founded("mina");
    before.host = older;
    before.people = people;
    assert_eq!(before.run("mina", &extend(&entries[1])), Ok(Reply::Done));
    assert_eq!(before.standing("theo"), Some(Standing::Active));
}

/// What the log says is a member's is theirs, whoever waits with it: a name,
/// a key or an id. Frame 3 proves no device key, so anyone with a link could
/// otherwise keep a restored host from getting its removals back.
#[test]
fn whoever_only_waits_gives_way_to_a_member_the_log_brings_back() {
    type Takes = fn(&mut support::member::Joining);
    let takes: [(&str, bool, Takes); 4] = [
        ("his id", true, |_| {}),
        ("his handle", false, |it| {
            it.newcomer.display_name = "theo".to_string();
        }),
        ("his person key", false, |it| {
            it.newcomer.person_key = TestKeys::public("theo person");
            it.name = "theo".to_string();
        }),
        ("his device's key", false, |it| {
            it.newcomer.device_key = TestKeys::public("theo device");
        }),
    ];
    for (what, same_id, take) in takes {
        let (mut before, now, entries) = restored();
        // Ids are counted here. Unless it is the id that is taken, the host
        // has given a few more since.
        if !same_id {
            for index in 0..10 {
                before.channel("mina", &format!("c-{index}"), Visibility::Private);
            }
        }
        let mut eve = before.invite("eve", "organization.member", &[]);
        take(&mut eve);
        let challenge = before.challenge(&eve);
        let asks = JoinerFrame::Request(Box::new(eve.request(&challenge)));
        assert!(before.send(&eve, &asks).is_ok(), "{what}");
        assert_eq!(challenge.principal == now.id("theo"), same_id);
        let back = before
            .decide("ada", &extend(&entries[3]))
            .unwrap_or_else(|refusal| panic!("{what}: {refusal:?}"));
        let closes = Effect::CloseConnections {
            devices: vec![challenge.device.clone()],
        };
        assert_eq!(back.effects, [closes], "{what}");
        for logged in &entries[3..] {
            assert_eq!(before.run("ada", &extend(logged)), Ok(Reply::Done));
        }
        assert_eq!(before.host.head(), now.host.head(), "{what}");
        assert!(before.hello("theo").is_ok(), "{what}");
        assert!(matches!(before.hello("vera"), Err(Refusal::Revoked { .. })));
        assert!(before.waiting("mina").is_empty(), "{what}");
        if !same_id {
            let waits = before.host.person_record(&challenge.principal);
            assert_eq!(waits, None, "{what}");
        }
        let theo = before.host.person_record(&before.id("theo"));
        let handle = theo.expect("on record").handle;
        assert_eq!(before.host.person_called(&handle), Some(before.id("theo")));
    }
}

/// Nothing of a member's is given to another, whatever an owner signs.
#[test]
fn no_member_gives_way_to_another() {
    let (mut before, _, entries) = restored();
    let taken = |change: &dyn Fn(&mut MemberDevice)| {
        let mut device = entries[3].device.clone().expect("his device").statement;
        change(&mut device);
        extend(&Logged {
            device: Some(signed(&org(HARBOR), "theo person", device)),
            ..entries[3].clone()
        })
    };
    let adas = before.device("ada");
    for (what, back) in [
        (
            "ada's device",
            taken(&|device| device.device = adas.clone()),
        ),
        (
            "ada's device key",
            taken(&|device| device.device_key = TestKeys::public("ada device")),
        ),
    ] {
        assert_eq!(before.run("mina", &back), Err(Refusal::KeyInUse), "{what}");
    }

    // Someone who was turned away under a handle that is a member's since.
    let mut team = Team::founded("mina");
    team.add("ada", "organization.owner");
    let mut eve = team.invite_by("ada", "eve", "organization.member", &[]);
    eve.newcomer.display_name = "theo".to_string();
    team.ask_to_join(&eve);
    let by = team.id("ada");
    let member = team.member("ada", "eve");
    let refuse = team.refusal("eve");
    assert_eq!(team.run("ada", &refuse), Ok(Reply::Done));
    team.add("theo", "organization.member");
    assert_eq!(team.handle("theo"), "theo");
    let back = Command::ExtendLog {
        entry: Box::new(team.next_entry("ada", Change::Member { by, member })),
        device_certificate: None,
    };
    assert_eq!(
        team.run("ada", &back),
        Err(Refusal::InvalidEntry("already_in".into()))
    );
    assert!(team.hello("theo").is_ok());
    assert_eq!(team.hello("eve"), Err(Refusal::JoinRefused));
}

#[test]
fn someone_who_comes_back_is_someone_new_and_nobody_takes_their_old_handle() {
    let mut team = team();
    let first = team.id("theo");
    team.remove("mina", "theo");
    let mut again = team.invite("theo again", "organization.member", &[]);
    again.newcomer.display_name = "theo".to_string();
    let challenge = team.ask_to_join(&again);
    team.meet("mina", &again, &challenge);
    team.confirm("mina", "theo again");
    assert_ne!(team.id("theo again"), first);
    // What the first one wrote is still there, under their handle.
    assert_eq!(team.handle("theo again"), "theo-2");
    assert_eq!(team.handle("theo"), "theo");
    assert_eq!(
        team.ask("theo again", &timeline()),
        Err(Refusal::Denied(DenyReason::NoGrant))
    );
}
