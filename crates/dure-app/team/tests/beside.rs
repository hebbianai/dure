//! What an app makes of a log that a host went back from: the entries beside
//! it, and what two windows of one app have seen.

mod support;

use dure_team::id::{Handle, OrgId, PrincipalId, RoleName};
use dure_team::identity::{
    BesideRead, Broken, Change, Departed, LogEntry, LogHead, MAX_BESIDE, MAX_PASSED_OVER, Member,
    Membership, MembershipLog, PersonRef, PublicKey, Seen, Trust,
};
use support::keys::TestKeys;
use support::member::entry;
use support::world::{HARBOR, org, principal};

fn person_key(name: &str) -> String {
    format!("{name} person")
}

fn who(name: &str) -> PersonRef {
    PersonRef {
        principal: id(name),
        person_key: TestKeys::public(&person_key(name)),
    }
}

fn id(name: &str) -> PrincipalId {
    principal(&format!("prn-{name}"))
}

/// `by` lets `name` in, after `head`.
fn admits(head: LogHead, by: &str, name: &str, role: &str) -> LogEntry {
    let member = Member {
        principal: id(name),
        person_key: who(name).person_key,
        role: RoleName::new(format!("organization.{role}")).expect("a role"),
        handle: Handle::new(name).expect("a handle"),
        display_name: name.to_string(),
    };
    let by_key = person_key(by);
    entry(&by_key, head, Change::Member { by: id(by), member })
}

/// `by` takes `name` out, after `head`.
fn removes(head: LogHead, by: &str, name: &str) -> LogEntry {
    let PersonRef {
        principal,
        person_key: key,
    } = who(name);
    let departed = Departed {
        principal,
        person_key: key,
        at_ms: 1,
    };
    let by_key = person_key(by);
    entry(
        &by_key,
        head,
        Change::Removal {
            by: id(by),
            departed,
        },
    )
}

fn head_of(entry: &LogEntry) -> LogHead {
    LogHead {
        seq: entry.statement.seq,
        hash: entry.hash(&harbor()).expect("a known change"),
    }
}

fn harbor() -> OrgId {
    org(HARBOR)
}

fn root() -> PublicKey {
    who("mina").person_key
}

/// The log that `reader` reads, with what they have seen before.
fn read(reader: &str, seen: Seen, entries: &[LogEntry]) -> MembershipLog {
    let mut log = MembershipLog::read_by(who(reader).person_key, seen);
    log.extend(&harbor(), &root(), &TestKeys::default(), entries)
        .expect("the log holds");
    log
}

/// Reads what is beside `log`.
fn beside(log: &mut MembershipLog, superseded: &[&LogEntry]) -> BesideRead {
    let others = superseded.iter().copied();
    log.read_beside(&harbor(), &root(), &TestKeys::default(), others)
}

fn is_in(log: &MembershipLog, name: &str) -> bool {
    log.person(&id(name)).is_some_and(|person| person.is_in())
}

/// Mina and Ada, both owners.
fn two_owners() -> [LogEntry; 2] {
    let first = admits(LogHead::START, "mina", "mina", "owner");
    let second = admits(head_of(&first), "mina", "ada", "owner");
    [first, second]
}

/// The host lost that Theo came and that Ada was removed, and Zoe was let in
/// instead. An app that never held the lost entries reads them beside the log.
#[test]
fn what_happened_beside_the_log_is_seen_and_changes_nobody_s_place() {
    let [first, second] = two_owners();
    let theo_came = admits(head_of(&second), "ada", "theo", "member");
    let kim_came = admits(head_of(&theo_came), "mina", "kim", "member");
    let ada_went = removes(head_of(&kim_came), "mina", "ada");
    let zoe_came = admits(head_of(&second), "mina", "zoe", "member");
    let entries = [first, second.clone(), zoe_came.clone()];
    let mut log = read("zoe", Seen::default(), &entries);
    let before = log.clone();

    assert_eq!(
        beside(&mut log, &[&theo_came, &kim_came, &ada_went]),
        BesideRead::All
    );
    // By the log, all is as it was: Ada is in it, and Theo was never there.
    assert_eq!(log.head(), before.head());
    assert!(log.people().eq(before.people()));
    assert!(is_in(&log, "ada"));
    assert_eq!(log.person(&id("theo")), None);
    // And Ada has gone for this app: what she signs from now on is passed
    // over. An owner's app lets nobody in with a key that was used there.
    assert!(log.saw_go(&who("ada").person_key));
    assert!(log.seen().named(&who("theo")));
    let late = admits(head_of(&zoe_came), "ada", "eve", "owner");
    log.extend(&harbor(), &root(), &TestKeys::default(), [&late])
        .expect("it holds");
    assert!(!is_in(&log, "eve"));

    // The log as it stood at any entry of either history, for the messages
    // that name it.
    let at = |entry: &LogEntry| log.history(head_of(entry)).expect("a history");
    let there = at(&ada_went);
    assert_eq!(there.head(), head_of(&ada_went));
    assert!(is_in(&there, "theo") && is_in(&there, "kim"));
    assert!(!is_in(&there, "ada") && !is_in(&there, "zoe"));
    assert!(is_in(&at(&kim_came), "ada"));
    let early = at(&theo_came);
    assert!(is_in(&early, "ada") && is_in(&early, "theo") && !is_in(&early, "kim"));
    let here = at(&zoe_came);
    assert!(is_in(&here, "zoe") && !is_in(&here, "theo"));
    assert!(!is_in(&at(&second), "zoe"));
    let nowhere = LogHead {
        seq: 4,
        ..head_of(&ada_went)
    };
    assert_eq!(log.history(nowhere), None);
    // Whoever the app saw go has gone in each of them.
    assert!(here.saw_go(&who("ada").person_key));

    // A removal there proves nothing by itself. What it belongs to may be the
    // log the host has now, and then the app reads that.
    let trust = Trust {
        organization: &harbor(),
        root_key: &root(),
        log: &before,
        keys: &TestKeys::default(),
    };
    assert!(!trust.proves_removal(&who("ada"), &ada_went));
    let trust = Trust {
        log: &there,
        ..trust
    };
    assert!(trust.was_removed(&who("ada")));
}

/// What someone signed after they went counts in no history, and neither does
/// what anyone signs whom they let in there. What they did before stands.
#[test]
fn whoever_went_signs_nothing_beside_the_log_either() {
    let [first, second] = two_owners();
    let before_she_went = admits(head_of(&second), "ada", "theo", "member");
    let ada_went = removes(head_of(&second), "mina", "ada");
    let entries = [first, second.clone(), ada_went];
    let eve_came = admits(head_of(&second), "ada", "eve", "owner");
    let mina_went = removes(head_of(&eve_came), "eve", "mina");
    let mut log = read("zoe", Seen::default(), &entries);
    assert_eq!(beside(&mut log, &[&eve_came, &mina_went]), BesideRead::All);
    assert!(!log.saw_go(&who("mina").person_key));
    let there = log.history(head_of(&mina_went)).expect("it holds");
    assert!(!is_in(&there, "eve") && is_in(&there, "mina"));

    // An app that had read her entry before she went keeps it.
    let held = [entries[0].clone(), second, before_she_went.clone()];
    let seen = read("zoe", Seen::default(), &held).seen().clone();
    let mut log = read("zoe", seen, &entries);
    assert_eq!(beside(&mut log, &[&before_she_went]), BesideRead::All);
    let there = log.history(head_of(&before_she_went));
    assert!(is_in(&there.expect("it holds"), "theo"));
}

/// The reader's own person never counts as gone by what is beside the log. A
/// removal of theirs by someone who has gone since counts nowhere any more,
/// once the app reads again.
#[test]
fn nobody_goes_for_themselves_beside_the_log() {
    let [first, second] = two_owners();
    let mina_went = removes(head_of(&second), "ada", "mina");
    let theo_came = admits(head_of(&second), "mina", "theo", "member");
    let entries = [first.clone(), second.clone(), theo_came];
    for (reader, gone) in [("mina", false), ("theo", true)] {
        let mut log = read(reader, Seen::default(), &entries);
        assert_eq!(beside(&mut log, &[&mina_went]), BesideRead::All);
        assert_eq!(log.saw_go(&who("mina").person_key), gone, "{reader}");
    }
    // She had read it as it happened. Then Ada went, and it is read again.
    let held = [first.clone(), second.clone(), mina_went.clone()];
    let seen = read("mina", Seen::default(), &held).seen().clone();
    let ada_went = removes(head_of(&second), "mina", "ada");
    let mut log = read("mina", seen, &[first, second, ada_went]);
    assert_eq!(beside(&mut log, &[&mina_went]), BesideRead::All);
    let there = log.history(head_of(&mina_went)).expect("it holds");
    assert!(is_in(&there, "mina"));
}

/// Several histories may leave the log, at one entry or at several, and part
/// again. What is the log's own is nothing beside it.
#[test]
fn each_history_is_read_from_where_it_leaves() {
    let [first, second] = two_owners();
    let own = admits(head_of(&second), "mina", "zoe", "member");
    let entries = [first.clone(), second.clone(), own.clone()];
    let from_one = admits(head_of(&first), "mina", "bob", "member");
    let a = admits(head_of(&second), "ada", "theo", "member");
    let b = admits(head_of(&a), "ada", "kim", "member");
    let c = admits(head_of(&a), "mina", "lee", "member");
    let d = admits(head_of(&b), "mina", "joe", "member");
    let served = [&own, &from_one, &a, &b, &c, &a, &d];

    let mut log = read("zoe", Seen::default(), &entries);
    assert_eq!(beside(&mut log, &served), BesideRead::All);
    let find = |entry: &LogEntry| log.history(head_of(entry));
    let who_is_in = |entry: &LogEntry| -> Vec<String> {
        let history = find(entry).expect("a history");
        let people = history.people().filter(|person| person.is_in());
        people.map(|it| it.member.handle.to_string()).collect()
    };
    assert_eq!(who_is_in(&from_one), ["bob", "mina"]);
    assert_eq!(who_is_in(&b), ["ada", "kim", "mina", "theo"]);
    assert_eq!(who_is_in(&c), ["ada", "lee", "mina", "theo"]);
    assert_eq!(who_is_in(&d), ["ada", "joe", "kim", "mina", "theo"]);
    assert_eq!(who_is_in(&own), ["ada", "mina", "zoe"]);

    // Page by page it comes to the same, and read again it changes nothing.
    let mut again = read("zoe", Seen::default(), &entries);
    for page in served.chunks(2).chain([served.as_slice()]) {
        assert_eq!(beside(&mut again, page), BesideRead::All);
    }
    assert_eq!(again.seen(), log.seen());
    for entry in served {
        let found = again.history(head_of(entry));
        assert_eq!(found, find(entry));
    }
}

/// `entry` with the signature of another.
fn forged(entry: LogEntry) -> LogEntry {
    let signature = two_owners()[0].signature;
    LogEntry { signature, ..entry }
}

/// A host checks what it keeps. One that shows an entry nobody signed wants to
/// hide something behind it or to keep the app busy, and is found out.
#[test]
fn an_entry_that_does_not_hold_ends_the_reading() {
    let [first, second] = two_owners();
    let log = read("zoe", Seen::default(), &[first, second.clone()]);
    let theo_came = admits(head_of(&second), "ada", "theo", "member");
    let ada_went = removes(head_of(&theo_came), "mina", "ada");
    let no_owner = admits(LogHead::START, "eve", "eve", "owner");
    let mut long = admits(head_of(&second), "ada", "eve", "member")
        .statement
        .change;
    if let Change::Member { member, .. } = &mut long {
        member.display_name = "e".repeat(81);
    }
    let mut nowhere = theo_came.clone();
    nowhere.statement.seq = 0;
    for wrong in [
        forged(admits(head_of(&second), "ada", "eve", "owner")),
        forged(removes(head_of(&theo_came), "mina", "ada")),
        // Nobody this history knows, and another first entry than the root's.
        admits(head_of(&second), "eve", "max", "member"),
        no_owner,
        nowhere,
        // A name that no host takes.
        entry(&person_key("ada"), head_of(&second), long),
    ] {
        let mut log = log.clone();
        let found = BesideRead::DoesNotHold(head_of(&wrong));
        assert_eq!(beside(&mut log, &[&theo_came, &wrong, &ada_went]), found);
        // What came before it counts, and nothing of it or after it.
        assert!(log.history(head_of(&theo_came)).is_some());
        assert_eq!(log.history(head_of(&wrong)), None);
        assert!(!log.saw_go(&who("ada").person_key));
        assert!(!log.seen().named(&who("eve")) && !log.seen().named(&who("max")));
        // It is found again each time, and not taken for one that was read.
        assert_eq!(beside(&mut log, &[&wrong]), found);
    }
}

/// An honest host can have what an app cannot judge: a change of a newer build
/// and what follows it. The app reads the others, and knows that it was not all.
#[test]
fn an_app_knows_that_it_left_some_out() {
    let [first, second] = two_owners();
    let log = read("zoe", Seen::default(), &[first, second.clone()]);
    let ada_went = removes(head_of(&second), "mina", "ada");
    let mut newer = ada_went.clone();
    newer.statement.change = Change::Unknown;
    let unread = admits(head_of(&second), "mina", "theo", "member");
    let after_unread = admits(head_of(&unread), "mina", "kim", "member");
    for left_out in [newer.clone(), after_unread.clone()] {
        let mut log = log.clone();
        let read = beside(&mut log, &[&left_out, &ada_went]);
        assert_eq!(read, BesideRead::Partly);
        assert!(log.saw_go(&who("ada").person_key));
        assert!(!log.seen().named(&who("kim")));
    }
    // Without end they come to the limit as well.
    let mut endless = log.clone();
    let newer = std::iter::repeat_n(&newer, 3_000_001);
    let read = endless.read_beside(&harbor(), &root(), &TestKeys::default(), newer);
    assert_eq!(read, BesideRead::Bounded);
    // Once it has the entry before, it reads that one too.
    let mut log = log;
    assert_eq!(beside(&mut log, &[&after_unread]), BesideRead::Partly);
    let read = beside(&mut log, &[&unread, &after_unread]);
    assert_eq!(read, BesideRead::All);
    assert!(log.seen().named(&who("kim")));
}

/// A host decides what it shows, and not how much an app keeps or does. An app
/// knows when it stopped before the end.
#[test]
fn an_app_reads_only_so_much_beside_the_log() {
    let [first, second] = two_owners();
    let log = read("zoe", Seen::default(), &[first, second.clone()]);
    let mut chain: Vec<LogEntry> = Vec::new();
    let mut head = head_of(&second);
    for _ in 0..=MAX_BESIDE {
        // Theo is in none of this: each holds and is passed over.
        let next = removes(head, "mina", "theo");
        head = head_of(&next);
        chain.push(next);
    }
    let all: Vec<&LogEntry> = chain.iter().collect();
    let mut whole = log.clone();
    assert_eq!(beside(&mut whole, &all[..MAX_BESIDE]), BesideRead::All);
    assert_eq!(beside(&mut whole, &all), BesideRead::Bounded);
    let found = |at: usize| whole.history(head_of(&chain[at])).is_some();
    assert!(found(MAX_BESIDE - 1) && !found(MAX_BESIDE));
    // What it has is no more to read.
    assert_eq!(beside(&mut whole, &all[..MAX_BESIDE]), BesideRead::All);

    // One that does not hold took a check as well, each time it was shown.
    let mut tried = log.clone();
    let wrong = forged(removes(head_of(&second), "mina", "ada"));
    for _ in 0..MAX_BESIDE {
        let read = beside(&mut tried, &[&wrong]);
        assert_eq!(read, BesideRead::DoesNotHold(head_of(&wrong)));
    }
    assert_eq!(beside(&mut tried, &[&wrong]), BesideRead::Bounded);
    assert_eq!(beside(&mut tried, &all[..1]), BesideRead::Bounded);

    // Entries that hold, at two places far along in turn: each makes the app
    // look at all that came before. It stops long before it has checked as many
    // as it would.
    let mut busy = log;
    assert_eq!(beside(&mut busy, &all[..4_000]), BesideRead::All);
    let leaves: Vec<LogEntry> = (0..900)
        .map(|nth| {
            let head = head_of(&chain[3_997 + nth % 2]);
            admits(head, "mina", &format!("n{nth}"), "member")
        })
        .collect();
    let leaves: Vec<&LogEntry> = leaves.iter().collect();
    assert_eq!(beside(&mut busy, &leaves[..100]), BesideRead::All);
    assert_eq!(beside(&mut busy, &leaves), BesideRead::Bounded);
}

/// Whoever a log named can sign for it without end, also once they have gone.
/// The log ends where an app would pass over one too many, and only there: an
/// entry that takes effect is read however many came before it.
#[test]
fn an_app_passes_over_only_so_much_of_a_log() {
    let [first, second] = two_owners();
    let ada_went = removes(head_of(&second), "mina", "ada");
    let mut entries = vec![first, second.clone(), ada_went.clone()];
    let mut head = head_of(&ada_went);
    for nth in 0..MAX_PASSED_OVER {
        let next = admits(head, "ada", &format!("n{nth}"), "owner");
        head = head_of(&next);
        entries.push(next);
    }
    let zoe_came = admits(head, "mina", "zoe", "member");
    entries.push(zoe_came.clone());
    let mut log = read("zoe", Seen::default(), &entries);
    assert!(is_in(&log, "zoe"));

    let before = log.clone();
    let one_more = admits(head_of(&zoe_came), "ada", "eve", "owner");
    let theo_came = admits(head_of(&zoe_came), "mina", "theo", "member");
    let keys = TestKeys::default();
    let mut on = |entry| log.extend(&harbor(), &root(), &keys, [entry]);
    for _ in 0..2 {
        assert_eq!(on(&one_more), Err(Broken::TooManyPassedOver));
    }
    // What it has is no more to read, and what takes effect goes on.
    assert_eq!(on(&entries[3]), Ok(()));
    assert_eq!(on(&zoe_came), Ok(()));
    assert_eq!(on(&theo_came), Ok(()));
    assert!(is_in(&log, "theo") && !log.seen().named(&who("eve")));

    // What is beside the log is counted by itself.
    let mut log = before;
    assert_eq!(beside(&mut log, &[&one_more]), BesideRead::All);
    assert!(log.history(head_of(&one_more)).is_some());
}

/// What was read beside a log is right only with what was seen by then. Read
/// again with what another window saved, a log has nothing beside it until
/// that is read too, and then nobody is forgotten and nobody obeyed.
#[test]
fn what_is_beside_a_log_is_read_again_with_it() {
    let [first, second] = two_owners();
    let zoe_came = admits(head_of(&second), "mina", "zoe", "member");
    let entries = [first, second.clone(), zoe_came];
    let ada_went = removes(head_of(&second), "mina", "ada");
    let mut log = read("zoe", Seen::default(), &entries);
    assert_eq!(beside(&mut log, &[&ada_went]), BesideRead::All);
    assert!(log.saw_go(&who("ada").person_key));
    let mut again = read("zoe", Seen::default(), &entries);
    assert_eq!(again.history(head_of(&ada_went)), None);
    assert_eq!(beside(&mut again, &[&ada_went]), BesideRead::All);
    assert!(again.saw_go(&who("ada").person_key));

    // The other window knew that Ada went before she signed this.
    let eve_came = admits(head_of(&second), "ada", "eve", "owner");
    let mina_went = removes(head_of(&eve_came), "eve", "mina");
    let mut misled = read("zoe", Seen::default(), &entries);
    assert_eq!(beside(&mut misled, &[&eve_came]), BesideRead::All);
    let mut again = read("zoe", log.seen().clone(), &entries);
    assert_eq!(
        beside(&mut again, &[&eve_came, &mina_went]),
        BesideRead::All
    );
    assert!(!again.saw_go(&who("mina").person_key));
}

/// A removal that follows the newest entry proves something, until the app has
/// read it beside the log: then the host itself says that it is not in it.
#[test]
fn a_removal_beside_the_log_proves_nothing() {
    let [first, second] = two_owners();
    let zoe_came = admits(head_of(&second), "mina", "zoe", "member");
    let zoe_went = removes(head_of(&zoe_came), "mina", "zoe");
    let mut log = read("zoe", Seen::default(), &[first, second, zoe_came]);
    let proves = |log: &MembershipLog| {
        let trust = Trust {
            organization: &harbor(),
            root_key: &root(),
            log,
            keys: &TestKeys::default(),
        };
        trust.proves_removal(&who("zoe"), &zoe_went)
    };
    assert!(proves(&log));
    assert_eq!(beside(&mut log, &[&zoe_went]), BesideRead::All);
    assert!(!proves(&log));
    // Once the log has it, the log says so.
    log.extend(&harbor(), &root(), &TestKeys::default(), [&zoe_went])
        .expect("it follows");
    assert!(!is_in(&log, "zoe"));
}

/// Two windows of one app read different things. What the second one kept in
/// mind is judged again with what the first one saved: read with that, its log
/// comes to everything that was saved, and to nothing that someone signed after
/// they went.
#[test]
fn an_app_reads_again_with_what_another_window_saved() {
    let [first, second] = two_owners();
    let ada_went = removes(head_of(&second), "mina", "ada");
    let saved = read(
        "zoe",
        Seen::default(),
        &[first.clone(), second.clone(), ada_went],
    );
    // Only then Ada signs, and a host shows it to the window that knows less.
    let eve_came = admits(head_of(&second), "ada", "eve", "owner");
    let mina_went = removes(head_of(&eve_came), "eve", "mina");
    let shown = [first, second, eve_came, mina_went];
    let misled = read("zoe", Seen::default(), &shown);
    assert!(misled.saw_go(&who("mina").person_key));

    let again = read("zoe", saved.seen().clone(), &shown);
    assert!(again.saw_go(&who("ada").person_key));
    assert!(!again.saw_go(&who("mina").person_key));
    assert!(!is_in(&again, "eve"));
}
