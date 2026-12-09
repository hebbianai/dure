use dure_team::conversation::{ConversationKind, Visibility};
use dure_team::host::Command;
use dure_team::identity::PersonRef;

use super::super::messages::Shown;
use super::super::record::tests::stopping_at;
use super::super::record::HeldRead;
use super::super::test_host::*;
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
    let mut message = signed(
        organization,
        conversation,
        organization.head(),
        seq,
        body,
        None,
    );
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
fn admits(held: &mut Held, shown: Shown) -> bool {
    let mut learned = false;
    held.admit(shown, &mut learned).is_some()
}

#[test]
fn a_message_shows_only_where_and_as_the_app_verified_it_newest() {
    let organization = Organization::new();
    let general = conversation(ConversationKind::Channel);
    let mut design = conversation(ConversationKind::Channel);
    design.id = dure_team::id::ResourceId::new("design").unwrap();
    let mut held = Held::default();
    assert!(admits(
        &mut held,
        shown(&organization, &general, 4, "c-a", 0, "hi")
    ));
    // The same again, as it was.
    assert!(admits(
        &mut held,
        shown(&organization, &general, 4, "c-a", 0, "hi")
    ));
    // At another number, in another conversation, or under a thread: moved
    // or repeated.
    assert!(!admits(
        &mut held,
        shown(&organization, &general, 9, "c-a", 0, "hi")
    ));
    assert!(!admits(
        &mut held,
        shown(&organization, &design, 4, "c-a", 0, "hi")
    ));
    assert!(!admits(
        &mut held,
        map(
            shown(&organization, &general, 4, "c-a", 0, "hi"),
            |message| { message.thread_root = Some(2) }
        )
    ));
    // Another form at the same revision.
    assert!(!admits(
        &mut held,
        shown(&organization, &general, 4, "c-a", 0, "ho")
    ));
    // An edit, then the form before it.
    assert!(admits(
        &mut held,
        shown(&organization, &general, 4, "c-a", 1, "hey")
    ));
    assert!(!admits(
        &mut held,
        shown(&organization, &general, 4, "c-a", 0, "hi")
    ));
    // A deletion is final: only the deletion itself shows from then on.
    assert!(admits(
        &mut held,
        deleted(shown(&organization, &general, 4, "c-a", 2, ""))
    ));
    assert!(admits(
        &mut held,
        deleted(shown(&organization, &general, 4, "c-a", 2, ""))
    ));
    assert!(!admits(
        &mut held,
        shown(&organization, &general, 4, "c-a", 3, "back")
    ));
    assert!(!admits(
        &mut held,
        shown(&organization, &general, 4, "c-a", 1, "hey")
    ));
}

#[test]
fn a_deletion_stays_final_where_it_was_after_its_entry_went() {
    let organization = Organization::new();
    let general = conversation(ConversationKind::Channel);
    let mut held = Held::default();
    assert!(admits(
        &mut held,
        shown(&organization, &general, 1, "c-gone", 0, "x")
    ));
    assert!(admits(
        &mut held,
        deleted(shown(&organization, &general, 1, "c-gone", 1, ""))
    ));
    // Pressure: more messages than the memory keeps.
    for n in 0..MAX_HELD_MESSAGES + 3 {
        let client = format!("c-{n}");
        assert!(admits(
            &mut held,
            shown(&organization, &general, 10 + n as u64, &client, 0, "y")
        ));
    }
    assert_eq!(held.messages.len(), MAX_HELD_MESSAGES);
    assert_eq!(held.deleted.len(), 1, "kept as where it was");
    // Served again as it was before its deletion: not shown.
    assert!(!admits(
        &mut held,
        shown(&organization, &general, 1, "c-gone", 0, "x")
    ));
    // Its deletion still shows, where it was, and not elsewhere.
    assert!(admits(
        &mut held,
        deleted(shown(&organization, &general, 1, "c-gone", 1, ""))
    ));
    assert!(!admits(
        &mut held,
        deleted(shown(&organization, &general, 5, "c-gone", 1, ""))
    ));
}

#[test]
fn deleted_messages_go_only_once_nothing_else_is_left_to_let_go_of() {
    let organization = Organization::new();
    let general = conversation(ConversationKind::Channel);
    let mut held = Held::default();
    // Deleted ones fill their bound, then live ones arrive.
    for n in 0..MAX_HELD_DELETED + MAX_HELD_MESSAGES {
        let client = format!("d-{n}");
        let seq = n as u64 + 1;
        assert!(admits(
            &mut held,
            shown(&organization, &general, seq, &client, 0, "x")
        ));
        assert!(admits(
            &mut held,
            deleted(shown(&organization, &general, seq, &client, 1, ""))
        ));
    }
    let deleted_before: Vec<String> = held.deleted.keys().cloned().collect();
    for n in 0..MAX_HELD_MESSAGES * 2 {
        let client = format!("l-{n}");
        let seq = 1_000 + n as u64;
        assert!(admits(
            &mut held,
            shown(&organization, &general, seq, &client, 0, "y")
        ));
    }
    // The live ones went: no deleted one held before was let go of.
    for name in &deleted_before {
        assert!(held.deleted.contains_key(name), "{name} was let go of");
    }
    assert!(held.messages.len() <= MAX_HELD_MESSAGES);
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
            .remembered(kept, vec![(&made_up, vec![None])])
            .unwrap();
    }
    assert_eq!(
        organization.member.organizations.held(kept),
        Ok(HeldRead::Empty)
    );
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
    let mut unknown = conversation(ConversationKind::Channel);
    unknown.id = dure_team::id::ResourceId::new("odd").unwrap();
    unknown.visibility = Visibility::Unknown;
    let mut held = Held::default();
    assert!(!held.learn_place(&unknown));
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

fn held_file(organization: &Organization) -> std::path::PathBuf {
    organization
        .member
        .organizations
        .directory()
        .join(format!("{}.held", organization.member.kept.id()))
}

#[test]
fn what_a_page_teaches_is_kept_before_it_is_shown() {
    let organization = Organization::new();
    let (_host, client) = following(&organization);
    let kept = &organization.member.kept;
    let general = conversation(ConversationKind::Channel);
    let posted = signed(&organization, &general, organization.head(), 1, "hi", None);
    let checked = client
        .check_messages(kept, &general, vec![posted], None)
        .unwrap();
    assert_eq!(checked.shown.len(), 1);
    // By the time it is shown, the memory is saved, and the record counts it.
    assert!(matches!(
        organization.member.organizations.held(kept),
        Ok(HeldRead::Held {
            counter: 1,
            ahead: false,
            ..
        })
    ));
    assert_eq!(record(&organization).joined().progress.held, 1);

    // A save that fails shows nothing of the page.
    std::fs::remove_file(held_file(&organization)).unwrap();
    std::fs::create_dir(held_file(&organization)).unwrap();
    let another = signed(&organization, &general, organization.head(), 2, "ho", None);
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
fn an_older_memory_brought_back_is_not_this_app_s() {
    let organization = Organization::new();
    let (_host, client) = following(&organization);
    let kept = &organization.member.kept;
    let general = conversation(ConversationKind::Channel);
    let first = signed(&organization, &general, organization.head(), 1, "one", None);
    client
        .check_messages(kept, &general, vec![first.clone()], None)
        .unwrap();
    let older = std::fs::read(held_file(&organization)).unwrap();
    let second = signed(&organization, &general, organization.head(), 2, "two", None);
    client
        .check_messages(kept, &general, vec![second], None)
        .unwrap();

    // The memory as it was before the second page, brought back.
    std::fs::write(held_file(&organization), older).unwrap();
    assert_eq!(
        organization.member.organizations.held(kept),
        Ok(HeldRead::Tampered)
    );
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
    std::fs::remove_file(held_file(&organization)).unwrap();
    assert_eq!(
        organization.member.organizations.held(kept),
        Ok(HeldRead::Tampered)
    );
}

#[test]
fn a_save_cut_short_between_the_memory_and_the_record_is_finished() {
    let organization = Organization::new();
    let kept = &organization.member.kept;
    let organizations = &organization.member.organizations;
    let general = conversation(ConversationKind::Channel);
    // Stopped after the memory, before the record: twice over.
    for previous in [0, 1] {
        assert!(stopping_at("held saved", || {
            let _ = organizations.save_held(kept, previous, "{}".into());
        }));
        assert!(matches!(
            organizations.held(kept),
            Ok(HeldRead::Held { ahead: true, .. })
        ));
        // The app reads it, and catches the record up first.
        super::super::client::quit(organizations);
        let host = TestHost::new(organizations, []);
        let again = super::super::test_host::client(&organization.member, &host);
        again
            .remembered(kept, vec![(&general, vec![None])])
            .unwrap();
        assert_eq!(record(&organization).joined().progress.held, previous + 1);
    }
    // Two ahead is not this app's.
    organizations
        .update_progress(kept, |progress| progress.held = 0)
        .unwrap();
    assert_eq!(organizations.held(kept), Ok(HeldRead::Tampered));
}

#[test]
fn a_save_over_another_program_s_newer_memory_is_refused_and_read_again() {
    let organization = Organization::new();
    let (_host, client) = following(&organization);
    let kept = &organization.member.kept;
    let organizations = &organization.member.organizations;
    let general = conversation(ConversationKind::Channel);
    let first = signed(&organization, &general, organization.head(), 1, "one", None);
    client
        .check_messages(kept, &general, vec![first], None)
        .unwrap();
    // Another program saves after it: what this one holds is older.
    organizations.save_held(kept, 1, "{}".into()).unwrap();
    let second = signed(&organization, &general, organization.head(), 2, "two", None);
    let failed = client
        .check_messages(kept, &general, vec![second.clone()], None)
        .unwrap_err();
    assert_eq!(
        failed.error,
        ClientError::Record(super::super::record::RecordError::Stale)
    );
    assert_eq!(record(&organization).joined().progress.held, 2);
    // The next call reads what the other program saved, and goes on from it.
    let checked = client
        .check_messages(kept, &general, vec![second], None)
        .unwrap();
    assert_eq!(checked.shown.len(), 1);
    assert_eq!(record(&organization).joined().progress.held, 3);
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
    super::super::client::quit(&organization.member.organizations);
    let host = TestHost::new(&organization.member.organizations, []);
    let again = super::super::test_host::client(&organization.member, &host);
    // Not a regular file for a while: not read now.
    let path = held_file(&organization);
    let kept_bytes = std::fs::read(&path).unwrap();
    std::fs::remove_file(&path).unwrap();
    std::fs::create_dir(&path).unwrap();
    assert!(again
        .remembered(kept, vec![(&general, vec![None])])
        .is_err());
    // Back again: read, and it holds.
    std::fs::remove_dir(&path).unwrap();
    std::fs::write(&path, kept_bytes).unwrap();
    let remembered = again
        .remembered(kept, vec![(&general, vec![None])])
        .unwrap();
    assert!(!remembered.broken);
}

#[test]
fn a_memory_that_is_not_sealed_as_saved_is_not_this_app_s() {
    let organization = Organization::new();
    let kept = &organization.member.kept;
    let organizations = &organization.member.organizations;
    organizations.save_held(kept, 0, "{}".into()).unwrap();
    let path = held_file(&organization);
    let written = std::fs::read_to_string(&path).unwrap();
    std::fs::write(&path, written.replacen("{}", "{\"next\":7}", 1)).unwrap();
    assert_eq!(organizations.held(kept), Ok(HeldRead::Tampered));
}

#[test]
fn the_memory_goes_with_its_organization_and_its_seal_too() {
    let organization = Organization::new();
    let (host, client) = following(&organization);
    let kept = organization.member.kept.clone();
    let general = conversation(ConversationKind::Channel);
    let posted = signed(&organization, &general, organization.head(), 1, "hi", None);
    client
        .check_messages(&kept, &general, vec![posted], None)
        .unwrap();
    assert!(held_file(&organization).exists());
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
    host.then(opens(2, page(&[removal])));
    assert_eq!(
        client.follow(&kept),
        Ok(super::super::membership::Reading::Removed)
    );
    assert!(!held_file(&organization).exists());
    assert_eq!(seals(&organization), 0);

    // A save that comes after the drop makes no memory, and no item.
    assert!(organization
        .member
        .organizations
        .save_held(&kept, 1, "{}".into())
        .is_err());
    assert!(!held_file(&organization).exists());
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
