//! What an authenticated phone asked for, and who answers it.
//!
//! `server.rs` owns the connection up to the acknowledgement:
//! TLS, the device token, the deadline. From there each request kind is
//! handed to the module of its family through one exhaustive `match`, so a
//! kind this build adds is a compile error here until it has an answer. It
//! never falls through to the session list.
//!
//! Most kinds are answered with exactly one frame ([`write_frame`]). A few
//! keep the connection instead: a staged file or a prompt's pictures are read
//! after the greeting, a watch writes until what it watches ends, and an
//! attach becomes the terminal stream.

use super::devices::DeviceRegistry;
use super::folder_questions::AnsweringPhone;
use super::git_status::{GitStatusIntent, GitStatusRequest};
use super::listener::{AuthenticatedHello, TlsConnection};
use super::may_answer;
use super::server::ServedHub;
use super::start_agent::{LaunchOfferState, StartAgentRequest};
use super::trouble::{HubTrouble, report};
use super::{
    agent_chat, agent_follow_pr, agent_mute, agent_read, agent_remove, agent_setting,
    agent_unfinished, attach, catalog, conversation, conversation_watch, fault_choice, file_diff,
    folder_browser, git_status, personal, prompt_images, provider_move, push, session_account,
    session_file, start_agent,
};
use dure_hub_protocol::frame::{self, FrameError};
use dure_hub_protocol::held_hosts::{self, HubHeldHostsResult};
use dure_hub_protocol::hello::{GitStatusWant, HubRequest};
use dure_hub_protocol::launch_offer::HubLaunchOffer;
use dure_hub_protocol::personal::{
    self as personal_wire, HubPersonal, HubPersonalAnswer, PersonalFailure,
};
use dure_hub_protocol::server_key::{self, HubServerKeyResult};
use dure_hub_protocol::session_file::SessionFileResult;
use dure_hub_protocol::start_agent::HubStartAgentResult;
use std::io::Write;

pub(super) fn whole_catalog(mut list: catalog::HubCatalog) -> Result<Vec<u8>, FrameError> {
    match catalog::encode(&list) {
        // Omission leaves grants intact until the list fits again.
        Err(FrameError::OutOfRange { .. })
            if list.direct_hosts.is_some() || list.needs_server_key =>
        {
            list.direct_hosts = None;
            list.needs_server_key = false;
            catalog::encode(&list)
        }
        result => result,
    }
}

/// Answer one request on a connection that has been acknowledged.
pub(super) fn serve(
    mut tls: TlsConnection,
    registry: &DeviceRegistry,
    hello: AuthenticatedHello<'_>,
    hub: &ServedHub<'_>,
) {
    let AuthenticatedHello {
        device,
        request,
        sends_server_key,
        shows_turn_failures,
        reads_no_capabilities,
        list_changes,
        mark,
        takes,
        agent_load_v1,
    } = hello;
    let contexts = hub.agent_contexts.filter(|_| agent_load_v1);
    let may_answer = device.answers_allowed_at_ms.is_some();
    if !may_answer && let Some((framed, name)) = may_answer::refusal(&request) {
        write_frame(&mut tls, framed, name);
        return;
    }
    match request {
        // 이 빌드가 모르는 질문. 답할 말은 하나뿐이고, 그 하나를 **말하는** 것이
        // 요점이다: 아래로 흘려보내면 폰은 자기가 물은 것과 다른 문서(목록)를
        // 받아서 "형식 오류" 로 읽고, 그건 사람에게 다시 페어링하라는 뜻이 된다.
        // ack 는 이미 나갔으므로(`server.rs`) 폰이 보는 것은 조용한 종료이고, 그것이
        // 이 경우의 정직한 모양이다 — 이 노트북을 갱신하면 된다.
        //
        // A redemption never gets here. The server answers it before it looks
        // for a device (`pairing_codes.rs`).
        //
        // The team kinds are never this caller's: a paired phone's token does
        // not act in a team organization. They are answered to a member's
        // device or an invite, which come on a link of their own (`team_gate`).
        HubRequest::Unsupported
        | HubRequest::TeamQueryV1 { .. }
        | HubRequest::TeamCommandV1 { .. }
        | HubRequest::TeamWatchV1 { .. }
        | HubRequest::TeamJoinV1 { .. }
        | HubRequest::RedeemOfferV1 { .. } => {}

        // A notice's text, by the id its alert named, for a phone it was
        // sent to. A hub that keeps none answers it as one that predates the
        // question.
        HubRequest::NoticeV1 { notice } => {
            if let Some(notices) = hub.notices {
                write_frame(
                    &mut tls,
                    dure_hub_protocol::notice::encode(&notices.answer(
                        &notice,
                        &device.device_id,
                        std::time::Instant::now(),
                    )),
                    "notice",
                );
            }
        }

        HubRequest::SecretV1 => {
            if let Some(connection) = hub.connection {
                crate::secret::serve(&mut tls, registry, device, connection, hub.secrets);
            }
        }

        HubRequest::Catalog => {
            let asked_at = std::time::Instant::now();
            let mut catalog = hub.source.catalog();
            if let Some(key_asks) = hub.key_asks {
                key_asks.serve(&mut catalog);
            }
            if let Some(questions) = hub.folder_questions {
                questions.serve(&mut catalog);
            }
            agent_unfinished::present(&mut catalog, hub.agent_unfinished, |box_id| {
                hub.box_route(box_id) == conversation::BoxRoute::Local
            });
            super::session_resume::offer(&mut catalog, hub.resumes, |box_id| {
                hub.box_route(box_id) == conversation::BoxRoute::Local
            });
            agent_read::offer(&mut catalog, hub.agent_reads.is_some(), |box_id| {
                hub.box_route(box_id) == conversation::BoxRoute::Local
            });
            if let Some(mutes) = hub.agent_mutes {
                agent_mute::present(&mut catalog, mutes, |box_id| {
                    hub.box_route(box_id) == conversation::BoxRoute::Local
                });
            }
            agent_follow_pr::present(&mut catalog, hub.agent_follow_prs, |box_id| {
                hub.box_route(box_id) == conversation::BoxRoute::Local
            });
            agent_remove::present(&mut catalog, hub.agent_removals, |box_id| {
                hub.box_route(box_id) == conversation::BoxRoute::Local
            });
            fault_choice::present(&mut catalog, hub.fault_choices, |box_id| {
                hub.box_route(box_id) == conversation::BoxRoute::Local
            });
            // The control plane always installs the screen link alongside the
            // personal backend, even with no linked servers. Only the backend
            // is needed to offer personal messages.
            catalog.personal = hub.personal.map(|backend| HubPersonal {
                search_v1: backend.supports_search(),
                secret_v1: hub.secrets.is_some(),
                secret_until_v1: hub.secrets.is_some(),
                ..HubPersonal::SERVED
            });
            catalog.agent_spawn =
                hub.agent_spawn
                    .filter(|backend| backend.offered())
                    .map(|backend| {
                        dure_hub_protocol::agent_spawn::AgentSpawnCapability::served_with_queue(
                            backend.queue_offered(),
                        )
                    });
            // Both screen-published and watched rows pass this last boundary.
            for shown in catalog
                .sessions
                .iter_mut()
                .filter_map(|row| row.presentation.as_mut())
                .chain(
                    catalog
                        .chat_sessions
                        .iter_mut()
                        .filter_map(|row| row.presentation.as_mut()),
                )
            {
                if !shows_turn_failures || shown.display_state.as_deref() != Some("error") {
                    shown.turn_failure = None;
                }
            }
            if reads_no_capabilities {
                for row in &mut catalog.sessions {
                    row.capabilities.clear();
                }
            }
            // Date only this reply, after all reads, outside the source and kept layout.
            catalog.now_unix_ms = Some(super::devices::now_ms());
            let include_servers = hub.server_keys && sends_server_key;
            catalog.needs_server_key = include_servers && device.servers.needs_server_key;
            catalog.direct_hosts = if include_servers {
                registry.direct_hosts(device)
            } else {
                None
            };
            // Only hash what this particular phone would have received.
            let changes = hub
                .connection
                .filter(|_| list_changes)
                .and_then(|connection| {
                    connection.catalogs().encode(
                        &device.device_id,
                        mark.as_ref(),
                        &catalog,
                        &hub.permission,
                    )
                });
            let framed = changes.map_or_else(|| whole_catalog(catalog), Ok);
            if try_write_frame(&mut tls, framed, "session_list")
                && let Some(wakes) = hub.alert_wakes
            {
                wakes.phone_read_catalog(&device.device_id, asked_at);
            }
        }

        // A server key that waits on the person. A hub where no desktop app
        // publishes asks answers it as one that predates the question.
        HubRequest::SshKeyAnswerV1 { answer } => {
            if let Some(key_asks) = hub.key_asks {
                write_frame(
                    &mut tls,
                    dure_hub_protocol::ssh_key_ask::encode(
                        &key_asks.answer(&answer, &hub.permission),
                    ),
                    "key_answer",
                );
            }
        }

        // Whether a provider may trust the folder a start waits on. As for a
        // server key; the app is told which of its phones answered.
        HubRequest::FolderAnswerV1 { answer } => {
            if let Some(questions) = hub.folder_questions {
                let phone = AnsweringPhone {
                    device_id: device.device_id.clone(),
                    label: device.label.clone(),
                };
                write_frame(
                    &mut tls,
                    dure_hub_protocol::folder_question::encode(&questions.answer(
                        &answer,
                        &phone,
                        &hub.permission,
                    )),
                    "folder_answer",
                );
            }
        }
        HubRequest::Attach {
            writable,
            box_id,
            attach_outcome,
        } => attach::serve(
            tls,
            hub,
            &device.device_id,
            writable,
            &box_id,
            attach_outcome,
        ),

        // Push
        HubRequest::UpdatePushSubscriptionV1 { subscription } => write_frame(
            &mut tls,
            frame::encode(
                &push::answer_subscription(registry, hub.push, device, subscription),
                dure_hub_protocol::push::MAX_RESULT_BYTES,
            ),
            "push_subscription_result",
        ),
        // The catalog advertises it (`push_registration`, #660 S3).
        HubRequest::UpdatePushSubscriptionV2 { registration } => write_frame(
            &mut tls,
            dure_hub_protocol::push::encode_registration_result(&push::answer_registration(
                registry,
                hub.push,
                device,
                registration,
            )),
            "push_registration_result",
        ),

        HubRequest::ServerKeyV1 { public_key } => {
            let saved = hub.server_keys
                && public_key.is_some_and(|key| {
                    registry
                        .save_server_key(&device.token, key)
                        .unwrap_or(false)
                });
            write_frame(
                &mut tls,
                server_key::encode(&HubServerKeyResult::of(saved)),
                "server_key_answer",
            );
        }

        // The catalog offers it (`held_hosts`, #2247).
        HubRequest::HeldHostsV1 { hosts, .. } => {
            let saved = registry.hold_hosts(&device.token, hosts).is_ok();
            write_frame(
                &mut tls,
                held_hosts::encode(&HubHeldHostsResult::of(saved)),
                "held_hosts_answer",
            );
        }

        // Files
        // The file follows the greeting: read before the answer.
        HubRequest::StageSessionFileV1 { session_id } => {
            let result = session_file::receive_file(&mut tls, hub, &device.device_id, &session_id);
            write_staged(&mut tls, &result);
        }
        // The picture follows the greeting: read before the answer.
        HubRequest::StageSessionFileV2 {
            box_id,
            workspace_id,
            session_id,
            expected_terminal_epoch,
            image,
        } => {
            let result = session_file::receive_picture(
                &mut tls,
                hub,
                &box_id,
                &device.device_id,
                &session_file::PasteTarget {
                    workspace_id,
                    session_id,
                    expected_terminal_epoch,
                },
                &image,
            );
            write_staged(&mut tls, &result);
        }

        // Folders and launches
        HubRequest::BrowseFolder { path } => write_frame(
            &mut tls,
            dure_hub_protocol::folder_browser::encode(&folder_browser::browse(
                hub.home,
                path.as_deref(),
            )),
            "folder_list",
        ),
        HubRequest::CreateFolder { parent, name } => write_frame(
            &mut tls,
            dure_hub_protocol::folder_browser::encode(&folder_browser::create(
                hub.home,
                &parent,
                &name,
                &hub.permission,
            )),
            "folder_creation_result",
        ),
        // 화면이 내려보낸 그대로. 여기서 폴더를 세지 않는 이유는 `launch_offer.rs`
        // 머리말에 있다 — 스페이스·프로젝트·설치된 제공자는 전부 앱의 개념이고,
        // 같은 표를 Rust 에 한 벌 더 만들면 두 벌이 갈리는 날 폰은 없는 폴더를
        // 고를 수 있게 된다. 화면이 없는 빌드(시험용 허브)는 빈 목록이 아니라
        // "아직 안 보냄" 이다 — 그 둘은 사람이 할 일이 다르다.
        HubRequest::AgentSpawnOfferV1
        | HubRequest::AgentSpawnStartV1
        | HubRequest::AgentSpawnStatusV1
        | HubRequest::AgentSpawnQueueListV1
        | HubRequest::AgentSpawnQueueGetV1
        | HubRequest::AgentSpawnQueueStartNowV1
        | HubRequest::AgentSpawnQueueReorderV1
        | HubRequest::AgentSpawnQueueRemoveV1
        | HubRequest::AgentSpawnQueueUndoV1 => {
            use dure_hub_protocol::agent_spawn::{self as wire, Ask};
            let ask = match request {
                HubRequest::AgentSpawnStartV1 => Ask::Start,
                HubRequest::AgentSpawnStatusV1 => Ask::Status,
                HubRequest::AgentSpawnQueueListV1 => Ask::QueueList,
                HubRequest::AgentSpawnQueueGetV1 => Ask::QueueGet,
                HubRequest::AgentSpawnQueueStartNowV1 => Ask::QueueStartNow,
                HubRequest::AgentSpawnQueueReorderV1 => Ask::QueueReorder,
                HubRequest::AgentSpawnQueueRemoveV1 => Ask::QueueRemove,
                HubRequest::AgentSpawnQueueUndoV1 => Ask::QueueUndo,
                _ => Ask::Offer,
            };
            let body = wire::read_request(&mut tls, ask);
            let answer = crate::agent_spawn::answer(
                hub.agent_spawn,
                ask,
                body,
                hub.home,
                &hub.permission,
                (ask == Ask::Offer).then(|| hub.source.catalog()),
            );
            write_frame(&mut tls, wire::encode_answer(&answer), "agent_start_result");
        }
        HubRequest::LaunchOffer => write_frame(
            &mut tls,
            dure_hub_protocol::launch_offer::encode(
                &hub.launch
                    .map_or_else(HubLaunchOffer::unpublished, LaunchOfferState::get),
            ),
            "location_list",
        ),
        HubRequest::StartAgent {
            target_id,
            kind_id,
            action_id,
            use_worktree,
            branch,
        } => launch(
            &mut tls,
            hub,
            StartAgentRequest {
                target_id,
                kind_id,
                action_id,
                use_worktree,
                branch,
                folder_path: None,
            },
        ),
        HubRequest::StartAgentInFolder {
            target_id,
            folder_path,
            kind_id,
            action_id,
            use_worktree,
            branch,
        } => match folder_browser::resolve(hub.home, &folder_path) {
            Ok(folder_path) => launch(
                &mut tls,
                hub,
                StartAgentRequest {
                    target_id,
                    kind_id,
                    action_id,
                    use_worktree,
                    branch,
                    folder_path: Some(folder_path),
                },
            ),
            Err(detail) => write_launch(
                &mut tls,
                &HubStartAgentResult::refused_with_code(detail, "folder_unavailable"),
            ),
        },

        // Accounts and settings
        HubRequest::SessionAccountsV1 { session_id } => write_frame(
            &mut tls,
            dure_hub_protocol::session_account::encode(&session_account::answer_read(
                hub.accounts,
                session_id,
                &hub.permission,
            )),
            "account_answer",
        ),
        HubRequest::ResumeSessionV1 { target } => {
            let answer = match hub.resumes {
                Some(side)
                    if hub.box_route(&target.box_id) == conversation::BoxRoute::Local
                        && !target.action_id.trim().is_empty()
                        && hub.permission.holds() =>
                {
                    side.resume(target, &device.device_id, &hub.permission)
                }
                _ => dure_hub_protocol::session_resume::ResumeOutcome::Refused,
            };
            write_frame(
                &mut tls,
                dure_hub_protocol::session_resume::encode(answer),
                "resume_answer",
            );
        }
        HubRequest::SwitchSessionAccountV1 {
            session_id,
            action_id,
            account_id,
            confirm_restart,
            confirm_outside_project,
        } => write_frame(
            &mut tls,
            dure_hub_protocol::session_account::encode(&session_account::answer_switch(
                hub.accounts,
                session_id,
                action_id,
                account_id,
                confirm_restart,
                confirm_outside_project,
                &hub.permission,
            )),
            "account_answer",
        ),
        HubRequest::ProviderMovesV1 { session_id } => {
            write_provider_move(&mut tls, hub, session_id, None);
        }
        HubRequest::MoveToProviderV1 {
            session_id,
            action_id,
            agent_id,
            from_provider,
            to_provider,
            account_id,
        } => write_provider_move(
            &mut tls,
            hub,
            session_id,
            Some(provider_move::ProviderMovePress {
                action_id,
                agent_id,
                wish: provider_move::ProviderMoveWish::Move {
                    from_provider,
                    to_provider,
                    account_id,
                },
            }),
        ),
        HubRequest::CancelProviderMoveV1 {
            session_id,
            action_id,
            agent_id,
            change_id,
        } => write_provider_move(
            &mut tls,
            hub,
            session_id,
            Some(provider_move::ProviderMovePress {
                action_id,
                agent_id,
                wish: provider_move::ProviderMoveWish::Cancel { change_id },
            }),
        ),
        HubRequest::MarkAgentReadV1 {
            agent_id,
            terminal_epoch,
            read_through,
        } => {
            write_frame(
                &mut tls,
                dure_hub_protocol::agent_read::encode(&agent_read::answer_for(
                    hub.agent_reads,
                    &device.device_id,
                    &agent_id,
                    &terminal_epoch,
                    read_through,
                    &hub.permission,
                )),
                "read_mark_answer",
            );
        }
        HubRequest::AgentContextV1 {
            box_id,
            agent_id,
            request,
        } => {
            use dure_hub_protocol::agent_context::{ContextOutcome, ContextResult, encode};
            if let Some(contexts) = contexts {
                let result = if hub.box_route(&box_id) == conversation::BoxRoute::Local
                    && hub.permission.holds()
                {
                    contexts.act(
                        &hub.source.catalog(),
                        &device.device_id,
                        &agent_id,
                        request,
                        &hub.permission,
                    )
                } else {
                    ContextOutcome::Refused
                };
                write_frame(
                    &mut tls,
                    encode(&ContextResult::new(result)),
                    "agent_context",
                );
            }
        }
        HubRequest::SetAgentSettingV1 { agent_id, setting } => write_frame(
            &mut tls,
            dure_hub_protocol::agent_setting::encode(&agent_setting::answer(
                hub.agent_mutes,
                hub.agent_follow_prs,
                hub.agent_settings,
                agent_id,
                setting,
                &hub.permission,
            )),
            "setting_answer",
        ),
        HubRequest::SettleFaultV1 { attempt_id, go_on } => write_frame(
            &mut tls,
            dure_hub_protocol::fault_choice::encode(&fault_choice::answer(
                hub.fault_choices,
                &attempt_id,
                go_on,
                &hub.permission,
            )),
            "fault_choice_answer",
        ),
        HubRequest::DismissUnfinishedV1 { agent_id, episode } => write_frame(
            &mut tls,
            dure_hub_protocol::agent_unfinished::encode(&agent_unfinished::answer(
                hub.agent_unfinished,
                &agent_id,
                &episode,
                &hub.permission,
            )),
            "unfinished_dismiss_answer",
        ),
        HubRequest::RemoveAgentV1 {
            agent_id,
            action_id,
        } => write_frame(
            &mut tls,
            dure_hub_protocol::agent_remove::encode(&agent_remove::answer(
                hub.agent_removals,
                hub.agent_remove_sink,
                agent_remove::AgentRemoval {
                    agent_id: &agent_id,
                    action_id: &action_id,
                    device_id: &device.device_id,
                    device_label: &device.label,
                },
                &hub.permission,
            )),
            "agent_removal_answer",
        ),

        // A terminal agent's conversation. The desktop reads only its own
        // sessions; which box the request names decides that before any
        // session is looked up. The Hmux Host admits a prompt or an answer
        // (`conversation.rs`); one that never arrives would read as "refused"
        // and invite a second press.
        HubRequest::ConversationTranscriptV1 {
            box_id,
            workspace_id,
            session_id,
            limit,
            after,
            person_views,
        } => {
            let route = hub.box_route(&box_id);
            let is_local = route == conversation::BoxRoute::Local;
            let result = conversation::answer_transcript(
                hub.conversations,
                route,
                conversation::TranscriptRequest {
                    workspace_id,
                    session_id: session_id.clone(),
                    limit,
                    after,
                },
            );
            if is_local
                && person_views != Some(false)
                && matches!(
                    result.outcome,
                    dure_hub_protocol::conversation::TranscriptOutcome::Transcript
                        | dure_hub_protocol::conversation::TranscriptOutcome::Appended
                        | dure_hub_protocol::conversation::TranscriptOutcome::Unchanged
                )
                && let Some(notices) = hub.notices
            {
                notices
                    .activity()
                    .record_read(&device.device_id, &session_id);
            }
            write_frame(
                &mut tls,
                dure_hub_protocol::conversation::encode_transcript(&result),
                "conversation",
            );
        }
        HubRequest::ConversationImageV1 {
            box_id,
            workspace_id,
            session_id,
            expected_conversation_id,
            record,
            index,
        } => write_frame(
            &mut tls,
            dure_hub_protocol::conversation::encode_image(&conversation::answer_image(
                hub.conversations,
                hub.box_route(&box_id),
                conversation::ImageRequest {
                    workspace_id,
                    session_id,
                    expected_conversation_id,
                    record,
                    index,
                },
            )),
            "image",
        ),
        HubRequest::ConversationAttachmentV1 {
            box_id,
            workspace_id,
            session_id,
            expected_conversation_id,
            record,
            index,
        } => write_frame(
            &mut tls,
            dure_hub_protocol::conversation::encode_image(&conversation::answer_attachment(
                hub.conversations,
                hub.box_route(&box_id),
                conversation::ImageRequest {
                    workspace_id,
                    session_id,
                    expected_conversation_id,
                    record,
                    index,
                },
            )),
            "attached_picture",
        ),
        HubRequest::AgentBackgroundWorkV1 {
            box_id,
            workspace_id,
            session_id,
        } => write_frame(
            &mut tls,
            dure_hub_protocol::background_work::encode_background_work(
                &conversation::answer_background_work(
                    hub.conversations,
                    hub.box_route(&box_id),
                    conversation::SessionRequest {
                        workspace_id,
                        session_id,
                    },
                ),
            ),
            "background_work",
        ),
        HubRequest::AgentPromptV1 {
            box_id,
            workspace_id,
            session_id,
            text,
            expected_terminal_epoch,
            expected_conversation_id,
        } => write_prompt(
            &mut tls,
            hub,
            &box_id,
            conversation::PromptRequest {
                workspace_id,
                session_id,
                text,
                expected_terminal_epoch,
                expected_conversation_id,
                keep_during_handover: contexts.is_some(),
                attachments: Vec::new(),
            },
            conversation::PromptSource::Composer,
        ),
        HubRequest::AgentAlertPromptV1 {
            box_id,
            workspace_id,
            session_id,
            text,
            expected_terminal_epoch,
            notice,
        } => {
            use dure_hub_protocol::conversation::{
                ConversationRefusal, HubAgentPromptResult, encode_prompt,
            };
            let stop = match crate::notice::claim_terminal(
                registry,
                &notice,
                &device.device_id,
                crate::devices::now_ms(),
            ) {
                Ok(true) => None,
                Ok(false) => Some(HubAgentPromptResult::unknown(
                    "Delivery could not be confirmed. Read the conversation before trying again",
                )),
                Err(()) => Some(HubAgentPromptResult::refused(
                    ConversationRefusal::Unavailable,
                    "Cannot record the reply",
                )),
            };
            if let Some(result) = stop {
                write_frame(&mut tls, encode_prompt(&result), "prompt_result");
                return;
            }
            write_prompt(
                &mut tls,
                hub,
                &box_id,
                conversation::PromptRequest {
                    workspace_id,
                    session_id,
                    text: text.0,
                    expected_terminal_epoch,
                    expected_conversation_id: None,
                    keep_during_handover: false,
                    attachments: Vec::new(),
                },
                conversation::PromptSource::Alert,
            );
        }
        // The pictures follow the greeting: read before the answer.
        HubRequest::AgentPromptV2 {
            box_id,
            workspace_id,
            session_id,
            text,
            expected_terminal_epoch,
            expected_conversation_id,
            images,
        } => {
            let route = hub.box_route(&box_id);
            let is_local = route == conversation::BoxRoute::Local;
            let result = prompt_images::answer(
                hub.conversations,
                route,
                hub.attachments,
                hub.prompt_image_budget,
                &device.device_id,
                conversation::PromptRequest {
                    workspace_id,
                    session_id: session_id.clone(),
                    text,
                    expected_terminal_epoch,
                    expected_conversation_id,
                    keep_during_handover: false,
                    attachments: Vec::new(),
                },
                &images,
                &mut tls,
                &hub.permission,
            );
            if is_local
                && matches!(
                    result.state,
                    dure_hub_protocol::conversation::AgentPromptState::WrittenToPty
                        | dure_hub_protocol::conversation::AgentPromptState::Unknown
                )
                && let Some(notices) = hub.notices
            {
                notices.activity().record_prompt(&session_id);
            }
            write_frame(
                &mut tls,
                dure_hub_protocol::conversation::encode_prompt(&result),
                "prompt_result",
            );
        }
        HubRequest::AgentApprovalAnswerV1 {
            box_id,
            workspace_id,
            session_id,
            expected_terminal_epoch,
            attention_id,
            choice,
            shown,
        } => {
            let route = hub.box_route(&box_id);
            let mut answer_guard = (route == conversation::BoxRoute::Local
                && !device.device_id.is_empty())
            .then(|| {
                hub.alert_wakes.map(|wakes| {
                    TerminalAnswerGuard::begin(
                        wakes,
                        &device.device_id,
                        &session_id,
                        &attention_id,
                        true,
                    )
                })
            })
            .flatten();
            let result = conversation::answer_approval(
                hub.conversations,
                route,
                conversation::ApprovalAnswerRequest {
                    workspace_id,
                    session_id: session_id.clone(),
                    expected_terminal_epoch,
                    attention_id: attention_id.clone(),
                    choice,
                    shown,
                },
                &hub.permission,
            );
            if let Some(guard) = answer_guard.take() {
                guard.finish(
                    result.state == dure_hub_protocol::conversation::AgentPromptState::WrittenToPty,
                );
            }
            let answered = conversation::PhoneAnswered {
                device_id: &device.device_id,
                session_id: &session_id,
                attention_id: &attention_id,
                kind: conversation::AnsweredKind::Approval,
                state: result.state,
            };
            write_answer(&mut tls, hub, answered, &result);
        }
        HubRequest::AgentQuestionAnswerV1 {
            box_id,
            workspace_id,
            session_id,
            expected_terminal_epoch,
            attention_id,
            question,
            option,
        } => {
            let route = hub.box_route(&box_id);
            let mut answer_guard = (route == conversation::BoxRoute::Local
                && !device.device_id.is_empty())
            .then(|| {
                hub.alert_wakes.map(|wakes| {
                    TerminalAnswerGuard::begin(
                        wakes,
                        &device.device_id,
                        &session_id,
                        &attention_id,
                        false,
                    )
                })
            })
            .flatten();
            let result = conversation::answer_question(
                hub.conversations,
                route,
                conversation::QuestionAnswerRequest {
                    workspace_id,
                    session_id: session_id.clone(),
                    expected_terminal_epoch,
                    attention_id: attention_id.clone(),
                    question,
                    option,
                },
                &hub.permission,
            );
            if let Some(guard) = answer_guard.take() {
                guard.finish(
                    result.state == dure_hub_protocol::conversation::AgentPromptState::WrittenToPty,
                );
            }
            let answered = conversation::PhoneAnswered {
                device_id: &device.device_id,
                session_id: &session_id,
                attention_id: &attention_id,
                kind: conversation::AnsweredKind::Question,
                state: result.state,
            };
            write_answer(&mut tls, hub, answered, &result);
        }
        // A watch keeps the connection while the phone shows the chat, and
        // ends when what it watches does or a write finds the phone gone.
        HubRequest::ConversationWatchV1 {
            box_id,
            workspace_id,
            session_id,
        } => conversation_watch::serve_watch(
            &mut tls,
            hub.connection,
            hub.conversations,
            hub.box_route(&box_id),
            conversation::SessionRequest {
                workspace_id,
                session_id,
            },
            dure_hub_conversation::FOLLOW_PACE,
            contexts,
        ),

        // A chat-owned agent's conversation lives on this desktop's backend
        // (`agent_chat.rs`), which owns these kinds. An answer that never
        // arrives would read as "refused" and invite a second send, so every
        // outcome is written.
        request @ (HubRequest::AgentChatTimelineV1 { .. }
        | HubRequest::AgentChatContextV1 { .. }
        | HubRequest::AgentChatSendV1 { .. }
        | HubRequest::AgentChatAlertSendV1 { .. }
        | HubRequest::AgentChatInterruptV1 { .. }
        | HubRequest::AgentChatAnswerV1 { .. }
        | HubRequest::AgentChatAlertAnswerV1 { .. }) => {
            let route = |box_id: &str| hub.box_route(box_id);
            if let Some(framed) = agent_chat::answer_request_for_device(
                hub.agent_chats,
                route,
                &request,
                &hub.permission,
                takes,
                &device.device_id,
                hub.notices.map(|notices| notices.as_ref()),
                hub.alert_wakes,
            ) {
                write_frame(&mut tls, framed, "chat_answer");
            }
        }
        HubRequest::AgentChatWatchV1 { box_id, agent_id } => agent_chat::serve_watch(
            &mut tls,
            hub.connection,
            hub.agent_chats,
            hub.box_route(&box_id),
            &agent_id,
            agent_chat::WATCH_PACE,
            contexts,
        ),

        // What this box's agents say to the person (`personal.rs`). The catalog
        // says where it is kept, and a hub without it answers each as one
        // that predates the question. The question follows the greeting.
        HubRequest::PersonalQueryV1 { box_id } => {
            if let Some(own) = hub.personal {
                let query = personal_wire::read_query(&mut tls);
                let asks_own_recent_dms = hub.box_route(&box_id) == conversation::BoxRoute::Local
                    && matches!(
                        &query,
                        Ok(dure_hub_protocol::personal::PersonalQuery::Recent {
                            kinds,
                            after: None,
                            ..
                        }) if kinds.contains(&dure_hub_protocol::personal::PersonalKind::Dm)
                    );
                let asked_at = std::time::Instant::now();
                let keeper = hub.messages_of(own, &box_id, None);
                let answer = personal::answer_query(keeper.as_deref().map_err(|why| *why), query);
                let has_result = matches!(
                    &answer.outcome,
                    dure_hub_protocol::personal::PersonalOutcome::Result(doc)
                        if doc.get("answer").is_some()
                );
                if try_write_frame(&mut tls, personal_wire::encode_answer(&answer), "message")
                    && asks_own_recent_dms
                    && has_result
                    && let Some(wakes) = hub.alert_wakes
                {
                    wakes.phone_read_personal(&device.device_id, asked_at);
                }
            }
        }
        HubRequest::PersonalCommandV1 { box_id } => {
            if let Some(own) = hub.personal {
                let command = personal_wire::read_command(&mut tls);
                let answer = if !may_answer && command.as_ref().is_ok_and(may_answer::answers) {
                    HubPersonalAnswer::failed(PersonalFailure::PhoneNotAllowed)
                } else {
                    let keeper = hub.messages_of(own, &box_id, command.as_ref().ok());
                    personal::answer_command_for(
                        keeper.as_deref().map_err(|why| *why),
                        &device.device_id,
                        command,
                        &hub.permission,
                    )
                };
                write_frame(&mut tls, personal_wire::encode_answer(&answer), "message");
            }
        }
        HubRequest::PersonalWatchV1 { box_id } => {
            if let Some(own) = hub.personal {
                let keeper = hub.messages_of(own, &box_id, None);
                personal::serve_watch(
                    &mut tls,
                    hub.connection,
                    keeper.as_deref().map_err(|why| *why),
                    personal::WATCH_PACE,
                );
            }
        }

        // Source control. 어느 저장소인지 아는 것은 화면이다 — 폰이 보낸 것은
        // hmux 세션 id 이고, 그것을 워크트리로 옮기는 표는 앱의 개념 위에 있다
        // (`git_status.rs`). 읽기든 쓰기든 같다.
        HubRequest::GitStatus { session_id, want } => source_control(
            &mut tls,
            hub,
            GitStatusRequest {
                session_id,
                want,
                intent: GitStatusIntent::Read,
            },
        ),
        HubRequest::FileDiff {
            session_id,
            path,
            commit,
        } => write_frame(
            &mut tls,
            dure_hub_protocol::file_diff::encode(&file_diff::answer(
                hub.diffs,
                file_diff::FileDiffRequest {
                    session_id,
                    path,
                    commit,
                },
                &hub.permission,
            )),
            "patch",
        ),
        // 무엇이 허용되는지는 `scm_write.rs` 가 정한다. 답은 바뀐 뒤의 변경
        // 목록이다. "보냈다" 로 끝내면 폰은 실패를 성공으로 그리고, 목록을 다시
        // 물으면 그 사이에 화면이 닫혀 있을 수 있다.
        HubRequest::SourceControlWrite {
            session_id,
            action_id,
            action,
        } => source_control(
            &mut tls,
            hub,
            GitStatusRequest {
                session_id,
                want: GitStatusWant::Changes,
                intent: GitStatusIntent::Write { action_id, action },
            },
        ),
    }
}

/// Answer with one frame.
///
/// A frame that cannot be encoded is reported, with the code `what` for it: the phone reads the closed
/// connection as a refusal, and without the line neither side says why.
/// A failed write needs no line, since the phone that would read it is gone.
fn write_frame(out: &mut impl Write, framed: Result<Vec<u8>, FrameError>, what: &'static str) {
    let _ = try_write_frame(out, framed, what);
}

fn try_write_frame(
    out: &mut impl Write,
    framed: Result<Vec<u8>, FrameError>,
    what: &'static str,
) -> bool {
    match framed {
        Ok(framed) => out.write_all(&framed).and_then(|()| out.flush()).is_ok(),
        Err(error) => {
            report(HubTrouble::FrameNotSent(what), None, &error);
            false
        }
    }
}

/// Answers a phone what became of its answer to an approval or a question,
/// once this computer has it on record.
fn write_answer(
    out: &mut impl Write,
    hub: &ServedHub<'_>,
    answered: conversation::PhoneAnswered<'_>,
    result: &dure_hub_protocol::conversation::HubAgentPromptResult,
) {
    if let Some(conversations) = hub.conversations {
        conversations.answered(answered);
    }
    write_frame(
        out,
        dure_hub_protocol::conversation::encode_prompt(result),
        "answer_result",
    );
}

fn write_prompt(
    out: &mut impl Write,
    hub: &ServedHub<'_>,
    box_id: &str,
    request: conversation::PromptRequest,
    source: conversation::PromptSource,
) {
    use dure_hub_protocol::conversation::{AgentPromptState, encode_prompt};
    let route = hub.box_route(box_id);
    let is_local = route == conversation::BoxRoute::Local;
    let session_id = request.session_id.clone();
    let result =
        conversation::answer_prompt(hub.conversations, route, request, &hub.permission, source);
    if is_local
        && matches!(
            result.state,
            AgentPromptState::WrittenToPty | AgentPromptState::Unknown
        )
        && let Some(notices) = hub.notices
    {
        notices.activity().record_prompt(&session_id);
    }
    write_frame(out, encode_prompt(&result), "prompt_result");
}

fn write_staged(out: &mut impl Write, result: &SessionFileResult) {
    write_frame(
        out,
        frame::encode(result, dure_hub_protocol::session_file::MAX_RESULT_BYTES),
        "staged_file_result",
    );
}

fn source_control(out: &mut impl Write, hub: &ServedHub<'_>, request: GitStatusRequest) {
    write_frame(
        out,
        dure_hub_protocol::git_status::encode(&git_status::answer(
            hub.statuses,
            request,
            &hub.permission,
        )),
        "source_control_answer",
    );
}

fn launch(out: &mut impl Write, hub: &ServedHub<'_>, request: StartAgentRequest) {
    write_launch(
        out,
        &start_agent::answer(hub.launches, request, &hub.permission),
    );
}

fn write_provider_move(
    out: &mut impl Write,
    hub: &ServedHub<'_>,
    session_id: String,
    press: Option<provider_move::ProviderMovePress>,
) {
    let answer = provider_move::answer(hub.provider_moves, session_id, press, &hub.permission);
    write_frame(
        out,
        dure_hub_protocol::provider_move::encode(&answer),
        "provider_move_answer",
    );
}

fn write_launch(out: &mut impl Write, result: &HubStartAgentResult) {
    write_frame(
        out,
        dure_hub_protocol::start_agent::encode(result),
        "launch_result",
    );
}

/// Releases terminal answer wake suppression even if `answer_*` unwinds.
struct TerminalAnswerGuard<'a> {
    wakes: &'a dyn crate::alerts::AlertWakeObserver,
    device_id: &'a str,
    session_id: &'a str,
    attention_id: &'a str,
    is_approval: bool,
    finished: bool,
}

impl<'a> TerminalAnswerGuard<'a> {
    fn begin(
        wakes: &'a dyn crate::alerts::AlertWakeObserver,
        device_id: &'a str,
        session_id: &'a str,
        attention_id: &'a str,
        is_approval: bool,
    ) -> Self {
        wakes.begin_terminal_answer(device_id, session_id, attention_id, is_approval);
        Self {
            wakes,
            device_id,
            session_id,
            attention_id,
            is_approval,
            finished: false,
        }
    }

    fn finish(mut self, applied: bool) {
        self.finished = true;
        self.wakes.finish_terminal_answer(
            self.device_id,
            self.session_id,
            self.attention_id,
            self.is_approval,
            applied,
        );
    }
}

impl Drop for TerminalAnswerGuard<'_> {
    fn drop(&mut self) {
        if !self.finished {
            self.wakes.finish_terminal_answer(
                self.device_id,
                self.session_id,
                self.attention_id,
                self.is_approval,
                false,
            );
        }
    }
}

#[cfg(test)]
#[path = "dispatch_tests.rs"]
mod tests;
