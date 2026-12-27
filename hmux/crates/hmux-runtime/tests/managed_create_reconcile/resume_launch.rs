//! The launch a conversation goes on from, for a new session that resumes it
//! (#4526): the one recorded for the session that ran it last.

use super::*;
use crate::observed_conversation::{FreshFixture, OBSERVED};
use hmux_client::CatalogCensusWorker;
use hmux_client::resume_launch::{RecordedLaunch, ResumedSession, recorded_launch};

fn launch(
    fixture: &FreshFixture,
    session_id: &str,
    conversation_id: &str,
) -> Option<RecordedLaunch> {
    recorded_launch(
        &LocalSessionCatalog::new(&fixture.discovery_root),
        &CatalogCensusWorker::new(env!("CARGO_BIN_EXE_hmux-runtime")),
        ResumedSession {
            workspace_id: fixture.request.workspace_id(),
            session_id,
            provider_id: "fixture",
            conversation_id,
        },
        2,
        STATE_WAIT,
    )
    .unwrap()
}

#[test]
fn a_new_session_finds_the_launch_of_the_one_that_ran_its_conversation() {
    let mut fixture = FreshFixture::new("resume-launch");
    let command = [
        "fixture",
        "--model",
        "picked",
        "--resume",
        MANAGED_REHOST_EXACT_CONVERSATION_PLACEHOLDER,
    ]
    .map(String::from)
    .to_vec();
    fixture.request = fixture
        .request
        .with_managed_rehost_recipe(ManagedRehostRecipe::new(command.clone(), None).unwrap())
        .unwrap();
    assert_eq!(launch(&fixture, "successor", OBSERVED), None);

    let source = fixture.observed_source();
    let recorded = |may_run| {
        Some(RecordedLaunch {
            may_run,
            command: command.clone(),
            created_unix_ms: source.created_unix_ms.parse().ok(),
        })
    };
    let own = source.session_id.as_str();
    assert_eq!(launch(&fixture, "successor", OBSERVED), recorded(false));
    assert_eq!(launch(&fixture, own, OBSERVED), recorded(true));
    fixture.release(&source);
    assert_eq!(launch(&fixture, "successor", OBSERVED), recorded(false));
    assert_eq!(launch(&fixture, own, OBSERVED), recorded(false));
    assert_eq!(launch(&fixture, "successor", "another-conversation"), None);
}
