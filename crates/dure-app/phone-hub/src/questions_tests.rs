//! What the catalog carries of the questions agents wait on, how much of it,
//! and to whom (#2011).

use super::*;
use crate::server::{CatalogSource, HubServices};
use crate::test_hub::TestHub;
use dure_hub_protocol::catalog::{self, HubCatalog, SessionPresentation};
use dure_hub_protocol::hello::{self, HubRequest};
use serde_json::{Value, json};
use std::io::Read as _;
use std::sync::Arc;

fn reading(attention: &str) -> Reading {
    serde_json::from_value(json!({
        "terminal_epoch": "terminal",
        "lifecycle": "running",
        "activity": "waiting",
        "attention": attention,
        "attention_id": "attention-1",
    }))
    .unwrap()
}

/// A Host's whole state, of which only the request is read here.
fn reported() -> Value {
    json!({
        "question_request": {
            "questions": [{
                "header": "Data\u{200B}base",
                "question": "Which\u{202E} database?\nFor the image.",
                "options": [
                    { "label": "PostgreSQL", "description": "Matches production." },
                    { "label": "SQLite" },
                ],
                "other_answer": true,
            }],
            "dialog": { "name": "Ask: Database" },
            "dialog_name": "Ask: Database",
        },
    })
}

/// The Host's request without the characters that only format text, and
/// without what only the Host reads.
#[test]
fn the_question_is_what_the_desktop_publishes() {
    let asked = question(&reading("input_required"), &reported()).unwrap();
    assert_eq!(
        serde_json::to_value(&asked).unwrap(),
        json!({
            "attentionId": "attention-1",
            "request": {
                "questions": [{
                    "header": "Database",
                    "question": "Which database?\nFor the image.",
                    "options": [
                        { "label": "PostgreSQL", "description": "Matches production." },
                        { "label": "SQLite" },
                    ],
                    "otherAnswer": true,
                }],
                "dialogName": "Ask: Database",
            },
        })
    );
}

#[test]
fn only_a_question_an_agent_waits_on_now_is_carried() {
    for attention in ["none", "approval_required", "error"] {
        assert_eq!(
            question(&reading(attention), &reported()),
            None,
            "{attention}"
        );
    }
    let mut exited = reading("input_required");
    exited.lifecycle = AgentRuntimeLifecycle::Exited;
    assert_eq!(question(&exited, &reported()), None);
    let mut unnamed = reading("input_required");
    unnamed.attention_id = None;
    assert_eq!(question(&unnamed, &reported()), None);

    let waiting = reading("input_required");
    let mut unseen = reported();
    unseen["question_request"]["questions"][0]["question"] = "\u{200B}".into();
    let mut empty = reported();
    empty["question_request"]["questions"] = json!([]);
    for state in [json!({}), unseen, empty] {
        assert_eq!(question(&waiting, &state), None, "{state}");
    }
}

/// The protocol crate links no Hmux crate, so it says the Host's bounds again.
#[test]
fn the_catalogs_bounds_are_the_hosts() {
    use dure_hub_protocol::question as wire;
    use hmux_session_protocol as host;
    assert_eq!(
        [
            wire::MAX_QUESTIONS,
            wire::MAX_OPTIONS,
            wire::MAX_TEXT_BYTES,
            wire::MAX_TOTAL_BYTES,
        ],
        [
            host::AGENT_QUESTION_REQUEST_MAX_QUESTIONS,
            host::AGENT_QUESTION_REQUEST_MAX_OPTIONS,
            host::AGENT_QUESTION_REQUEST_MAX_TEXT_BYTES,
            host::AGENT_QUESTION_REQUEST_MAX_TOTAL_BYTES,
        ]
    );
}

/// The row of `session`, which asks a question of `bytes` bytes.
fn asking(session: &str, activity_at: u64, bytes: usize) -> HubCatalogEntry {
    let mut descriptor = crate::test_hub::descriptor();
    descriptor.session_id = session.into();
    let mut row = crate::catalog::entry_from(&descriptor, "this-laptop", "Laptop", None);
    let options = (0..8).map(|n| SessionQuestionOption {
        label: format!("{n}"),
        description: Some("d".repeat((bytes - 16) / 8 - 1)),
    });
    row.presentation = Some(SessionPresentation {
        activity_at: Some(activity_at),
        question: Some(SessionQuestion {
            attention_id: "attention-1".into(),
            request: SessionQuestionRequest {
                questions: vec![SessionAskedQuestion {
                    question: "Which one?".into(),
                    options: options.collect(),
                    ..SessionAskedQuestion::default()
                }],
                dialog_name: None,
            },
        }),
        ..SessionPresentation::default()
    });
    row
}

/// The sessions whose rows still carry their question.
fn carried(rows: &[HubCatalogEntry]) -> Vec<&str> {
    rows.iter()
        .filter(|row| row.presentation.as_ref().unwrap().question.is_some())
        .map(|row| row.session_id.as_str())
        .collect()
}

/// The Dure lead's condition on #2011: 64 KiB of question text at most, the
/// most recent waits first. The new question is the most recent even in the
/// agent whose turn started first.
#[test]
fn a_catalog_carries_the_most_recent_questions_within_its_budget() {
    let waits = QuestionWaits::default();
    let old = || (1..=9).map(|n| asking(&format!("agent-{n}"), n, 8_000));
    let mut rows: Vec<_> = old().collect();
    let each = rows[0].presentation.as_ref().unwrap().question.as_ref();
    let each = each.unwrap().text_bytes();
    let fit = MAX_CATALOG_TEXT_BYTES / each;
    assert_eq!(fit, 8, "one of nine does not fit");
    waits.budget(&mut rows);
    // All new to it: by the time of their turns.
    assert_eq!(carried(&rows).len(), fit);
    assert!(!carried(&rows).contains(&"agent-1"));

    let mut rows: Vec<_> = old().chain([asking("just-asked", 0, 8_000)]).collect();
    waits.budget(&mut rows);
    assert_eq!(carried(&rows).len(), fit);
    assert!(carried(&rows).contains(&"just-asked"));
    assert!(!carried(&rows).contains(&"agent-2"));
    let kept: usize = rows
        .iter()
        .filter_map(|row| row.presentation.as_ref()?.question.as_ref())
        .map(SessionQuestion::text_bytes)
        .sum();
    assert!(kept <= MAX_CATALOG_TEXT_BYTES);
    // A row that lost its question keeps the rest.
    assert_eq!(rows[0].presentation.as_ref().unwrap().activity_at, Some(1));

    // Rows that were away come back as old as they were.
    waits.budget(&mut [asking("just-asked", 0, 8_000)]);
    let mut rows: Vec<_> = old().chain([asking("just-asked", 0, 8_000)]).collect();
    waits.budget(&mut rows);
    assert!(carried(&rows).contains(&"just-asked"));

    let mut few: Vec<_> = old().take(3).collect();
    waits.budget(&mut few);
    assert_eq!(carried(&few).len(), 3);
}

struct Asks;

impl CatalogSource for Asks {
    fn catalog(&self) -> HubCatalog {
        serde_json::from_value(json!({
            "hub_catalog_version": catalog::HUB_CATALOG_VERSION,
            "sessions": [asking("agent", 1, 800)],
            "unreachable": [],
        }))
        .unwrap()
    }
}

/// The Dure lead's condition on #2011: the audience of an approval. The list
/// that carries a question goes to a phone the owner paired. Whoever else asks
/// for it, a stranger, a member's device of an organization or a phone that was
/// removed, reads no byte of it. On the members' own link no list is served
/// (`a_members_token_reads_no_list_on_the_team_link`).
#[test]
fn a_question_goes_to_the_owners_paired_phones_alone() {
    let hub = TestHub::start(|_| HubServices::catalog_only(Arc::new(Asks)));
    let read = catalog::read(&mut hub.ask(HubRequest::Catalog)).unwrap();
    assert_eq!(carried(&read.sessions), ["agent"]);

    let refused = |token: &str| {
        let greeting = hello::encode_phone_hello_for(token, HubRequest::Catalog).unwrap();
        let mut told = Vec::new();
        let _ = hub.send(&greeting).read_to_end(&mut told);
        let told = String::from_utf8_lossy(&told).into_owned();
        assert!(!told.contains("Which one?"), "{token}: {told}");
        assert!(!told.contains("sessions"), "{token}: {told}");
    };
    refused("a stranger's");
    refused(&format!("dk1.mdev-1.{}", "07".repeat(32)));
    let token = hub.token().to_owned();
    hub.remove_phone();
    refused(&token);
}
