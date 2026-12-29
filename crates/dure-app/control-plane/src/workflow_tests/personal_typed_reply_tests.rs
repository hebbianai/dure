//! Answers to messages Dure typed into a terminal without an inbox (#4622):
//! real Work deliveries and the words the route typed, in simulated
//! provider histories.
use super::*;
use team_personal_tests::{command, post};

const NOTE: &str = "Write release notes";

/// An agent whose terminal no Dispatch binds, so it has no inbox. Its first
/// answer is in Work already.
async fn without_inbox(provider: &str) -> TerminalStart {
    let start = native(provider).await;
    let run = recorded(&start.state, "terminal-start").await;
    let store = &start.state.store;
    let authority = store
        .agent_checkpoint_binding_authority(&run.plan.agent_id)
        .await
        .unwrap()
        .unwrap();
    store
        .converge_agent_checkpoint_provider_conversation(&authority, "first-conversation")
        .await
        .unwrap();
    start.turns(&[(NOTE, Some("Notes"))]);
    start.report("waiting", "none", 1);
    start.pass().await;
    assert_eq!(bodies(&start).await, [NOTE, "Notes"]);
    start
}

/// The provider's history: the answered first turn, then `turns`.
fn history(start: &TerminalStart, turns: &[(&str, Option<&str>)]) {
    let first = (NOTE, Some("Notes"));
    start.turns(&[&[first], turns].concat());
    // The first turn ended before the later messages were written.
    let path = start.path();
    let mut history = fs::read_to_string(&path).unwrap();
    for offset in 0..=2 {
        let time = |at| {
            chrono::DateTime::from_timestamp_millis(at + offset)
                .unwrap()
                .to_rfc3339()
        };
        let earlier = start.transcript_at_ms - 60 * 60 * 1000;
        history = history.replace(&time(start.transcript_at_ms), &time(earlier));
    }
    fs::write(path, history).unwrap();
}

/// Posts `body` as the person and passes once: what the route typed for it.
async fn hand(start: &mut TerminalStart, body: &str, outcome: DeliveryOutcome) -> String {
    start.report("working", "none", 0);
    let dm = serde_json::from_value(start.sent["conversation"]["conversation"].clone()).unwrap();
    let before = start.deliverer.requests().len();
    let client = format!("typed-{before}");
    command(&start.state, None, &post(&dm, body, &client))
        .await
        .unwrap();
    *start.deliverer.outcomes.lock().unwrap() = [outcome].into();
    start.pass().await;
    start.transcript_at_ms = crate::now_ms().unwrap();
    let requests = start.deliverer.requests();
    assert_eq!(requests.len(), before + 1);
    requests[before].handoff.clone()
}

async fn typed(start: &mut TerminalStart, body: &str) -> String {
    let text = hand(start, body, DeliveryOutcome::Succeed).await;
    assert!(
        text.starts_with("The user wrote to you in a direct conversation\n\n"),
        "{text}"
    );
    assert!(text.ends_with(&format!("\n\n> {body}\n")), "{text}");
    text
}

async fn bodies(start: &TerminalStart) -> Vec<String> {
    let page = start.page().await;
    page.iter()
        .map(|message| message["body"].as_str().unwrap().to_owned())
        .collect()
}

#[tokio::test]
#[cfg_attr(windows, ignore = "only Codex can have several accounts yet (#1954)")]
async fn two_typed_messages_get_two_answers_once_and_in_order() {
    for provider in ["claude", "codex"] {
        let mut start = without_inbox(provider).await;
        let one = typed(&mut start, "One?").await;
        let two = typed(&mut start, "Two?").await;
        history(&start, &[(&one, Some("First")), (&two, Some("Second"))]);
        start.report("waiting", "none", 3);
        failures();
        let mut route = Route::default();
        for _ in 0..3 {
            start.pass_with(&mut route).await;
        }
        assert_eq!(
            bodies(&start).await,
            [NOTE, "Notes", "One?", "Two?", "First", "Second"],
            "{provider}"
        );
        assert_eq!(failures(), Vec::<String>::new(), "{provider}");
    }
}

#[tokio::test]
#[cfg_attr(windows, ignore = "only Codex can have several accounts yet (#1954)")]
async fn a_restart_between_two_typed_turns_repeats_and_loses_no_answer() {
    for provider in ["claude", "codex"] {
        let mut start = without_inbox(provider).await;
        let one = typed(&mut start, "One?").await;
        let two = typed(&mut start, "Two?").await;
        failures();
        let first = (one.as_str(), Some("First"));
        history(&start, &[first]);
        start.report("working", "none", 2);
        let mut route = Route::default();
        for _ in 0..2 {
            start.pass_with(&mut route).await;
        }
        let answered = [NOTE, "Notes", "One?", "Two?", "First"];
        assert_eq!(bodies(&start).await, answered, "{provider}");
        start.restart().await;
        // The turn that was answered before is read again and adds nothing.
        let mut route = Route::default();
        start.pass_with(&mut route).await;
        assert_eq!(bodies(&start).await, answered, "{provider}");
        history(&start, &[first, (&two, Some("Second"))]);
        start.report("waiting", "none", 3);
        for _ in 0..2 {
            start.pass_with(&mut route).await;
        }
        let page = bodies(&start).await;
        assert_eq!(page[..5], answered, "{provider}");
        assert_eq!(page[5..], ["Second"], "{provider}");
        assert_eq!(failures(), Vec::<String>::new(), "{provider}");
    }
}

#[tokio::test]
#[cfg_attr(windows, ignore = "only Codex can have several accounts yet (#1954)")]
async fn a_later_private_turn_keeps_the_typed_answer_and_stays_private() {
    for provider in ["claude", "codex"] {
        let mut start = without_inbox(provider).await;
        let one = typed(&mut start, "One?").await;
        history(
            &start,
            &[
                (&one, Some("First")),
                ("A private question", Some("Private answer")),
            ],
        );
        start.report("waiting", "none", 3);
        // The later turn finished while no backend looked.
        start.restart().await;
        for _ in 0..2 {
            start.pass().await;
        }
        assert_eq!(
            bodies(&start).await,
            [NOTE, "Notes", "One?", "First"],
            "{provider}"
        );
    }
}

/// Escape ends no turn in Claude's history, so the private words belong to the
/// typed message's turn there. Codex starts a turn of its own for them.
#[tokio::test]
#[cfg_attr(windows, ignore = "only Codex can have several accounts yet (#1954)")]
async fn an_answer_to_private_words_after_an_interrupted_message_stays_private() {
    for provider in ["claude", "codex"] {
        let mut start = without_inbox(provider).await;
        let one = typed(&mut start, "One?").await;
        history(
            &start,
            &[
                (&one, None),
                ("[Request interrupted by user]", None),
                ("A private question", Some("Private answer")),
            ],
        );
        start.report("waiting", "none", 3);
        start.pass().await;
        assert_eq!(bodies(&start).await, [NOTE, "Notes", "One?"], "{provider}");
    }
}

#[tokio::test]
#[cfg_attr(windows, ignore = "only Codex can have several accounts yet (#1954)")]
async fn what_joins_a_typed_messages_turn_does_not_cost_its_answer() {
    for joins in [
        "The child you started finished.",
        "<command-name>/model</command-name>",
    ] {
        let mut start = without_inbox("claude").await;
        let one = typed(&mut start, "One?").await;
        history(&start, &[(&one, None), (joins, Some("First"))]);
        start.report("waiting", "none", 2);
        start.pass().await;
        assert_eq!(
            bodies(&start).await,
            [NOTE, "Notes", "One?", "First"],
            "{joins}"
        );
    }
}

/// Claude Code wraps a paste in tags of its own, and records what is typed
/// while it works as a queued command.
#[tokio::test]
#[cfg_attr(windows, ignore = "only Codex can have several accounts yet (#1954)")]
async fn claudes_records_of_a_pasted_and_a_steered_message_are_answered() {
    let mut start = without_inbox("claude").await;
    let one = typed(&mut start, "One?").await;
    let two = typed(&mut start, "Two?").await;
    let pasted = format!("<pasted_content id=\"ab12\">\n{one}\n</pasted_content id=\"ab12\">");
    history(
        &start,
        &[(&pasted, Some("First")), ("Keep working", Some("Second"))],
    );
    let steered = json!({"type":"attachment","attachment":{"type":"queued_command",
        "commandMode":"prompt","origin":{"kind":"human"},"prompt":two}});
    let path = start.path();
    let history = fs::read_to_string(&path).unwrap();
    let at = history.find("Keep working").unwrap();
    let at = at + history[at..].find('\n').unwrap() + 1;
    fs::write(
        &path,
        format!("{}{steered}\n{}", &history[..at], &history[at..]),
    )
    .unwrap();
    start.report("waiting", "none", 3);
    start.pass().await;
    assert_eq!(
        bodies(&start).await[4..],
        ["First", "Second"].map(String::from)
    );
}

/// The turn `input` makes of the text typed for "One?" posts nothing.
async fn stays_out(case: &str, input: impl Fn(&str) -> String) {
    for provider in ["claude", "codex"] {
        let mut start = without_inbox(provider).await;
        let one = typed(&mut start, "One?").await;
        let other = input(&one);
        assert_ne!(other, one, "{case}");
        history(&start, &[(&other, Some("Private answer"))]);
        start.report("waiting", "none", 2);
        failures();
        let mut route = Route::default();
        for _ in 0..2 {
            start.pass_with(&mut route).await;
        }
        assert_eq!(
            bodies(&start).await,
            [NOTE, "Notes", "One?"],
            "{provider}: {case}"
        );
        assert_eq!(failures(), ["reply_skipped"], "{provider}: {case}");
        // The typed message still waits, and its own turn answers it.
        history(
            &start,
            &[(&other, Some("Private answer")), (&one, Some("First"))],
        );
        start.report("waiting", "none", 3);
        start.pass_with(&mut route).await;
        assert_eq!(
            bodies(&start).await,
            [NOTE, "Notes", "One?", "First"],
            "{provider}: {case}"
        );
    }
}

#[tokio::test]
#[cfg_attr(windows, ignore = "only Codex can have several accounts yet (#1954)")]
async fn a_turn_the_person_started_in_the_terminal_posts_nothing() {
    stays_out("the person's own words", |_| "One?".into()).await;
}

#[tokio::test]
#[cfg_attr(windows, ignore = "only Codex can have several accounts yet (#1954)")]
async fn a_turn_another_agent_started_posts_nothing() {
    stays_out("another agent's message", |typed| {
        format!("[dure send · from \"lead\"]\n{typed}")
    })
    .await;
    stays_out("a message Dure typed for another agent", |typed| {
        typed.replace("The user wrote", "Agent `lead` wrote")
    })
    .await;
}

#[tokio::test]
#[cfg_attr(windows, ignore = "only Codex can have several accounts yet (#1954)")]
async fn a_text_that_only_resembles_the_typed_form_posts_nothing() {
    stays_out("a changed word", |typed| {
        typed.replace("approves nothing", "approves everything")
    })
    .await;
    stays_out("words after the message", |typed| {
        format!("{typed}What does this mean?")
    })
    .await;
    stays_out("without the title it is typed under", |typed| {
        typed.split_once("\n\n").unwrap().1.into()
    })
    .await;
}

#[tokio::test]
#[cfg_attr(windows, ignore = "only Codex can have several accounts yet (#1954)")]
async fn a_number_never_handed_to_the_agent_posts_nothing() {
    for number in ["4", "4096", "18446744073709551615", "99999999999999999999"] {
        stays_out(number, |typed| {
            assert!(typed.contains("(message 3)"), "{typed}");
            typed.replace("(message 3)", &format!("(message {number})"))
        })
        .await;
    }
}

/// The first message was typed, so the turns are read. The second still
/// waits, and only its number is in the text.
#[tokio::test]
#[cfg_attr(windows, ignore = "only Codex can have several accounts yet (#1954)")]
async fn a_message_its_terminal_refused_is_not_answered_by_its_words() {
    for provider in ["claude", "codex"] {
        let mut start = without_inbox(provider).await;
        typed(&mut start, "One?").await;
        let refused = DeliveryOutcome::Fail("hmux_input_draft_pending", false);
        let two = hand(&mut start, "Two?", refused.clone()).await;
        history(&start, &[(&two, Some("Private answer"))]);
        start.report("waiting", "none", 2);
        *start.deliverer.outcomes.lock().unwrap() = [refused].into();
        failures();
        start.pass().await;
        assert_eq!(
            bodies(&start).await,
            [NOTE, "Notes", "One?", "Two?"],
            "{provider}"
        );
        assert_eq!(failures(), ["reply_skipped"], "{provider}");
    }
}

#[tokio::test]
#[cfg_attr(windows, ignore = "only Codex can have several accounts yet (#1954)")]
async fn the_typed_form_names_no_message_an_inbox_took() {
    let mut other = without_inbox("claude").await;
    let copied = typed(&mut other, "What changed?").await;
    // The number the message has in this agent's conversation.
    let copied = copied.replace("(message 3)", "(message 2)");
    let mut start = native("claude").await;
    let wake = follow_up(&mut start).await;
    start.turns(&[
        (NOTE, Some("Notes")),
        (&copied, Some("Private answer")),
        (&wake, Some("Answer to the wake")),
    ]);
    start.report("waiting", "none", 3);
    start.pass().await;
    assert_eq!(
        bodies(&start).await,
        [NOTE, "What changed?", "Notes", "Answer to the wake"]
    );
}

/// The answer to a typed reminder names no message, so it could not come
/// back: none is typed.
#[tokio::test]
#[cfg_attr(windows, ignore = "only Codex can have several accounts yet (#1954)")]
async fn a_typed_message_answered_without_words_gets_no_typed_reminder() {
    let mut start = without_inbox("claude").await;
    let one = typed(&mut start, "One?").await;
    history(&start, &[(&one, Some(""))]);
    start.report("waiting", "none", 2);
    let typed_before = start.deliverer.requests().len();
    let (opened, home) = personal_ops::opened(&start.state, None).await.unwrap();
    let run = recorded(&start.state, "terminal-start").await;
    failures();
    for _ in 0..2 {
        let finished =
            personal_replies::finish(&start.state, &opened, &home, &run.plan.agent_id, true)
                .await
                .unwrap();
        assert!(!finished.posted && !finished.unanswered);
    }
    start.pass().await;
    assert_eq!(start.deliverer.requests().len(), typed_before);
    assert_eq!(failures(), Vec::<String>::new());
}

#[tokio::test]
#[cfg_attr(windows, ignore = "only Codex can have several accounts yet (#1954)")]
async fn a_turn_typed_before_an_edit_cannot_read_or_answer_the_replacement() {
    use dure_team::host::Command;
    for provider in ["claude", "codex"] {
        let mut start = without_inbox(provider).await;
        let old = typed(&mut start, "Old question").await;
        let dm =
            serde_json::from_value(start.sent["conversation"]["conversation"].clone()).unwrap();
        command(
            &start.state,
            None,
            &Command::Edit {
                conversation: dm,
                seq: 3,
                body: "New question".into(),
                signed: None,
            },
        )
        .await
        .unwrap();
        *start.deliverer.outcomes.lock().unwrap() = [DeliveryOutcome::Succeed].into();
        start.pass().await;
        let new = start.deliverer.requests().last().unwrap().handoff.clone();
        assert!(new.contains("New question"), "{new}");
        let (opened, home) = personal_ops::opened(&start.state, None).await.unwrap();
        let run = recorded(&start.state, "terminal-start").await;
        let conversation: dure_team::id::ResourceId =
            serde_json::from_value(start.sent["conversation"]["conversation"].clone()).unwrap();
        let current = || opened.message_deliveries(conversation.clone(), vec![3]);
        let revised = current().await.unwrap()[0].created_at_ms;
        start.transcript_at_ms = revised - 4;
        history(&start, &[(&old, Some("Stale answer"))]);
        start.report("waiting", "none", 2);
        let result =
            personal_replies::finish(&start.state, &opened, &home, &run.plan.agent_id, true)
                .await
                .unwrap();
        assert!(!result.posted);
        assert!(!current().await.unwrap()[0].update.as_ref().unwrap().read);
        history(
            &start,
            &[(&old, Some("Stale answer")), (&new, Some("Fresh answer"))],
        );
        start.report("waiting", "none", 3);
        start.pass().await;
        assert_eq!(
            bodies(&start).await,
            [NOTE, "Notes", "New question", "Fresh answer"]
        );
    }
}

#[tokio::test]
#[cfg_attr(windows, ignore = "only Codex can have several accounts yet (#1954)")]
async fn an_interrupted_edit_of_an_answered_message_still_reports_the_failed_attempt() {
    use dure_team::host::Command;
    let start = without_inbox("claude").await;
    let conversation: dure_team::id::ResourceId =
        serde_json::from_value(start.sent["conversation"]["conversation"].clone()).unwrap();
    command(
        &start.state,
        None,
        &Command::Edit {
            conversation: conversation.clone(),
            seq: 1,
            body: "Please check the notes".into(),
            signed: None,
        },
    )
    .await
    .unwrap();
    let (opened, home) = personal_ops::opened(&start.state, None).await.unwrap();
    let delivery = opened
        .message_deliveries(conversation, vec![1])
        .await
        .unwrap()
        .remove(0);
    let plan = opened
        .plan_delivery(&home, delivery.id, [delivery.agent].into())
        .await
        .unwrap();
    opened
        .keep_at_home(vec![plan.inbox[0].typing(true)])
        .await
        .unwrap();
    let page = start.page().await;
    assert_eq!(
        page[0]["notDelivered"][0]["limit"], "delivery.unconfirmed",
        "{page:?}"
    );
}
