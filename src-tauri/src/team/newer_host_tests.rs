//! A host newer than this app (#1435; Design v2 8.3, contract D0 9.1 and 10):
//! features, fields, frames, events and refusals this build does not know are
//! passed over, and what it does know goes on working.

use std::sync::{Arc, Mutex};

use dure_team::conversation::Range;
use dure_team::host::Event;
use serde_json::{json, Value};

use super::core_host::{refused, CoreHost};
use super::hostile_host_tests::{device, message, Device};
use super::lock;
use super::membership::{Reading, Why};
use super::test_flows::{chatting, current, post, until, Chat};
use super::watch::{WatchNews, WatchStop};

struct Newer {
    host: CoreHost,
    ada: Device,
    zoe: Device,
    chat: Chat,
}

fn newer() -> Newer {
    let host = CoreHost::start("org-harbor");
    let (ada, zoe) = (device(), device());
    let chat = chatting(&ada.client, &zoe.client, &host);
    Newer {
        host,
        ada,
        zoe,
        chat,
    }
}

impl Newer {
    fn zoe_sees(&self) -> Vec<String> {
        let kept = current(&self.zoe.client, &self.chat.organization);
        let read = self
            .zoe
            .client
            .timeline(&kept, &self.chat.plans, Range::After(0), 50);
        let shown = read.unwrap().document.checked.shown.into_iter();
        shown.map(|shown| message(shown).body).collect()
    }
}

/// Puts a field no build knows into every object of `document`.
fn grown(document: &mut Value) {
    match document {
        Value::Object(fields) => {
            fields.values_mut().for_each(grown);
            fields.insert("qaLater".into(), json!({ "since": "a later build" }));
        }
        Value::Array(items) => items.iter_mut().for_each(grown),
        _ => {}
    }
}

/// Every answer carries fields this build does not know, the hello names a
/// feature it does not know, and the list has a conversation of a kind it does
/// not know. Zoe reads and posts as before.
#[test]
fn fields_features_and_kinds_of_a_later_build_are_passed_over() {
    let newer = newer();
    newer.host.tells(|asked, honestly| {
        let mut frame = honestly();
        if let Some(features) = frame.pointer_mut("/document/with/features") {
            features.as_array_mut().unwrap().push(json!("qa.later.v1"));
        }
        if asked.reads() == Some("conversations") {
            let items = frame.pointer_mut("/document/with/items").unwrap();
            let items = items.as_array_mut().unwrap();
            let mut later = items[0].clone();
            let place = if later["conversation"].is_object() {
                &mut later["conversation"]
            } else {
                &mut later
            };
            place["id"] = json!("cnv-later");
            place["kind"] = json!("qa_later");
            items.push(later);
        }
        grown(&mut frame);
        vec![frame]
    });
    let kept = current(&newer.zoe.client, &newer.chat.organization);
    let hello = newer.zoe.client.hello(&kept).unwrap().document;
    assert!(hello
        .features
        .iter()
        .any(|feature| feature == "qa.later.v1"));
    assert_eq!(newer.zoe_sees(), ["hello from Ada", "hello from Zoe"]);
    post(&newer.zoe.client, &kept, &newer.chat.plans, "still here");
    assert_eq!(
        newer.zoe_sees(),
        ["hello from Ada", "hello from Zoe", "still here"]
    );
}

/// An entry of a kind this build does not know ends the log there, and the app
/// says so. Who was in before it stays in.
#[test]
fn a_log_entry_of_a_later_kind_ends_the_log_and_keeps_what_came_before() {
    let newer = newer();
    newer.host.tells(|asked, honestly| {
        let mut frame = honestly();
        // After the entries the host holds, which a reading asks for again
        // first.
        if asked.reads() == Some("members") {
            let entries = frame.pointer_mut("/document/with/entries").unwrap();
            entries.as_array_mut().unwrap().push(json!({ "entry": {
                "seq": 3,
                "prev": "00".repeat(32),
                "entry": "qa_later",
                "signature": "00".repeat(64),
            } }));
        }
        vec![frame]
    });
    let kept = current(&newer.zoe.client, &newer.chat.organization);
    let read = newer.zoe.client.follow(&kept).unwrap();
    assert!(
        matches!(
            read,
            Reading::Broken {
                head: 2,
                why: Why::Entry(_)
            }
        ),
        "{read:?}"
    );
    assert_eq!(newer.zoe.client.people(&kept).unwrap().len(), 2);
}

/// A refusal this build does not know is an error and nothing more: it drops
/// nothing, and the next answer is read as ever.
#[test]
fn a_refusal_of_a_later_build_drops_nothing() {
    let newer = newer();
    newer.host.tells(|_, _| {
        vec![refused(
            &json!({ "refused": "qa_later", "why": { "until": 5 } }),
        )]
    });
    let kept = current(&newer.zoe.client, &newer.chat.organization);
    assert!(newer.zoe.client.conversations(&kept, None, 50).is_err());
    assert!(newer.zoe.client.follow(&kept).is_err());
    newer.host.tells_the_truth();
    assert_eq!(newer.zoe_sees(), ["hello from Ada", "hello from Zoe"]);
}

/// On a watch, a frame and an event this build does not know are passed over,
/// and what comes with them is told.
#[test]
fn a_watch_goes_on_past_frames_and_events_of_a_later_build() {
    let newer = newer();
    newer.host.tells(|asked, honestly| {
        let mut frame = honestly();
        if !asked.watches() {
            return vec![frame];
        }
        if let Some(events) = frame.pointer_mut("/document/events") {
            let later = json!({ "event": "qa_later", "of": [1, 2] });
            events.as_array_mut().unwrap().insert(0, later);
        }
        vec![json!({ "frame": "qa_later", "document": [3] }), frame]
    });
    let kept = current(&newer.zoe.client, &newer.chat.organization);
    let told: Arc<Mutex<Vec<WatchNews>>> = Arc::default();
    let stop = WatchStop::default();
    std::thread::scope(|scope| {
        let (hears, stopping) = (Arc::clone(&told), stop.clone());
        let zoe = &newer.zoe.client;
        let watched = kept.clone();
        scope.spawn(move || zoe.watch(&watched, &stopping, &mut |news| lock(&hears).push(news)));
        struct Stops<'a>(&'a WatchStop);
        impl Drop for Stops<'_> {
            fn drop(&mut self) {
                self.0.stop();
            }
        }
        let _stops = Stops(&stop);
        let opened = || {
            let told = lock(&told);
            told.iter()
                .filter(|news| matches!(news, WatchNews::KeyUse(_)))
                .count()
        };
        until("Zoe's watch is on", || {
            let told = lock(&told);
            told.iter()
                .any(|news| matches!(news, WatchNews::Watched(_)))
                .then_some(())
        });
        let adas = current(&newer.ada.client, &newer.chat.organization);
        post(&newer.ada.client, &adas, &newer.chat.plans, "past the news");
        until("Zoe's watch tells of Ada's post", || {
            let told = lock(&told);
            told.iter()
                .any(|news| {
                    matches!(news, WatchNews::Watched(page) if page.events.iter().any(|event| {
                        matches!(event, Event::Posted(message) if message.body == "past the news")
                    }))
                })
                .then_some(())
        });
        assert_eq!(opened(), 1, "on one stream");
    });
}
