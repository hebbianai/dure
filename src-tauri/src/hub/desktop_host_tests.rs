//! How the app's paste on one of its SSH servers settles (#1779), without
//! SSH: the gateway's answer, the upload for a gateway that predates
//! pastes, and the deadline the upload is held to.

use super::*;
use hmux_session_protocol::ErrorCode;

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
