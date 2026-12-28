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
            AgentPromptKey::of(b"inbox message 2").into(),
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

/// An inbox wake whose sender counted `count` distinct messages behind it,
/// all from one Agent.
fn hold_counted(
    replay: &mut TerminalReplay,
    text: &[u8],
    count: u64,
) -> Option<AgentRuntimeStateProjection> {
    let lead = crate::local_protocol::HeldMessageSender {
        agent_id: Some("agent-lead".into()),
        label: None,
        decision_answer: false,
        messages: count,
    };
    replay
        .hold_agent_prompt(
            HeldAgentPrompt {
                key: AgentPromptKey::of(text),
                awaiting_editor: false,
                messages: Some(HeldMessages {
                    count,
                    senders: vec![lead],
                }),
            },
            1_000,
        )
        .unwrap()
}

#[test]
fn repeats_of_one_message_never_raise_the_wait_but_as_many_distinct_messages_do() {
    let mut replay = draft_at_idle_prompt();
    // One sender sends the same message again and again. Each wake reads
    // differently, as a digest of the growing backlog does, but the sender
    // counts one distinct message behind every one of them.
    let first = hold_counted(&mut replay, b"wake 1", 1).expect("the count is published");
    assert_eq!(first.held_prompts.map(|held| held.count), Some(1));
    for attempt in 2..=HELD_PROMPTS_DUE_COUNT {
        assert_eq!(
            hold_counted(&mut replay, &attempt.to_be_bytes(), 1),
            None,
            "repeat {attempt} is still one message"
        );
    }
    assert_eq!(
        replay.agent_runtime_state.as_ref().map(wait_of),
        Some(NO_WAIT),
        "five copies of one message are not five messages"
    );

    for count in 2..HELD_PROMPTS_DUE_COUNT {
        let held = hold_counted(&mut replay, &(100 + count).to_be_bytes(), count)
            .expect("a new distinct message is published");
        assert_eq!(
            wait_of(&held),
            NO_WAIT,
            "{count} distinct are not enough yet"
        );
    }
    let raised =
        hold_counted(&mut replay, b"the fifth", HELD_PROMPTS_DUE_COUNT).expect("the count changed");
    assert_eq!(wait_of(&raised), HELD_WAIT);
    let held = raised.held_prompts.unwrap();
    assert_eq!(held.count, HELD_PROMPTS_DUE_COUNT);
    assert_eq!(
        held.senders
            .iter()
            .map(|sender| sender.agent_id.as_deref())
            .collect::<Vec<_>>(),
        vec![Some("agent-lead")]
    );
}

#[test]
fn a_smaller_count_from_an_earlier_claim_never_lowers_the_count_or_ends_the_wait() {
    let mut replay = draft_at_idle_prompt();
    let mut raised = None;
    for count in 1..=HELD_PROMPTS_DUE_COUNT {
        raised = hold_counted(&mut replay, &count.to_be_bytes(), count);
    }
    let raised = raised.expect("the fifth distinct message is published");
    assert_eq!(wait_of(&raised), HELD_WAIT);

    // M1's retry was claimed while M5's wake was still on its way, so its
    // sender counted four. Nothing can be acknowledged while the text
    // stands, so that is an older view, not fewer messages.
    assert_eq!(
        hold_counted(&mut replay, &1_u64.to_be_bytes(), 4),
        None,
        "a smaller count changes nothing"
    );
    assert_eq!(
        replay
            .agent_runtime_state
            .as_ref()
            .and_then(|state| state.held_prompts.as_ref())
            .map(|held| held.count),
        Some(5)
    );
    // The wait stands: the next message moves the count under the same
    // attention, so nobody is notified twice.
    let more = hold_counted(&mut replay, b"the sixth", 6).expect("the count moved");
    assert_eq!(wait_of(&more), HELD_WAIT);
    assert_eq!(more.attention_id, raised.attention_id);
    assert_eq!(more.held_prompts.map(|held| held.count), Some(6));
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

#[test]
fn waiting_for_qwens_editor_counts_messages_without_raising_a_person_wait() {
    let mut replay = super::paste_submit::ready("qwen-code", 100, false);
    let start = Instant::now();
    for n in 1..=HELD_PROMPTS_DUE_COUNT {
        let held = replay
            .hold_agent_prompt_at(
                HeldAgentPrompt {
                    key: AgentPromptKey::of(&n.to_be_bytes()),
                    messages: None,
                    awaiting_editor: true,
                },
                1000,
                start,
            )
            .unwrap()
            .unwrap();
        assert_eq!(wait_of(&held), NO_WAIT);
        assert_eq!(held.held_prompts.unwrap().count, n);
    }
    replay
        .expire_agent_runtime_state(start + HELD_PROMPTS_GRACE)
        .unwrap();
    let state = replay.agent_runtime_state().unwrap();
    assert_eq!(wait_of(state), NO_WAIT);
    // A refusal unrelated to the editor must not inherit the paste's hold.
    assert!(
        replay
            .hold_agent_prompt(AgentPromptKey::of(b"unrelated"), 2000)
            .unwrap()
            .is_none()
    );
    assert!(!replay.input_reserved_for_person());
    assert!(!replay.unsent_text_holds_prompts());
}
