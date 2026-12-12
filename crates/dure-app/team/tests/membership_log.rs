//! The membership log at the host: what may follow, who goes and with what
//! proof, several owners, and a host that lost its newest entries.

mod support;

use dure_team::admission::{Limit, LimitPlace};
use dure_team::conversation::{MAX_NAME_BYTES, Range, Visibility};
use dure_team::host::{
    Answer, Caller, Command, Effect, Event, HostFacts, JoinerFrame, Logged, MAX_PAGE_ITEMS,
    MAX_REVOKED_ENTRIES, Query, Refusal, Reply,
};
use dure_team::id::{
    DeviceId, DeviceKind, Handle, LimitKind, PrincipalId, ResourceId, ResourceKind,
};
use dure_team::identity::{
    Broken, Change, Departed, DeviceCertificate, InvalidEntry, LogEntry, LogHead, Member,
    MemberDevice, Membership, MembershipLog, NoAuthority, Trust,
};
use dure_team::memory::{Link, LinkRefusal, MemoryHome};
use dure_team::policy::{Attested, DenyReason, PolicyFacts};
use dure_team::principal::Standing;
use dure_team::resource::{ResourceRef, Scope};
use support::keys::TestKeys;
use support::member::{DAY, Team, entry, role, signed};
use support::world::{HARBOR, NOW, conversation, home, org};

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
    match team.ask(name, &log_after(0, 0, usize::MAX)) {
        Ok(Answer::Members(page)) => page.entries,
        other => panic!("{name} reads the log: {other:?}"),
    }
}

fn log_after(after: u64, superseded_after: u64, limit: usize) -> Query {
    Query::Members {
        after,
        superseded_after,
        limit,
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

/// The entry someone is told they are gone with. Of a removal their own app
/// makes sure by the log it had before, and by nothing else. A leave is their
/// own word, and makes no app drop anything.
fn proof_for(team: &Team, before: &dyn Membership, name: &str, refusal: Refusal) -> LogEntry {
    let Refusal::Revoked { proof, entries } = refusal else {
        panic!("{name} is told they are gone: {refusal:?}");
    };
    // Nothing of the log comes with it unless they ask for the log.
    assert!(entries.is_empty());
    let trust = Trust {
        organization: &org(HARBOR),
        root_key: &team.root_key(),
        log: before,
        keys: &TestKeys::default(),
    };
    let person = team.departed(name).person();
    match &proof.statement.change {
        Change::Leave { departed } => {
            assert_eq!(departed.person(), person);
            assert!(proof.holds(&org(HARBOR), &departed.person_key, &TestKeys::default()));
            assert!(!trust.proves_removal(&person, &proof));
        }
        _ => assert!(trust.proves_removal(&person, &proof)),
    }
    *proof
}

/// Theo was away while Bea became an owner and took him out. He does not know
/// her, so her word alone tells his app nothing. It reads the log on from
/// where it was, as far as his own removal and no further.
#[test]
fn someone_who_is_gone_reads_the_log_as_far_as_their_own_end() {
    for leaves in [false, true] {
        let mut team = Team::founded("mina");
        team.add("theo", "organization.member");
        let mut app = team.log_read_by("theo");
        let known = app.head().seq;
        for name in ["ada", "bea", "cleo"] {
            team.add(name, "organization.owner");
        }
        let gone = match leaves {
            true => team.leaving("theo"),
            false => team.removal("bea", "theo"),
        };
        let by = if leaves { "theo" } else { "bea" };
        assert_eq!(team.run(by, &gone), Ok(Reply::Done));
        let end = team.host.head().seq;
        team.add("zoe", "organization.member");

        let person = team.departed("theo").person();
        let (root_key, keys) = (team.root_key(), TestKeys::default());
        let asked = |after, limit| match team.ask("theo", &log_after(after, 0, limit)) {
            Err(Refusal::Revoked { proof, entries }) => (*proof, entries),
            other => panic!("Theo is gone: {other:?}"),
        };
        let mut pages = Vec::new();
        while app.head().seq < end {
            assert!(pages.len() < 10, "he never gets to his own end");
            let (proof, entries) = asked(app.head().seq, 2);
            let trust = Trust {
                organization: &org(HARBOR),
                root_key: &root_key,
                log: &app,
                keys: &keys,
            };
            assert_eq!(proof.statement.seq, end);
            if app.head().seq == known {
                assert!(!trust.proves_removal(&person, &proof));
            }
            assert!(!trust.was_removed(&person));
            pages.push(entries.len());
            app.extend(&org(HARBOR), &root_key, &keys, &entries)
                .expect("the next entries of his log");
        }
        assert_eq!(pages, [2, 2]);
        let trust = Trust {
            organization: &org(HARBOR),
            root_key: &root_key,
            log: &app,
            keys: &keys,
        };
        assert_eq!(trust.was_removed(&person), !leaves);
        assert_eq!(app.head().seq, end);
        // Zoe came after he was gone.
        assert!(app.person(&team.id("zoe")).is_none());
        for after in [end, end + 1, u64::MAX] {
            assert_eq!(asked(after, 10).1, []);
        }
        // Asking for nothing brings one entry, so that nobody stays where
        // they are.
        assert_eq!(asked(known, 0).1.len(), 1);
        // An agent of his is told that he is gone, and no more.
        let mut agent = team.caller("theo", Attested::No);
        agent.acting = Some(dure_team::host::Acting {
            agent: PrincipalId::new("prn-lead").expect("valid"),
            for_delivery: None,
        });
        let told = team.host.ask(&team.policy, &agent, &log_after(0, 0, 10));
        assert!(matches!(told, Err(Refusal::Revoked { entries, .. }) if entries.is_empty()));
    }
}

/// A refusal has a size: 64 KiB in the frame it travels in.
#[test]
fn the_longest_refusal_fits_its_frame() {
    let mut team = Team::founded("mina");
    team.without_hurry();
    team.add("theo", "organization.member");
    for index in 0..MAX_REVOKED_ENTRIES {
        team.add(&format!("p{index}"), "organization.member");
    }
    team.remove("mina", "theo");
    let asks = log_after(0, 0, usize::MAX);
    let Err(Refusal::Revoked { proof, entries }) = team.ask("theo", &asks) else {
        panic!("Theo is gone");
    };
    assert_eq!(entries.len(), MAX_REVOKED_ENTRIES);

    // As long as every part of an entry may be, with a name that takes the
    // most room to write.
    let id = PrincipalId::new("i".repeat(128)).expect("as long as an id may be");
    let member = Member {
        principal: id.clone(),
        person_key: TestKeys::public("theo person"),
        role: role(&"r".repeat(64)),
        handle: Handle::new("h".repeat(32)).expect("as long as a handle may be"),
        display_name: "\u{1}".repeat(MAX_NAME_BYTES),
    };
    let last = LogHead {
        seq: u64::MAX - 1,
        ..team.host.head()
    };
    let longest = entry("mina person", last, Change::Member { by: id, member });
    let refusal = Refusal::Revoked {
        proof,
        entries: vec![longest; MAX_REVOKED_ENTRIES],
    };
    let written = serde_json::to_vec(&refusal).expect("encodes").len();
    assert!(written < 64 * 1024 - 1024, "{written}");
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

/// That someone is there is their device's to prove. What comes from no
/// device proved nothing, whatever it says: not a request without one, and
/// not a person's own backend.
#[test]
fn a_request_from_no_device_confirms_nothing() {
    let mut team = team();
    let commands = [
        Command::Invite {
            statement: team.invitation("mina", "a key", "organization.owner", &[]),
        },
        team.removal("mina", "vera"),
    ];
    let unproved = Refusal::Denied(DenyReason::NeedsAttestation);
    let written = team.host.head();
    let mut backend = MemoryHome::new(home("home-mina"));
    backend.join(org(HARBOR), team.id("mina"));
    for command in &commands {
        for through in [None, Some(home("home-mina"))] {
            let caller = Caller {
                device: None,
                home: through,
                ..team.caller("mina", Attested::Present)
            };
            let ran = team.host.run(&team.policy, &caller, command);
            assert_eq!(ran, Err(unproved.clone()));
        }
        let person = team.id("mina");
        let mut link = Link {
            policy: &team.policy,
            host: &mut team.host,
            home: &mut backend,
            person,
        };
        let sent = link.as_person(command, NOW);
        assert_eq!(sent, Err(LinkRefusal::Host(unproved.clone())));
    }
    assert_eq!(team.host.head(), written);
    assert_eq!(team.standing("vera"), Some(Standing::Active));
    // On her own device the same two are done.
    for command in &commands {
        let ran = team.run("mina", command);
        assert!(ran.is_ok(), "{ran:?}");
    }
    assert_eq!(team.standing("vera"), Some(Standing::Removed));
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

/// An app asks about a change before anyone signs it, and is told what it
/// would be told about the entry its signer makes of it.
#[test]
fn a_change_is_judged_before_it_is_signed_as_it_is_after() {
    let mut team = team();
    team.add("ada", "organization.owner");
    team.add("eli", "organization.member");
    team.remove("mina", "eli");
    let log = team.log_read_by("mina");
    let root_key = TestKeys::public("mina person");
    let trust = Trust {
        organization: &org(HARBOR),
        root_key: &root_key,
        log: &log,
        keys: &TestKeys::default(),
    };
    let removal = |by: &str, name: &str| Change::Removal {
        by: team.id(by),
        departed: team.departed(name),
    };
    let letting_in = |by: &str, name: &str, key: &str| {
        let person = log.person(&team.id("theo")).expect("is in");
        let mut member = person.member;
        member.principal = support::world::principal(&format!("prn-{name}"));
        member.person_key = TestKeys::public(key);
        let by = team.id(by);
        Change::Member { by, member }
    };
    let leave = |name: &str| Change::Leave {
        departed: team.departed(name),
    };
    let mut allowed = 0;
    for (signer, change) in [
        ("mina", removal("mina", "vera")),
        ("ada", removal("ada", "mina")),
        ("mina", removal("mina", "mina")),
        ("mina", removal("mina", "eli")),
        ("theo", removal("theo", "vera")),
        ("mina", letting_in("mina", "new", "new person")),
        ("mina", letting_in("mina", "new", "theo person")),
        ("vera", letting_in("vera", "new", "new person")),
        ("theo", leave("theo")),
        ("eli", leave("eli")),
    ] {
        let before = trust.may_change(&change);
        let entry = entry(&format!("{signer} person"), log.head(), change.clone());
        let after = trust.next_entry(&entry).map(|_| ());
        assert_eq!(before, after, "{signer} {change:?}");
        allowed += usize::from(before.is_ok());
    }
    assert_eq!(allowed, 4);
    // Nobody can sign a change this build does not know.
    assert!(trust.may_change(&Change::Unknown).is_err());

    // Before the first entry only the creator's own certificate may come.
    let entries = served(&team, "mina");
    let founding = &entries[0].entry.statement.change;
    let unwritten = MembershipLog::default();
    let start = Trust {
        log: &unwritten,
        ..trust
    };
    assert_eq!(start.may_change(founding), Ok(()));
    for other in [
        letting_in("mina", "new", "new person"),
        removal("mina", "vera"),
    ] {
        let not_the_root = InvalidEntry::Broken(Broken::NotTheRoot);
        assert_eq!(start.may_change(&other), Err(not_the_root));
    }

    // On a log from before Eli came, only what the app has seen says that
    // they went.
    let came = entries
        .iter()
        .position(|logged| match &logged.entry.statement.change {
            Change::Member { member, .. } => member.principal == team.id("eli"),
            _ => false,
        })
        .expect("Eli was let in");
    let mut older = MembershipLog::read_by(root_key, log.seen().clone());
    let before_eli = entries[..came].iter().map(|logged| &logged.entry);
    older
        .extend(&org(HARBOR), &root_key, &TestKeys::default(), before_eli)
        .expect("an honest log");
    let again = &entries[came].entry.statement.change;
    let went_back = Trust {
        log: &older,
        ..trust
    };
    let seen_gone = InvalidEntry::NoAuthority(NoAuthority::SeenGone);
    assert_eq!(went_back.may_change(again), Err(seen_gone));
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
        let Ok(Answer::Members(page)) = team.ask("vera", &log_after(after, 0, limit)) else {
            panic!("a page");
        };
        assert_eq!((page.entries.len(), page.more), (shown, more), "{after}");
        let from = after as usize;
        assert_eq!(page.entries, all[from.min(4)..(from.min(4) + shown)]);
    }
    for index in 0..MAX_PAGE_ITEMS {
        team.add(&format!("p{index}"), "organization.member");
    }
    assert_eq!(served(&team, "mina").len(), MAX_PAGE_ITEMS);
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

/// A restored host gets all its entries back, from someone who can write nothing
/// more as well: one of them says that someone has gone.
#[test]
fn no_ceiling_keeps_a_host_from_its_own_log() {
    let (mut before, now, entries) = restored();
    let one = Command::SetLimit {
        limit: LimitKind::new("member.writes").expect("a limit"),
        place: LimitPlace::Organization,
        to: Some(Limit {
            max: 1,
            window_ms: Some(600_000),
        }),
    };
    assert_eq!(before.run("mina", &one), Ok(Reply::Done));
    for logged in &entries[3..] {
        assert_eq!(before.run("mina", &extend(logged)), Ok(Reply::Done));
    }
    assert_eq!(before.host.head(), now.host.head());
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
    // Who gave an entry back is in the audit, once for each, with whom it let
    // in or took out.
    let records = before.host.audit().into_iter().map(|entry| entry.record);
    let given: Vec<_> = records
        .filter(|record| record.action.as_str() == "membership.extend")
        .map(|record| (record.principal, record.about))
        .collect();
    assert_eq!(given.len() as u64, now.host.head().seq - 3);
    assert!(given.iter().all(|(who, _)| who == &before.id("ada")));
    let about: Vec<_> = given.into_iter().map(|(_, about)| about).collect();
    assert_eq!(about, [Some(before.id("theo")), Some(before.id("vera"))]);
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
    let by = before.id("ada");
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
    // Something an owner never signed.
    let mut unsigned = entries[3].clone();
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

/// Whoever sends an entry first sends what they like beside it. It keeps
/// nobody out of the log, puts nobody on a device that is not theirs, and
/// the same entry with the right certificate makes it good.
#[test]
fn a_member_comes_back_on_a_device_they_certified_or_on_none() {
    let (mut before, _, entries) = restored();
    let admits = &entries[3];
    let theirs = admits.device.clone().expect("his device").statement;
    let (theo, vera) = (before.id("theo"), before.id("vera"));
    let with = |device: Option<DeviceCertificate>| {
        extend(&Logged {
            device,
            ..admits.clone()
        })
    };
    let certified = |key: &str, change: &dyn Fn(&mut MemberDevice)| {
        let mut device = theirs.clone();
        change(&mut device);
        with(Some(signed(&org(HARBOR), key, device)))
    };
    let key = |name: &str| TestKeys::public(name);
    let wrong = [
        ("no device", with(None)),
        ("someone else's", with(entries[0].device.clone())),
        (
            "one that vera made up",
            certified("vera person", &|it| it.device_key = key("vera other")),
        ),
        (
            "his word on someone else's device",
            certified("theo person", &|it| it.principal = vera.clone()),
        ),
        // What a join would not take either.
        (
            "one key for both",
            certified("theo person", &|it| it.device_key = key("theo person")),
        ),
        (
            "a backend",
            certified("theo person", &|it| {
                it.device_kind = DeviceKind::new("backend").expect("valid");
            }),
        ),
        (
            "an id no member's device has",
            certified("theo person", &|it| {
                it.device = DeviceId::new("device_paired-phone").expect("valid");
            }),
        ),
    ];
    let older = before.host.clone();
    for (what, first) in &wrong {
        before.host = older.clone();
        assert_eq!(before.run("vera", first), Ok(Reply::Done), "{what}");
        assert!(before.host.person(&theo).is_some_and(|it| it.is_in()));
        let written = before.host.written();
        for (_, again) in &wrong {
            assert_eq!(before.run("vera", again), Ok(Reply::Done));
        }
        assert_eq!(before.host.written(), written, "{what}");
        assert!(before.host.devices_of(&theo, NOW, 10).is_empty(), "{what}");
        assert!(before.hello("theo").is_err(), "{what}");

        assert_eq!(before.run("ada", &extend(admits)), Ok(Reply::Done));
        assert!(before.hello("theo").is_ok(), "{what}");
    }
    // Once he is on it he stays on it, whatever else he certified.
    let written = before.host.written();
    let another = certified("theo person", &|it| {
        it.device = DeviceId::new("mdev-another").expect("valid");
        it.device_key = key("theo other");
    });
    assert_eq!(before.run("ada", &another), Ok(Reply::Done));
    assert_eq!(before.host.written(), written);

    // Someone who is gone gets none.
    before.host = older;
    assert_eq!(before.run("vera", &with(None)), Ok(Reply::Done));
    before.remove("ada", "theo");
    assert_eq!(before.run("ada", &extend(admits)), Ok(Reply::Done));
    assert!(before.host.devices_of(&theo, NOW, 10).is_empty());
}

/// A device's id is one device's. Whoever waits under it gives way, and
/// whoever was shown it in a join that had not come further joins no more.
#[test]
fn nobody_waits_under_the_id_of_a_members_device() {
    for (waits, late) in [(true, false), (true, true), (false, false)] {
        let (mut before, _, entries) = restored();
        let eve = before.invite("eve", "organization.member", &[]);
        let challenge = before.challenge(&eve);
        let asks = JoinerFrame::Request(Box::new(eve.request(&challenge)));
        if waits {
            assert!(before.send(&eve, &asks).is_ok());
        }
        let mut theirs = entries[3].device.clone().expect("his device").statement;
        theirs.device = challenge.device.clone();
        let device = Some(signed(&org(HARBOR), "theo person", theirs));
        let back = Logged {
            device,
            ..entries[3].clone()
        };
        if late {
            let alone = Logged {
                device: None,
                ..back.clone()
            };
            assert_eq!(before.run("vera", &extend(&alone)), Ok(Reply::Done));
        }
        let outcome = before.decide("ada", &extend(&back)).expect("taken");
        let closes = Effect::CloseConnections {
            devices: vec![challenge.device.clone()],
        };
        assert_eq!(outcome.effects == [closes], waits);
        assert_eq!(before.run("ada", &extend(&back)), Ok(Reply::Done));
        assert_eq!(before.host.person_record(&challenge.principal), None);
        let theos = |team: &Team| {
            let device = team.host.device_record(&challenge.device);
            device.map(|device| device.principal) == Some(team.id("theo"))
        };
        assert!(theos(&before));
        assert_eq!(before.send(&eve, &asks), Err(Refusal::InviteUsed));
        assert!(theos(&before));
    }
}

/// Anyone may name a key, and only whose it is signs with it.
#[test]
fn someone_who_waits_with_a_members_device_key_is_in_nobodys_way() {
    let (mut before, _, entries) = restored();
    let mut eve = before.invite("eve", "organization.member", &[]);
    eve.newcomer.device_key = TestKeys::public("theo device");
    let waits = before.ask_to_join(&eve).principal;
    assert_eq!(before.run("ada", &extend(&entries[3])), Ok(Reply::Done));
    assert!(before.hello("theo").is_ok());
    assert!(before.host.person_record(&waits).is_some());
}

/// A host takes the same entries into its log as beside it. Otherwise one it
/// took could never be kept once another has its place, nor a removal that
/// follows it.
#[test]
fn an_entry_says_no_more_in_the_log_than_beside_it() {
    let (mut before, _, entries) = restored();
    let Change::Member { member, .. } = &entries[3].entry.statement.change else {
        panic!("Theo came");
    };
    let mut named = |length: usize| {
        let member = Member {
            display_name: "x".repeat(length),
            ..member.clone()
        };
        let by = before.id("ada");
        let back = Logged {
            entry: before.next_entry("ada", Change::Member { by, member }),
            device: entries[3].device.clone(),
        };
        before.run("ada", &extend(&back))
    };
    let too_long = Refusal::InvalidName("too_long".into());
    assert_eq!(named(MAX_NAME_BYTES + 1), Err(too_long));
    assert_eq!(named(MAX_NAME_BYTES), Ok(Reply::Done));
}

/// Someone a newer build let in as something this one does not know is in,
/// and has nothing here. What follows their entry is taken as ever.
#[test]
fn a_role_of_a_newer_build_keeps_no_entry_away() {
    let (before, _, entries) = restored();
    let Change::Member { member, .. } = &entries[3].entry.statement.change else {
        panic!("Theo came");
    };
    for name in ["organization.guest", "conversation.member"] {
        let mut team = Team::founded("mina");
        team.host = before.host.clone();
        team.people = before.people.clone();
        let by = team.id("ada");
        let member = Member {
            role: role(name),
            ..member.clone()
        };
        let back = Logged {
            entry: team.next_entry("ada", Change::Member { by, member }),
            device: entries[3].device.clone(),
        };
        assert_eq!(team.run("vera", &extend(&back)), Ok(Reply::Done), "{name}");
        team.remove("ada", "vera");
        let theo = team.id("theo");
        assert_eq!(team.log().head(), team.host.head());
        assert_eq!(team.log().person(&theo), team.host.person(&theo));
        assert!(team.host.person(&theo).is_some_and(|it| it.is_in()));
        assert!(team.host.own_rows(&theo, &harbor()).is_empty());
        assert_eq!(
            team.hello("theo"),
            Err(Refusal::Denied(DenyReason::NoGrant)),
            "{name}"
        );
    }
    assert!(before.hello("vera").is_ok());
}

/// What the log says is a member's is theirs, whoever waits with it: a name
/// or a key. Anyone with a link could otherwise keep a restored host from
/// getting its removals back.
#[test]
fn whoever_only_waits_gives_way_to_a_member_the_log_brings_back() {
    type Takes = fn(&mut support::member::Joining);
    let takes: [(&str, Takes); 2] = [
        ("his handle", |it| {
            it.newcomer.display_name = "theo".to_string();
        }),
        ("his person key", |it| {
            it.newcomer.person_key = TestKeys::public("theo person");
            it.name = "theo".to_string();
        }),
    ];
    for (what, take) in takes {
        let (mut before, now, entries) = restored();
        let mut eve = before.invite("eve", "organization.member", &[]);
        take(&mut eve);
        let challenge = before.challenge(&eve);
        let asks = JoinerFrame::Request(Box::new(eve.request(&challenge)));
        assert!(before.send(&eve, &asks).is_ok(), "{what}");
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
        let waits = before.host.person_record(&challenge.principal);
        assert_eq!(waits, None, "{what}");
        let theo = before.host.person_record(&before.id("theo"));
        let handle = theo.expect("on record").handle;
        assert_eq!(before.host.person_called(&handle), Some(before.id("theo")));
    }
}

/// The copy was made between two frames of a join, after the joiner was told
/// their ids. Asking again by another name, they wait here under the id of
/// the member they are in the log.
#[test]
fn someone_who_asked_again_by_another_name_is_who_the_log_says() {
    let mut now = Team::founded("mina");
    now.add("ada", "organization.owner");
    let theo = now.invite("theo", "organization.member", &[]);
    let challenge = now.challenge(&theo);
    let older = now.host.clone();
    let asks = |joining: &support::member::Joining| {
        JoinerFrame::Request(Box::new(joining.request(&challenge)))
    };
    assert!(now.send(&theo, &asks(&theo)).is_ok());
    let his = (challenge.principal.clone(), challenge.device.clone());
    now.people.insert("theo".to_string(), his);
    now.meet("mina", &theo, &challenge);
    now.confirm("mina", "theo");
    let logged = served(&now, "ada")[2].clone();
    let alone = Logged {
        device: None,
        ..logged.clone()
    };

    let mut before = Team::founded("mina");
    before.people = now.people.clone();
    let mut renamed = theo.clone();
    renamed.newcomer.display_name = "Theodor".to_string();
    // Nor does anyone else with the link become him, whose join it was not.
    let eve = support::member::Joining {
        name: "eve".to_string(),
        newcomer: support::member::newcomer("eve", "Eve"),
        ..theo.clone()
    };
    let closes = [Effect::CloseConnections {
        devices: vec![challenge.device.clone()],
    }];
    for (other, goes_on) in [(&renamed, true), (&eve, false)] {
        for (back, on_his_device) in [(&logged, true), (&alone, false)] {
            before.host = older.clone();
            assert!(before.send(other, &asks(other)).is_ok());
            let policy = before.policy.clone();
            for uses in 1..=3 {
                let used = before.host.greeted(&policy, &challenge.device);
                assert_eq!(used, Ok(uses));
            }
            let outcome = before.decide("ada", &extend(back)).expect("taken");
            assert_eq!(outcome.effects, closes);
            assert_eq!(before.run("ada", &extend(back)), Ok(Reply::Done));
            assert_eq!(before.host.head(), now.host.head());
            assert_eq!(before.handle("theo"), "theo");
            assert!(before.waiting("mina").is_empty());
            // He is on the device he certified, or on none. On theirs he is
            // not.
            let device = before.host.device_record(&challenge.device);
            let his = device.map(|device| device.key == TestKeys::public("theo device"));
            assert_eq!(his, on_his_device.then_some(true));
            assert_eq!(before.hello("theo").is_ok(), on_his_device);
            // With the key it had, it goes on counting.
            let used = before.host.greeted(&policy, &challenge.device);
            let counts = if goes_on { 4 } else { 1 };
            assert_eq!(used.ok(), on_his_device.then_some(counts));
            // And nobody asks a second time under the id of a member.
            assert_eq!(before.send(other, &asks(other)), Err(Refusal::InviteUsed));
            assert_eq!(before.handle("theo"), "theo");
        }
    }
}

fn keep(entry: &LogEntry) -> Command {
    Command::KeepSuperseded {
        entry: boxed(entry),
    }
}

/// A restored host whose owner let Zoe in before anyone gave it back what it
/// had lost: Theo's entry, and Vera's removal by Ada.
fn raced() -> (Team, Vec<LogEntry>) {
    let (mut host, _, entries) = restored();
    host.add("zoe", "organization.member");
    let lost = entries[3..].iter().map(|logged| logged.entry.clone());
    (host, lost.collect())
}

/// Someone who never saw the lost entries signed another in their place. The
/// host goes on with that one, and keeps the others for whoever reads its
/// log: they say that Vera had gone.
#[test]
fn what_an_app_set_aside_is_kept_beside_the_log() {
    let (mut team, lost) = raced();
    let head = team.host.head();
    // Ada's app learns what happened: its entry came too late here, and the
    // next belongs to another history.
    let back = |entry: &LogEntry| Command::ExtendLog {
        entry: boxed(entry),
        device_certificate: None,
    };
    assert_eq!(
        team.run("ada", &back(&lost[0])),
        Err(Refusal::LogOutOfOrder { seq: head.seq })
    );
    assert_eq!(
        team.run("ada", &back(&lost[1])),
        Err(Refusal::LogConflict(head))
    );
    // In their order: one without the entry before it has no place.
    assert_eq!(
        team.run("ada", &keep(&lost[1])),
        Err(Refusal::LogConflict(head))
    );
    let people = served(&team, "mina");
    let watching = team.watch("mina", None);
    // However much everyone else wrote, they are kept: nothing others write
    // holds back what says who went.
    let everyones = dure_team::host::Change::SetLimit {
        limit: LimitKind::new("organization.events").expect("a limit"),
        place: LimitPlace::Organization,
        to: Some(Limit {
            max: 1,
            window_ms: Some(600_000),
        }),
    };
    team.host.apply(vec![everyones]);
    for entry in &lost {
        assert_eq!(team.run("ada", &keep(entry)), Ok(Reply::Done));
    }
    // Whoever watches is told the log has more, and reads it there.
    let told = team.watch("mina", Some(watching.cursor)).events;
    assert_eq!(told, [Event::Members]);
    // The same again, and one the log has, change nothing.
    let written = team.host.written();
    for entry in lost.iter().chain(people.iter().map(|logged| &logged.entry)) {
        assert_eq!(team.run("mina", &keep(entry)), Ok(Reply::Done));
    }
    assert_eq!(team.host.written(), written);

    // Nothing they say holds here, until an owner signs it again.
    assert_eq!(team.host.head(), head);
    assert_eq!(served(&team, "mina"), people);
    assert!(team.hello("vera").is_ok());
    assert!(team.host.person_called(&lost_handle(&lost[0])).is_none());
    for reader in ["mina", "zoe"] {
        let (log, superseded) = team.membership_read_by(reader);
        assert_eq!(log.head(), head);
        assert_eq!(superseded, lost);
    }
    team.remove("ada", "vera");
    assert!(matches!(team.hello("vera"), Err(Refusal::Revoked { .. })));
}

fn lost_handle(entry: &LogEntry) -> dure_team::id::Handle {
    match &entry.statement.change {
        Change::Member { member, .. } => member.handle.clone(),
        other => panic!("{other:?}"),
    }
}

/// An entry is kept where its number, the entry before it and its signature
/// hold. Its signer's key is the one they were given on the way there, not
/// what the log gave someone else since.
#[test]
fn only_what_holds_is_kept_beside_the_log() {
    let (mut team, lost) = raced();
    let head = team.host.head();
    let at = |seq| LogHead {
        seq,
        hash: team.host.hash_at(seq).expect("an entry"),
    };
    let after = |entry: &LogEntry| LogHead {
        seq: entry.statement.seq,
        hash: entry.hash(&org(HARBOR)).expect("an entry this build knows"),
    };
    let goes = |name: &str| Change::Leave {
        departed: team.departed(name),
    };
    // On this branch Theo has the id that the host's log gave to Zoe.
    let Change::Member { member, .. } = &lost[0].statement.change else {
        panic!("Theo came");
    };
    let theo = &Member {
        principal: team.id("zoe"),
        ..member.clone()
    };
    let by = team.id("ada");
    let came = Change::Member {
        by: by.clone(),
        member: theo.clone(),
    };
    let came = entry("ada person", at(3), came);
    let departed = team.departed("vera");
    let went = Change::Removal { by, departed };
    let lost = [came.clone(), entry("ada person", after(&came), went)];
    let theo_goes = Change::Leave {
        departed: Departed {
            principal: theo.principal.clone(),
            person_key: theo.person_key,
            at_ms: 1,
        },
    };
    let unsigned = || Refusal::InvalidSignature("leave".into());
    let out_of_order = Refusal::LogOutOfOrder { seq: head.seq };
    let skips = LogHead {
        seq: 5,
        ..after(&lost[0])
    };
    let long = Change::Member {
        by: team.id("vera"),
        member: Member {
            display_name: "x".repeat(MAX_NAME_BYTES + 1),
            ..theo.clone()
        },
    };
    let mut newer = entry("ada person", at(3), goes("ada"));
    newer.statement.change = Change::Unknown;
    let cases = [
        (
            "the log's next entry",
            entry("ada person", head, goes("ada")),
            out_of_order.clone(),
        ),
        (
            "another first entry",
            entry("mina person", LogHead::START, goes("mina")),
            out_of_order.clone(),
        ),
        (
            "a number is left out",
            entry("ada person", skips, goes("ada")),
            out_of_order,
        ),
        (
            "nobody signed it",
            entry("mina person", at(3), goes("ada")),
            unsigned(),
        ),
        (
            "its signer came later",
            entry("zoe person", at(3), goes("zoe")),
            unsigned(),
        ),
        (
            "its signer is someone else there",
            entry("zoe person", after(&lost[0]), goes("zoe")),
            unsigned(),
        ),
        (
            "it says more than one may",
            entry("vera person", at(3), long),
            Refusal::InvalidName("too_long".into()),
        ),
        ("a change of a newer build", newer, Refusal::Unsupported),
    ];
    let kept = [
        lost[0].clone(),
        // Whoever an entry beside the log let in signs there with their key.
        entry("theo person", after(&lost[0]), theo_goes.clone()),
        // It leaves the log where it likes, also more than once.
        lost[1].clone(),
        entry("ada person", at(2), goes("ada")),
        // Whether its signer may is for its readers.
        entry(
            "vera person",
            at(3),
            Change::Removal {
                by: team.id("vera"),
                departed: team.departed("mina"),
            },
        ),
    ];
    assert_eq!(team.run("vera", &keep(&kept[0])), Ok(Reply::Done));
    for (what, entry, refusal) in &cases {
        let refused = team.run("vera", &keep(entry));
        assert_eq!(refused.as_ref(), Err(refusal), "{what}");
    }
    for entry in &kept {
        assert_eq!(team.run("vera", &keep(entry)), Ok(Reply::Done));
    }
    assert_eq!(team.membership_read_by("mina").1, kept);
    assert!(team.hello("mina").is_ok() && team.hello("ada").is_ok());

    // An id that is given a second time keeps its first key.
    let again = Member {
        person_key: TestKeys::public("eve person"),
        ..theo.clone()
    };
    let again = entry(
        "ada person",
        after(&lost[0]),
        Change::Member {
            by: team.id("ada"),
            member: again,
        },
    );
    let goes = |key: &str| keep(&entry(key, after(&again), theo_goes.clone()));
    let (by_eve, by_theo) = (goes("eve person"), goes("theo person"));
    assert_eq!(team.run("vera", &keep(&again)), Ok(Reply::Done));
    assert_eq!(team.run("vera", &by_eve), Err(unsigned()));
    assert_eq!(team.run("vera", &by_theo), Ok(Reply::Done));
}

/// An entry beside the log comes with a device only when it names a person the
/// log has, with their key. The id alone may be someone else's here, or of
/// someone who waits and is nobody's to see but the owner's who invited them.
#[test]
fn an_entry_beside_the_log_shows_no_one_elses_device() {
    let (mut team, lost) = raced();
    let eve = team.invite("eve", "organization.member", &[]);
    team.ask_to_join(&eve);
    let at = LogHead {
        seq: 3,
        hash: team.host.hash_at(3).expect("an entry"),
    };
    let Change::Member { member, .. } = &lost[0].statement.change else {
        panic!("Theo came");
    };
    let named = |team: &Team, name: &str, key: &str| {
        let member = Member {
            principal: team.id(name),
            person_key: TestKeys::public(key),
            ..member.clone()
        };
        let by = team.id("ada");
        entry("ada person", at, Change::Member { by, member })
    };
    let cases = [
        ("eve", "made up", false),
        ("eve", "eve person", false),
        ("zoe", "made up", false),
        ("zoe", "zoe person", true),
    ];
    for (name, key, _) in cases {
        let beside = keep(&named(&team, name, key));
        assert_eq!(team.run("vera", &beside), Ok(Reply::Done));
    }
    let Ok(Answer::Members(page)) = team.ask("vera", &log_after(0, 0, 50)) else {
        panic!("a page");
    };
    let shown: Vec<bool> = page
        .superseded
        .iter()
        .map(|it| it.device.is_some())
        .collect();
    assert_eq!(shown, cases.map(|(.., shown)| shown));
    // In the log itself each comes with their own.
    assert!(page.entries.iter().all(|logged| logged.device.is_some()));
}

/// They come behind the log, which says how to read them.
#[test]
fn what_is_kept_beside_the_log_is_read_after_it() {
    let (mut team, lost) = raced();
    for entry in &lost {
        assert_eq!(team.run("ada", &keep(entry)), Ok(Reply::Done));
    }
    for (after, have, limit, entries, superseded, more) in [
        (0, 0, 3, 3, 0, true),
        // The log fills the page, and something is left behind it.
        (0, 0, 4, 4, 0, true),
        (0, 0, 5, 4, 1, true),
        (0, 0, 6, 4, 2, false),
        (3, 1, 2, 1, 1, false),
        (4, 0, 1, 0, 1, true),
        (4, 2, 10, 0, 0, false),
        (4, u64::MAX, 10, 0, 0, false),
    ] {
        let case = (after, have, limit);
        let Ok(Answer::Members(page)) = team.ask("zoe", &log_after(after, have, limit)) else {
            panic!("a page");
        };
        let found = (page.entries.len(), page.superseded.len(), page.more);
        assert_eq!(found, (entries, superseded, more), "{case:?}");
        let from = (have as usize).min(lost.len());
        let beside: Vec<_> = page.superseded.into_iter().map(|it| it.entry).collect();
        assert_eq!(beside, lost[from..from + superseded], "{case:?}");
    }
}

/// Anyone can sign such entries without end.
#[test]
fn only_so_many_entries_are_kept_beside_the_log() {
    let (mut team, lost) = raced();
    team.without_hurry();
    let at = LogHead {
        seq: 3,
        hash: team.host.hash_at(3).expect("an entry"),
    };
    let departed = team.departed("vera");
    let leaves = |at_ms: u64| {
        let departed = Departed {
            at_ms,
            ..departed.clone()
        };
        keep(&entry("vera person", at, Change::Leave { departed }))
    };
    let most = u64::from(dure_team::admission::MEMBER_SUPERSEDED.default.max);
    for at_ms in 0..most {
        assert_eq!(team.run("vera", &leaves(at_ms)), Ok(Reply::Done));
    }
    assert!(matches!(
        team.run("vera", &leaves(most)),
        Err(Refusal::Limited { limit, until_ms: None, .. })
            if limit.as_str() == "member.superseded"
    ));
    // What she used up was her own.
    for entry in &lost {
        assert_eq!(team.run("ada", &keep(entry)), Ok(Reply::Done));
    }
    // Nor as fast as they like.
    let (mut team, _) = raced();
    let limited = (0..most).find_map(|at_ms| team.run("vera", &leaves(at_ms)).err());
    assert!(matches!(
        limited,
        Some(Refusal::Limited { limit, until_ms: Some(_), .. })
            if limit.as_str() == "member.changes"
    ));
}

/// The log alone says who is in. A device certificate proves only who signed
/// it, and an invite's key proves nothing, so whatever either names keeps no
/// entry away, and no removal behind it.
#[test]
fn nothing_outside_the_log_keeps_a_host_from_its_entries() {
    let mut now = Team::founded("mina");
    now.add("ada", "organization.owner");
    now.add("vera", "organization.viewer");
    let older = now.host.clone();
    now.add("theo", "organization.member");
    now.add("zoe", "organization.member");
    now.remove("mina", "vera");
    let entries = served(&now, "mina");
    let again = || {
        let mut team = Team::founded("mina");
        team.host = older.clone();
        team.people = now.people.clone();
        team
    };
    let gets_it_all_back = |team: &mut Team, what: &str| {
        for logged in &entries[3..] {
            let given = team.run("mina", &extend(logged));
            assert_eq!(given, Ok(Reply::Done), "{what}");
        }
        assert_eq!(team.host.head(), now.host.head(), "{what}");
        assert!(matches!(team.hello("vera"), Err(Refusal::Revoked { .. })));
        assert!(team.hello("theo").is_ok(), "{what}");
    };

    // Theo's word that a device of Zoe's is his, sent before she is back.
    let zoes = now.device("zoe");
    let key = |name: &str| TestKeys::public(name);
    type Claims<'a> = &'a dyn Fn(&mut MemberDevice);
    let claims: [(&str, bool, Claims); 3] = [
        ("her device", false, &|it| it.device = zoes.clone()),
        ("her device's key", true, &|it| {
            it.device_key = key("zoe device")
        }),
        ("her person key", true, &|it| {
            it.device_key = key("zoe person")
        }),
    ];
    for (what, reaches, claim) in claims {
        let mut team = again();
        let mut device = entries[3].device.clone().expect("his device").statement;
        claim(&mut device);
        let theirs = team.people.get_mut("theo").expect("Theo");
        theirs.1 = device.device.clone();
        let first = Logged {
            device: Some(signed(&org(HARBOR), "theo person", device)),
            ..entries[3].clone()
        };
        assert_eq!(team.run("vera", &extend(&first)), Ok(Reply::Done));
        gets_it_all_back(&mut team, what);
        // She is in the log again, and on her device if it is still hers.
        let zoe = team.id("zoe");
        assert!(team.host.person(&zoe).is_some_and(|person| person.is_in()));
        assert_eq!(team.hello("zoe").is_ok(), reaches, "{what}");
        // Once he is gone, so is his word.
        team.remove("mina", "theo");
        let back = team.decide("mina", &extend(&entries[4])).expect("taken");
        // What he has open under her device's id is not taken for hers.
        let closes = Effect::CloseConnections {
            devices: vec![zoes.clone()],
        };
        assert_eq!(back.effects == [closes], !reaches, "{what}");
        assert_eq!(team.run("mina", &extend(&entries[4])), Ok(Reply::Done));
        assert!(team.hello("zoe").is_ok(), "{what}");
        assert_eq!(team.host.devices_of(&zoe, NOW, 10), [team.device("zoe")]);
    }

    // An owner's invite with a key of someone who is not back yet.
    for taken in ["theo person", "theo device", "zoe person", "zoe device"] {
        let mut team = again();
        let statement = team.invitation("ada", taken, "organization.member", &[]);
        assert!(team.run("ada", &Command::Invite { statement }).is_ok());
        gets_it_all_back(&mut team, taken);
        assert!(team.hello("zoe").is_ok(), "{taken}");
    }
}

/// Someone who waited when the copy was made, by whose time the entry comes
/// late, swept or not. And the owner who confirmed them is told the truth.
#[test]
fn someone_who_waited_in_the_copy_is_let_in_however_late() {
    let mut now = Team::founded("mina");
    now.add("ada", "organization.owner");
    now.channel("mina", "plans", Visibility::Private);
    let theo = now.invite("theo", "organization.member", &["plans"]);
    let challenge = now.ask_to_join(&theo);
    let older = now.host.clone();
    now.meet("mina", &theo, &challenge);
    let confirm = now.confirming("mina", "theo");
    let nothing = Reply::Confirmed { left_out: vec![] };
    assert_eq!(now.run("mina", &confirm), Ok(nothing));
    let back = extend(&served(&now, "ada")[2]);
    for (late, swept) in [(0, false), (7 * DAY, false), (7 * DAY, true)] {
        let mut team = Team::founded("mina");
        team.host = older.clone();
        team.people = now.people.clone();
        if swept {
            assert_eq!(team.host.forget(&team.policy, NOW + late), 1);
        }
        assert_eq!(team.run_at("ada", NOW + late, &back), Ok(Reply::Done));
        assert!(team.ask_at("theo", NOW + late, &Query::Hello).is_ok());
        // Which channels they were in was lost with the copy. Of someone it
        // had forgotten, the host no longer knows what they were invited to.
        assert!(team.conversations("theo").is_empty());
        let told = match swept {
            true => Err(Refusal::AlreadyMember),
            false => Ok(Reply::Confirmed {
                left_out: vec![conversation("plans")],
            }),
        };
        assert_eq!(team.run_at("mina", NOW + late, &confirm), told);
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
    // A device of hers is not his for saying so. He is in all the same, and
    // with a key of hers on a device that he cannot use.
    let adas = before.device("ada");
    for (what, on_one, back) in [
        (
            "ada's device",
            false,
            taken(&|device| device.device = adas.clone()),
        ),
        (
            "ada's device key",
            true,
            taken(&|device| device.device_key = TestKeys::public("ada device")),
        ),
        (
            "ada's person key",
            true,
            taken(&|device| device.device_key = TestKeys::public("ada person")),
        ),
    ] {
        let mut host = before.host.clone();
        let caller = before.caller("mina", Attested::Present);
        let hers = host.device_record(&adas);
        assert_eq!(host.run(&before.policy, &caller, &back), Ok(Reply::Done));
        assert_eq!(host.device_record(&adas), hers, "{what}");
        let theo = before.id("theo");
        assert!(host.person(&theo).is_some_and(|person| person.is_in()));
        assert_eq!(
            !host.devices_of(&theo, NOW, 10).is_empty(),
            on_one,
            "{what}"
        );
    }

    // Nor an id that is no person's: an open invite is a principal too.
    let open = before.invite("zoe", "organization.member", &[]);
    let invite = PrincipalId::of_invite(&open.invite);
    let Change::Member { by, member } = &entries[3].entry.statement.change else {
        panic!("Theo came");
    };
    let mut device = entries[3].device.clone().expect("his device").statement;
    device.principal = invite.clone();
    let as_the_invite = Command::ExtendLog {
        entry: Box::new(before.next_entry(
            "mina",
            Change::Member {
                by: by.clone(),
                member: Member {
                    principal: invite,
                    ..member.clone()
                },
            },
        )),
        device_certificate: Some(Box::new(signed(&org(HARBOR), "theo person", device))),
    };
    assert_eq!(by, &before.id("mina"));
    assert_eq!(before.run("ada", &as_the_invite), Err(Refusal::KeyInUse));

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
