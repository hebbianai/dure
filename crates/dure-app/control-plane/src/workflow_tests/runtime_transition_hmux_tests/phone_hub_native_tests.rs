//! The backend's phone hub serving a paired phone from real Hmux sessions,
//! with no desktop app running.

use super::*;
use crate::phone_hub::test_support::{Phone, operation, relay, turn_on};
use dure_hub_protocol::conversation::{
    AgentPromptState, ConversationRefusal, HubAgentPromptResult, HubConversationTranscriptResult,
    TranscriptOutcome, read_prompt,
};
use dure_hub_protocol::frame;
use dure_hub_protocol::hello::HubRequest;
use dure_hub_protocol::prompt_image::{PromptImageHeader, write_image};
use dure_hub_protocol::session_file::{
    MAX_RESULT_BYTES, SessionFile, SessionFileResult, released_phone, write_file,
};
use std::time::{Duration, Instant};

/// With no app running, a phone paired with the backend's hub lists this
/// box's agent, reads its conversation, sends it a prompt, one with a
/// picture, and answers its approval, through a real relay to a real Hmux Host. The provider is a
/// fixture that records the bytes typed into its terminal, so the test sees
/// what reached it, and that draws the approval's dialog. The phone names the approval by the Host's attention id,
/// as a push about it does.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "requires isolated real Hmux; run pnpm test:hmux-phone-hub-native"]
async fn phone_hub_serves_a_phone_from_real_hmux_with_no_app() {
    let hosted = hosted(|root| {
        format!(
            r#"#!/bin/sh
stty raw -echo
rule() {{ printf "$1%.0s" $(seq "$(stty size | cut -d' ' -f2)"); }}
typed='{}'
exec 3<&0
(
  while [ ! -e "$typed.ask" ]; do sleep 0.05; done
  printf '\033[2J\033[H'; rule ─ <&3; printf '\r\n Bash command\r\n'; rule ╌ <&3
  printf '\r\n cargo test\r\n'; rule ╌ <&3
  printf '\r\n Do you want to proceed?\r\n ❯ 1. Yes\r\n   2. No\r\n\r\n esc to cancel\033[7;2H'
  printf '\033]7501;state=blocked:kind=permission:msg=YXBwcm92ZSBCYXNoOiBjYXJnbyB0ZXN0\007'
) &
exec cat > "$typed"
"#,
            root.join("typed-into-claude").display()
        )
    })
    .await;
    let Hosted {
        hmux,
        source,
        phone,
        dure_home,
        ..
    } = &hosted;
    let typed = hmux.root.join("typed-into-claude");

    // List: the agent is this box's, and offers a chat and approval answers.
    let entry = hosted.entry().await;
    assert_eq!(entry.provider_id, "claude");
    assert!(entry.conversation && entry.approval_answer);

    // Read: the conversation the Host reported, from its transcript.
    let transcript: HubConversationTranscriptResult = phone
        .ask(HubRequest::ConversationTranscriptV1 {
            box_id: entry.box_id.clone(),
            workspace_id: entry.workspace_id.clone(),
            session_id: entry.session_id.clone(),
            limit: Some(50),
            after: None,
            person_views: None,
        })
        .await;
    assert_eq!(
        transcript.outcome,
        TranscriptOutcome::Transcript,
        "{transcript:?}"
    );
    assert_eq!(transcript.conversation_id.as_deref(), Some(CONVERSATION));
    assert_eq!(transcript.entries.len(), 2);
    assert_eq!(
        transcript.final_response.as_deref(),
        Some("The menu is fixed.")
    );

    // Send: the prompt reaches the provider's terminal.
    let sent: HubAgentPromptResult = phone
        .ask(HubRequest::AgentPromptV1 {
            box_id: entry.box_id.clone(),
            workspace_id: entry.workspace_id.clone(),
            session_id: entry.session_id.clone(),
            text: "Run the tests again".into(),
            expected_terminal_epoch: entry.terminal_epoch.clone(),
            expected_conversation_id: Some(CONVERSATION.into()),
        })
        .await;
    assert_eq!(sent.state, AgentPromptState::WrittenToPty, "{sent:?}");
    wait_typed(&typed, |bytes| {
        String::from_utf8_lossy(bytes).contains("Run the tests again")
    });
    // The provider takes it up and ends its turn, as Claude's hooks report:
    // only then does the Host take the next prompt.
    for (activity, completed) in [
        (hmux_client::AgentRuntimeActivity::Working, false),
        (hmux_client::AgentRuntimeActivity::Waiting, true),
    ] {
        state_reporter::report_conversation(
            hmux,
            source,
            activity,
            hmux_client::AgentRuntimeAttention::None,
            completed,
            Some(CONVERSATION),
        );
    }

    // Send with a picture (#1749): saved privately with the app's chat
    // attachments, and named in the prompt by its path, as a paste into the
    // desktop's composer is.
    assert!(entry.prompt_images);
    let pictured = phone.clone();
    let request = HubRequest::AgentPromptV2 {
        box_id: entry.box_id.clone(),
        workspace_id: entry.workspace_id.clone(),
        session_id: entry.session_id.clone(),
        text: "What is on this screen?".into(),
        expected_terminal_epoch: entry.terminal_epoch.clone(),
        expected_conversation_id: Some(CONVERSATION.into()),
        images: vec![PromptImageHeader {
            media_type: "image/png".into(),
            bytes: PICTURE.len() as u64,
        }],
    };
    let sent = tokio::task::spawn_blocking(move || {
        let mut stream = pictured.connect(request);
        write_image(&mut stream, PICTURE).unwrap();
        read_prompt(&mut stream).unwrap()
    })
    .await
    .unwrap();
    assert_eq!(sent.state, AgentPromptState::WrittenToPty, "{sent:?}");
    let saved: Vec<_> = fs::read_dir(dure_home.join("chat-attachments"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    assert_eq!(saved.len(), 1, "{saved:?}");
    let picture = saved[0].join("0-image.png");
    assert_eq!(fs::read(&picture).unwrap(), PICTURE);
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&saved[0]), 0o700);
        assert_eq!(mode(&picture), 0o600);
    }
    let reference = format!(
        "Read the attached image 1 before starting: {}",
        picture.display()
    );
    let after_prompt = wait_typed(&typed, |bytes| {
        let text = String::from_utf8_lossy(bytes);
        text.contains("What is on this screen?") && text.contains(&reference)
    });

    // Approve: the approval the Host names, answered with Claude's key.
    let asked = json!({
        "hook_event_name": "PermissionRequest", "session_id": CONVERSATION,
        "tool_name": "Bash", "tool_input": { "command": "cargo test" },
    });
    let request = dure_provider_hooks::claude::claude_hook_report(&asked, None)
        .unwrap()
        .and_then(|claude| claude.report.approval_request)
        .expect("Claude asks for an approval");
    let runtime = || {
        hmux_client::inspect_local_session(
            &hmux_client::LocalSessionCatalog::new(&hmux.discovery),
            hmux.session(source),
        )
        .agent_runtime_state
        .expect("the agent runs")
    };
    state_reporter::report_approval(hmux, source, CONVERSATION, request, || {
        fs::write(typed.with_extension("ask"), "").unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        while runtime().program_status.is_none() {
            assert!(Instant::now() < deadline, "the Host never read the dialog");
            std::thread::sleep(Duration::from_millis(50));
        }
    });
    let attention_id = runtime()
        .attention_id
        .expect("the Host names the approval it projects");
    let allow = |shown| HubRequest::AgentApprovalAnswerV1 {
        box_id: entry.box_id.clone(),
        workspace_id: entry.workspace_id.clone(),
        session_id: entry.session_id.clone(),
        expected_terminal_epoch: entry.terminal_epoch.clone(),
        attention_id: attention_id.clone(),
        choice: "approve".into(),
        shown,
    };
    // An answer from a phone the person has not allowed is refused.
    let early: HubAgentPromptResult = phone.ask(allow(None)).await;
    assert_eq!(
        early.code,
        Some(ConversationRefusal::PhoneNotAllowed),
        "{early:?}"
    );
    hosted.allow_the_phone();
    // An Allow under another scope than the request's is not typed.
    let refused: HubAgentPromptResult = phone
        .ask(allow(Some(dure_hub_protocol::allow::AllowShown {
            scope: "turn".into(),
            partial: false,
            rule: None,
            files: false,
            diffs: false,
        })))
        .await;
    assert_eq!(
        refused.code,
        Some(ConversationRefusal::UnsupportedRuntime),
        "{refused:?}"
    );
    let answered: HubAgentPromptResult = phone.ask(allow(None)).await;
    assert_eq!(
        answered.state,
        AgentPromptState::WrittenToPty,
        "{answered:?}"
    );
    wait_typed(&typed, |bytes| {
        bytes.len() > after_prompt.len() && bytes[after_prompt.len()..] == *b"1"
    });

    hosted.end().await;
}

/// A provider that draws Claude's dialog for "Which database?" once
/// `typed`.ask appears, and records in `typed` what is typed into it.
pub(super) fn asking_provider(typed: &Path) -> String {
    format!(
        r#"#!/bin/sh
stty raw -echo
rule() {{ printf "$1%.0s" $(seq "$(stty size | cut -d' ' -f2)"); }}
typed='{}'
exec 3<&0
(
  while [ ! -e "$typed.ask" ]; do sleep 0.05; done
  printf '\033[2J\033[H'; rule ─ <&3
  printf '\r\n  Ask · Database\r\n\r\n  Which database?\r\n  ❯ 1. PostgreSQL\r\n       Relational\r\n'
  printf '    2. SQLite\r\n    3. Type something else\r\n\r\n  ↑/↓ to navigate · enter to select · esc to cancel'
  printf '\033[5;3H\033]7501;state=blocked:kind=question:msg=%s\007' \
    YW5zd2VyOiBXaGljaCBkYXRhYmFzZT8gKFBvc3RncmVTUUwgwrcgU1FMaXRlKQ==
) &
exec cat > "$typed"
"#,
        typed.display()
    )
}

/// With no app running, a phone answers the question of a real Hmux Host's
/// agent by the label its card shows (#2011): the Host finds that option in
/// the question it holds and types its key. A label or a question it does not
/// hold is refused with nothing typed, and of two answers sent at once one is
/// typed and the other hears that the question was answered.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "requires isolated real Hmux; run pnpm test:hmux-phone-hub-native"]
async fn phone_hub_answers_a_question_once_from_real_hmux_with_no_app() {
    use dure_phone_hub::conversation::{
        ConversationSink, LocalConversations, QuestionAnswerRequest,
    };
    use dure_phone_hub::permission::PhonePermission;
    let hosted = hosted(|root| asking_provider(&root.join("typed-into-claude"))).await;
    let Hosted {
        hmux,
        source,
        phone,
        ..
    } = &hosted;
    let typed = hmux.root.join("typed-into-claude");
    let entry = hosted.entry().await;
    assert!(entry.question_answer);

    let asked = json!({
        "hook_event_name": "PermissionRequest", "session_id": CONVERSATION,
        "tool_name": "AskUserQuestion", "tool_input": { "questions": [{
            "question": "Which database?", "header": "Database", "multiSelect": false,
            "options": [
                { "label": "PostgreSQL", "description": "Relational" },
                { "label": "SQLite" },
            ],
        }] },
    });
    let request = dure_provider_hooks::claude::claude_hook_report(&asked, None)
        .unwrap()
        .and_then(|claude| claude.report.question_request)
        .expect("Claude asks a question");
    let runtime = || {
        hmux_client::inspect_local_session(
            &hmux_client::LocalSessionCatalog::new(&hmux.discovery),
            hmux.session(source),
        )
        .agent_runtime_state
        .expect("the agent runs")
    };
    state_reporter::report_question(hmux, source, CONVERSATION, request, || {
        fs::write(typed.with_extension("ask"), "").unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        while runtime().program_status.is_none() {
            assert!(Instant::now() < deadline, "the Host never read the dialog");
            std::thread::sleep(Duration::from_millis(50));
        }
    });
    let attention_id = runtime().attention_id.expect("the Host names the question");
    let pick = |question: &str, option: &str| {
        phone.ask::<HubAgentPromptResult>(HubRequest::AgentQuestionAnswerV1 {
            box_id: entry.box_id.clone(),
            workspace_id: entry.workspace_id.clone(),
            session_id: entry.session_id.clone(),
            expected_terminal_epoch: entry.terminal_epoch.clone(),
            attention_id: attention_id.clone(),
            question: question.into(),
            option: option.into(),
        })
    };
    // Not from a phone the person has not allowed to answer.
    let early = pick("Which database?", "SQLite").await;
    assert_eq!(
        early.code,
        Some(ConversationRefusal::PhoneNotAllowed),
        "{early:?}"
    );
    hosted.allow_the_phone();
    for (question, option) in [("Which database?", "MySQL"), ("Which cache?", "SQLite")] {
        let refused = pick(question, option).await;
        assert_eq!(
            refused.code,
            Some(ConversationRefusal::AttentionChanged),
            "{refused:?}"
        );
    }
    let catalog = OnlyCatalog(hmux.discovery.clone());
    let removed = tokio::task::spawn_blocking({
        let request = QuestionAnswerRequest {
            workspace_id: entry.workspace_id.clone(),
            session_id: entry.session_id.clone(),
            expected_terminal_epoch: entry.terminal_epoch.clone(),
            attention_id: attention_id.clone(),
            question: "Which database?".into(),
            option: "SQLite".into(),
        };
        move || {
            LocalConversations::new(
                Arc::new(catalog),
                dure_agent_transcripts::TranscriptLocations::from_environment(),
            )
            .question_answer(request, &PhonePermission::told_by(|| false))
        }
    })
    .await
    .unwrap();
    assert_eq!(
        removed.code,
        Some(ConversationRefusal::UnsupportedRuntime),
        "a phone removed after its answer was taken in: {removed:?}"
    );
    assert_eq!(fs::read(&typed).unwrap_or_default(), b"");

    let (one, other) = tokio::join!(
        pick("Which database?", "SQLite"),
        pick("Which database?", "PostgreSQL")
    );
    let (written, refused, key) = if one.state == AgentPromptState::WrittenToPty {
        (one, other, b"2")
    } else {
        (other, one, b"1")
    };
    assert_eq!(written.state, AgentPromptState::WrittenToPty, "{written:?}");
    assert_eq!(
        refused.code,
        Some(ConversationRefusal::AttentionChanged),
        "{refused:?}"
    );
    wait_typed(&typed, |bytes| !bytes.is_empty());
    let again = pick("Which database?", "SQLite").await;
    assert_eq!(
        again.code,
        Some(ConversationRefusal::AttentionChanged),
        "{again:?}"
    );
    assert_eq!(fs::read(&typed).unwrap(), key);

    hosted.end().await;
}

/// With no app running, a picture pasted into the agent's terminal on the
/// phone is saved by the backend itself (#1779): privately, in a new folder
/// of the system's temporary folder, answered by the path the session's
/// process reads it by, for the phone to type. One fenced on another process
/// is not kept.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "requires isolated real Hmux; run pnpm test:hmux-phone-hub-native"]
async fn phone_hub_saves_a_terminal_paste_from_real_hmux_with_no_app() {
    let hosted = hosted(|root| {
        format!(
            "#!/bin/sh\nexec cat > '{}'\n",
            root.join("typed-into-claude").display()
        )
    })
    .await;
    let entry = hosted.entry().await;
    assert!(entry.paste_images);
    let paste = |terminal_epoch: &str| {
        let pasting = hosted.phone.clone();
        let request = HubRequest::StageSessionFileV2 {
            box_id: entry.box_id.clone(),
            workspace_id: entry.workspace_id.clone(),
            session_id: entry.session_id.clone(),
            expected_terminal_epoch: terminal_epoch.to_string(),
            image: PromptImageHeader {
                media_type: "image/png".into(),
                bytes: PICTURE.len() as u64,
            },
        };
        tokio::task::spawn_blocking(move || {
            let mut stream = pasting.connect(request);
            write_image(&mut stream, PICTURE).unwrap();
            let answer: SessionFileResult = frame::read(&mut stream, MAX_RESULT_BYTES).unwrap();
            answer
        })
    };
    let pasted = paste(&entry.terminal_epoch).await.unwrap();
    let SessionFileResult::Saved { path } = pasted else {
        panic!("the paste was not saved: {pasted:?}");
    };
    let pasted = Path::new(&path);
    let folder = pasted.parent().unwrap();
    assert_eq!(folder.parent().unwrap(), std::env::temp_dir(), "{path}");
    assert_eq!(pasted.file_name().unwrap(), "0-pasted-image.png");
    assert_eq!(fs::read(pasted).unwrap(), PICTURE);
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(folder), 0o700);
        assert_eq!(mode(pasted), 0o600);
    }
    fs::remove_file(pasted).unwrap();
    fs::remove_dir(folder).unwrap();
    let stale = paste("another-terminal").await.unwrap();
    assert!(
        matches!(&stale, SessionFileResult::Refused { detail, .. } if detail.contains("changed")),
        "{stale:?}"
    );
    hosted.end().await;
}

/// With no app running, a picture an older phone pastes into the agent's
/// terminal (`StageSessionFileV1`, every phone up to 0.1.12) is saved by the
/// backend itself too (#1779), routed to the session's current terminal and
/// named as its bytes show, whatever the phone called it. The answer is one
/// that phone reads. A session the backend does not list keeps nothing.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "requires isolated real Hmux; run pnpm test:hmux-phone-hub-native"]
async fn phone_hub_saves_an_older_phones_terminal_paste_from_real_hmux_with_no_app() {
    use base64::Engine as _;
    let hosted = hosted(|root| {
        format!(
            "#!/bin/sh\nexec cat > '{}'\n",
            root.join("typed-into-claude").display()
        )
    })
    .await;
    let entry = hosted.entry().await;
    let paste = |session_id: &str| {
        let pasting = hosted.phone.clone();
        let request = HubRequest::StageSessionFileV1 {
            session_id: session_id.to_string(),
        };
        tokio::task::spawn_blocking(move || {
            let mut stream = pasting.connect(request);
            write_file(
                &mut stream,
                &SessionFile {
                    file_name: "Screenshot 2026-12-18.jpg".into(),
                    data_b64: base64::engine::general_purpose::STANDARD.encode(PICTURE),
                },
            )
            .unwrap();
            released_phone::read(&mut stream).expect("the released phone reads the answer")
        })
    };
    let pasted = paste(&entry.session_id).await.unwrap();
    let released_phone::Answer::Saved { path } = pasted else {
        panic!("the paste was not saved: {pasted:?}");
    };
    let pasted = Path::new(&path);
    let folder = pasted.parent().unwrap();
    assert_eq!(folder.parent().unwrap(), std::env::temp_dir(), "{path}");
    assert_eq!(pasted.file_name().unwrap(), "0-pasted-image.png");
    assert_eq!(fs::read(pasted).unwrap(), PICTURE);
    fs::remove_file(pasted).unwrap();
    fs::remove_dir(folder).unwrap();
    let elsewhere = paste("not-listed-here").await.unwrap();
    assert!(
        matches!(&elsewhere, released_phone::Answer::Refused { detail } if detail.contains("no such session")),
        "{elsewhere:?}"
    );
    hosted.end().await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "requires isolated real Hmux; run pnpm test:hmux-phone-hub-native"]
async fn phone_resume_after_an_external_kill_with_the_desktop_closed() {
    use super::super::team_personal_tests::{add, client, command, notes, switch};
    use crate::phone_hub::personal_route::{Route, Runtimes, pass};
    use dure_hub_protocol::session_resume::{ResumeOutcome, ResumeSession};
    let agent = AgentIdV1::new("phone-resume").unwrap();
    for provider in ["claude", "codex"] {
        let script = |root: &Path| {
            format!(
                "#!/bin/sh\nif [ \"$1\" = --version ]; then echo '2.1.223 (Claude Code)'; exit; fi\necho $$ > '{}'\nstty raw -echo\nexec cat >> '{}'\n",
                root.join("provider.pid").display(),
                root.join("typed").display()
            )
        };
        // The provider reads the account's own history, separate from the
        // phone's transcript reader. Give both the same conversation.
        super::native_publication_tests::record_in_session_settings(&disposable_home(), provider);
        let hosted = hosted_provider(script, Some(&agent), Some(provider)).await;
        assert!(!hosted.entry().await.resume_session);
        let pid = wait_typed(&hosted.hmux.root.join("provider.pid"), |bytes| {
            bytes.ends_with(b"\n")
        });
        let pid = std::str::from_utf8(&pid)
            .unwrap()
            .trim()
            .parse::<u32>()
            .unwrap();
        assert!(pid > 1);
        assert!(
            std::process::Command::new("kill")
                .arg("-KILL")
                .arg(pid.to_string())
                .status()
                .unwrap()
                .success()
        );
        let start = Instant::now();
        let ended = loop {
            let row = hosted.entry().await;
            if row.lifecycle == "exited" {
                break row;
            }
            assert!(start.elapsed() < Duration::from_secs(10));
            tokio::time::sleep(Duration::from_millis(50)).await;
        };
        assert!(ended.resume_session, "{provider}: {ended:?}");
        let state = &hosted._state;
        state.phone_hub.host(std::sync::Weak::new()).await.unwrap();
        switch(state, true).await;
        let notes = notes(state).await;
        let recipient = add(state, agent.as_str(), &notes).await;
        let message = "waiting-for-4267";
        command(
            state,
            None,
            &dure_team::host::Command::Post {
                conversation: notes,
                thread: None,
                body: message.into(),
                mentions: vec![recipient],
                attachments: Vec::new(),
                client_id: client("message"),
                ask: None,
                answers: None,
                replaces: None,
                signed: None,
            },
        )
        .await
        .unwrap();
        let opened = crate::phone_hub::personal_ops::opened_at_home(state).await;
        let mut route = Route::default();
        let before = pass(state, &opened, &mut route, &Runtimes).await.unwrap();
        assert!(!before.moved);
        assert_eq!(hosted.hmux.requests().len(), 1);
        let mut changes = state
            .agent_runtime_changes
            .feed_with_coalesce(Duration::ZERO);
        let ask = HubRequest::ResumeSessionV1 {
            target: ResumeSession {
                agent_id: agent.as_str().into(),
                box_id: ended.box_id,
                session_id: ended.session_id,
                workspace_id: ended.workspace_id,
                terminal_epoch: ended.terminal_epoch,
                action_id: "one-press".into(),
            },
        };
        let answer: ResumeOutcome = hosted.phone.ask(ask.clone()).await;
        let binding = state
            .store
            .agent_checkpoint_binding_authority(&agent)
            .await
            .unwrap()
            .unwrap();
        let current = WorkflowSessionGenerationV1::from_checkpoint_authority(
            &binding,
            &hosted.source.provider_id,
        );
        assert_eq!(hosted.hmux.session(&current).provider_id, provider);
        assert_eq!(
            answer,
            ResumeOutcome::Resumed {
                session_id: current.session_id.clone()
            },
            "{provider}"
        );
        assert_ne!(current.session_id, hosted.source.session_id);
        assert_eq!(
            hosted.hmux.session(&current).lifecycle,
            hmux_client::SessionLifecycle::Ready
        );
        assert_eq!(
            hosted.phone.ask::<ResumeOutcome>(ask.clone()).await,
            ResumeOutcome::AlreadyResumed {
                session_id: current.session_id.clone()
            }
        );
        state_reporter::report_conversation(
            &hosted.hmux,
            &current,
            hmux_client::AgentRuntimeActivity::Waiting,
            hmux_client::AgentRuntimeAttention::None,
            false,
            Some(CONVERSATION),
        );
        let launch = &hosted.hmux.requests()[1];
        let resume = if provider == "claude" {
            "--resume"
        } else {
            "resume"
        };
        assert!(
            launch.provider_arguments.iter().any(|arg| arg == resume),
            "{:?}",
            launch.provider_arguments
        );
        let change = tokio::time::timeout(Duration::from_secs(2), changes.next())
            .await
            .unwrap()
            .unwrap();
        assert!(route.runtime_changed(&change));
        for _ in 0..3 {
            pass(state, &opened, &mut route, &Runtimes).await.unwrap();
        }
        let typed = wait_typed(&hosted.hmux.root.join("typed"), |bytes| {
            String::from_utf8_lossy(bytes).contains(message)
        });
        assert_eq!(String::from_utf8_lossy(&typed).matches(message).count(), 1);
        state.phone_hub.shutdown().await;
        let launches = hosted.hmux.requests();
        assert_eq!(launches.len(), 2);
        assert_eq!(
            launches[1].provider_conversation_ref.as_deref(),
            Some(CONVERSATION)
        );
        let result: dure_hub_protocol::agent_remove::HubAgentRemoveResult = hosted
            .phone
            .ask(HubRequest::RemoveAgentV1 {
                agent_id: agent.as_str().into(),
                action_id: "remove".into(),
            })
            .await;
        assert!(result.removed, "{result:?}");
        assert_eq!(
            hosted.phone.ask::<ResumeOutcome>(ask).await,
            ResumeOutcome::Removed
        );
        assert_eq!(hosted.hmux.requests().len(), 2);
        hosted.hmux.stop(&current);
        hosted.end().await;
    }
}

/// With no app running, an agent whose session ended is still read on the
/// phone (#844): the backend's hub offers its last conversation and answers
/// it from the conversation the agent's binding records for that Host
/// generation, once no Host reports one. It takes no prompt.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "requires isolated real Hmux; run pnpm test:hmux-phone-hub-native"]
async fn phone_hub_reads_an_ended_agents_last_conversation_with_no_app() {
    let agent = AgentIdV1::new("agent-ended").unwrap();
    let hosted = hosted_with(
        |root| {
            format!(
                "#!/bin/sh\nexec cat > '{}'\n",
                root.join("typed-into-claude").display()
            )
        },
        Some(&agent),
    )
    .await;
    let running = hosted.entry().await;
    assert!(running.conversation && !running.last_conversation);

    hosted.hmux.stop(&hosted.source);
    let ended = hosted.entry().await;
    assert_eq!(ended.lifecycle, "exited");
    assert!(ended.last_conversation && !ended.conversation);
    assert!(!ended.resume_session, "a stop the person requested");
    let transcript: HubConversationTranscriptResult = hosted
        .phone
        .ask(HubRequest::ConversationTranscriptV1 {
            box_id: ended.box_id.clone(),
            workspace_id: ended.workspace_id.clone(),
            session_id: ended.session_id.clone(),
            limit: Some(50),
            after: None,
            person_views: None,
        })
        .await;
    assert_eq!(
        transcript.outcome,
        TranscriptOutcome::Transcript,
        "{transcript:?}"
    );
    assert_eq!(transcript.conversation_id.as_deref(), Some(CONVERSATION));
    assert_eq!(transcript.entries.len(), 2);
    assert_eq!(
        transcript.final_response.as_deref(),
        Some("The menu is fixed.")
    );

    let prompt: HubAgentPromptResult = hosted
        .phone
        .ask(HubRequest::AgentPromptV1 {
            box_id: ended.box_id.clone(),
            workspace_id: ended.workspace_id.clone(),
            session_id: ended.session_id.clone(),
            text: "Are you still there?".into(),
            expected_terminal_epoch: ended.terminal_epoch.clone(),
            expected_conversation_id: Some(CONVERSATION.into()),
        })
        .await;
    assert_eq!(prompt.state, AgentPromptState::Refused, "{prompt:?}");
    hosted.end().await;
}

/// The hub reads an ended session's conversation from the binding of the one
/// Agent on that exact Host generation (#844): another generation of the
/// session, or a session no Agent is bound to, has none, and records that
/// cannot be read say so rather than reading as none.
#[tokio::test(flavor = "multi_thread")]
async fn an_ended_sessions_record_is_the_binding_of_its_exact_generation() {
    let (_root, state, _, _) = fixture(Vec::new()).await;
    let source = WorkflowSessionGenerationV1 {
        session_id: "session-ended".into(),
        workspace_id: "workspace-1".into(),
        provider_id: ProviderIdV1::new("claude").unwrap(),
        runner_principal: "local-user".into(),
        runner_instance: "runner-1".into(),
        channel_epoch: "3".into(),
        host_instance_id: "host-1".into(),
        terminal_epoch: "terminal-1".into(),
    };
    bind_source(&state, &AgentIdV1::new("agent-ended").unwrap(), &source).await;
    let generation = |terminal_epoch: &str, session_id: &str| hmux_client::SessionFence {
        workspace_id: source.workspace_id.clone(),
        session_id: session_id.into(),
        runner_principal: source.runner_principal.clone(),
        runner_instance: source.runner_instance.clone(),
        channel_epoch: 3,
        host_instance_id: source.host_instance_id.clone(),
        terminal_epoch: terminal_epoch.into(),
    };
    let state = Arc::new(state);
    let records = crate::phone_hub::PhoneHubService::recorded_conversations(Arc::downgrade(&state));
    let closing = crate::phone_hub::PhoneHubService::recorded_conversations(std::sync::Weak::new());
    let [ended, other_generation, unbound] = [
        generation("terminal-1", "session-ended"),
        generation("terminal-2", "session-ended"),
        generation("terminal-1", "session-other"),
    ];
    let (ended, other_generation, unbound, unread) = tokio::task::spawn_blocking(move || {
        (
            records.recorded(&ended),
            records.recorded(&other_generation),
            records.recorded(&unbound),
            closing.recorded(&ended),
        )
    })
    .await
    .unwrap();
    assert_eq!(ended, Ok(Some(CONVERSATION.to_string())));
    assert_eq!(other_generation, Ok(None));
    assert_eq!(unbound, Ok(None));
    assert!(unread.is_err(), "{unread:?}");
}

/// A backend hosting the phone hub with no app, beside a real Hmux Host
/// that runs the fixture `script` writes (given the test's root) as a Claude
/// agent on [`CONVERSATION`], and a phone paired with that hub through a
/// real relay.
/// This box's sessions, for a question put to its conversations directly.
struct OnlyCatalog(PathBuf);

impl dure_phone_hub::host::LocalBox for OnlyCatalog {
    fn catalog(&self) -> Result<hmux_client::LocalSessionCatalog, hmux_client::ClientError> {
        Ok(hmux_client::LocalSessionCatalog::new(&self.0))
    }

    fn census(&self, _: Duration) -> Result<Vec<hmux_client::SessionDescriptor>, String> {
        Ok(Vec::new())
    }

    fn process_started_unix_ms(&self, _: u32) -> Option<u64> {
        None
    }
}

struct Hosted {
    _state: Arc<ServiceState>,
    hmux: RealHmux,
    source: WorkflowSessionGenerationV1,
    hub: crate::phone_hub::PhoneHubService,
    phone: Phone,
    /// The backend's DURE_HOME.
    dure_home: PathBuf,
}

async fn hosted(script: impl FnOnce(&Path) -> String) -> Hosted {
    hosted_with(script, None).await
}

/// [`hosted`], with `agent` bound to the session on [`CONVERSATION`] in the
/// backend's records, which its hub then reads.
async fn hosted_with(script: impl FnOnce(&Path) -> String, agent: Option<&AgentIdV1>) -> Hosted {
    hosted_provider(script, agent, None).await
}

async fn hosted_provider(
    script: impl FnOnce(&Path) -> String,
    agent: Option<&AgentIdV1>,
    resume: Option<&'static str>,
) -> Hosted {
    let (root, mut state, _, _) = fixture(Vec::new()).await;
    let provider = resume.unwrap_or("claude");
    let program = root.path().join(format!("{provider}-fixture"));
    write_fixture_executable(&program, script(root.path()));
    if resume.is_some() {
        make_fixture_mutation_authority(&mut state);
        state.agent_providers = Arc::new(provider_extension::test_bundled_provider_registry(
            provider,
            program.to_str().unwrap(),
            false,
        ));
    }
    let home = root.path().join("home");
    write_claude_conversation(
        &home.join(format!(".claude/projects/-repo/{CONVERSATION}.jsonl")),
        "Fix the menu",
        "The menu is fixed.",
    );
    let hmux = RealHmux::install(root, &mut state);
    let source = launch_provider(
        &state,
        &hmux,
        "phone-hub-agent",
        provider,
        Some(CONVERSATION),
    )
    .await;
    state_reporter::report_conversation(
        &hmux,
        &source,
        hmux_client::AgentRuntimeActivity::Waiting,
        hmux_client::AgentRuntimeAttention::None,
        false,
        Some(CONVERSATION),
    );
    if let Some(agent) = agent {
        bind_source(&state, agent, &source).await;
    }
    let state = Arc::new(state);

    // The backend's DURE_HOME, which holds its database, always exists.
    let dure_home = hmux.root.join("dure-home");
    fs::create_dir(&dure_home).unwrap();
    let hub = crate::phone_hub::PhoneHubService::new(
        &dure_home,
        state.hmux_identity.clone(),
        dure_agent_transcripts::TranscriptLocations {
            roots: dure_provider_profile::transcript::TranscriptRoots::resolve(&home, |_| None),
            home: None,
        },
        dure_phone_hub::push::PushService::new(None),
        ensure_backend_root(&dure_home).unwrap(),
        "native-test",
    );
    let backend = match agent {
        Some(_) => Arc::downgrade(&state),
        None => std::sync::Weak::new(),
    };
    hub.host(backend).await.unwrap();
    turn_on(&hub, &relay()).await;
    let phone = Phone::pair(&hub).await;
    Hosted {
        _state: state,
        hmux,
        source,
        hub,
        phone,
        dure_home,
    }
}

impl Hosted {
    /// The person allows the phone in the app's main window, which writes it to
    /// the phone's entry of the device list.
    fn allow_the_phone(&self) {
        let phones = dure_phone_hub::devices::DeviceRegistry::new(
            &self.dure_home.join(dure_phone_hub::devices::HOME_DIRECTORY),
        );
        let paired = phones.list(None).unwrap();
        assert_eq!(paired.len(), 1);
        assert_eq!(paired[0].answers_allowed, Some(false));
        assert!(phones.decide_answers(&paired[0].device_id, true).unwrap());
    }

    /// The agent as the phone lists it: this box's, on the process the Host
    /// launched.
    async fn entry(&self) -> dure_hub_protocol::catalog::HubCatalogEntry {
        let catalog = self.phone.catalog().await;
        let entry = catalog
            .sessions
            .into_iter()
            .find(|entry| entry.session_id == self.source.session_id)
            .expect("the phone lists the agent with no app running");
        assert_eq!(entry.box_id, dure_phone_hub::host::THIS_BOX_ID);
        assert_eq!(entry.terminal_epoch, self.source.terminal_epoch);
        entry
    }

    async fn end(&self) {
        operation(
            &self.hub,
            "phone_hub.disable",
            json!({ "schemaVersion": 1 }),
        )
        .await;
        self.hub.shutdown().await;
        self.hmux.stop(&self.source);
    }
}

/// A 16×16 PNG's header: as much of a picture as its type and size are told by.
const PICTURE: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\0\x10\0\0\0\x10\x08\x06\0\0\0";

/// What the provider fixture has recorded, once `arrived` holds.
fn wait_typed(path: &Path, arrived: impl Fn(&[u8]) -> bool) -> Vec<u8> {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let bytes = fs::read(path).unwrap_or_default();
        if arrived(&bytes) {
            return bytes;
        }
        assert!(
            Instant::now() < deadline,
            "the provider never received it: {:?}",
            String::from_utf8_lossy(&bytes)
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn write_claude_conversation(path: &Path, prompt: &str, answer: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let records = [
        json!({ "type": "user", "message": { "role": "user", "content": prompt } }),
        json!({ "type": "assistant", "message": { "role": "assistant", "stop_reason": "end_turn", "content": [{ "type": "text", "text": answer }] } }),
    ];
    fs::write(
        path,
        records
            .iter()
            .map(Value::to_string)
            .collect::<Vec<_>>()
            .join("\n"),
    )
    .unwrap();
}
