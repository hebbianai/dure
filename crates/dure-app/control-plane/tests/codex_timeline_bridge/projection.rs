include!("../../../provider-runtime/src/codex_timeline_bridge/projection.rs");

mod turn_failure_reason_tests {
    use super::*;
    use crate::codex_timeline_bridge::turn_failure::{
        codex_error_reason, passing_failure_cause, turn_failure_reason,
    };
    use dure_app::AgentTurnFailureReasonV1;

    fn failed(error: Value) -> Value {
        json!({ "id": "turn-1", "status": "failed", "items": [], "error": error })
    }

    /// Each `CodexErrorInfo` variant of codex app-server protocol v2
    /// (`app-server-protocol/src/protocol/v2/shared.rs`) that a limit of the
    /// account sends, and the ones that look like a limit but are not the
    /// account's.
    #[test]
    fn maps_the_app_server_error_enum_onto_the_shared_vocabulary() {
        for (info, expected) in [
            ("usageLimitExceeded", AgentTurnFailureReasonV1::UsageLimit),
            (
                "apiKeySpendLimitExceeded",
                AgentTurnFailureReasonV1::UsageLimit,
            ),
            (
                "projectSpendLimitExceeded",
                AgentTurnFailureReasonV1::UsageLimit,
            ),
            (
                "organizationSpendLimitExceeded",
                AgentTurnFailureReasonV1::UsageLimit,
            ),
            (
                "gatewaySpendLimitExceeded",
                AgentTurnFailureReasonV1::UsageLimit,
            ),
            ("rateLimitExceeded", AgentTurnFailureReasonV1::RateLimit),
            (
                "sessionBudgetExceeded",
                AgentTurnFailureReasonV1::ProviderError,
            ),
            ("serverOverloaded", AgentTurnFailureReasonV1::ProviderError),
            (
                "unauthorized",
                AgentTurnFailureReasonV1::AuthenticationFailed,
            ),
            (
                "contextWindowExceeded",
                AgentTurnFailureReasonV1::ContextWindowExceeded,
            ),
            (
                "internalServerError",
                AgentTurnFailureReasonV1::ProviderError,
            ),
            ("someFutureVariant", AgentTurnFailureReasonV1::ProviderError),
        ] {
            let turn = failed(json!({ "message": "m", "codexErrorInfo": info }));
            assert_eq!(turn_failure_reason(&turn), Some(expected), "{info}");
        }
    }

    #[test]
    fn transport_variants_classify_only_through_their_http_status() {
        let unauthorized = failed(json!({
            "message": "m",
            "codexErrorInfo": { "responseStreamConnectionFailed": { "httpStatusCode": 401 } }
        }));
        assert_eq!(
            turn_failure_reason(&unauthorized),
            Some(AgentTurnFailureReasonV1::AuthenticationFailed)
        );
        // A refusal is not a sign-out: signing in again cannot fix it.
        let forbidden = failed(json!({
            "message": "m",
            "codexErrorInfo": { "responseStreamConnectionFailed": { "httpStatusCode": 403 } }
        }));
        assert_eq!(
            turn_failure_reason(&forbidden),
            Some(AgentTurnFailureReasonV1::ProviderError)
        );
        let throttled = failed(json!({
            "message": "m",
            "codexErrorInfo": { "httpConnectionFailed": { "httpStatusCode": 429 } }
        }));
        assert_eq!(
            turn_failure_reason(&throttled),
            Some(AgentTurnFailureReasonV1::RateLimit)
        );
        let out_of_credits = failed(json!({
            "message": "m",
            "codexErrorInfo": { "responseTooManyFailedAttempts": { "httpStatusCode": 402 } }
        }));
        assert_eq!(
            turn_failure_reason(&out_of_credits),
            Some(AgentTurnFailureReasonV1::UsageLimit)
        );
        let dropped = failed(json!({
            "message": "m",
            "codexErrorInfo": { "responseStreamDisconnected": { "httpStatusCode": null } }
        }));
        assert_eq!(
            turn_failure_reason(&dropped),
            Some(AgentTurnFailureReasonV1::ProviderError)
        );
    }

    #[test]
    fn a_failed_turn_without_classification_is_a_provider_error() {
        assert_eq!(
            turn_failure_reason(&failed(json!({ "message": "boom" }))),
            Some(AgentTurnFailureReasonV1::ProviderError)
        );
        assert_eq!(
            turn_failure_reason(&json!({ "id": "turn-1", "status": "failed" })),
            Some(AgentTurnFailureReasonV1::ProviderError)
        );
        assert_eq!(codex_error_reason(&json!({ "message": "boom" })), None);
    }

    #[test]
    fn only_a_fault_that_passes_keeps_its_cause() {
        use dure_app::AgentPassingFaultCauseV1::{ConnectionLost, Overloaded, ServerError};
        let http = |kind: &str, status: Value| json!({ kind: { "httpStatusCode": status } });
        for (info, expected) in [
            (
                http("responseStreamDisconnected", Value::Null),
                Some(ConnectionLost),
            ),
            (
                http("httpConnectionFailed", Value::Null),
                Some(ConnectionLost),
            ),
            (
                http("responseTooManyFailedAttempts", json!(503)),
                Some(ServerError),
            ),
            (json!("serverOverloaded"), Some(Overloaded)),
            (json!("internalServerError"), Some(ServerError)),
            (http("httpConnectionFailed", json!(403)), None),
            (http("someFutureVariant", Value::Null), None),
            (json!("badRequest"), None),
            (json!("usageLimitExceeded"), None),
        ] {
            let cause =
                passing_failure_cause(&failed(json!({ "message": "m", "codexErrorInfo": info })));
            assert_eq!(cause.and_then(|cause| cause.passing()), expected, "{info}");
        }
        assert_eq!(
            passing_failure_cause(&failed(json!({ "message": "m" }))),
            None
        );
        // As Codex 0.180 ends a turn whose stream broke, and one the provider
        // refused.
        for (message, expected) in [
            (
                "stream disconnected before completion: Transport error: network error: error \
                 decoding response body",
                Some(ConnectionLost),
            ),
            ("{\"error\":{\"message\":\"bad\"}}", None),
        ] {
            let cause = passing_failure_cause(&failed(
                json!({ "message": message, "codexErrorInfo": "other" }),
            ));
            assert_eq!(
                cause.and_then(|cause| cause.passing()),
                expected,
                "{message}"
            );
        }
    }

    #[test]
    fn a_snapshot_names_the_latest_reset_of_its_full_windows() {
        let window =
            |used: Value, resets_at: Value| json!({ "usedPercent": used, "resetsAt": resets_at });
        let snapshot = |primary: Value, secondary: Value| json!({ "limitId": "codex", "primary": primary, "secondary": secondary });
        for (limits, expected) in [
            // The five-hour window refused; the weekly one still has room.
            (
                snapshot(
                    window(json!(100), json!(1_800)),
                    window(json!(40), json!(9_000)),
                ),
                Some(1_800_000),
            ),
            // Both full: the limit holds until the later one resets.
            (
                snapshot(
                    window(json!(100), json!(1_800)),
                    window(json!(100.0), json!(9_000)),
                ),
                Some(9_000_000),
            ),
            (
                snapshot(
                    window(json!(99), json!(1_800)),
                    window(json!(40), json!(9_000)),
                ),
                None,
            ),
            (snapshot(window(json!(100), Value::Null), Value::Null), None),
            (snapshot(window(json!(100), json!(0)), Value::Null), None),
            (
                json!({ "limitId": "codex", "primary": null, "secondary": null }),
                None,
            ),
        ] {
            assert_eq!(full_limit_reset_ms(&limits), expected, "{limits}");
        }
    }

    #[test]
    fn only_a_failed_status_carries_a_reason() {
        for status in ["completed", "interrupted", "inProgress"] {
            let turn = json!({
                "id": "turn-1",
                "status": status,
                "error": { "message": "m", "codexErrorInfo": "usageLimitExceeded" }
            });
            assert_eq!(turn_failure_reason(&turn), None, "{status}");
        }
    }

    #[test]
    fn terminal_turn_lifecycle_drops_abandoned_live_text_but_keeps_completed_entries() {
        let mut projection = CodexTimelineProjection::default();
        let turn_id = AgentTurnIdV1::new("turn-1").unwrap();
        let live_provider = AgentProviderMessageIdV1::new("codex-message-live").unwrap();
        let completed_provider = AgentProviderMessageIdV1::new("codex-message-done").unwrap();
        projection.absorb_live_text(&AgentTimelineLiveTextV1 {
            stream_id: AgentTimelineStreamIdV1::new("stream-live").unwrap(),
            item_id: AgentTimelineItemIdV1::new("item-live").unwrap(),
            kind: AgentTimelineTextKindV1::Assistant,
            text: "partial draft".into(),
            turn_id: Some(turn_id.clone()),
            client_message_id: None,
            provider_message_id: live_provider.clone(),
            updated_at_ms: 100,
        });
        projection.remember_text_provider(Some(&turn_id), &completed_provider);
        projection.text.insert(
            completed_provider.as_str().into(),
            ProjectedText::completed(AgentTimelineTextKindV1::Assistant, "final answer"),
        );

        projection.observe_turn_lifecycle(
            &turn_id,
            AgentTimelineLifecycleStateV1::TurnCompleted,
            None,
        );
        assert!(!projection.text.contains_key(live_provider.as_str()));
        assert!(matches!(
            projection.text.get(completed_provider.as_str()),
            Some(ProjectedText::Completed { .. })
        ));
    }

    #[test]
    fn terminal_tool_projection_uses_digest_and_detects_conflicts() {
        let running = AgentTimelineItemBodyV1::Tool {
            tool_call_id: "call-1".into(),
            name: "commandExecution".into(),
            state: AgentTimelineToolStateV1::Running,
            input: Some(json!({ "command": "echo hi" })),
            output: None,
        };
        let completed = AgentTimelineItemBodyV1::Tool {
            tool_call_id: "call-1".into(),
            name: "commandExecution".into(),
            state: AgentTimelineToolStateV1::Completed,
            input: Some(json!({ "command": "echo hi" })),
            output: Some(json!({ "aggregatedOutput": "hi\n" })),
        };
        let mutated = AgentTimelineItemBodyV1::Tool {
            tool_call_id: "call-1".into(),
            name: "commandExecution".into(),
            state: AgentTimelineToolStateV1::Completed,
            input: Some(json!({ "command": "echo hi" })),
            output: Some(json!({ "aggregatedOutput": "different\n" })),
        };
        let running_entry = ProjectedTool::from_body(&running);
        assert!(matches!(running_entry, ProjectedTool::Running(_)));
        assert!(should_append_tool_snapshot(Some(&running_entry), &completed).unwrap());

        let terminal_entry = ProjectedTool::from_body(&completed);
        assert!(matches!(terminal_entry, ProjectedTool::Terminal { .. }));
        assert!(!should_append_tool_snapshot(Some(&terminal_entry), &running).unwrap());
        assert!(!should_append_tool_snapshot(Some(&terminal_entry), &completed).unwrap());
        assert!(should_append_tool_snapshot(Some(&terminal_entry), &mutated).is_err());
    }
}
