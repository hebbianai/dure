use super::*;
use crate::mail::accounts::tests::{custom_book, Fixture};
use oauth::custom::fingerprint;

fn setup() -> (Accounts<Fixture>, Proposal) {
    let mut p = tests::proposal();
    let (book, id) = custom_book(&p.address, p.project.clone());
    p.connection = id;
    p.revision = book.find(&p.connection).unwrap().revision;
    (book, p)
}

fn submit(q: &mut Requests, book: &Accounts<Fixture>, p: &Proposal, agent: &str) -> String {
    let mut next = tests::proposal();
    let row = book.find(&p.connection).unwrap();
    next.connection = p.connection.clone();
    next.revision = row.revision;
    next.caller.agent = AgentIdV1::new(agent).unwrap();
    let rule = row.rule(&next.project, &next.tool.name);
    assert!(matches!(q.propose(next, rule), Ok((Answer::Pending(_), _))));
    q.cards.last().unwrap().id.clone()
}

fn success() -> Option<Answer> {
    Some(Answer::ToolResult(CustomToolResultV1 {
        text: "private reply".into(),
    }))
}

#[test]
fn only_the_pressed_call_runs_and_only_a_successful_reply_saves_a_rule() {
    let (mut book, p) = setup();
    let mut q = Requests::default();
    let _live = q.register(true);
    let first = submit(&mut q, &book, &p, "a");
    let other = submit(&mut q, &book, &p, "b");
    assert!(matches!(
        q.press(&first, Choice::Always),
        Ok(Press::Send(_))
    ));
    assert!(book.find(&p.connection).unwrap().rules.is_empty());
    let saved = p.save_after(&mut book, &success(), true);
    q.complete(&first, success(), Some(saved), &book).unwrap();
    assert_eq!(q.cards[0].view()["saved"], true);
    assert!(p.current(&book));
    assert!(q.cards[1].status == Status::Waiting);
    assert!(matches!(q.press(&other, Choice::Deny), Ok(Press::Denied)));
    let rule = book
        .find(&p.connection)
        .unwrap()
        .rule(&p.project, &p.tool.name)
        .unwrap();
    let mut denied = tests::proposal();
    denied.connection = p.connection.clone();
    denied.caller.agent = AgentIdV1::new("b").unwrap();
    assert!(matches!(
        q.propose(denied, Some(rule)),
        Ok((Answer::Declined, None))
    ));
    let mut different = tests::proposal();
    different.connection = p.connection.clone();
    different.caller.agent = AgentIdV1::new("b").unwrap();
    different.arguments = json!({"body":"changed"});
    q.propose(different, Some(rule)).unwrap();
    assert!(q.cards[2].status == Status::Sending);
    assert_eq!(q.cards[2].view()["ruleId"], rule.id);
    assert!(q.cards[2].press(true).is_err());
    assert!(q.online());
}

#[test]
fn an_uncertain_refused_or_stale_approval_never_grants_access() {
    for answer in [
        Some(Answer::Uncertain),
        Some(Answer::Changed),
        Some(Answer::Refused(CustomToolResultV1 {
            text: "invalid".into(),
        })),
        success(),
    ] {
        let (mut book, p) = setup();
        let mut q = Requests::default();
        let _live = q.register(true);
        let id = submit(&mut q, &book, &p, "a");
        q.press(&id, Choice::Always).unwrap();
        if matches!(answer, Some(Answer::ToolResult(_))) {
            book.edit(&p.connection, |row| row.projects.clear())
                .unwrap();
        }
        let saved = p.save_after(&mut book, &answer, true);
        q.complete(&id, answer, Some(saved), &book).unwrap();
        assert_eq!(q.cards[0].view()["saved"], false);
        assert!(book.find(&p.connection).unwrap().rules.is_empty());
    }
}

#[test]
fn a_rule_cannot_resume_after_removal_or_a_project_switch_during_discovery() {
    let (mut book, mut p) = setup();
    p.save_rule(&mut book).unwrap();
    let id = book.find(&p.connection).unwrap().rules[0].id.clone();
    assert!(p.may_send(&book, Some(&id)));
    book.remove_rule(&p.connection, &id).unwrap();
    assert!(!p.may_send(&book, Some(&id)));
    p.revision = book.find(&p.connection).unwrap().revision;
    let mut q = Requests::default();
    submit(&mut q, &book, &p, "a");
    assert!(q.cards[0].status == Status::Waiting);
    p.save_rule(&mut book).unwrap();
    let new_id = book.find(&p.connection).unwrap().rules[0].id.clone();
    assert_ne!(id, new_id);
    assert!(!p.may_send(&book, Some(&id)));
    assert!(p.may_send(&book, Some(&new_id)));
    book.restrict(&p.connection, |row| row.projects.clear())
        .unwrap();
    assert!(!p.may_send(&book, Some(&new_id)));
    book.save_restrictions(&p.connection).unwrap();
    book.edit(&p.connection, |row| {
        row.projects.insert(p.project.clone());
    })
    .unwrap();
    assert!(book.find(&p.connection).unwrap().rules.is_empty());
}

#[test]
fn a_missing_tool_keeps_its_rule_but_a_changed_definition_ends_it_even_if_restored() {
    let (mut book, mut p) = setup();
    p.tool.input_schema = json!({"fields":[{"a":1,"b":2}]});
    p.marks = json!({"destructiveHint":false,"other":true});
    p.save_rule(&mut book).unwrap();
    let rule = &book.find(&p.connection).unwrap().rules[0];

    let mut other = tests::proposal();
    other.tool.input_schema = json!({"fields":[{"b":2,"a":1}]});
    other.marks = json!({"other":true,"destructiveHint":false});
    assert!(other.matches(rule));
    for part in 0..4 {
        let mut changed = tests::proposal();
        changed.tool.input_schema = p.tool.input_schema.clone();
        changed.marks = p.marks.clone();
        match part {
            0 => changed.tool.name = "delete".into(),
            1 => changed.tool.description = "another".into(),
            2 => changed.tool.input_schema = json!({}),
            _ => changed.marks = Value::Null,
        }
        assert_ne!(fingerprint(&changed.tool, &changed.marks), rule.digest);
        assert!(!changed.matches(rule));
    }
    let requests = Mutex::new(Requests::default());
    other.tool.name = "missing".into();
    check_definition(
        &mut book,
        &requests,
        &p.connection,
        &other.tool,
        &other.marks,
    )
    .unwrap();
    assert!(p.may_send(&book, Some(&book.find(&p.connection).unwrap().rules[0].id)));
    check_definition(&mut book, &requests, &p.connection, &p.tool, &Value::Null).unwrap();
    check_definition(&mut book, &requests, &p.connection, &p.tool, &p.marks).unwrap();
    let mut q = requests.into_inner().unwrap();
    assert!(book.find(&p.connection).unwrap().rules.is_empty());
    assert!(p.current(&book));
    q.insert(p).unwrap();
    let view = q.cards[0].view();
    assert_eq!(view["status"], "waiting");
    assert_eq!(view["toolChanged"], true);
    assert_eq!(view["destructive"], false);
}

#[test]
fn an_uncertain_automatic_call_pauses_only_that_agent_and_only_until_a_fresh_press() {
    let (mut book, p) = setup();
    p.save_rule(&mut book).unwrap();
    let mut q = Requests::default();
    let _live = q.register(true);
    let first = submit(&mut q, &book, &p, "a");
    q.complete(&first, Some(Answer::Uncertain), None, &book)
        .unwrap();
    let retry = submit(&mut q, &book, &p, "a");
    assert!(q.cards[1].repeat && q.cards[1].rule_id.is_none());
    assert!(q.press(&retry, Choice::Always).is_err());
    submit(&mut q, &book, &p, "b");
    assert!(q.cards[2].rule_id.is_some());
    q.press(&retry, Choice::Once).unwrap();
    q.complete(&retry, success(), None, &book).unwrap();
    submit(&mut q, &book, &p, "a");
    assert!(q.cards[3].rule_id.is_some());
}

#[test]
fn history_outlives_tickets_and_is_bounded_per_agent_without_results() {
    let (mut book, p) = setup();
    p.save_rule(&mut book).unwrap();
    let mut q = Requests::default();
    for n in 0..HISTORY_PER_AGENT + 3 {
        let id = submit(&mut q, &book, &p, if n == 0 { "a" } else { "b" });
        q.complete(&id, success(), None, &book).unwrap();
        q.cards.last_mut().unwrap().collected = true;
    }
    let now = Instant::now();
    q.tick(now, now + KEEP);
    assert!(q.cards.is_empty());
    let views = q.views();
    assert_eq!(views.len(), HISTORY_PER_AGENT + 1);
    assert_eq!(views[0]["agentId"], "a");
    assert!(views[0]["arguments"].is_string() && views[0]["answeredMs"].is_number());
    assert!(!json!(views).to_string().contains("private reply"));
}

#[test]
fn changing_one_tool_in_two_projects_preserves_another_call_and_waiting_card() {
    let (mut book, mut p) = setup();
    let mut other = tests::proposal();
    other.connection = p.connection.clone();
    other.tool.name = "archive".into();
    let mut second = other.project.clone();
    second.root_id = "other".into();
    book.edit(&p.connection, |row| {
        row.projects.insert(second.clone());
    })
    .unwrap();
    p.revision = book.find(&p.connection).unwrap().revision;
    other.save_rule(&mut book).unwrap();
    other.project = second;
    other.save_rule(&mut book).unwrap();
    assert_eq!(book.find(&p.connection).unwrap().rules.len(), 2);
    let mut q = Requests::default();
    let _live = q.register(true);
    let first = submit(&mut q, &book, &p, "a");
    submit(&mut q, &book, &p, "b");
    q.press(&first, Choice::Always).unwrap();
    let requests = Mutex::new(q);
    other.tool.description = "new".into();
    check_definition(
        &mut book,
        &requests,
        &p.connection,
        &other.tool,
        &other.marks,
    )
    .unwrap();
    assert!(book.find(&p.connection).unwrap().rules.is_empty());
    let mut q = requests.into_inner().unwrap();
    assert_eq!(q.changed.len(), 2);
    assert!(p.current(&book) && q.cards[0].saving);
    let saved = p.save_after(&mut book, &success(), true);
    q.complete(&first, success(), Some(saved), &book).unwrap();
    assert!(saved && q.cards[0].result.is_some());
    assert!(q.cards[1].status == Status::Waiting);
}

#[test]
fn discarding_an_unread_result_during_a_grant_edit_requires_a_press() {
    let (mut book, p) = setup();
    p.save_rule(&mut book).unwrap();
    let mut other = tests::proposal();
    other.connection = p.connection.clone();
    other.tool.name = "archive".into();
    other.save_rule(&mut book).unwrap();
    let mut q = Requests::default();
    let id = submit(&mut q, &book, &p, "a");
    q.complete(&id, success(), None, &book).unwrap();
    let remove = book.find(&p.connection).unwrap().rules[1].id.clone();
    book.remove_rule(&p.connection, &remove).unwrap();
    assert!(!q.cards[0].proposal.current(&book));
    q.cards[0].withdraw(&mut q.retries);
    assert!(q.cards[0].result.is_none());
    submit(&mut q, &book, &p, "a");
    assert!(q.cards[1].repeat && q.cards[1].status == Status::Waiting);
}

#[test]
fn a_lost_or_downgraded_reply_pauses_the_next_call_even_after_collection() {
    for refused in [false, true] {
        for (delivered, recheck) in [(false, false), (true, false), (true, true)] {
            let (mut book, p) = setup();
            p.save_rule(&mut book).unwrap();
            let mut q = Requests::default();
            let id = submit(&mut q, &book, &p, "agent-a");
            let answer = if refused {
                Some(Answer::Refused(CustomToolResultV1 {
                    text: "invalid".into(),
                }))
            } else {
                success()
            };
            q.complete(&id, answer, None, &book).unwrap();
            let query = Query {
                project: p.project.clone(),
                connection_id: p.connection.clone(),
                action: Action::FinishWrite {
                    caller: p.caller.clone(),
                    ticket: q.cards[0].ticket.clone(),
                },
            };
            let (tx, rx) = tokio::sync::oneshot::channel();
            assert!(matches!(
                q.collect_result(&book, &query, rx),
                Answer::ToolResult(_) | Answer::Refused(_)
            ));
            if delivered {
                tx.send(()).unwrap();
            } else {
                drop(tx);
            }
            if recheck {
                assert!(matches!(
                    q.collect_result(&book, &query, tokio::sync::oneshot::channel().1),
                    Answer::Uncertain
                ));
            }
            let now = Instant::now();
            q.tick(now, now + KEEP);
            assert!(q.cards.is_empty());
            submit(&mut q, &book, &p, "agent-a");
            assert_eq!(q.cards[0].repeat, !delivered || recheck);
            assert_eq!(q.cards[0].rule_id.is_some(), delivered && !recheck);
        }
    }
}

#[test]
fn concurrent_decisions_do_not_promise_another_prompt_when_a_rule_exists() {
    for success_first in [false, true] {
        let (mut book, p) = setup();
        let mut q = Requests::default();
        let _live = q.register(true);
        let a = submit(&mut q, &book, &p, "a");
        let b = submit(&mut q, &book, &p, "b");
        for (id, ok) in [(&a, success_first), (&b, !success_first)] {
            q.press(id, Choice::Always).unwrap();
            let answer = if ok {
                success()
            } else {
                Some(Answer::Refused(CustomToolResultV1 {
                    text: "invalid".into(),
                }))
            };
            let saved = p.save_after(&mut book, &answer, true);
            q.complete(id, answer, Some(saved), &book).unwrap();
        }
        let failed = q.cards[usize::from(success_first)].view();
        assert_eq!(failed["status"], "refused");
        assert!(failed["saved"].is_null());
        submit(&mut q, &book, &p, "b");
        assert!(q.cards[2].rule_id.is_some());
    }
}

#[test]
fn checking_a_collected_ticket_after_expiry_pauses_even_a_later_grant_for_the_requester() {
    for already_allowed in [false, true] {
        let (mut book, p) = setup();
        if already_allowed {
            p.save_rule(&mut book).unwrap();
        }
        let mut q = Requests::default();
        let _live = q.register(true);
        let id = submit(&mut q, &book, &p, "agent-a");
        if !already_allowed {
            q.press(&id, Choice::Once).unwrap();
        }
        q.complete(&id, success(), None, &book).unwrap();
        let query = Query {
            project: p.project.clone(),
            connection_id: p.connection.clone(),
            action: Action::FinishWrite {
                caller: p.caller.clone(),
                ticket: q.cards[0].ticket.clone(),
            },
        };
        let (tx, rx) = tokio::sync::oneshot::channel();
        assert!(matches!(
            q.collect_result(&book, &query, rx),
            Answer::ToolResult(_)
        ));
        tx.send(()).unwrap();
        let now = Instant::now();
        q.tick(now, now + KEEP);
        assert!(q.cards.is_empty());
        assert!(matches!(
            q.collect_result(&book, &query, tokio::sync::oneshot::channel().1),
            Answer::Uncertain
        ));
        if !already_allowed {
            p.save_rule(&mut book).unwrap();
        }
        submit(&mut q, &book, &p, "agent-a");
        submit(&mut q, &book, &p, "agent-b");
        assert!(q.cards[0].repeat && q.cards[0].rule_id.is_none());
        assert!(!q.cards[1].repeat && q.cards[1].rule_id.is_some());
    }
}

#[test]
fn a_restarted_caller_cannot_skip_a_pause_while_its_first_result_is_unread() {
    for sending in [true, false] {
        let (mut book, p) = setup();
        p.save_rule(&mut book).unwrap();
        let mut q = Requests::default();
        let id = submit(&mut q, &book, &p, "agent-a");
        if !sending {
            q.complete(&id, success(), None, &book).unwrap();
        }
        let mut caller = p.caller.clone();
        caller.session.session_id = "resumed".into();
        let query = Query {
            project: p.project.clone(),
            connection_id: p.connection.clone(),
            action: Action::FinishWrite {
                caller: caller.clone(),
                ticket: q.cards[0].ticket.clone(),
            },
        };
        assert!(matches!(
            q.collect_result(&book, &query, tokio::sync::oneshot::channel().1),
            Answer::Uncertain
        ));
        if sending {
            q.complete(&id, success(), None, &book).unwrap();
        }
        assert!(q.cards[0].result.is_some());
        let rule = &book.find(&p.connection).unwrap().rules[0];
        q.propose(Proposal { caller, ..p }, Some(rule)).unwrap();
        assert!(q.cards[1].repeat && q.cards[1].rule_id.is_none());
    }
}

#[test]
fn identical_agents_in_other_logins_never_inherit_a_local_rule_denial_or_ticket() {
    use crate::mail::server;
    let (mut book, mut p) = setup();
    let state = Mail::default();
    for profile in ["Cedar", "Fir"] {
        let grant = server::test_grant(profile, p.project.clone());
        state
            .remote
            .lock()
            .unwrap()
            .insert(grant.server.clone(), Default::default());
        server::edit(&mut book, &p.connection, &grant.key(), Some(grant)).unwrap();
    }
    p.revision = book.find(&p.connection).unwrap().revision;
    assert!(p.save_after(&mut book, &success(), true));
    let rule = book
        .find(&p.connection)
        .unwrap()
        .rule(&p.project, &p.tool.name)
        .unwrap();
    let propose = |profile| {
        let mut request = tests::proposal();
        request.connection = p.connection.clone();
        request.revision = p.revision;
        request.remote = Some(server::fixture(profile));
        assert!(request.current(&book));
        assert!(!request.matches(rule));
        let key = &request.remote.as_ref().unwrap().server;
        let pool = pool(&state, Some(key)).unwrap();
        let mut queue = pool.lock().unwrap();
        let live = queue.register(true);
        let (answer, _) = queue.propose(request, Some(rule)).unwrap();
        (live, answer)
    };
    let (_live, Answer::Pending(ticket)) = propose("Cedar") else {
        panic!("ticket")
    };
    let cedar = server::fixture("Cedar");
    let fir = server::fixture("Fir");
    let query = Query {
        connection_id: p.connection.clone(),
        project: p.project.clone(),
        action: Action::WithdrawWrite {
            caller: p.caller.clone(),
            ticket,
        },
    };
    assert!(matches!(
        cancel_at(&state, &query, Some(&fir.server)),
        Answer::Uncertain
    ));
    assert!(matches!(cancel_at(&state, &query, None), Answer::Uncertain));
    let home = pool(&state, Some(&cedar.server)).unwrap();
    {
        let mut q = home.lock().unwrap();
        let card = &q.cards[0];
        assert!(card.status == Status::Waiting && card.rule_id.is_none());
        let id = card.id.clone();
        assert!(matches!(q.press(&id, Choice::Deny), Ok(Press::Denied)));
    }
    assert!(matches!(propose("Cedar").1, Answer::Declined));
    assert!(matches!(propose("Fir").1, Answer::Pending(_)));
    assert!(p.matches(rule));
}
