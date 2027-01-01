//! Every kind of request a phone sends, and whether it writes. A kind that does has
//! an example here, which goes through the real hub twice: as a paired phone's, where
//! it writes, and as one whose permission ended as its request came, where nothing is
//! written.

use super::*;
use crate::agent_chat::{AgentChatSink, BackendFailure, ChatAction, ChatChanges};
use crate::agent_follow_pr::PullRequestFollows;
use crate::agent_mute::AgentMutes;
use crate::agent_read::{AgentReads, Marks};
use crate::agent_remove::{AgentRemoval, AgentRemovals};
use crate::agent_unfinished::AgentUnfinishedNotices;
use crate::conversation::{
    ApprovalAnswerRequest, ConversationSink, ImageRequest, PromptRequest, QuestionAnswerRequest,
    Refusal, SessionRequest, TranscriptRequest,
};
use crate::fault_choice::FaultChoices;
use crate::folder_questions::{
    AnsweringPhone, FolderAnswers, FolderQuestionState, FolderQuestions,
};
use crate::host::remote_box_fixtures::{RowsOnly, sessions_reaching};
use crate::personal::PersonalBackend;
use crate::roundtrip::Deliver;
use crate::server::HubServices;
use crate::session_file::{PasteTarget, SessionPastes};
use crate::ssh_key_asks::{KeyAnswers, KeyAskState, KeyAsks};
use crate::test_hub::{BOX_ID, TestHub};
use dure_hub_protocol::agent_chat::{
    AgentChatAnswer, AgentChatRefusal, HubAgentChatActionResult, HubAgentChatTimelineResult,
};
use dure_hub_protocol::agent_read::HubAgentReadResult;
use dure_hub_protocol::agent_remove::{AgentRemoveRefusal, HubAgentRemoveResult};
use dure_hub_protocol::agent_setting::{AgentSetting, HubAgentSettingResult};
use dure_hub_protocol::agent_unfinished::DismissUnfinishedOutcome;
use dure_hub_protocol::background_work::HubAgentBackgroundWorkResult;
use dure_hub_protocol::conversation::{
    ConversationRefusal, HubAgentPromptResult, HubConversationImageResult,
    HubConversationTranscriptResult,
};
use dure_hub_protocol::fault_choice::FaultChoiceOutcome;
use dure_hub_protocol::folder_question::{
    FolderAnswer, FolderAnswerOutcome, HubFolderAnswerResult, HubFolderQuestion,
};
use dure_hub_protocol::hello::{HubRequest, SourceControlAction};
use dure_hub_protocol::personal::{PersonalAnswers, PersonalCommand, encode_command};
use dure_hub_protocol::prompt_image::test_pictures::png;
use dure_hub_protocol::prompt_image::{PromptImageHeader, PromptImageType, write_image};
use dure_hub_protocol::provider_move::HubProviderMoveResult;
use dure_hub_protocol::secret;
use dure_hub_protocol::session_account::HubSessionAccountResult;
use dure_hub_protocol::session_file::SessionFileResult;
use dure_hub_protocol::ssh_key_ask::{
    HubSshKeyAnswerResult, HubSshKeyAsk, SshKeyAnswer, SshKeyAnswerOutcome,
};
use dure_hub_protocol::start_agent::HubStartAgentResult;
use dure_hub_protocol::watch::Changes;
use dure_hub_protocol::{HubFileDiffResult, HubGitStatusResult};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::io::{Read as _, Write as _};
use std::sync::Mutex;
use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Does {
    Read,
    /// It needs a [`PhonePermission`], and has an example below.
    Write,
    /// The same, and it answers for the person: only a phone they allowed may
    /// (`may_answer.rs`).
    Answer,
    /// A terminal, whose every frame asks: `remote_box_tests` and `attach.rs`.
    WriteFrames,
    /// It changes only the phone's own entry of the phone list, and finds it there
    /// again under the list's lock (`devices.rs`).
    ChangeItsEntry,
    /// It is never a paired phone's.
    NotAPhones,
}

/// What each kind does. A new kind does not compile until it says so here.
macro_rules! kinds {
    ($($kind:ident => $does:ident,)*) => {
        fn kind(request: &HubRequest) -> &'static str {
            match request { $(HubRequest::$kind { .. } => stringify!($kind),)* }
        }
        const KINDS: &[(&str, Does)] = &[$((stringify!($kind), Does::$does),)*];
    };
}

kinds! {
    UpdatePushSubscriptionV1 => ChangeItsEntry,
    UpdatePushSubscriptionV2 => ChangeItsEntry,
    HeldHostsV1 => ChangeItsEntry,
    ServerKeyV1 => ChangeItsEntry,
    StageSessionFileV1 => Write,
    StageSessionFileV2 => Write,
    Catalog => Read,
    Attach => WriteFrames,
    GitStatus => Read,
    FileDiff => Read,
    CommitDetail => Read,
    CreatePullRequest => Write,
    SetReviewers => Write,
    SourceControlWrite => Write,
    LaunchOffer => Read,
    AgentSpawnOfferV1 => Read,
    AgentSpawnStatusV1 => Read,
    AgentSpawnStartV1 => Write,
    AgentSpawnQueueListV1 => Read,
    AgentSpawnQueueGetV1 => Read,
    AgentSpawnQueueStartNowV1 => Write,
    AgentSpawnQueueReorderV1 => Write,
    AgentSpawnQueueRemoveV1 => Write,
    AgentSpawnQueueUndoV1 => Write,
    BrowseFolder => Read,
    CreateFolder => Write,
    StartAgent => Write,
    StartAgentInFolder => Write,
    SessionAccountsV1 => Read,
    SwitchSessionAccountV1 => Write,
    ProviderMovesV1 => Read,
    MoveToProviderV1 => Write,
    CancelProviderMoveV1 => Write,
    ResumeSessionV1 => Write,
    ConversationTranscriptV1 => Read,
    ConversationImageV1 => Read,
    ConversationAttachmentV1 => Read,
    AgentPromptV1 => Write,
    AgentAlertPromptV1 => Write,
    AgentChatAlertSendV1 => Write,
    AgentPromptV2 => Write,
    AgentBackgroundWorkV1 => Read,
    ConversationWatchV1 => Read,
    AgentChatTimelineV1 => Read,
    AgentChatContextV1 => Read,
    AgentChatSendV1 => Write,
    AgentChatInterruptV1 => Write,
    AgentChatAnswerV1 => Answer,
    AgentChatAlertAnswerV1 => Answer,
    AgentChatWatchV1 => Read,
    PersonalQueryV1 => Read,
    PersonalCommandV1 => Write,
    PersonalWatchV1 => Read,
    SecretV1 => Answer,
    AgentApprovalAnswerV1 => Answer,
    AgentQuestionAnswerV1 => Answer,
    SshKeyAnswerV1 => Answer,
    FolderAnswerV1 => Answer,
    AgentContextV1 => Write,
    SetAgentSettingV1 => Write,
    RemoveAgentV1 => Write,
    MarkAgentReadV1 => Write,
    SettleFaultV1 => Write,
    DismissUnfinishedV1 => Write,
    NoticeV1 => Read,
    RedeemOfferV1 => NotAPhones,
    TeamQueryV1 => NotAPhones,
    TeamCommandV1 => NotAPhones,
    TeamWatchV1 => NotAPhones,
    TeamJoinV1 => NotAPhones,
    Unsupported => NotAPhones,
}

/// Every side that writes for a phone. It writes as the real ones do, only with the
/// permission, and keeps what it wrote.
#[derive(Default)]
struct Sides(Mutex<Vec<String>>, Mutex<Vec<String>>);

impl Sides {
    fn write(&self, what: impl Into<String>, permission: &PhonePermission) {
        if permission.holds() {
            self.0.lock().unwrap().push(what.into());
        }
    }

    fn written(&self) -> Vec<String> {
        std::mem::take(&mut self.0.lock().unwrap())
    }
}

impl crate::session_resume::SessionResumes for Sides {
    fn offer(&self, _: &mut [&mut dure_hub_protocol::catalog::HubCatalogEntry]) {}
    fn resume(
        &self,
        target: dure_hub_protocol::session_resume::ResumeSession,
        _: &str,
        permission: &PhonePermission,
    ) -> dure_hub_protocol::session_resume::ResumeOutcome {
        self.write(target.action_id, permission);
        dure_hub_protocol::session_resume::ResumeOutcome::Refused
    }
}

impl crate::secret::LocalSecrets for Sides {
    fn request(
        &self,
        phone: &crate::secret::SecretPhone<'_>,
        request: secret::Request,
    ) -> crate::secret::Outcome {
        let secret::Request::TakeBack { conversation, .. } = request else {
            unreachable!("only the take-back example reaches the holder")
        };
        phone.at_write(|_| {
            self.0.lock().unwrap().push(conversation);
            secret::Reply::TakenBack {}
        })
    }
}

macro_rules! asks_the_screen {
    ($($request:ty => $reply:ty, $answer:expr;)*) => {$(
        impl Deliver<$request, $reply> for Sides {
            fn deliver(&self, request: $request, permission: &PhonePermission) -> $reply {
                self.write(format!("{request:?}"), permission);
                $answer
            }
        }
    )*};
}

asks_the_screen! {
    crate::git_status::GitStatusRequest => HubGitStatusResult, HubGitStatusResult::refused("no");
    crate::file_diff::FileDiffRequest => HubFileDiffResult, HubFileDiffResult::refused("a".to_string(), "no");
    crate::start_agent::StartAgentRequest => HubStartAgentResult, HubStartAgentResult::refused_with_code("no", "no");
    crate::session_account::SessionAccountRequest => HubSessionAccountResult, HubSessionAccountResult::refused("no", "no");
    crate::provider_move::ProviderMoveRequest => HubProviderMoveResult, HubProviderMoveResult::refused("no", "no");
    crate::agent_setting::AgentSettingRequest => HubAgentSettingResult, HubAgentSettingResult::applied();
    crate::agent_remove::AgentRemoveRequest => HubAgentRemoveResult, HubAgentRemoveResult::removed();
}

impl ConversationSink for Sides {
    fn transcript(&self, _: TranscriptRequest) -> HubConversationTranscriptResult {
        unreachable!("no example reads")
    }

    fn prompt(
        &self,
        request: PromptRequest,
        permission: &PhonePermission,
        source: crate::conversation::PromptSource,
    ) -> HubAgentPromptResult {
        if request.text == "next" {
            assert_eq!(source, crate::conversation::PromptSource::Alert);
            assert!(!request.keep_during_handover);
            if request.expected_terminal_epoch != "epoch" {
                return HubAgentPromptResult::refused(ConversationRefusal::Unavailable, "replaced");
            }
            if permission.holds() {
                self.write(request.text, permission);
                return HubAgentPromptResult::written(request.expected_terminal_epoch, "7");
            }
        }
        self.write(request.text, permission);
        HubAgentPromptResult::refused(ConversationRefusal::Unavailable, "no")
    }

    fn background_work(&self, _: SessionRequest) -> HubAgentBackgroundWorkResult {
        unreachable!("no example reads")
    }

    fn approval_answer(
        &self,
        request: ApprovalAnswerRequest,
        permission: &PhonePermission,
    ) -> HubAgentPromptResult {
        self.write(request.choice, permission);
        HubAgentPromptResult::refused(ConversationRefusal::Unavailable, "no")
    }

    fn question_answer(
        &self,
        request: QuestionAnswerRequest,
        permission: &PhonePermission,
    ) -> HubAgentPromptResult {
        self.write(request.option, permission);
        HubAgentPromptResult::refused(ConversationRefusal::Unavailable, "no")
    }

    fn answered(&self, answer: crate::conversation::PhoneAnswered<'_>) {
        self.1.lock().unwrap().push(format!("{answer:?}"));
    }

    fn image(&self, _: ImageRequest) -> HubConversationImageResult {
        unreachable!("no example reads")
    }

    fn watch(&self, _: SessionRequest) -> Result<Box<dyn Changes>, Refusal> {
        unreachable!("no example reads")
    }
}

impl crate::agent_context::AgentContexts for Sides {
    fn act(
        &self,
        _: &dure_hub_protocol::HubCatalog,
        _: &str,
        agent: &str,
        _: dure_hub_protocol::agent_context::ContextRequest,
        permission: &PhonePermission,
    ) -> dure_hub_protocol::agent_context::ContextOutcome {
        self.write(agent, permission);
        dure_hub_protocol::agent_context::ContextOutcome::Accepted
    }
    fn watch(
        &self,
        _: crate::agent_context::Target<'_>,
        _: crate::agent_context::Publish,
    ) -> Option<Box<dyn Send>> {
        None
    }
}

impl AgentChatSink for Sides {
    fn context(&self, _: &str) -> dure_hub_protocol::agent_chat::AgentChatContext {
        unreachable!("no example reads")
    }

    fn timeline(
        &self,
        _: &str,
        _: Option<u64>,
        _: Option<u32>,
        _: bool,
        _: bool,
    ) -> HubAgentChatTimelineResult {
        unreachable!("no example reads")
    }

    fn act(
        &self,
        _: &str,
        action_id: &str,
        _: ChatAction<'_>,
        permission: &PhonePermission,
    ) -> HubAgentChatActionResult {
        self.write(action_id, permission);
        HubAgentChatActionResult::done(None)
    }

    fn watch(&self, _: &str) -> Result<ChatChanges, (AgentChatRefusal, String)> {
        unreachable!("no example reads")
    }
}

impl crate::agent_spawn::AgentSpawnBackend for Sides {
    fn offered(&self) -> bool {
        true
    }
    fn queue_offered(&self) -> bool {
        true
    }
    fn request(
        &self,
        _: dure_hub_protocol::agent_spawn::Ask,
        body: Value,
        _: Option<dure_hub_protocol::HubCatalog>,
        _: Duration,
        asks: Asks<'_>,
    ) -> Result<Value, dure_hub_protocol::agent_spawn::Failure> {
        self.write(body.to_string(), &asks.permission().expect("start writes"));
        Ok(Value::Null)
    }
}

impl PersonalBackend for Sides {
    fn has_any(&self) -> bool {
        true
    }

    fn request(
        &self,
        operation: &str,
        _: Value,
        _: Duration,
        asks: Asks<'_>,
    ) -> Result<Value, BackendFailure> {
        let permission = asks.permission().expect("no example reads");
        self.write(operation, &permission);
        Ok(Value::Null)
    }

    fn changes(&self, _: Duration) -> Result<ChatChanges, BackendFailure> {
        unreachable!("no example reads")
    }
}

impl KeyAnswers for Sides {
    fn answer(&self, answer: &SshKeyAnswer, permission: &PhonePermission) -> HubSshKeyAnswerResult {
        self.write(answer.fingerprint.clone(), permission);
        HubSshKeyAnswerResult::new(SshKeyAnswerOutcome::Stale)
    }
}

impl FolderAnswers for Sides {
    fn answer(
        &self,
        answer: &FolderAnswer,
        _: &AnsweringPhone,
        permission: &PhonePermission,
    ) -> HubFolderAnswerResult {
        self.write(answer.folder.clone(), permission);
        HubFolderAnswerResult::new(FolderAnswerOutcome::Stale)
    }
}

impl AgentReads for Sides {
    fn mark(
        &self,
        agent_id: &str,
        _: &str,
        read_through: u64,
        _: Duration,
        permission: &PhonePermission,
    ) -> HubAgentReadResult {
        self.write(agent_id, permission);
        HubAgentReadResult::applied(read_through)
    }

    fn marks(&self, _: &[String], _: Duration) -> Option<Marks> {
        None
    }
}

/// This box's backend, which holds the mute of `own` (`agent_mute.rs`).
impl AgentMutes for Sides {
    fn held(&self, _: &str) -> Option<bool> {
        None
    }

    fn set(
        &self,
        agent_id: &str,
        _: bool,
        _: Duration,
        permission: &PhonePermission,
    ) -> Option<HubAgentSettingResult> {
        (agent_id == OWN).then(|| {
            self.write(agent_id, permission);
            HubAgentSettingResult::applied()
        })
    }
}

/// This box's backend, which holds pull request following for `own` (`agent_follow_pr.rs`).
impl PullRequestFollows for Sides {
    fn statuses(
        &self,
        _: &[&str],
        _: Duration,
    ) -> HashMap<String, crate::agent_follow_pr::PullRequestStatus> {
        HashMap::new()
    }

    fn set(
        &self,
        agent_id: &str,
        _: bool,
        _: Duration,
        permission: &PhonePermission,
    ) -> HubAgentSettingResult {
        self.write(agent_id, permission);
        HubAgentSettingResult::applied()
    }
}

impl FaultChoices for Sides {
    fn waiting(&self, _: Duration) -> HashMap<String, String> {
        HashMap::new()
    }

    fn settle(
        &self,
        attempt_id: &str,
        _: bool,
        _: Duration,
        permission: &PhonePermission,
    ) -> FaultChoiceOutcome {
        self.write(attempt_id, permission);
        FaultChoiceOutcome::Settled
    }
}

impl AgentUnfinishedNotices for Sides {
    fn list(
        &self,
        _: &[String],
        _: Duration,
    ) -> HashMap<String, dure_hub_protocol::catalog::SessionUnfinished> {
        HashMap::new()
    }

    fn dismiss(
        &self,
        agent_id: &str,
        episode: &str,
        _: Duration,
        permission: &PhonePermission,
    ) -> DismissUnfinishedOutcome {
        self.write(format!("{agent_id}:{episode}"), permission);
        DismissUnfinishedOutcome::Dismissed
    }
}

impl AgentRemovals for Sides {
    fn removable(&self, _: &[&str], _: Duration) -> HashSet<String> {
        HashSet::new()
    }

    /// Refused, so the screen after it hears nothing and one write is one press.
    fn remove(
        &self,
        removal: AgentRemoval<'_>,
        _: Duration,
        permission: &PhonePermission,
    ) -> HubAgentRemoveResult {
        self.write(removal.agent_id, permission);
        HubAgentRemoveResult::refused("no", AgentRemoveRefusal::NotRemovable)
    }
}

/// The agent whose mute this box's backend holds. Any other's is the screen's.
const OWN: &str = "own";

impl SessionPastes for Sides {
    fn paste(
        &self,
        target: &PasteTarget,
        _: PromptImageType,
        _: &[u8],
        permission: &PhonePermission,
    ) -> SessionFileResult {
        self.write(target.session_id.clone(), permission);
        SessionFileResult::Saved { path: "/a".into() }
    }
}

fn key_answer() -> SshKeyAnswer {
    SshKeyAnswer {
        host_id: "host".into(),
        name: "build.example".into(),
        fingerprint: "SHA256:key".into(),
        since: "1".into(),
        accept: true,
    }
}

fn folder_answer() -> FolderAnswer {
    FolderAnswer {
        operation_id: "start".into(),
        folder: "/Users/dev/outside".into(),
        provider_id: "claude".into(),
        account: None,
        server: None,
        trust: true,
    }
}

/// One request of each kind that writes, with what follows its greeting. A kind that
/// one of two sides writes for has an example for each.
fn examples(home: &std::path::Path) -> Vec<(HubRequest, Vec<u8>)> {
    let id = |name: &str| name.to_string();
    let picture = png(8, 8);
    let image = PromptImageHeader {
        media_type: "image/png".into(),
        bytes: picture.len() as u64,
    };
    let mut framed = Vec::new();
    write_image(&mut framed, &picture).unwrap();
    let older = crate::session_file::older_paste("picture.png", &picture);
    let home = home.to_string_lossy().into_owned();
    let with = |request: HubRequest, body: &[u8]| (request, body.to_vec());
    let mut take_back = Vec::new();
    secret::Outgoing::new(
        &secret::Header::TakeBack {
            conversation: id("direct"),
            seq: 1,
        },
        &[],
    )
    .unwrap()
    .send(&mut take_back)
    .unwrap();
    let launch = (id("kind"), id("action"));
    vec![
        with(HubRequest::SecretV1, &take_back),
        with(
            HubRequest::StageSessionFileV1 {
                session_id: id("standalone_abc"),
            },
            &older,
        ),
        with(
            HubRequest::StageSessionFileV2 {
                box_id: BOX_ID.into(),
                workspace_id: id("workspace"),
                session_id: id("session"),
                expected_terminal_epoch: id("terminal"),
                image: image.clone(),
            },
            &framed,
        ),
        with(
            HubRequest::CreatePullRequest {
                session_id: id("session"),
                title: id("title"),
                body: id("body"),
                draft: false,
            },
            &[],
        ),
        with(
            HubRequest::SetReviewers {
                session_id: id("session"),
                action_id: id("action"),
                number: 1,
                add: vec![id("someone")],
                remove: Vec::new(),
            },
            &[],
        ),
        with(
            HubRequest::SourceControlWrite {
                session_id: id("session"),
                action_id: id("action"),
                action: SourceControlAction::Push,
            },
            &[],
        ),
        with(
            HubRequest::CreateFolder {
                parent: home.clone(),
                name: id("made"),
            },
            &[],
        ),
        with(HubRequest::AgentSpawnStartV1, &dure_hub_protocol::agent_spawn::encode_request(
            &serde_json::json!({"schemaVersion":1,"idempotencyKey":"phone-start","note":"hello","place":{"kind":"no_project"}}),
            dure_hub_protocol::agent_spawn::Ask::Start).unwrap()),
        with(HubRequest::AgentSpawnQueueStartNowV1, &dure_hub_protocol::agent_spawn::encode_request(
            &serde_json::json!({"schemaVersion":1,"queueId":"queue-1"}),
            dure_hub_protocol::agent_spawn::Ask::QueueStartNow).unwrap()),
        with(HubRequest::AgentSpawnQueueReorderV1, &dure_hub_protocol::agent_spawn::encode_request(
            &serde_json::json!({"schemaVersion":1,"queueId":"queue-1","move":"up"}),
            dure_hub_protocol::agent_spawn::Ask::QueueReorder).unwrap()),
        with(HubRequest::AgentSpawnQueueRemoveV1, &dure_hub_protocol::agent_spawn::encode_request(
            &serde_json::json!({"schemaVersion":1,"queueId":"queue-1"}),
            dure_hub_protocol::agent_spawn::Ask::QueueRemove).unwrap()),
        with(HubRequest::AgentSpawnQueueUndoV1, &dure_hub_protocol::agent_spawn::encode_request(
            &serde_json::json!({"schemaVersion":1,"idempotencyKey":"undo-1","undoToken":"undo-tok"}),
            dure_hub_protocol::agent_spawn::Ask::QueueUndo).unwrap()),
        with(
            HubRequest::StartAgent {
                target_id: id("target"),
                kind_id: launch.0.clone(),
                action_id: launch.1.clone(),
                use_worktree: true,
                branch: None,
            },
            &[],
        ),
        with(
            HubRequest::StartAgentInFolder {
                target_id: id("target"),
                folder_path: home,
                kind_id: launch.0,
                action_id: launch.1,
                use_worktree: true,
                branch: None,
            },
            &[],
        ),
        with(
            HubRequest::ResumeSessionV1 { target: dure_hub_protocol::session_resume::ResumeSession {
                box_id: BOX_ID.into(), workspace_id: id("workspace"), session_id: id("session"),
                agent_id: id("agent"), terminal_epoch: id("epoch"), action_id: id("press"),
            } },
            &[],
        ),
        with(
            HubRequest::SwitchSessionAccountV1 {
                session_id: id("session"),
                action_id: id("action"),
                account_id: None,
                confirm_restart: true,
                confirm_outside_project: None,
            },
            &[],
        ),
        with(
            HubRequest::MoveToProviderV1 {
                session_id: id("session"),
                action_id: id("action"),
                agent_id: id("agent"),
                from_provider: id("claude"),
                to_provider: id("codex"),
                account_id: None,
            },
            &[],
        ),
        with(
            HubRequest::CancelProviderMoveV1 {
                session_id: id("session"),
                action_id: id("action"),
                agent_id: id("agent"),
                change_id: id("change"),
            },
            &[],
        ),
        with(
            HubRequest::AgentPromptV1 {
                box_id: BOX_ID.into(),
                workspace_id: id("workspace"),
                session_id: id("session"),
                text: id("a prompt"),
                expected_terminal_epoch: id("terminal"),
                expected_conversation_id: None,
            },
            &[],
        ),
        with(HubRequest::AgentAlertPromptV1 {
            box_id: BOX_ID.into(),workspace_id:id("workspace"),session_id:id("session"),
            expected_terminal_epoch:id("epoch"),text:id("next").into(),notice:id("t.0123456789abcdef0123456789abcdef"),
        },&[]),
        with(HubRequest::AgentChatAlertSendV1 {
            box_id:BOX_ID.into(),agent_id:id("agent"),action_id:id("press"),interaction_session_id:id("chat"),text:id("a message").into(),
        },&[]),
        with(
            HubRequest::AgentPromptV2 {
                box_id: BOX_ID.into(),
                workspace_id: id("workspace"),
                session_id: id("session"),
                text: id("a prompt"),
                expected_terminal_epoch: id("terminal"),
                expected_conversation_id: None,
                images: vec![image],
            },
            &framed,
        ),
        with(
            HubRequest::AgentChatSendV1 {
                box_id: BOX_ID.into(),
                agent_id: id("agent"),
                action_id: id("press-1"),
                text: id("a message"),
            },
            &[],
        ),
        with(
            HubRequest::AgentChatInterruptV1 {
                box_id: BOX_ID.into(),
                agent_id: id("agent"),
                action_id: id("press-2"),
                turn_id: id("turn"),
            },
            &[],
        ),
        with(
            HubRequest::AgentChatAnswerV1 {
                box_id: BOX_ID.into(),
                agent_id: id("agent"),
                action_id: id("press-3"),
                request_id: id("request"),
                answer: AgentChatAnswer::Permission {
                    allow: true,
                    shown: None,
                },
            },
            &[],
        ),
        with(
            HubRequest::AgentChatAlertAnswerV1 {
                box_id: BOX_ID.into(),
                agent_id: id("agent"),
                action_id: id("press-4"),
                interaction_session_id: id("interaction"),
                request_id: id("request"),
                answer: AgentChatAnswer::Permission { allow: false, shown: None },
            },
            &[],
        ),
        with(
            HubRequest::AgentApprovalAnswerV1 {
                box_id: BOX_ID.into(),
                workspace_id: id("workspace"),
                session_id: id("session"),
                expected_terminal_epoch: id("terminal"),
                attention_id: id("attention"),
                choice: id("approve"),
                shown: None,
            },
            &[],
        ),
        with(
            HubRequest::AgentQuestionAnswerV1 {
                box_id: BOX_ID.into(),
                workspace_id: id("workspace"),
                session_id: id("session"),
                expected_terminal_epoch: id("terminal"),
                attention_id: id("attention"),
                question: id("which"),
                option: id("this one"),
            },
            &[],
        ),
        with(
            HubRequest::PersonalCommandV1 {
                box_id: BOX_ID.into(),
            },
            &encode_command(&PersonalCommand::Open {
                agent_id: id("agent"),
            })
            .unwrap(),
        ),
        with(
            HubRequest::SshKeyAnswerV1 {
                answer: key_answer(),
            },
            &[],
        ),
        with(
            HubRequest::FolderAnswerV1 {
                answer: folder_answer(),
            },
            &[],
        ),
        with(
            HubRequest::SetAgentSettingV1 {
                agent_id: id("agent"),
                setting: AgentSetting::NotificationsMuted { muted: true },
            },
            &[],
        ),
        with(
            HubRequest::SetAgentSettingV1 {
                agent_id: id(OWN),
                setting: AgentSetting::NotificationsMuted { muted: true },
            },
            &[],
        ),
        with(
            HubRequest::SetAgentSettingV1 {
                agent_id: id(OWN),
                setting: AgentSetting::FollowPullRequest { following: true },
            },
            &[],
        ),
        with(
            HubRequest::AgentContextV1 {
                box_id: BOX_ID.into(),
                agent_id: id("agent"),
                request: dure_hub_protocol::agent_context::ContextRequest::Handover { action_id: id("press") },
            },
            &[],
        ),
        with(
            HubRequest::RemoveAgentV1 {
                agent_id: id("agent"),
                action_id: id("remove-1"),
            },
            &[],
        ),
        with(
            HubRequest::MarkAgentReadV1 {
                agent_id: id("agent"),
                terminal_epoch: id("terminal"),
                read_through: 1,
            },
            &[],
        ),
        with(
            HubRequest::SettleFaultV1 {
                attempt_id: id("attempt"),
                go_on: true,
            },
            &[],
        ),
        with(
            HubRequest::DismissUnfinishedV1 {
                agent_id: id("agent"),
                episode: id("rest:term:ep1:1"),
            },
            &[],
        ),
    ]
}

/// No kind that writes is without an example, so none can be added without the test
/// below seeing it.
#[test]
fn every_kind_that_writes_has_an_example() {
    let home = tempfile::tempdir().unwrap();
    let mut shown: Vec<_> = examples(home.path())
        .iter()
        .map(|(it, _)| kind(it))
        .collect();
    let writes = KINDS
        .iter()
        .filter(|(_, does)| matches!(does, Does::Write | Does::Answer));
    let mut writes: Vec<_> = writes.map(|(kind, _)| *kind).collect();
    shown.sort_unstable();
    shown.dedup();
    writes.sort_unstable();
    assert_eq!(shown, writes);
}

fn late_press(hub: &TestHub, index: usize) -> dure_hub_protocol::conversation::AgentPromptState {
    let request = serde_json::from_value(json!({"kind":"agent_alert_prompt_v1","box_id":BOX_ID,
        "workspace_id":"workspace","session_id":"session","expected_terminal_epoch":"epoch",
        "notice":format!("t.{index:032x}"),"text":"next"}))
    .unwrap();
    dure_hub_protocol::conversation::read_prompt(&mut hub.ask_as(hub.token(), request))
        .unwrap()
        .state
}

#[test]
fn an_unseen_press_survives_expiry_and_eviction() {
    use dure_hub_protocol::conversation::AgentPromptState;
    let store = Arc::new(crate::notice::NoticeStore::default());
    let sides = Arc::new(Sides::default());
    let hub = TestHub::start(|services| {
        services
            .keeping_notices(store.clone())
            .serving_conversations(sides.clone())
    });
    let now = std::time::Instant::now();
    let keep = |index: usize, at| {
        store.keep_answer(
            &format!("t.{index:032x}"),
            serde_json::from_value(
                json!({"hub_notice_version":1,"status":"found","key":"session","text":"Done",
        "reply":{"terminalEpoch":"epoch"}}),
            )
            .unwrap(),
            vec![hub.phone_id().into()],
            at,
        )
    };
    keep(0, now - std::time::Duration::from_secs(660));
    let expired = late_press(&hub, 0);
    for i in 1..=65 {
        keep(i, now);
    }
    let evicted = late_press(&hub, 1);
    assert_eq!([expired, evicted], [AgentPromptState::WrittenToPty; 2]);
    assert_eq!(sides.written(), ["next", "next"]);
}

#[test]
fn restarting_forgets_the_notice_but_remembers_the_press() {
    use dure_hub_protocol::conversation::AgentPromptState;
    let root = Arc::new(tempfile::tempdir().unwrap());
    let sides = Arc::new(Sides::default());
    let start = || {
        TestHub::start_in(root.clone(), |services| {
            services.serving_conversations(sides.clone())
        })
    };
    let phone = start().phone_id().to_owned();
    let hub = start();
    assert_eq!(hub.phone_id(), phone);
    assert_eq!(late_press(&hub, 2), AgentPromptState::WrittenToPty);
    drop(hub);
    let saved = std::fs::read_to_string(root.path().join("terminal-replies.json")).unwrap();
    assert!(!saved.contains("next"));
    let hub = start();
    assert_eq!(late_press(&hub, 2), AgentPromptState::Unknown);
    assert_eq!(late_press(&hub, 3), AgentPromptState::WrittenToPty);
    assert_eq!(sides.written(), ["next", "next"]);
}

#[test]
fn a_broken_press_record_refuses_without_writing() {
    use dure_hub_protocol::conversation::AgentPromptState;
    let sides = Arc::new(Sides::default());
    let hub = TestHub::start(|services| services.serving_conversations(sides.clone()));
    let path = hub.registry().root().join("terminal-replies.json");
    std::fs::create_dir(&path).unwrap();
    assert_eq!(late_press(&hub, 2), AgentPromptState::Refused);
    std::fs::remove_dir(&path).unwrap();
    std::fs::write(&path, "{").unwrap();
    assert_eq!(late_press(&hub, 3), AgentPromptState::Refused);
    assert!(sides.written().is_empty());
}

#[test]
fn answer_reply_claims_one_terminal_write_even_if_the_receipt_was_lost() {
    use dure_hub_protocol::conversation::{AgentPromptState, read_prompt};
    let store = Arc::new(crate::notice::NoticeStore::default());
    let sides = Arc::new(Sides::default());
    let hub = TestHub::start(|services| {
        services
            .keeping_notices(store.clone())
            .serving_conversations(sides.clone())
    });
    let id = "t.0123456789abcdef0123456789abcdef";
    let answer = serde_json::from_value(
        json!({"hub_notice_version":1,"status":"found","key":"session","text":"Done",
        "reply":{"terminalEpoch":"epoch"}}),
    )
    .unwrap();
    store.keep_answer(
        id,
        answer,
        vec![hub.phone_id().into()],
        std::time::Instant::now(),
    );
    let press = |id: &str, epoch| {
        let request =
            serde_json::from_value(json!({"kind":"agent_alert_prompt_v1","box_id":BOX_ID,
            "workspace_id":"workspace","session_id":"session","expected_terminal_epoch":epoch,
            "notice":id,"text":"next"}))
            .unwrap();
        read_prompt(&mut hub.ask_as(hub.token(), request)).unwrap()
    };
    assert_eq!(
        press("t.1123456789abcdef0123456789abcdef", "other").state,
        AgentPromptState::Refused
    );
    assert!(sides.written().is_empty());
    assert_eq!(press(id, "epoch").state, AgentPromptState::WrittenToPty);
    assert_eq!(sides.written(), ["next"]);
    assert_eq!(press(id, "epoch").state, AgentPromptState::Unknown);
    store.clear();
    assert_eq!(press(id, "epoch").state, AgentPromptState::Unknown);
    assert!(sides.written().is_empty());
}

#[test]
fn what_a_phone_asks_for_is_written_only_while_it_is_paired() {
    let home = tempfile::tempdir().unwrap();
    let sides = Arc::new(Sides::default());
    let asked = Arc::new(KeyAskState::default());
    let key = key_answer();
    asked.set(vec![HubSshKeyAsk {
        host_id: key.host_id,
        host_label: None,
        name: key.name,
        key_type: "ssh-ed25519".into(),
        fingerprint: key.fingerprint,
        since: key.since,
        asked_by: None,
        plain: true,
    }]);
    let folders = Arc::new(FolderQuestionState::default());
    let folder = folder_answer();
    folders.set(vec![HubFolderQuestion {
        operation_id: folder.operation_id,
        folder: folder.folder,
        provider_id: folder.provider_id,
        account: None,
        provider_name: None,
        account_name: None,
        agent_name: "outside".into(),
        asked_by: None,
        schedule: None,
        moves: false,
        account_gone: false,
        server: None,
    }]);
    let mut sessions = sessions_reaching(Arc::new(RowsOnly));
    sessions.local = Arc::new(crate::session_file::OneSession("standalone_abc"));
    let hub = TestHub::start(|services| {
        let services = HubServices {
            source: Arc::new(sessions),
            conversations: Some(sides.clone()),
            ..services
        };
        services
            .asking_keys(KeyAsks::new(asked, sides.clone()))
            .asking_folders(FolderQuestions::new(folders, sides.clone()))
            .browsing_folders_in(home.path().to_path_buf())
            .saving_attachments_in(home.path().join("attachments"))
            .launching(sides.clone(), Arc::default())
            .reporting_status(sides.clone())
            .switching_accounts(sides.clone())
            .moving_providers(sides.clone())
            .resuming_sessions(sides.clone())
            .marking_reads(sides.clone())
            .changing_agent_settings(sides.clone())
            .removing_agents_on_screen(sides.clone())
            .removing_agents(sides.clone())
            .holding_mutes(sides.clone())
            .following_pull_requests(sides.clone())
            .settling_faults(sides.clone())
            .serving_unfinished(sides.clone())
            .serving_agent_chats(sides.clone())
            .serving_agent_contexts(sides.clone())
            .serving_personal(sides.clone())
            .serving_local_secrets(sides.clone())
            .serving_agent_spawn(sides.clone())
            .saving_pastes_with(sides.clone(), Arc::default())
    });
    let made = home.path().join("made");
    let ask_as = |token: &str, (request, body): (HubRequest, Vec<u8>)| {
        let waits_for_ready = matches!(request, HubRequest::SecretV1);
        let mut phone = hub.ask_as(token, request);
        // One that ended may be gone before it has sent all.
        if !waits_for_ready || matches!(secret::read_reply(&mut phone), Ok(secret::Reply::Ready {}))
        {
            let _ = phone.write_all(&body).and_then(|()| phone.flush());
        }
        let _ = phone.read_to_end(&mut Vec::new());
        let folder = std::fs::remove_dir(&made).is_ok();
        let mut written = sides.written();
        written.extend(folder.then(|| "made".to_string()));
        written
    };
    let ask = |example| ask_as(hub.token(), example);
    let question = || {
        let answers = PersonalCommand::Post {
            conversation: "conversation".into(),
            body: "Yes".into(),
            client_id: "answer-1".into(),
            read_through: None,
            attachments: Vec::new(),
            answers: Some(PersonalAnswers {
                seq: 1,
                value: Some(
                    serde_json::from_value(json!({ "kind": "select", "optionIds": ["yes"] }))
                        .unwrap(),
                ),
            }),
        };
        let asked = HubRequest::PersonalCommandV1 {
            box_id: BOX_ID.into(),
        };
        (asked, encode_command(&answers).unwrap())
    };
    let other = hub.registry().register("not allowed yet".into()).unwrap();
    for example in examples(home.path()) {
        let kind = kind(&example.0);
        let answers = KINDS.contains(&(kind, Does::Answer));
        assert_eq!(
            ask_as(&other.token, example.clone()).len(),
            usize::from(!answers),
            "{kind} of a phone the person has not allowed to answer"
        );
        assert_eq!(ask(example).len(), 1, "{kind} of a paired phone");
    }
    // Both answers are on record, by the phone that gave them.
    let answered = std::mem::take(&mut *sides.1.lock().unwrap());
    assert_eq!(answered.len(), 2, "{answered:?}");
    for (answer, kind) in answered.iter().zip(["Approval", "Question"]) {
        assert!(answer.contains(hub.phone_id()), "{answer}");
        assert!(answer.contains(kind), "{answer}");
        assert!(!answer.contains("this one"), "{answer}");
    }
    assert!(ask_as(&other.token, question()).is_empty());
    // A targeted reply in words can also settle an open/passed question in the
    // backend, so it stays behind the same answer permission gate (#4837).
    let word_reply = || {
        (
            HubRequest::PersonalCommandV1 {
                box_id: BOX_ID.into(),
            },
            encode_command(&PersonalCommand::Post {
                conversation: "conversation".into(),
                body: "Yes, that one.".into(),
                client_id: "reply-1".into(),
                read_through: None,
                attachments: Vec::new(),
                answers: Some(PersonalAnswers {
                    seq: 1,
                    value: None,
                }),
            })
            .unwrap(),
        )
    };
    assert!(ask_as(&other.token, word_reply()).is_empty());
    assert_eq!(ask(word_reply()).len(), 1);
    // Confirming an account switch outside a project's allowed accounts
    // answers for the person, so it stays behind the same answer permission
    // gate (#4643 Step B) while ordinary switches keep working.
    let outside_switch = || {
        (
            HubRequest::SwitchSessionAccountV1 {
                session_id: "session".into(),
                action_id: "outside-press".into(),
                account_id: Some("acct-spare".into()),
                confirm_restart: true,
                confirm_outside_project: Some(
                    dure_hub_protocol::session_account::OutsideProjectConfirm {
                        agent_id: "agent-1".into(),
                        project_id: "project-1".into(),
                        project_name: "Client Portal".into(),
                        set_tag: "v1:abc".into(),
                    },
                ),
            },
            Vec::new(),
        )
    };
    assert!(ask_as(&other.token, outside_switch()).is_empty());
    assert_eq!(ask(outside_switch()).len(), 1);
    // Each refusal says why, so the phone sends the person to the app.
    let (request, body) = question();
    let mut phone = hub.ask_as(&other.token, request);
    phone.write_all(&body).and_then(|()| phone.flush()).unwrap();
    let mut told = vec![Vec::new()];
    let _ = phone.read_to_end(&mut told[0]);
    let (outside_req, _) = outside_switch();
    let mut outside_phone = hub.ask_as(&other.token, outside_req);
    let mut outside_frame = Vec::new();
    let _ = outside_phone.read_to_end(&mut outside_frame);
    told.push(outside_frame);
    let refused = examples(home.path()).into_iter();
    let refused = refused.filter_map(|(request, _)| crate::may_answer::refusal(&request));
    told.extend(refused.map(|(frame, _)| frame.unwrap()));
    assert_eq!(told.len(), 8);
    for frame in told {
        let told = String::from_utf8_lossy(&frame);
        assert!(told.contains("phone_not_allowed"), "{told}");
    }
    assert_eq!(ask(question()).len(), 1);
    // Don't allow keeps the phone paired, for everything but answers.
    hub.registry()
        .decide_answers(&other.device_id, false)
        .unwrap();
    assert!(ask_as(&other.token, question()).is_empty());
    assert!(ask_as(&other.token, outside_switch()).is_empty());
    for mut example in examples(home.path()) {
        if let HubRequest::AgentAlertPromptV1 { notice, .. } = &mut example.0 {
            *notice = "t.2123456789abcdef0123456789abcdef".into();
        }
        let answers = KINDS.contains(&(kind(&example.0), Does::Answer));
        assert_eq!(ask_as(&other.token, example).len(), usize::from(!answers));
    }
    hub.registry()
        .decide_answers(&other.device_id, true)
        .unwrap();
    assert_eq!(ask_as(&other.token, question()).len(), 1, "from then on");
    assert_eq!(
        ask_as(&other.token, outside_switch()).len(),
        1,
        "allowed phone can confirm outside-project switches"
    );
    hub.connections().permit_nothing(true);
    for mut example in examples(home.path()) {
        if let HubRequest::AgentAlertPromptV1 { notice, .. } = &mut example.0 {
            // Exercise permission on a fresh press, without a prior reservation.
            *notice = "t.1123456789abcdef0123456789abcdef".into();
        }
        let kind = kind(&example.0);
        assert_eq!(
            ask(example),
            Vec::<String>::new(),
            "{kind} of a removed phone"
        );
    }
    let saved = std::fs::read_dir(home.path().join("attachments"));
    assert_eq!(saved.map_or(0, Iterator::count), 0, "its pictures are gone");
}
