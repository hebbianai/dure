use super::*;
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

/// The messages that arrive within `wait`, after the watch's own setup
/// settles.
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

fn event(kind: EventKind, path: &Path) -> notify::Event {
    notify::Event::new(kind).add_path(path.to_path_buf())
}

/// A registry driven directly, without its thread, for its bookkeeping.
fn registry_under_test() -> Registry {
    let (events, _ignored) = mpsc::channel();
    Registry::new(events)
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
            "main".into(),
            Box::new(pane),
        )
        .unwrap();
    let second = registry
        .follow(
            path.clone(),
            conversation("c"),
            "main".into(),
            Box::new(work),
        )
        .unwrap();
    assert_eq!(registry.followed.len(), 1, "one watch for one file");

    registry.report(&event(EventKind::Modify(ModifyKind::Any), &path));
    assert_eq!(pane_messages.try_recv(), Ok(FollowMessage::Changed));
    assert_eq!(work_messages.try_recv(), Ok(FollowMessage::Changed));

    // Another window cannot end this one's follow.
    registry.unfollow("other", first);
    registry.unfollow("main", first);
    registry.report(&event(EventKind::Modify(ModifyKind::Any), &path));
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
    assert_eq!(
        registry.path_of(&conversation("c")),
        None,
        "an ended follow names no file"
    );
}

#[test]
fn a_window_that_closes_ends_only_its_own_follows() {
    let (_directory, path) = transcript("windows.jsonl");
    let mut registry = registry_under_test();
    let (main, main_messages) = subscriber();
    let (large, large_messages) = subscriber();
    registry
        .follow(
            path.clone(),
            conversation("c"),
            "main".into(),
            Box::new(main),
        )
        .unwrap();
    registry
        .follow(
            path.clone(),
            conversation("c"),
            "large".into(),
            Box::new(large),
        )
        .unwrap();

    registry.close_window("large");
    registry.report(&event(EventKind::Modify(ModifyKind::Any), &path));
    assert_eq!(main_messages.try_recv(), Ok(FollowMessage::Changed));
    assert!(large_messages.try_recv().is_err());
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
                "main".into(),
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
            "main".into(),
            Box::new(sink),
        )
        .unwrap_err();
    assert_eq!(refused.code, "transcript_follow_capacity");
    registry.report(&event(EventKind::Modify(ModifyKind::Any), &path));
    assert!(receivers
        .iter()
        .all(|messages| messages.try_recv() == Ok(FollowMessage::Changed)));
}

#[test]
fn a_view_nobody_receives_ends_and_a_removed_transcript_ends_its_follows() {
    let (_directory, path) = transcript("gone.jsonl");
    let mut registry = registry_under_test();
    let (closed, closed_messages) = subscriber();
    drop(closed_messages);
    registry
        .follow(
            path.clone(),
            conversation("c"),
            "main".into(),
            Box::new(closed),
        )
        .unwrap();
    registry.report(&event(EventKind::Modify(ModifyKind::Any), &path));
    assert!(registry.followed.is_empty());

    let (sink, messages) = subscriber();
    registry
        .follow(
            path.clone(),
            conversation("c"),
            "main".into(),
            Box::new(sink),
        )
        .unwrap();
    std::fs::remove_file(&path).unwrap();
    registry.report(&event(
        EventKind::Remove(notify::event::RemoveKind::File),
        &path,
    ));
    assert_eq!(messages.try_recv(), Ok(FollowMessage::Ended));
    assert!(registry.followed.is_empty());
}

/// Codex appends through a handle it keeps open and flushes; each write is
/// reported before the handle closes, and a neighbour's never is.
#[test]
fn an_append_through_an_open_handle_is_reported_and_its_neighbours_are_not() {
    let (_directory, path) = transcript("open-handle.jsonl");
    let (sink, messages) = subscriber();
    let id = follow(path.clone(), conversation("open-handle"), "test-open", sink).unwrap();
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
    let id = follow(
        path.clone(),
        conversation("replaced"),
        "test-replaced",
        sink,
    )
    .unwrap();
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
