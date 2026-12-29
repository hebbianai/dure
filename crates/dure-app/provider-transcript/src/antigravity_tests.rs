use super::*;
use crate::{
    ConversationTurnRole, TranscriptRoots, activity_from_file, final_turn, read_roots,
    reads_appended,
};
use serde_json::json;
use std::fs;
use std::path::Path;

fn write_log(brain: &Path, id: &str, records: &[Value]) -> PathBuf {
    let path = brain
        .join(id)
        .join(".system_generated")
        .join("logs")
        .join("transcript_full.jsonl");
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let content = records
        .iter()
        .map(|record| format!("{record}\n"))
        .collect::<String>();
    fs::write(&path, content).unwrap();
    path
}

#[test]
fn unwrap_user_request_strips_framing_and_metadata_and_keeps_plain_text() {
    let framed = "<USER_REQUEST>\nDure inbox message: 0123456789ab\nRead and acknowledge it.\n</USER_REQUEST>\n<ADDITIONAL_METADATA>\nThe current local time is: 2026-12-22T03:14:01+09:00.\n</ADDITIONAL_METADATA>";
    assert_eq!(
        unwrap_user_request(framed),
        "Dure inbox message: 0123456789ab\nRead and acknowledge it."
    );
    assert_eq!(unwrap_user_request("Plain prompt"), "Plain prompt");
    let nested = "<USER_REQUEST>\nCheck </USER_REQUEST> literal\n</USER_REQUEST>\n<ADDITIONAL_METADATA>\nnow\n</ADDITIONAL_METADATA>";
    assert_eq!(unwrap_user_request(nested), "Check </USER_REQUEST> literal");
}

#[test]
fn find_antigravity_conversation_locates_full_transcript_and_rejects_traversal() {
    let brain = tempfile::tempdir().unwrap();
    let id = "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee";
    let path = write_log(brain.path(), id, &[]);
    assert_eq!(find_antigravity_conversation(brain.path(), id), Some(path));
    assert_eq!(find_antigravity_conversation(brain.path(), "absent"), None);
    for invalid in [".", "..", "../escape", "a/b"] {
        assert_eq!(
            find_antigravity_conversation(brain.path(), invalid),
            None,
            "{invalid}"
        );
    }
}

#[test]
fn antigravity_final_turn_extracts_inbox_wake_across_tools_and_background_task_system_message() {
    let state_dir = tempfile::tempdir().unwrap();
    let roots = TranscriptRoots::in_state_directory(state_dir.path());
    let id = "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee";
    let wake = crate::InboxWake::with_person_messages(
        &crate::InboxWake::for_message("0123456789ab"),
        "Message 56 in cnv-fixture:\nHow is the build?\n",
    );
    let framed_wake = format!(
        "<USER_REQUEST>\n{wake}\n</USER_REQUEST>\n<ADDITIONAL_METADATA>\nThe current local time is: 2026-12-22T03:14:01+09:00.\n</ADDITIONAL_METADATA>"
    );
    let path = write_log(
        &roots.antigravity_brain,
        id,
        &[
            json!({
                "step_index": 0,
                "source": "USER_EXPLICIT",
                "type": "USER_INPUT",
                "status": "DONE",
                "created_at": "2026-12-21T08:30:38Z",
                "content": "<USER_REQUEST>\nInitial task\n</USER_REQUEST>"
            }),
            json!({
                "step_index": 1,
                "source": "MODEL",
                "type": "PLANNER_RESPONSE",
                "status": "DONE",
                "created_at": "2026-12-21T08:31:00Z",
                "content": "Initial reply"
            }),
            json!({
                "step_index": 1211,
                "source": "USER_EXPLICIT",
                "type": "USER_INPUT",
                "status": "DONE",
                "created_at": "2026-12-21T18:14:01Z",
                "content": framed_wake
            }),
            json!({
                "step_index": 1212,
                "source": "MODEL",
                "type": "PLANNER_RESPONSE",
                "status": "DONE",
                "created_at": "2026-12-21T18:14:01Z",
                "tool_calls": [
                    { "name": "orchestration_events_read", "args": { "includeInteractions": true } },
                    { "name": "run_command", "args": { "CommandLine": "echo check" } }
                ]
            }),
            json!({
                "step_index": 1213,
                "source": "MODEL",
                "type": "GENERIC",
                "status": "DONE",
                "created_at": "2026-12-21T18:14:15Z",
                "content": "{\"ok\":true}"
            }),
            json!({
                "step_index": 1214,
                "source": "MODEL",
                "type": "GENERIC",
                "status": "RUNNING",
                "created_at": "2026-12-21T18:14:17Z",
                "content": "Tool is running as a background task"
            }),
            json!({
                "step_index": 1215,
                "source": "MODEL",
                "type": "PLANNER_RESPONSE",
                "status": "DONE",
                "created_at": "2026-12-21T18:14:27Z",
                "content": "Interim tool preamble",
                "tool_calls": [
                    { "name": "orchestration_events_read", "args": { "acknowledgement": { "through": 5 } } }
                ]
            }),
            json!({
                "step_index": 1217,
                "source": "SYSTEM",
                "type": "SYSTEM_MESSAGE",
                "status": "DONE",
                "created_at": "2026-12-21T18:14:36Z",
                "content": "Task finished with result"
            }),
            json!({
                "step_index": 1218,
                "source": "MODEL",
                "type": "PLANNER_RESPONSE",
                "status": "DONE",
                "created_at": "2026-12-21T18:14:36Z",
                "content": "The build passed with no errors."
            }),
        ],
    );

    assert!(reads_appended("antigravity"));

    let turn = final_turn::read(&roots, "antigravity", id)
        .unwrap()
        .expect("a completed turn");
    assert_eq!(turn.key, "step-1211");
    assert_eq!(turn.started_at.as_deref(), Some("2026-12-21T18:14:01Z"));
    assert_eq!(turn.finished_at.as_deref(), Some("2026-12-21T18:14:36Z"));
    assert!(turn.inputs_complete);
    assert_eq!(turn.initial_prompt, None);
    assert_eq!(
        turn.inputs,
        [final_turn::InputOrigin::InboxWake(crate::InboxWake {
            reference: "0123456789ab".into(),
            messages: 1,
        })]
    );
    assert_eq!(
        turn.response.as_deref(),
        Some("The build passed with no errors.")
    );

    let transcript = read_roots(&roots, "antigravity", id).unwrap();
    assert_eq!(
        transcript.final_response.as_deref(),
        Some("The build passed with no errors.")
    );
    assert_eq!(transcript.entries[0].role, ConversationTurnRole::User);
    assert_eq!(transcript.entries[0].text, "Initial task");

    let activity = activity_from_file(&path, "antigravity", id).unwrap();
    assert_eq!(activity.tools.len(), 3);
    assert_eq!(activity.tools[0].name, "orchestration_events_read");
    assert_eq!(activity.tools[1].name, "run_command");
    assert_eq!(activity.tools[2].name, "orchestration_events_read");
}

#[test]
fn antigravity_first_turn_keeps_initial_prompt_and_interim_text_updates_after_background_wait() {
    let state_dir = tempfile::tempdir().unwrap();
    let roots = TranscriptRoots::in_state_directory(state_dir.path());
    let id = "bbbbbbbb-cccc-dddd-eeee-ffffffffffff";
    write_log(
        &roots.antigravity_brain,
        id,
        &[
            json!({
                "step_index": 0,
                "source": "USER_EXPLICIT",
                "type": "USER_INPUT",
                "status": "DONE",
                "created_at": "2026-12-21T05:37:46Z",
                "content": "<USER_REQUEST>\nBuild variant A\n</USER_REQUEST>\n<ADDITIONAL_METADATA>\nnow\n</ADDITIONAL_METADATA>"
            }),
            json!({
                "step_index": 66,
                "source": "MODEL",
                "type": "PLANNER_RESPONSE",
                "status": "DONE",
                "created_at": "2026-12-21T05:39:53Z",
                "content": "Installing dependencies while waiting for background task..."
            }),
            json!({
                "step_index": 67,
                "source": "SYSTEM",
                "type": "SYSTEM_MESSAGE",
                "status": "DONE",
                "created_at": "2026-12-21T05:41:09Z",
                "content": "Background task finished"
            }),
            json!({
                "step_index": 115,
                "source": "MODEL",
                "type": "PLANNER_RESPONSE",
                "status": "DONE",
                "created_at": "2026-12-21T05:49:13Z",
                "content": "Built variant A."
            }),
        ],
    );

    let turn = final_turn::read(&roots, "antigravity", id)
        .unwrap()
        .expect("a completed turn");
    assert_eq!(turn.key, "step-0");
    assert_eq!(turn.initial_prompt.as_deref(), Some("Build variant A"));
    assert_eq!(turn.finished_at.as_deref(), Some("2026-12-21T05:49:13Z"));
    assert_eq!(turn.response.as_deref(), Some("Built variant A."));
}

#[test]
fn antigravity_hidden_user_input_separates_turns_and_running_planner_is_not_final() {
    let state_dir = tempfile::tempdir().unwrap();
    let roots = TranscriptRoots::in_state_directory(state_dir.path());
    let id = "11111111-2222-3333-4444-555555555555";
    write_log(
        &roots.antigravity_brain,
        id,
        &[
            json!({
                "step_index": 0,
                "source": "USER_EXPLICIT",
                "type": "USER_INPUT",
                "status": "DONE",
                "created_at": "2026-12-21T05:00:00Z",
                "content": "<USER_REQUEST>\nDure inbox message: abcdef012345\nRead and acknowledge it with the installed dure-orchestration tools.\n</USER_REQUEST>"
            }),
            json!({
                "step_index": 1,
                "source": "MODEL",
                "type": "PLANNER_RESPONSE",
                "status": "DONE",
                "created_at": "2026-12-21T05:00:05Z",
                "content": "First reply"
            }),
            json!({
                "step_index": 2,
                "source": "SYSTEM",
                "type": "USER_INPUT",
                "status": "DONE",
                "created_at": "2026-12-21T05:01:00Z",
                "content": "Internal prompt"
            }),
            json!({
                "step_index": 3,
                "source": "MODEL",
                "type": "PLANNER_RESPONSE",
                "status": "RUNNING",
                "created_at": "2026-12-21T05:01:02Z",
                "content": "Streaming partial"
            }),
        ],
    );

    let turn = final_turn::read(&roots, "antigravity", id)
        .unwrap()
        .expect("previous finished turn remains intact while next runs");
    assert_eq!(turn.key, "step-0");
    assert_eq!(turn.response.as_deref(), Some("First reply"));

    // Once the hidden turn finishes, it must not inherit the prior Work input.
    let path = find_antigravity_conversation(&roots.antigravity_brain, id).unwrap();
    let mut text = fs::read_to_string(&path).unwrap();
    text.push_str(&format!(
        "{}\n",
        json!({
            "step_index": 4,
            "source": "MODEL",
            "type": "PLANNER_RESPONSE",
            "status": "DONE",
            "created_at": "2026-12-21T05:01:05Z",
            "content": "Internal done"
        })
    ));
    fs::write(&path, text).unwrap();

    let turn = final_turn::read(&roots, "antigravity", id)
        .unwrap()
        .expect("hidden turn finished");
    assert_eq!(turn.key, "step-2");
    assert_eq!(turn.inputs, [final_turn::InputOrigin::Provider]);
    assert_eq!(turn.response.as_deref(), Some("Internal done"));
}

#[test]
fn work_needs_the_recorded_person_input_in_the_same_conversation() {
    let brain = tempfile::tempdir().unwrap();
    let read = || AntigravityWorkInputs::read(brain.path(), "conversation");
    let bare = crate::InboxWake::for_message("0123456789ab");
    let text = crate::InboxWake::with_person_messages(&bare, "Message 1 in dm:\nThe words\n");
    let input = |message: &str| {
        json!({
            "source": "USER_EXPLICIT", "type": "USER_INPUT", "status": "DONE",
            "content": format!("<USER_REQUEST>\n{message}\n</USER_REQUEST>\n<ADDITIONAL_METADATA>context</ADDITIONAL_METADATA>")
        })
    };
    write_log(brain.path(), "other", &[input(&text)]);
    assert!(read().is_none());
    let mut records = vec![json!({"type": "GENERIC", "content": text})];
    for (field, other) in [
        ("source", "SYSTEM"),
        ("type", "PLANNER_RESPONSE"),
        ("status", "CANCELED"),
    ] {
        let mut step = input(&text);
        step[field] = json!(other);
        records.push(step);
    }
    let path = write_log(brain.path(), "conversation", &records[..3]);
    assert_eq!(read().unwrap().recorded("0123456789ab", 0), Some(false));
    write_log(brain.path(), "conversation", &records);
    assert_eq!(read().unwrap().recorded("0123456789ab", 0), None);
    records.push(input(&text.replace("The words", "Other words")));
    write_log(brain.path(), "conversation", &records);
    assert_eq!(read().unwrap().recorded("0123456789ab", 0), Some(true));
    fs::write(&path, format!("{}\n{{", input("unrelated"))).unwrap();
    assert_eq!(read().unwrap().recorded("0123456789ab", 0), None);
    records.push(input(&text));
    write_log(brain.path(), "conversation", &records);
    assert_eq!(read().unwrap().recorded("0123456789ab", 0), Some(true));
}

#[test]
fn a_readable_tail_after_old_damage_covers_new_work_and_is_cached() {
    let brain = tempfile::tempdir().unwrap();
    let path = write_log(brain.path(), "conversation", &[]);
    let record = json!({"created_at":"2026-12-21T00:00:00Z","type":"GENERIC"});
    let read = || AntigravityWorkInputs::read(brain.path(), "conversation").unwrap();
    let after = 1_798_358_400_000;
    for large in [false, true] {
        let mut contents = format!("broken\n{record}\n");
        if large {
            let step = format!(
                "{}\n",
                json!({
                    "type":"GENERIC","content":"x".repeat(2000),
                    "created_at":"2026-12-21T00:00:00Z"
                })
            );
            let count = (crate::MAX_TRANSCRIPT_PAGE_SOURCE_BYTES as usize).div_ceil(step.len());
            contents.push_str(&step.repeat(count));
        }
        fs::write(&path, contents).unwrap();
        let start = std::time::Instant::now();
        let inputs = read();
        let cold = start.elapsed();
        let start = std::time::Instant::now();
        assert!(std::sync::Arc::ptr_eq(&inputs, &read()));
        eprintln!(
            "Work record {} bytes, first {cold:?}, cached {:?}",
            fs::metadata(&path).unwrap().len(),
            start.elapsed()
        );
        assert_eq!(inputs.recorded("absent", after), Some(false));
        assert_eq!(inputs.recorded("absent", 0), None);
    }
}

#[test]
fn joined_inputs_keep_each_wake_but_only_new_input_reveals_the_resumed_queue() {
    let brain = tempfile::tempdir().unwrap();
    let wake = |reference| {
        crate::InboxWake::with_person_messages(
            &crate::InboxWake::for_message(reference),
            "the words",
        )
    };
    let text = format!("{}\n\n{}", wake("000000000002"), wake("000000000003"));
    let step = |text: &str, time| {
        json!({
            "type":"USER_INPUT", "source":"USER_EXPLICIT", "status":"DONE",
            "created_at":time, "content":format!("<USER_REQUEST>\n{text}\n</USER_REQUEST>")
        })
    };
    let read = || AntigravityWorkInputs::read(brain.path(), "joined").unwrap();
    let resumed = chrono::DateTime::parse_from_rfc3339("2026-12-27T17:05:30.2+09:00")
        .unwrap()
        .timestamp_millis();
    let queued = step(&text, "2026-12-27T17:05:28.2+09:00");
    write_log(brain.path(), "joined", std::slice::from_ref(&queued));
    let before = read();
    assert!(!before.has_input_since(resumed));
    let path = write_log(
        brain.path(),
        "joined",
        &[
            queued,
            step(crate::InboxWake::RESUME, "2026-12-27T17:05:41.9+09:00"),
        ],
    );
    let after = read();
    assert!(after.has_input_since(resumed));
    assert_eq!(after.recorded("000000000002", 0), Some(true));
    assert_eq!(after.recorded("000000000003", 0), Some(true));
    assert_eq!(after.recorded("000000000004", 0), Some(false));
    let activity = activity_from_file(&path, "antigravity", "joined").unwrap();
    let resume = activity.transcript.entries.last().unwrap();
    assert_eq!(resume.text, crate::InboxWake::RESUME);
    assert!(matches!(
        resume.origin,
        Some(crate::TranscriptEntryOrigin::InboxWake { ref reference, messages: 1 })
            if reference == "resume"
    ));
    assert_eq!(after.recorded("resume", 0), Some(false));
}

/// `/model` and `/effort` in agy (1.6.4) show in the next reply's model ID.
#[test]
fn a_conversation_goes_on_with_the_model_and_level_of_its_latest_reply() {
    use crate::{
        ProviderSessionSettings, ProviderTurnRun, SessionModel, read_latest_turn_run,
        read_session_model_roots, read_session_settings_roots,
    };
    let state = tempfile::tempdir().unwrap();
    let roots = TranscriptRoots::in_state_directory(state.path());
    let id = "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee";
    let prompt = |at: &str| {
        json!({"source": "USER_EXPLICIT", "type": "USER_INPUT", "status": "DONE",
            "created_at": at, "content": "<USER_REQUEST>\ngo\n</USER_REQUEST>"})
    };
    let reply = |at: &str, model: &str| {
        json!({"source": "MODEL", "type": "PLANNER_RESPONSE", "status": "DONE",
            "created_at": at, "model": model, "content": "hello there"})
    };
    let settings = |since| read_session_settings_roots(&roots, "antigravity", id, since).unwrap();
    let ran = |model: &str, effort: &str| ProviderSessionSettings {
        model: Some(model.into()),
        effort: Some(effort.into()),
    };
    let mut records = vec![
        prompt("2026-12-28T02:00:00Z"),
        reply("2026-12-28T02:00:01Z", "gemini-4-neon-medium"),
        prompt("2026-12-28T02:01:00Z"),
        reply("2026-12-28T02:01:01Z", "gemini-4-carbon-xhigh"),
        prompt("2026-12-28T02:02:00Z"),
    ];
    let path = write_log(&roots.antigravity_brain, id, &records);
    assert_eq!(settings(None), ran("gemini-4-carbon", "xhigh"));
    // A reply to a request from before the pick says nothing about it,
    // even when a streaming RUNNING planner step sits between prompt and DONE.
    let asked = crate::unix_ms("2026-12-28T02:01:00Z").unwrap();
    let replied = crate::unix_ms("2026-12-28T02:01:01Z").unwrap();
    assert_eq!(settings(Some(asked)), ran("gemini-4-carbon", "xhigh"));
    assert_eq!(settings(Some(replied)), Default::default());
    assert_eq!(settings(Some(replied + 1)), Default::default());
    let streamed = vec![
        prompt("2026-12-28T02:01:00Z"),
        json!({"source": "MODEL", "type": "PLANNER_RESPONSE", "status": "RUNNING",
            "created_at": "2026-12-28T02:01:01Z", "model": "gemini-4-carbon-xhigh"}),
        reply("2026-12-28T02:01:02Z", "gemini-4-carbon-xhigh"),
    ];
    write_log(&roots.antigravity_brain, id, &streamed);
    assert_eq!(settings(Some(asked)), ran("gemini-4-carbon", "xhigh"));
    assert_eq!(settings(Some(replied)), Default::default());
    write_log(&roots.antigravity_brain, id, &records);
    assert_eq!(
        read_session_model_roots(&roots, "antigravity", id, None),
        Ok(SessionModel::Recorded("gemini-4-carbon".into()))
    );
    let run = |model: &str, effort: Option<&str>, at: &str, asked: &str| {
        Ok(Some(ProviderTurnRun {
            model: Some(model.into()),
            effort: effort.map(Into::into),
            recorded_at: Some(at.into()),
            asked_at: Some(asked.into()),
        }))
    };
    let latest = || read_latest_turn_run(&path, "antigravity", |_| true);
    assert_eq!(
        latest(),
        run(
            "gemini-4-carbon",
            Some("xhigh"),
            "2026-12-28T02:01:01Z",
            "2026-12-28T02:01:00Z"
        )
    );
    // A model without a level can't be started with the level from before.
    records.push(reply("2026-12-28T02:02:01Z", "gemini-pro-orchestrator"));
    write_log(&roots.antigravity_brain, id, &records);
    assert_eq!(settings(None), Default::default());
    assert_eq!(
        latest(),
        run(
            "gemini-pro-orchestrator",
            None,
            "2026-12-28T02:02:01Z",
            "2026-12-28T02:02:00Z"
        )
    );
}

/// A model picked with `/model` is known from the next prompt, also where its
/// turn ran out of quota and left no reply. What the person writes is not it.
#[test]
fn a_prompt_names_the_model_picked_before_it() {
    use crate::{SessionModel, read_session_model_roots};
    let state = tempfile::tempdir().unwrap();
    let roots = TranscriptRoots::in_state_directory(state.path());
    let id = "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee";
    let change = |to: &str| {
        format!(
            "<USER_SETTINGS_CHANGE>\nThe user changed setting `Model Selection` from \
             Gemini 4 Neon (High) to {to}. No need to comment on this change if the user \
             doesn't ask about it.\n</USER_SETTINGS_CHANGE>"
        )
    };
    let prompt = |text: &str, added: &str| {
        json!({"source": "USER_EXPLICIT", "type": "USER_INPUT", "status": "DONE",
            "created_at": "2026-12-28T02:01:00Z",
            "content": format!("<USER_REQUEST>\n{text}\n</USER_REQUEST>\n{added}")})
    };
    let failed = json!({"source": "SYSTEM", "type": "ERROR_MESSAGE", "status": "DONE",
        "created_at": "2026-12-28T02:01:01Z", "error_code": 429,
        "error": "API error (attempt 1): Error 429"});
    let reply = json!({"source": "MODEL", "type": "PLANNER_RESPONSE", "status": "DONE",
        "created_at": "2026-12-28T02:00:01Z", "model": "gemini-4-neon-high", "content": "hello"});
    let model = |records: &[Value]| {
        write_log(&roots.antigravity_brain, id, records);
        read_session_model_roots(&roots, "antigravity", id, None).unwrap()
    };
    let picked = prompt("go", &change("Gemini 3.6 Flash (Medium)"));
    let shown = SessionModel::Shown("Gemini 3.6 Flash (Medium)".into());
    let ran = SessionModel::Recorded("gemini-4-neon".into());
    assert_eq!(
        model(&[reply.clone(), picked.clone(), failed.clone()]),
        shown
    );
    // The next prompt fails on the same model and names none.
    assert_eq!(
        model(&[
            reply.clone(),
            picked.clone(),
            failed.clone(),
            prompt("again", ""),
            failed.clone()
        ]),
        shown
    );
    assert_eq!(model(&[picked, reply.clone()]), ran);
    let unlevelled = json!({"source": "MODEL", "type": "PLANNER_RESPONSE", "status": "DONE",
        "created_at": "2026-12-28T02:02:01Z", "model": "gemini-pro-orchestrator"});
    assert_eq!(
        model(&[reply.clone(), unlevelled]),
        SessionModel::Recorded("gemini-pro-orchestrator".into())
    );
    let quoted = prompt(&change("Gemini 3.6 Flash (Medium)"), "");
    assert_eq!(model(&[reply, quoted, failed]), ran);
}
