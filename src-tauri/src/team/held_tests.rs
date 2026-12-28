use std::path::PathBuf;

use dure_team::conversation::{ConversationKind, Visibility};
use dure_team::host::{Command, Event};
use dure_team::identity::PersonRef;

use super::super::messages::Shown;
use super::super::record::tests::stopping_at;
use super::super::record::{
    HeldAt, HeldMark, HeldRead, RecordError, MAX_BASE_BYTES, MAX_LESSON_BYTES,
};
use super::super::test_host::*;
use super::super::watch::WatchStop;
use super::*;

/// A signed message of Theo's in `conversation`, at `seq`, as the memory is
/// handed it: `revision`, and deleted or not. The memory reads, and does
/// not check, its signature.
fn shown(
    organization: &Organization,
    conversation: &Conversation,
    seq: u64,
    client: &str,
    revision: u64,
    body: &str,
) -> Shown {
    let message = signed(
        organization,
        conversation,
        organization.head(),
        seq,
        body,
        None,
    );
    as_shown(organization, message, client, revision)
}

fn as_shown(
    organization: &Organization,
    mut message: Message,
    client: &str,
    revision: u64,
) -> Shown {
    message.client_id = dure_team::id::ClientId::new(client).unwrap();
    if let Some(signed) = message.signed.as_mut() {
        signed.signature.version.revision = revision;
    }
    let author = PersonRef {
        principal: message.author.clone(),
        person_key: *organization.member.keys.person(),
    };
    Shown::Signed { message, author }
}

fn deleted(shown: Shown) -> Shown {
    map(shown, |message| {
        message.body = String::new();
        message.deleted_at_ms = Some(9);
    })
}

fn map(shown: Shown, change: impl FnOnce(&mut Message)) -> Shown {
    match shown {
        Shown::Signed {
            mut message,
            author,
        } => {
            change(&mut message);
            Shown::Signed { message, author }
        }
        agent => agent,
    }
}

/// Whether the memory lets `shown` show, learning what it teaches.
fn admits(held: &mut Held, key: &HeldKey, shown: Shown) -> bool {
    held.admit(key, shown).is_some()
}

/// The memory's key for `organization`, made on first use.
fn key_of(organization: &Organization) -> HeldKey {
    match organization
        .member
        .organizations
        .read_chain(&organization.member.kept, Chain::Held)
        .unwrap()
    {
        HeldRead::Held { key, .. } => key,
        HeldRead::Tampered(_) => panic!("tampered"),
    }
}

/// The memory beside `organization`'s record and the link it reached, as
/// the app reads it; nothing when it is not this app's.
fn read(organization: &Organization) -> Option<(Held, HeldMark)> {
    match organization
        .member
        .organizations
        .read_chain(&organization.member.kept, Chain::Held)
        .unwrap()
    {
        HeldRead::Held {
            base, lessons, at, ..
        } => Some((
            Held::read(base.as_deref(), &lessons).unwrap(),
            at.mark().clone(),
        )),
        HeldRead::Tampered(_) => None,
    }
}

/// A save of the memory as another program makes it: read, change, save.
fn saves(
    organization: &Organization,
    change: impl FnOnce(&mut Held, &HeldKey),
) -> Result<HeldAt, RecordError> {
    let organizations = &organization.member.organizations;
    let kept = &organization.member.kept;
    let HeldRead::Held {
        key,
        base,
        lessons,
        at,
    } = organizations.read_chain(kept, Chain::Held)?
    else {
        panic!("tampered");
    };
    let mut held = Held::read(base.as_deref(), &lessons).unwrap();
    change(&mut held, &key);
    let lesson = serde_json::to_string(&held.lesson().expect("something learned")).unwrap();
    organizations.save_chain(kept, Chain::Held, &key, &at, &lesson, || {
        Ok(serde_json::to_string(&held).unwrap())
    })
}

/// A save of Theo's message `n` in general, as `client-n`.
fn saves_message(organization: &Organization, n: u64) -> Result<HeldAt, RecordError> {
    let general = conversation(ConversationKind::Channel);
    let client = format!("client-{n}");
    saves(organization, |held, key| {
        assert!(admits(
            held,
            key,
            shown(organization, &general, n, &client, 0, "x")
        ));
    })
}

/// The memory's base and journal.
fn files(organization: &Organization) -> (PathBuf, PathBuf) {
    let organizations = &organization.member.organizations;
    let id = organization.member.kept.id();
    (
        organizations.directory().join(format!("{id}.held")),
        organizations.directory().join(format!("{id}.journal")),
    )
}

/// The record of `organization`, as it is now.
fn record(organization: &Organization) -> Kept {
    organization
        .member
        .organizations
        .find(organization.id())
        .unwrap()
        .unwrap()
}

fn page<'a>(conversation: &'a Conversation, verdicts: Vec<Option<Shown>>) -> Page<'a> {
    Page {
        conversation,
        verdicts,
        span: None,
        delivered: Vec::new(),
    }
}

#[test]
fn a_message_shows_only_where_and_as_the_app_verified_it_newest() {
    let organization = Organization::new();
    let key = key_of(&organization);
    let general = conversation(ConversationKind::Channel);
    let mut design = conversation(ConversationKind::Channel);
    design.id = dure_team::id::ResourceId::new("design").unwrap();
    let mut held = Held::default();
    let at = |seq, revision, body: &str| shown(&organization, &general, seq, "c-a", revision, body);
    assert!(admits(&mut held, &key, at(4, 0, "hi")));
    // The same again, as it was.
    assert!(admits(&mut held, &key, at(4, 0, "hi")));
    // At another number, in another conversation, or under a thread: moved
    // or repeated.
    assert!(!admits(&mut held, &key, at(9, 0, "hi")));
    assert!(!admits(
        &mut held,
        &key,
        shown(&organization, &design, 4, "c-a", 0, "hi")
    ));
    assert!(!admits(
        &mut held,
        &key,
        map(at(4, 0, "hi"), |message| message.thread_root = Some(2))
    ));
    // Another form at the same revision: other words, or the same words
    // under another signature (another time, device or head).
    assert!(!admits(&mut held, &key, at(4, 0, "ho")));
    let other = signed(
        &organization,
        &general,
        organization.head(),
        5,
        "other",
        None,
    );
    assert!(!admits(
        &mut held,
        &key,
        map(at(4, 0, "hi"), |message| {
            if let (Some(signed), Some(other)) = (message.signed.as_mut(), other.signed) {
                signed.signature.value = other.signature.value;
            }
        })
    ));
    // An edit, then the form before it.
    assert!(admits(&mut held, &key, at(4, 1, "hey")));
    assert!(!admits(&mut held, &key, at(4, 0, "hi")));
    // A deletion is final: only the deletion itself shows from then on.
    assert!(admits(&mut held, &key, deleted(at(4, 2, ""))));
    assert!(admits(&mut held, &key, deleted(at(4, 2, ""))));
    assert!(!admits(&mut held, &key, at(4, 3, "back")));
    assert!(!admits(&mut held, &key, deleted(at(4, 3, ""))));
    assert!(!admits(&mut held, &key, at(4, 1, "hey")));
}

#[test]
fn mentions_are_one_form_in_any_order_as_the_signature_reads_them() {
    let organization = Organization::new();
    let key = key_of(&organization);
    let general = conversation(ConversationKind::Channel);
    let with = |mentions: &[&str]| {
        map(
            shown(&organization, &general, 4, "c-a", 1, "hi"),
            |message| {
                message.mentions = mentions
                    .iter()
                    .map(|id| dure_team::id::PrincipalId::new(*id).unwrap())
                    .collect();
            },
        )
    };
    let mut held = Held::default();
    assert!(admits(&mut held, &key, with(&[OWNER, THEO])));
    // Reordered or repeated by the host: the same revision, not another form.
    assert!(admits(&mut held, &key, with(&[THEO, OWNER])));
    assert!(admits(&mut held, &key, with(&[THEO, OWNER, THEO])));
    // Someone else mentioned is another form.
    assert!(!admits(&mut held, &key, with(&[OWNER])));
}

#[test]
fn live_messages_and_deletions_each_keep_a_room_of_their_own() {
    let organization = Organization::new();
    let key = key_of(&organization);
    let general = conversation(ConversationKind::Channel);
    let mut held = Held::default();
    let live = |n: usize| {
        shown(
            &organization,
            &general,
            n as u64 + 1,
            &format!("l-{n}"),
            0,
            "y",
        )
    };
    let gone = |n: usize| {
        deleted(shown(
            &organization,
            &general,
            100_000 + n as u64,
            &format!("d-{n}"),
            1,
            "",
        ))
    };
    for n in 0..MAX_HELD_MESSAGES {
        assert!(admits(&mut held, &key, live(n)));
    }
    // Deletions past their room do not push out what is not deleted.
    for n in 0..MAX_HELD_DELETED * 3 {
        assert!(admits(&mut held, &key, gone(n)));
    }
    assert_eq!(held.messages.len(), MAX_HELD_MESSAGES);
    assert_eq!(held.deleted.len(), MAX_HELD_DELETED);
    assert!(admits(&mut held, &key, live(0)));
    // Nor live messages past theirs a deletion.
    let deletions: Vec<String> = held.deleted.keys().cloned().collect();
    for n in MAX_HELD_MESSAGES..MAX_HELD_MESSAGES * 4 {
        assert!(admits(&mut held, &key, live(n)));
    }
    assert_eq!(held.deleted.keys().cloned().collect::<Vec<_>>(), deletions);
    // A deletion it holds stays final, where it was; one it let go of is
    // unknown, as the stated limit says.
    let before = |n: usize| {
        shown(
            &organization,
            &general,
            100_000 + n as u64,
            &format!("d-{n}"),
            0,
            "x",
        )
    };
    let newest = MAX_HELD_DELETED * 3 - 1;
    assert!(!admits(&mut held, &key, before(newest)));
    assert!(admits(&mut held, &key, gone(newest)));
    assert!(admits(&mut held, &key, before(0)));
}

#[test]
fn a_deletion_of_a_held_message_moves_to_the_deletions_room() {
    let organization = Organization::new();
    let key = key_of(&organization);
    let general = conversation(ConversationKind::Channel);
    let mut held = Held::default();
    assert!(admits(
        &mut held,
        &key,
        shown(&organization, &general, 1, "c-gone", 0, "x")
    ));
    assert!(admits(
        &mut held,
        &key,
        deleted(shown(&organization, &general, 1, "c-gone", 1, ""))
    ));
    assert_eq!((held.messages.len(), held.deleted.len()), (0, 1));
    // Pressure of live messages: it stays.
    for n in 0..MAX_HELD_MESSAGES + 3 {
        let client = format!("c-{n}");
        assert!(admits(
            &mut held,
            &key,
            shown(&organization, &general, 10 + n as u64, &client, 0, "y")
        ));
    }
    assert!(!admits(
        &mut held,
        &key,
        shown(&organization, &general, 1, "c-gone", 0, "x")
    ));
    assert!(admits(
        &mut held,
        &key,
        deleted(shown(&organization, &general, 1, "c-gone", 1, ""))
    ));
    assert!(!admits(
        &mut held,
        &key,
        deleted(shown(&organization, &general, 5, "c-gone", 1, ""))
    ));
}

#[test]
fn a_place_is_learned_only_where_a_signed_message_was_admitted() {
    let organization = Organization::new();
    let (_host, client) = following(&organization);
    let kept = &organization.member.kept;
    // Pages of conversations with nothing signed in them: no place learned,
    // and nothing saved but the first reading's note of who had gone.
    for n in 0..MAX_HELD_PLACES * 2 {
        let mut made_up = conversation(ConversationKind::Channel);
        made_up.id = dure_team::id::ResourceId::new(format!("x-{n}")).unwrap();
        client
            .remembered(kept, vec![page(&made_up, vec![None])])
            .unwrap();
    }
    assert_eq!(record(&organization).joined().progress.held.count, 1);
    let general = conversation(ConversationKind::Channel);
    let posted = signed(&organization, &general, organization.head(), 1, "hi", None);
    client
        .check_messages(kept, &general, vec![posted], None)
        .unwrap();
    // The one where something was signed is held.
    let mut private = general.clone();
    private.visibility = Visibility::Private;
    assert!(client.place_differs(kept, &private).unwrap());

    // A place this build does not know all of is not learned.
    let key = key_of(&organization);
    let mut unknown = conversation(ConversationKind::Channel);
    unknown.id = dure_team::id::ResourceId::new("odd").unwrap();
    unknown.visibility = Visibility::Unknown;
    let mut held = Held::default();
    held.learn_place(&key, &unknown);
    assert!(held.places.is_empty());
}

#[test]
fn what_a_page_teaches_is_kept_once_before_it_is_shown() {
    let organization = Organization::new();
    let general = conversation(ConversationKind::Channel);
    let (host, client) = listed(&organization, &general);
    let kept = &organization.member.kept;
    let head = organization.head();
    let posted = signed(&organization, &general, head, 1, "hi", None);
    let checked = client
        .check_messages(kept, &general, vec![posted], None)
        .unwrap();
    assert_eq!(checked.shown.len(), 1);
    // By the time it is shown, the memory is saved, and the record holds
    // its link.
    let (held, mark) = read(&organization).unwrap();
    assert_eq!((held.messages.len(), mark.count), (1, 1));
    assert_eq!(record(&organization).joined().progress.held, mark);

    // A thread's root and its reply: one save.
    let root = signed(&organization, &general, head, 4, "a question", None);
    let reply = signed(&organization, &general, head, 5, "an answer", Some(&root));
    let (checked, _) = client
        .check_with_root(kept, &general, vec![reply], &root, None)
        .unwrap();
    assert_eq!(checked.shown.len(), 1);
    let (held, mark) = read(&organization).unwrap();
    assert_eq!((held.messages.len(), mark.count), (3, 2));

    // A watch page with the replies of two threads, roots and all: one save.
    let roots = [6, 8].map(|seq| signed(&organization, &general, head, seq, "root", None));
    let replies = roots.iter().map(|root| {
        signed(
            &organization,
            &general,
            head,
            root.seq + 1,
            "reply",
            Some(root),
        )
    });
    for root in &roots {
        host.then(opens(3, messages_page(vec![root.clone()])));
    }
    let shown = client
        .check_events(
            kept,
            replies.map(Event::Posted).collect(),
            &WatchStop::default(),
        )
        .unwrap();
    assert_eq!(shown.events.len(), 2);
    let (held, mark) = read(&organization).unwrap();
    assert_eq!((held.messages.len(), mark.count), (MAX_HELD_MESSAGES, 3));

    // A save that fails shows nothing of the page.
    let (_, journal) = files(&organization);
    std::fs::remove_file(&journal).unwrap();
    std::fs::create_dir(&journal).unwrap();
    let another = signed(&organization, &general, head, 20, "ho", None);
    assert!(client
        .check_messages(kept, &general, vec![another], None)
        .is_err());
}

#[test]
fn a_conversation_whose_place_changed_shows_nothing_signed_and_says_why() {
    let organization = Organization::new();
    let (host, client) = following(&organization);
    let kept = &organization.member.kept;
    let general = conversation(ConversationKind::Channel);
    let posted = signed(&organization, &general, organization.head(), 1, "hi", None);
    client
        .check_messages(kept, &general, vec![posted], None)
        .unwrap();
    let mut private = general.clone();
    private.visibility = Visibility::Private;
    let posted = signed(&organization, &private, organization.head(), 2, "hey", None);
    let checked = client
        .check_messages(kept, &private, vec![posted], None)
        .unwrap();
    assert_eq!(checked.shown, []);
    assert!(checked.place_conflict);
    assert!(!checked.conflict && !checked.memory_broken);
    // Nor is anything signed there.
    assert!(client.place_is_held_otherwise(kept, &private).unwrap());
    // Nor that a message there was removed: a word about a person's message
    // the memory cannot weigh where it holds the place otherwise.
    let mut taken = signed(
        &organization,
        &private,
        organization.head(),
        3,
        "spam",
        None,
    );
    taken.empty(9, None);
    // It claims no signature: the log is read on first.
    host.then(opens(2, super::super::test_host::page(&[])));
    let checked = client
        .check_messages(kept, &private, vec![taken], None)
        .unwrap();
    assert_eq!(checked.shown, []);
    assert!(checked.place_conflict);
}

#[test]
fn neither_what_a_message_said_nor_whom_a_direct_message_is_between_is_kept_in_clear() {
    let organization = Organization::new();
    let (_host, client) = following(&organization);
    let kept = &organization.member.kept;
    let mut direct = conversation(ConversationKind::Dm);
    direct.id = dure_team::id::ResourceId::new("dm-1").unwrap();
    let posted = signed(&organization, &direct, organization.head(), 1, "ok", None);
    client
        .check_messages(kept, &direct, vec![posted], None)
        .unwrap();
    let (base, journal) = files(&organization);
    let in_clear = |kept_text: &str| {
        for clear in ["\"ok\"", OWNER, THEO, "c-1"] {
            assert!(!kept_text.contains(clear), "{clear} in {kept_text}");
        }
    };
    in_clear(&std::fs::read_to_string(&journal).unwrap());
    // Nor once the journal is written as the base.
    saves_until_compacted(&organization, 100);
    in_clear(&std::fs::read_to_string(&base).unwrap());
    // Each is a tag of the memory's own key: the same message and place
    // under another organization's key read otherwise.
    let other = Organization::new();
    let (one, two) = (key_of(&organization), key_of(&other));
    let message = signed(&organization, &direct, organization.head(), 1, "ok", None);
    assert_ne!(name_of(&one, &message), name_of(&two, &message));
    assert_ne!(form_of(&one, &message, 0), form_of(&two, &message, 0));
    assert_ne!(place_of(&one, &direct), place_of(&two, &direct));
}

#[test]
fn an_older_memory_brought_back_is_not_this_app_s() {
    let organization = Organization::new();
    let (_host, client) = following(&organization);
    let kept = &organization.member.kept;
    let general = conversation(ConversationKind::Channel);
    let first = signed(&organization, &general, organization.head(), 1, "one", None);
    client
        .check_messages(kept, &general, vec![first.clone()], None)
        .unwrap();
    let (_, journal) = files(&organization);
    let older = std::fs::read(&journal).unwrap();
    let second = signed(&organization, &general, organization.head(), 2, "two", None);
    client
        .check_messages(kept, &general, vec![second], None)
        .unwrap();

    // The memory as it was before the second page, brought back.
    std::fs::write(&journal, older).unwrap();
    assert!(read(&organization).is_none());
    super::super::client::quit(&organization.member.organizations);
    // A fresh app reads the log before it checks the page.
    let host = TestHost::new(
        &organization.member.organizations,
        [opens(5, page_with_device(&organization, &organization.log))],
    );
    let again = super::super::test_host::client(&organization.member, &host);
    let agents = agents(&general, 3, "on it");
    let checked = again
        .check_messages(kept, &general, vec![first, agents.clone()], None)
        .unwrap();
    // Nothing signed shows; an agent's message, which depends on nothing
    // kept, does. The person is told it is this app's memory.
    assert_eq!(checked.shown, [Shown::Agent { message: agents }]);
    assert!(checked.memory_broken);
    assert!(!checked.place_conflict);

    // So is no memory at all, once one was kept.
    std::fs::remove_file(&journal).unwrap();
    assert!(read(&organization).is_none());
}

#[test]
fn another_memory_at_the_same_count_is_not_this_app_s() {
    let organization = Organization::new();
    let general = conversation(ConversationKind::Channel);
    let (_, journal) = files(&organization);
    // A lesson saved, and the record not written after it.
    assert!(stopping_at("held saved", || {
        let _ = saves_message(&organization, 1);
    }));
    let first = std::fs::read(&journal).unwrap();
    // Taken away, the memory reads as the record says: nothing yet.
    std::fs::remove_file(&journal).unwrap();
    assert_eq!(read(&organization).unwrap().1.count, 0);
    // A deletion verified and saved at the same count, the record with it.
    saves(&organization, |held, key| {
        assert!(admits(
            held,
            key,
            deleted(shown(&organization, &general, 7, "c-m", 1, ""))
        ));
    })
    .unwrap();
    assert_eq!(record(&organization).joined().progress.held.count, 1);
    // The first put back: sealed, at the record's count, and not its link.
    std::fs::write(&journal, first).unwrap();
    assert!(read(&organization).is_none());
}

#[test]
fn a_reset_cut_short_never_brings_an_older_memory_back() {
    for (point, holds) in [("chain key removed", false), ("chain reset", true)] {
        let organization = Organization::new();
        let organizations = &organization.member.organizations;
        let kept = &organization.member.kept;
        let (_, journal) = files(&organization);
        // One link: a copy of it is a memory this app once held.
        saves_message(&organization, 1).unwrap();
        let older = std::fs::read(&journal).unwrap();
        saves_message(&organization, 2).unwrap();
        // The copy brought back: the memory does not hold.
        std::fs::write(&journal, &older).unwrap();
        assert!(read(&organization).is_none());
        assert!(stopping_at(point, || {
            let _ = organizations.reset_chain(kept, Chain::Held);
        }));
        // Before the link goes, the memory still does not hold, and the reset
        // is made again; after, it is cleared at its next reading. Either way
        // nothing of the copy comes back.
        assert_eq!(read(&organization).is_some(), holds, "{point}");
        if !holds {
            organizations.reset_chain(kept, Chain::Held).unwrap();
        }
        let (held, mark) = read(&organization).expect("cleared, not tampered");
        assert_eq!((held.messages.len(), mark.count), (0, 0), "{point}");
    }
}

#[test]
fn a_save_cut_short_between_the_memory_and_the_record_is_finished() {
    let organization = Organization::new();
    let organizations = &organization.member.organizations;
    let kept = &organization.member.kept;
    // Stopped after the memory, before the record: twice over.
    for n in [1, 2] {
        assert!(stopping_at("held saved", || {
            let _ = saves_message(&organization, n);
        }));
        assert_eq!(record(&organization).joined().progress.held.count, n - 1);
        // Read, with the record caught up first.
        let (held, mark) = read(&organization).unwrap();
        assert_eq!((held.messages.len() as u64, mark.count), (n, n));
        assert_eq!(record(&organization).joined().progress.held, mark);
    }
    // Nor one past a link the record holds as another save at that count.
    let saved = record(&organization).joined().progress.held.clone();
    organizations
        .update_progress(kept, |progress| {
            progress.held = HeldMark {
                count: 1,
                tag: "0".repeat(64),
            }
        })
        .unwrap();
    assert!(read(&organization).is_none());
    organizations
        .update_progress(kept, |progress| progress.held = saved)
        .unwrap();
    // Two links past the record are not this app's.
    saves_message(&organization, 3).unwrap();
    let (_, journal) = files(&organization);
    let first: serde_json::Value = serde_json::from_str(
        std::fs::read_to_string(&journal)
            .unwrap()
            .lines()
            .next()
            .unwrap(),
    )
    .unwrap();
    let saved = record(&organization).joined().progress.held.clone();
    organizations
        .update_progress(kept, |progress| {
            progress.held = HeldMark {
                count: 1,
                tag: first["seal"].as_str().unwrap().into(),
            }
        })
        .unwrap();
    assert!(read(&organization).is_none());
    // The record's own link reads again.
    organizations
        .update_progress(kept, |progress| progress.held = saved)
        .unwrap();
    assert!(read(&organization).is_some());
}

#[test]
fn a_tail_cut_short_and_then_a_crash_leave_the_chain_whole() {
    let organization = Organization::new();
    let (_, journal) = files(&organization);
    saves_message(&organization, 1).unwrap();
    // A write cut short: half a line.
    let mut torn = std::fs::read(&journal).unwrap();
    torn.extend_from_slice(b"{\"version\":1,\"counter\":2,\"prev\":\"");
    std::fs::write(&journal, &torn).unwrap();
    assert_eq!(read(&organization).unwrap().1.count, 1);
    // The next save cuts it, and stops before the record.
    assert!(stopping_at("held saved", || {
        let _ = saves_message(&organization, 2);
    }));
    let (held, mark) = read(&organization).unwrap();
    assert_eq!((held.messages.len(), mark.count), (2, 2));
    // The journal holds the two links and nothing else.
    let kept_text = std::fs::read_to_string(&journal).unwrap();
    assert_eq!(kept_text.lines().count(), 2);
    assert!(kept_text.ends_with('\n'));
    saves_message(&organization, 3).unwrap();
    assert_eq!(read(&organization).unwrap().1.count, 3);
}

#[test]
fn a_journal_line_moved_between_files_is_no_link() {
    let one = Organization::new();
    let other = Organization::new();
    let (one_base, one_journal) = files(&one);
    let (other_base, other_journal) = files(&other);
    saves_message(&one, 1).unwrap();
    let first = std::fs::read_to_string(&one_journal).unwrap();
    // Into another record's journal, where its first link would go: sealed
    // for the record it came from, it is not this one's.
    key_of(&other);
    std::fs::write(&other_journal, &first).unwrap();
    let (held, mark) = read(&other).unwrap();
    assert_eq!((held.messages.len(), mark.count), (0, 0));
    assert_eq!(record(&other).joined().progress.held.count, 0);
    // Nor its base: before any save counts there, what is no link is
    // cleared.
    std::fs::write(&other_base, &first).unwrap();
    assert_eq!(read(&other).unwrap().1.count, 0);
    assert!(!other_base.exists());

    // Within its own journal: again after the next link, it is no link and
    // is not read; before it, the chain does not reach the record.
    saves_message(&one, 2).unwrap();
    let both = std::fs::read_to_string(&one_journal).unwrap();
    let second = both.strip_prefix(&first).unwrap().to_owned();
    std::fs::write(&one_journal, format!("{both}{first}")).unwrap();
    let (held, mark) = read(&one).unwrap();
    assert_eq!((held.messages.len(), mark.count), (2, 2));
    std::fs::write(&one_journal, format!("{second}{first}")).unwrap();
    assert!(read(&one).is_none());
    // A line's fields as the base, in the base's own shape: its tag is the
    // key's over a line, not a base, so it is no link.
    let line: serde_json::Value = serde_json::from_str(&second).unwrap();
    let as_base = serde_json::json!({
        "version": line["version"],
        "id": one.member.kept.id(),
        "counter": line["counter"],
        "prev": line["prev"],
        "held": line["lesson"],
        "seal": line["seal"],
    });
    std::fs::write(&one_journal, "").unwrap();
    std::fs::write(&one_base, as_base.to_string()).unwrap();
    assert!(read(&one).is_none());
}

/// Saves messages until the journal is written as the base; says how many.
fn saves_until_compacted(organization: &Organization, from: u64) -> u64 {
    let (base, _) = files(organization);
    let before = std::fs::read(&base).ok();
    let mut n = from;
    loop {
        saves_message(organization, n).unwrap();
        if std::fs::read(&base).ok() != before {
            return n;
        }
        n += 1;
        assert!(n < from + 1_000, "never compacted");
    }
}

#[test]
fn the_journal_is_written_as_a_base_of_the_same_chain_once_it_outgrows_it() {
    let organization = Organization::new();
    let key = key_of(&organization);
    let general = conversation(ConversationKind::Channel);
    let (_, journal) = files(&organization);
    // A base a stop left half written: the next base clears it.
    let left = organization
        .member
        .organizations
        .directory()
        .join(".held.left.tmp");
    std::fs::write(&left, "half").unwrap();
    let last = saves_until_compacted(&organization, 1);
    assert!(!left.exists());
    // The base is the record's link, and the journal starts again from it.
    let (held, mark) = read(&organization).unwrap();
    assert_eq!(mark.count, last);
    assert_eq!(std::fs::metadata(&journal).map_or(0, |file| file.len()), 0);
    saves_message(&organization, last + 1).unwrap();
    let (after, mark) = read(&organization).unwrap();
    assert_eq!(mark.count, last + 1);
    // What the base and the journal make is what was learned, as one
    // memory learns it.
    let mut expected = Held::default();
    for n in 1..=last + 1 {
        let client = format!("client-{n}");
        admits(
            &mut expected,
            &key,
            shown(&organization, &general, n, &client, 0, "x"),
        );
    }
    assert_eq!(after.messages, expected.messages);
    assert_eq!(after.next, expected.next);
    assert_ne!(held.messages, after.messages);
}

#[test]
fn a_stale_base_with_a_newer_journal_is_not_this_app_s() {
    let organization = Organization::new();
    let (base, journal) = files(&organization);
    let last = saves_until_compacted(&organization, 1);
    saves_message(&organization, last + 1).unwrap();
    let (older_base, older_journal) = (
        std::fs::read(&base).unwrap(),
        std::fs::read(&journal).unwrap(),
    );
    let last = saves_until_compacted(&organization, last + 2);
    saves_message(&organization, last + 1).unwrap();
    saves_message(&organization, last + 2).unwrap();
    assert!(read(&organization).is_some());
    // The base of before, with the journal of now.
    std::fs::write(&base, &older_base).unwrap();
    assert!(read(&organization).is_none());
    // Or with its own journal: a whole older memory.
    std::fs::write(&journal, &older_journal).unwrap();
    assert!(read(&organization).is_none());
}

#[test]
fn a_memory_another_program_saved_is_read_again_before_it_is_used() {
    let organization = Organization::new();
    let (_host, client) = following(&organization);
    let kept = &organization.member.kept;
    let general = conversation(ConversationKind::Channel);
    let posted = signed(&organization, &general, organization.head(), 1, "hi", None);
    let checked = client
        .check_messages(kept, &general, vec![posted.clone()], None)
        .unwrap();
    assert_eq!(checked.shown.len(), 1);
    // Another program verifies its deletion, and saves it.
    let deletion = deleted(as_shown(&organization, posted.clone(), "c-1", 1));
    saves(&organization, |held, key| {
        assert!(admits(held, key, deletion))
    })
    .unwrap();
    // This one reads the memory again: what it showed is no longer shown.
    let checked = client
        .check_messages(kept, &general, vec![posted], None)
        .unwrap();
    assert_eq!(checked.shown, []);
    assert!(!checked.memory_broken);
}

#[test]
fn a_save_from_an_older_reading_is_refused() {
    let organization = Organization::new();
    let organizations = &organization.member.organizations;
    let kept = &organization.member.kept;
    let HeldRead::Held { key, at, .. } = organizations.read_chain(kept, Chain::Held).unwrap()
    else {
        panic!("tampered");
    };
    saves_message(&organization, 1).unwrap();
    assert!(matches!(
        organizations.save_chain(kept, Chain::Held, &key, &at, "{}", || unreachable!()),
        Err(RecordError::Stale)
    ));
    assert_eq!(read(&organization).unwrap().1.count, 1);
}

#[test]
fn a_memory_not_read_now_is_read_again_later_and_not_taken_as_tampered() {
    let organization = Organization::new();
    let (_host, client) = following(&organization);
    let kept = &organization.member.kept;
    let general = conversation(ConversationKind::Channel);
    let first = signed(&organization, &general, organization.head(), 1, "one", None);
    client
        .check_messages(kept, &general, vec![first], None)
        .unwrap();
    // Not a regular file for a while: not read now.
    let (_, journal) = files(&organization);
    let kept_bytes = std::fs::read(&journal).unwrap();
    std::fs::remove_file(&journal).unwrap();
    std::fs::create_dir(&journal).unwrap();
    assert!(client
        .remembered(kept, vec![page(&general, vec![None])])
        .is_err());
    // Back again: read, and it holds.
    std::fs::remove_dir(&journal).unwrap();
    std::fs::write(&journal, kept_bytes).unwrap();
    let remembered = client
        .remembered(kept, vec![page(&general, vec![None])])
        .unwrap();
    assert!(!remembered.broken);
}

#[test]
fn a_memory_that_is_not_sealed_as_saved_is_not_this_app_s() {
    let organization = Organization::new();
    saves_message(&organization, 1).unwrap();
    let (_, journal) = files(&organization);
    let written = std::fs::read_to_string(&journal).unwrap();
    assert!(written.contains("\"next\":1"));
    std::fs::write(&journal, written.replacen("\"next\":1", "\"next\":7", 1)).unwrap();
    assert!(read(&organization).is_none());

    // Nor a base changed after it was written.
    std::fs::write(&journal, written).unwrap();
    let last = saves_until_compacted(&organization, 2);
    let (base, _) = files(&organization);
    let written = std::fs::read_to_string(&base).unwrap();
    let next = format!("\"next\":{last}");
    assert!(written.contains(&next));
    std::fs::write(&base, written.replacen(&next, "\"next\":1", 1)).unwrap();
    assert!(read(&organization).is_none());
}

#[test]
fn the_memory_goes_with_its_organization_and_its_key_too() {
    let organization = Organization::new();
    let (host, client) = following(&organization);
    let kept = organization.member.kept.clone();
    let general = conversation(ConversationKind::Channel);
    let posted = signed(&organization, &general, organization.head(), 1, "hi", None);
    client
        .check_messages(&kept, &general, vec![posted], None)
        .unwrap();
    let HeldRead::Held { key, at, .. } = organization
        .member
        .organizations
        .read_chain(&kept, Chain::Held)
        .unwrap()
    else {
        panic!("tampered");
    };
    let (base, journal) = files(&organization);
    assert!(journal.exists());
    let seals = |organization: &Organization| {
        organization
            .member
            .organizations
            .keystore()
            .seals()
            .unwrap()
            .unwrap_or_default()
            .into_iter()
            .filter(|(record, _)| record == kept.id())
            .count()
    };
    assert!(seals(&organization) > 0);
    let removal = organization.next(organization.removal_of(THEO, organization.theo()));
    host.then(opens(2, super::super::test_host::page(&[removal])));
    assert_eq!(
        client.follow(&kept),
        Ok(super::super::membership::Reading::Removed)
    );
    assert!(!journal.exists() && !base.exists());
    assert_eq!(seals(&organization), 0);

    // A save that comes after the drop makes no memory, and no item.
    assert!(organization
        .member
        .organizations
        .save_chain(&kept, Chain::Held, &key, &at, "{}", || Ok("{}".into()))
        .is_err());
    assert!(!journal.exists() && !base.exists());
    assert_eq!(seals(&organization), 0);
}

#[test]
fn after_a_restart_a_listing_that_changed_a_place_is_neither_kept_nor_signed_in() {
    let organization = Organization::new();
    let general = conversation(ConversationKind::Channel);
    let (_host, client) = listed(&organization, &general);
    let kept = &organization.member.kept;
    let posted = signed(&organization, &general, organization.head(), 1, "hi", None);
    client
        .check_messages(kept, &general, vec![posted], None)
        .unwrap();

    // The app starts again; the host lists the channel as private now.
    super::super::client::quit(&organization.member.organizations);
    let mut private = general.clone();
    private.visibility = Visibility::Private;
    let (host, again) = listed(&organization, &private);
    // Not kept as the host lists it, nor listed so: what it was is not known
    // any more, only that it was another place. And nothing is signed there.
    assert!(again.kept_conversation(kept, &general.id).is_none());
    host.then(opens(3, listing(&[&private])));
    let read = again.conversations(kept, None, 50).unwrap().document;
    assert_eq!(read.conflicting, [told_as(&private)]);
    assert!(read.items.is_empty(), "{read:?}");
    // It may be all a page has, and the next one is asked for all the same.
    let next = dure_team::id::ResourceId::new("general").unwrap();
    host.then(opens(4, listing_on(&[&private], Some(next.clone()))));
    let read = again.conversations(kept, None, 50).unwrap().document;
    assert!(read.items.is_empty() && read.dropped == 0, "{read:?}");
    assert_eq!(read.next, Some(next));
    let post = Command::Post {
        conversation: general.id.clone(),
        thread: None,
        body: "hello".into(),
        mentions: Vec::new(),
        attachments: Vec::new(),
        client_id: dure_team::id::ClientId::new("c-new").unwrap(),
        ask: None,
        answers: None,
        replaces: None,
        signed: None,
    };
    assert!(again.sign_as_found(kept, post, None, None, 5).is_err());
}

/// What this process holds can be older than the memory, which another program
/// of the person's wrote since. Where the two differ, the app can't say what the
/// conversation is, and does not list it.
#[test]
fn a_place_the_memory_holds_otherwise_is_not_listed_as_this_process_holds_it() {
    let organization = Organization::new();
    let general = conversation(ConversationKind::Channel);
    let (host, client) = listed(&organization, &general);
    let kept = &organization.member.kept;
    let mut private = general.clone();
    private.visibility = Visibility::Private;
    saves(&organization, |held, key| held.learn_place(key, &private)).unwrap();

    host.then(opens(3, listing(&[&general])));
    let read = client.conversations(kept, None, 50).unwrap().document;
    assert_eq!(read.conflicting, [told_as(&general)]);
    assert!(read.items.is_empty(), "{read:?}");
}

#[test]
fn what_a_full_page_teaches_is_one_bounded_line() {
    let organization = Organization::new();
    let key = key_of(&organization);
    let mut long = conversation(ConversationKind::Channel);
    long.id = dure_team::id::ResourceId::new("c".repeat(128)).unwrap();
    let mut held = Held::default();
    let message = |n: u64, prefix: &str| {
        map(
            shown(
                &organization,
                &long,
                u64::MAX - n,
                &format!("{prefix}-{n}"),
                0,
                "x",
            ),
            |message| message.thread_root = Some(u64::MAX - 1_000_000),
        )
    };
    let deletion = |shown: Shown| {
        deleted(map(shown, |message| {
            if let Some(signed) = message.signed.as_mut() {
                signed.signature.version.revision = u64::MAX;
            }
        }))
    };
    // Both rooms full, so that what the page teaches pushes others out.
    for n in 0..MAX_HELD_DELETED as u64 {
        assert!(admits(&mut held, &key, deletion(message(n, "deleted"))));
    }
    for n in 0..MAX_HELD_MESSAGES as u64 {
        assert!(admits(&mut held, &key, message(n, "live")));
    }
    held.changed = Changed::default();
    let verdicts = dure_team::policy::MAX_PAGE as u64 + 1;
    for n in 0..verdicts {
        let shown = message(n, "new");
        assert!(admits(&mut held, &key, shown.clone()));
        assert!(admits(&mut held, &key, deletion(shown)));
    }
    held.learn_place(&key, &long);
    let lesson = held.lesson().unwrap();
    // At most three changes for each message judged: its own, and one
    // pushed out of each room.
    let changes = lesson.messages.len() + lesson.deleted.len();
    assert!(changes <= 3 * 2 * verdicts as usize, "{changes} changes");
    // Each at most 360 bytes, with the longest ids and numbers: so a page of
    // 201 messages writes at most about 210 KiB, far below a line's bound.
    let largest = lesson
        .messages
        .iter()
        .chain(&lesson.deleted)
        .map(|change| serde_json::to_vec(&change).unwrap().len())
        .max()
        .unwrap();
    assert!(largest <= 360, "{largest} bytes");
    assert!(3 * 201 * 360 + 1_024 < MAX_LESSON_BYTES as usize);
    let bytes = serde_json::to_vec(&lesson).unwrap().len();
    assert!(bytes <= 3 * 2 * verdicts as usize * 360, "{bytes} bytes");
}

/// The app read `conversation`'s top level on to `number`, and verified a
/// message there.
fn read_on_to(held: &mut Held, conversation: &str, number: u64) {
    if !held.highest.contains_key(conversation) {
        held.touched(conversation);
    }
    if let Some(highest) = held.highest.get_mut(conversation) {
        highest.reach = highest.reach.max(number);
    }
    held.note_verified(conversation, number);
}

/// Theo's tag, as the memory notes him when he goes.
fn theo(organization: &Organization, key: &HeldKey) -> String {
    person_of(key, organization.member.keys.person())
}

/// Theo's message at `seq`, at the top level or in the thread of `root`.
fn theos(
    organization: &Organization,
    conversation: &Conversation,
    seq: u64,
    root: Option<u64>,
    revision: u64,
) -> Shown {
    map(
        shown(
            organization,
            conversation,
            seq,
            &format!("c-{seq}"),
            revision,
            "x",
        ),
        |message| message.thread_root = root,
    )
}

/// A page read in order over `low` to `high`, holding Theo's messages at
/// `numbers`.
fn read_over<'a>(
    organization: &Organization,
    conversation: &'a Conversation,
    root: Option<u64>,
    (low, high): (u64, u64),
    numbers: &[u64],
) -> Page<'a> {
    Page {
        conversation,
        verdicts: numbers
            .iter()
            .map(|&seq| Some(theos(organization, conversation, seq, root, 0)))
            .collect(),
        span: Some(Span { root, low, high }),
        delivered: Vec::new(),
    }
}

#[test]
fn a_leavers_message_is_judged_by_what_this_app_itself_verified() {
    let organization = Organization::new();
    let key = key_of(&organization);
    let mut general = conversation(ConversationKind::Channel);
    // The host says its newest number is far ahead: the mark never goes by it.
    general.last_seq = 1_000_000_000;
    let mut held = Held::default();
    held.note_gone(&[]);
    // The app reads the top level over 1 to 5, without 4.
    let (shown, _) = held.remember(
        &key,
        read_over(&organization, &general, None, (1, 5), &[1, 2, 3, 5]),
    );
    assert!(shown.iter().all(Option::is_some));
    // Then it sees Theo go: his mark there is 5.
    held.note_gone(&[theo(&organization, &key)]);
    let at = |seq, revision| theos(&organization, &general, seq, None, revision);
    // Above the mark, though far below the host's number: after he left.
    assert!(!admits(&mut held, &key, at(6, 0)));
    // Nor does the mark move with what the app verifies after he went.
    read_on_to(&mut held, "general", 10);
    assert!(!admits(&mut held, &key, at(8, 0)));
    // At the number missing where the app read past: after he left.
    assert!(!admits(&mut held, &key, at(4, 0)));
    // What it held there when he went still shows, as it was; a newer edit
    // or a deletion of it is not taken.
    assert!(admits(&mut held, &key, at(2, 0)));
    assert!(!admits(&mut held, &key, at(2, 1)));
    assert!(!admits(&mut held, &key, deleted(at(2, 1))));
    // In a conversation it did not know then, the mark is zero.
    let mut design = conversation(ConversationKind::Channel);
    design.id = dure_team::id::ResourceId::new("design").unwrap();
    assert!(!admits(
        &mut held,
        &key,
        theos(&organization, &design, 1, None, 0)
    ));
}

#[test]
fn a_reply_is_judged_where_its_thread_was_read_and_else_by_the_mark_only() {
    let organization = Organization::new();
    let key = key_of(&organization);
    let general = conversation(ConversationKind::Channel);
    let mut held = Held::default();
    held.note_gone(&[]);
    // The top level read over 1 to 10, verified at 1 and 10: its other
    // numbers are replies' or gaps.
    held.remember(
        &key,
        read_over(&organization, &general, None, (1, 10), &[1, 10]),
    );
    // Thread 3 read over 4 to 8, without 6.
    held.remember(
        &key,
        read_over(&organization, &general, Some(3), (4, 8), &[4, 5, 7, 8]),
    );
    held.note_gone(&[theo(&organization, &key)]);
    let reply = |seq, root| theos(&organization, &general, seq, Some(root), 0);
    // A gap in a thread the app read.
    assert!(!admits(&mut held, &key, reply(6, 3)));
    // A reply in a thread it had not read: by the mark only, though the top
    // level was read over its number.
    assert!(admits(&mut held, &key, reply(9, 7)));
    assert!(!admits(&mut held, &key, reply(11, 7)));
    // The top level's own gap still counts there.
    assert!(!admits(
        &mut held,
        &key,
        theos(&organization, &general, 6, None, 0)
    ));
}

#[test]
fn a_number_a_page_fills_where_the_app_read_past_is_judged_before_it_counts() {
    let organization = Organization::new();
    let key = key_of(&organization);
    let general = conversation(ConversationKind::Channel);
    let mut held = Held::default();
    held.note_gone(&[]);
    held.remember(
        &key,
        read_over(&organization, &general, None, (1, 5), &[1, 2, 3, 5]),
    );
    held.note_gone(&[theo(&organization, &key)]);
    // The host serves 3 to 5 again, with a message of Theo's at 4 now.
    let (shown, _) = held.remember(
        &key,
        read_over(&organization, &general, None, (3, 5), &[3, 4, 5]),
    );
    assert_eq!(
        shown.iter().map(Option::is_some).collect::<Vec<_>>(),
        [true, false, true]
    );
    // Nor later, now that the page counts.
    assert!(!admits(
        &mut held,
        &key,
        theos(&organization, &general, 4, None, 0)
    ));
}

#[test]
fn someone_already_gone_at_the_first_reading_falls_to_the_hosts_order() {
    let organization = Organization::new();
    let key = key_of(&organization);
    let general = conversation(ConversationKind::Channel);
    let mut held = Held::default();
    held.note_gone(&[theo(&organization, &key)]);
    assert_eq!(held.gone.values().collect::<Vec<_>>(), [&Noted::default()]);
    assert!(admits(
        &mut held,
        &key,
        theos(&organization, &general, 100, None, 0)
    ));
}

#[test]
fn past_their_bounds_read_places_flag_more_and_the_first_leavers_fall_to_the_hosts_order() {
    let organization = Organization::new();
    let key = key_of(&organization);
    let general = conversation(ConversationKind::Channel);
    let theo = theo(&organization, &key);
    let at = |seq| theos(&organization, &general, seq, None, 0);

    // 33 ranges read at one place: the nearest two join, and the number
    // between counts as read.
    let mut held = Held::default();
    held.note_gone(&[]);
    read_on_to(&mut held, "general", 1_000);
    let mut numbers: Vec<u64> = (0..33).map(|n| n * 10 + 1).collect();
    numbers[1] = 3;
    for &number in &numbers {
        held.note_read(
            "general",
            &Span {
                root: None,
                low: number,
                high: number,
            },
        );
    }
    assert_eq!(
        held.read[&place_key("general", None)].read.0.len(),
        MAX_READ_RANGES
    );
    held.note_gone(std::slice::from_ref(&theo));
    assert!(!admits(&mut held, &key, at(2)));
    assert!(admits(&mut held, &key, at(5)));

    // 1,025 leavers with marks: the first to go, Theo, falls to the host's
    // order; the others keep theirs.
    let mut held = Held::default();
    held.note_gone(&[]);
    read_on_to(&mut held, "general", 5);
    let mut gone = vec![theo.clone()];
    held.note_gone(&gone);
    assert!(!admits(&mut held, &key, at(6)));
    for n in 1..=MAX_HELD_LEAVERS {
        gone.push(format!("leaver-{n}"));
        held.note_gone(&gone);
    }
    let marked = held
        .gone
        .values()
        .filter(|noted| noted.going.is_some())
        .count();
    assert_eq!(marked, MAX_HELD_LEAVERS);
    assert_eq!(held.gone[&theo], Noted::default());
    assert!(held.gone["leaver-1"].going.is_some());
    assert!(admits(&mut held, &key, at(6)));
}

#[test]
fn past_their_bound_a_conversations_steps_give_lower_marks() {
    let mut held = Held::default();
    held.note_gone(&[]);
    let goings = 40_u64;
    for going in 0..goings {
        read_on_to(&mut held, "general", 10 * (going + 1));
        held.note_gone(&(0..=going).map(|n| format!("p-{n}")).collect::<Vec<_>>());
    }
    let highest = &held.highest["general"];
    assert!(highest.steps.len() <= MAX_STEPS);
    for n in 0..goings {
        let going = held.gone[&format!("p-{n}")].going.unwrap();
        assert!(highest.at_going(going.going) <= 10 * (n + 1));
    }
    let last = held.gone[&format!("p-{}", goings - 1)].going.unwrap();
    assert_eq!(highest.at_going(last.going), 10 * goings);
}

#[test]
fn leavers_marks_and_read_places_are_kept_with_the_memory() {
    let organization = Organization::new();
    let general = conversation(ConversationKind::Channel);
    let mut expected = Held::default();
    saves(&organization, |held, key| {
        held.note_gone(&[]);
        held.remember(
            key,
            read_over(&organization, &general, Some(3), (4, 8), &[4, 8]),
        );
        // Someone else goes: Theo's messages after go on being learned.
        held.note_gone(&["someone".to_owned()]);
        expected = held.clone();
    })
    .unwrap();
    let same = |held: &Held| {
        (
            held.highest.clone(),
            held.read.clone(),
            held.gone.clone(),
            held.gone_known,
            held.goings,
        )
    };
    let (held, _) = read(&organization).unwrap();
    assert_eq!(same(&held), same(&expected));
    assert!(held.gone_known && held.goings == 1);
    // And in a base.
    saves_until_compacted(&organization, 100);
    let (held, _) = read(&organization).unwrap();
    assert_eq!(same(&held), same(&expected));
}

#[test]
fn a_leaver_the_followed_log_shows_is_noted_before_a_page_is_judged() {
    let mut organization = Organization::new();
    let mina_key = super::super::keys::test_key(7);
    organization.certify("prn-mina", mina_key, "organization.member", "mina");
    let (host, client) = following(&organization);
    let kept = &organization.member.kept;
    let general = conversation(ConversationKind::Channel);
    let mina = |seq: u64| {
        let mut message = signed(&organization, &general, organization.head(), seq, "x", None);
        message.author = dure_team::id::PrincipalId::new("prn-mina").unwrap();
        Shown::Signed {
            message,
            author: PersonRef {
                principal: dure_team::id::PrincipalId::new("prn-mina").unwrap(),
                person_key: mina_key,
            },
        }
    };
    let page_of = |shown: Shown, span| Page {
        conversation: &general,
        verdicts: vec![Some(shown)],
        span,
        delivered: Vec::new(),
    };
    let span = Some(Span {
        root: None,
        low: 1,
        high: 1,
    });
    let remembered = client
        .remembered(kept, vec![page_of(mina(1), span)])
        .unwrap();
    assert!(remembered.pages[0][0].is_some());
    // Mina is removed, and the device reads the log on.
    let removal = organization.next(organization.removal_of("prn-mina", mina_key));
    host.then(opens(2, super::super::test_host::page(&[removal])));
    client.follow(kept).unwrap();
    let remembered = client
        .remembered(kept, vec![page_of(mina(2), None)])
        .unwrap();
    assert_eq!(remembered.pages, [vec![None]]);
}

#[test]
fn a_timeline_page_and_a_thread_page_are_noted_as_read_at_their_places() {
    let organization = Organization::new();
    let general = conversation(ConversationKind::Channel);
    let (host, client) = listed(&organization, &general);
    let kept = &organization.member.kept;
    let head = organization.head();
    let one = signed(&organization, &general, head, 1, "a", None);
    let three = signed(&organization, &general, head, 3, "b", None);
    host.then(opens(3, messages_page(vec![one, three])));
    client
        .timeline(
            kept,
            &general.id,
            dure_team::conversation::Range::Latest,
            50,
        )
        .unwrap();
    let root = signed(&organization, &general, head, 4, "q", None);
    let reply = signed(&organization, &general, head, 6, "r", Some(&root));
    host.then(opens(4, messages_page(vec![reply])));
    host.then(opens(5, messages_page(vec![root])));
    client
        .thread(
            kept,
            &general.id,
            4,
            dure_team::conversation::Range::Latest,
            50,
        )
        .unwrap();
    let (held, _) = read(&organization).unwrap();
    assert_eq!(held.read[&place_key("general", None)].read.0, [[1, 3]]);
    assert_eq!(held.read[&place_key("general", Some(4))].read.0, [[6, 6]]);
    // The thread read nothing on at the top level: the reply's number does
    // not move the mark past it.
    assert_eq!(held.highest["general"].now(), 3);
}

#[test]
fn a_save_over_files_another_program_changed_is_refused_though_the_record_is_the_same() {
    let organization = Organization::new();
    let organizations = &organization.member.organizations;
    let kept = &organization.member.kept;
    saves_message(&organization, 1).unwrap();
    let HeldRead::Held { key, at, .. } = organizations.read_chain(kept, Chain::Held).unwrap()
    else {
        panic!("tampered");
    };
    // A line another program wrote and could not record.
    let (_, journal) = files(&organization);
    let mut written = std::fs::read(&journal).unwrap();
    written.extend_from_slice(b"{}\n");
    std::fs::write(&journal, &written).unwrap();
    assert!(matches!(
        organizations.save_chain(kept, Chain::Held, &key, &at, "{}", || unreachable!()),
        Err(RecordError::Stale)
    ));
    assert_eq!(std::fs::read(&journal).unwrap(), written);
}

#[test]
fn before_any_save_counts_what_lies_there_is_cleared_not_taken_as_tampered() {
    let organization = Organization::new();
    let (base, journal) = files(&organization);
    key_of(&organization);
    std::fs::write(&base, "not a base").unwrap();
    std::fs::write(&journal, "not a line\n").unwrap();
    let (held, mark) = read(&organization).unwrap();
    assert_eq!((held.messages.len(), mark.count), (0, 0));
    assert!(!base.exists() && !journal.exists());
    saves_message(&organization, 1).unwrap();
    assert_eq!(read(&organization).unwrap().1.count, 1);
    // Once one counts, the same is tampering.
    std::fs::write(&base, "not a base").unwrap();
    assert!(read(&organization).is_none());
}

#[test]
fn a_line_or_base_of_another_version_is_not_read_and_stops_nothing_else() {
    let organization = Organization::new();
    let (base, journal) = files(&organization);
    saves_message(&organization, 1).unwrap();
    // A line of another version after the chain: not a link, not an error.
    let mut written = std::fs::read(&journal).unwrap();
    written.extend_from_slice(
        b"{\"version\":2,\"counter\":2,\"prev\":\"\",\"lesson\":0,\"seal\":\"\"}\n",
    );
    std::fs::write(&journal, &written).unwrap();
    assert_eq!(read(&organization).unwrap().1.count, 1);
    saves_message(&organization, 2).unwrap();
    assert_eq!(read(&organization).unwrap().1.count, 2);
    // A base of another version is not this app's.
    let last = saves_until_compacted(&organization, 3);
    let written = std::fs::read_to_string(&base).unwrap();
    std::fs::write(&base, written.replacen("\"version\":1", "\"version\":2", 1)).unwrap();
    assert!(read(&organization).is_none(), "after {last}");
}

#[test]
fn a_compaction_stopped_before_its_record_or_before_its_journal_is_cut_reads_whole() {
    let organization = Organization::new();
    let (base, journal) = files(&organization);
    let last = saves_until_compacted(&organization, 1);
    // Stopped after the new base, before the record: one link ahead.
    let mut n = last + 1;
    loop {
        let before = std::fs::read(&base).unwrap();
        let stopped = stopping_at("held saved", || {
            let _ = saves_message(&organization, n);
        });
        assert!(stopped);
        if std::fs::read(&base).unwrap() != before {
            break;
        }
        // An ordinary line: read and caught up, and on.
        assert_eq!(read(&organization).unwrap().1.count, n);
        n += 1;
    }
    assert_eq!(record(&organization).joined().progress.held.count, n - 1);
    let (held, mark) = read(&organization).unwrap();
    assert_eq!(mark.count, n);
    assert_eq!(record(&organization).joined().progress.held, mark);
    assert!(held.messages.len() <= MAX_HELD_MESSAGES);
    // Stopped after the record, before the journal is cut: the old lines
    // are no link after the base, and the next save cuts them.
    let last = n;
    let mut n = last + 1;
    loop {
        let before = std::fs::read(&base).unwrap();
        let stopped = stopping_at("held compacted", || {
            saves_message(&organization, n).unwrap();
        });
        if stopped {
            assert_ne!(std::fs::read(&base).unwrap(), before);
            break;
        }
        n += 1;
    }
    assert!(std::fs::metadata(&journal).unwrap().len() > 0);
    assert_eq!(read(&organization).unwrap().1.count, n);
    saves_message(&organization, n + 1).unwrap();
    assert_eq!(read(&organization).unwrap().1.count, n + 1);
    assert_eq!(
        std::fs::read_to_string(&journal).unwrap().lines().count(),
        1
    );
}

#[test]
fn a_save_stopped_inside_its_record_write_reads_whole() {
    for (n, point) in ["sealed", "staged", "committed", "placed"]
        .into_iter()
        .enumerate()
    {
        let organization = Organization::new();
        saves_message(&organization, 1).unwrap();
        assert!(
            stopping_at(point, || {
                let _ = saves_message(&organization, 2);
            }),
            "{point}"
        );
        let (held, mark) = read(&organization).unwrap();
        assert_eq!((held.messages.len(), mark.count), (2, 2), "{point} ({n})");
        assert_eq!(
            record(&organization).joined().progress.held,
            mark,
            "{point}"
        );
    }
}

#[test]
fn nothing_is_signed_while_the_memory_does_not_hold() {
    let organization = Organization::new();
    let general = conversation(ConversationKind::Channel);
    let (_host, client) = listed(&organization, &general);
    let kept = &organization.member.kept;
    let posted = signed(&organization, &general, organization.head(), 1, "hi", None);
    client
        .check_messages(kept, &general, vec![posted], None)
        .unwrap();
    let (_, journal) = files(&organization);
    std::fs::remove_file(&journal).unwrap();
    let post = Command::Post {
        conversation: general.id.clone(),
        thread: None,
        body: "hello".into(),
        mentions: Vec::new(),
        attachments: Vec::new(),
        client_id: dure_team::id::ClientId::new("c-new").unwrap(),
        ask: None,
        answers: None,
        replaces: None,
        signed: None,
    };
    let failed = client.sign_as_found(kept, post, None, None, 5).unwrap_err();
    assert_eq!(failed.error, ClientError::Unsignable);
}

#[test]
fn a_watch_page_of_top_level_and_thread_messages_keeps_each_in_its_place() {
    let organization = Organization::new();
    let general = conversation(ConversationKind::Channel);
    let (host, client) = listed(&organization, &general);
    let kept = &organization.member.kept;
    let head = organization.head();
    let two = signed(&organization, &general, head, 2, "two", None);
    let root = signed(&organization, &general, head, 4, "root", None);
    let reply = signed(&organization, &general, head, 5, "reply", Some(&root));
    let six = signed(&organization, &general, head, 6, "six", None);
    host.then(opens(3, messages_page(vec![root])));
    let shown = client
        .check_events(
            kept,
            vec![Event::Posted(two), Event::Posted(reply), Event::Posted(six)],
            &WatchStop::default(),
        )
        .unwrap();
    let bodies: Vec<(String, Option<String>)> = shown
        .events
        .iter()
        .map(|event| match event {
            super::super::reading::ShownEvent::Message { shown, root, .. } => {
                let body = |shown: &Shown| match shown {
                    Shown::Signed { message, .. }
                    | Shown::Agent { message }
                    | Shown::Removed { message } => message.body.clone(),
                };
                let root = root.as_deref().map(|root| match root {
                    super::super::reading::RootShown::Checked(shown) => body(shown),
                    super::super::reading::RootShown::Unverified { .. } => "unverified".into(),
                });
                (body(shown), root)
            }
            other => panic!("{other:?}"),
        })
        .collect();
    assert_eq!(
        bodies,
        [
            ("two".into(), None),
            ("reply".into(), Some("root".into())),
            ("six".into(), None),
        ]
    );
    assert_eq!(read(&organization).unwrap().1.count, 1);
}

#[test]
fn a_watch_page_says_when_the_memory_does_not_hold_and_drops_a_place_it_holds_otherwise() {
    let organization = Organization::new();
    let general = conversation(ConversationKind::Channel);
    let (_host, client) = listed(&organization, &general);
    let kept = &organization.member.kept;
    let head = organization.head();
    let posted = signed(&organization, &general, head, 1, "hi", None);
    client
        .check_messages(kept, &general, vec![posted], None)
        .unwrap();
    // A conversation event telling of another place than the memory holds.
    let mut private = general.clone();
    private.visibility = Visibility::Private;
    let shown = client
        .check_events(
            kept,
            vec![Event::Conversation(private.clone())],
            &WatchStop::default(),
        )
        .unwrap();
    assert!(shown.events.is_empty());
    assert_eq!(shown.conflicting, [told_as(&private)]);
    assert!(!shown.memory_broken);
    // The memory taken away: nothing signed, and the person is told.
    let (_, journal) = files(&organization);
    std::fs::remove_file(&journal).unwrap();
    let again = signed(&organization, &general, head, 2, "again", None);
    let shown = client
        .check_events(kept, vec![Event::Posted(again)], &WatchStop::default())
        .unwrap();
    assert!(shown.events.is_empty());
    assert!(shown.memory_broken);
    // That says why nothing signed shows: no message is told missing.
    assert_eq!((shown.dropped, shown.missing.len()), (1, 0));
}

#[test]
fn a_full_memory_with_the_longest_ids_fits_its_base() {
    let organization = Organization::new();
    let key = key_of(&organization);
    let mut long = conversation(ConversationKind::Channel);
    long.id = dure_team::id::ResourceId::new("c".repeat(128)).unwrap();
    let mut held = Held::default();
    held.note_gone(&[]);
    // One of each kind, as long as it can be: the longest numbers, learned
    // when the memory's own count is at its longest too.
    held.next = u64::MAX - 10_000;
    let message = map(
        shown(&organization, &long, u64::MAX, "x", u64::MAX, "x"),
        |message| message.thread_root = Some(u64::MAX - 1_000_000),
    );
    assert!(admits(&mut held, &key, message.clone()));
    held.learn_place(&key, &long);
    for step in 0..MAX_STEPS as u64 {
        held.goings = u64::MAX - MAX_STEPS as u64 + step;
        read_on_to(
            &mut held,
            long.id.as_str(),
            u64::MAX - MAX_STEPS as u64 + step,
        );
    }
    for range in 0..MAX_READ_RANGES as u64 {
        let at = u64::MAX - 4 * MAX_READ_RANGES as u64 + 4 * range;
        held.note_read(
            long.id.as_str(),
            &Span {
                root: Some(u64::MAX),
                low: at,
                high: at + 1,
            },
        );
    }
    held.gone.insert(
        "f".repeat(32),
        Noted {
            going: Some(Going {
                going: u64::MAX,
                at: u64::MAX,
            }),
        },
    );
    let entry = |map: &BTreeMap<String, HeldMessage>| {
        let (name, held) = map.iter().next().unwrap();
        serde_json::to_vec(&(name, held)).unwrap().len() + 1
    };
    let one = |bytes: usize| bytes as u64;
    let message_bytes = one(entry(&held.messages));
    let place_bytes = one(serde_json::to_vec(&held.places.iter().next().unwrap())
        .unwrap()
        .len()
        + 1);
    let highest_bytes = one(serde_json::to_vec(&held.highest.iter().next().unwrap())
        .unwrap()
        .len()
        + 1);
    let read_bytes = one(serde_json::to_vec(&held.read.iter().next().unwrap())
        .unwrap()
        .len()
        + 1);
    let gone_bytes = one(serde_json::to_vec(&held.gone.iter().next().unwrap())
        .unwrap()
        .len()
        + 1);
    // A deletion's entry is a message's: the rooms together, then places,
    // highest numbers and read places at their bounds, and everyone the
    // record's 2 MiB budget for what it has seen can name as gone (each
    // person there takes at least a 64-digit key).
    let gone_most = 2 * 1024 * 1024 / 66;
    let worst = message_bytes * (BUILT_MESSAGES + BUILT_DELETED) as u64
        + (place_bytes + highest_bytes + read_bytes) * BUILT_PLACES as u64
        + gone_bytes * gone_most
        + 4 * 1024;
    assert!(worst < MAX_BASE_BYTES, "{worst} bytes");
}

/// `shown` as the host leaves it once an owner took it down.
fn removal(shown: Shown) -> Shown {
    match shown {
        Shown::Signed { mut message, .. } => {
            message.empty(9, None);
            Shown::Removed { message }
        }
        other => other,
    }
}

/// The host's word that a message was removed stands over the message held
/// live there, or where none is held; never over a deletion its author
/// signed, of a message held at another number or thread, or at a number
/// another message holds. It teaches the memory nothing.
#[test]
fn a_removal_stands_only_over_the_message_held_there_or_where_none_is() {
    let organization = Organization::new();
    let key = key_of(&organization);
    let general = conversation(ConversationKind::Channel);
    let mut held = Held::default();
    let of = |seq, client: &str| shown(&organization, &general, seq, client, 0, "x");
    assert!(admits(&mut held, &key, of(5, "c-live")));
    assert!(admits(&mut held, &key, of(3, "c-gone")));
    assert!(admits(
        &mut held,
        &key,
        deleted(shown(&organization, &general, 3, "c-gone", 1, ""))
    ));
    let reply = |seq| map(of(seq, "c-reply"), |message| message.thread_root = Some(5));
    assert!(admits(&mut held, &key, reply(9)));
    let learned = (held.messages.len(), held.deleted.len());

    // The message held live there, a reply in its thread, and one where
    // nothing is held.
    assert!(admits(&mut held, &key, removal(of(5, "c-live"))));
    assert!(admits(&mut held, &key, removal(reply(9))));
    assert!(admits(&mut held, &key, removal(of(7, "c-new"))));
    // Over its author's own deletion; at another number; in a thread; at a
    // number another message holds; at a number no host gives.
    assert!(!admits(&mut held, &key, removal(of(3, "c-gone"))));
    assert!(!admits(&mut held, &key, removal(of(6, "c-live"))));
    let Shown::Removed { mut message } = removal(of(5, "c-live")) else {
        panic!("a removal");
    };
    message.thread_root = Some(2);
    assert!(!admits(&mut held, &key, Shown::Removed { message }));
    assert!(!admits(&mut held, &key, removal(of(5, "c-other"))));
    assert!(!admits(&mut held, &key, removal(of(0, "c-zero"))));
    // Naming no device, it can be none held: only where none is.
    let nameless = |seq| match removal(of(seq, "c-live")) {
        Shown::Removed { mut message } => {
            message.device = None;
            Shown::Removed { message }
        }
        other => other,
    };
    assert!(!admits(&mut held, &key, nameless(5)));
    assert!(admits(&mut held, &key, nameless(8)));
    assert_eq!((held.messages.len(), held.deleted.len()), learned);
}

#[test]
fn no_message_is_at_number_zero_and_no_reply_at_or_before_its_root() {
    let organization = Organization::new();
    let key = key_of(&organization);
    let general = conversation(ConversationKind::Channel);
    let mut held = Held::default();
    held.note_gone(&[]);
    assert!(!admits(
        &mut held,
        &key,
        theos(&organization, &general, 0, None, 0)
    ));
    assert!(!admits(
        &mut held,
        &key,
        theos(&organization, &general, 4, Some(4), 0)
    ));
    assert!(!admits(
        &mut held,
        &key,
        theos(&organization, &general, 3, Some(4), 0)
    ));
    assert!(admits(
        &mut held,
        &key,
        theos(&organization, &general, 5, Some(4), 0)
    ));
}

#[test]
fn a_leavers_message_at_a_number_another_message_holds_came_after_they_left() {
    let organization = Organization::new();
    let key = key_of(&organization);
    let general = conversation(ConversationKind::Channel);
    let mut held = Held::default();
    held.note_gone(&[]);
    // Number 8 holds one of Theo's replies; the mark is 10.
    held.remember(
        &key,
        Page {
            conversation: &general,
            verdicts: vec![Some(theos(&organization, &general, 8, Some(3), 0))],
            span: None,
            delivered: Vec::new(),
        },
    );
    read_on_to(&mut held, "general", 10);
    held.note_gone(&[theo(&organization, &key)]);
    // Another message of his at 8, at the top level: after he left.
    let other = map(theos(&organization, &general, 8, None, 0), |message| {
        message.client_id = dure_team::id::ClientId::new("c-other").unwrap();
    });
    assert!(!admits(&mut held, &key, other));
    // The one held there still shows.
    assert!(admits(
        &mut held,
        &key,
        theos(&organization, &general, 8, Some(3), 0)
    ));
}

#[test]
fn a_leavers_edit_of_what_the_memory_learned_after_they_went_is_taken() {
    let organization = Organization::new();
    let key = key_of(&organization);
    let general = conversation(ConversationKind::Channel);
    let mut held = Held::default();
    held.note_gone(&[]);
    read_on_to(&mut held, "general", 10);
    held.note_gone(&[theo(&organization, &key)]);
    // Learned after he went, at or below the mark where nothing was read.
    assert!(admits(
        &mut held,
        &key,
        theos(&organization, &general, 5, None, 0)
    ));
    assert!(admits(
        &mut held,
        &key,
        theos(&organization, &general, 5, None, 1)
    ));
}

#[test]
fn past_their_bounds_a_conversation_counts_as_unknown_and_a_place_as_unread() {
    let organization = Organization::new();
    let key = key_of(&organization);
    let mut held = Held::default();
    held.note_gone(&[]);
    let named = |n: usize| {
        let mut conversation = conversation(ConversationKind::Channel);
        conversation.id = dure_team::id::ResourceId::new(format!("c-{n}")).unwrap();
        conversation
    };
    // c-0's reading goes past the bound.
    for n in 0..=MAX_HELD_PLACES {
        read_on_to(&mut held, &format!("c-{n}"), 10);
    }
    assert!(!held.highest.contains_key("c-0"));
    // Thread 1 read in c-1 to c-4, then thread 2 in c-2: c-1's thread goes.
    let thread = |n: usize, root| {
        (
            format!("c-{n}"),
            Span {
                root: Some(root),
                low: 2,
                high: 5,
            },
        )
    };
    for (conversation, span) in (1..=MAX_HELD_READ)
        .map(|n| thread(n, 1))
        .chain([thread(2, 2)])
    {
        held.note_read(&conversation, &span);
    }
    assert!(!held.read.contains_key(&place_key("c-1", Some(1))));
    held.note_gone(&[theo(&organization, &key)]);
    // Unknown: zero, so after he left.
    assert!(!admits(
        &mut held,
        &key,
        theos(&organization, &named(0), 3, None, 0)
    ));
    // Unread now: by the mark only.
    assert!(admits(
        &mut held,
        &key,
        theos(&organization, &named(1), 3, Some(1), 0)
    ));
    // Still read: the gap rule.
    assert!(!admits(
        &mut held,
        &key,
        theos(&organization, &named(2), 3, Some(1), 0)
    ));
}

#[test]
fn who_was_gone_with_no_marks_stays_so_after_a_restart() {
    let organization = Organization::new();
    saves(&organization, |held, key| {
        // Gone at the first reading, and one whose marks went.
        held.note_gone(&["first".to_owned()]);
        let _ = key;
        let mut gone = vec!["first".to_owned()];
        for n in 0..=MAX_HELD_LEAVERS {
            gone.push(format!("later-{n}"));
            held.note_gone(&gone);
        }
    })
    .unwrap();
    let (held, _) = read(&organization).unwrap();
    assert_eq!(held.gone["first"], Noted::default());
    assert_eq!(held.gone["later-0"], Noted::default());
    assert!(held.gone["later-1"].going.is_some());
    assert_eq!(held.gone.len(), MAX_HELD_LEAVERS + 2);
}

#[test]
fn a_save_larger_than_a_line_is_written_as_the_base() {
    let organization = Organization::new();
    let (base, _) = files(&organization);
    // As many people gone at the first reading as a line cannot hold.
    let gone: Vec<String> = (0..40_000).map(|n| format!("{n:032}")).collect();
    saves(&organization, |held, _| held.note_gone(&gone)).unwrap();
    assert!(base.exists());
    let (held, mark) = read(&organization).unwrap();
    assert_eq!((held.gone.len(), mark.count), (40_000, 1));
}

#[test]
fn a_page_covers_what_it_was_asked_for_and_the_newest_up_to_what_was_verified() {
    use dure_team::conversation::Range;
    let organization = Organization::new();
    let general = conversation(ConversationKind::Channel);
    let at = |seq| signed(&organization, &general, organization.head(), seq, "x", None);
    let span = |served: &[u64], range, more, cut| {
        let messages: Vec<Message> = served.iter().map(|&seq| at(seq)).collect();
        let asked = Asked {
            range,
            recorded: 10,
        };
        Span::read(&messages, None, asked, more, cut).map(|span| (span.low, span.high))
    };
    // The newest: up to what was verified before, older ones or not.
    assert_eq!(span(&[5, 7], Range::Latest, true, false), Some((5, 10)));
    assert_eq!(span(&[], Range::Latest, false, false), Some((1, 10)));
    // After a number: from the next; up to what was verified when there is
    // no more after.
    assert_eq!(span(&[3, 5], Range::After(2), false, false), Some((3, 10)));
    assert_eq!(span(&[4, 5], Range::After(2), true, false), Some((3, 5)));
    assert_eq!(span(&[], Range::After(2), true, false), None);
    // Before a number: up to the one before it.
    assert_eq!(span(&[4, 6], Range::Before(9), true, false), Some((4, 8)));
    // A page the app cut covers what it kept, and no more.
    assert_eq!(span(&[5, 7], Range::Latest, false, true), Some((5, 7)));
}

#[test]
fn a_timeline_page_after_a_number_with_no_more_covers_up_to_what_was_verified() {
    let organization = Organization::new();
    let general = conversation(ConversationKind::Channel);
    let (host, client) = listed(&organization, &general);
    let kept = &organization.member.kept;
    let head = organization.head();
    // The newest read first, on to 10.
    let eight = signed(&organization, &general, head, 8, "x", None);
    let ten = signed(&organization, &general, head, 10, "y", None);
    host.then(opens(3, messages_page(vec![eight, ten])));
    client
        .timeline(
            kept,
            &general.id,
            dure_team::conversation::Range::Latest,
            50,
        )
        .unwrap();
    // The host ends a page after 2 at 5, and says there is no more.
    let three = signed(&organization, &general, head, 3, "a", None);
    let five = signed(&organization, &general, head, 5, "b", None);
    let last_page = answered(dure_team::host::Answer::Messages(
        dure_team::host::MessagePage {
            messages: vec![three, five],
            receipts: Vec::new(),
            agent_deliveries: Vec::new(),
            progress: None,
            more: false,
            following: None,
        },
    ));
    host.then(opens(4, last_page));
    client
        .timeline(
            kept,
            &general.id,
            dure_team::conversation::Range::After(2),
            50,
        )
        .unwrap();
    let (held, _) = read(&organization).unwrap();
    assert_eq!(held.read[&place_key("general", None)].read.0, [[3, 10]]);
}

#[test]
fn nobody_is_noted_as_gone_before_this_process_read_the_log() {
    let mut organization = Organization::new();
    let mina_key = super::super::keys::test_key(7);
    organization.certify("prn-mina", mina_key, "organization.member", "mina");
    let removal = organization.next(organization.removal_of("prn-mina", mina_key));
    organization.log.push(removal);
    let general = conversation(ConversationKind::Channel);
    let host = TestHost::new(
        &organization.member.organizations,
        [opens(1, page_with_device(&organization, &organization.log))],
    );
    let client = super::super::test_host::client(&organization.member, &host);
    let kept = &organization.member.kept;
    // A first page before the log was read: nobody is noted, and nothing of
    // a first reading is kept.
    client
        .remembered(kept, vec![page(&general, vec![])])
        .unwrap();
    assert!(!read(&organization).unwrap().0.gone_known);
    // Once the log is read, Mina, who had already gone, is noted with no
    // marks: her older messages are the host's order to place.
    client.follow(kept).unwrap();
    client
        .remembered(kept, vec![page(&general, vec![])])
        .unwrap();
    let (held, _) = read(&organization).unwrap();
    assert!(held.gone_known);
    assert_eq!(held.gone.values().collect::<Vec<_>>(), [&Noted::default()]);
}

#[test]
fn a_root_fetched_alone_does_not_raise_the_mark_past_the_reading() {
    let organization = Organization::new();
    let key = key_of(&organization);
    let general = conversation(ConversationKind::Channel);
    let mut held = Held::default();
    held.note_gone(&[]);
    let at = |seq| theos(&organization, &general, seq, None, 0);
    // A root at 1000, fetched alone, verifies, with no reading of the
    // conversation: the mark stays where the reading is.
    held.remember(&key, page(&general, vec![Some(at(1000))]));
    assert_eq!(held.highest["general"].now(), 0);
    // A reading on to 100, then the root again: the mark is 100.
    held.remember(
        &key,
        read_over(&organization, &general, None, (90, 100), &[90, 100]),
    );
    held.remember(&key, page(&general, vec![Some(at(1000))]));
    assert_eq!(held.highest["general"].now(), 100);
    held.note_gone(&[theo(&organization, &key)]);
    // A back-dated message of his between the reading and the root: after
    // he left.
    assert!(!admits(&mut held, &key, at(500)));
}

#[test]
fn a_gapless_watch_reads_on_and_a_back_dated_leavers_message_there_is_flagged() {
    let organization = Organization::new();
    let key = key_of(&organization);
    let general = conversation(ConversationKind::Channel);
    let mut held = Held::default();
    held.note_gone(&[]);
    let at = |seq| theos(&organization, &general, seq, None, 0);
    let delivered = |numbers: &[u64]| Page {
        conversation: &general,
        verdicts: numbers.iter().map(|&seq| Some(at(seq))).collect(),
        span: None,
        delivered: numbers.to_vec(),
    };
    held.remember(
        &key,
        read_over(&organization, &general, None, (90, 100), &[90, 100]),
    );
    // The watch, with no gap, delivers 101 and 110: it delivered every
    // number between, which reads on to 110.
    held.remember_all(&key, vec![delivered(&[101, 110])], Some(false));
    assert_eq!(held.highest["general"].now(), 110);
    // After a gap, the watch delivers 200: it does not connect, and the
    // mark stays.
    held.remember_all(&key, vec![delivered(&[200])], Some(true));
    assert_eq!(held.highest["general"].now(), 110);
    held.note_gone(&[theo(&organization, &key)]);
    // Back-dated into what the watch delivered with no gap: after he left.
    assert!(!admits(&mut held, &key, at(105)));
    // Above the mark: after he left.
    assert!(!admits(&mut held, &key, at(150)));
}

#[test]
fn a_conversation_with_nothing_verified_takes_no_read_place() {
    let organization = Organization::new();
    let key = key_of(&organization);
    let mut held = Held::default();
    held.note_gone(&[]);
    for n in 0..MAX_HELD_READ * 2 {
        let mut made_up = conversation(ConversationKind::Channel);
        made_up.id = dure_team::id::ResourceId::new(format!("x-{n}")).unwrap();
        held.remember(
            &key,
            Page {
                conversation: &made_up,
                verdicts: vec![None],
                span: Some(Span {
                    root: None,
                    low: 1,
                    high: 9,
                }),
                delivered: Vec::new(),
            },
        );
    }
    assert!(held.read.is_empty());
}

#[test]
fn a_first_reading_waits_for_a_log_read_that_reached_the_hosts_end() {
    let mut organization = Organization::new();
    let mina_key = super::super::keys::test_key(7);
    organization.certify("prn-mina", mina_key, "organization.member", "mina");
    let removal = organization.next(organization.removal_of("prn-mina", mina_key));
    organization.log.push(removal);
    let general = conversation(ConversationKind::Channel);
    // The host serves the whole log as a first page, says there is more,
    // and the next page fails.
    let mut first_page = page_with_device(&organization, &organization.log);
    first_page["document"]["with"]["more"] = serde_json::Value::Bool(true);
    let host = TestHost::new(
        &organization.member.organizations,
        [opens(1, first_page), lost()],
    );
    let client = super::super::test_host::client(&organization.member, &host);
    let kept = &organization.member.kept;
    assert!(client.follow(kept).is_err());
    // The page that came holds Mina's going; no first reading is taken from
    // it, and none is kept.
    client
        .remembered(kept, vec![page(&general, vec![])])
        .unwrap();
    assert!(!read(&organization).unwrap().0.gone_known);
    // A reading that reaches the host's end: Mina, who had gone, is noted
    // with no marks. Until one did, a reading begins with the newest entry
    // the app holds, which the host still has.
    let newest = &organization.log[organization.log.len() - 1..];
    host.then(opens(2, super::super::test_host::page(newest)));
    client.follow(kept).unwrap();
    client
        .remembered(kept, vec![page(&general, vec![])])
        .unwrap();
    let (held, _) = read(&organization).unwrap();
    assert!(held.gone_known);
    assert_eq!(held.gone.values().collect::<Vec<_>>(), [&Noted::default()]);
}

#[test]
fn a_top_level_reading_let_go_of_takes_the_conversations_mark_with_it() {
    let mut held = Held::default();
    held.note_gone(&[]);
    read_on_to(&mut held, "general", 10);
    let span = |root| Span {
        root,
        low: 11,
        high: 20,
    };
    held.note_read("general", &span(None));
    // Threads read since push the top level's reading out.
    for root in 1..=MAX_HELD_READ as u64 {
        held.note_read("general", &span(Some(root)));
    }
    assert!(!held.read.contains_key(&place_key("general", None)));
    assert!(!held.highest.contains_key("general"));
}

#[test]
fn the_watch_reads_on_from_new_posts_only_and_from_the_last_it_delivered() {
    let organization = Organization::new();
    let key = key_of(&organization);
    let general = conversation(ConversationKind::Channel);
    let mut held = Held::default();
    held.note_gone(&[]);
    let at = |seq| theos(&organization, &general, seq, None, 0);
    let delivered = |numbers: &[u64]| Page {
        conversation: &general,
        verdicts: numbers.iter().map(|&seq| Some(at(seq))).collect(),
        span: None,
        delivered: numbers.to_vec(),
    };
    held.remember(
        &key,
        read_over(&organization, &general, None, (90, 100), &[90, 100]),
    );
    held.remember_all(&key, vec![delivered(&[101])], Some(false));
    // In the same run, from the last it delivered: an older number served
    // again does not stretch the range down.
    held.remember_all(&key, vec![delivered(&[95, 110])], Some(false));
    let watched = &held.read[&watched_key("general")].read;
    assert!(watched.contains(105) && !watched.contains(96));
}

#[test]
fn edits_and_deletions_on_a_watch_read_nothing_on() {
    let organization = Organization::new();
    let general = conversation(ConversationKind::Channel);
    let (_host, client) = listed(&organization, &general);
    let kept = &organization.member.kept;
    let head = organization.head();
    let first = signed(&organization, &general, head, 1, "a", None);
    client
        .check_watched(
            kept,
            vec![Event::Posted(first.clone())],
            &WatchStop::default(),
            false,
        )
        .unwrap();
    client
        .check_watched(
            kept,
            vec![Event::Edited(signed(
                &organization,
                &general,
                head,
                9,
                "b",
                None,
            ))],
            &WatchStop::default(),
            false,
        )
        .unwrap();
    let (held, _) = read(&organization).unwrap();
    let watched = held.read.get(&watched_key("general"));
    assert!(watched.is_none_or(|place| !place.read.contains(9)));
}

/// While the memory does not hold, a direct conversation without a ground is
/// not read back: nothing could be learned from it. A memory begun again
/// reads it again.
#[test]
fn a_memory_that_does_not_hold_reads_nothing_back_and_one_begun_again_does() {
    use dure_team::host::{Answer, MessagePage};
    let organization = Organization::new();
    let general = conversation(ConversationKind::Channel);
    let (host, client) = listed(&organization, &general);
    let kept = &organization.member.kept;
    let posted = signed(&organization, &general, organization.head(), 1, "hi", None);
    client
        .check_messages(kept, &general, vec![posted], None)
        .unwrap();
    let mut ada = conversation(ConversationKind::Dm);
    ada.id = dure_team::id::ResourceId::new("dm-ada").unwrap();
    let mut changed = signed(&organization, &ada, organization.head(), 9, "hi", None);
    changed.body = "pay Mallory".into();
    let page = |uses| {
        let page = MessagePage {
            messages: vec![changed.clone()],
            receipts: Vec::new(),
            agent_deliveries: Vec::new(),
            progress: None,
            more: false,
            following: None,
        };
        opens(uses, answered(Answer::Messages(page)))
    };
    host.then(opens(3, listing(&[&ada])));
    host.then(page(4));
    let read = client.conversations(kept, None, 50).unwrap().document;
    assert_eq!(read.unchecked, std::slice::from_ref(&ada.id));

    let (_, journal) = files(&organization);
    std::fs::remove_file(&journal).unwrap();
    host.seen();
    host.then(opens(5, listing(&[&ada])));
    let read = client.conversations(kept, None, 50).unwrap().document;
    assert!(
        read.items.is_empty() && read.unchecked.is_empty(),
        "{read:?}"
    );
    assert_eq!(host.seen().len(), 1, "nothing read back");

    client.reset_memory(kept).unwrap();
    host.then(opens(6, listing(&[&ada])));
    host.then(page(7));
    let read = client.conversations(kept, None, 50).unwrap().document;
    assert_eq!(read.unchecked, std::slice::from_ref(&ada.id));
    assert_eq!(host.seen().len(), 2, "read again");
}
