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
            resets_at,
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
    std::thread::sleep(Duration::from_millis(200));
    assert!(
        !fixture.received_prompt.exists(),
        "a held message must not reach the provider"
    );

    send_wake("after the reset", Some(unix_ms_now() - 1)).expect("a passed reset holds nothing");
    consumed("after the reset");
    stop_at_limit();
    send_wake("reset unknown", None).expect("an unknown reset holds nothing");
    consumed("reset unknown");
    stop_at_limit();

    let connection = fixture
        .created
        .session()
        .connect_with_options(TerminalSurfaceAttachment::connection_options(
            TerminalSurfaceAccess::Writer,
            None,
        ))
        .unwrap();
    let mut agent = TerminalSurfaceAttachment::from_connection(connection).unwrap();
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
