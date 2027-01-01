use super::*;
use dure_hub_protocol::catalog_changes::{answer, Mark, Snapshot};
use serde_json::json;

fn sample(mark: &str, base: Option<&Snapshot>) -> (HubCatalog, Snapshot) {
    let catalog = serde_json::from_value(json!({
        "hub_catalog_version": dure_hub_protocol::HUB_CATALOG_VERSION,
        "now_unix_ms": 1, "sessions": [], "unreachable": [],
        "layout": {"placements":{}, "desktop_order":["Work"]},
        "chat_sessions":[{"agent_id":"1","provider_id":"codex","box_id":"b","box_label":"Box","display_title":mark}]
    })).unwrap();
    answer(&catalog, Mark(mark.into()), base).unwrap()
}

fn receive(read: &Read<'_>, wire: HubCatalog) -> HeldCatalog {
    read.fetch(|_| Ok(((), wire.clone()))).unwrap().1
}

fn start(cache: &Catalogs) -> Snapshot {
    let read = cache.begin("computer", "token", None);
    let (first, snapshot) = sample("a", None);
    assert!(read.keep(receive(&read, first), || true));
    snapshot
}

#[test]
fn overlapping_reads_use_their_own_base_in_both_orders() {
    for reverse in [false, true] {
        let cache = Catalogs::default();
        let snapshot = start(&cache);
        let begin = || cache.begin("computer", "token", None);
        let older = begin();
        let newer = begin();
        let mut replies = [(&older, "b"), (&newer, "c")];
        if reverse {
            replies.reverse();
        }
        for (read, mark) in replies {
            let held = receive(read, sample(mark, Some(&snapshot)).0);
            assert_eq!(
                held.catalog.chat_sessions[0].display_title.as_deref(),
                Some(mark)
            );
            assert_eq!(
                read.keep(held, || panic!("unchanged layout")),
                !reverse || mark == "c"
            );
        }
        assert_eq!(begin().base.unwrap().mark(), Some(&Mark("c".into())));
    }
}

#[test]
fn a_bad_check_retries_once_and_only_this_computer_stops_asking() {
    let cache = Catalogs::default();
    let snapshot = start(&cache);
    let begin = || cache.begin("computer", "token", None);
    let mut broken = json!(sample("b", Some(&snapshot)).0);
    broken["changes"]["check"] = json!("wrong");
    let mut calls = 0;
    for _ in 0..3 {
        let read = begin();
        let (_, held) = read
            .fetch(|request| {
                calls += 1;
                match request {
                    Request::Changes(Some(_)) if calls == 1 => {
                        Ok(((), serde_json::from_value(broken.clone()).unwrap()))
                    }
                    Request::Whole if calls > 1 => Ok(((), HubCatalog::default())),
                    _ => panic!("unexpected read"),
                }
            })
            .unwrap();
        assert!(read.keep(held, || true));
    }
    assert_eq!(calls, 4);
    assert!(!cache.begin("other", "token", None).disabled);
}

#[test]
fn failed_reads_keep_the_base_but_pairing_changes_retire_even_pending_reads() {
    let cache = Catalogs::default();
    let snapshot = start(&cache);
    let read = cache.begin("computer", "token", None);
    assert!(read
        .fetch::<()>(|_| Err(HubClientError::ComputerOffline))
        .is_err());
    let later = cache.begin("computer", "token", None);
    assert!(later.base.is_some());
    assert!(cache.begin("computer", "replacement", None).base.is_none());
    assert!(!later.keep(receive(&later, sample("b", Some(&snapshot)).0), || panic!()));
    start(&cache);
    let account = HostMachine {
        user: "other".into(),
        host_key_fingerprints: vec![],
    };
    assert!(cache
        .begin("computer", "token", Some(&account))
        .base
        .is_none());
    start(&cache);
    cache.forget("computer");
    assert!(cache.begin("computer", "token", None).base.is_none());
    start(&cache);
    cache.reset();
    assert!(cache.begin("computer", "token", None).base.is_none());
}

#[test]
fn remember_layout_is_skipped_after_success_and_retried_after_every_failure() {
    let cache = Catalogs::default();
    let mut base = None;
    let mut writes = 0;
    for mark in ["a", "b", "c", "d"] {
        let read = cache.begin("computer", "token", None);
        let (reply, next) = sample(mark, base.as_ref());
        let held = receive(&read, reply);
        assert!(held.catalog.layout.is_some());
        assert!(read.keep(held, || {
            writes += 1;
            assert_ne!(mark, "d", "no layout file access after success");
            mark == "c"
        }));
        base = Some(next);
    }
    assert_eq!(writes, 3);
}

#[test]
fn a_wrong_base_and_failed_retry_still_disable_changes_until_restart() {
    let cache = Catalogs::default();
    start(&cache);
    let (_, other) = sample("other", None);
    let read = cache.begin("computer", "token", None);
    let mut calls = 0;
    let result = read.fetch(|request| {
        calls += 1;
        match request {
            Request::Changes(Some(_)) => Ok(((), sample("next", Some(&other)).0)),
            Request::Whole => Err(HubClientError::ComputerOffline),
            _ => panic!("expected to name the previous list"),
        }
    });
    assert!(result.is_err());
    assert_eq!(calls, 2);
    assert!(cache.begin("computer", "token", None).disabled);
    cache.forget("computer");
    assert!(cache.begin("computer", "new-token", None).disabled);
    assert!(
        !Catalogs::default()
            .begin("computer", "new-token", None)
            .disabled
    );
}
