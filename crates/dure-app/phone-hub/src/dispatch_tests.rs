//! Each request kind reaches the side that answers it and comes back in its
//! own document, over the real listener.

use crate::git_status::{GitStatusIntent, GitStatusRequest};
use crate::roundtrip::Deliver;
use crate::start_agent::LaunchOfferState;
use crate::test_hub::TestHub;
use crate::trouble::{HubTrouble, take_reported};
use dure_hub_protocol::frame;
use dure_hub_protocol::hello::{GitStatusWant, HubRequest, SourceControlAction};
use dure_hub_protocol::launch_offer::HubLaunchOffer;
use dure_hub_protocol::start_agent::HubStartAgentResult;
use dure_hub_protocol::{HubFileDiffResult, HubGitStatusResult};
use serde::Serialize;
use std::io::Read as _;
use std::sync::{Arc, Mutex};

#[test]
fn an_answer_too_large_for_a_frame_is_reported_by_its_code() {
    let _ = take_reported();
    let mut out = Vec::new();
    super::write_frame(&mut out, frame::encode(&"too long", 4), "session_list");
    assert!(out.is_empty());
    let trouble = HubTrouble::FrameNotSent("session_list");
    assert_eq!(take_reported(), [(trouble, None)]);
}

/// A screen that answers every question with `reply` and keeps each one as
/// the screen's listener receives it.
struct Screen<A> {
    heard: Mutex<Vec<serde_json::Value>>,
    reply: A,
}

impl<A> Screen<A> {
    fn answering(reply: A) -> Arc<Self> {
        Arc::new(Self {
            heard: Mutex::new(Vec::new()),
            reply,
        })
    }

    fn heard(&self) -> Vec<serde_json::Value> {
        self.heard.lock().unwrap().clone()
    }
}

impl<Q: Serialize, A: Clone + Send + Sync> Deliver<Q, A> for Screen<A> {
    fn deliver(&self, request: Q, _: &crate::permission::PhonePermission) -> A {
        self.heard
            .lock()
            .unwrap()
            .push(serde_json::to_value(&request).unwrap());
        self.reply.clone()
    }
}

fn json(request: GitStatusRequest) -> serde_json::Value {
    serde_json::to_value(request).unwrap()
}

#[test]
fn retired_git_requests_never_reach_the_screen_or_break_the_next_connection() {
    let screen = Screen::answering(HubGitStatusResult::read(vec![], Default::default()));
    let hub = TestHub::start(|services| services.reporting_status(screen.clone()));
    for (index, raw) in [
        r#"{"kind":"source_control_write","session_id":"s","action_id":"1","action":{"kind":"push"}}"#,
        r#"{"kind":"source_control_write","session_id":"s","action_id":"2","action":{"kind":"create_branch","name":"topic"}}"#,
        r#"{"kind":"source_control_write","session_id":"s","action_id":"3","action":{"kind":"checkout","branch":"main"}}"#,
        r#"{"kind":"create_pull_request","session_id":"s","title":"Title","body":"Body","draft":true}"#,
        r#"{"kind":"set_reviewers","session_id":"s","action_id":"4","number":7,"add":["ana"],"remove":[]}"#,
        r#"{"kind":"commit_detail","session_id":"s","commit":"abc123"}"#,
        r#"{"kind":"git_status","session_id":"s","want":"commits"}"#,
        r#"{"kind":"git_status","session_id":"s","want":"pull_request"}"#,
        r#"{"kind":"git_status","session_id":"s","want":"branches"}"#,
        r#"{"kind":"git_status","session_id":"s","want":"reviewers"}"#,
    ].into_iter().enumerate() {
        let request: serde_json::Value = serde_json::from_str(raw).unwrap();
        let hello = serde_json::json!({
            "hub_hello_version": dure_hub_protocol::HUB_HELLO_VERSION,
            "token": hub.token(), "request": request,
        });
        let mut stream = hub.send(&frame::encode(&hello, frame::MAX_HELLO_BYTES).unwrap());
        let mut bytes = Vec::new();
        if let Err(error) = stream.read_to_end(&mut bytes) {
            assert_eq!(error.kind(), std::io::ErrorKind::UnexpectedEof);
        }
        assert_eq!(screen.heard().len(), index, "{raw}");
        // Unknown top-level kinds get only the normal greeting acknowledgement.
        let mut rest = bytes.as_slice();
        if !rest.is_empty() {
            dure_hub_protocol::hello::read_ack(&mut rest).unwrap();
            assert!(rest.is_empty(), "{raw}");
        }
        let mut next = hub.ask(HubRequest::GitStatus {
            session_id: "s".into(),
            want: GitStatusWant::Changes,
        });
        assert_eq!(dure_hub_protocol::git_status::read(&mut next).unwrap(), screen.reply);
        assert_eq!(screen.heard().len(), index + 1);
    }
}

/// Every source-control kind goes to the one screen that knows the
/// session's worktree, including the action ID of each write.
#[test]
fn source_control_requests_reach_the_screen_as_their_intent() {
    let screen = Screen::answering(HubGitStatusResult::refused("answered by the screen"));
    let hub = TestHub::start(|services| services.reporting_status(screen.clone()));
    let session = || "session-1".to_string();
    let requests = [
        HubRequest::GitStatus {
            session_id: session(),
            want: GitStatusWant::Changes,
        },
        HubRequest::SourceControlWrite {
            session_id: session(),
            action_id: "press-1".into(),
            action: SourceControlAction::Commit {
                paths: vec!["a".into()],
                message: "Title".into(),
            },
        },
        HubRequest::SourceControlWrite {
            session_id: session(),
            action_id: "press-2".into(),
            action: SourceControlAction::Discard {
                paths: vec!["a".into()],
            },
        },
    ];

    for request in requests {
        let mut stream = hub.ask(request);
        let answer = dure_hub_protocol::git_status::read(&mut stream).unwrap();
        assert_eq!(answer, screen.reply);
    }

    assert_eq!(
        screen.heard(),
        [
            json(GitStatusRequest {
                session_id: session(),
                want: GitStatusWant::Changes,
                intent: GitStatusIntent::Read,
            }),
            json(GitStatusRequest {
                session_id: session(),
                want: GitStatusWant::Changes,
                intent: GitStatusIntent::Write {
                    action_id: "press-1".into(),
                    action: SourceControlAction::Commit {
                        paths: vec!["a".into()],
                        message: "Title".into(),
                    },
                },
            }),
            json(GitStatusRequest {
                session_id: session(),
                want: GitStatusWant::Changes,
                intent: GitStatusIntent::Write {
                    action_id: "press-2".into(),
                    action: SourceControlAction::Discard {
                        paths: vec!["a".into()]
                    },
                },
            }),
        ]
    );
}

/// A patch and a launch reach their own screens, and the launch offer is the
/// one the screen published.
#[test]
fn patches_launches_and_the_offer_reach_their_own_screens() {
    let diffs = Screen::answering(HubFileDiffResult::read("src/a.rs", "+a".into()));
    let launches = Screen::answering(HubStartAgentResult::refused_with_code(
        "answered by the screen",
        "test",
    ));
    let offer = Arc::new(LaunchOfferState::default());
    let published = HubLaunchOffer {
        published: true,
        ..HubLaunchOffer::unpublished()
    };
    offer.set(published.clone());
    let hub = TestHub::start(|services| {
        services
            .reporting_diffs(diffs.clone())
            .launching(launches.clone(), Arc::clone(&offer))
    });

    let mut patch = hub.ask(HubRequest::FileDiff {
        session_id: "session-1".into(),
        path: "src/a.rs".into(),
        commit: Some("abc123".into()),
    });
    assert_eq!(
        dure_hub_protocol::file_diff::read(&mut patch).unwrap(),
        diffs.reply
    );
    assert_eq!(
        diffs.heard(),
        [serde_json::json!({
            "session_id": "session-1",
            "path": "src/a.rs",
            "commit": "abc123",
        })]
    );

    let mut launched = hub.ask(HubRequest::StartAgent {
        target_id: "target-1".into(),
        kind_id: "kind-1".into(),
        action_id: "press-1".into(),
        use_worktree: true,
        branch: Some("topic".into()),
    });
    assert_eq!(
        dure_hub_protocol::start_agent::read(&mut launched).unwrap(),
        launches.reply
    );
    assert_eq!(
        launches.heard(),
        [serde_json::json!({
            "target_id": "target-1",
            "kind_id": "kind-1",
            "action_id": "press-1",
            "use_worktree": true,
            "branch": "topic",
        })]
    );

    let mut listed = hub.ask(HubRequest::LaunchOffer);
    assert_eq!(
        dure_hub_protocol::launch_offer::read(&mut listed).unwrap(),
        published
    );
}

/// A desktop started without a screen (a test's hub) still answers each
/// kind in its own document, with a reason a person can act on, rather than
/// closing in silence.
#[test]
fn a_desktop_without_a_screen_refuses_each_request_with_its_reason() {
    let hub = TestHub::start(|services| services);
    let session = || "session-1".to_string();
    let source_control = [
        (
            HubRequest::GitStatus {
                session_id: session(),
                want: GitStatusWant::Changes,
            },
            "This desktop cannot read the change list",
        ),
        (
            HubRequest::SourceControlWrite {
                session_id: session(),
                action_id: "press-1".into(),
                action: SourceControlAction::Discard {
                    paths: vec!["a".into()],
                },
            },
            "This desktop cannot modify the repository",
        ),
    ];
    for (request, detail) in source_control {
        let mut stream = hub.ask(request);
        assert_eq!(
            dure_hub_protocol::git_status::read(&mut stream).unwrap(),
            HubGitStatusResult::refused(detail)
        );
    }

    let mut patch = hub.ask(HubRequest::FileDiff {
        session_id: session(),
        path: "src/a.rs".into(),
        commit: None,
    });
    assert_eq!(
        dure_hub_protocol::file_diff::read(&mut patch).unwrap(),
        HubFileDiffResult::refused("src/a.rs", "This desktop cannot read patches")
    );

    let mut launched = hub.ask(HubRequest::StartAgent {
        target_id: "target-1".into(),
        kind_id: "kind-1".into(),
        action_id: "press-1".into(),
        use_worktree: false,
        branch: None,
    });
    assert_eq!(
        dure_hub_protocol::start_agent::read(&mut launched).unwrap(),
        HubStartAgentResult::refused_with_code(
            "This desktop cannot launch agents",
            "screen_unreachable"
        )
    );

    let mut listed = hub.ask(HubRequest::LaunchOffer);
    assert_eq!(
        dure_hub_protocol::launch_offer::read(&mut listed).unwrap(),
        HubLaunchOffer::unpublished()
    );

    let mut accounts = hub.ask(HubRequest::SessionAccountsV1 {
        session_id: session(),
    });
    assert_eq!(
        dure_hub_protocol::session_account::read(&mut accounts)
            .unwrap()
            .code
            .as_deref(),
        Some("screen_unreachable")
    );
}

/// A folder this desktop cannot open is refused before any screen hears of
/// the launch.
#[test]
fn a_launch_in_a_folder_this_desktop_cannot_open_never_reaches_the_screen() {
    let launches = Screen::answering(HubStartAgentResult::refused_with_code("unused", "test"));
    let hub = TestHub::start(|services| {
        services.launching(launches.clone(), Arc::new(LaunchOfferState::default()))
    });

    let mut launched = hub.ask(HubRequest::StartAgentInFolder {
        target_id: "target-1".into(),
        folder_path: "/no-such-folder-for-a-dure-hub-test".into(),
        kind_id: "kind-1".into(),
        action_id: "press-1".into(),
        use_worktree: false,
        branch: None,
    });
    let answer = dure_hub_protocol::start_agent::read(&mut launched).unwrap();

    assert!(!answer.started);
    assert_eq!(answer.code.as_deref(), Some("folder_unavailable"));
    assert!(launches.heard().is_empty());
}

/// What the hub wrote after acknowledging `request`.
fn after_the_ack(hub: &TestHub, request: HubRequest) -> Vec<u8> {
    let mut rest = Vec::new();
    let _ = hub.ask(request).read_to_end(&mut rest);
    rest
}

/// A request this build cannot read gets the acknowledgement and then
/// nothing: never the session list, which the phone would misread. A paired
/// phone's token does not act in a team organization, so a team kind gets no
/// more from it.
#[test]
fn a_request_this_build_does_not_answer_gets_nothing_after_the_ack() {
    let hub = TestHub::start(|services| services);
    let organization_id = "org-1".to_string();

    for request in [
        HubRequest::Unsupported,
        HubRequest::TeamQueryV1 {
            organization_id: organization_id.clone(),
        },
        HubRequest::TeamCommandV1 {
            organization_id: organization_id.clone(),
            client_id: "client-1".into(),
        },
        HubRequest::TeamWatchV1 {
            organization_id: organization_id.clone(),
        },
        HubRequest::TeamJoinV1 { organization_id },
    ] {
        let rest = after_the_ack(&hub, request.clone());

        assert!(
            rest.is_empty(),
            "{request:?}: {} bytes followed",
            rest.len()
        );
    }
}

/// A phone reads a notice's text by the id its alert named, and one answer
/// covers every miss. A hub that keeps no notices answers as one that
/// predates the question.
#[test]
fn a_phone_reads_a_kept_notice_and_a_hub_without_notices_answers_nothing() {
    use dure_hub_protocol::notice::{self, HubNoticeAnswer};
    let ask = |hub: &TestHub, id: &str| {
        after_the_ack(
            hub,
            HubRequest::NoticeV1 {
                notice: id.to_string(),
            },
        )
    };
    assert!(ask(&TestHub::start(|services| services), "n.1").is_empty());

    let store = Arc::new(crate::notice::NoticeStore::default());
    let hub = TestHub::start({
        let store = Arc::clone(&store);
        move |services| services.keeping_notices(store)
    });
    // Kept for this phone, and one for another phone only.
    store.keep(
        "n.1",
        "Build is green",
        Some("build box"),
        "managed_1",
        vec![hub.phone_id().to_string()],
        std::time::Instant::now(),
    );
    store.keep(
        "n.2",
        "Build is green",
        None,
        "managed_1",
        vec!["another-phone".to_string()],
        std::time::Instant::now(),
    );
    let read = |id: &str| notice::read(&mut ask(&hub, id).as_slice()).unwrap();
    assert_eq!(
        read("n.1"),
        HubNoticeAnswer::found(
            "Build is green".into(),
            Some("build box".into()),
            "managed_1".into()
        )
    );
    assert_eq!(read("n.unknown"), HubNoticeAnswer::gone());
    assert_eq!(read("n.2"), HubNoticeAnswer::gone(), "another phone's");
}

#[test]
fn transcript_person_views_controls_quiet_devices() {
    use crate::conversation::{
        ApprovalAnswerRequest, ConversationSink, ImageRequest, PromptRequest,
        QuestionAnswerRequest, Refusal, SessionRequest, TranscriptRequest,
    };
    use crate::permission::PhonePermission;
    use crate::test_hub::BOX_ID;
    use dure_hub_protocol::background_work::HubAgentBackgroundWorkResult;
    use dure_hub_protocol::conversation::{
        ConversationCursor, HubAgentPromptResult, HubConversationImageResult,
        HubConversationTranscriptResult, TranscriptOutcome, TranscriptParts, read_transcript,
    };
    use dure_hub_protocol::hello;
    use dure_hub_protocol::watch::Changes;

    struct StubConversation;

    impl ConversationSink for StubConversation {
        fn transcript(&self, request: TranscriptRequest) -> HubConversationTranscriptResult {
            HubConversationTranscriptResult::transcript(
                TranscriptParts {
                    provider: "claude".to_string(),
                    conversation_id: "conv-1".to_string(),
                    entries: Vec::new(),
                    tools: Vec::new(),
                    tool_results: Vec::new(),
                    final_response: Some("Done.".to_string()),
                    history_complete: true,
                    cursor: ConversationCursor {
                        terminal_epoch: "epoch-1".to_string(),
                        conversation_id: "conv-1".to_string(),
                        turn_completed_count: 1,
                        turn_open: false,
                        runtime_revision: 1,
                        transcript: None,
                    },
                },
                request.limit,
            )
        }
        fn prompt(
            &self,
            _: PromptRequest,
            _: &PhonePermission,
            _: crate::conversation::PromptSource,
        ) -> HubAgentPromptResult {
            unreachable!()
        }
        fn background_work(&self, _: SessionRequest) -> HubAgentBackgroundWorkResult {
            unreachable!()
        }
        fn approval_answer(
            &self,
            _: ApprovalAnswerRequest,
            _: &PhonePermission,
        ) -> HubAgentPromptResult {
            unreachable!()
        }
        fn question_answer(
            &self,
            _: QuestionAnswerRequest,
            _: &PhonePermission,
        ) -> HubAgentPromptResult {
            unreachable!()
        }
        fn image(&self, _: ImageRequest) -> HubConversationImageResult {
            unreachable!()
        }
        fn watch(&self, _: SessionRequest) -> Result<Box<dyn Changes>, Refusal> {
            unreachable!()
        }
    }

    let store = Arc::new(crate::notice::NoticeStore::default());
    let hub = TestHub::start({
        let store = Arc::clone(&store);
        move |services| {
            services
                .keeping_notices(store)
                .serving_conversations(Arc::new(StubConversation))
        }
    });
    let finished_at_ms = 0;

    // Alert content's final_response read (person_views: Some(false)) does not quiet the phone.
    let mut tls = hub.ask(HubRequest::ConversationTranscriptV1 {
        box_id: BOX_ID.into(),
        workspace_id: "ws-1".into(),
        session_id: "sess-1".into(),
        limit: Some(0),
        after: None,
        person_views: Some(false),
    });
    assert_eq!(
        read_transcript(&mut tls).unwrap().outcome,
        TranscriptOutcome::Transcript
    );
    assert!(
        store
            .activity()
            .quiet_devices("sess-1", finished_at_ms)
            .is_empty()
    );

    // Opening the Chat tab (person_views: Some(true)) marks the phone quiet.
    let mut tls = hub.ask(HubRequest::ConversationTranscriptV1 {
        box_id: BOX_ID.into(),
        workspace_id: "ws-1".into(),
        session_id: "sess-1".into(),
        limit: Some(50),
        after: None,
        person_views: Some(true),
    });
    assert_eq!(
        read_transcript(&mut tls).unwrap().outcome,
        TranscriptOutcome::Transcript
    );
    assert_eq!(
        store.activity().quiet_devices("sess-1", finished_at_ms),
        vec![hub.phone_id()]
    );

    // An older phone omits `person_views` and keeps today's rule.
    let older_greeting = frame::encode(
        &serde_json::json!({
            "hub_hello_version": hello::HUB_HELLO_VERSION,
            "token": hub.token(),
            "request": {
                "kind": "conversation_transcript_v1",
                "box_id": BOX_ID,
                "workspace_id": "ws-1",
                "session_id": "sess-older",
                "limit": 50,
            }
        }),
        frame::MAX_HELLO_BYTES,
    )
    .unwrap();
    let mut tls = hub.send(&older_greeting);
    hello::read_ack(&mut tls).unwrap();
    assert_eq!(
        read_transcript(&mut tls).unwrap().outcome,
        TranscriptOutcome::Transcript
    );
    assert_eq!(
        store.activity().quiet_devices("sess-older", finished_at_ms),
        vec![hub.phone_id()]
    );
}

#[test]
fn catalog_and_personal_recent_notify_alert_wake_observer_with_pre_read_timestamp() {
    use crate::agent_chat::{BackendFailure, ChatChanges};
    use crate::alerts::AlertWakeObserver;
    use crate::permission::Asks;
    use crate::personal::PersonalBackend;
    use crate::test_hub::BOX_ID;
    use dure_hub_protocol::catalog;
    use dure_hub_protocol::personal::{
        self as personal_wire, PersonalKind, PersonalQuery, PersonalRange, RecentAfter,
    };
    use std::io::Write as _;
    use std::time::{Duration, Instant};

    struct RecordedWakes {
        catalog_reads: Mutex<Vec<(String, Instant)>>,
        personal_reads: Mutex<Vec<(String, Instant)>>,
    }

    impl AlertWakeObserver for RecordedWakes {
        fn phone_read_catalog(&self, device_id: &str, asked_at: Instant) {
            self.catalog_reads
                .lock()
                .unwrap()
                .push((device_id.to_owned(), asked_at));
        }

        fn phone_read_personal(&self, device_id: &str, asked_at: Instant) {
            self.personal_reads
                .lock()
                .unwrap()
                .push((device_id.to_owned(), asked_at));
        }
    }

    struct DelayedPersonal {
        inside_request_at: Mutex<Vec<Instant>>,
        reply: Mutex<serde_json::Value>,
    }

    impl PersonalBackend for DelayedPersonal {
        fn has_any(&self) -> bool {
            true
        }

        fn request(
            &self,
            _operation: &str,
            _body: serde_json::Value,
            _within: Duration,
            _asks: Asks<'_>,
        ) -> Result<serde_json::Value, BackendFailure> {
            std::thread::sleep(Duration::from_millis(2));
            self.inside_request_at.lock().unwrap().push(Instant::now());
            Ok(self.reply.lock().unwrap().clone())
        }

        fn changes(&self, _within: Duration) -> Result<ChatChanges, BackendFailure> {
            Err(BackendFailure {
                private_kinds: None,
                code: "team_not_hosted".into(),
                message: "unused".into(),
            })
        }
    }

    let wakes = Arc::new(RecordedWakes {
        catalog_reads: Mutex::default(),
        personal_reads: Mutex::default(),
    });
    let personal = Arc::new(DelayedPersonal {
        inside_request_at: Mutex::default(),
        reply: Mutex::new(serde_json::json!({
            "schemaVersion": 1,
            "answer": { "answer": "recent", "with": { "items": [] } }
        })),
    });

    let hub = TestHub::start(|services| {
        services
            .serving_personal(Arc::clone(&personal) as Arc<dyn PersonalBackend>)
            .observing_alert_wakes(Arc::clone(&wakes) as Arc<dyn AlertWakeObserver>)
    });

    // 1. Catalog read notifies `phone_read_catalog` with a timestamp from before reply completion.
    let before_catalog = Instant::now();
    let mut tls = hub.ask(HubRequest::Catalog);
    let _catalog = catalog::read(&mut tls).unwrap();
    let after_catalog = Instant::now();
    drop(tls);
    // Allow dispatch thread to finish calling `phone_read_catalog`.
    for _ in 0..50 {
        if !wakes.catalog_reads.lock().unwrap().is_empty() {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    let catalog_reads = wakes.catalog_reads.lock().unwrap().clone();
    assert_eq!(catalog_reads.len(), 1);
    assert_eq!(catalog_reads[0].0, hub.phone_id());
    assert!(catalog_reads[0].1 >= before_catalog && catalog_reads[0].1 <= after_catalog);

    // Helper for PersonalQueryV1 requests.
    let ask_personal = |box_id: &str, query: &PersonalQuery| {
        let mut tls = hub.ask(HubRequest::PersonalQueryV1 {
            box_id: box_id.to_owned(),
        });
        let framed = personal_wire::encode_query(query).unwrap();
        tls.write_all(&framed).unwrap();
        personal_wire::read_answer(&mut tls).unwrap()
    };

    // 2. First-page own-box DM recent query notifies `phone_read_personal` with `asked_at <= inside_request_at`.
    let _ = ask_personal(
        BOX_ID,
        &PersonalQuery::Recent {
            kinds: vec![PersonalKind::Dm],
            limit: 50,
            after: None,
        },
    );
    for _ in 0..50 {
        if !wakes.personal_reads.lock().unwrap().is_empty() {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    let personal_reads = wakes.personal_reads.lock().unwrap().clone();
    assert_eq!(personal_reads.len(), 1);
    assert_eq!(personal_reads[0].0, hub.phone_id());
    let inside_at = personal.inside_request_at.lock().unwrap()[0];
    assert!(
        personal_reads[0].1 <= inside_at,
        "asked_at must be captured before PersonalBackend::request runs"
    );

    // 3. Paginated `after: Some(...)`, non-DM kinds, Timeline, and refused documents must NOT notify.
    let _ = ask_personal(
        BOX_ID,
        &PersonalQuery::Recent {
            kinds: vec![PersonalKind::Dm],
            limit: 50,
            after: Some(RecentAfter {
                at_ms: 1,
                conversation: "c-1".into(),
            }),
        },
    );
    let _ = ask_personal(
        BOX_ID,
        &PersonalQuery::Timeline {
            conversation: "c-1".into(),
            range: PersonalRange::Latest,
            limit: 20,
            reads: Vec::new(),
        },
    );
    *personal.reply.lock().unwrap() = serde_json::json!({
        "schemaVersion": 1,
        "refused": { "refused": "unavailable" }
    });
    let _ = ask_personal(
        BOX_ID,
        &PersonalQuery::Recent {
            kinds: vec![PersonalKind::Dm],
            limit: 50,
            after: None,
        },
    );
    std::thread::sleep(Duration::from_millis(20));
    assert_eq!(wakes.personal_reads.lock().unwrap().len(), 1);
}
