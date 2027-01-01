//! One request of every kind the hub serves outside team organizations.

use dure_hub_protocol::agent_chat::AgentChatAnswer;
use dure_hub_protocol::agent_setting::AgentSetting;
use dure_hub_protocol::hello::{GitStatusWant, HubRequest, SourceControlAction};

/// How many kinds [`existing_kinds`] covers: every kind but the team's four,
/// and the one no build knows.
pub const EXISTING_KINDS: usize = 67;

/// One request of every kind that is not a team kind, with ids nothing has.
#[must_use]
pub fn existing_kinds() -> Vec<HubRequest> {
    let id = || "qa-none".to_string();
    vec![
        HubRequest::UpdatePushSubscriptionV1 { subscription: None },
        HubRequest::UpdatePushSubscriptionV2 { registration: None },
        HubRequest::StageSessionFileV1 { session_id: id() },
        HubRequest::Catalog,
        HubRequest::Attach {
            attach_outcome: false,
            writable: true,
            box_id: id(),
        },
        HubRequest::GitStatus {
            session_id: id(),
            want: GitStatusWant::Changes,
        },
        HubRequest::FileDiff {
            session_id: id(),
            path: id(),
            commit: None,
        },
        HubRequest::CreatePullRequest {
            session_id: id(),
            title: id(),
            body: id(),
            draft: true,
        },
        HubRequest::CommitDetail {
            session_id: id(),
            commit: id(),
        },
        HubRequest::SetReviewers {
            session_id: id(),
            action_id: id(),
            number: 1,
            add: vec![id()],
            remove: Vec::new(),
        },
        HubRequest::SourceControlWrite {
            session_id: id(),
            action_id: id(),
            action: SourceControlAction::Push,
        },
        HubRequest::LaunchOffer,
        HubRequest::BrowseFolder { path: None },
        HubRequest::CreateFolder {
            parent: id(),
            name: id(),
        },
        HubRequest::StartAgent {
            target_id: id(),
            kind_id: id(),
            action_id: id(),
            use_worktree: false,
            branch: None,
        },
        HubRequest::StartAgentInFolder {
            target_id: id(),
            folder_path: id(),
            kind_id: id(),
            action_id: id(),
            use_worktree: false,
            branch: None,
        },
        HubRequest::SessionAccountsV1 { session_id: id() },
        HubRequest::ResumeSessionV1 {
            target: dure_hub_protocol::session_resume::ResumeSession {
                box_id: id(),
                workspace_id: id(),
                session_id: id(),
                terminal_epoch: id(),
                agent_id: id(),
                action_id: id(),
            },
        },
        HubRequest::SwitchSessionAccountV1 {
            session_id: id(),
            action_id: id(),
            account_id: None,
            confirm_restart: false,
            confirm_outside_project: None,
        },
        HubRequest::ProviderMovesV1 { session_id: id() },
        HubRequest::MoveToProviderV1 {
            session_id: id(),
            action_id: id(),
            agent_id: id(),
            from_provider: id(),
            to_provider: id(),
            account_id: None,
        },
        HubRequest::CancelProviderMoveV1 {
            session_id: id(),
            action_id: id(),
            agent_id: id(),
            change_id: id(),
        },
        HubRequest::ConversationTranscriptV1 {
            box_id: id(),
            workspace_id: id(),
            session_id: id(),
            limit: None,
            after: None,
            person_views: None,
        },
        HubRequest::ConversationImageV1 {
            box_id: id(),
            workspace_id: id(),
            session_id: id(),
            expected_conversation_id: id(),
            record: 0,
            index: 0,
        },
        HubRequest::AgentPromptV1 {
            box_id: id(),
            workspace_id: id(),
            session_id: id(),
            text: id(),
            expected_terminal_epoch: id(),
            expected_conversation_id: None,
        },
        HubRequest::AgentBackgroundWorkV1 {
            box_id: id(),
            workspace_id: id(),
            session_id: id(),
        },
        HubRequest::ConversationWatchV1 {
            box_id: id(),
            workspace_id: id(),
            session_id: id(),
        },
        HubRequest::AgentChatTimelineV1 {
            box_id: id(),
            agent_id: id(),
            before: None,
            limit: None,
            person_views: None,
        },
        HubRequest::AgentChatContextV1 {
            box_id: id(),
            agent_id: id(),
        },
        HubRequest::AgentChatSendV1 {
            box_id: id(),
            agent_id: id(),
            action_id: id(),
            text: id(),
        },
        HubRequest::AgentChatAlertSendV1 {
            box_id: id(),
            agent_id: id(),
            action_id: id(),
            interaction_session_id: id(),
            text: id().into(),
        },
        HubRequest::AgentAlertPromptV1 {
            box_id: id(),
            workspace_id: id(),
            session_id: id(),
            expected_terminal_epoch: id(),
            text: id().into(),
            notice: id(),
        },
        HubRequest::AgentChatInterruptV1 {
            box_id: id(),
            agent_id: id(),
            action_id: id(),
            turn_id: id(),
        },
        HubRequest::AgentChatAnswerV1 {
            box_id: id(),
            agent_id: id(),
            action_id: id(),
            request_id: id(),
            answer: AgentChatAnswer::Permission {
                allow: true,
                shown: None,
            },
        },
        HubRequest::AgentChatAlertAnswerV1 {
            box_id: id(),
            agent_id: id(),
            action_id: id(),
            interaction_session_id: id(),
            request_id: id(),
            answer: AgentChatAnswer::Permission {
                allow: false,
                shown: None,
            },
        },
        HubRequest::AgentChatWatchV1 {
            box_id: id(),
            agent_id: id(),
        },
        HubRequest::AgentApprovalAnswerV1 {
            box_id: id(),
            workspace_id: id(),
            session_id: id(),
            expected_terminal_epoch: id(),
            attention_id: id(),
            choice: id(),
            shown: None,
        },
        HubRequest::AgentQuestionAnswerV1 {
            box_id: id(),
            workspace_id: id(),
            session_id: id(),
            expected_terminal_epoch: id(),
            attention_id: id(),
            question: id(),
            option: id(),
        },
        HubRequest::SetAgentSettingV1 {
            agent_id: id(),
            setting: AgentSetting::NotificationsMuted { muted: true },
        },
        HubRequest::AgentContextV1 {
            box_id: id(),
            agent_id: id(),
            request: dure_hub_protocol::agent_context::ContextRequest::Handover { action_id: id() },
        },
        HubRequest::RemoveAgentV1 {
            agent_id: id(),
            action_id: id(),
        },
        HubRequest::RedeemOfferV1 {
            redemption_id: id().into(),
            device_label: id(),
            known_as: None,
            public_key: None,
        },
        // No picture: the hub answers it without reading a frame.
        HubRequest::AgentPromptV2 {
            box_id: id(),
            workspace_id: id(),
            session_id: id(),
            text: id(),
            expected_terminal_epoch: id(),
            expected_conversation_id: None,
            images: Vec::new(),
        },
        HubRequest::Unsupported,
        HubRequest::ConversationAttachmentV1 {
            box_id: id(),
            workspace_id: id(),
            session_id: id(),
            expected_conversation_id: id(),
            record: 0,
            index: 0,
        },
        HubRequest::NoticeV1 { notice: id() },
        HubRequest::SshKeyAnswerV1 {
            answer: dure_hub_protocol::ssh_key_ask::SshKeyAnswer {
                host_id: id(),
                name: id(),
                fingerprint: id(),
                since: id(),
                accept: true,
            },
        },
        HubRequest::FolderAnswerV1 {
            answer: dure_hub_protocol::folder_question::FolderAnswer {
                operation_id: id(),
                folder: id(),
                provider_id: id(),
                account: None,
                server: None,
                trust: true,
            },
        },
        // An empty picture: the hub refuses it without reading a frame.
        HubRequest::StageSessionFileV2 {
            box_id: id(),
            workspace_id: id(),
            session_id: id(),
            expected_terminal_epoch: id(),
            image: dure_hub_protocol::prompt_image::PromptImageHeader {
                media_type: "image/png".to_string(),
                bytes: 0,
            },
        },
        HubRequest::MarkAgentReadV1 {
            agent_id: id(),
            terminal_epoch: id(),
            read_through: 1,
        },
        HubRequest::SettleFaultV1 {
            attempt_id: id(),
            go_on: true,
        },
        // It writes to the phone's own record: nobody without a phone's
        // pairing may reach it.
        HubRequest::HeldHostsV1 {
            hosts: vec![dure_hub_protocol::held_hosts::HeldHost {
                box_id: id(),
                device_id: "device_qa".to_string(),
            }],
            not_held: vec![id()],
        },
        HubRequest::ServerKeyV1 {
            public_key: Some(
                "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIJdD7y3aLq454yWBdwLWbieU1ebz9/cu7/QEXn9OIeZJ"
                    .parse()
                    .unwrap(),
            ),
        },
        // What the agents said to the person is their own phones' alone.
        HubRequest::PersonalQueryV1 { box_id: id() },
        HubRequest::PersonalCommandV1 { box_id: id() },
        HubRequest::PersonalWatchV1 { box_id: id() },
        HubRequest::SecretV1,
        HubRequest::AgentSpawnOfferV1,
        HubRequest::AgentSpawnStartV1,
        HubRequest::AgentSpawnStatusV1,
        HubRequest::AgentSpawnQueueListV1,
        HubRequest::AgentSpawnQueueGetV1,
        HubRequest::AgentSpawnQueueStartNowV1,
        HubRequest::AgentSpawnQueueReorderV1,
        HubRequest::AgentSpawnQueueRemoveV1,
        HubRequest::AgentSpawnQueueUndoV1,
        HubRequest::DismissUnfinishedV1 {
            agent_id: id(),
            episode: id(),
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use dure_hub_protocol::hello::{encode_hello_for, read_hello};

    /// Where `request` stands among the kinds [`existing_kinds`] covers, and
    /// `None` for a team kind.
    ///
    /// No arm is a wildcard: a kind added to the protocol does not compile here
    /// until it is placed, and the test below then fails until it has a request.
    fn place(request: &HubRequest) -> Option<usize> {
        Some(match request {
            HubRequest::UpdatePushSubscriptionV1 { .. } => 0,
            HubRequest::UpdatePushSubscriptionV2 { .. } => 1,
            HubRequest::StageSessionFileV1 { .. } => 2,
            HubRequest::Catalog => 3,
            HubRequest::Attach { .. } => 4,
            HubRequest::GitStatus { .. } => 5,
            HubRequest::FileDiff { .. } => 6,
            HubRequest::CreatePullRequest { .. } => 7,
            HubRequest::CommitDetail { .. } => 8,
            HubRequest::SetReviewers { .. } => 9,
            HubRequest::SourceControlWrite { .. } => 10,
            HubRequest::LaunchOffer => 11,
            HubRequest::BrowseFolder { .. } => 12,
            HubRequest::CreateFolder { .. } => 13,
            HubRequest::StartAgent { .. } => 14,
            HubRequest::StartAgentInFolder { .. } => 15,
            HubRequest::SessionAccountsV1 { .. } => 16,
            HubRequest::SwitchSessionAccountV1 { .. } => 17,
            HubRequest::ConversationTranscriptV1 { .. } => 18,
            HubRequest::ConversationImageV1 { .. } => 19,
            HubRequest::AgentPromptV1 { .. } => 20,
            HubRequest::AgentBackgroundWorkV1 { .. } => 21,
            HubRequest::ConversationWatchV1 { .. } => 22,
            HubRequest::AgentChatTimelineV1 { .. } => 23,
            HubRequest::AgentChatSendV1 { .. } => 24,
            HubRequest::AgentChatInterruptV1 { .. } => 25,
            HubRequest::AgentChatAnswerV1 { .. } => 26,
            HubRequest::AgentChatWatchV1 { .. } => 27,
            HubRequest::AgentApprovalAnswerV1 { .. } => 28,
            HubRequest::SetAgentSettingV1 { .. } => 29,
            HubRequest::RedeemOfferV1 { .. } => 30,
            HubRequest::AgentPromptV2 { .. } => 31,
            HubRequest::Unsupported => 32,
            HubRequest::ConversationAttachmentV1 { .. } => 33,
            HubRequest::NoticeV1 { .. } => 34,
            HubRequest::SshKeyAnswerV1 { .. } => 35,
            HubRequest::StageSessionFileV2 { .. } => 36,
            HubRequest::MarkAgentReadV1 { .. } => 37,
            HubRequest::HeldHostsV1 { .. } => 38,
            HubRequest::PersonalQueryV1 { .. } => 39,
            HubRequest::PersonalCommandV1 { .. } => 40,
            HubRequest::PersonalWatchV1 { .. } => 41,
            HubRequest::AgentSpawnOfferV1 => 42,
            HubRequest::AgentSpawnStartV1 => 43,
            HubRequest::AgentSpawnStatusV1 => 44,
            HubRequest::RemoveAgentV1 { .. } => 45,
            HubRequest::AgentQuestionAnswerV1 { .. } => 46,
            HubRequest::FolderAnswerV1 { .. } => 47,
            HubRequest::SecretV1 => 48,
            HubRequest::ResumeSessionV1 { .. } => 49,
            HubRequest::SettleFaultV1 { .. } => 50,
            HubRequest::AgentContextV1 { .. } => 51,
            HubRequest::AgentChatAlertAnswerV1 { .. } => 52,
            HubRequest::AgentChatContextV1 { .. } => 53,
            HubRequest::AgentSpawnQueueListV1 => 54,
            HubRequest::AgentSpawnQueueGetV1 => 55,
            HubRequest::AgentSpawnQueueStartNowV1 => 56,
            HubRequest::AgentSpawnQueueReorderV1 => 57,
            HubRequest::AgentSpawnQueueRemoveV1 => 58,
            HubRequest::AgentSpawnQueueUndoV1 => 59,
            HubRequest::AgentChatAlertSendV1 { .. } => 60,
            HubRequest::AgentAlertPromptV1 { .. } => 61,
            HubRequest::DismissUnfinishedV1 { .. } => 62,
            HubRequest::ProviderMovesV1 { .. } => 63,
            HubRequest::MoveToProviderV1 { .. } => 64,
            HubRequest::CancelProviderMoveV1 { .. } => 65,
            HubRequest::ServerKeyV1 { .. } => 66,
            HubRequest::TeamQueryV1 { .. }
            | HubRequest::TeamCommandV1 { .. }
            | HubRequest::TeamWatchV1 { .. }
            | HubRequest::TeamJoinV1 { .. } => return None,
        })
    }

    #[test]
    fn every_existing_kind_has_one_request_that_crosses_the_wire() {
        let mut places: Vec<_> = existing_kinds()
            .iter()
            .map(|request| place(request).expect("not a team kind"))
            .collect();
        places.sort_unstable();
        assert_eq!(places, (0..EXISTING_KINDS).collect::<Vec<_>>());

        for request in existing_kinds() {
            let framed = encode_hello_for("dk1.qa", request.clone()).expect("fits a hello");
            assert_eq!(read_hello(&mut framed.as_slice()).unwrap().request, request);
        }
    }
}
