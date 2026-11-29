//! A provider whose last turn stopped at its usage or rate limit runs nothing
//! until its conversation continues. The Host holds messages from other
//! agents meanwhile, so none is spent on a turn that would stop the same way,
//! while the person's own prompt still continues the conversation.

use super::*;

/// Messages from other agents are held with their own reason and nothing
/// written: an inbox wake's agent message, and a guarded send, which fails at
/// once instead of waiting out its draft budget. The person's prompt, which
/// does not declare itself an agent message, starts the next turn; once that
/// turn settles, the held wake is written when its sender tries again.
#[test]
fn a_provider_limit_holds_agent_messages_until_the_conversation_continues() {
    let fixture = UnixAgentPromptFixture::new("provider-limit");
    let conversation_id = "conversation-provider-limit";
    fixture.report_waiting(conversation_id);
    assert_eq!(
        fixture.report(AgentStateReport {
            attention: hmux_client::AgentRuntimeAttention::Error,
            turn_failure: Some(hmux_client::AgentTurnFailure::RateLimit),
            ..fixture.waiting_report(Some(conversation_id))
        }),
        AgentStateReportOutcome::Applied
    );
    let expected = ProviderConversationIdentitySeed::new("codex", conversation_id).unwrap();
    let send_wake = || {
        let mut wake = fixture.surface();
        let outcome = wake.send_existing_agent_message_confirmed(
            "inbox wake".into(),
            &expected,
            Duration::from_secs(3),
        );
        wake.detach().unwrap();
        outcome
    };

    let held = send_wake().expect_err("the limit holds an agent message");
    assert_eq!(held.code(), "hmux_input_held_at_limit");
    assert_eq!(held.delivery_state(), "not_written");

    let connection = fixture
        .created
        .session()
        .connect_with_options(TerminalSurfaceAttachment::connection_options(
            TerminalSurfaceAccess::Writer,
            None,
        ))
        .unwrap();
    let mut agent = TerminalSurfaceAttachment::from_connection(connection).unwrap();
    let started = Instant::now();
    let refused = agent
        .send_draft_guarded_command_input_confirmed(
            "lane report".into(),
            true,
            Duration::from_secs(5),
            Duration::from_secs(10),
        )
        .expect_err("the limit holds a guarded send");
    assert_eq!(refused.code(), "hmux_input_held_at_limit");
    assert_eq!(refused.delivery_state(), "not_written");
    assert!(
        started.elapsed() < Duration::from_secs(4),
        "a guarded send waited out its draft budget at a limit"
    );
    agent.detach().unwrap();
    std::thread::sleep(Duration::from_millis(200));
    assert!(
        !fixture.received_prompt.exists(),
        "a held message must not reach the provider"
    );

    let mut person = fixture.surface();
    person
        .send_existing_agent_prompt_confirmed(
            "continue".into(),
            &expected,
            false,
            Duration::from_secs(3),
        )
        .expect("the person's own prompt is never held");
    person.detach().unwrap();
    wait_for_screen_text(
        fixture.created.session(),
        &["AGENT_PROMPT_CONSUMED:continue"],
    );
    assert_eq!(
        fixture.report(AgentStateReport {
            activity: hmux_client::AgentRuntimeActivity::Working,
            working_ttl_ms: Some(30_000),
            ..fixture.waiting_report(Some(conversation_id))
        }),
        AgentStateReportOutcome::Applied
    );
    fixture.report_waiting(conversation_id);

    send_wake().expect("the wake is written once the conversation continued");
    wait_for_screen_text(
        fixture.created.session(),
        &["AGENT_PROMPT_CONSUMED:inbox wake"],
    );
    assert_eq!(
        std::fs::read_to_string(&fixture.received_prompt).unwrap(),
        "continue\ninbox wake\n",
        "only the person's prompt and the retried wake reached the provider"
    );
    fixture.stop("provider-limit");
}
