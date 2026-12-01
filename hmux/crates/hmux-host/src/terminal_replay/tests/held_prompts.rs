use super::super::held_prompts::{HELD_PROMPTS_DUE_COUNT, HELD_PROMPTS_GRACE};
use super::*;
use crate::local_protocol::AgentInputReason;

fn wait_of(
    projection: &AgentRuntimeStateProjection,
) -> (AgentRuntimeAttention, Option<AgentInputReason>) {
    (projection.attention, projection.input_reason)
}

const HELD_WAIT: (AgentRuntimeAttention, Option<AgentInputReason>) = (
    AgentRuntimeAttention::InputRequired,
    Some(AgentInputReason::HeldPrompts),
);
const NO_WAIT: (AgentRuntimeAttention, Option<AgentInputReason>) =
    (AgentRuntimeAttention::None, None);

/// A provider waiting at its prompt with the person's unsent text on it.
fn draft_at_idle_prompt() -> TerminalReplay {
    let (mut replay, _) = provider_ready_for_agent_prompt();
    replay
        .record_controller_draft_edit(
            ControllerDraftEdit::inserted("xxxxx"),
            ProgramStatusRead::Settled,
        )
        .unwrap();
    replay
}

fn hold(replay: &mut TerminalReplay, text: &[u8]) -> Option<AgentRuntimeStateProjection> {
    replay
        .hold_agent_prompt(AgentPromptKey::of(text), 1_000)
        .unwrap()
}

#[test]
fn prompts_held_past_the_grace_wait_on_the_person_until_the_text_is_cleared() {
    let mut replay = draft_at_idle_prompt();
    let held = hold(&mut replay, b"inbox message 1").expect("the count is published");
    assert_eq!(
        wait_of(&held),
        NO_WAIT,
        "within its grace it is a count only"
    );
    let refused = replay.agent_prompt_admission(&existing_conversation_prompt_target());
    assert_eq!(refused, AgentPromptAdmission::Refused);

    let due = Instant::now() + HELD_PROMPTS_GRACE;
    let raised = replay
        .expire_agent_runtime_state(due)
        .unwrap()
        .expect("the grace is up");
    assert_eq!(wait_of(&raised), HELD_WAIT);
    assert_eq!(raised.activity, AgentRuntimeActivity::Waiting);
    assert_eq!(raised.revision, held.revision + 1);
    assert_eq!(
        raised.held_prompts.map(|held| held.count),
        Some(1),
        "the wait rides beside the count it is about"
    );
    assert!(raised.attention_id.is_some());
    assert_eq!(
        replay.agent_runtime_state.as_ref().map(wait_of),
        Some(NO_WAIT),
        "the observed projection never holds the raised wait"
    );
    assert_eq!(
        replay.agent_prompt_admission(&existing_conversation_prompt_target()),
        refused,
        "admission reads what was observed, as before"
    );
    assert!(
        replay
            .expire_agent_runtime_state(due + HELD_PROMPTS_GRACE)
            .unwrap()
            .is_none(),
        "a raised wait is raised once"
    );

    // A further message keeps the same wait; only its count moves.
    let more = replay
        .hold_agent_prompt_at(
            AgentPromptKey::of(b"inbox message 2"),
            2_000,
            due + HELD_PROMPTS_GRACE,
        )
        .unwrap()
        .unwrap();
    assert_eq!(wait_of(&more), HELD_WAIT);
    assert_eq!(more.attention_id, raised.attention_id);
    assert_eq!(more.held_prompts.map(|held| held.count), Some(2));

    let cleared = replay
        .record_controller_draft_edit(ControllerDraftEdit::Erased(5), ProgramStatusRead::Settled)
        .unwrap()
        .expect("clearing the text releases the prompts");
    assert_eq!(wait_of(&cleared), NO_WAIT);
    assert_eq!(cleared.held_prompts, None);
    assert_eq!(
        replay.agent_prompt_admission(&existing_conversation_prompt_target()),
        AgentPromptAdmission::Eligible
    );
}

#[test]
fn enough_held_prompts_wait_on_the_person_at_once_until_the_text_is_sent() {
    let mut replay = draft_at_idle_prompt();
    for index in 1..HELD_PROMPTS_DUE_COUNT {
        let held = hold(&mut replay, &index.to_be_bytes()).unwrap();
        assert_eq!(wait_of(&held), NO_WAIT, "{index} held is not enough yet");
        assert_eq!(
            hold(&mut replay, &index.to_be_bytes()),
            None,
            "a retry of the same message is not another one"
        );
    }
    let raised = hold(&mut replay, b"one more").expect("the count changed");
    assert_eq!(wait_of(&raised), HELD_WAIT);

    let sent = replay
        .record_controller_submit(SubmitWrite::OrdinaryEnter, ProgramStatusRead::Settled)
        .unwrap()
        .expect("sending the text releases the prompts");
    assert_eq!(wait_of(&sent), NO_WAIT);
    assert_eq!(sent.held_prompts, None);
}

#[test]
fn held_prompts_wait_on_the_person_only_while_the_agent_waits_at_its_prompt() {
    let mut replay = draft_at_idle_prompt();
    hold(&mut replay, b"inbox message").unwrap();
    let working = replay
        .observe_agent_runtime_state(AgentRuntimeObservation::working(
            AgentRuntimeStateSource::ProviderEvent,
        ))
        .unwrap()
        .unwrap();
    assert_eq!(working.activity, AgentRuntimeActivity::Working);
    let due = Instant::now() + HELD_PROMPTS_GRACE;
    assert!(
        replay.expire_agent_runtime_state(due).unwrap().is_none(),
        "while the agent works its messages wait for the turn"
    );
    assert_eq!(replay.agent_runtime_state().map(wait_of), Some(NO_WAIT));

    let waiting = replay
        .observe_agent_runtime_state_at(
            AgentRuntimeObservation::waiting(AgentRuntimeStateSource::ProviderEvent),
            due,
        )
        .unwrap()
        .unwrap();
    assert_eq!(
        wait_of(&waiting),
        HELD_WAIT,
        "the turn ended with the text still holding them"
    );
    assert_eq!(waiting.held_prompts.map(|held| held.count), Some(1));
}

#[test]
fn a_provider_attention_replaces_the_held_prompts_wait_and_a_new_one_follows_it() {
    let mut replay = draft_at_idle_prompt();
    hold(&mut replay, b"inbox message").unwrap();
    let due = Instant::now() + HELD_PROMPTS_GRACE;
    let raised = replay.expire_agent_runtime_state(due).unwrap().unwrap();
    assert_eq!(wait_of(&raised), HELD_WAIT);

    let approval = applied(
        replay
            .apply_agent_state_report_at(
                state_report(
                    AgentRuntimeActivity::Waiting,
                    AgentRuntimeAttention::ApprovalRequired,
                    false,
                ),
                due,
            )
            .unwrap(),
    );
    assert_eq!(
        wait_of(&approval),
        (AgentRuntimeAttention::ApprovalRequired, None),
        "the provider's approval is the person-wait"
    );

    // The approval is answered, the turn goes on and then ends, with the
    // text still at the prompt.
    let answered = applied(
        replay
            .apply_agent_state_report_at(
                state_report(
                    AgentRuntimeActivity::Working,
                    AgentRuntimeAttention::None,
                    false,
                ),
                due,
            )
            .unwrap(),
    );
    assert_eq!(wait_of(&answered), NO_WAIT);
    let ended = applied(
        replay
            .apply_agent_state_report_at(
                state_report(
                    AgentRuntimeActivity::Waiting,
                    AgentRuntimeAttention::None,
                    true,
                ),
                due,
            )
            .unwrap(),
    );
    assert_eq!(wait_of(&ended), HELD_WAIT);
    assert_ne!(
        ended.attention_id, raised.attention_id,
        "a wait raised after another attention is a new one"
    );
}
