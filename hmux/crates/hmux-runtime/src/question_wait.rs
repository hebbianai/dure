//! The connection of a hook that waits for the person's answers to the
//! question it reported (#2359), on both Hosts.
//!
//! It is no attachment: it gets no terminal, no controller and no place among
//! the subscribers, so an idle Host counts nothing for it. The Host's replay
//! owns the wait (`SessionHost::wait_for_question_answers`); this holds the
//! hook's connection for as long as it lasts, and tells it once how the wait
//! ended. The hook leaving ends the wait, and the session's end drops it.
use crate::{ClientTransport, HOST_BUILD_ID, Result, lock, send_body};
use hmux_host::local_discovery::{ManifestCommon, SessionClass};
use hmux_host::local_protocol::{
    AGENT_QUESTION_WAIT_CAPABILITY, AgentQuestionWaitOutcome, AgentQuestionWaitResult,
    AgentRuntimeStateProjection, AttachMode, AuthorizationPosture, FrameBody, FrameCodec,
    FrameLimits, Hello, HelloAck, LifecycleState, NoAnswerReason, ProtocolVersion, SessionFence,
};
use hmux_host::session_host::SessionHost;
use hmux_runtime_contract::TERMINAL_ATTENTION_ANSWERS_INPUT_CAPABILITY;
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

/// What a Host lists that takes a person's answers for a waiting hook.
pub(crate) const HOST_CAPABILITIES: [&str; 2] = [
    AGENT_QUESTION_WAIT_CAPABILITY,
    TERMINAL_ATTENTION_ANSWERS_INPUT_CAPABILITY,
];

/// For the hook's one request after the handshake, and for it to leave once
/// it has the outcome.
const HOOK_TIMEOUT: Duration = Duration::from_secs(3);

/// The Host state a wait belongs to.
pub(crate) trait WaitedHost {
    fn fence(&self) -> &SessionFence;

    /// Runs `change` under the Host lock and publishes the projection it
    /// returns, as every other change of it is.
    fn change<T>(
        &self,
        change: impl FnOnce(&mut SessionHost) -> (T, Option<AgentRuntimeStateProjection>),
    ) -> Result<T>;
}

#[cfg(unix)]
impl WaitedHost for crate::ServerState {
    fn fence(&self) -> &SessionFence {
        &self.fence
    }

    fn change<T>(
        &self,
        change: impl FnOnce(&mut SessionHost) -> (T, Option<AgentRuntimeStateProjection>),
    ) -> Result<T> {
        let mut host = lock(&self.host)?;
        let (changed, projection) = change(&mut host);
        if let Some(projection) = projection {
            self.broadcast_after_host(host, vec![FrameBody::AgentRuntimeState(projection)]);
        }
        Ok(changed)
    }
}

#[cfg(windows)]
impl WaitedHost for crate::WindowsServerState {
    fn fence(&self) -> &SessionFence {
        &self.fence
    }

    fn change<T>(
        &self,
        change: impl FnOnce(&mut SessionHost) -> (T, Option<AgentRuntimeStateProjection>),
    ) -> Result<T> {
        let mut host = lock(&self.host)?;
        let (changed, projection) = change(&mut host);
        drop(host);
        if let Some(projection) = projection {
            self.broadcast_control(FrameBody::AgentRuntimeState(projection));
        }
        Ok(changed)
    }
}

/// Whether this client waits for answers and does nothing else. Any other
/// client is served as before.
pub(crate) fn is_requested(common: &ManifestCommon, hello: &Hello) -> bool {
    hello.requested_mode == AttachMode::Observer
        && common.lists_capability(AGENT_QUESTION_WAIT_CAPABILITY)
        && hello
            .requested_capabilities
            .iter()
            .any(|requested| requested == AGENT_QUESTION_WAIT_CAPABILITY)
}

/// Serves the wait of a hook whose authorization the caller checked, until it
/// has its outcome or leaves.
pub(crate) fn serve(
    state: &impl WaitedHost,
    common: &ManifestCommon,
    selected_version: ProtocolVersion,
    mut transport: ClientTransport,
) -> Result<()> {
    let codec = FrameCodec::new(FrameLimits::default());
    let writer = transport.writer();
    let ack = state.change(|host| {
        (
            hello_ack(host, state.fence(), common, selected_version),
            None,
        )
    })?;
    send_body(&codec, &writer, 1, FrameBody::HelloAck(ack))?;
    transport.reader().wait_readable(Some(HOOK_TIMEOUT))?;
    let request = transport
        .reader()
        .read_frame(&codec)?
        .ok_or("the hook left before it asked for its answers")?
        .into_valid()?;
    let FrameBody::AgentQuestionWait(request) = request.body else {
        return Err("a waiting hook sends nothing but its wait".into());
    };

    let fence = state.fence();
    let wait = state.change(|host| {
        match host.wait_for_question_answers(fence, request.source_sequence) {
            Ok(Ok((wait, projection))) => (Ok(wait), projection),
            Ok(Err(reason)) => (Err(reason), None),
            // The session ended meanwhile.
            Err(_) => (Err(NoAnswerReason::QuestionClosed), None),
        }
    })?;
    let request_id = request.request_id;
    let result = move |outcome| {
        FrameBody::AgentQuestionWaitResult(AgentQuestionWaitResult {
            request_id,
            outcome,
        })
    };
    let wait = match wait {
        Ok(wait) => wait,
        Err(reason) => {
            let refused = AgentQuestionWaitOutcome::NotAnswered { reason };
            send_body(&codec, &writer, 2, result(refused))?;
            let _ = transport.reader().wait_readable(Some(HOOK_TIMEOUT));
            return Ok(());
        }
    };

    let id = wait.id;
    let interrupt = transport.interrupt_handle();
    let (left, has_left) = mpsc::channel::<()>();
    let outcome = thread::Builder::new()
        .name("question-answers".into())
        .spawn(move || {
            let outcome = wait
                .outcome
                .recv()
                .unwrap_or(AgentQuestionWaitOutcome::NotAnswered {
                    reason: NoAnswerReason::QuestionClosed,
                });
            // It may have left.
            let _ = send_body(&codec, &writer, 2, result(outcome));
            // It leaves once it has read that. The read below ends with it, or
            // with this interrupt.
            if has_left.recv_timeout(HOOK_TIMEOUT) == Err(mpsc::RecvTimeoutError::Timeout) {
                interrupt.interrupt();
            }
        });
    if outcome.is_ok() {
        // The hook says nothing more, so this ends as it leaves.
        let _ = transport.reader().wait_readable(None);
    }
    drop(left);
    state.change(|host| ((), host.stop_question_wait(fence, id).ok().flatten()))?;
    outcome?
        .join()
        .map_err(|_| "the thread that waits for the answers panicked".into())
}

fn hello_ack(
    host: &SessionHost,
    fence: &SessionFence,
    common: &ManifestCommon,
    selected_version: ProtocolVersion,
) -> HelloAck {
    HelloAck {
        selected_version,
        selected_capabilities: vec![AGENT_QUESTION_WAIT_CAPABILITY.into()],
        actual_fence: fence.clone(),
        host_build_version: HOST_BUILD_ID.into(),
        lifecycle: LifecycleState::Observing,
        host_process: common.host_process.clone(),
        provider_process: host.provider_process().cloned(),
        earliest_retained_output_seq: host.earliest_retained_output_seq(),
        current_output_seq: host.current_output_seq(),
        controller_generation: host.controller_generation(),
        authorization_posture: match common.session_class {
            SessionClass::Managed => AuthorizationPosture::DaemonAuthorizedObserver,
            SessionClass::Standalone => AuthorizationPosture::StandaloneLocalOwner,
        },
    }
}
