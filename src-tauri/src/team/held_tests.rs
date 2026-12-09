use std::path::PathBuf;

use dure_team::conversation::{ConversationKind, Visibility};
use dure_team::host::{Command, Event};
use dure_team::identity::PersonRef;

use super::super::messages::Shown;
use super::super::record::tests::stopping_at;
use super::super::record::{HeldMark, MAX_LESSON_BYTES};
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
        .held(&organization.member.kept)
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
        .held(&organization.member.kept)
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
    } = organizations.held(kept)?
    else {
        panic!("tampered");
    };
    let mut held = Held::read(base.as_deref(), &lessons).unwrap();
    change(&mut held, &key);
    let lesson = serde_json::to_string(&held.lesson().expect("something learned")).unwrap();
    organizations.save_held(kept, &key, &at, &lesson, || {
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
    // and nothing saved.
    for n in 0..MAX_HELD_PLACES * 2 {
        let mut made_up = conversation(ConversationKind::Channel);
        made_up.id = dure_team::id::ResourceId::new(format!("x-{n}")).unwrap();
        client
            .remembered(kept, vec![page(&made_up, vec![None])])
            .unwrap();
    }
    assert_eq!(record(&organization).joined().progress.held.count, 0);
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
        .check_with_root(kept, &general, vec![reply], &root)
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
    let (_host, client) = following(&organization);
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
    let HeldRead::Held { key, at, .. } = organizations.held(kept).unwrap() else {
        panic!("tampered");
    };
    saves_message(&organization, 1).unwrap();
    assert!(matches!(
        organizations.save_held(kept, &key, &at, "{}", || unreachable!()),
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
    let HeldRead::Held { key, at, .. } = organization.member.organizations.held(&kept).unwrap()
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
        .save_held(&kept, &key, &at, "{}", || Ok("{}".into()))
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
    let (_host, again) = listed(&organization, &private);
    // Not kept as the host lists it, and nothing is signed there.
    assert!(again.kept_conversation(kept, &general.id).is_none());
    let post = Command::Post {
        conversation: general.id.clone(),
        thread: None,
        body: "hello".into(),
        mentions: Vec::new(),
        attachments: Vec::new(),
        client_id: dure_team::id::ClientId::new("c-new").unwrap(),
        signed: None,
    };
    assert!(again.sign_as_found(kept, post, None, None, 5).is_err());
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
            |message| message.thread_root = Some(u64::MAX),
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

#[test]
fn a_save_over_files_another_program_changed_is_refused_though_the_record_is_the_same() {
    let organization = Organization::new();
    let organizations = &organization.member.organizations;
    let kept = &organization.member.kept;
    saves_message(&organization, 1).unwrap();
    let HeldRead::Held { key, at, .. } = organizations.held(kept).unwrap() else {
        panic!("tampered");
    };
    // A line another program wrote and could not record.
    let (_, journal) = files(&organization);
    let mut written = std::fs::read(&journal).unwrap();
    written.extend_from_slice(b"{}\n");
    std::fs::write(&journal, &written).unwrap();
    assert!(matches!(
        organizations.save_held(kept, &key, &at, "{}", || unreachable!()),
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
                    Shown::Signed { message, .. } | Shown::Agent { message } => {
                        message.body.clone()
                    }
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
            vec![Event::Conversation(private)],
            &WatchStop::default(),
        )
        .unwrap();
    assert!(shown.events.is_empty());
    assert!(shown.place_conflict && !shown.memory_broken);
    // The memory taken away: nothing signed, and the person is told.
    let (_, journal) = files(&organization);
    std::fs::remove_file(&journal).unwrap();
    let again = signed(&organization, &general, head, 2, "again", None);
    let shown = client
        .check_events(kept, vec![Event::Posted(again)], &WatchStop::default())
        .unwrap();
    assert!(shown.events.is_empty());
    assert!(shown.memory_broken);
}
