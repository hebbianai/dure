//! The launch a conversation goes on from (#4526): the one a create of the
//! asked session reaches while it may still run, else the latest.

use super::*;
use crate::observed_conversation::{FreshFixture, OBSERVED};
use hmux_client::resume_launch::{RecordedLaunch, ResumedSession, recorded_launch};

/// The model the launch names that `session_id` goes on from, and whether it
/// may still run.
fn launch(
    fixture: &FreshFixture,
    session_id: &str,
    conversation_id: &str,
) -> Option<(String, bool)> {
    recorded_launch(
        &fixture.discovery_root,
        ResumedSession {
            workspace_id: fixture.request.workspace_id(),
            session_id,
            provider_id: "fixture",
            conversation_id,
        },
    )
    .unwrap()
    .map(
        |RecordedLaunch {
             may_run, command, ..
         }| (command[2].clone(), may_run),
    )
}

fn on_model(request: ManagedCreateRequest, model: &str) -> ManagedCreateRequest {
    let placeholder = MANAGED_REHOST_EXACT_CONVERSATION_PLACEHOLDER;
    let command = ["fixture", "--model", model, "--resume", placeholder];
    let recipe = ManagedRehostRecipe::new(command.map(String::from).to_vec(), None).unwrap();
    request.with_managed_rehost_recipe(recipe).unwrap()
}

fn fixture(name: &'static str) -> FreshFixture {
    let mut fixture = FreshFixture::new(name);
    fixture.request = on_model(fixture.request, "first");
    fixture
}

fn found(model: &str, may_run: bool) -> Option<(String, bool)> {
    Some((model.to_owned(), may_run))
}

#[test]
fn a_new_session_finds_the_launch_of_the_one_that_ran_its_conversation() {
    let fixture = fixture("resume-launch");
    assert_eq!(launch(&fixture, "new", OBSERVED), None);

    let source = fixture.observed_source();
    let own = source.session_id.as_str();
    assert_eq!(launch(&fixture, "new", OBSERVED), found("first", false));
    assert_eq!(launch(&fixture, own, OBSERVED), found("first", true));
    fixture.release(&source);
    assert_eq!(launch(&fixture, "new", OBSERVED), found("first", false));
    assert_eq!(launch(&fixture, own, OBSERVED), found("first", false));
    assert_eq!(launch(&fixture, "new", "another-conversation"), None);
}

#[test]
fn a_killed_session_still_tells_its_launch() {
    let fixture = fixture("resume-launch-killed");
    let source = fixture.observed_source();
    // As a restart of the box: no Host is left to record the exit.
    terminate_exact_provider_session(&source.provider_process, "resume launch provider");
    terminate_exact_process(&source.host_process, "resume launch Host");
    for session in ["new", source.session_id.as_str()] {
        assert_eq!(launch(&fixture, session, OBSERVED), found("first", false));
    }
}

#[test]
fn an_ended_session_answers_for_the_successor_that_runs() {
    let fixture = fixture("resume-launch-successor");
    let source = fixture.observed_source();
    fixture.release(&source);
    let target = fixture.advance(on_model(fixture.resume(), "second"));
    assert_ne!(target.session_id, source.session_id);

    let own = source.session_id.as_str();
    assert_eq!(launch(&fixture, own, OBSERVED), found("second", true));
    // The app never got the answer, so it asks for the ended session again.
    let again = fixture.advance(on_model(fixture.resume(), "second"));
    assert_eq!(again.session_id, target.session_id);
    fixture.release(&target);
    assert_eq!(launch(&fixture, own, OBSERVED), found("second", false));
}

#[test]
fn a_reserved_successor_answers_before_its_source_has_ended() {
    let fixture = fixture("resume-launch-reserved");
    let source = fixture.observed_source();
    let cwd = std::env::current_dir().unwrap().canonicalize().unwrap();
    let resume = on_model(fixture.resume(), "second");
    let cut = |fault| {
        let (status, _) =
            run_managed_create_advance(&fixture.discovery_root, &cwd, &resume, Some(fault));
        assert_eq!(status.code(), Some(86), "{fault}");
    };
    let own = || launch(&fixture, &source.session_id, OBSERVED);
    // The source still runs, then ends by itself, then its stop is begun.
    cut("after_successor_intent_before_source_retirement");
    assert_eq!(own(), found("second", true));
    fixture.release(&source);
    assert_eq!(own(), found("second", true));
    cut("managed_stop:after_stop_receipt_checkpoint");
    assert_eq!(own(), found("second", true));
    let target = fixture.advance(resume.clone());
    fixture.release(&target);
}

#[test]
fn a_session_that_is_still_starting_may_run() {
    let fixture = fixture("resume-launch-starting");
    run_crashing_managed_create(
        &fixture.discovery_root,
        &std::env::current_dir().unwrap().canonicalize().unwrap(),
        &fixture.request,
        "after_create_reservation_before_absence_checkpoint",
    );
    let own = fixture.request.session_id();
    assert_eq!(launch(&fixture, own, OBSERVED), found("first", true));
}
