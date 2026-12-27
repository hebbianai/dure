//! A provider whose last turn stopped at its usage or rate limit runs nothing
//! until its conversation continues. A message from another agent whose
//! sender knows when the limit resets is held until then, so it is not spent
//! on a turn that would stop the same way; everything else is written as
//! before.

use super::*;

fn unix_ms_now() -> u64 {
    u64::try_from(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis(),
    )
    .unwrap()
}

/// Before the reset its sender declared, an inbox wake is held with its own
/// reason and nothing written. Once that reset has passed, the same wake is
/// written; so is one whose sender does not know the reset, and a guarded
/// `dure send`, which never declares a hold.
#[test]
fn a_provider_limit_holds_an_agent_message_only_until_its_known_reset() {
    let fixture = UnixAgentPromptFixture::new("provider-limit");
    let conversation_id = "conversation-provider-limit";
    let expected = ProviderConversationIdentitySeed::new("codex", conversation_id).unwrap();
    // The provider takes the last prompt up and stops at its limit again.
    let stop_at_limit = || {
        for (activity, attention, turn_failure) in [
            (
                hmux_client::AgentRuntimeActivity::Working,
                hmux_client::AgentRuntimeAttention::None,
                None,
            ),
            (
                hmux_client::AgentRuntimeActivity::Waiting,
                hmux_client::AgentRuntimeAttention::Error,
                Some(hmux_client::AgentTurnFailure::RateLimit),
            ),
        ] {
            assert_eq!(
                fixture.report(AgentStateReport {
                    activity,
                    attention,
                    turn_failure,
                    working_ttl_ms: turn_failure.is_none().then_some(30_000),
                    ..fixture.waiting_report(Some(conversation_id))
                }),
                AgentStateReportOutcome::Applied
            );
        }
    };
    let send_wake = |prompt: &str, resets_at: Option<u64>| {
        let mut wake = fixture.surface();
        let outcome = wake.send_existing_agent_message_confirmed(
            prompt.into(),
            &expected,
            false,
            resets_at,
            None,
            Duration::from_secs(3),
        );
        wake.detach().unwrap();
        outcome
    };
    let consumed = |prompt: &str| {
        wait_for_screen_text(
            fixture.created.session(),
            &[&format!("AGENT_PROMPT_CONSUMED:{prompt}")],
        );
    };

    fixture.report_waiting(conversation_id);
    stop_at_limit();
    let held = send_wake("before the reset", Some(unix_ms_now() + 3_600_000))
        .expect_err("a known limit holds the wake");
    assert_eq!(held.code(), "hmux_input_held_at_limit");
    assert_eq!(held.delivery_state(), "not_written");

    send_wake("after the reset", Some(unix_ms_now() - 1)).expect("a passed reset holds nothing");
    consumed("after the reset");
    stop_at_limit();
    send_wake("reset unknown", None).expect("an unknown reset holds nothing");
    consumed("reset unknown");
    stop_at_limit();

    let mut agent = fixture.writer();
    agent
        .send_draft_guarded_command_input_confirmed(
            "lane report".into(),
            true,
            Duration::from_secs(1),
            Duration::from_secs(5),
        )
        .expect("a guarded send declares no hold and is written as before");
    agent.detach().unwrap();
    consumed("lane report");
    assert_eq!(
        std::fs::read_to_string(&fixture.received_prompt).unwrap(),
        "after the reset\nreset unknown\nlane report\n",
        "only the held wake was kept from the provider"
    );
    fixture.stop("provider-limit");
}

/// A person signs in to another account at the limit. The confirmation the
/// provider leaves open takes the next Enter, so every client reads it as the
/// terminal dialog it is, and a prompt is refused with nothing written. Their
/// Enter closes it, the same limit stands again, and the message a limit held
/// before the sign-in goes through.
#[test]
fn a_sign_in_at_a_limit_shows_its_confirmation_until_it_is_answered() {
    let fixture = UnixAgentPromptFixture::new("sign-in-at-limit");
    let conversation_id = "conversation-sign-in-at-limit";
    let expected = ProviderConversationIdentitySeed::new("codex", conversation_id).unwrap();
    let descriptor = fixture.created.session().descriptor();
    let shown = || {
        super::background_work::observe(&fixture.discovery_root, descriptor)
            .agent_runtime_state
            .unwrap()
    };
    let send = |prompt: &str| {
        let mut agent = fixture.surface();
        let outcome = agent.send_existing_agent_message_confirmed(
            prompt.into(),
            &expected,
            false,
            Some(unix_ms_now() + 3_600_000),
            None,
            Duration::from_secs(3),
        );
        agent.detach().unwrap();
        outcome
    };
    let enter = || {
        let mut person = fixture.writer();
        person
            .send_key_confirmed(
                "Enter".into(),
                "Enter".into(),
                0,
                false,
                Duration::from_secs(3),
            )
            .unwrap();
        person.detach().unwrap();
    };

    fixture.report_waiting(conversation_id);
    assert_eq!(
        fixture.report(AgentStateReport {
            attention: hmux_client::AgentRuntimeAttention::Error,
            turn_failure: Some(hmux_client::AgentTurnFailure::UsageLimit),
            ..fixture.waiting_report(Some(conversation_id))
        }),
        AgentStateReportOutcome::Applied
    );
    let limit = shown();
    assert_eq!(limit.attention, hmux_client::AgentRuntimeAttention::Error);

    // The Enter that ran the sign-in, then the provider's word that it passed.
    enter();
    assert_eq!(
        fixture.report(AgentStateReport {
            resolved_startup_gate: Some(hmux_client::AgentStartupGate::Login),
            compacting: None,
            compaction_pending: false,
            ..fixture.waiting_report(Some(conversation_id))
        }),
        AgentStateReportOutcome::Applied
    );
    let confirmation = shown();
    assert_eq!(
        confirmation.attention,
        hmux_client::AgentRuntimeAttention::InputRequired
    );
    assert_eq!(
        confirmation.input_reason,
        Some(hmux_client::AgentInputReason::TerminalDialog)
    );
    assert_ne!(confirmation.attention_id, limit.attention_id);
    let refused = send("too early").expect_err("the confirmation would take the text");
    assert_eq!(refused.delivery_state(), "not_written");

    enter();
    let deadline = Instant::now() + Duration::from_secs(10);
    let back = loop {
        let state = shown();
        if state.input_reason.is_none() {
            break state;
        }
        assert!(Instant::now() < deadline, "the answer never settled");
        std::thread::sleep(Duration::from_millis(100));
    };
    assert_eq!(back.attention, hmux_client::AgentRuntimeAttention::Error);
    assert_eq!(back.attention_id, limit.attention_id);
    assert_eq!(back.turn_failure, limit.turn_failure);
    send("on the other account").expect("the person's sign-in ended the hold");
    wait_for_screen_text(
        fixture.created.session(),
        &["AGENT_PROMPT_CONSUMED:on the other account"],
    );
    fixture.stop("sign-in-at-limit");
}
