//! What an app makes of a log that a host went back from: the entries beside
//! it, and what two windows of one app have seen.

mod support;

use dure_team::id::{Handle, OrgId, PrincipalId, RoleName};
use dure_team::identity::{
    Beside, Change, Departed, LogEntry, LogHead, MAX_BESIDE, Member, Membership, MembershipLog,
    PersonRef, PublicKey, Seen, Trust,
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

/// What `log` finds in the entries beside it.
fn beside(log: &mut MembershipLog, superseded: &[&LogEntry]) -> Beside {
    let mut beside = Beside::default();
    read_on(log, &mut beside, superseded);
    beside
}

fn read_on(log: &mut MembershipLog, beside: &mut Beside, superseded: &[&LogEntry]) {
    let others = superseded.iter().copied();
    log.read_beside(beside, &harbor(), &root(), &TestKeys::default(), others);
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

    let lost = beside(&mut log, &[&theo_came, &kim_came, &ada_went]);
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
    let at = |entry: &LogEntry| log.history(&lost, head_of(entry)).expect("a history");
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
    assert_eq!(log.history(&lost, nowhere), None);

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
    let late = beside(&mut log, &[&eve_came, &mina_went]);
    assert!(!log.saw_go(&who("mina").person_key));
    let there = log.history(&late, head_of(&mina_went)).expect("it holds");
    assert!(!is_in(&there, "eve") && is_in(&there, "mina"));

    // An app that had read her entry before she went keeps it.
    let held = [entries[0].clone(), second, before_she_went.clone()];
    let seen = read("zoe", Seen::default(), &held).seen().clone();
    let mut log = read("zoe", seen, &entries);
    let early = beside(&mut log, &[&before_she_went]);
    let there = log.history(&early, head_of(&before_she_went));
    assert!(is_in(&there.expect("it holds"), "theo"));
}

/// The reader's own person never counts as gone by what is beside the log. A
/// removal of theirs by someone who has gone since counts nowhere any more.
#[test]
fn nobody_goes_for_themselves_beside_the_log() {
    let [first, second] = two_owners();
    let mina_went = removes(head_of(&second), "ada", "mina");
    let theo_came = admits(head_of(&second), "mina", "theo", "member");
    let entries = [first.clone(), second.clone(), theo_came];
    for (reader, gone) in [("mina", false), ("theo", true)] {
        let mut log = read(reader, Seen::default(), &entries);
        beside(&mut log, &[&mina_went]);
        assert_eq!(log.saw_go(&who("mina").person_key), gone, "{reader}");
    }
    // She had read it as it happened. Then Ada went, and it is read again.
    let held = [first.clone(), second.clone(), mina_went.clone()];
    let seen = read("mina", Seen::default(), &held).seen().clone();
    let ada_went = removes(head_of(&second), "mina", "ada");
    let mut log = read("mina", seen, &[first, second, ada_went]);
    let lost = beside(&mut log, &[&mina_went]);
    let there = log.history(&lost, head_of(&mina_went)).expect("it holds");
    assert!(is_in(&there, "mina"));
}

/// Several histories may leave the log, at one entry or at several, and part
/// again. What follows nothing, is not signed by whom it says, or is the log's
/// own is left out, and so is what follows that.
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
    let forged = LogEntry {
        signature: own.signature,
        ..admits(head_of(&second), "ada", "eve", "owner")
    };
    let after_forged = admits(head_of(&forged), "eve", "max", "member");
    let served = [&own, &from_one, &a, &forged, &after_forged, &b, &c, &a, &d];

    let mut log = read("zoe", Seen::default(), &entries);
    let at_once = beside(&mut log, &served);
    let find = |entry: &LogEntry| log.history(&at_once, head_of(entry));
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
    assert_eq!((find(&forged), find(&after_forged)), (None, None));
    assert!(!log.seen().named(&who("eve")) && !log.seen().named(&who("max")));

    // Page by page it comes to the same, and what was read stays read.
    let mut again = read("zoe", Seen::default(), &entries);
    let mut pages = Beside::default();
    for page in served.chunks(2) {
        read_on(&mut again, &mut pages, page);
    }
    assert_eq!((&again, &pages), (&log, &at_once));
    read_on(&mut again, &mut pages, &served);
    assert_eq!((&again, &pages), (&log, &at_once));
    // The log's own entry is not among the others: without it there is nothing.
    assert_eq!(beside(&mut again, &[&own, &second]), Beside::default());
}

/// A host decides what it shows. It does not decide how much an app keeps.
#[test]
fn an_app_reads_only_so_much_beside_the_log() {
    let [first, second] = two_owners();
    let mut log = read("zoe", Seen::default(), &[first, second.clone()]);
    let mut chain: Vec<LogEntry> = Vec::new();
    let mut head = head_of(&second);
    for _ in 0..MAX_BESIDE + 2 {
        // Theo is in none of this: each holds and is passed over.
        let next = removes(head, "mina", "theo");
        head = head_of(&next);
        chain.push(next);
    }
    let all: Vec<&LogEntry> = chain.iter().collect();
    let read = beside(&mut log, &all);
    let found = |at: usize| log.history(&read, head_of(&chain[at])).is_some();
    assert!(found(MAX_BESIDE - 1));
    assert!(!found(MAX_BESIDE));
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
