//! Runtime lifecycle routes share application authority across CLI and desktop.
use super::*;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ConversationAccountInspectBodyV1 {
    #[serde(rename = "schemaVersion")]
    _schema_version: u16,
    provider_id: dure_app::ProviderIdV1,
    #[serde(default)]
    conversation_id: Option<String>,
    /// The terminal the start replaces, which names its Agent also before
    /// the conversation is known.
    #[serde(default)]
    session: Option<dure_app::AgentSpawnParentV1>,
}

/// Asked for by a caller that reads `turnNotice` in a receipt: the word to
/// continue a stopped turn that reached nobody (#4621).
const TURN_NOTICE_CAPABILITY: &str = "agent_runtime.turn_notice.v1";

pub(super) async fn dispatch(
    state: &ServiceState,
    request: &BackendRequest,
) -> Result<serde_json::Value, BackendDispatchError> {
    let mut answer = boxed_operation(|| answer(state, request)).await?;
    let asks = &request.expected.required_capabilities;
    if let Some(receipt) = answer.get_mut("receipt").and_then(Value::as_object_mut) {
        if !asks.iter().any(|name| name == TURN_NOTICE_CAPABILITY) {
            receipt.remove("turnNotice");
        }
        if !asks.iter().any(|name| name == resume_choice::CAPABILITY) {
            receipt.remove("resumeFromPreference");
        }
    }
    Ok(answer)
}

async fn answer(
    state: &ServiceState,
    request: &BackendRequest,
) -> Result<serde_json::Value, BackendDispatchError> {
    match request.operation.as_str() {
        "agent_runtime.project_move.availability.v1" => {
            let body = serde_json::from_value(request.body.clone())
                .map_err(|_| "agent_project_move_request_invalid".to_string())?;
            boxed_operation(|| {
                agent_runtime_transition_apply::project_move::availability(state, body)
            })
            .await
        }
        "agent_runtime.project_move.preview.v1" => {
            let body = serde_json::from_value(request.body.clone())
                .map_err(|_| "agent_project_move_request_invalid".to_string())?;
            boxed_operation(|| agent_runtime_transition_apply::project_move::preview(state, body))
                .await
        }
        "agent_runtime.project_move.apply.v1" => {
            let body = serde_json::from_value(request.body.clone())
                .map_err(|_| "agent_project_move_request_invalid".to_string())?;
            boxed_operation(|| agent_runtime_transition_apply::project_move::apply(state, body))
                .await
        }
        operation if agent_runtime_native_io::takes(operation) => {
            boxed_operation(|| agent_runtime_native_io::dispatch(state, request)).await
        }
        "agent_runtime.idle.inspect" => {
            if request.body != json!({"schemaVersion": 1}) {
                return Err("runtime_idle_inspect_request_invalid".into());
            }
            serde_json::to_value(
                boxed_operation(|| state.runtime_idle.inspect_with_outcomes(state)).await,
            )
            .map_err(|_| "runtime_idle_inspect_response_invalid".into())
        }
        agent_runtime_resting::OPERATION => {
            Ok(boxed_operation(|| agent_runtime_resting::list(state, &request.body)).await?)
        }
        agent_compaction::handover::OPERATION => {
            boxed_operation(|| agent_compaction::handover::ask(state, &request.body)).await
        }
        agent_compaction::hand_off::OPERATION => {
            boxed_operation(|| agent_compaction::hand_off::apply(state, &request.body)).await
        }
        agent_compaction::OPERATION => {
            boxed_operation(|| agent_compaction::read(state, &request.body)).await
        }
        agent_turn_model::OPERATION => {
            Ok(boxed_operation(|| agent_turn_model::list(state, &request.body)).await?)
        }
        pull_requests::follow::GET | pull_requests::follow::SET => {
            boxed_operation(|| pull_requests::follow::dispatch(state, request)).await
        }
        agent_keep_awake::GET_OPERATION => {
            boxed_operation(|| agent_keep_awake::get(state, &request.body)).await
        }
        agent_keep_awake::SET_OPERATION => {
            boxed_operation(|| agent_keep_awake::set(state, &request.body)).await
        }
        "agent_runtime.idle.configure" => {
            let body = serde_json::from_value(request.body.clone())
                .map_err(|_| "runtime_idle_configure_request_invalid".to_string())?;
            serde_json::to_value(
                boxed_operation(|| state.runtime_idle.configure(state, body)).await?,
            )
            .map_err(|_| "runtime_idle_configure_response_invalid".into())
        }
        "agent_runtime.transition" if request.body.get("limitMove").is_some() => {
            boxed_operation(|| state.limit_moves.apply(state, &request.body)).await
        }
        // A change that waits for its Agent's rest instead of being refused
        // while it is busy (#3902). A backend that takes the field declares
        // `agent_runtime.transition.at_rest.v1`.
        "agent_runtime.transition" if request.body.get("atRest").is_some() => {
            boxed_operation(|| {
                agent_runtime_transition_apply::ask_at_rest(
                    state,
                    &request.request_id,
                    &request.body,
                )
            })
            .await
        }
        "agent_runtime.transition" => {
            let mut raw = request.body.clone();
            let manual_override = raw
                .as_object_mut()
                .and_then(|map| map.remove("projectAccountsOverride"))
                .map(
                    serde_json::from_value::<
                        crate::project_accounts::ProjectAccountsManualMoveOverrideV1,
                    >,
                )
                .transpose()
                .map_err(|_| "agent_runtime_transition_request_invalid".to_string())?;
            let body: agent_runtime_transition_apply::AgentRuntimeTransitionApplyBodyV1 =
                serde_json::from_value(raw)
                    .map_err(|_| "agent_runtime_transition_request_invalid".to_string())?;
            let receipt = boxed_operation(|| {
                agent_runtime_transition_apply::apply_with_override(
                    state,
                    &request.request_id,
                    body,
                    manual_override,
                )
            })
            .await?;
            Ok(json!({ "schemaVersion": 1, "receipt": receipt }))
        }
        "agent_runtime.repair_intent.inspect.v1" => {
            let body: agent_runtime_transition_apply::AgentRuntimeRepairIntentInspectBodyV1 =
                serde_json::from_value(request.body.clone()).map_err(|_| {
                    "agent_runtime_repair_intent_inspect_request_invalid".to_string()
                })?;
            let observation = boxed_operation(|| {
                agent_runtime_transition_apply::inspect_repair_intent(state, body)
            })
            .await?;
            serde_json::to_value(observation)
                .map_err(|_| "agent_runtime_repair_intent_inspect_response_invalid".into())
        }
        "agent_runtime.inspect" => {
            let body: agent_runtime_transition_apply::AgentRuntimeInspectBodyV1 =
                serde_json::from_value(request.body.clone())
                    .map_err(|_| "agent_runtime_inspect_request_invalid".to_string())?;
            let observation =
                boxed_operation(|| agent_runtime_transition_apply::inspect(state, body)).await?;
            serde_json::to_value(observation)
                .map_err(|_| "agent_runtime_inspect_response_invalid".into())
        }
        "agent_runtime.projection.inspect" => {
            let body: agent_runtime_transition_apply::AgentRuntimeInspectBodyV1 =
                serde_json::from_value(request.body.clone())
                    .map_err(|_| "agent_runtime_projection_inspect_request_invalid".to_string())?;
            let observation =
                boxed_operation(|| agent_runtime_transition_apply::inspect_projection(state, body))
                    .await?;
            serde_json::to_value(observation)
                .map_err(|_| "agent_runtime_projection_inspect_response_invalid".into())
        }
        "agent_runtime.at_rest.inspect" => {
            let body: agent_runtime_transition_apply::AgentRuntimeInspectBodyV1 =
                serde_json::from_value(request.body.clone())
                    .map_err(|_| "agent_runtime_projection_inspect_request_invalid".to_string())?;
            Ok(
                boxed_operation(|| agent_runtime_transition_apply::at_rest_holding(state, body))
                    .await?,
            )
        }
        "agent_runtime.conversation_account.inspect" => {
            let body: ConversationAccountInspectBodyV1 =
                serde_json::from_value(request.body.clone()).map_err(|_| {
                    "agent_runtime_conversation_account_inspect_request_invalid".to_string()
                })?;
            let conversation = body.conversation_id.as_deref();
            let moved = match conversation {
                Some(conversation) => state
                    .store
                    .conversation_moved_account(&body.provider_id, conversation)
                    .await
                    .map_err(|_| "agent_runtime_conversation_account_unavailable".to_string())?,
                None => false,
            };
            let names_default_mode = state
                .store
                .start_names_default_mode(&body.provider_id, body.session.as_ref(), conversation)
                .await
                .map_err(|_| "agent_runtime_conversation_account_unavailable".to_string())?;
            Ok(
                json!({ "schemaVersion": 1, "moved": moved, "namesDefaultMode": names_default_mode }),
            )
        }
        agent_runtime_session_lookup::OPERATION => {
            let body: agent_runtime_session_lookup::NativeSessionResolveBodyV1 =
                serde_json::from_value(request.body.clone()).map_err(|_| {
                    "agent_runtime_native_session_resolve_request_invalid".to_string()
                })?;
            Ok(boxed_operation(|| agent_runtime_session_lookup::resolve(state, body)).await?)
        }
        agent_runtime_session_lookup::LIST_OPERATION => {
            Ok(
                boxed_operation(|| agent_runtime_session_lookup::list(state, &request.body))
                    .await?,
            )
        }
        agent_runtime_stake::OPERATION => {
            boxed_operation(|| agent_runtime_stake::inspect(state, &request.body)).await
        }
        agent_runtime_conversation_lookup::OPERATION => {
            boxed_operation(|| agent_runtime_conversation_lookup::resolve(state, &request.body))
                .await
        }
        "agent_runtime.native_rehost.reconcile" => {
            let body: agent_runtime_native_rehost::request::RequestV1 =
                serde_json::from_value(request.body.clone()).map_err(|_| {
                    BackendDispatchError::terminal("agent_runtime_native_rehost_request_invalid")
                })?;
            let receipt =
                boxed_operation(|| agent_runtime_native_rehost::request::apply(state, body))
                    .await?;
            Ok(json!({ "schemaVersion": 1, "receipt": receipt }))
        }
        "agent_runtime.native_resume.publish" => {
            let body: agent_runtime_native_rehost::AgentRuntimeNativeResumeBodyV1 =
                serde_json::from_value(request.body.clone()).map_err(|_| {
                    BackendDispatchError::terminal("agent_runtime_native_resume_request_invalid")
                })?;
            let receipt =
                boxed_operation(|| agent_runtime_native_rehost::apply_resume(state, body)).await?;
            Ok(json!({ "schemaVersion": 1, "receipt": receipt }))
        }
        "agent_runtime.stop" | "agent_runtime.remove" => {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase", deny_unknown_fields)]
            struct AgentRuntimeStopRequestV1 {
                schema_version: u16,
                agent_id: dure_app::AgentIdV1,
                #[serde(default)]
                caller: Option<crate::caller_agent_claim::CallerAgentClaimV1>,
                #[serde(default)]
                caller_client: Option<dure_app::AgentSpawnParentClientV1>,
            }
            let incoming: AgentRuntimeStopRequestV1 = serde_json::from_value(request.body.clone())
                .map_err(|_| {
                    BackendDispatchError::terminal("agent_runtime_stop_request_invalid")
                })?;
            let body = agent_runtime_close_apply::AgentRuntimeStopBodyV1 {
                schema_version: incoming.schema_version,
                agent_id: incoming.agent_id,
            };
            if request.operation == "agent_runtime.remove" {
                boxed_operation(|| {
                    agent_runtime_remove_apply::apply_by(
                        state,
                        &request.request_id,
                        body,
                        incoming.caller,
                        incoming.caller_client,
                    )
                })
                .await
            } else {
                boxed_operation(|| {
                    agent_runtime_close_apply::apply_by(
                        state,
                        &request.request_id,
                        body,
                        incoming.caller,
                        incoming.caller_client,
                    )
                })
                .await
            }
        }
        "agent_runtime.hibernate" => {
            let body: agent_runtime_transition_apply::deferred::HibernateBodyV1 =
                serde_json::from_value(request.body.clone())
                    .map_err(|_| "agent_runtime_hibernate_request_invalid".to_string())?;
            let asked = body.clone();
            let observation = boxed_operation(|| {
                agent_runtime_transition_apply::deferred::hibernate(
                    state,
                    &request.request_id,
                    body,
                )
            })
            .await?;
            let mut answer = serde_json::to_value(observation)
                .map_err(|_| "agent_runtime_hibernate_response_invalid")?;
            // Only for a request that carried `stopProcesses`: no other client
            // is answered a field it doesn't know.
            let agreed = agent_runtime_transition_apply::deferred::after_agreed(
                state,
                &request.request_id,
                &asked,
            )
            .await;
            if let Some(agreed) = agreed {
                answer["agreedProcesses"] = serde_json::to_value(agreed)
                    .map_err(|_| "agent_runtime_hibernate_response_invalid")?;
            }
            Ok(answer)
        }
        "agent_runtime.wake" => {
            let body = serde_json::from_value(request.body.clone())
                .map_err(|_| "agent_runtime_wake_request_invalid".to_string())?;
            use agent_runtime_transition_apply::deferred::{wake, wake_reporting};
            let mut prompt = crate::first_prompt::FirstPrompt::NotSaid;
            let observation = if request.asks_first_prompt() {
                boxed_operation(|| {
                    wake_reporting(state, &request.request_id, body, Some(&mut prompt))
                })
                .await
                .map_err(|mut error| {
                    if error.code == "agent_runtime_wake_without_inbox" {
                        error.code = "agent_runtime_wake_first_prompt_only".into();
                    }
                    error
                })?
            } else {
                boxed_operation(|| wake(state, &request.request_id, body)).await?
            };
            let mut result = serde_json::to_value(observation)
                .map_err(|_| "agent_runtime_wake_response_invalid")?;
            if let Some(answer) = prompt.wire() {
                result["firstPrompt"] = answer;
            }
            Ok(result)
        }
        _ => Err("backend_operation_unavailable".into()),
    }
}
