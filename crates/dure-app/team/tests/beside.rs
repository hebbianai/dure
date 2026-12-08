//! What an app makes of a log that a host went back from: the entries beside
//! it, what two readers of one app have seen, and what proves a removal.

mod support;

use dure_team::id::{Handle, OrgId, PrincipalId, RoleName};
use dure_team::identity::{
    Change, Departed, LogEntry, LogHead, Member, Membership, MembershipLog, PersonRef, Seen, Trust,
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

fn root() -> dure_team::identity::PublicKey {
    who("mina").person_key
}

/// The log that `reader` reads, with what they have seen before.
fn read(reader: &str, seen: Seen, entries: &[LogEntry]) -> MembershipLog {
    let mut log = MembershipLog::read_by(who(reader).person_key, seen);
    log.extend(&harbor(), &root(), &TestKeys::default(), entries)
        .expect("the log holds");
    log
}

fn beside(
    log: &mut MembershipLog,
    entries: &[LogEntry],
    superseded: &[&LogEntry],
) -> Vec<MembershipLog> {
    let others = superseded.iter().copied();
    log.read_beside(&harbor(), &root(), &TestKeys::default(), entries, others)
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
    let entries = [first, second, zoe_came.clone()];
    let mut log = read("zoe", Seen::default(), &entries);
    let before = log.clone();

    let histories = beside(&mut log, &entries, &[&theo_came, &kim_came, &ada_went]);
    // By the log, all is as it was: Ada is in it, and Theo was never there.
    assert_eq!(log.head(), before.head());
    assert!(log.people().eq(before.people()));
    assert!(log.person(&id("ada")).is_some_and(|ada| ada.is_in()));
    assert_eq!(log.person(&id("theo")), None);
    // And Ada has gone for this app: what she signs from now on is passed
    // over. An owner's app lets nobody in with a key that was used there.
    assert!(log.saw_go(&who("ada").person_key));
    assert!(log.seen().named(&who("theo")));
    let late = admits(head_of(&zoe_came), "ada", "eve", "owner");
    log.extend(&harbor(), &root(), &TestKeys::default(), [&late])
        .expect("it holds");
    assert!(!log.person(&id("eve")).is_some_and(|eve| eve.is_in()));

    // The other history is whole, so a message that names it can be checked.
    let [history] = histories.as_slice() else {
        panic!("one history: {histories:?}");
    };
    assert_eq!(history.head(), head_of(&ada_went));
    let theo = history.person(&id("theo")).expect("he came there");
    assert!(theo.is_in() && theo.was_in_at(3));
    assert!(!history.person(&id("ada")).is_some_and(|ada| ada.is_in()));
    assert!(history.seen().named(&who("zoe")));
    // An entry of it proves no removal any more: the app has read it.
    let trust = Trust {
        organization: &harbor(),
        root_key: &root(),
        log: &before,
        keys: &TestKeys::default(),
    };
    assert!(trust.proves_removal(&who("ada"), &ada_went));
    let read_both = read("ada", log.seen().clone(), &entries);
    let trust = Trust {
        log: &read_both,
        ..trust
    };
    assert!(!trust.proves_removal(&who("ada"), &ada_went));
}

/// The reader's own person never counts as gone by what is beside the log.
#[test]
fn nobody_goes_for_themselves_beside_the_log() {
    let [first, second] = two_owners();
    let mina_went = removes(head_of(&second), "ada", "mina");
    let theo_came = admits(head_of(&second), "mina", "theo", "member");
    let entries = [first, second, theo_came];
    for (reader, gone) in [("mina", false), ("theo", true)] {
        let mut log = read(reader, Seen::default(), &entries);
        beside(&mut log, &entries, &[&mina_went]);
        assert_eq!(log.saw_go(&who("mina").person_key), gone, "{reader}");
    }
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
    let d = admits(head_of(&own), "mina", "joe", "member");
    let forged = {
        let mut forged = admits(head_of(&second), "ada", "eve", "owner");
        forged.signature = own.signature;
        forged
    };
    let after_forged = admits(head_of(&forged), "eve", "max", "member");
    let nowhere = admits(head_of(&after_forged), "mina", "max", "member");

    let mut log = read("zoe", Seen::default(), &entries);
    let served = [
        &own,
        &from_one,
        &a,
        &forged,
        &after_forged,
        &b,
        &nowhere,
        &c,
        &a,
        &d,
    ];
    let histories = beside(&mut log, &entries, &served);
    let heads: Vec<LogHead> = histories.iter().map(MembershipLog::head).collect();
    assert_eq!(heads, [&from_one, &b, &c, &d].map(head_of));
    let has = |history: &MembershipLog, name: &str| history.person(&id(name)).is_some();
    for (history, there) in histories.iter().zip([
        ["bob", "mina", "mina"],
        ["theo", "kim", "ada"],
        ["theo", "lee", "ada"],
        ["zoe", "joe", "ada"],
    ]) {
        assert!(there.iter().all(|name| has(history, name)), "{there:?}");
    }
    assert!(!histories.iter().any(|history| has(history, "eve")));
    assert!(!log.seen().named(&who("eve")) && !log.seen().named(&who("max")));

    // With nothing beside the log, or with other entries than this log's,
    // nothing is read and nothing is forgotten.
    let seen = log.seen().clone();
    assert!(beside(&mut log, &entries, &[]).is_empty());
    assert!(beside(&mut log, &entries[..1], &[&b]).is_empty());
    assert!(beside(&mut log, &[], &[&a]).is_empty());
    assert_eq!(log.seen(), &seen);
}

/// Two windows of one app each read something. What is kept holds both, in
/// whatever order they save.
#[test]
fn what_two_readers_saw_is_kept_together() {
    let [first, second] = two_owners();
    let ada_went = removes(head_of(&second), "mina", "ada");
    let theo_came = admits(head_of(&second), "ada", "theo", "member");
    let one = read(
        "zoe",
        Seen::default(),
        &[first.clone(), second.clone(), ada_went],
    );
    let other = read("zoe", Seen::default(), &[first, second, theo_came]);
    let merged = |into: &MembershipLog, from: &MembershipLog| {
        let mut seen = into.seen().clone();
        seen.merge(from.seen());
        seen
    };
    let both = merged(&one, &other);
    assert_eq!(both, merged(&other, &one));
    assert_eq!(both, {
        let mut again = both.clone();
        again.merge(one.seen());
        again
    });
    assert!(both.named(&who("theo")));
    let log = MembershipLog::read_by(who("zoe").person_key, both);
    assert!(log.saw_go(&who("ada").person_key));
}

/// A removal that comes as a proof lies beyond the log. The very next one
/// follows the newest entry, or it belongs to another history.
#[test]
fn a_proof_with_the_next_number_follows_the_newest_entry() {
    let [first, second] = two_owners();
    let third = admits(head_of(&second), "mina", "theo", "member");
    let instead = admits(head_of(&second), "mina", "zoe", "member");
    let log = read("theo", Seen::default(), &[first, second, third.clone()]);
    let trust = Trust {
        organization: &harbor(),
        root_key: &root(),
        log: &log,
        keys: &TestKeys::default(),
    };
    let proves = |proof: &LogEntry| trust.proves_removal(&who("theo"), proof);
    assert!(proves(&removes(head_of(&third), "mina", "theo")));
    assert!(!proves(&removes(head_of(&instead), "mina", "theo")));
    // What lies between is not known of a later one.
    let later = LogHead {
        seq: 8,
        ..head_of(&instead)
    };
    assert!(proves(&removes(later, "mina", "theo")));
    assert!(!proves(&removes(head_of(&instead), "ada", "zoe")));
}
