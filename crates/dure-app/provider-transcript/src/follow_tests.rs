use super::*;
use notify::{
    EventKind,
    event::{Flag, ModifyKind, RemoveKind},
};
use std::{
    io::Write,
    time::{Duration, Instant},
};

fn conversation(id: &str) -> FollowedConversation {
    FollowedConversation {
        provider: "claude".into(),
        conversation_id: id.into(),
    }
}

fn page(window: &str) -> FollowPage {
    FollowPage {
        window: window.into(),
        generation: 0,
    }
}

/// A transcript in its own canonical directory.
fn transcript(name: &str) -> (tempfile::TempDir, PathBuf) {
    let directory = tempfile::tempdir().unwrap();
    let path = std::fs::canonicalize(directory.path()).unwrap().join(name);
    std::fs::write(&path, "{}\n").unwrap();
    (directory, path)
}

fn subscriber() -> (Sender<FollowMessage>, Receiver<FollowMessage>) {
    mpsc::channel()
}

/// The messages that arrive within `wait`.
fn received(receiver: &Receiver<FollowMessage>, wait: Duration) -> Vec<FollowMessage> {
    let deadline = Instant::now() + wait;
    let mut messages = Vec::new();
    while let Some(left) = deadline.checked_duration_since(Instant::now()) {
        match receiver.recv_timeout(left) {
            Ok(message) => messages.push(message),
            Err(_) => break,
        }
    }
    messages
}

fn event(kind: EventKind, path: &Path) -> notify::Result<notify::Event> {
    Ok(notify::Event::new(kind).add_path(path.to_path_buf()))
}

fn written(path: &Path) -> notify::Result<notify::Event> {
    event(EventKind::Modify(ModifyKind::Any), path)
}

/// A registry driven directly, without its thread, for its bookkeeping.
fn registry_under_test() -> Registry {
    let (events, _ignored) = mpsc::channel();
    Registry::new(events, false)
}

#[test]
fn views_of_one_file_share_its_watch_and_each_ends_only_its_own() {
    let (_directory, path) = transcript("shared.jsonl");
    let mut registry = registry_under_test();
    let (pane, pane_messages) = subscriber();
    let (work, work_messages) = subscriber();
    let first = registry
        .follow(
            path.clone(),
            conversation("c"),
            page("main"),
            Box::new(pane),
        )
        .unwrap();
    let second = registry
        .follow(
            path.clone(),
            conversation("c"),
            page("main"),
            Box::new(work),
        )
        .unwrap();
    assert_eq!(registry.followed.len(), 1, "one watch for one file");

    registry.report(written(&path));
    assert_eq!(pane_messages.try_recv(), Ok(FollowMessage::Changed));
    assert_eq!(work_messages.try_recv(), Ok(FollowMessage::Changed));

    // Another window cannot end this one's follow.
    registry.unfollow("other", first);
    registry.unfollow("main", first);
    registry.report(written(&path));
    assert!(pane_messages.try_recv().is_err());
    assert_eq!(work_messages.try_recv(), Ok(FollowMessage::Changed));

    assert_eq!(
        registry.path_of(&conversation("c")).as_deref(),
        Some(path.as_path())
    );
    registry.unfollow("main", second);
    assert!(
        registry.followed.is_empty(),
        "the last view stops the watch"
    );
    assert!(
        registry.watcher.is_none(),
        "nothing followed keeps no watcher"
    );
    assert_eq!(
        registry.path_of(&conversation("c")),
        None,
        "an ended follow names no file"
    );
}

#[test]
fn a_page_that_reloads_or_closes_ends_its_follows_and_a_late_ask_is_refused() {
    let (_directory, path) = transcript("windows.jsonl");
    let mut registry = registry_under_test();
    let (main, main_messages) = subscriber();
    let (large, large_messages) = subscriber();
    registry
        .follow(
            path.clone(),
            conversation("c"),
            page("main"),
            Box::new(main),
        )
        .unwrap();
    registry
        .follow(
            path.clone(),
            conversation("c"),
            page("large"),
            Box::new(large),
        )
        .unwrap();

    registry.end_page("large", true);
    registry.report(written(&path));
    assert_eq!(main_messages.try_recv(), Ok(FollowMessage::Changed));
    assert!(large_messages.try_recv().is_err());

    // A follow asked for by the page before the reload arrives late.
    let (late, _) = subscriber();
    let refused = registry
        .follow(
            path.clone(),
            conversation("c"),
            page("large"),
            Box::new(late),
        )
        .unwrap_err();
    assert_eq!(refused.code, "transcript_follow_stale_page");
    let (fresh, _) = subscriber();
    let reloaded = FollowPage {
        window: "large".into(),
        generation: registry.page("large"),
    };
    assert!(
        registry
            .follow(path.clone(), conversation("c"), reloaded, Box::new(fresh))
            .is_ok()
    );

    registry.end_page("main", false);
    assert_eq!(registry.page("main"), 0);
}

#[test]
fn a_full_registry_refuses_a_new_follow_and_keeps_every_live_one() {
    let (_directory, path) = transcript("capacity.jsonl");
    let mut registry = registry_under_test();
    let mut receivers = Vec::new();
    for _ in 0..MAX_FOLLOWS {
        let (sink, messages) = subscriber();
        registry
            .follow(
                path.clone(),
                conversation("c"),
                page("main"),
                Box::new(sink),
            )
            .unwrap();
        receivers.push(messages);
    }
    let (sink, _) = subscriber();
    let refused = registry
        .follow(
            path.clone(),
            conversation("c"),
            page("main"),
            Box::new(sink),
        )
        .unwrap_err();
    assert_eq!(refused.code, "transcript_follow_capacity");
    registry.report(written(&path));
    assert!(
        receivers
            .iter()
            .all(|messages| messages.try_recv() == Ok(FollowMessage::Changed))
    );
}

#[test]
fn another_file_at_the_name_is_replaced_and_no_file_ends_the_follow() {
    let (_directory, path) = transcript("identity.jsonl");
    let mut registry = registry_under_test();
    let (sink, messages) = subscriber();
    registry
        .follow(
            path.clone(),
            conversation("c"),
            page("main"),
            Box::new(sink),
        )
        .unwrap();

    // Whatever the platform reported, another file at the name is a
    // replacement.
    let replacement = path.with_file_name("replacement.jsonl");
    std::fs::write(&replacement, "{}\n{}\n").unwrap();
    std::fs::rename(&replacement, &path).unwrap();
    registry.report(written(&path));
    assert_eq!(messages.try_recv(), Ok(FollowMessage::Replaced));
    registry.report(written(&path));
    assert_eq!(messages.try_recv(), Ok(FollowMessage::Changed));

    std::fs::remove_file(&path).unwrap();
    registry.report(event(EventKind::Remove(RemoveKind::File), &path));
    assert_eq!(messages.try_recv(), Ok(FollowMessage::Ended));
    assert!(registry.followed.is_empty() && registry.watcher.is_none());
}

#[test]
fn reports_the_os_may_have_dropped_send_every_follow_a_whole_read() {
    let (_first_directory, first) = transcript("first.jsonl");
    let (_second_directory, second) = transcript("second.jsonl");
    let mut registry = registry_under_test();
    let (first_sink, first_messages) = subscriber();
    let (second_sink, second_messages) = subscriber();
    registry
        .follow(
            first.clone(),
            conversation("a"),
            page("main"),
            Box::new(first_sink),
        )
        .unwrap();
    registry
        .follow(
            second,
            conversation("b"),
            page("main"),
            Box::new(second_sink),
        )
        .unwrap();

    registry.report(Ok(
        notify::Event::new(EventKind::Other).set_flag(Flag::Rescan)
    ));
    assert_eq!(first_messages.try_recv(), Ok(FollowMessage::Replaced));
    assert_eq!(second_messages.try_recv(), Ok(FollowMessage::Replaced));
    registry.report(Err(notify::Error::generic("queue overflow")));
    assert_eq!(first_messages.try_recv(), Ok(FollowMessage::Replaced));
    assert_eq!(second_messages.try_recv(), Ok(FollowMessage::Replaced));
}

#[test]
fn a_view_nobody_receives_ends_its_follow() {
    let (_directory, path) = transcript("gone.jsonl");
    let mut registry = registry_under_test();
    let (closed, closed_messages) = subscriber();
    drop(closed_messages);
    registry
        .follow(
            path.clone(),
            conversation("c"),
            page("main"),
            Box::new(closed),
        )
        .unwrap();
    registry.report(written(&path));
    assert!(registry.followed.is_empty());
}

fn follow_from(path: &Path, id: &str, window: &str, sink: Sender<FollowMessage>) -> u64 {
    let generation = page_generation(window).unwrap();
    follow(
        path.to_path_buf(),
        conversation(id),
        FollowPage {
            window: window.into(),
            generation,
        },
        sink,
    )
    .unwrap()
}

#[test]
fn every_view_sees_a_silent_append_and_an_equal_length_replacement() {
    let (_directory, path) = transcript("quiet.jsonl");
    let mut registry = registry_under_test();
    registry.check_writes = true;
    assert_eq!(registry.check_due(Instant::now()), None);
    let (desktop, pane) = subscriber();
    let (phone, watch) = subscriber();
    for (window, sink) in [("desktop", desktop), (PHONE_PAGE, phone)] {
        registry
            .follow(
                path.clone(),
                conversation("shared"),
                page(window),
                Box::new(sink),
            )
            .unwrap();
    }
    let due = registry.check_due(Instant::now()).unwrap();
    let mut file = std::fs::OpenOptions::new()
        .append(true)
        .open(&path)
        .unwrap();
    writeln!(file, "{{}}").unwrap();
    assert_eq!(
        registry.check_due(due - Duration::from_millis(1)),
        Some(due)
    );
    assert!(pane.try_recv().is_err());
    assert!(watch.try_recv().is_err());
    let next = registry.check_due(due).unwrap();
    for messages in [&pane, &watch] {
        assert_eq!(messages.try_recv(), Ok(FollowMessage::Changed));
        assert!(messages.try_recv().is_err());
    }
    drop(file);
    let replacement = path.with_file_name("new.jsonl");
    std::fs::write(&replacement, "{}\n{}\n").unwrap();
    std::fs::rename(&replacement, &path).unwrap();
    let next = registry.check_due(next).unwrap();
    for messages in [&pane, &watch] {
        assert_eq!(messages.try_recv(), Ok(FollowMessage::Replaced));
    }
    std::fs::remove_file(&path).unwrap();
    assert_eq!(registry.check_due(next), None);
    for messages in [&pane, &watch] {
        assert_eq!(messages.try_recv(), Ok(FollowMessage::Ended));
    }
    assert!(registry.watcher.is_none());
}

#[test]
fn a_phone_sees_an_append_before_the_folder_reports_it() {
    let (_directory, path) = transcript("open.jsonl");
    let (sender, messages) = subscriber();
    let mut registry = registry_under_test();
    registry.check_writes = true;
    let id = registry
        .follow(
            path.clone(),
            conversation("phone"),
            page(PHONE_PAGE),
            Box::new(sender),
        )
        .unwrap();
    let mut file = std::fs::OpenOptions::new()
        .append(true)
        .open(&path)
        .unwrap();
    let next = |registry: &mut Registry| {
        registry.check_due(Instant::now() + CHECK_INTERVAL);
        messages.recv_timeout(Duration::from_millis(10))
    };
    assert_eq!(next(&mut registry), Err(RecvTimeoutError::Timeout));
    writeln!(file, "{{}}").unwrap();
    assert_eq!(next(&mut registry), Ok(FollowMessage::Changed));
    assert_eq!(next(&mut registry), Err(RecvTimeoutError::Timeout));
    writeln!(file, "{{}}").unwrap();
    registry.report(written(&path));
    // Told at once, not at the next check, and not again by it.
    assert_eq!(messages.try_recv(), Ok(FollowMessage::Changed));
    assert_eq!(next(&mut registry), Err(RecvTimeoutError::Timeout));
    registry.unfollow(PHONE_PAGE, id);
    assert_eq!(next(&mut registry), Err(RecvTimeoutError::Disconnected));
}

/// A virus scanner may hold the file for a moment, right after a write too.
#[cfg(windows)]
#[test]
fn a_file_that_cannot_be_opened_for_a_moment_is_still_followed() {
    use std::os::windows::fs::OpenOptionsExt as _;
    let (_directory, path) = transcript("held.jsonl");
    let (sender, messages) = subscriber();
    let mut registry = registry_under_test();
    registry.check_writes = true;
    registry
        .follow(
            path.clone(),
            conversation("held"),
            page(PHONE_PAGE),
            Box::new(sender),
        )
        .unwrap();
    let mut held = std::fs::OpenOptions::new()
        .append(true)
        .share_mode(0)
        .open(&path)
        .unwrap();
    writeln!(held, "{{}}").unwrap();
    let start = Instant::now();
    registry.report(written(&path));
    let next = registry.check_due(start + CHECK_INTERVAL * 2).unwrap();
    assert!(
        next >= start + CHECK_INTERVAL,
        "it waits for the next check"
    );
    assert!(messages.try_recv().is_err());
    drop(held);
    registry.check_due(next);
    assert_eq!(messages.try_recv(), Ok(FollowMessage::Changed));
    std::fs::remove_file(&path).unwrap();
    registry.report(written(&path));
    assert_eq!(messages.try_recv(), Ok(FollowMessage::Ended));
}

/// Codex appends through a handle it keeps open and flushes; each write is
/// reported before the handle closes, and a neighbour's never is.
#[test]
fn an_append_through_an_open_handle_is_reported_and_its_neighbours_are_not() {
    let (_directory, path) = transcript("open-handle.jsonl");
    let (sink, messages) = subscriber();
    let id = follow_from(&path, "open-handle", "test-open", sink);
    assert_eq!(
        followed_path(conversation("open-handle")).as_deref(),
        Some(path.as_path())
    );
    received(&messages, Duration::from_millis(500));

    std::fs::write(path.with_file_name("neighbour.jsonl"), "{}\n").unwrap();
    assert!(
        received(&messages, Duration::from_millis(700)).is_empty(),
        "a neighbour's change is not the transcript's"
    );

    let mut file = std::fs::OpenOptions::new()
        .append(true)
        .open(&path)
        .unwrap();
    writeln!(file, "{{}}").unwrap();
    file.flush().unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    let reported = loop {
        match messages.recv_timeout(Duration::from_millis(100)) {
            Ok(message) => break Some(message),
            Err(_) if Instant::now() < deadline => continue,
            Err(_) => break None,
        }
    };
    assert_eq!(reported, Some(FollowMessage::Changed));

    unfollow("test-open", id);
    received(&messages, Duration::from_millis(500));
    writeln!(file, "{{}}").unwrap();
    file.flush().unwrap();
    assert!(
        received(&messages, Duration::from_millis(700)).is_empty(),
        "an ended follow reports nothing"
    );
}

/// A transcript replaced by renaming a new file over it is reported once as
/// `replaced`, and the new file's writes are followed.
#[test]
fn a_transcript_renamed_over_is_followed_in_its_new_file() {
    let (_directory, path) = transcript("replaced.jsonl");
    let (sink, messages) = subscriber();
    let id = follow_from(&path, "replaced", "test-replaced", sink);
    received(&messages, Duration::from_millis(500));

    let replacement = path.with_file_name("replacement.jsonl");
    std::fs::write(&replacement, "{}\n{}\n").unwrap();
    std::fs::rename(&replacement, &path).unwrap();
    let after_rename = received(&messages, Duration::from_secs(2));
    assert!(
        after_rename.contains(&FollowMessage::Replaced),
        "{after_rename:?}"
    );

    let mut file = std::fs::OpenOptions::new()
        .append(true)
        .open(&path)
        .unwrap();
    writeln!(file, "{{}}").unwrap();
    file.flush().unwrap();
    assert!(received(&messages, Duration::from_secs(3)).contains(&FollowMessage::Changed));
    unfollow("test-replaced", id);
}

/// A phone follows through the same registry, from the hub or a server's
/// gateway: it is told of each append, and dropping its follow ends it.
#[test]
fn a_phone_follow_is_told_of_appends_and_ends_when_dropped() {
    let (_directory, path) = transcript("phone.jsonl");
    let follow = follow_for_phone(path.clone(), conversation("phone")).unwrap();
    assert_eq!(
        followed_path(conversation("phone")).as_deref(),
        Some(path.as_path()),
        "an appended read finds the file the phone follows"
    );
    let mut file = std::fs::OpenOptions::new()
        .append(true)
        .open(&path)
        .unwrap();
    writeln!(file, "{{}}").unwrap();
    file.flush().unwrap();
    assert_eq!(
        follow.recv_timeout(Duration::from_secs(5)),
        Ok(FollowMessage::Changed)
    );

    drop(follow);
    assert_eq!(followed_path(conversation("phone")), None);
}

/// A phone's watch sleeps on its follow. Whoever stops the hub ends the follow
/// from another thread, and the watch doesn't sleep on.
#[cfg(feature = "hub")]
#[test]
fn a_phone_follow_ends_for_the_watch_that_waits_on_it() {
    use dure_hub_protocol::watch::{Change, Changes as _};
    let (_directory, path) = transcript("stopped.jsonl");
    let follow = follow_for_phone(path, conversation("stopped")).unwrap();
    let end = follow.ender();
    let waits = std::thread::spawn(move || follow.next(Duration::from_secs(60)));
    end();
    assert_eq!(waits.join().unwrap(), Change::Ended);
    end();
}

#[test]
fn a_hundred_backend_follows_leave_room_for_an_open_view() {
    let (_directory, path) = transcript("children.jsonl");
    let mut registry = registry_under_test();
    for _ in 0..100 {
        registry
            .follow(
                path.clone(),
                conversation("c"),
                page("#compaction"),
                Box::new(subscriber().0),
            )
            .unwrap();
    }
    registry
        .follow(
            path,
            conversation("c"),
            page("work"),
            Box::new(subscriber().0),
        )
        .unwrap();
}
