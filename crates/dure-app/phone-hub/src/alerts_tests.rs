use super::*;

fn approval() -> Occasion {
    Occasion::Approval { answer: None }
}

fn finished() -> Occasion {
    Occasion::TurnFinished { reply: None }
}

fn notice() -> Occasion {
    Occasion::Notice("n.0123456789abcdef".to_string().try_into().unwrap())
}

/// The rules, row by row, as the desktop holds a push back today
/// (`agentAttentionNotifier.ts`, `NOTIFICATION_POLICY`).
#[test]
fn the_rules_hold_back_what_the_desktop_holds_back() {
    let muted = AgentFacts {
        muted: true,
        ..AgentFacts::default()
    };
    let worker = AgentFacts {
        dispatched_worker: true,
        ..AgentFacts::default()
    };
    let managed = AgentFacts {
        managed: true,
        ..AgentFacts::default()
    };
    let off = AlertRules {
        agent_messages: true,
        ..AlertRules::default()
    };
    let on = AlertRules {
        managed_agent_done: true,
        agent_messages: true,
    };
    let rows = [
        (approval(), [Some(Held::Muted), None, None]),
        (
            Occasion::Question,
            [Some(Held::Muted), Some(Held::DispatchedWorker), None],
        ),
        (Occasion::SignIn, [Some(Held::Muted), None, None]),
        // A worker's and a managed agent's notices reach the person, as on
        // the desktop (`agentAttentionNotifier.ts`, `notify`).
        (notice(), [Some(Held::Muted), None, None]),
        (
            finished(),
            [
                Some(Held::Muted),
                Some(Held::DispatchedWorker),
                Some(Held::ManagedAgent),
            ],
        ),
    ];
    for (occasion, [when_muted, when_worker, when_managed]) in rows {
        assert_eq!(
            held_by_rules(&occasion, muted, off),
            when_muted,
            "{occasion:?}"
        );
        assert_eq!(
            held_by_rules(&occasion, worker, off),
            when_worker,
            "{occasion:?}"
        );
        assert_eq!(
            held_by_rules(&occasion, managed, off),
            when_managed,
            "{occasion:?}"
        );
        assert_eq!(held_by_rules(&occasion, AgentFacts::default(), off), None);
    }
    assert_eq!(
        held_by_rules(&finished(), managed, on),
        None,
        "the person turned it on"
    );
    assert_eq!(
        held_by_rules(&finished(), muted, on),
        Some(Held::Muted),
        "a mute holds whatever the rule"
    );
    // Messages from agents off holds every agent's notice, and nothing else.
    let messages_off = AlertRules::default();
    assert_eq!(
        held_by_rules(&notice(), AgentFacts::default(), messages_off),
        Some(Held::MessagesOff)
    );
    for occasion in [approval(), Occasion::Question, Occasion::SignIn] {
        assert_eq!(
            held_by_rules(&occasion, AgentFacts::default(), messages_off),
            None
        );
    }
}

/// What the desktop asks the hub to send goes out as it asked.
#[test]
fn the_screens_event_is_sent_as_it_came() {
    for event in [
        serde_json::json!({
            "kind": "approval", "eventId": "hmux:s:7:attention:attention-3", "sessionId": "managed_1",
            "approval": { "attentionId": "attention-3", "terminalEpoch": "7" },
        }),
        serde_json::json!({ "kind": "input", "eventId": "hmux:s:7:attention:attention-4", "sessionId": "managed_1" }),
        serde_json::json!({
            "kind": "done", "eventId": "hmux:s:7:turn:2", "sessionId": "managed_1",
            "reply": { "terminalEpoch": "7" },
        }),
        serde_json::json!({ "kind": "done", "eventId": "chat:agent-1:e:turn:2" }),
    ] {
        let pushed: PushEvent = serde_json::from_value(event.clone()).unwrap();
        let alert = Alert::from_screen(&pushed, Some("claude".into())).unwrap();
        assert_eq!(alert.provider(), event.get("sessionId").map(|_| "claude"));
        assert_eq!(serde_json::to_value(alert.push_event()).unwrap(), event);
    }
}

/// A notice goes out as kind `message`, naming the notice and nothing the
/// phone could answer.
#[test]
fn a_notice_is_sent_as_a_message_that_names_it() {
    let alert = Alert {
        event_id: "notify:n.1".into(),
        about: Some(Subject {
            key: "managed_1".to_string().try_into().unwrap(),
            provider: Some("claude".into()),
        }),
        occasion: notice(),
    };
    assert_eq!(
        serde_json::to_value(alert.push_event()).unwrap(),
        serde_json::json!({
            "kind": "message",
            "eventId": "notify:n.1",
            "sessionId": "managed_1",
            "notice": "n.0123456789abcdef",
        })
    );
}
