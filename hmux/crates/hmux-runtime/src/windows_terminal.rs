use hmux_host::local_protocol::{
    AGENT_PROMPT_WHILE_WORKING_CAPABILITY, PROCESS_OBSERVED_AGENT_PROMPT_CAPABILITY,
    AgentPromptCapabilitySelection,
    OperationReceiptReason, SessionFence,
};
use hmux_host::session_host::SessionHost;
use hmux_host::terminal_replay::{ViewProjection, WheelIntentRoute, WheelPtySink};
use hmux_runtime_contract::{
    TERMINAL_INPUT_INTENT_CAPABILITY, TERMINAL_STATE_BASE_PROTOCOL_MINOR,
    TERMINAL_VIEWPORT_MULTIPART_CAPABILITY, selected_terminal_base_protocol_minor,
    terminal_viewport_multipart_permitted, terminal_viewport_wheel_permitted,
};
use terminal_state_protocol::{
    InputRefusalReason, ResizeAppliedToTerminal, ResizeFailed, ResizeFailureReason, ResizeReceipt,
    ResizeRefusalReason, ResizeRefused, TerminalStateRecord, WheelAppliedToViewport, WheelFailed,
    WheelFailureReason, WheelReceipt, WheelRefusalReason, WheelRefused, WheelWrittenToPty,
    resize_receipt, terminal_state_record, viewport_intent, wheel_receipt,
};

use crate::structured_upstream::{IngressPermissions, StructuredUpstream, decode_upstream};
use crate::windows_terminal_encoding::{
    StructuredRecordEncodingError, prepare_structured_record,
};
use crate::Result;

pub(crate) struct WindowsTerminalSurface {
    projection: ViewProjection,
    base_protocol_minor: u8,
    viewport_multipart: bool,
    input: bool,
    input_actor: Option<hmux_host::local_protocol::InputActor>,
    wheel: bool,
    history_find: bool,
    agent_prompt: Option<AgentPromptCapabilitySelection>,
    process_observed_agent_prompt: bool,
    agent_prompt_while_working: bool,
    draft_guarded_input: hmux_runtime_contract::DraftGuardedInput,
    attention_response_input: hmux_runtime_contract::AttentionResponseInput,
    draft_resolution_input: bool,
}

impl WindowsTerminalSurface {
    pub(crate) fn attach(
        host: &mut SessionHost,
        fence: &SessionFence,
        selected_capabilities: &[String],
        agent_prompt: Option<AgentPromptCapabilitySelection>,
    ) -> Result<(Self, Vec<Vec<u8>>)> {
        let base_protocol_minor =
            selected_terminal_base_protocol_minor(selected_capabilities)
                .unwrap_or(TERMINAL_STATE_BASE_PROTOCOL_MINOR);
        let viewport_multipart =
            terminal_viewport_multipart_permitted(selected_capabilities);
        let input = selected_capabilities
            .iter()
            .any(|capability| capability == TERMINAL_INPUT_INTENT_CAPABILITY);
        let wheel = terminal_viewport_wheel_permitted(selected_capabilities);
        let history_find =
            hmux_runtime_contract::terminal_history_find_permitted(selected_capabilities);
        let process_observed_agent_prompt = selected_capabilities
            .iter()
            .any(|capability| capability == PROCESS_OBSERVED_AGENT_PROMPT_CAPABILITY);
        let agent_prompt_while_working = selected_capabilities
            .iter()
            .any(|capability| capability == AGENT_PROMPT_WHILE_WORKING_CAPABILITY);
        let draft_guarded_input =
            hmux_runtime_contract::DraftGuardedInput::selected(selected_capabilities);
        let attention_response_input =
            hmux_runtime_contract::AttentionResponseInput::selected(selected_capabilities);
        let draft_resolution_input =
            hmux_runtime_contract::terminal_draft_resolution_input_permitted(
                selected_capabilities,
            );
        let mut projection = host.attach_view_projection(fence)?;
        if hmux_runtime_contract::terminal_exit_tail_permitted(selected_capabilities) {
            projection.request_exit_tail();
        }
        let mut surface = Self {
            projection,
            base_protocol_minor,
            viewport_multipart,
            input,
            input_actor: None,
            wheel,
            history_find,
            agent_prompt,
            process_observed_agent_prompt,
            agent_prompt_while_working,
            draft_guarded_input,
            attention_response_input,
            draft_resolution_input,
        };
        let records = surface
            .capture(host, fence)?
            .ok_or("terminal viewport attach did not produce an initial frame")?;
        Ok((surface, records))
    }

    pub(crate) fn with_input_actor(
        mut self,
        input_actor: Option<hmux_host::local_protocol::InputActor>,
    ) -> Self {
        self.input_actor = input_actor;
        self
    }

    pub(crate) fn prepare_exit(&mut self) -> bool {
        self.projection.prepare_exit()
    }

    pub(crate) fn capture(
        &mut self,
        host: &mut SessionHost,
        fence: &SessionFence,
    ) -> Result<Option<Vec<Vec<u8>>>> {
        // An active find follows new output; a failed refresh keeps the
        // previous answer and still publishes the frame.
        if let Err(error) = host.refresh_view_find(fence, &mut self.projection) {
            eprintln!("hmux-runtime: kept the previous terminal find answer: {error}");
        }
        let Some(frame) = host.capture_latest_viewport_frame(fence, &mut self.projection)? else {
            return Ok(None);
        };
        let record = frame.finish()?;
        Ok(Some(prepare_records(
            record,
            self.base_protocol_minor,
            self.viewport_multipart,
        )?))
    }

    pub(crate) fn detach(
        &mut self,
        host: &mut SessionHost,
        fence: &SessionFence,
    ) -> Result<()> {
        host.detach_view_projection(fence, &mut self.projection)?;
        Ok(())
    }

    pub(crate) fn set_viewport_rows(
        &mut self,
        host: &mut SessionHost,
        fence: &SessionFence,
        rows: u16,
    ) -> Result<bool> {
        Ok(host.set_view_projection_rows(fence, &mut self.projection, rows)?)
    }

    pub(crate) fn apply_viewport(
        &mut self,
        host: &mut SessionHost,
        fence: &SessionFence,
        record: &terminal_state_protocol::DecodedRecord,
    ) -> Result<hmux_host::terminal_replay::ViewportIntentApplication> {
        Ok(host.route_viewport_intent(
            fence,
            &mut self.projection,
            record,
            if self.input {
                WheelPtySink::Connected
            } else {
                WheelPtySink::Absent
            },
        )?)
    }

    pub(crate) fn decode_upstream(
        &self,
        payload: &[u8],
        host_provider_id: &str,
    ) -> Result<StructuredUpstream> {
        decode_upstream(
            payload,
            IngressPermissions {
                viewport: true,
                input: self.input,
                input_actor: self.input_actor,
                agent_prompt: self.agent_prompt,
                process_observed_agent_prompt: self.process_observed_agent_prompt,
                agent_prompt_while_working: self.agent_prompt_while_working,
                draft_guarded_input: self.draft_guarded_input,
                attention_response_input: self.attention_response_input,
                draft_resolution_input: self.draft_resolution_input,
                wheel: self.wheel,
                history_find: self.history_find,
                base_protocol_minor: self.base_protocol_minor,
                host_provider_id,
            },
        )
    }

    pub(crate) fn prepare_record(
        &self,
        record: TerminalStateRecord,
    ) -> Result<Vec<Vec<u8>>> {
        prepare_records(
            record,
            self.base_protocol_minor,
            self.viewport_multipart,
        )
    }
}

fn prepare_records(
    record: TerminalStateRecord,
    base_protocol_minor: u8,
    viewport_multipart: bool,
) -> Result<Vec<Vec<u8>>> {
    prepare_structured_record(record, base_protocol_minor, viewport_multipart).map_err(|error| {
        let detail = encoding_failure_detail(&error);
        format!("structured terminal record encoding failed: {detail}").into()
    })
}

fn encoding_failure_detail(error: &StructuredRecordEncodingError) -> String {
    if let Some((actual, maximum)) = error.viewport_multipart_bounds() {
        return format!(
            "complete viewport requires {TERMINAL_VIEWPORT_MULTIPART_CAPABILITY} capability ({actual} encoded bytes, single-record maximum {maximum})"
        );
    }
    if let Some((actual, maximum)) = error.resource_limit_bounds() {
        return format!("complete viewport requires {actual} encoded bytes, maximum is {maximum}");
    }
    error.to_string()
}

pub(crate) fn terminal_record(
    host: &SessionHost,
    fence: &SessionFence,
    body: terminal_state_record::Body,
) -> TerminalStateRecord {
    TerminalStateRecord {
        schema_minor: u32::from(terminal_state_protocol::PROTOCOL_MINOR),
        terminal_epoch: fence.terminal_epoch.clone(),
        through_output_seq: host.current_output_seq(),
        state_revision: host.current_terminal_state_revision(),
        body: Some(body),
    }
}

pub(crate) fn input_refused(
    record_id: u64,
    reason: InputRefusalReason,
) -> terminal_state_record::Body {
    terminal_state_record::Body::InputReceipt(crate::input_receipt::refused(
        record_id, reason, None,
    ))
}

pub(crate) fn input_not_written(
    record_id: u64,
    reason: OperationReceiptReason,
    detail: Option<String>,
) -> terminal_state_record::Body {
    terminal_state_record::Body::InputReceipt(crate::input_receipt::not_written(
        record_id, reason, detail,
    ))
}

pub(crate) fn resize_applied(
    record_id: u64,
    rows: u16,
    columns: u16,
) -> terminal_state_record::Body {
    terminal_state_record::Body::ResizeReceipt(ResizeReceipt {
        in_reply_to_record_id: record_id,
        outcome: Some(resize_receipt::Outcome::AppliedToTerminal(
            ResizeAppliedToTerminal {
                columns: u32::from(columns),
                rows: u32::from(rows),
            },
        )),
    })
}

pub(crate) fn resize_refused(
    record_id: u64,
    reason: ResizeRefusalReason,
) -> terminal_state_record::Body {
    terminal_state_record::Body::ResizeReceipt(ResizeReceipt {
        in_reply_to_record_id: record_id,
        outcome: Some(resize_receipt::Outcome::Refused(ResizeRefused {
            reason: reason as i32,
        })),
    })
}

pub(crate) fn resize_failed(
    record_id: u64,
    reason: ResizeFailureReason,
) -> terminal_state_record::Body {
    terminal_state_record::Body::ResizeReceipt(ResizeReceipt {
        in_reply_to_record_id: record_id,
        outcome: Some(resize_receipt::Outcome::Failed(ResizeFailed {
            reason: reason as i32,
        })),
    })
}

pub(crate) fn wheel_receipt(
    record_id: u64,
    intent_seq: u64,
    route: WheelIntentRoute,
    pty_written: bool,
) -> terminal_state_record::Body {
    let outcome = match route {
        WheelIntentRoute::Viewport => {
            wheel_receipt::Outcome::AppliedToViewport(WheelAppliedToViewport {
                applied_intent_seq: intent_seq,
            })
        }
        WheelIntentRoute::Pty if pty_written => {
            wheel_receipt::Outcome::WrittenToPty(WheelWrittenToPty {
                applied_intent_seq: intent_seq,
            })
        }
        WheelIntentRoute::Pty => wheel_receipt::Outcome::Failed(WheelFailed {
            reason: WheelFailureReason::PtyWriteFailed as i32,
        }),
    };
    terminal_state_record::Body::WheelReceipt(WheelReceipt {
        in_reply_to_record_id: record_id,
        outcome: Some(outcome),
    })
}

pub(crate) fn wheel_refused(record_id: u64) -> terminal_state_record::Body {
    terminal_state_record::Body::WheelReceipt(WheelReceipt {
        in_reply_to_record_id: record_id,
        outcome: Some(wheel_receipt::Outcome::Refused(WheelRefused {
            reason: WheelRefusalReason::HostExiting as i32,
        })),
    })
}

pub(crate) fn wheel_intent_seq(
    record: &terminal_state_protocol::DecodedRecord,
) -> Option<u64> {
    let Some(terminal_state_record::Body::ViewportIntent(intent)) = record.record.body.as_ref()
    else {
        return None;
    };
    matches!(intent.intent, Some(viewport_intent::Intent::Wheel(_))).then_some(intent.intent_seq)
}

#[cfg(test)]
mod tests {
    use super::*;
    use hmux_host::local_protocol::ProcessProof;
    use hmux_host::terminal_replay::TerminalReplayLimits;
    use hmux_runtime_contract::{
        TERMINAL_EXIT_TAIL_CAPABILITY, TERMINAL_STATE_BINARY_CAPABILITY,
        TERMINAL_VIEWPORT_PROJECTION_CAPABILITY,
    };
    use terminal_state_protocol::{ScrollRows, ViewportIntent, decode_record, encode_record};

    #[test]
    fn exit_tail_on_windows_needs_no_console_or_extra_output() {
        let fence = SessionFence {
            workspace_id: "workspace".into(),
            session_id: "session".into(),
            runner_principal: "local-user".into(),
            runner_instance: "runner-1".into(),
            channel_epoch: 1,
            host_instance_id: "host-1".into(),
            terminal_epoch: "terminal-1".into(),
        };
        let mut host = SessionHost::new(
            fence.clone(),
            ProcessProof { process_id: 11, start_marker: "provider".into() },
            3,
            80,
            TerminalReplayLimits::default(),
            2,
        )
        .unwrap();
        host.ingest_output(&fence, b"one\r\ntwo\r\nthree\r\nfour\r\nlast").unwrap();
        let frame = |records: &[Vec<u8>]| {
            let record = decode_record(&records[0]).unwrap().record;
            let Some(terminal_state_record::Body::ViewportFrame(view)) = record.body else {
                panic!("expected a complete viewport");
            };
            view
        };
        for (writer, requested) in [(false, false), (true, false), (false, true), (true, true)] {
            let mut selected = vec![
                TERMINAL_STATE_BINARY_CAPABILITY.to_string(),
                TERMINAL_VIEWPORT_PROJECTION_CAPABILITY.to_string(),
            ];
            if writer {
                selected.push(TERMINAL_INPUT_INTENT_CAPABILITY.into());
            }
            if requested {
                selected.push(TERMINAL_EXIT_TAIL_CAPABILITY.into());
            }
            let (mut surface, seed) =
                WindowsTerminalSurface::attach(&mut host, &fence, &selected, None).unwrap();
            assert_eq!(frame(&seed).exit_tail, None);
            let scroll = terminal_record(
                &host,
                &fence,
                terminal_state_record::Body::ViewportIntent(ViewportIntent {
                    observed_projection_revision: frame(&seed).projection_revision,
                    intent_seq: 1,
                    intent: Some(viewport_intent::Intent::ScrollRows(ScrollRows { rows: 1 })),
                }),
            );
            let record = decode_record(&encode_record(1, &scroll).unwrap()).unwrap();
            surface.apply_viewport(&mut host, &fence, &record).unwrap();
            let pinned = surface.capture(&mut host, &fence).unwrap().unwrap();
            assert_eq!(frame(&pinned).exit_tail, None);
            assert!(!frame(&pinned).follow_tail);
            assert_eq!(surface.prepare_exit(), requested);
            let last = surface.capture(&mut host, &fence).unwrap();
            assert_eq!(last.is_some(), requested);
            if let Some(last) = last {
                assert_eq!(frame(&last).exit_tail, Some(true));
                assert!(frame(&last).follow_tail);
                assert!(frame(&last).rows == frame(&seed).rows);
            }
            assert!(!surface.prepare_exit());
            assert!(surface.capture(&mut host, &fence).unwrap().is_none());
            surface.detach(&mut host, &fence).unwrap();
        }
    }
}
