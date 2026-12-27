use super::*;

pub(super) fn report(
    hmux: &RealHmux,
    source: &WorkflowSessionGenerationV1,
    activity: hmux_client::AgentRuntimeActivity,
    attention: hmux_client::AgentRuntimeAttention,
    completed: bool,
) {
    report_conversation(hmux, source, activity, attention, completed, None);
}

pub(super) fn compaction(
    hmux: &RealHmux,
    source: &WorkflowSessionGenerationV1,
    phase: hmux_client::AgentCompaction,
) {
    report_state(
        hmux,
        source,
        hmux_client::AgentRuntimeActivity::Waiting,
        hmux_client::AgentRuntimeAttention::None,
        false,
        None,
        Detail {
            compaction: Some(phase),
            ..Detail::default()
        },
    );
}

/// Report state with the conversation identity a real provider tells its Host.
pub(super) fn report_conversation(
    hmux: &RealHmux,
    source: &WorkflowSessionGenerationV1,
    activity: hmux_client::AgentRuntimeActivity,
    attention: hmux_client::AgentRuntimeAttention,
    completed: bool,
    conversation: Option<&str>,
) {
    report_state(
        hmux,
        source,
        activity,
        attention,
        completed,
        conversation,
        Detail::default(),
    );
}

/// Report what a provider's hook reports once it continued from `previous`
/// into `conversation` (Claude's `/clear`), and then that its turn ended.
/// Hook reports are causal, and a continuation must be one.
pub(super) fn report_continued(
    hmux: &RealHmux,
    source: &WorkflowSessionGenerationV1,
    previous: &str,
    conversation: &str,
) {
    for (sequence, continued) in [(1, true), (2, false)] {
        report_state(
            hmux,
            source,
            hmux_client::AgentRuntimeActivity::Waiting,
            hmux_client::AgentRuntimeAttention::None,
            !continued,
            continued.then_some(conversation),
            Detail {
                previous_conversation: continued.then(|| previous.to_owned()),
                causality: Some(hmux_client::AgentStateReportCausality {
                    sequence,
                    work_id: (!continued).then(|| "continued-turn".into()),
                }),
                ..Detail::default()
            },
        );
    }
}

/// Report what a provider's hook reports when its turn ended on an API
/// error: waiting on that error, with why it failed when the hook knows.
pub(super) fn report_turn_failure(
    hmux: &RealHmux,
    source: &WorkflowSessionGenerationV1,
    turn_failure: Option<hmux_client::AgentTurnFailure>,
) {
    report_state(
        hmux,
        source,
        hmux_client::AgentRuntimeActivity::Waiting,
        hmux_client::AgentRuntimeAttention::Error,
        false,
        None,
        Detail {
            turn_failure,
            ..Detail::default()
        },
    );
}

/// Report what the managed Claude hook reports when a turn failed because
/// the account's sign-in expired: waiting for a person at the sign-in gate.
pub(super) fn report_sign_in_gate(hmux: &RealHmux, source: &WorkflowSessionGenerationV1) {
    report_state(
        hmux,
        source,
        hmux_client::AgentRuntimeActivity::Waiting,
        hmux_client::AgentRuntimeAttention::InputRequired,
        false,
        None,
        Detail {
            startup_gate: Some(hmux_client::AgentStartupGate::Login),
            ..Detail::default()
        },
    );
}

/// Report what the managed Claude hook reports of a turn in `conversation`
/// that comes to a permission prompt: at work, and then, once
/// `the_dialog_opened`, waiting for a person to answer `request`.
pub(super) fn report_approval(
    hmux: &RealHmux,
    source: &WorkflowSessionGenerationV1,
    conversation: &str,
    request: hmux_client::AgentApprovalRequest,
    the_dialog_opened: impl FnOnce(),
) {
    let detail = Detail {
        approval_request: Some(request),
        ..Detail::default()
    };
    let attention = hmux_client::AgentRuntimeAttention::ApprovalRequired;
    report_ask(
        hmux,
        source,
        conversation,
        attention,
        detail,
        the_dialog_opened,
    );
}

/// The same of a turn that comes to a question, `request`.
pub(super) fn report_question(
    hmux: &RealHmux,
    source: &WorkflowSessionGenerationV1,
    conversation: &str,
    request: hmux_client::AgentQuestionRequest,
    the_dialog_opened: impl FnOnce(),
) {
    let detail = Detail {
        question_request: Some(request),
        ..Detail::default()
    };
    let attention = hmux_client::AgentRuntimeAttention::InputRequired;
    report_ask(
        hmux,
        source,
        conversation,
        attention,
        detail,
        the_dialog_opened,
    );
}

fn report_ask(
    hmux: &RealHmux,
    source: &WorkflowSessionGenerationV1,
    conversation: &str,
    attention: hmux_client::AgentRuntimeAttention,
    asked: Detail,
    the_dialog_opened: impl FnOnce(),
) {
    let report = |sequence, activity, attention, detail| {
        report_state(
            hmux,
            source,
            activity,
            attention,
            false,
            Some(conversation),
            Detail {
                causality: Some(hmux_client::AgentStateReportCausality {
                    sequence,
                    work_id: Some("turn-1".into()),
                }),
                ..detail
            },
        );
    };
    report(
        1,
        hmux_client::AgentRuntimeActivity::Working,
        hmux_client::AgentRuntimeAttention::None,
        Detail::default(),
    );
    the_dialog_opened();
    report(
        2,
        hmux_client::AgentRuntimeActivity::Waiting,
        attention,
        asked,
    );
}

/// Report what the managed Claude hook reports for background work alone:
/// a subagent's tool call (`working`), or a stop that leaves tasks running
/// (`waiting`).
pub(super) fn report_background_work(
    hmux: &RealHmux,
    source: &WorkflowSessionGenerationV1,
    activity: hmux_client::AgentRuntimeActivity,
) {
    report_state(
        hmux,
        source,
        activity,
        hmux_client::AgentRuntimeAttention::None,
        false,
        None,
        Detail {
            background_work: true,
            ..Detail::default()
        },
    );
}

/// Report what the managed Claude hook reports when a turn ended and Claude
/// lists nothing in flight, only prompts it will submit later.
pub(super) fn report_only_scheduled_work(hmux: &RealHmux, source: &WorkflowSessionGenerationV1) {
    // One turn's begin and end, in the order its hook reports them.
    for (sequence, ended) in [(1, false), (2, true)] {
        report_state(
            hmux,
            source,
            if ended {
                hmux_client::AgentRuntimeActivity::Waiting
            } else {
                hmux_client::AgentRuntimeActivity::Working
            },
            hmux_client::AgentRuntimeAttention::None,
            false,
            None,
            Detail {
                background_work: ended,
                scheduled_only: ended,
                causality: Some(hmux_client::AgentStateReportCausality {
                    sequence,
                    work_id: Some("scheduled-turn".into()),
                }),
                ..Detail::default()
            },
        );
    }
    // The Host publishes it once the turn's end settled.
    await_agent_state(hmux, source, |state| state.scheduled_only);
}

/// Report what the managed Claude hook reports as Claude Code takes up the
/// prompt of `turn`, such as a cron job's, as its reporter's `sequence`th
/// ordered report: its UserPromptSubmit.
pub(super) fn report_prompt_taken_up(
    hmux: &RealHmux,
    source: &WorkflowSessionGenerationV1,
    sequence: u64,
    turn: &str,
) {
    report_state(
        hmux,
        source,
        hmux_client::AgentRuntimeActivity::Working,
        hmux_client::AgentRuntimeAttention::None,
        false,
        None,
        Detail {
            causality: Some(hmux_client::AgentStateReportCausality {
                sequence,
                work_id: Some(turn.into()),
            }),
            ..Detail::default()
        },
    );
}

/// Report the end of that `turn`, and wait until the Host publishes it.
pub(super) fn report_turn_ended(
    hmux: &RealHmux,
    source: &WorkflowSessionGenerationV1,
    sequence: u64,
    turn: &str,
) {
    let waiting = hmux_client::AgentRuntimeActivity::Waiting;
    report_state(
        hmux,
        source,
        waiting,
        hmux_client::AgentRuntimeAttention::None,
        true,
        None,
        Detail {
            causality: Some(hmux_client::AgentStateReportCausality {
                sequence,
                work_id: Some(turn.into()),
            }),
            ..Detail::default()
        },
    );
    await_agent_state(hmux, source, |state| state.activity == waiting);
}

/// Waits up to five seconds until the agent state the Host publishes meets
/// `published`.
pub(super) fn await_agent_state(
    hmux: &RealHmux,
    source: &WorkflowSessionGenerationV1,
    published: impl Fn(&hmux_client::AgentRuntimeStateDescriptor) -> bool,
) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        let observer = hmux_client::LocalSessionObserver::connect(
            &hmux_client::LocalSessionCatalog::new(&hmux.discovery),
            &hmux_client::SessionSelector::new(
                &source.session_id,
                Some(source.workspace_id.clone()),
            ),
            hmux_client::ObserverAttachOptions::default(),
        )
        .unwrap();
        let runtime = observer
            .attachment()
            .initial_snapshot
            .agent_runtime_state
            .clone();
        observer.detach().unwrap();
        if runtime.as_deref().is_some_and(&published) {
            return;
        }
        assert!(std::time::Instant::now() < deadline, "{runtime:?}");
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}

/// What a report says beyond activity and attention.
#[derive(Default)]
struct Detail {
    compaction: Option<hmux_client::AgentCompaction>,
    turn_failure: Option<hmux_client::AgentTurnFailure>,
    startup_gate: Option<hmux_client::AgentStartupGate>,
    approval_request: Option<hmux_client::AgentApprovalRequest>,
    question_request: Option<hmux_client::AgentQuestionRequest>,
    background_work: bool,
    scheduled_only: bool,
    causality: Option<hmux_client::AgentStateReportCausality>,
    previous_conversation: Option<String>,
}

fn report_state(
    hmux: &RealHmux,
    source: &WorkflowSessionGenerationV1,
    activity: hmux_client::AgentRuntimeActivity,
    attention: hmux_client::AgentRuntimeAttention,
    completed: bool,
    conversation: Option<&str>,
    Detail {
        turn_failure,
        compaction,
        startup_gate,
        approval_request,
        question_request,
        background_work,
        scheduled_only,
        causality,
        previous_conversation,
    }: Detail,
) {
    let fence = hmux_client::SessionFence {
        workspace_id: source.workspace_id.clone(),
        session_id: source.session_id.clone(),
        runner_principal: source.runner_principal.clone(),
        runner_instance: source.runner_instance.clone(),
        channel_epoch: source.channel_epoch.parse().unwrap(),
        host_instance_id: source.host_instance_id.clone(),
        terminal_epoch: source.terminal_epoch.clone(),
    };
    hmux_client::ManagedAgentStateReporter::new(
        PathBuf::from(std::env::var_os("DURE_QA_HMUX_RUNTIME").unwrap()),
        &hmux.root,
        hmux_client::ReportWait::Patient,
    )
    .with_discovery_root(&hmux.discovery)
    .report_agent_state_for_fence(
        hmux_client::ManagedAttachRequest::new(&source.session_id, &source.workspace_id).unwrap(),
        hmux_client::AgentStateReport {
            approval_request,
            question_request,
            progress: None,
            identity_only: false,
            activity,
            attention,
            turn_completed: completed,
            // A causal report of a turn's end names that turn.
            turn_completion_id: causality
                .as_ref()
                .filter(|_| completed)
                .and_then(|causality| causality.work_id.clone()),
            causality,
            working_ttl_ms: Some(60_000),
            conversation_identity: conversation.map(|id| {
                hmux_client::ProviderConversationIdentity {
                    provider_id: source.provider_id.as_str().into(),
                    conversation_id: id.into(),
                    previous_conversation_id: previous_conversation.clone(),
                    expected_fence: Some(fence.clone()),
                }
            }),
            expected_observation: None,
            background_work,
            scheduled_only,
            startup_gate,
            turn_failure,
            resolved_startup_gate: None,
            compaction,
        },
        fence,
    )
    .unwrap();
}
