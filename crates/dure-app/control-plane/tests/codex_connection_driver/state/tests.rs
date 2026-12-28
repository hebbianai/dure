use crate::driver::state::*;
use serde_json::json;

#[test]
fn logical_thread_state_survives_connection_replacement_and_refreshes_history() {
    let mut state = DriverState::new(json!({}));
    let launch = ThreadAttachIntent {
        method: "thread/start".into(),
        params: json!({ "cwd": "/workspace" }),
    };
    let mut request = json!({ "id": 41, "method": "thread/start", "params": launch.params });
    state
        .route_client_request(1, &mut request, ClientRequestKind::ThreadLaunch(launch))
        .unwrap();
    assert_eq!(request["id"], 2);

    let (route, _) = complete_client_request(
        &mut state,
        &json!({
            "id": 2,
            "result": {
                "cwd": "/workspace",
                "thread": { "id": "thread-1", "turns": [] },
            },
        }),
    )
    .unwrap()
    .unwrap();
    assert_eq!(route.connection_id, 1);
    assert!(!state.attached_thread.as_ref().unwrap().materialized);

    observe_thread_materialized(
        &mut state,
        &json!({ "method": "turn/started", "params": { "threadId": "thread-1" } }),
    );
    let base_result = state.attached_thread.as_ref().unwrap().result.clone();
    let mut read = json!({ "id": 42, "method": "thread/read", "params": {} });
    state
        .route_client_request(
            2,
            &mut read,
            ClientRequestKind::ThreadRefresh {
                base_result,
                paged: false,
            },
        )
        .unwrap();
    let (_, response) = complete_client_request(
        &mut state,
        &json!({
            "id": 3,
            "result": { "thread": { "id": "thread-1", "turns": [{ "id": "turn-1" }] } },
        }),
    )
    .unwrap()
    .unwrap();
    assert_eq!(response["result"]["cwd"], "/workspace");
    assert_eq!(response["result"]["thread"]["turns"][0]["id"], "turn-1");
}

#[test]
fn a_driver_started_thread_refreshes_without_turns_and_marks_turns_paged() {
    let mut state = DriverState::new(json!({}));
    let launch = ThreadAttachIntent {
        method: "thread/start".into(),
        params: json!({ "cwd": "/workspace" }),
    };
    let mut request = json!({ "id": 41, "method": "thread/start", "params": launch.params });
    state
        .route_client_request(
            1,
            &mut request,
            ClientRequestKind::ThreadLaunch(launch.clone()),
        )
        .unwrap();
    complete_client_request(
        &mut state,
        &json!({
            "id": request["id"],
            "result": {
                "cwd": "/workspace",
                "thread": { "id": "thread-1", "turns": [] },
            },
        }),
    )
    .unwrap()
    .unwrap();
    observe_thread_materialized(
        &mut state,
        &json!({ "method": "turn/started", "params": { "threadId": "thread-1" } }),
    );
    let attached = state.attached_thread.as_ref().unwrap();
    let paged_resume = ThreadAttachIntent {
        method: "thread/resume".into(),
        params: json!({ "threadId": "thread-1", "excludeTurns": true }),
    };
    assert_eq!(
        attached.refresh_params(&paged_resume),
        (
            json!({ "threadId": "thread-1", "includeTurns": false }),
            true,
        )
    );
    assert_eq!(
        attached.refresh_params(&launch),
        (
            json!({ "threadId": "thread-1", "includeTurns": false }),
            true,
        )
    );
    // An explicit whole-thread resume (Codex 0.129–0.150 fallback) still
    // requests turns whole.
    let whole_resume = ThreadAttachIntent {
        method: "thread/resume".into(),
        params: json!({ "threadId": "thread-1" }),
    };
    assert_eq!(
        attached.refresh_params(&whole_resume),
        (
            json!({ "threadId": "thread-1", "includeTurns": true }),
            false,
        )
    );

    let base_result = attached.result.clone();
    let mut read = json!({ "id": 42, "method": "thread/read", "params": {} });
    state
        .route_client_request(
            2,
            &mut read,
            ClientRequestKind::ThreadRefresh {
                base_result,
                paged: true,
            },
        )
        .unwrap();
    let (_, response) = complete_client_request(
        &mut state,
        &json!({
            "id": read["id"],
            "result": { "thread": { "id": "thread-1", "name": "Started", "turns": [] } },
        }),
    )
    .unwrap()
    .unwrap();
    assert_eq!(response["result"]["thread"]["name"], "Started");
    assert!(crate::codex_app_server_protocol::thread_turns_paged(
        &response["result"]
    ));
}

#[test]
fn a_launch_that_left_its_turns_to_pages_refreshes_without_them() {
    let mut state = DriverState::new(json!({}));
    let launch = ThreadAttachIntent {
        method: "thread/resume".into(),
        params: json!({ "threadId": "thread-1", "excludeTurns": true }),
    };
    let mut request = json!({ "id": 7, "method": "thread/resume", "params": launch.params });
    state
        .route_client_request(
            1,
            &mut request,
            ClientRequestKind::ThreadLaunch(launch.clone()),
        )
        .unwrap();
    complete_client_request(
        &mut state,
        &json!({
            "id": request["id"],
            "result": {
                "cwd": "/workspace",
                "thread": { "id": "thread-1", "turns": [] },
                "turnsBackwardsCursor": "turn-9",
            },
        }),
    )
    .unwrap()
    .unwrap();
    let attached = state.attached_thread.as_ref().unwrap();
    assert_eq!(
        attached.refresh_params(&launch),
        (
            json!({ "threadId": "thread-1", "includeTurns": false }),
            true,
        )
    );

    let base_result = attached.result.clone();
    let mut read = json!({ "id": 8, "method": "thread/read", "params": {} });
    state
        .route_client_request(
            2,
            &mut read,
            ClientRequestKind::ThreadRefresh {
                base_result,
                paged: true,
            },
        )
        .unwrap();
    let (_, response) = complete_client_request(
        &mut state,
        &json!({
            "id": read["id"],
            "result": { "thread": { "id": "thread-1", "name": "Renamed", "turns": [] } },
        }),
    )
    .unwrap()
    .unwrap();
    // The refreshed reply still leaves its turns to pages.
    assert_eq!(response["result"]["thread"]["name"], "Renamed");
    assert!(crate::codex_app_server_protocol::thread_turns_paged(
        &response["result"]
    ));

    // A server without turn pages answered the whole thread, so a
    // refresh reads it whole again.
    let whole = AttachedThread {
        launch: launch.clone(),
        thread_id: "thread-1".into(),
        result: json!({ "thread": { "id": "thread-1", "turns": [{ "id": "turn-1" }] } }),
        materialized: true,
    };
    assert_eq!(
        whole.refresh_params(&launch),
        (
            json!({ "threadId": "thread-1", "includeTurns": true }),
            false,
        )
    );
}

/// A launch Codex refuses leaves nothing behind, so the backend's next
/// attach, as the whole-thread `thread/resume` after a refusal of
/// `excludeTurns`, goes to Codex as a launch of its own (#2653).
#[test]
fn a_refused_launch_leaves_the_next_attach_to_codex() {
    let mut state = DriverState::new(json!({}));
    let paged = ThreadAttachIntent {
        method: "thread/resume".into(),
        params: json!({ "threadId": "thread-1", "excludeTurns": true }),
    };
    let mut request = json!({ "id": 7, "method": "thread/resume", "params": paged.params });
    state
        .route_client_request(
            1,
            &mut request,
            ClientRequestKind::ThreadLaunch(paged.clone()),
        )
        .unwrap();

    let (route, response) = complete_client_request(
        &mut state,
        &json!({
            "id": request["id"],
            "error": {
                "code": -32600,
                "message": "thread/resume.excludeTurns requires experimentalApi capability",
            },
        }),
    )
    .unwrap()
    .unwrap();

    assert_eq!(route.downstream_id, 7);
    assert_eq!(response["error"]["code"], -32600);
    assert!(state.attached_thread.is_none());
    assert!(state.client_requests.is_empty());

    // While the whole-thread launch waits for Codex, a backend that takes
    // over asks with `excludeTurns` again: it joins that launch rather
    // than conflicting with it.
    let whole = ThreadAttachIntent {
        method: "thread/resume".into(),
        params: json!({ "threadId": "thread-1" }),
    };
    assert!(paged.joins(&whole));
    assert!(whole.joins(&paged));
    let other_thread = ThreadAttachIntent {
        method: "thread/resume".into(),
        params: json!({ "threadId": "thread-2", "excludeTurns": true }),
    };
    assert!(!other_thread.joins(&whole));
    let start = ThreadAttachIntent {
        method: "thread/start".into(),
        params: json!({ "threadId": "thread-1" }),
    };
    assert!(!start.joins(&whole));
}

#[test]
fn server_requests_become_replayable_when_the_client_detaches() {
    let mut retained = RetainedUpstream::default();
    let request = json!({ "id": "approval-1", "method": "item/commandExecution/requestApproval" });
    let key = retained.retain_server_request(request, false).unwrap();
    retained.server_requests.get_mut(&key).unwrap().delivered_to = Some(7);

    retained.detach(7).unwrap();

    assert_eq!(retained.server_requests[&key].delivered_to, None);
    assert!(matches!(
        retained.deliveries.front(),
        Some(RetainedDelivery::ServerRequest(replay)) if replay == &key
    ));
    assert!(
        retained
            .remove_server_request(&json!("approval-1"))
            .unwrap()
    );
    assert!(retained.server_requests.is_empty());
    assert_eq!(retained.encoded_bytes, 0);
}

#[test]
fn one_oversized_notification_cannot_cross_the_retained_replay_byte_limit() {
    let mut retained = RetainedUpstream::default();
    let message = json!({
        "method": "item/completed",
        "params": { "payload": "x".repeat(MAX_RETAINED_BYTES) },
    });

    let error = retained.retain_notification(message).unwrap_err();

    assert_eq!(error.reason, "retained_capacity_exceeded");
    assert_eq!(retained.encoded_bytes, 0);
    assert!(retained.deliveries.is_empty());
}

#[test]
fn one_oversized_server_request_cannot_cross_the_retained_replay_byte_limit() {
    let mut retained = RetainedUpstream::default();
    let message = json!({
        "id": "approval-oversized",
        "method": "item/commandExecution/requestApproval",
        "params": { "payload": "x".repeat(MAX_RETAINED_BYTES) },
    });

    let error = retained.retain_server_request(message, true).unwrap_err();

    assert_eq!(error.reason, "retained_capacity_exceeded");
    assert_eq!(retained.encoded_bytes, 0);
    assert!(retained.deliveries.is_empty());
    assert!(retained.server_requests.is_empty());
}

#[test]
fn detach_cannot_requeue_past_the_retained_delivery_limit() {
    let mut retained = RetainedUpstream::default();
    for index in 0..MAX_RETAINED_MESSAGES {
        retained
            .retain_notification(
                json!({ "method": "item/completed", "params": { "index": index } }),
            )
            .unwrap();
    }
    let key = retained
        .retain_server_request(
            json!({ "id": "approval-at-cap", "method": "item/commandExecution/requestApproval" }),
            false,
        )
        .unwrap();
    retained.server_requests.get_mut(&key).unwrap().delivered_to = Some(7);

    let error = retained.detach(7).unwrap_err();

    assert_eq!(error.reason, "retained_capacity_exceeded");
    assert_eq!(retained.deliveries.len(), MAX_RETAINED_MESSAGES);
    assert_eq!(retained.server_requests[&key].delivered_to, Some(7));
    assert!(!retained.server_requests[&key].queued);
}
