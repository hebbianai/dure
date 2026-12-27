//! How the app's paste on one of its SSH servers settles (#1779), without
//! SSH: the gateway's answer, the upload for a gateway that predates
//! pastes, and the deadline the upload is held to. And what a server's row
//! carries of why its session exited (#2014).

use super::*;
use dure_hub_protocol::catalog::SessionFailureSummary;
use hmux_ssh_transport::RemoteCatalogSession;
use hmux_session_protocol::ErrorCode;

#[test]
fn the_open_app_never_asks_to_open_the_app_for_a_key_or_an_address() {
    use dure_hub_protocol::frame;
    use dure_phone_hub::screen_link::{remote_boxes, wire};
    use std::io::Write;
    use std::os::unix::net::UnixStream;

    let without_address = RemoteHost {
        id: "gate".into(),
        name: "Gate".into(),
        ssh: None,
    };
    let no_address = crate::remote_hmux::hub_remote_gateway_config(&without_address, true)
        .err()
        .expect("a server without an SSH address");
    for (refusal, code) in [
        (desktop_refusal(Unreached::KeyUnusable), "no_key_file"),
        (desktop_refusal(Unreached::KeyLocked), "key_locked"),
        (desktop_refusal(Unreached::LoginRefused), "login_refused"),
        (no_address.into(), "route"),
    ] {
        let (mut hub, app) = UnixStream::pair().unwrap();
        let request = wire::RemoteAttachRequest {
            host_id: "gate".into(),
            writable: true,
            within_ms: 1000,
        };
        hub.write_all(&frame::encode(&request, wire::MAX_REQUEST_BYTES).unwrap())
            .unwrap();
        remote_boxes::answer_attach(app, |_, _, _, _| Err(refusal));
        assert_eq!(
            frame::read_bytes(&mut hub, wire::MAX_REQUEST_BYTES).unwrap(),
            format!(r#"{{"type":"refused","detail":"","code":"{code}"}}"#).as_bytes()
        );
    }
}

pub(in crate::hub) fn stopped_at_jump_host(
) -> crate::dure_backend_transport::DureBackendTransportError {
    crate::dure_backend_transport::DureBackendTransportError::with_details(
        "backend_transport_ssh_route_failed",
        "the connection to the jump host bastion-2 was refused",
        Some(serde_json::json!({
            "routeCode": "hmux_ssh_jump_host_failed",
            "jumpHost": { "name": "bastion-2", "failure": "refused" },
        })),
    )
}

fn refused(result: &SessionFileResult) -> String {
    match result {
        SessionFileResult::Refused { detail, .. } => detail.clone(),
        other => panic!("expected a refusal, got {other:?}"),
    }
}

fn saved(path: &str) -> SessionFileResult {
    SessionFileResult::Saved { path: path.into() }
}

/// The gateway's own answer is the paste's answer, saved or refused, and
/// nothing is uploaded.
#[test]
fn the_gateways_answer_is_the_pastes() {
    let uploaded = std::cell::Cell::new(false);
    let upload = || {
        uploaded.set(true);
        saved("/uploaded")
    };
    assert_eq!(
        settle(Ok(saved("/tmp/0-pasted-image.png")), upload),
        saved("/tmp/0-pasted-image.png")
    );
    let changed = SessionFileResult::refused("The session's process changed");
    assert_eq!(settle(Ok(changed.clone()), || saved("/uploaded")), changed);
    assert!(!uploaded.get());
}

/// A gateway that predates pastes gets the picture as the app's own terminal
/// paste: uploaded and routed.
#[test]
fn a_gateway_that_predates_pastes_gets_it_uploaded() {
    let older = CatalogError::Refused {
        code: ErrorCode::UnsupportedProtocolVersion,
        message: "unsupported request version 15".into(),
    };
    assert_eq!(
        settle(Err(older), || saved("/uploaded")),
        saved("/uploaded")
    );
}

/// Any other failure is refused in a few words, never with what a command
/// printed, so the answer fits its frame; nothing is uploaded.
#[test]
fn another_failure_is_refused_in_a_few_words() {
    let not_here = |error| {
        refused(&settle(Err(error), || {
            panic!("a failure that is not the version uploads nothing")
        }))
    };
    let printed = "x".repeat(64 * 1024);
    let failed = not_here(CatalogError::Response(printed.clone()));
    assert_eq!(
        failed,
        "The server did not take the picture (hmux_gateway_catalog_response_invalid)"
    );
    let gateway = not_here(CatalogError::Refused {
        code: ErrorCode::AuthorizationDenied,
        message: printed,
    });
    assert!(
        gateway.starts_with("The server did not take the picture: x"),
        "{gateway}"
    );
    assert!(gateway.len() < 300, "{}", gateway.len());
}

/// The upload answers by its deadline: its path, a route's code without its
/// output, or that it did not finish in time while it goes on by itself.
#[test]
fn the_upload_answers_by_its_deadline() {
    let soon = || Instant::now() + Duration::from_secs(5);
    assert_eq!(
        answered_by(soon(), || Ok("/tmp/hmux-paste/pasted-image.png".into())),
        saved("/tmp/hmux-paste/pasted-image.png")
    );
    let route = refused(&answered_by(soon(), || {
        Err(format!(
            "session_file_remote_route_failed: {}",
            "stderr ".repeat(4096)
        ))
    }));
    assert_eq!(
        route,
        "The picture could not be given to the session (session_file_remote_route_failed)"
    );
    let (release, released) = std::sync::mpsc::channel::<()>();
    let late = answered_by(Instant::now() + Duration::from_millis(50), move || {
        let _ = released.recv();
        Ok("/late".into())
    });
    assert_eq!(
        refused(&late),
        "The server did not take the picture in time"
    );
    drop(release);
}

fn listed(failure: Option<serde_json::Value>) -> RemoteCatalogSession {
    let mut session = serde_json::json!({
        "session_id": "remote-session",
        "session_name": "agent",
        "workspace_id": "remote-workspace",
        "session_class": "managed",
        "lifecycle": "exited",
        "provider_id": "claude",
        "runner_principal": "principal",
        "runner_instance": "instance",
        "channel_epoch": "7",
        "host_instance_id": "host-instance",
        "terminal_epoch": "terminal-epoch",
        "supported_protocol": {
            "minimum": { "major": 1, "minor": 0 },
            "maximum": { "major": 1, "minor": 0 }
        },
        "capabilities": [],
        "host_liveness": "absent",
    });
    if let Some(failure) = failure {
        session["failure"] = failure;
    }
    serde_json::from_value(session).unwrap()
}

/// A session on a server carries the server's record of why it exited,
/// as a session on this computer does, so the phone can say why.
#[test]
fn a_remote_row_carries_the_boxs_failure_summary() {
    let row = remote_entry_from(
        &listed(Some(serde_json::json!({
            "code": "provider_exited_at_sign_in",
            "terminal_epoch": "terminal-epoch",
            "occurred_unix_ms": "1700000000000",
        }))),
        "build-box",
        "Build box",
    );
    assert_eq!(
        row.failure,
        Some(SessionFailureSummary {
            code: "provider_exited_at_sign_in".into(),
            terminal_epoch: "terminal-epoch".into(),
            occurred_unix_ms: "1700000000000".into(),
        })
    );
    assert_eq!(
        (row.box_id.as_str(), row.lifecycle.as_str()),
        ("build-box", "exited")
    );
}

/// A box whose `hmux` predates the failure listing, or a stop someone
/// asked for, sends no record, and the row says nothing of one.
#[test]
fn a_remote_row_without_a_record_carries_none() {
    let row = remote_entry_from(&listed(None), "build-box", "Build box");
    assert_eq!(row.failure, None);
    assert!(serde_json::to_value(&row).unwrap().get("failure").is_none());
}

/// The jump hosts in the person's SSH config are theirs: a phone that asks
/// about a chat on a server learns that the way there failed, not through what.
#[test]
fn a_phone_is_not_told_which_jump_host_stopped_the_way_to_a_server() {
    let failure = transport_failure(stopped_at_jump_host());
    assert_eq!(failure.code, "backend_transport_ssh_route_failed");
    assert!(!format!("{failure:?}").contains("bastion-2"), "{failure:?}");
}
