//! What an app does when its host went back to an older copy of the
//! membership log (contract 4.1, rules 3 and 4, with the lead's ruling of
//! 2026-12-13 on #1402): it sends back what the host lost, follows another
//! history, and its person signs again only what she had signed herself.

mod support;

use dure_team::id::{Handle, OrgId, PrincipalId, RoleName};
use dure_team::identity::{
    Again, BesideRead, Broken, Cannot, Change, Departed, InvalidEntry, LogEntry, LogHead, Logs,
    Lost, MAX_PASSED_OVER, Member, Membership, MembershipLog, NoAuthority, Parted, PersonRef,
    PublicKey, Reader, Returned, Seen, Trust, WayBack, Went, WentBack,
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

fn member(name: &str, role: &str) -> Member {
    Member {
        principal: id(name),
        person_key: who(name).person_key,
        role: RoleName::new(format!("organization.{role}")).expect("a role"),
        handle: Handle::new(name).expect("a handle"),
        display_name: name.to_string(),
    }
}

fn admission(by: &str, name: &str, role: &str) -> Change {
    Change::Member {
        by: id(by),
        member: member(name, role),
    }
}

fn removal(by: &str, name: &str) -> Change {
    let PersonRef {
        principal,
        person_key,
    } = who(name);
    Change::Removal {
        by: id(by),
        departed: Departed {
            principal,
            person_key,
            at_ms: 1,
        },
    }
}

fn leave(name: &str) -> Change {
    let PersonRef {
        principal,
        person_key,
    } = who(name);
    Change::Leave {
        departed: Departed {
            principal,
            person_key,
            at_ms: 1,
        },
    }
}

fn harbor() -> OrgId {
    org(HARBOR)
}

fn root() -> PublicKey {
    who("mina").person_key
}

fn head_of(entry: &LogEntry) -> LogHead {
    LogHead {
        seq: entry.statement.seq,
        hash: entry.hash(&harbor()).expect("a known change"),
    }
}

/// A log grown one signed entry at a time.
#[derive(Clone)]
struct Log(Vec<LogEntry>);

impl Log {
    fn founded() -> Self {
        Self(vec![entry(
            &person_key("mina"),
            LogHead::START,
            admission("mina", "mina", "owner"),
        )])
    }

    fn head(&self) -> LogHead {
        self.0.last().map_or(LogHead::START, head_of)
    }

    /// The log with `change`, signed by `signer`, as its next entry.
    fn then(mut self, signer: &str, change: Change) -> Self {
        let next = entry(&person_key(signer), self.head(), change);
        self.0.push(next);
        self
    }

    /// The log as it stood at entry `seq`.
    fn until(&self, seq: usize) -> Self {
        Self(self.0[..seq].to_vec())
    }

    /// The log with `change` as its next entry, signed with the key `key`
    /// names, whoever the change says signed it.
    fn then_as(mut self, key: &str, change: Change) -> Self {
        let next = entry(&format!("{key} person"), self.head(), change);
        self.0.push(next);
        self
    }

    /// The log with each of `changes` signed by `signer`, in order.
    fn signed_again(self, signer: &str, changes: &[Change]) -> Self {
        changes
            .iter()
            .fold(self, |log, change| log.then(signer, change.clone()))
    }
}

/// The log as `reader`'s app reads it, with what it has seen.
fn read(reader: &str, seen: Seen, log: &Log) -> MembershipLog {
    let mut read = MembershipLog::read_by(who(reader).person_key, seen);
    read.extend(&harbor(), &root(), &TestKeys::default(), &log.0)
        .expect("the log holds");
    read
}

/// What `reader`'s app has seen once it followed `log`.
fn seen_by(reader: &str, log: &Log) -> Seen {
    read(reader, Seen::default(), log).seen().clone()
}

fn is_in(log: &MembershipLog, name: &str) -> bool {
    log.person(&id(name))
        .is_some_and(|person| person.is_in() && !log.saw_go(&person.member.person_key))
}

fn any_device(_: &Member) -> bool {
    true
}

/// What `reader`'s app, which followed `ours` and has seen `seen`, makes of
/// the host's `theirs` and what is beside it.
fn compare<'a>(
    reader: &str,
    seen: &Seen,
    ours: &'a Log,
    theirs: &'a Log,
    beside: &'a [LogEntry],
    may_attest: &dyn Fn(&Member) -> bool,
) -> WentBack {
    let me = who(reader);
    let keys = TestKeys::default();
    let organization = harbor();
    let root = root();
    let reader = Reader {
        organization: &organization,
        root_key: &root,
        keys: &keys,
        me: &me,
        seen,
        may_attest,
    };
    reader.compare(Logs {
        ours: &ours.0,
        theirs: &theirs.0,
        beside,
    })
}

/// Whether `reader`'s app may remove `name` after the host went back, as
/// `parted` found it.
fn may_remove(reader: &str, seen: &Seen, parted: &Parted, name: &str) -> Result<(), Cannot> {
    let me = who(reader);
    let keys = TestKeys::default();
    let organization = harbor();
    let root = root();
    let reader = Reader {
        organization: &organization,
        root_key: &root,
        keys: &keys,
        me: &me,
        seen,
        may_attest: &any_device,
    };
    reader.may_remove(parted, &who(name))
}

/// Whether the host's log, taken by itself, would let `by` take `name` out.
fn host_alone_lets(parted: &Parted, by: &str, name: &str) -> bool {
    let trust = Trust {
        organization: &harbor(),
        root_key: &root(),
        log: &parted.host,
        keys: &TestKeys::default(),
    };
    trust.may_change(&removal(by, name)).is_ok()
}

const NOT_IN: Cannot = Cannot::NoAuthority(InvalidEntry::NoAuthority(NoAuthority::NotIn));

/// The same, for a host that took another history.
fn compared(reader: &str, seen: &Seen, ours: &Log, theirs: &Log) -> Parted {
    match compare(reader, seen, ours, theirs, &[], &any_device) {
        WentBack::Parted(parted) => *parted,
        other => panic!("another history, not {other:?}"),
    }
}

fn to_sign(parted: &Parted) -> (Vec<Change>, Vec<(Change, Cannot)>) {
    match &parted.again {
        Again::Sign { changes, cannot } => (changes.clone(), cannot.clone()),
        other => panic!("something to sign, not {other:?}"),
    }
}

/// Whether the host, which goes by its log alone, takes `entry` next.
fn host_takes(log: &Log, entry: &LogEntry) -> bool {
    let mut host = MembershipLog::default();
    host.extend(&harbor(), &root(), &TestKeys::default(), &log.0)
        .expect("the log holds");
    let trust = Trust {
        organization: &harbor(),
        root_key: &root(),
        log: &host,
        keys: &TestKeys::default(),
    };
    trust.next_entry(entry).is_ok()
}

/// Mina founded Harbor and let Ada in as an owner, and Eve as a member.
fn harbor_of_three() -> Log {
    Log::founded()
        .then("mina", admission("mina", "ada", "owner"))
        .then("mina", admission("mina", "eve", "member"))
}

#[test]
fn a_host_that_lost_its_newest_entries_gets_them_back_and_nobody_signs() {
    let ours = harbor_of_three().then("mina", admission("mina", "zed", "member"));
    let seen = seen_by("mina", &ours);
    let theirs = ours.until(2);
    match compare("mina", &seen, &ours, &theirs, &[], &any_device) {
        WentBack::Shorter(missing) => assert_eq!(missing, ours.0[2..].to_vec()),
        other => panic!("{other:?}"),
    }
    // A host with as many or more entries of the same history went nowhere.
    for theirs in [
        &ours,
        &ours.clone().then("ada", admission("ada", "kim", "member")),
    ] {
        assert!(matches!(
            compare("mina", &seen, &ours, theirs, &[], &any_device),
            WentBack::No
        ));
    }
}

#[test]
fn after_another_history_an_owner_signs_again_what_she_signed_removals_first() {
    // Mina let Zed in and took Eve out, and Ada let Kim in. The host went back
    // to before all three, and took Ada's Bob there first.
    let backup = harbor_of_three();
    let ours = backup
        .clone()
        .then("mina", admission("mina", "zed", "member"))
        .then("mina", removal("mina", "eve"))
        .then("ada", admission("ada", "kim", "member"));
    let seen = seen_by("mina", &ours);
    let theirs = backup.then("ada", admission("ada", "bob", "member"));

    let parted = compared("mina", &seen, &ours, &theirs);
    assert_eq!(parted.at, 4);
    assert_eq!(parted.beside, BesideRead::All);
    assert!(parted.owners_left);
    let set_aside: Vec<_> = parted.set_aside.iter().map(|set| &set.entry).collect();
    assert_eq!(set_aside, ours.0[3..].iter().collect::<Vec<_>>());
    assert!(parted.set_aside.iter().all(|set| set.took_effect));
    // The app follows the host's log, and Eve stays gone for it.
    assert_eq!(parted.followed.head(), theirs.head());
    assert!(is_in(&parted.followed, "bob") && !is_in(&parted.followed, "eve"));

    let (changes, cannot) = to_sign(&parted);
    assert_eq!(
        changes,
        [removal("mina", "eve"), admission("mina", "zed", "member")]
    );
    assert_eq!(cannot, []);
    // Ada's Kim is told, for Ada to sign again or anyone to invite anew.
    assert_eq!(
        parted.lost,
        [Lost::Admission {
            by: member("ada", "owner"),
            person: member("kim", "member"),
            anew: false,
        }]
    );

    // The host takes each in turn, and every app then has them so.
    let mut after = theirs.clone();
    for change in &changes {
        let next = entry(&person_key("mina"), after.head(), change.clone());
        assert!(host_takes(&after, &next));
        after.0.push(next);
    }
    for reader in ["mina", "ada", "bob"] {
        let log = read(reader, seen_by(reader, &theirs), &after);
        assert!(is_in(&log, "zed") && !is_in(&log, "eve") && is_in(&log, "bob"));
    }

    // Asked again, there is nothing left to sign.
    let again = compared("mina", &seen, &ours, &after);
    assert_eq!(to_sign(&again), (vec![], vec![]));
    assert_eq!(again.lost.len(), 1);
}

/// The review's main finding: a removed owner's copied key, with a host that
/// goes back, would make whoever it wanted an owner for everyone if an owner
/// signed again what someone else had signed.
#[test]
fn what_a_removed_owner_s_key_signed_is_never_signed_again_by_someone_else() {
    // Rae was an owner. Mina took her out, and every app but Ada's saw it.
    let with_rae = harbor_of_three().then("mina", admission("mina", "rae", "owner"));
    let honest = with_rae.clone().then("mina", removal("mina", "rae"));
    // The host keeps that from Ada, and shows her Rae making Zed an owner.
    let shown_to_ada = with_rae
        .clone()
        .then("rae", admission("rae", "zed", "owner"));
    let ada_seen = seen_by("ada", &shown_to_ada);
    assert!(is_in(&read("ada", Seen::default(), &shown_to_ada), "zed"));

    // Then it goes back to the log that holds Rae's removal.
    let parted = compared("ada", &ada_seen, &shown_to_ada, &honest);
    let (changes, cannot) = to_sign(&parted);
    assert_eq!((changes, cannot), (vec![], vec![]));
    // Now Ada has seen Rae go, so what Rae signed is not even told, and Zed is
    // in for nobody.
    assert!(parted.followed.saw_go(&who("rae").person_key));
    assert_eq!(parted.lost, []);
    assert!(!is_in(&parted.followed, "zed"));

    // Had the host kept Rae's removal from Ada on its log too, Ada's app
    // would tell her of Rae's admission of Zed, and still sign nothing.
    let other = with_rae.then("eve", leave("eve"));
    let parted = compared("ada", &ada_seen, &shown_to_ada, &other);
    assert_eq!(to_sign(&parted), (vec![], vec![]));
    assert_eq!(
        parted.lost,
        [Lost::Admission {
            by: member("rae", "owner"),
            person: member("zed", "owner"),
            anew: false,
        }]
    );
}

/// The lead's case (#1402): the host keeps Mina's removal of Theo from Ada,
/// and goes back to before Ada let Theo in. Ada signs Theo in again. It gives
/// the host nothing new: it could show a newcomer Ada's old admission without
/// the removal anyway, and apps that saw Theo go pass the new one over. Mina's
/// app then takes him out again, and everyone has him as gone.
#[test]
fn an_admission_signed_again_after_a_removal_the_host_kept_back_changes_nothing() {
    let two_owners = Log::founded().then("mina", admission("mina", "ada", "owner"));
    let ada_held = two_owners
        .clone()
        .then("ada", admission("ada", "theo", "member"));
    let mina_held = ada_held.clone().then("mina", removal("mina", "theo"));
    let ada_seen = seen_by("ada", &ada_held);
    let mina_seen = seen_by("mina", &mina_held);
    // The host went back to before Theo, and took Zoe there.
    let theirs = two_owners.then("mina", admission("mina", "zoe", "member"));

    let ada = compared("ada", &ada_seen, &ada_held, &theirs);
    let (changes, _) = to_sign(&ada);
    assert_eq!(changes, [admission("ada", "theo", "member")]);
    let theirs = theirs.signed_again("ada", &changes);
    // For Mina, who saw him go, Theo is not in. For Zoe, who joined there, he
    // is, as the old admission without the removal would have shown her.
    assert!(!is_in(&read("mina", mina_seen.clone(), &theirs), "theo"));
    assert!(is_in(&read("zoe", Seen::default(), &theirs), "theo"));

    // Mina's app signs her removal again: the host's log has Theo as in,
    // though her own reading has him as gone already.
    let mina = compared("mina", &mina_seen, &mina_held, &theirs);
    let (changes, cannot) = to_sign(&mina);
    assert_eq!(changes, [removal("mina", "theo")]);
    assert_eq!(cannot, []);
    let next = entry(&person_key("mina"), theirs.head(), changes[0].clone());
    assert!(host_takes(&theirs, &next));
    let theirs = theirs.signed_again("mina", &changes);
    for (reader, seen) in [
        ("zoe", Seen::default()),
        ("ada", ada_seen),
        ("mina", mina_seen),
    ] {
        assert!(!is_in(&read(reader, seen, &theirs), "theo"), "{reader}");
    }
}

#[test]
fn nobody_the_app_saw_go_is_let_in_again() {
    // Mina let Zed in, and Ada took him out later.
    let backup = harbor_of_three();
    let ours = backup
        .clone()
        .then("mina", admission("mina", "zed", "member"))
        .then("ada", removal("ada", "zed"));
    let seen = seen_by("mina", &ours);
    let theirs = backup.then("eve", leave("eve"));
    let parted = compared("mina", &seen, &ours, &theirs);
    let (changes, cannot) = to_sign(&parted);
    assert_eq!(changes, []);
    assert_eq!(
        cannot,
        [(admission("mina", "zed", "member"), Cannot::SeenGone)]
    );
    // Ada's removal is told only while the host has Zed as in: it does not.
    assert_eq!(parted.lost, []);
}

#[test]
fn a_person_whose_id_key_or_handle_the_host_gave_away_is_invited_anew() {
    let backup = harbor_of_three();
    let ours = backup
        .clone()
        .then("mina", admission("mina", "zed", "member"));
    let seen = seen_by("mina", &ours);

    // Another person with Zed's handle.
    let mut other = member("kim", "member");
    other.handle = Handle::new("zed").expect("a handle");
    let theirs = backup.clone().then(
        "ada",
        Change::Member {
            by: id("ada"),
            member: other,
        },
    );
    let (_, cannot) = to_sign(&compared("mina", &seen, &ours, &theirs));
    assert_eq!(
        cannot,
        [(admission("mina", "zed", "member"), Cannot::HandleTaken)]
    );

    // Zed's key under another id, and Zed's id with another key.
    let mut same_key = member("kim", "member");
    same_key.person_key = who("zed").person_key;
    let mut same_id = member("kim", "member");
    same_id.principal = id("zed");
    for member in [same_key, same_id] {
        let theirs = backup.clone().then(
            "ada",
            Change::Member {
                by: id("ada"),
                member,
            },
        );
        let (_, cannot) = to_sign(&compared("mina", &seen, &ours, &theirs));
        assert_eq!(
            cannot,
            [(admission("mina", "zed", "member"), Cannot::Taken)]
        );
    }
}

#[test]
fn a_person_another_log_named_for_someone_else_is_invited_anew() {
    // A log the app read beside its own gave Zed's key to Kim.
    let backup = harbor_of_three();
    let ours = backup
        .clone()
        .then("mina", admission("mina", "zed", "member"));
    let mut kim = member("kim", "member");
    kim.person_key = who("zed").person_key;
    let elsewhere = backup.clone().then(
        "ada",
        Change::Member {
            by: id("ada"),
            member: kim,
        },
    );
    let mut log = read("mina", seen_by("mina", &ours), &backup);
    let entries = &elsewhere.0[3..];
    assert_eq!(
        log.read_beside(&harbor(), &root(), &TestKeys::default(), entries),
        BesideRead::All
    );
    let seen = log.seen().clone();
    let theirs = backup.then("eve", leave("eve"));
    let (_, cannot) = to_sign(&compared("mina", &seen, &ours, &theirs));
    assert_eq!(
        cannot,
        [(admission("mina", "zed", "member"), Cannot::Taken)]
    );
}

#[test]
fn an_owner_whose_device_cannot_attest_is_not_made_an_owner_again() {
    let backup = harbor_of_three();
    let ours = backup
        .clone()
        .then("mina", admission("mina", "zed", "owner"));
    let seen = seen_by("mina", &ours);
    let theirs = backup.then("eve", leave("eve"));
    let unbound = |member: &Member| member.principal != id("zed");
    let WentBack::Parted(parted) = compare("mina", &seen, &ours, &theirs, &[], &unbound) else {
        panic!("another history");
    };
    assert_eq!(
        to_sign(&parted).1,
        [(admission("mina", "zed", "owner"), Cannot::OwnerUnbound)]
    );
}

#[test]
fn a_leave_the_host_lost_is_told_and_never_signed_as_a_removal() {
    let backup = harbor_of_three();
    let ours = backup.clone().then("eve", leave("eve"));
    let seen = seen_by("mina", &ours);
    let theirs = backup.then("mina", admission("mina", "zed", "member"));
    let parted = compared("mina", &seen, &ours, &theirs);
    assert_eq!(to_sign(&parted), (vec![], vec![]));
    assert_eq!(
        parted.lost,
        [Lost::Leave {
            person: member("eve", "member"),
        }]
    );
}

#[test]
fn another_owner_s_removal_is_told_with_the_ordinary_removal() {
    let backup = harbor_of_three();
    let ours = backup.clone().then("ada", removal("ada", "eve"));
    let theirs = backup.then("mina", admission("mina", "zed", "member"));
    let lost = |reader: &str| {
        let seen = seen_by(reader, &ours);
        compared(reader, &seen, &ours, &theirs).lost
    };
    assert_eq!(
        lost("mina"),
        [Lost::Removal {
            by: member("ada", "owner"),
            person: member("eve", "member"),
            removable: true,
        }]
    );
    // Someone who is no owner may not remove her.
    let zed_held = ours
        .clone()
        .then("mina", admission("mina", "zed", "member"));
    let zed_seen = seen_by("zed", &zed_held);
    let theirs_with_zed = theirs.clone();
    let parted = compared("zed", &zed_seen, &zed_held, &theirs_with_zed);
    assert!(matches!(
        parted.lost.as_slice(),
        [Lost::Removal {
            removable: false,
            ..
        }]
    ));
}

/// The lead's bound on removing again (D0 4.7 rule 3): only the very id and
/// key the app saw go, while the host's log alone has them as in. Ada took
/// Eve out; Mina's app saw it.
#[test]
fn a_removal_again_names_only_the_id_and_key_the_app_saw_go() {
    let ours = harbor_of_three().then("ada", removal("ada", "eve"));
    let seen = seen_by("mina", &ours);
    let two = Log::founded().then("mina", admission("mina", "ada", "owner"));

    // The host has Eve as in again: Mina may take her out.
    let theirs = harbor_of_three().then("mina", admission("mina", "zed", "member"));
    let parted = compared("mina", &seen, &ours, &theirs);
    assert_eq!(may_remove("mina", &seen, &parted, "eve"), Ok(()));
    assert!(matches!(
        parted.lost.as_slice(),
        [Lost::Removal {
            removable: true,
            ..
        }]
    ));

    // The host has no Eve, and gave someone else her handle, her id or her
    // key. Nothing reaches them: no row, and no removal of Eve.
    let mut handle = member("kim", "member");
    handle.handle = Handle::new("eve").expect("a handle");
    let mut same_id = member("kim", "member");
    same_id.principal = id("eve");
    let mut same_key = member("kim", "member");
    same_key.person_key = who("eve").person_key;
    for kim in [handle, same_id, same_key] {
        let theirs = two.clone().then(
            "mina",
            Change::Member {
                by: id("mina"),
                member: kim.clone(),
            },
        );
        let parted = compared("mina", &seen, &ours, &theirs);
        assert_eq!(parted.lost, [], "{kim:?}");
        assert_eq!(
            may_remove("mina", &seen, &parted, "eve"),
            Err(NOT_IN),
            "{kim:?}"
        );
        let host_has_kim = parted
            .host
            .person(&kim.principal)
            .is_some_and(|there| there.is_in() && there.member.person_key == kim.person_key);
        assert!(host_has_kim, "{kim:?}");
    }
}

/// Someone who is in by the app's own reading is removed only by the ordinary
/// rule. The host's log alone allowing it is not enough.
#[test]
fn someone_in_or_never_in_for_the_app_is_not_removed_by_the_host_s_word() {
    // In by her reading and on the host's log: the ordinary rule, which holds.
    let ours = harbor_of_three().then("mina", admission("mina", "zed", "member"));
    let seen = seen_by("mina", &ours);
    let theirs = harbor_of_three().then("eve", leave("eve"));
    let parted = compared("mina", &seen, &ours, &theirs);
    assert_eq!(may_remove("mina", &seen, &parted, "ada"), Ok(()));
    // Gone on the host's log: refused.
    assert_eq!(may_remove("mina", &seen, &parted, "eve"), Err(NOT_IN));

    // Ada is an owner on the host's log only by what Rae, whom her app saw
    // go, signed there. The host's log alone would let her take Mina out;
    // her own reading does not.
    let with_rae = Log::founded().then("mina", admission("mina", "rae", "owner"));
    let ada_held = with_rae
        .clone()
        .then("mina", admission("mina", "ada", "owner"))
        .then("mina", removal("mina", "rae"));
    let ada_seen = seen_by("ada", &ada_held);
    let theirs = with_rae.then("rae", admission("rae", "ada", "owner"));
    let parted = compared("ada", &ada_seen, &ada_held, &theirs);
    assert!(host_alone_lets(&parted, "ada", "mina"));
    assert!(is_in(&parted.followed, "mina"));
    assert!(may_remove("ada", &ada_seen, &parted, "mina").is_err());
    // Nor Rae, whom her app saw go and the host has as in.
    assert!(host_alone_lets(&parted, "ada", "rae"));
    assert!(parted.followed.saw_go(&who("rae").person_key));
    assert!(may_remove("ada", &ada_seen, &parted, "rae").is_err());

    // Zed is in on the host's log by Rae's word, and was never in for Mina's
    // app, nor seen go: not hers to take out on the host's word either.
    let with_rae = harbor_of_three().then("mina", admission("mina", "rae", "owner"));
    let mina_held = with_rae.clone().then("mina", removal("mina", "rae"));
    let mina_seen = seen_by("mina", &mina_held);
    let theirs = with_rae.then("rae", admission("rae", "zed", "member"));
    let parted = compared("mina", &mina_seen, &mina_held, &theirs);
    assert!(host_alone_lets(&parted, "mina", "zed"));
    assert!(!is_in(&parted.followed, "zed") && !parted.followed.saw_go(&who("zed").person_key));
    assert_eq!(may_remove("mina", &mina_seen, &parted, "zed"), Err(NOT_IN));
}

#[test]
fn someone_who_is_no_owner_on_the_host_s_log_signs_nothing() {
    // Mina let Ada in as an owner after the copy the host went back to, and
    // Ada let Zed in.
    let backup = Log::founded().then("mina", admission("mina", "eve", "member"));
    let ours = backup
        .clone()
        .then("mina", admission("mina", "ada", "owner"))
        .then("ada", admission("ada", "zed", "member"));
    let seen = seen_by("ada", &ours);
    let theirs = backup.then("eve", leave("eve"));
    let parted = compared("ada", &seen, &ours, &theirs);
    assert_eq!(
        parted.again,
        Again::NotAnOwner {
            back: Some(WayBack::SignedBy(member("mina", "owner")))
        }
    );
    assert!(parted.owners_left);
    // Her app tells her who can sign her back: Mina.
    assert_eq!(
        parted.lost,
        [Lost::Admission {
            by: member("mina", "owner"),
            person: member("ada", "owner"),
            anew: false,
        }]
    );
}

/// Someone whose handle, id or key the host's log gave to another can only be
/// invited anew, and the row says so.
#[test]
fn a_lost_admission_whose_handle_id_or_key_was_given_away_is_invited_anew() {
    let backup = harbor_of_three();
    let ours = backup
        .clone()
        .then("ada", admission("ada", "zed", "member"));
    let seen = seen_by("mina", &ours);
    let mut handle = member("kim", "member");
    handle.handle = Handle::new("zed").expect("a handle");
    let mut same_id = member("kim", "member");
    same_id.principal = id("zed");
    let mut same_key = member("kim", "member");
    same_key.person_key = who("zed").person_key;
    for kim in [handle, same_id, same_key] {
        let theirs = backup.clone().then(
            "mina",
            Change::Member {
                by: id("mina"),
                member: kim.clone(),
            },
        );
        let parted = compared("mina", &seen, &ours, &theirs);
        assert_eq!(
            parted.lost,
            [Lost::Admission {
                by: member("ada", "owner"),
                person: member("zed", "member"),
                anew: true,
            }],
            "{kim:?}"
        );
    }
}

/// Someone the app still has as in, though the host's log has them out by an
/// entry the app passes over, lost nothing as far as it can tell.
#[test]
fn an_admission_the_app_still_has_in_is_not_told() {
    let backup = harbor_of_three().then("mina", admission("mina", "rae", "owner"));
    let ours = backup
        .clone()
        .then("mina", removal("mina", "rae"))
        .then("ada", admission("ada", "zed", "member"));
    let seen = seen_by("mina", &ours);
    let theirs = backup
        .then("mina", admission("mina", "zed", "member"))
        .then("rae", removal("rae", "zed"));
    let parted = compared("mina", &seen, &ours, &theirs);
    assert!(is_in(&parted.followed, "zed"));
    assert_eq!(parted.lost, []);
    assert_eq!(to_sign(&parted), (vec![removal("mina", "rae")], vec![]));
}

/// A removal of someone under her id with another key is not told either.
#[test]
fn a_removal_of_someone_under_her_id_with_another_key_is_not_told() {
    let with_rae = Log::founded().then("mina", admission("mina", "rae", "owner"));
    let mut false_ada = member("ada", "member");
    false_ada.person_key = TestKeys::public("ada other person");
    let admitted = with_rae.clone().then(
        "rae",
        Change::Member {
            by: id("rae"),
            member: false_ada.clone(),
        },
    );
    let ours = admitted.clone().then(
        "mina",
        Change::Removal {
            by: id("mina"),
            departed: Departed {
                principal: id("ada"),
                person_key: false_ada.person_key,
                at_ms: 1,
            },
        },
    );
    let seen = seen_by("ada", &ours);
    let theirs = admitted.then("mina", admission("mina", "zoe", "member"));
    let parted = compared("ada", &seen, &ours, &theirs);
    assert_eq!(parted.lost, []);
}

/// A host log in which a reader passes over more entries than it takes is not
/// followed, though the host has it whole.
#[test]
fn a_host_log_a_reader_would_stop_in_is_not_followed() {
    let with_rae = Log::founded().then("mina", admission("mina", "rae", "owner"));
    let ours = with_rae.clone().then("mina", removal("mina", "rae"));
    let seen = seen_by("mina", &ours);
    let mut theirs = with_rae;
    for nth in 0..=MAX_PASSED_OVER {
        let name = format!("n{nth}");
        let member = Member {
            principal: principal(&format!("prn-{name}")),
            person_key: TestKeys::public(&person_key(&name)),
            role: RoleName::new("organization.member").expect("a role"),
            handle: Handle::new(&name).expect("a handle"),
            display_name: name.clone(),
        };
        theirs = theirs.then(
            "rae",
            Change::Member {
                by: id("rae"),
                member,
            },
        );
    }
    assert!(matches!(
        compare("mina", &seen, &ours, &theirs, &[], &any_device),
        WentBack::DoesNotHold(Broken::TooManyPassedOver)
    ));
}

#[test]
fn when_no_owner_the_app_counts_is_an_owner_there_the_workspace_is_made_anew() {
    // Mina took Rae out. A host that went back to before it took Rae's
    // removal of Mina, signed with her copied key.
    let with_rae = harbor_of_three().then("mina", admission("mina", "rae", "owner"));
    let ours = with_rae.clone().then("mina", removal("mina", "rae"));
    let theirs = with_rae.then("rae", removal("rae", "mina"));
    let theirs = theirs.then("rae", removal("rae", "ada"));
    for reader in ["eve", "mina"] {
        let seen = seen_by(reader, &ours);
        let parted = compared(reader, &seen, &ours, &theirs);
        assert!(!parted.owners_left, "{reader}");
    }
    let seen = seen_by("mina", &ours);
    // Her own certificate was the first; she signed it herself.
    assert_eq!(
        compared("mina", &seen, &ours, &theirs).again,
        Again::NotAnOwner {
            back: Some(WayBack::NewInvite)
        }
    );
}

/// Mina took Rae out, then let Zed in. The host went back to before both,
/// and took Rae's admission of Zed there, signed with her copied key. For the
/// host Zed is in; for Mina's app he is not, and his id is taken.
#[test]
fn someone_a_removed_owner_let_in_there_is_not_taken_for_in_already() {
    let with_rae = harbor_of_three().then("mina", admission("mina", "rae", "owner"));
    let ours = with_rae
        .clone()
        .then("mina", removal("mina", "rae"))
        .then("mina", admission("mina", "zed", "member"));
    let seen = seen_by("mina", &ours);
    let theirs = with_rae.then("rae", admission("rae", "zed", "member"));
    let parted = compared("mina", &seen, &ours, &theirs);
    assert!(!is_in(&parted.followed, "zed"));
    assert_eq!(
        to_sign(&parted),
        (
            vec![removal("mina", "rae")],
            vec![(admission("mina", "zed", "member"), Cannot::UsedThere)]
        )
    );
}

/// The host went back to before Mina let Ada in, and there Rae, whom Ada's
/// app saw go, let Ada in as an owner with her copied key. The host has Ada as
/// an owner; Ada's app does not, and signs nothing.
#[test]
fn an_owner_only_a_removed_owner_let_in_there_signs_nothing() {
    let with_rae = Log::founded().then("mina", admission("mina", "rae", "owner"));
    let ours = with_rae
        .clone()
        .then("mina", admission("mina", "ada", "owner"))
        .then("mina", removal("mina", "rae"))
        .then("ada", admission("ada", "zed", "member"));
    let seen = seen_by("ada", &ours);
    let theirs = with_rae.then("rae", admission("rae", "ada", "owner"));
    assert!(as_host_has_owner(&theirs, "ada"));
    let parted = compared("ada", &seen, &ours, &theirs);
    // Her id is used there, by what Rae signed: only a new invite helps.
    assert_eq!(
        parted.again,
        Again::NotAnOwner {
            back: Some(WayBack::NewInvite)
        }
    );
}

fn as_host_has_owner(log: &Log, name: &str) -> bool {
    let mut host = MembershipLog::default();
    host.extend(&harbor(), &root(), &TestKeys::default(), &log.0)
        .expect("the log holds");
    host.person(&id(name))
        .is_some_and(|person| person.is_in() && person.member.is_owner())
}

/// The review's second finding: what a log signed under her id with another
/// key is not hers. Rae's removal was kept from Ada. A host that went back
/// let Rae name Ada's id with a key the host holds, and that key let Zed in as
/// an owner and took Mina out, all of which took effect for Ada's app. Then
/// it went back again, to Ada's own log.
#[test]
fn what_a_log_signed_under_her_id_with_another_key_is_not_hers() {
    let with_rae = Log::founded().then("mina", admission("mina", "rae", "owner"));
    let honest = with_rae
        .clone()
        .then("mina", admission("mina", "ada", "owner"));
    let mut false_ada = member("ada", "owner");
    false_ada.person_key = TestKeys::public("ada other person");
    let ours = with_rae
        .then(
            "rae",
            Change::Member {
                by: id("rae"),
                member: false_ada.clone(),
            },
        )
        .then_as("ada other", admission("ada", "zed", "owner"))
        .then_as("ada other", removal("ada", "mina"));
    let seen = read("ada", seen_by("ada", &honest), &ours).seen().clone();
    assert!(!is_in(&read("ada", seen.clone(), &ours), "mina"));

    let parted = compared("ada", &seen, &ours, &honest);
    assert!(matches!(parted.again, Again::Sign { .. }));
    assert_eq!(to_sign(&parted), (vec![], vec![]));
    // Nothing under her id is told either.
    assert!(
        parted.lost.iter().all(|lost| !matches!(
            lost,
            Lost::Admission { person, .. } if person.principal == id("ada")
        )),
        "{:?}",
        parted.lost
    );
}

#[test]
fn an_admission_of_someone_the_app_saw_go_since_is_not_told() {
    let backup = harbor_of_three();
    let ours = backup
        .clone()
        .then("ada", admission("ada", "kim", "member"))
        .then("mina", removal("mina", "kim"));
    let seen = seen_by("mina", &ours);
    let theirs = backup.then("eve", leave("eve"));
    let parted = compared("mina", &seen, &ours, &theirs);
    assert_eq!(to_sign(&parted), (vec![], vec![]));
    assert_eq!(parted.lost, []);
}

#[test]
fn a_host_with_no_log_or_the_first_entry_only_lost_entries_or_none() {
    let ours = harbor_of_three();
    let seen = seen_by("mina", &ours);
    match compare("mina", &seen, &ours, &Log(vec![]), &[], &any_device) {
        WentBack::Shorter(missing) => assert_eq!(missing, ours.0.as_slice()),
        other => panic!("{other:?}"),
    }
    let first = Log::founded();
    let seen = seen_by("mina", &first);
    assert!(matches!(
        compare("mina", &seen, &first, &first, &[], &any_device),
        WentBack::No
    ));
}

/// Two entries of a kind this build does not know are not taken for the same
/// entry, and a host log with one is not followed.
#[test]
fn entries_of_an_unknown_kind_part_the_logs_and_are_not_followed() {
    let backup = harbor_of_three();
    let unknown = |mut log: Log, change: Change| {
        let mut entry = entry(&person_key("mina"), log.head(), change);
        entry.statement.change = Change::Unknown;
        log.0.push(entry);
        log
    };
    let ours = unknown(backup.until(2), admission("mina", "kim", "member"));
    let ours = Log([ours.0, vec![backup.0[2].clone()]].concat());
    let theirs = unknown(backup.until(2), admission("mina", "zed", "member"));
    let seen = seen_by("mina", &backup.until(2));
    // Her own log does not read to its end with this build: nothing is
    // compared, and that is its own answer, not "nothing went back".
    assert!(matches!(
        compare("mina", &seen, &ours, &theirs, &[], &any_device),
        WentBack::OwnLogStops(Broken::UnknownChange)
    ));
    assert!(matches!(
        compare("mina", &seen, &ours, &backup, &[], &any_device),
        WentBack::OwnLogStops(Broken::UnknownChange)
    ));
    let theirs = unknown(backup.clone(), admission("mina", "zed", "member"));
    let ours = backup.then("mina", admission("mina", "kim", "member"));
    let seen = seen_by("mina", &ours);
    assert!(matches!(
        compare("mina", &seen, &ours, &theirs, &[], &any_device),
        WentBack::DoesNotHold(Broken::UnknownChange)
    ));
}

#[test]
fn nothing_is_signed_until_everything_beside_the_log_is_read() {
    let backup = harbor_of_three();
    let ours = backup
        .clone()
        .then("mina", admission("mina", "zed", "member"));
    let seen = seen_by("mina", &ours);
    let theirs = backup.clone().then("eve", leave("eve"));
    // An entry beside it that follows nothing the app has read.
    let nowhere = LogHead {
        seq: 3,
        hash: head_of(&ours.0[0]).hash,
    };
    let stray = entry(
        &person_key("ada"),
        nowhere,
        admission("ada", "kim", "member"),
    );
    let WentBack::Parted(parted) = compare("mina", &seen, &ours, &theirs, &[stray], &any_device)
    else {
        panic!("another history");
    };
    assert_eq!(parted.beside, BesideRead::Partly);
    assert_eq!(parted.again, Again::Unread);
}

#[test]
fn a_host_log_that_does_not_hold_is_not_followed() {
    let backup = harbor_of_three();
    let ours = backup
        .clone()
        .then("mina", admission("mina", "zed", "member"));
    let seen = seen_by("mina", &ours);
    // Signed by someone other than whom it names.
    let forged = entry(
        &person_key("eve"),
        backup.head(),
        admission("mina", "kim", "member"),
    );
    let theirs = Log([backup.0, vec![forged]].concat());
    assert!(matches!(
        compare("mina", &seen, &ours, &theirs, &[], &any_device),
        WentBack::DoesNotHold(Broken::Signature)
    ));
}

#[test]
fn an_owner_s_removal_of_another_owner_is_signed_again() {
    // Ada let Kim in, then Mina took Ada out. The host went back to before
    // both and took Eve's leave first. Mina's removal of Ada is signed again.
    // Mina saw Ada go, so Ada's admission of Kim is not even told.
    let backup = harbor_of_three();
    let ours = backup
        .clone()
        .then("ada", admission("ada", "kim", "member"))
        .then("mina", removal("mina", "ada"));
    let seen = seen_by("mina", &ours);
    let theirs = backup.then("eve", leave("eve"));
    let parted = compared("mina", &seen, &ours, &theirs);
    assert_eq!(to_sign(&parted), (vec![removal("mina", "ada")], vec![]));
    assert_eq!(parted.lost, []);
}

/// The lead's review of #1652, point 1: a list that repeats an entry is read
/// as the log it is. A host that serves `[1, 2, 2]` against `[1, 2, 3, 4]`
/// lost 3 and 4; it took no other history there.
#[test]
fn a_repeated_entry_does_not_make_a_shorter_log_another_history() {
    let ours = harbor_of_three().then("mina", admission("mina", "zed", "member"));
    let seen = seen_by("mina", &ours);
    let theirs = Log(vec![
        ours.0[0].clone(),
        ours.0[1].clone(),
        ours.0[1].clone(),
    ]);
    match compare("mina", &seen, &ours, &theirs, &[], &any_device) {
        WentBack::Shorter(missing) => assert_eq!(missing, ours.0[2..].to_vec()),
        other => panic!("{other:?}"),
    }
    // Her own list repeating one is read as her log too.
    let repeated = Log([ours.0.clone(), vec![ours.0[3].clone()]].concat());
    match compare("mina", &seen, &repeated, &ours.until(2), &[], &any_device) {
        WentBack::Shorter(missing) => assert_eq!(missing, ours.0[2..].to_vec()),
        other => panic!("{other:?}"),
    }
}

/// Point 2: someone she took out, back under another id the host picked.
/// Nothing is signed by itself; she hears of them, and may take them out.
#[test]
fn someone_she_saw_go_back_under_another_id_is_told() {
    let backup = Log::founded().then("mina", admission("mina", "ada", "owner"));
    let ours = backup
        .clone()
        .then("mina", admission("mina", "eve", "member"))
        .then("mina", removal("mina", "eve"));
    let seen = seen_by("mina", &ours);
    let mut eve_again = member("kim", "member");
    eve_again.person_key = who("eve").person_key;
    let theirs = backup.then(
        "ada",
        Change::Member {
            by: id("ada"),
            member: eve_again.clone(),
        },
    );
    let parted = compared("mina", &seen, &ours, &theirs);
    assert_eq!(
        parted.returned,
        [Returned {
            person: eve_again,
            went: Went::Removed,
            removable: true,
        }]
    );
    let (changes, cannot) = to_sign(&parted);
    assert_eq!(changes, []);
    assert_eq!(
        cannot,
        [(admission("mina", "eve", "member"), Cannot::SeenGone)]
    );
}

/// Point 3: someone in on the host's log by a certificate her app passes
/// over is not back for her; and since their id is used there, only a new
/// invite brings them back.
#[test]
fn someone_in_only_by_what_she_passes_over_needs_a_new_invite() {
    let with_rae = harbor_of_three().then("mina", admission("mina", "rae", "owner"));
    let ours = with_rae
        .clone()
        .then("mina", removal("mina", "rae"))
        .then("ada", admission("ada", "zed", "member"));
    let seen = seen_by("mina", &ours);
    let theirs = with_rae
        .clone()
        .then("rae", admission("rae", "zed", "member"));
    let parted = compared("mina", &seen, &ours, &theirs);
    assert!(!is_in(&parted.followed, "zed"));
    assert_eq!(
        parted.lost,
        [Lost::Admission {
            by: member("ada", "owner"),
            person: member("zed", "member"),
            anew: true,
        }]
    );
    // The same, with Zed under another handle there: his key is used.
    let mut renamed = member("zed", "member");
    renamed.handle = Handle::new("zed2").expect("a handle");
    let theirs = with_rae.then(
        "rae",
        Change::Member {
            by: id("rae"),
            member: renamed,
        },
    );
    let parted = compared("mina", &seen, &ours, &theirs);
    assert!(matches!(
        parted.lost.as_slice(),
        [Lost::Admission { anew: true, .. }]
    ));
}

/// Point 3: a key that another log the app read gave someone else, though
/// the host's log has nobody with it: only a new invite brings them back.
#[test]
fn a_lost_admission_whose_key_another_log_gave_away_is_invited_anew() {
    let backup = harbor_of_three();
    let ours = backup
        .clone()
        .then("ada", admission("ada", "zed", "member"));
    let mut kim = member("kim", "member");
    kim.person_key = who("zed").person_key;
    let elsewhere = backup.clone().then(
        "mina",
        Change::Member {
            by: id("mina"),
            member: kim,
        },
    );
    let mut log = read("mina", seen_by("mina", &ours), &backup);
    let beside = &elsewhere.0[3..];
    assert_eq!(
        log.read_beside(&harbor(), &root(), &TestKeys::default(), beside),
        BesideRead::All
    );
    let seen = log.seen().clone();
    let theirs = backup.then("eve", leave("eve"));
    let parted = compared("mina", &seen, &ours, &theirs);
    assert_eq!(
        parted.lost,
        [Lost::Admission {
            by: member("ada", "owner"),
            person: member("zed", "member"),
            anew: true,
        }]
    );
}

/// Point 3: an owner who stands on the host's log as a member, as her log
/// had her, needs no way back; one whose signer can't sign there does.
#[test]
fn her_way_back_is_who_signed_her_or_a_new_invite_or_none() {
    let backup = Log::founded().then("mina", admission("mina", "eve", "member"));
    // A member who stands there as she was: nothing to come back from.
    let ours = backup
        .clone()
        .then("mina", admission("mina", "zed", "member"));
    let theirs = ours.clone().then("eve", leave("eve"));
    let ours = ours.then("mina", admission("mina", "kim", "member"));
    let seen = seen_by("zed", &ours);
    let parted = compared("zed", &seen, &ours, &theirs);
    assert_eq!(parted.again, Again::NotAnOwner { back: None });

    // Signed in by Ada, whom the app has since seen go: a new invite.
    let with_ada = backup
        .clone()
        .then("mina", admission("mina", "ada", "owner"));
    let ours = with_ada
        .clone()
        .then("ada", admission("ada", "zed", "member"))
        .then("mina", removal("mina", "ada"));
    let seen = seen_by("zed", &ours);
    let theirs = with_ada.then("eve", leave("eve"));
    let parted = compared("zed", &seen, &ours, &theirs);
    assert_eq!(
        parted.again,
        Again::NotAnOwner {
            back: Some(WayBack::NewInvite)
        }
    );
}

/// The lead's recheck, 3a: the way back looks past the signer. Rae let Ada in,
/// Ada let Kim in, and Mina took Rae out. An honest restore to before Ada:
/// only Rae signed Ada in, and Rae is gone, so Kim needs a new invite.
#[test]
fn a_way_back_through_a_signer_who_cannot_return_is_a_new_invite() {
    let with_rae = Log::founded().then("mina", admission("mina", "rae", "owner"));
    let ours = with_rae
        .clone()
        .then("rae", admission("rae", "ada", "owner"))
        .then("ada", admission("ada", "kim", "member"))
        .then("mina", removal("mina", "rae"));
    let seen = seen_by("mina", &ours);
    let theirs = with_rae.then("mina", admission("mina", "zoe", "member"));
    let parted = compared("mina", &seen, &ours, &theirs);
    let kim = parted.lost.iter().find(
        |lost| matches!(lost, Lost::Admission { person, .. } if person.principal == id("kim")),
    );
    assert!(
        matches!(kim, Some(Lost::Admission { anew: true, .. })),
        "{:?}",
        parted.lost
    );
}

/// 3b: Mina let Ada in, Ada let Zed in. The host went back to before Ada,
/// and Eve left there. Mina can sign Ada again, and then Ada can sign Zed:
/// he waits for Ada, and keeps his keys.
#[test]
fn a_way_back_through_a_signer_who_can_return_is_signed_by_them() {
    let backup = Log::founded().then("mina", admission("mina", "eve", "member"));
    let ours = backup
        .clone()
        .then("mina", admission("mina", "ada", "owner"))
        .then("ada", admission("ada", "zed", "member"));
    let seen = seen_by("zed", &ours);
    let theirs = backup.then("eve", leave("eve"));
    let parted = compared("zed", &seen, &ours, &theirs);
    assert_eq!(
        parted.again,
        Again::NotAnOwner {
            back: Some(WayBack::SignedBy(member("ada", "owner")))
        }
    );
    // Mina's app tells of Ada's lost admission of Zed the same way.
    let seen = seen_by("mina", &ours);
    let parted = compared("mina", &seen, &ours, &theirs);
    assert!(parted.lost.contains(&Lost::Admission {
        by: member("ada", "owner"),
        person: member("zed", "member"),
        anew: false,
    }));
}

/// 3d: her log names her id first with a key the host holds: whoever signed
/// that is no way back for her. Only a new invite is.
#[test]
fn her_way_back_under_another_key_is_a_new_invite() {
    let with_rae = Log::founded().then("mina", admission("mina", "rae", "owner"));
    let mut false_ada = member("ada", "owner");
    false_ada.person_key = TestKeys::public("ada other person");
    let ours = with_rae.clone().then(
        "rae",
        Change::Member {
            by: id("rae"),
            member: false_ada,
        },
    );
    let seen = seen_by("ada", &ours);
    let theirs = with_rae.then("mina", admission("mina", "zoe", "member"));
    let parted = compared("ada", &seen, &ours, &theirs);
    assert_eq!(
        parted.again,
        Again::NotAnOwner {
            back: Some(WayBack::NewInvite)
        }
    );
}

/// 3c: a leave the host showed only to Mina, then a go-back: Eve is in on
/// the host's log again. She is told of, and never offered for removal.
#[test]
fn someone_seen_leaving_who_is_back_is_told_and_never_removable() {
    let backup = harbor_of_three();
    let ours = backup.clone().then("eve", leave("eve"));
    let seen = seen_by("mina", &ours);
    let theirs = backup.then("mina", admission("mina", "zed", "member"));
    let parted = compared("mina", &seen, &ours, &theirs);
    assert_eq!(
        parted.returned,
        [Returned {
            person: member("eve", "member"),
            went: Went::Left,
            removable: false,
        }]
    );
    // Nor may she remove Eve by any other way.
    assert_eq!(may_remove("mina", &seen, &parted, "eve"), Err(NOT_IN));
}

/// Point 4: the same person standing on the host's log, but as an owner
/// where she signed a member, is something she has to hear.
#[test]
fn the_same_person_standing_otherwise_on_the_host_s_log_is_told() {
    let backup = harbor_of_three();
    let ours = backup
        .clone()
        .then("mina", admission("mina", "zed", "member"));
    let seen = seen_by("mina", &ours);
    let theirs = backup.then("ada", admission("ada", "zed", "owner"));
    let parted = compared("mina", &seen, &ours, &theirs);
    assert_eq!(
        to_sign(&parted),
        (
            vec![],
            vec![(admission("mina", "zed", "member"), Cannot::UsedThere)]
        )
    );
}

/// Point 5: two of her certificates with the same handle. The first is
/// signed again; the second finds the handle taken by the first.
#[test]
fn the_second_of_two_certificates_with_one_handle_finds_it_taken() {
    let backup = harbor_of_three();
    let mut kim = member("kim", "member");
    kim.handle = Handle::new("zed").expect("a handle");
    let ours = backup
        .clone()
        .then("mina", admission("mina", "zed", "member"))
        .then(
            "mina",
            Change::Member {
                by: id("mina"),
                member: kim.clone(),
            },
        );
    let seen = seen_by("mina", &ours);
    let theirs = backup.then("eve", leave("eve"));
    let parted = compared("mina", &seen, &ours, &theirs);
    assert_eq!(
        to_sign(&parted),
        (
            vec![admission("mina", "zed", "member")],
            vec![(
                Change::Member {
                    by: id("mina"),
                    member: kim,
                },
                Cannot::HandleTaken
            )]
        )
    );
}

/// The lead's first condition: a record that lost what it saw (a stop
/// between two files) still reads the host's log with what her own log shows.
#[test]
fn the_host_s_log_is_read_with_what_her_own_log_shows() {
    let backup = harbor_of_three();
    let ours = backup.clone().then("mina", removal("mina", "eve"));
    let theirs = backup.then("mina", admission("mina", "zed", "member"));
    let parted = compared("mina", &Seen::default(), &ours, &theirs);
    assert!(parted.followed.saw_go(&who("eve").person_key));
    assert!(!is_in(&parted.followed, "eve"));
    assert_eq!(to_sign(&parted), (vec![removal("mina", "eve")], vec![]));
}

/// Someone seen go only beside a log: how is not known, and they are told,
/// never offered for removal.
#[test]
fn someone_seen_going_only_beside_a_log_is_not_removable() {
    let backup = harbor_of_three();
    let ours = backup
        .clone()
        .then("mina", admission("mina", "zed", "member"));
    let elsewhere = backup.clone().then("ada", removal("ada", "eve"));
    let mut log = read("mina", seen_by("mina", &ours), &backup);
    let beside = &elsewhere.0[3..];
    assert_eq!(
        log.read_beside(&harbor(), &root(), &TestKeys::default(), beside),
        BesideRead::All
    );
    let seen = log.seen().clone();
    let theirs = backup.then("mina", admission("mina", "kim", "member"));
    let parted = compared("mina", &seen, &ours, &theirs);
    assert_eq!(
        parted.returned,
        [Returned {
            person: member("eve", "member"),
            went: Went::NotKnown,
            removable: false,
        }]
    );
    assert_eq!(may_remove("mina", &seen, &parted, "eve"), Err(NOT_IN));
}

/// How someone went is read from the record that says so, whatever other id
/// the key was named under.
#[test]
fn how_someone_went_is_read_where_the_log_says_so() {
    let backup = harbor_of_three();
    // An id that sorts before Eve's, given her key after she was removed.
    let mut abe = member("abe", "member");
    abe.person_key = who("eve").person_key;
    let ours = backup.clone().then("ada", removal("ada", "eve")).then(
        "mina",
        Change::Member {
            by: id("mina"),
            member: abe,
        },
    );
    let seen = seen_by("mina", &ours);
    let theirs = backup.then("mina", admission("mina", "zoe", "member"));
    let parted = compared("mina", &seen, &ours, &theirs);
    assert!(matches!(
        parted.returned.as_slice(),
        [Returned {
            went: Went::Removed,
            removable: true,
            ..
        }]
    ));
}

/// The fresh check's history: Rae, whom the app saw go, signed Ada in; Ada
/// signed Kim. Ada is off the host's log, and so is anybody who could sign
/// her: Kim needs a new invite.
#[test]
fn a_way_back_through_someone_seen_go_off_the_log_is_a_new_invite() {
    let backup = Log::founded().then("mina", admission("mina", "eve", "member"));
    let ours = backup
        .clone()
        .then("mina", admission("mina", "rae", "owner"))
        .then("rae", admission("rae", "ada", "owner"))
        .then("ada", admission("ada", "kim", "member"))
        .then("mina", removal("mina", "rae"));
    let seen = seen_by("mina", &ours);
    let theirs = backup.then("eve", leave("eve"));
    let parted = compared("mina", &seen, &ours, &theirs);
    let kim = parted.lost.iter().find(
        |lost| matches!(lost, Lost::Admission { person, .. } if person.principal == id("kim")),
    );
    assert!(
        matches!(kim, Some(Lost::Admission { anew: true, .. })),
        "{:?}",
        parted.lost
    );
}

/// An owner whose device can't attest can't be signed again as an owner, so
/// whom they signed in needs a new invite.
#[test]
fn a_way_back_through_an_owner_who_cannot_attest_is_a_new_invite() {
    let backup = Log::founded().then("mina", admission("mina", "eve", "member"));
    let ours = backup
        .clone()
        .then("mina", admission("mina", "ada", "owner"))
        .then("ada", admission("ada", "zed", "member"));
    let theirs = backup.then("eve", leave("eve"));
    let unbound = |member: &Member| member.principal != id("ada");
    let seen = seen_by("zed", &ours);
    let WentBack::Parted(parted) = compare("zed", &seen, &ours, &theirs, &[], &unbound) else {
        panic!("another history");
    };
    assert_eq!(
        parted.again,
        Again::NotAnOwner {
            back: Some(WayBack::NewInvite)
        }
    );
}

/// Random histories. A log someone grew, a host that went back to a point of
/// it and grew another history there, anyone signing anything (a removed
/// owner's key included), and what is beside the host's log. Whatever an app
/// signs again holds what the rules above promise.
mod random {
    use super::*;

    const NAMES: [&str; 9] = [
        "mina", "ada", "bo", "rae", "eve", "kim", "zed", "theo", "zoe",
    ];

    struct Rng(u64);

    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 11
        }

        fn below(&mut self, n: usize) -> usize {
            usize::try_from(self.next() % n as u64).expect("small")
        }

        fn chance(&mut self, percent: usize) -> bool {
            self.below(100) < percent
        }

        fn pick<'a>(&mut self, from: &[&'a str]) -> &'a str {
            from[self.below(from.len())]
        }
    }

    /// The log as the host has it.
    fn as_host(log: &Log) -> MembershipLog {
        let mut host = MembershipLog::default();
        host.extend(&harbor(), &root(), &TestKeys::default(), &log.0)
            .expect("the log holds");
        host
    }

    /// The other key a host can give someone's id: one it holds.
    fn other_key(name: &str) -> String {
        format!("{name} other person")
    }

    /// The name of the test key `log` gives `name`'s id.
    fn key_in(host: &MembershipLog, name: &str) -> String {
        let given = host.person(&id(name)).expect("named").member.person_key;
        if given == who(name).person_key {
            person_key(name)
        } else {
            other_key(name)
        }
    }

    /// `name` as `host` has them.
    fn departed(host: &MembershipLog, name: &str) -> Departed {
        let member = host.person(&id(name)).expect("named").member;
        Departed {
            principal: member.principal,
            person_key: member.person_key,
            at_ms: 1,
        }
    }

    /// `log` grown by `count` random entries, each signed by someone it named
    /// with the key it gave them. Now and then an id is given another key, or
    /// someone gets another's handle: what a hostile host does.
    fn grow(rng: &mut Rng, mut log: Log, count: usize) -> Log {
        for _ in 0..count {
            let host = as_host(&log);
            let named: Vec<&str> = NAMES
                .into_iter()
                .filter(|name| host.person(&id(name)).is_some())
                .collect();
            let signer = rng.pick(&named);
            let change = match rng.below(10) {
                0..=4 => {
                    let role = if rng.chance(40) { "owner" } else { "member" };
                    let mut member = member(rng.pick(&NAMES), role);
                    if rng.chance(15) {
                        member.person_key = TestKeys::public(&other_key(
                            NAMES
                                .into_iter()
                                .find(|name| id(name) == member.principal)
                                .expect("a name"),
                        ));
                    }
                    if rng.chance(20) {
                        member.handle = Handle::new(rng.pick(&NAMES)).expect("a handle");
                    }
                    Change::Member {
                        by: id(signer),
                        member,
                    }
                }
                5..=7 => Change::Removal {
                    by: id(signer),
                    departed: departed(&host, rng.pick(&named)),
                },
                _ => Change::Leave {
                    departed: departed(&host, signer),
                },
            };
            let key = key_in(&host, signer);
            let next = entry(&key, log.head(), change);
            log.0.push(next);
        }
        log
    }

    /// How often each part of the rules was reached.
    #[derive(Default, Debug)]
    struct Reached {
        parted: usize,
        signed: usize,
        seen_gone: usize,
        taken: usize,
        handle_taken: usize,
        owner_unbound: usize,
        no_authority: usize,
        used_there: usize,
        returned: usize,
        signed_back: usize,
        lost: usize,
        not_an_owner: usize,
        unread: usize,
        under_her_id: usize,
        her_own_row: usize,
    }

    fn check(seed: u64, reached: &mut Reached) {
        let mut rng = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
        let founded = Log::founded().then("mina", admission("mina", "ada", "owner"));
        let grown = rng.below(8);
        let ours = grow(&mut rng, founded, 2 + grown);
        let point = 1 + rng.below(ours.0.len() - 1);
        let more = rng.below(6);
        let theirs = grow(&mut rng, ours.until(point), more);
        let beside = if rng.chance(30) {
            let from = 1 + rng.below(theirs.0.len());
            let more = 1 + rng.below(3);
            let other = grow(&mut rng, theirs.until(from), more);
            other.0[from..].to_vec()
        } else {
            Vec::new()
        };
        // Now and then one that follows nothing the app read.
        let mut beside = beside;
        if rng.chance(5) {
            let nowhere = LogHead {
                seq: 40,
                hash: head_of(&ours.0[0]).hash,
            };
            beside.push(entry(&person_key("ada"), nowhere, leave("ada")));
        }
        // Another history some apps read before or after, which the host kept
        // from others: what they saw there stays seen.
        let other_point = 1 + rng.below(ours.0.len());
        let more = 1 + rng.below(4);
        let elsewhere = grow(&mut rng, ours.until(other_point), more);

        // Apps whose person is in, and apps whose id the log gave another key.
        let readers: Vec<&str> = NAMES
            .into_iter()
            .filter(|name| {
                let log = read(name, Seen::default(), &ours);
                let other = log
                    .person(&id(name))
                    .is_some_and(|logged| logged.member.person_key != who(name).person_key);
                is_in(&log, name) || other
            })
            .collect();
        if readers.is_empty() {
            return;
        }
        let reader = rng.pick(&readers);
        let seen = if rng.chance(40) {
            read(reader, seen_by(reader, &elsewhere), &ours)
                .seen()
                .clone()
        } else {
            seen_by(reader, &ours)
        };
        let attests = rng.chance(80);
        let may_attest = |_: &Member| attests;
        let parted = match compare(reader, &seen, &ours, &theirs, &beside, &may_attest) {
            WentBack::Parted(parted) => *parted,
            WentBack::No
            | WentBack::Shorter(_)
            | WentBack::DoesNotHold(_)
            | WentBack::OwnLogStops(_) => return,
        };
        let me = who(reader);
        let under_her_id = read(reader, Seen::default(), &ours)
            .person(&me.principal)
            .is_some_and(|held| held.member.person_key != me.person_key);
        reached.parted += 1;
        reached.under_her_id += usize::from(under_her_id);
        reached.lost += usize::from(!parted.lost.is_empty());
        match &parted.again {
            Again::Sign { changes, cannot } => {
                reached.signed += usize::from(!changes.is_empty());
                for (_, why) in cannot {
                    match why {
                        Cannot::SeenGone => reached.seen_gone += 1,
                        Cannot::Taken => reached.taken += 1,
                        Cannot::HandleTaken => reached.handle_taken += 1,
                        Cannot::OwnerUnbound => reached.owner_unbound += 1,
                        Cannot::NoAuthority(_) => reached.no_authority += 1,
                        Cannot::UsedThere => reached.used_there += 1,
                    }
                }
            }
            Again::NotAnOwner { .. } => reached.not_an_owner += 1,
            Again::Unread => reached.unread += 1,
        }
        let why = format!("seed {seed}: {reader}");
        let set_aside = &ours.0[usize::try_from(parted.at).expect("small") - 1..];
        assert_eq!(
            parted
                .set_aside
                .iter()
                .map(|set| &set.entry)
                .collect::<Vec<_>>(),
            set_aside.iter().collect::<Vec<_>>(),
            "{why}"
        );
        let seen_now = parted.followed.seen().clone();
        let owner = |log: &MembershipLog| {
            log.person(&me.principal).is_some_and(|there| {
                there.is_in() && there.member.is_owner() && there.member.person_key == me.person_key
            })
        };
        let in_with_key = |log: &MembershipLog, person: &PersonRef| {
            log.person(&person.principal)
                .is_some_and(|there| there.is_in() && there.member.person_key == person.person_key)
        };

        // What is told: someone else's change that took effect for the app,
        // and no removal or admission by someone it saw go.
        for lost in &parted.lost {
            let (by, subject) = match lost {
                Lost::Removal { by, person, .. } | Lost::Admission { by, person, .. } => {
                    (Some(by), person)
                }
                Lost::Leave { person } => (None, person),
            };
            // Nothing about her id with another key; her own certificate,
            // which says who can sign her back, is told.
            let not_her = subject.principal == me.principal && subject.person_key != me.person_key;
            assert!(!not_her, "{why}: {lost:?}");
            if subject.principal == me.principal {
                reached.her_own_row += 1;
            }
            if let Some(by) = by {
                assert_ne!(by.principal, me.principal, "{why}: {lost:?}");
                assert!(!parted.followed.saw_go(&by.person_key), "{why}: {lost:?}");
            }
            // Only what the host's log lost: a removal or a leave of someone
            // it has as in again; an admission of someone not in by the app's
            // reading.
            let lost_there = match lost {
                Lost::Admission { .. } => {
                    !(in_with_key(&parted.followed, &subject.person())
                        && !parted.followed.saw_go(&subject.person_key))
                }
                Lost::Removal { .. } | Lost::Leave { .. } => {
                    in_with_key(&parted.host, &subject.person())
                }
            };
            assert!(lost_there, "{why}: {lost:?}");
            // Something the app held, which took effect for it.
            let held = parted.set_aside.iter().any(|set| {
                set.took_effect
                    && match (&set.entry.statement.change, lost) {
                        (Change::Removal { by, departed }, Lost::Removal { person, .. }) => {
                            departed.person() == person.person() && Some(by) == lost_by(lost)
                        }
                        (Change::Member { by, member }, Lost::Admission { person, .. }) => {
                            member == person && Some(by) == lost_by(lost)
                        }
                        (Change::Leave { departed }, Lost::Leave { person }) => {
                            departed.person() == person.person()
                        }
                        _ => false,
                    }
            });
            assert!(held, "{why}: {lost:?}");
            if let Lost::Removal {
                removable: true,
                person,
                ..
            } = lost
            {
                assert!(owner(&parted.host) && owner(&parted.followed), "{why}");
                assert!(in_with_key(&parted.host, &person.person()), "{why}");
            }
        }

        // Everyone back whom the app saw go is told, and removable only as
        // the removal check allows.
        for returned in &parted.returned {
            let person = returned.person.person();
            assert!(in_with_key(&parted.host, &person), "{why}: {returned:?}");
            assert!(
                parted.followed.saw_go(&person.person_key),
                "{why}: {returned:?}"
            );
            if returned.removable {
                assert!(owner(&parted.host) && owner(&parted.followed), "{why}");
                assert_eq!(returned.went, Went::Removed, "{why}: {returned:?}");
            }
            reached.returned += 1;
        }
        let told_back = parted
            .host
            .people()
            .filter(|there| there.is_in() && parted.followed.saw_go(&there.member.person_key));
        assert_eq!(told_back.count(), parted.returned.len(), "{why}");
        // Her way back names someone who can sign there, never herself.
        if let Again::NotAnOwner {
            back: Some(WayBack::SignedBy(signer)),
        } = &parted.again
        {
            assert_ne!(signer.principal, me.principal, "{why}");
            // An owner who signs there now, or one off the host's log whose
            // own signer can sign them back in turn, up to one who signs now.
            let signers: std::collections::BTreeMap<_, _> = ours
                .0
                .iter()
                .rev()
                .filter_map(|entry| match &entry.statement.change {
                    Change::Member { by, member } => {
                        Some((member.principal.clone(), (by.clone(), member.clone())))
                    }
                    _ => None,
                })
                .collect();
            let signs_now = |log: &MembershipLog, who: &Member| {
                log.person(&who.principal).is_some_and(|there| {
                    there.is_in()
                        && there.member.is_owner()
                        && there.member.person_key == who.person_key
                })
            };
            let mut at = signer.clone();
            let mut steps = 0;
            while !(signs_now(&parted.host, &at)
                && signs_now(&parted.followed, &at)
                && !parted.followed.saw_go(&at.person_key))
            {
                assert!(!parted.followed.saw_go(&at.person_key), "{why}: {at:?}");
                assert!(at.is_owner(), "{why}: {at:?}");
                let on_host = parted.host.people();
                assert!(
                    !on_host
                        .into_iter()
                        .any(|there| there.member.person_key == at.person_key),
                    "{why}: {at:?}"
                );
                let (by, _) = signers.get(&at.principal).expect("a certificate");
                assert_ne!(by, &at.principal, "{why}: the founder signs nobody back");
                at = signers.get(by).expect("a signer").1.clone();
                steps += 1;
                assert!(steps <= NAMES.len(), "{why}: no end");
            }
            reached.signed_back += 1;
        }

        // Removing again reaches only someone the host's log alone has as in
        // with that id and key, whom the app saw go or has as in itself, and
        // only for an owner on both.
        for name in NAMES {
            for person in [
                who(name),
                PersonRef {
                    person_key: TestKeys::public(&other_key(name)),
                    ..who(name)
                },
            ] {
                let reader_ = Reader {
                    organization: &harbor(),
                    root_key: &root(),
                    keys: &TestKeys::default(),
                    me: &me,
                    seen: &seen,
                    may_attest: &may_attest,
                };
                if reader_.may_remove(&parted, &person).is_err() {
                    continue;
                }
                // Seen go only as her own log has them removed.
                let removed_in_hers = read(reader, seen.clone(), &ours).people().any(|held| {
                    held.member.person_key == person.person_key
                        && matches!(held.gone, Some(dure_team::identity::Gone::Removed { .. }))
                });
                let in_for_her = in_with_key(&parted.followed, &person)
                    && !parted.followed.saw_go(&person.person_key);
                let for_her =
                    in_for_her || (parted.followed.saw_go(&person.person_key) && removed_in_hers);
                assert!(
                    in_with_key(&parted.host, &person) && for_her,
                    "{why}: {person:?}"
                );
                assert!(
                    owner(&parted.host) && owner(&parted.followed),
                    "{why}: {person:?}"
                );
            }
        }

        let Again::Sign { changes, .. } = &parted.again else {
            return;
        };
        let mut after = theirs.clone();
        for change in changes {
            // Only what she signed with her own key, that took effect for her
            // app, and no leave.
            assert!(!matches!(change, Change::Leave { .. }), "{why}");
            let hers = parted.set_aside.iter().any(|set| {
                set.took_effect
                    && &set.entry.statement.change == change
                    && set
                        .entry
                        .holds(&harbor(), &me.person_key, &TestKeys::default())
            });
            assert!(hers, "{why}: {change:?}");
            // Nobody the app saw go comes back.
            if let Change::Member { member, .. } = change {
                assert!(
                    !seen_now.gone().any(|key| key == &member.person_key),
                    "{why}"
                );
            }
            // The host takes it.
            let next = entry(&person_key(reader), after.head(), change.clone());
            assert!(host_takes(&after, &next), "{why}: {change:?}");
            after.0.push(next);
        }
        // For her app, each did what it says.
        let log = read(reader, seen_now.clone(), &after);
        for change in changes {
            match change {
                Change::Member { member, .. } => {
                    assert!(in_with_key(&log, &member.person()), "{why}: {change:?}");
                }
                Change::Removal { departed, .. } => {
                    let gone =
                        !in_with_key(&log, &departed.person()) || log.saw_go(&departed.person_key);
                    assert!(gone, "{why}: {change:?}");
                }
                Change::Leave { .. } | Change::Unknown => unreachable!(),
            }
        }
        // An app that saw the reader go passes over all of it.
        for other in NAMES {
            for history in [&ours, &elsewhere] {
                let seen = seen_by(other, history);
                if !seen.gone().any(|key| key == &me.person_key) {
                    continue;
                }
                let before = read(other, seen.clone(), &theirs);
                let log = read(other, seen, &after);
                // Who is in for it is as before. A certificate it passed over
                // names someone and lets nobody in.
                let in_now = |log: &MembershipLog| {
                    log.people()
                        .filter(|p| p.is_in() && !log.saw_go(&p.member.person_key))
                        .map(|p| p.member.person())
                        .collect::<Vec<_>>()
                };
                assert_eq!(in_now(&before), in_now(&log), "{why}: {other}");
            }
        }
        // Asked again, nothing is left to sign.
        let WentBack::Parted(again) = compare(reader, &seen, &ours, &after, &beside, &may_attest)
        else {
            panic!("{why}: another history still");
        };
        if let Again::Sign { changes, .. } = &again.again {
            assert_eq!(changes, &[] as &[Change], "{why}");
        }
    }

    fn lost_by(lost: &Lost) -> Option<&PrincipalId> {
        match lost {
            Lost::Removal { by, .. } | Lost::Admission { by, .. } => Some(&by.principal),
            Lost::Leave { .. } => None,
        }
    }

    #[test]
    fn whatever_is_signed_again_holds_in_random_histories() {
        let mut reached = Reached::default();
        for seed in 0..3_000 {
            check(seed, &mut reached);
        }
        // Each part was reached often enough to mean something.
        let Reached {
            parted,
            signed,
            seen_gone,
            taken,
            handle_taken,
            owner_unbound,
            lost,
            not_an_owner,
            unread,
            under_her_id,
            her_own_row,
            used_there,
            returned,
            signed_back,
            ..
        } = reached;
        assert!(
            used_there > 10 && returned > 10 && signed_back > 10,
            "{reached:?}"
        );
        assert!(parted > 1_000 && signed > 200 && lost > 100, "{reached:?}");
        assert!(
            not_an_owner > 100 && unread > 20 && under_her_id > 20 && her_own_row > 20,
            "{reached:?}"
        );
        assert!(
            seen_gone > 10 && taken > 10 && handle_taken > 10 && owner_unbound > 10,
            "{reached:?}"
        );
    }
}
