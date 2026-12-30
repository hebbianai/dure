//! Whether a phone may answer for the person: an approval, a question of a chat
//! or of a message, a server's key, a folder an agent waits to start in.
//!
//! Pairing lets a phone read and write to agents. Its answers count only once
//! the person allowed that phone in the app's main window, which writes it to the
//! phone's entry of the device list ([`DeviceRegistry::decide_answers`]). Nothing a
//! phone or the backend can be asked does that. Until then each answer is refused
//! here, before any side hears of it, and the refusal sends the person to the app.
//!
//! [`DeviceRegistry::decide_answers`]: crate::devices::DeviceRegistry::decide_answers

use dure_hub_protocol::agent_chat::{
    self, AgentChatRefusal, AgentChatRefusalReason, HubAgentChatActionResult,
};
use dure_hub_protocol::conversation::{self, ConversationRefusal, HubAgentPromptResult};
use dure_hub_protocol::folder_question::{self, FolderAnswerOutcome, HubFolderAnswerResult};
use dure_hub_protocol::frame::FrameError;
use dure_hub_protocol::hello::HubRequest;
use dure_hub_protocol::personal::PersonalCommand;
use dure_hub_protocol::session_account::{self, HubSessionAccountResult};
use dure_hub_protocol::ssh_key_ask::{self, HubSshKeyAnswerResult, SshKeyAnswerOutcome};

/// For the hub's log, and for a phone that shows the hub's sentence with a
/// reason it does not know, as an older one does in a chat.
const ALLOW_IT_FIRST: &str =
    "In Dure on the computer, allow this phone under Settings → Phone, then answer again.";

/// What an answer is refused with, as a frame and its name in the log. None: the
/// request answers nothing. A message's question is [`answers`]' to tell, since
/// its command follows the greeting.
pub(crate) fn refusal(request: &HubRequest) -> Option<(Result<Vec<u8>, FrameError>, &'static str)> {
    match request {
        HubRequest::AgentApprovalAnswerV1 { .. } | HubRequest::AgentQuestionAnswerV1 { .. } => {
            Some((
                conversation::encode_prompt(&HubAgentPromptResult::refused(
                    ConversationRefusal::PhoneNotAllowed,
                    ALLOW_IT_FIRST,
                )),
                "answer_result",
            ))
        }
        HubRequest::AgentChatAnswerV1 { .. } | HubRequest::AgentChatAlertAnswerV1 { .. } => Some((
            agent_chat::encode_action(
                &HubAgentChatActionResult::refused(AgentChatRefusal::Rejected, ALLOW_IT_FIRST)
                    .because(AgentChatRefusalReason::PhoneNotAllowed),
            ),
            "chat_answer",
        )),
        // An older phone too sends the person to the computer for this one.
        HubRequest::SshKeyAnswerV1 { .. } => Some((
            ssh_key_ask::encode(&HubSshKeyAnswerResult {
                phone_not_allowed: true,
                ..HubSshKeyAnswerResult::new(SshKeyAnswerOutcome::CheckOnComputer)
            }),
            "key_answer",
        )),
        HubRequest::FolderAnswerV1 { .. } => Some((
            folder_question::encode(&HubFolderAnswerResult::new(
                FolderAnswerOutcome::PhoneNotAllowed,
            )),
            "folder_answer",
        )),
        // Confirming an account switch outside a project's allowed accounts
        // answers for the person, so only an allowed phone may do it (#4643).
        HubRequest::SwitchSessionAccountV1 {
            confirm_outside_project: Some(_),
            ..
        } => Some((
            session_account::encode(&HubSessionAccountResult::refused(
                ALLOW_IT_FIRST,
                "phone_not_allowed",
            )),
            "account_answer",
        )),
        _ => None,
    }
}

/// Whether a command answers a message's question. Plain words do not.
pub(crate) fn answers(command: &PersonalCommand) -> bool {
    matches!(
        command,
        PersonalCommand::Post {
            answers: Some(_),
            ..
        }
    )
}
