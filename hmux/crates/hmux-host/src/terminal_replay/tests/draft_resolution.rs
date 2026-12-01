use super::*;
use crate::local_protocol::{HeldDraftProjection, MAX_HELD_DRAFT_PREVIEW_CHARS};

const DIALOG_OPEN: &[u8] = b"\x1b]7501;state=blocked:app=claude-code\x07";

/// A provider waiting at its prompt whose person left `text` unsent there,
/// holding one inbox message.
fn held_behind(text: &str) -> (TerminalReplay, AgentRuntimeStateProjection) {
    let (mut replay, _) = provider_ready_for_agent_prompt();
    assert_eq!(
        replay
            .record_controller_draft_edit(
                ControllerDraftEdit::inserted(text),
                ProgramStatusRead::Settled,
            )
            .unwrap(),
        None,
        "a draft that holds nothing is not published"
    );
    let held = replay
        .hold_agent_prompt(AgentPromptKey::of(b"Dure inbox message: 0123"), 1_000)
        .unwrap()
        .expect("the held message is published");
    (replay, held)
}

fn draft_of(projection: &AgentRuntimeStateProjection) -> Option<&HeldDraftProjection> {
    projection.held_prompts.as_ref()?.draft.as_ref()
}

fn preview_of(projection: &AgentRuntimeStateProjection) -> Option<&str> {
    draft_of(projection).map(|draft| draft.preview.as_str())
}

fn edit(replay: &mut TerminalReplay, edit: ControllerDraftEdit) -> AgentRuntimeStateProjection {
    replay
        .record_controller_draft_edit(edit, ProgramStatusRead::Settled)
        .unwrap()
        .expect("a change to a draft that holds prompts is published")
}

#[test]
fn the_draft_that_holds_prompts_is_published_and_each_change_is_a_new_revision() {
    let (mut replay, held) = held_behind("fix the flaky test");
    let first = draft_of(&held)
        .expect("a counted draft is published")
        .clone();
    assert_eq!(first.preview, "fix the flaky test");

    let typed = edit(&mut replay, ControllerDraftEdit::inserted("!"));
    assert_eq!(preview_of(&typed), Some("fix the flaky test!"));
    assert_eq!(typed.revision, held.revision + 1);
    let second = draft_of(&typed).unwrap().revision;
    assert_ne!(second, first.revision);

    // The same text again is still a different draft: a decision made about
    // the first one was made before the person changed it.
    let erased = edit(&mut replay, ControllerDraftEdit::Erased(1));
    assert_eq!(preview_of(&erased), Some("fix the flaky test"));
    let third = draft_of(&erased).unwrap().revision;
    assert!(third != first.revision && third != second);

    // A key the Host cannot follow takes the preview away; the count stays.
    let lost = edit(&mut replay, ControllerDraftEdit::EditedUncounted);
    assert_eq!(lost.held_prompts.as_ref().map(|held| held.count), Some(1));
    assert_eq!(draft_of(&lost), None);
}

#[test]
fn a_long_draft_shows_only_its_start() {
    let long = format!("{}tail", "a".repeat(MAX_HELD_DRAFT_PREVIEW_CHARS));
    let (_, held) = held_behind(&long);
    let preview = preview_of(&held).unwrap();
    assert_eq!(preview.chars().count(), MAX_HELD_DRAFT_PREVIEW_CHARS + 1);
    assert!(preview.ends_with("a…"), "{preview}");
}

#[test]
fn a_decision_lands_only_on_the_current_counted_draft_with_no_dialog_open() {
    let (mut replay, held) = held_behind("ship it");
    let revision = draft_of(&held).unwrap().revision;
    assert!(replay.draft_resolution_admitted(revision));
    assert!(!replay.draft_resolution_admitted(revision + 1));

    // A dialog the program reports open would take the keys.
    replay.ingest_output(DIALOG_OPEN).unwrap();
    assert!(!replay.draft_resolution_admitted(revision));
    replay
        .ingest_output(b"\x1b]7501;state=idle:app=claude-code\x07")
        .unwrap();
    assert!(replay.draft_resolution_admitted(revision));

    // Any change to the draft retires the revision the person saw.
    edit(&mut replay, ControllerDraftEdit::inserted("!"));
    assert!(!replay.draft_resolution_admitted(revision));
}

#[test]
fn a_draft_the_host_cannot_follow_takes_no_decision() {
    let (mut replay, held) = held_behind("ship it");
    let revision = draft_of(&held).unwrap().revision;
    edit(&mut replay, ControllerDraftEdit::InsertedUncounted);
    assert!(!replay.draft_resolution_admitted(revision));
    let current = replay.draft_revision;
    assert!(
        !replay.draft_resolution_admitted(current),
        "an uncounted draft takes no decision at any revision"
    );
}

#[test]
fn an_open_approval_takes_no_decision() {
    let (mut replay, held) = held_behind("ship it");
    let revision = draft_of(&held).unwrap().revision;
    let mut report = state_report(
        AgentRuntimeActivity::Waiting,
        AgentRuntimeAttention::ApprovalRequired,
        false,
    );
    report.approval_request = None;
    applied(replay.apply_agent_state_report(report).unwrap());
    assert!(!replay.draft_resolution_admitted(revision));
}

#[test]
fn sending_or_erasing_the_counted_draft_releases_what_it_held() {
    let (mut replay, held) = held_behind("abc");
    let revision = draft_of(&held).unwrap().revision;
    // The keys a Clear writes: one Backspace per counted character.
    let cleared = edit(&mut replay, ControllerDraftEdit::Erased(3));
    assert_eq!(cleared.held_prompts, None);
    assert!(!replay.has_unsubmitted_controller_draft());
    assert!(!replay.draft_resolution_admitted(revision));

    let (mut replay, held) = held_behind("abc");
    let revision = draft_of(&held).unwrap().revision;
    let sent = replay
        .record_controller_submit(SubmitWrite::OrdinaryEnter, ProgramStatusRead::Settled)
        .unwrap()
        .expect("the submit releases the held message");
    assert_eq!(sent.held_prompts, None);
    assert!(!replay.draft_resolution_admitted(revision));
}

/// A draft is offered only while every published preview would validate on
/// the wire: one that previews as nothing (a pasted blank line erased to its
/// carriage return, spaces) is never published, so no subscriber's frame
/// fails to encode.
#[test]
fn a_draft_with_nothing_to_show_is_never_published() {
    let (mut replay, _) = provider_ready_for_agent_prompt();
    replay
        .record_controller_draft_edit(
            ControllerDraftEdit::inserted("\r\n"),
            ProgramStatusRead::Settled,
        )
        .unwrap();
    replay
        .record_controller_draft_edit(ControllerDraftEdit::Erased(1), ProgramStatusRead::Settled)
        .unwrap();
    let held = replay
        .hold_agent_prompt(AgentPromptKey::of(b"Dure inbox message: 0123"), 1_000)
        .unwrap()
        .expect("the held message is published");
    assert_eq!(held.held_prompts.as_ref().map(|held| held.count), Some(1));
    assert_eq!(draft_of(&held), None);
    assert!(!replay.draft_resolution_admitted(replay.draft_revision));

    for blank in ["   ", "\t\n"] {
        let (replay, held) = held_behind(blank);
        assert_eq!(draft_of(&held), None, "{blank:?}");
        assert!(!replay.draft_resolution_admitted(replay.draft_revision));
    }
}

#[test]
fn escape_or_another_key_that_inserts_nothing_retires_the_draft_until_an_edit() {
    for key in ["escape", "ctrl+c"] {
        let (mut replay, held) = held_behind("fix the flaky test");
        let shown = draft_of(&held).unwrap().revision;
        // In a vim-mode line editor Escape leaves insert mode and Backspace
        // then only moves the cursor: Clear would erase nothing.
        let after = match key {
            "escape" => replay.record_controller_interrupt_request(),
            _ => replay.record_controller_non_inserting_key(),
        }
        .unwrap()
        .expect("the preview leaving is published");
        assert_eq!(draft_of(&after), None, "{key}");
        assert_eq!(after.held_prompts.as_ref().map(|held| held.count), Some(1));
        assert!(!replay.draft_resolution_admitted(shown), "{key}");
        assert!(
            !replay.draft_resolution_admitted(replay.draft_revision),
            "{key}: no revision resolves it until the person edits again"
        );

        let edited = edit(&mut replay, ControllerDraftEdit::inserted("!"));
        let again = draft_of(&edited).expect("an edit offers it again");
        assert_eq!(again.preview, "fix the flaky test!");
        assert!(again.revision != shown);
        assert!(replay.draft_resolution_admitted(again.revision));
    }
}

#[test]
fn a_draft_ending_in_a_backslash_is_not_offered() {
    // Backslash and Enter insert a newline in some line editors: Send would
    // not submit, yet the Host would release what the draft held.
    let (replay, held) = held_behind("continue on the next line \\");
    assert_eq!(draft_of(&held), None);
    assert!(!replay.draft_resolution_admitted(replay.draft_revision));

    let (mut replay, held) = held_behind("a \\ in the middle");
    assert!(draft_of(&held).is_some());
    let ended = edit(&mut replay, ControllerDraftEdit::inserted(" \\"));
    assert_eq!(draft_of(&ended), None);
    let erased = edit(&mut replay, ControllerDraftEdit::Erased(2));
    assert!(draft_of(&erased).is_some());
}

#[test]
fn a_draft_too_long_for_a_bounded_clear_is_not_offered() {
    use super::super::draft_resolution::MAX_RESOLVABLE_DRAFT_CHARS;

    let (replay, held) = held_behind(&"x".repeat(MAX_RESOLVABLE_DRAFT_CHARS));
    assert!(draft_of(&held).is_some());
    assert!(replay.draft_resolution_admitted(draft_of(&held).unwrap().revision));
    let (replay, held) = held_behind(&"x".repeat(MAX_RESOLVABLE_DRAFT_CHARS + 1));
    assert_eq!(draft_of(&held), None);
    assert!(!replay.draft_resolution_admitted(replay.draft_revision));
}

#[test]
fn no_two_drafts_in_one_host_share_a_revision() {
    let (_, first) = held_behind("same text");
    let (_, second) = held_behind("same text");
    assert_ne!(
        draft_of(&first).unwrap().revision,
        draft_of(&second).unwrap().revision,
        "a decision about one replay's draft never matches another's"
    );
}
