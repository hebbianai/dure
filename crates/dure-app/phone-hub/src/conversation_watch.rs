//! A phone follows one local agent's transcript while it works
//! (`ConversationWatchV1`; `dure_hub_protocol::conversation`, "Being told of
//! a change").
//!
//! The transcript's file is followed through the process's one follow
//! registry (`dure_agent_transcripts::follow`), the way the desktop's own
//! conversation view follows it, and started by the rule a server's gateway
//! follows by too (`dure_hub_conversation::follow_observed`). The hub tells
//! the phone only *that* the provider wrote to it, at most once a second
//! (`dure_hub_conversation::FOLLOW_PACE`). The phone then asks with its
//! cursor and is answered with what was appended
//! (`dure_hub_conversation::transcript_answer`), so no text rides the watch.
//! The follow lasts as long as the stream: the phone holds one only while the
//! chat is shown and the agent works.

use super::conversation::{BoxRoute, ConversationSink, Refusal, SessionRequest, open_watch};
use super::server::ConnectionRegistration;
use dure_agent_transcripts::TranscriptLocations;
use dure_hub_conversation::{ObservedAgent, follow_observed};
use dure_hub_protocol::conversation::{HubConversationWatchEvent, encode_watch_event};
use dure_hub_protocol::watch::{self, Changes, WatchPace};
use std::io::Write;

/// Serve one `ConversationWatchV1` stream until the transcript's follow ends
/// or the phone goes away. `route` names the request's box the way `Attach`
/// does.
pub(crate) fn serve_watch(
    out: &mut impl Write,
    connection: Option<&ConnectionRegistration>,
    sink: Option<&dyn ConversationSink>,
    route: BoxRoute,
    request: SessionRequest,
    pace: WatchPace,
    contexts: Option<&dyn crate::agent_context::AgentContexts>,
) {
    match open_watch(sink, route, request.clone()) {
        Ok(changes) => crate::agent_context::serve(
            connection,
            changes,
            pace,
            contexts,
            crate::agent_context::Target::Terminal(&request),
            |signal, agent_load| {
                watch::tell(
                    out,
                    encode_watch_event(&HubConversationWatchEvent {
                        agent_load,
                        ..HubConversationWatchEvent::signal(signal)
                    }),
                )
            },
        ),
        Err((code, detail)) => {
            let _ = watch::tell(
                out,
                encode_watch_event(&HubConversationWatchEvent::refused(code, detail)),
            );
        }
    }
}

/// Follow the transcript of the conversation the Host observes.
pub fn follow(
    locations: &TranscriptLocations,
    observed: &ObservedAgent,
) -> Result<Box<dyn Changes>, Refusal> {
    follow_observed(observed, |provider, conversation_id| {
        locations.file(provider, conversation_id)
    })
    .map(|(_, follow)| Box::new(follow) as Box<dyn Changes>)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::conversation::{
        ApprovalAnswerRequest, ImageRequest, PromptRequest, QuestionAnswerRequest,
        TranscriptRequest,
    };
    use dure_hub_protocol::background_work::HubAgentBackgroundWorkResult;
    use dure_hub_protocol::conversation::{
        ConversationRefusal, HubAgentPromptResult, HubConversationImageResult,
        HubConversationTranscriptResult, read_watch_event,
    };
    use dure_hub_protocol::watch::{Change, Ender, WatchSignal};
    use std::sync::Mutex;
    use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
    use std::time::Duration;

    /// Changes sent on a channel; the channel closing ends them.
    struct Sent(Mutex<Receiver<()>>);

    impl Changes for Sent {
        fn next(&self, wait: Duration) -> Change {
            match self.0.lock().unwrap().recv_timeout(wait) {
                Ok(()) => Change::Changed,
                Err(RecvTimeoutError::Timeout) => Change::Silent,
                Err(RecvTimeoutError::Disconnected) => Change::Ended,
            }
        }

        fn ender(&self) -> Ender {
            Box::new(|| ())
        }
    }

    /// A desktop whose sessions only watch: from the changes it was given,
    /// or refusing as told.
    struct Watching {
        changes: Mutex<Option<Result<Box<dyn Changes>, Refusal>>>,
        asked: Mutex<Vec<SessionRequest>>,
    }

    impl Watching {
        fn new(changes: Result<Box<dyn Changes>, Refusal>) -> Self {
            Self {
                changes: Mutex::new(Some(changes)),
                asked: Mutex::new(Vec::new()),
            }
        }
    }

    impl ConversationSink for Watching {
        fn transcript(&self, _: TranscriptRequest) -> HubConversationTranscriptResult {
            unreachable!("a watch reads no transcript")
        }
        fn prompt(
            &self,
            _: PromptRequest,
            _: &crate::permission::PhonePermission,
            _: crate::conversation::PromptSource,
        ) -> HubAgentPromptResult {
            unreachable!("a watch writes nothing")
        }
        fn background_work(&self, _: SessionRequest) -> HubAgentBackgroundWorkResult {
            unreachable!("a watch reads no background work")
        }
        fn approval_answer(
            &self,
            _: ApprovalAnswerRequest,
            _: &crate::permission::PhonePermission,
        ) -> HubAgentPromptResult {
            unreachable!("a watch writes nothing")
        }

        fn question_answer(
            &self,
            _: QuestionAnswerRequest,
            _: &crate::permission::PhonePermission,
        ) -> HubAgentPromptResult {
            unreachable!("a watch writes nothing")
        }
        fn image(&self, _: ImageRequest) -> HubConversationImageResult {
            unreachable!("a watch reads no image")
        }
        fn watch(&self, request: SessionRequest) -> Result<Box<dyn Changes>, Refusal> {
            self.asked.lock().unwrap().push(request);
            self.changes.lock().unwrap().take().expect("one watch")
        }
    }

    fn request() -> SessionRequest {
        SessionRequest {
            workspace_id: "workspace-1".into(),
            session_id: "session-1".into(),
        }
    }

    const PACE: WatchPace = WatchPace {
        coalesce: Duration::from_millis(200),
        quiet: Duration::from_secs(30),
    };

    fn served(
        sink: Option<&dyn ConversationSink>,
        route: BoxRoute,
    ) -> Vec<HubConversationWatchEvent> {
        let mut phone = Vec::new();
        serve_watch(&mut phone, None, sink, route, request(), PACE, None);
        let mut reader = phone.as_slice();
        let mut events = Vec::new();
        while !reader.is_empty() {
            events.push(read_watch_event(&mut reader).expect("a frame"));
        }
        events
    }

    fn signals(events: &[HubConversationWatchEvent]) -> Vec<WatchSignal> {
        events.iter().map(|event| event.signal).collect()
    }

    /// The session's follow is held for the stream, and each write the
    /// provider makes is told in the conversation document's frame.
    #[test]
    fn a_watch_tells_each_write_until_the_follow_ends() {
        let (sender, receiver) = channel();
        sender.send(()).unwrap();
        drop(sender);
        let sink = Watching::new(Ok(Box::new(Sent(Mutex::new(receiver)))));
        let events = served(Some(&sink), BoxRoute::Local);
        assert_eq!(
            signals(&events),
            [WatchSignal::Watching, WatchSignal::Changed]
        );
        assert_eq!(*sink.asked.lock().unwrap(), [request()]);
    }

    #[test]
    fn phone_context_changes_wake_the_terminal_watch_without_file_writes() {
        use crate::agent_context::{AgentContexts, Publish, Target};
        use crate::test_hub::{BOX_ID, TestHub};
        use dure_hub_protocol::{
            HubCatalog,
            agent_context::{AgentLoad, ContextOutcome, ContextRequest, LoadUpdate, LongLine},
            hello::{self, HubRequest},
        };
        use std::sync::Arc;

        struct Context(std::sync::mpsc::Sender<Publish>);
        impl AgentContexts for Context {
            fn act(
                &self,
                _: &HubCatalog,
                _: &str,
                _: &str,
                _: ContextRequest,
                _: &crate::permission::PhonePermission,
            ) -> ContextOutcome {
                unreachable!("read only")
            }
            fn watch(&self, target: Target<'_>, publish: Publish) -> Option<Box<dyn Send>> {
                assert!(matches!(target,Target::Terminal(session) if *session==request()));
                self.0.send(publish).unwrap();
                Some(Box::new(()))
            }
        }
        let (send, updates) = channel();
        let (writes, receiver) = channel();
        let hub = TestHub::start(|services| {
            services
                .serving_agent_contexts(Arc::new(Context(send)))
                .serving_conversations(Arc::new(Watching::new(Ok(Box::new(Sent(Mutex::new(
                    receiver,
                )))))))
        });
        let open = HubRequest::ConversationWatchV1 {
            box_id: BOX_ID.into(),
            workspace_id: request().workspace_id,
            session_id: request().session_id,
        };
        let mut stream = hub.send(&hello::encode_phone_hello_for(hub.token(), open).unwrap());
        assert!(hello::read_ack(&mut stream).unwrap().agent_load_v1);
        let first = read_watch_event(&mut stream).unwrap();
        assert_eq!(first.signal, WatchSignal::Watching);
        assert!(first.agent_load.unchanged());
        let publish = updates.recv_timeout(Duration::from_secs(3)).unwrap();
        let load = Some(AgentLoad {
            can_compact: true,
            can_handover: true,
            hand_off: None,
            line: Some(LongLine {
                episode: "c:1".into(),
                held_up_seconds: 3000,
            }),
            handover: None,
        });
        publish(load.clone());
        let changed = read_watch_event(&mut stream).unwrap();
        assert_eq!(changed.signal, WatchSignal::Changed);
        assert_eq!(changed.agent_load, LoadUpdate::Changed(load.clone()));
        publish(load);
        writes.send(()).unwrap();
        assert!(
            read_watch_event(&mut stream)
                .unwrap()
                .agent_load
                .unchanged()
        );
        publish(None);
        assert_eq!(
            read_watch_event(&mut stream).unwrap().agent_load,
            LoadUpdate::Changed(None)
        );
        drop(writes);
    }

    #[test]
    fn a_watch_that_cannot_open_is_refused_with_its_reason() {
        let refused = |sink: Option<&dyn ConversationSink>, route: BoxRoute| {
            let events = served(sink, route);
            assert_eq!(signals(&events), [WatchSignal::Refused], "the only frame");
            events[0].code.expect("a reason")
        };
        let unused = Watching::new(Err((ConversationRefusal::Unknown, String::new())));
        assert_eq!(
            refused(Some(&unused), BoxRoute::Remote),
            ConversationRefusal::RemoteUnsupported
        );
        assert_eq!(
            refused(Some(&unused), BoxRoute::Unknown),
            ConversationRefusal::SessionNotFound
        );
        assert_eq!(
            refused(None, BoxRoute::Local),
            ConversationRefusal::Unavailable
        );
        assert!(unused.asked.lock().unwrap().is_empty());

        let unwritten = Watching::new(Err((
            ConversationRefusal::TranscriptUnavailable,
            "not written yet".into(),
        )));
        assert_eq!(
            refused(Some(&unwritten), BoxRoute::Local),
            ConversationRefusal::TranscriptUnavailable
        );
    }

    #[test]
    fn an_agent_without_a_conversation_has_nothing_to_follow() {
        let observed = ObservedAgent::from_host("terminal-1", None, None);
        let nowhere = TranscriptLocations {
            roots: dure_provider_profile::transcript::TranscriptRoots::resolve(
                std::path::Path::new("/nonexistent-home"),
                |_| None,
            ),
            home: None,
        };
        let refusal = follow(&nowhere, &observed).err().expect("refused");
        assert_eq!(refusal.0, ConversationRefusal::ConversationUnknown);
    }

    /// One agent whose transcript is a real file: the Host is observed
    /// working on it, and everything after — the follow, the reads, the
    /// hub — is the desktop's own.
    struct FileConversation {
        path: std::path::PathBuf,
        observed: ObservedAgent,
    }

    impl ConversationSink for FileConversation {
        fn transcript(&self, request: TranscriptRequest) -> HubConversationTranscriptResult {
            dure_hub_conversation::transcript_answer(
                &self.observed,
                request.limit,
                request.after.as_ref(),
                dure_hub_protocol::conversation::MAX_TRANSCRIPT_BYTES,
                dure_hub_conversation::EntryReads::default(),
                |provider, id, page| {
                    dure_provider_profile::transcript::activity_page_from_file(
                        &self.path, provider, id, page,
                    )
                },
            )
        }
        fn prompt(
            &self,
            _: PromptRequest,
            _: &crate::permission::PhonePermission,
            _: crate::conversation::PromptSource,
        ) -> HubAgentPromptResult {
            unreachable!("the phone only reads")
        }
        fn background_work(&self, _: SessionRequest) -> HubAgentBackgroundWorkResult {
            unreachable!("the phone only reads the transcript")
        }
        fn approval_answer(
            &self,
            _: ApprovalAnswerRequest,
            _: &crate::permission::PhonePermission,
        ) -> HubAgentPromptResult {
            unreachable!("the phone only reads")
        }

        fn question_answer(
            &self,
            _: QuestionAnswerRequest,
            _: &crate::permission::PhonePermission,
        ) -> HubAgentPromptResult {
            unreachable!("the phone only reads")
        }
        fn image(&self, _: ImageRequest) -> HubConversationImageResult {
            unreachable!("the phone only reads the transcript")
        }
        fn watch(&self, _: SessionRequest) -> Result<Box<dyn Changes>, Refusal> {
            follow_observed(&self.observed, |_, _| Ok(self.path.clone()))
                .map(|(_, follow)| Box::new(follow) as Box<dyn Changes>)
        }
    }

    fn working_on_conversation() -> ObservedAgent {
        use dure_hub_conversation::{ObservedConversation, ObservedRuntime};
        ObservedAgent {
            terminal_epoch: "terminal-1".into(),
            conversation: Some(ObservedConversation {
                provider_id: "claude".into(),
                conversation_id: "conversation-1".into(),
                reported_by_provider: true,
            }),
            runtime: Some(ObservedRuntime {
                revision: 7,
                turn_completed_count: 1,
                turn_open: true,
                working: true,
                attention: false,
            }),
        }
    }

    /// The phone's chat while a terminal agent works, across the real
    /// path: it reads the transcript, holds a watch, and after each
    /// write the provider makes it is told and reads only what was appended.
    #[test]
    fn a_paired_phone_follows_a_working_agents_transcript_over_tls() {
        use crate::test_hub::{BOX_ID, TestHub};
        use dure_hub_protocol::conversation::{TranscriptOutcome, read_transcript};
        use dure_hub_protocol::hello::HubRequest;
        use std::io::Write as _;
        use std::sync::Arc;
        use std::time::Instant;

        let directory = tempfile::tempdir().unwrap();
        let path = std::fs::canonicalize(directory.path())
            .unwrap()
            .join("conversation-1.jsonl");
        let record = |value: serde_json::Value| format!("{value}\n");
        std::fs::write(
            &path,
            record(serde_json::json!({"type": "user", "message": {"content": "Fix the build"}})),
        )
        .unwrap();
        // The provider appends through a handle it keeps open, as Codex does.
        let mut provider = std::fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap();
        let mut write = |value: serde_json::Value| {
            provider.write_all(record(value).as_bytes()).unwrap();
            provider.flush().unwrap();
        };
        let hub = TestHub::start(|services| {
            services.serving_conversations(Arc::new(FileConversation {
                path: path.clone(),
                observed: working_on_conversation(),
            }))
        });
        let read = |after| {
            let mut stream = hub.ask(HubRequest::ConversationTranscriptV1 {
                box_id: BOX_ID.into(),
                workspace_id: "workspace-1".into(),
                session_id: "session-1".into(),
                limit: Some(100),
                after,
                person_views: Some(true),
            });
            read_transcript(&mut stream).unwrap()
        };
        let texts = |answer: &HubConversationTranscriptResult| {
            answer
                .entries
                .iter()
                .map(|entry| entry.text.clone())
                .collect::<Vec<_>>()
        };

        let first = read(None);
        assert_eq!(first.outcome, TranscriptOutcome::Transcript);
        assert_eq!(texts(&first), ["Fix the build"]);
        let mut watch = hub.ask(HubRequest::ConversationWatchV1 {
            box_id: BOX_ID.into(),
            workspace_id: "workspace-1".into(),
            session_id: "session-1".into(),
        });
        assert_eq!(
            read_watch_event(&mut watch).unwrap().signal,
            WatchSignal::Watching
        );

        let written = Instant::now();
        write(
            serde_json::json!({"type": "assistant", "message": {"id": "m1", "content": "Reading the build log"}}),
        );
        assert_eq!(
            read_watch_event(&mut watch).unwrap().signal,
            WatchSignal::Changed
        );
        assert!(
            written.elapsed() < Duration::from_secs(3),
            "{:?}",
            written.elapsed()
        );
        let appended = read(first.cursor.clone());
        assert_eq!(appended.outcome, TranscriptOutcome::Appended);
        assert_eq!(texts(&appended), ["Reading the build log"]);

        // A tool call is appended too: it crosses by name and state, its
        // input stays on the desktop (#2015).
        write(
            serde_json::json!({"type": "assistant", "message": {"id": "m2", "content": [
                {"type": "tool_use", "id": "t1", "name": "Read", "input": {"file_path": "build.log"}}
            ]}}),
        );
        assert_eq!(
            read_watch_event(&mut watch).unwrap().signal,
            WatchSignal::Changed
        );
        let tool_only = read(appended.cursor.clone());
        assert_eq!(tool_only.outcome, TranscriptOutcome::Appended);
        assert!(tool_only.entries.is_empty());
        assert_eq!(
            tool_only
                .tools
                .iter()
                .map(|tool| (
                    tool.after_entries,
                    tool.id.as_str(),
                    tool.name.as_str(),
                    tool.state
                ))
                .collect::<Vec<_>>(),
            [(
                0,
                "t1",
                "Read",
                dure_hub_protocol::agent_chat::AgentChatToolState::Running
            )]
        );
        assert!(
            !serde_json::to_string(&tool_only)
                .unwrap()
                .contains("build.log"),
            "the call's input stays on the desktop"
        );
        let moved = |answer: &HubConversationTranscriptResult| {
            answer
                .cursor
                .as_ref()
                .and_then(|cursor| cursor.transcript.clone())
                .map(|at| at.offset)
        };
        assert!(
            moved(&tool_only) > moved(&appended),
            "the position passes the tool call"
        );

        write(
            serde_json::json!({"type": "assistant", "message": {"id": "m3", "content": "The linker flag was missing."}}),
        );
        assert_eq!(
            read_watch_event(&mut watch).unwrap().signal,
            WatchSignal::Changed
        );
        assert_eq!(
            texts(&read(tool_only.cursor)),
            ["The linker flag was missing."]
        );
    }
}
