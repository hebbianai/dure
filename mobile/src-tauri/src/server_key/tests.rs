use super::*;
use crate::test_desk::{ack, Desk};
use crate::work_catalog::Catalogs;
use dure_hub_protocol::server_key::HubServerKeyResult;
use std::time::{Duration, Instant};

fn keep<'a>(cache: &'a Catalogs, asked: bool) -> Read<'a> {
    let read = cache.begin("one", "paired-token", None);
    let (_, held) = read
        .fetch(|_| {
            Ok((
                (),
                dure_hub_protocol::HubCatalog {
                    needs_server_key: asked,
                    ..Default::default()
                },
            ))
        })
        .unwrap();
    assert!(read.keep(held, || true));
    read
}

fn setup(root: &Path) -> HubEntry {
    let entry: HubEntry = serde_json::from_value(serde_json::json!({
        "id":"one","fingerprint":"one","endpoint":"computer.invalid:0",
        "box_label":"Computer","token":"paired-token"
    }))
    .unwrap();
    let mut document = hub_store::HubDocument::default();
    hub_store::upsert(&mut document, entry.clone()).unwrap();
    hub_store::save(&root.join("hubs"), &document).unwrap();
    entry
}

#[test]
fn only_another_list_can_retry_after_a_lost_or_refused_answer() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path();
    let entry = setup(path);
    let cache = Catalogs::default();
    let mut now = Instant::now();
    let reply = |saved| {
        [
            ack(),
            server_key::encode(&HubServerKeyResult::of(saved)).unwrap(),
        ]
        .concat()
    };
    let mut desk = Desk::answering([ack(), reply(false), reply(true)]);
    assert!(!keep(&cache, false).key_due(now));
    for (delay, saved) in [(2, false), (4, false), (8, true)] {
        let read = keep(&cache, true);
        assert!(read.key_due(now));
        assert!(!keep(&cache, true).key_due(now));
        let result = send(
            &read,
            &entry,
            &path.join("hubs"),
            &path.join("keys"),
            || Ok::<_, ()>(()),
            |_| desk.dial(),
        );
        assert_eq!(result, saved);
        read.key_done(result, now);
        now += Duration::from_secs(delay);
        assert!(!keep(&cache, true).key_due(now - Duration::from_millis(1)));
    }
    assert!(!keep(&cache, true).key_due(now + Duration::from_secs(600)));
    let sent = desk.requests();
    assert_eq!(sent.len(), 3);
    assert!(sent.iter().all(|request| matches!(request,
        HubRequest::ServerKeyV1 { public_key: Some(key) } if Some(key.clone()) == public_key(&path.join("keys")))));
}

#[test]
fn a_failed_request_needs_a_newer_list_even_after_the_wait() {
    let cache = Catalogs::default();
    let now = Instant::now();
    let read = keep(&cache, true);
    assert!(read.key_due(now));
    read.key_done(false, now);
    let later = now + Duration::from_secs(60);
    assert!(!read.key_due(later));
    assert!(!keep(&cache, false).key_due(later));
    assert!(keep(&cache, true).key_due(later));
}

#[test]
fn a_request_is_checked_again_after_dialing() {
    for change in ["forgotten", "reset", "answered", "replaced", "locked"] {
        let root = tempfile::tempdir().unwrap();
        let path = root.path();
        let entry = setup(path);
        let cache = Catalogs::default();
        let read = keep(&cache, true);
        assert!(read.key_due(Instant::now()));
        let mut bytes = std::io::Cursor::new(Vec::new());
        let saved = send(
            &read,
            &entry,
            &path.join("hubs"),
            &path.join("keys"),
            || (change != "locked").then_some(()).ok_or(()),
            |_| {
                match change {
                    "forgotten" => cache.forget("one"),
                    "reset" => cache.reset(),
                    "answered" => {
                        keep(&cache, false);
                    }
                    "replaced" => {
                        let file = path.join("hubs");
                        let mut doc = hub_store::load(&file).unwrap();
                        doc.hubs[0].token = "another".into();
                        hub_store::save(&file, &doc).unwrap();
                    }
                    _ => {}
                }
                Ok(&mut bytes)
            },
        );
        assert!(!saved);
        assert!(bytes.into_inner().is_empty());
    }
}
