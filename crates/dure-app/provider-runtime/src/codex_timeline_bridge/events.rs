use super::*;

/// How long a question waits for the places of the files it is about.
const PLACE_FILES_TIMEOUT: Duration = Duration::from_secs(3);

/// The last request occupies the window. The total adds up every request.
fn context_usage(params: &Value) -> Option<(String, u64, u64)> {
    let turn = params.get("turnId")?.as_str()?;
    let usage = params.get("tokenUsage")?;
    let used = usage.pointer("/last/totalTokens")?.as_u64()?;
    let capacity = usage.get("modelContextWindow")?.as_u64()?;
    (capacity > 0).then(|| (turn.to_owned(), used, capacity))
}

impl<S> CodexTimelineBridge<S>
where
    S: AgentTimelineStore + 'static,
{
    pub(super) async fn handle_incoming(
        &self,
        event: JsonRpcSocketIncomingV1,
    ) -> Result<(), AgentProviderCommandErrorV1> {
        if event.id.is_some() {
            return self.handle_server_request(event).await;
        }
        self.handle_notification(&event.method, &event.params).await
    }

    async fn handle_server_request(
        &self,
        event: JsonRpcSocketIncomingV1,
    ) -> Result<(), AgentProviderCommandErrorV1> {
        let Some(id) = event.id.clone() else {
            return Ok(());
        };
        let kind = match event.method.as_str() {
            "item/commandExecution/requestApproval"
            | "item/fileChange/requestApproval"
            | "item/permissions/requestApproval" => AgentPendingRequestKindV1::Permission,
            "item/tool/requestUserInput" => AgentPendingRequestKindV1::Question,
            "mcpServer/elicitation/request" if is_mcp_tool_approval(&event.params) => {
                AgentPendingRequestKindV1::Permission
            }
            "mcpServer/elicitation/request" if asks_to_reconnect(&event.params) => {
                AgentPendingRequestKindV1::Question
            }
            _ => {
                self.client
                    .respond(
                        id,
                        Err(JsonRpcSocketClientError {
                            code: "unsupported_server_request".into(),
                            detail: format!("unsupported app-server request: {}", event.method),
                        }),
                    )
                    .await
                    .map_err(provider_client_error)?;
                return Ok(());
            }
        };
        let Some(active) = self.active_turn.lock().await.clone() else {
            self.client
                .respond(
                    id,
                    Err(JsonRpcSocketClientError {
                        code: "turn_unavailable".into(),
                        detail: "app-server request has no active turn".into(),
                    }),
                )
                .await
                .map_err(provider_client_error)?;
            return Ok(());
        };
        let Some(request_thread_id) = event.params.get("threadId").and_then(Value::as_str) else {
            self.client
                .respond(
                    id,
                    Err(JsonRpcSocketClientError {
                        code: "thread_unavailable".into(),
                        detail: "app-server request has no thread identity".into(),
                    }),
                )
                .await
                .map_err(provider_client_error)?;
            return Ok(());
        };
        if request_thread_id == self.thread_id
            && !provider_turn_matches(&active, event.params.get("turnId").and_then(Value::as_str))
        {
            self.client
                .respond(
                    id,
                    Err(JsonRpcSocketClientError {
                        code: "turn_unavailable".into(),
                        detail: "app-server request belongs to a stale turn".into(),
                    }),
                )
                .await
                .map_err(provider_client_error)?;
            return Ok(());
        }
        if request_thread_id == self.thread_id {
            self.compaction.observe(false);
        }
        // Child agents share the root app-server connection. Their supported
        // approvals are surfaced through the root pending-request UI, but
        // their notifications never mutate the root turn or transcript.
        let request_id =
            match interaction_request_id(&self.connection_generation, &event.method, &id) {
                Ok(request_id) => request_id,
                Err(error) => {
                    self.client
                        .respond(
                            id,
                            Err(JsonRpcSocketClientError {
                                code: error.code,
                                detail: error.detail,
                            }),
                        )
                        .await
                        .map_err(provider_client_error)?;
                    return Ok(());
                }
            };
        let (file_changes, files) = {
            let projection = self.timeline_projection.lock().await;
            let (thread_id, method) = (&self.thread_id, &event.method);
            (
                projection
                    .file_approval_input(thread_id, method, &event.params)
                    .cloned(),
                projection.approval_files(thread_id, method, &event.params),
            )
        };
        let files = match files {
            Some(files) => {
                let workspace = self.workspace.clone();
                // It reads where links lead, which a disk that does not answer
                // must not keep from asking.
                let presentation =
                    tokio::task::spawn_blocking(move || files_presentation(&files, &workspace));
                let presentation = timeout(PLACE_FILES_TIMEOUT, presentation).await;
                Some(match presentation {
                    Ok(Ok(presentation)) => presentation,
                    _ => json!({ "files": [] }),
                })
            }
            None => None,
        };
        let payload = pending_payload(
            &event.method,
            &id,
            &event.params,
            file_changes.as_ref(),
            files,
        );
        let created_at_ms = event
            .params
            .get("startedAtMs")
            .and_then(Value::as_i64)
            .unwrap_or_else(|| now_ms().unwrap_or(0));
        let mutation = AgentTimelineMutationV1::PutPending {
            request: AgentPendingRequestDraftV1 {
                request_id: request_id.clone(),
                kind,
                turn_id: Some(active.turn_id),
                client_message_id: active.client_message_id,
                payload,
                created_at_ms,
            },
        };
        let provider_key = provider_request_key(&id);
        {
            let mut routes = self.pending_routes.lock().await;
            if routes.contains_key(&provider_key) {
                return Err(AgentProviderCommandErrorV1::new(
                    "request_conflict",
                    "Codex reused a live server request ID",
                ));
            }
            routes.insert(
                provider_key.clone(),
                PendingRoute {
                    request_id: request_id.clone(),
                    answer: None,
                },
            );
        }
        if let Err(error) = self
            .commit(&event.method, &event.params, vec![mutation])
            .await
        {
            self.pending_routes.lock().await.remove(&provider_key);
            let _ = self
                .client
                .respond(
                    id,
                    Err(JsonRpcSocketClientError {
                        code: error.code.clone(),
                        detail: error.detail.clone(),
                    }),
                )
                .await;
            return Err(error);
        }
        Ok(())
    }

    async fn handle_notification(
        &self,
        method: &str,
        params: &Value,
    ) -> Result<(), AgentProviderCommandErrorV1> {
        if method == crate::codex_connection_driver_protocol::UPSTREAM_REFUSED_METHOD {
            if let Some(event) = refused_message_event(
                self.binding.agent_id.as_str(),
                &self.binding.runtime.runtime_generation,
                params,
            ) {
                crate::backend_log::record(event);
            }
            return Ok(());
        }
        let observed_at_ms = now_ms()?;
        // The App Server reports its account's limits without a thread. The
        // turn keeps the latest reset of a limit reported full: that limit
        // refuses work until then, whichever limit stops the turn.
        if method == "account/rateLimits/updated" {
            if let Some(reset) = params.get("rateLimits").and_then(full_limit_reset_ms)
                && let Some(turn) = self.active_turn.lock().await.as_mut()
            {
                turn.limit_resets_at_ms = turn.limit_resets_at_ms.max(Some(reset));
            }
            return Ok(());
        }
        if matches!(method, "item/started" | "item/completed") {
            let mut projection = self.timeline_projection.lock().await;
            projection.observe_edit(method, params);
        }
        let active = self.active_turn.lock().await.clone();
        if method != "serverRequest/resolved"
            && !notification_belongs_to_thread(method, params, &self.thread_id)
        {
            return Ok(());
        }
        if notification_turn_id(method, params).is_some()
            && active.as_ref().is_none_or(|turn| {
                !provider_turn_matches(turn, notification_turn_id(method, params))
            })
        {
            return Ok(());
        }
        if active.is_some()
            && (method.starts_with("item/")
                || matches!(method, "turn/started" | "turn/completed" | "error"))
        {
            let begins = method == "item/started" && params["item"]["type"] == "contextCompaction";
            if self.compaction.observe(begins) {
                let _ = self.service.invalidate_runtime(&self.binding).await;
            }
        }
        let (turn_id, client_message_id) = active
            .as_ref()
            .map(|turn| {
                (
                    Some(turn.turn_id.clone()),
                    Some(turn.client_message_id.clone()),
                )
            })
            .unwrap_or((None, None));
        if method == "turn/started" {
            self.establish_thread(observed_at_ms).await?;
        }
        // What an ending turn ran at, where Codex's rollout must say it: read
        // before the projection is locked, as it walks the sessions folder.
        let recorded_turn_settings = if method == "turn/completed" {
            self.recorded_turn_settings().await
        } else {
            None
        };
        let mut projection = self.timeline_projection.lock().await;
        if let (Some(turn_id), Some(client_message_id)) = (&turn_id, &client_message_id) {
            let context = CodexTurnContext {
                turn_id: turn_id.clone(),
                client_message_id: client_message_id.clone(),
                observed_at_ms,
            };
            self.finish_ended_answer(method, params, &context, &mut projection)
                .await?;
        }
        let mut mutations = Vec::new();
        // The message of a start Codex has yet to answer, which it names.
        if matches!(method, "item/started" | "item/completed")
            && let Some(id) = &client_message_id
            && params["item"]["clientId"].as_str() == Some(id.as_str())
            && projection.unanswered.remove(id)
        {
            mutations.push(accept_input(id.clone())?);
        }
        let mut usage_boundary = None;
        match method {
            "thread/started" | "thread/status/changed" => return Ok(()),
            "thread/tokenUsage/updated" => {
                projection.context_usage = context_usage(params);
                return Ok(());
            }
            "thread/name/updated" => {
                if let Some(title) = params
                    .get("threadName")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    && projection.adopt_conversation_title(title)
                {
                    mutations.push(AgentTimelineMutationV1::Append {
                        item: conversation_title_draft(&self.thread_id, title, observed_at_ms)?,
                    });
                }
            }
            "serverRequest/resolved" => {
                let Some(provider_request_id) = params.get("requestId") else {
                    return Ok(());
                };
                let Some(route) = self
                    .pending_routes
                    .lock()
                    .await
                    .remove(&provider_request_key(provider_request_id))
                else {
                    return Ok(());
                };
                if let Some(answer) = route.answer {
                    if *answer.delivered.borrow() {
                        self.service
                            .complete_pending_answer_success(
                                &answer.idempotency_key,
                                &self.binding.interaction_session_id,
                                answer.provider_receipt,
                            )
                            .await
                            .map_err(conversation_error)?;
                        let _ = answer.confirmed.send(());
                        return Ok(());
                    }
                    self.client.disconnect();
                }
                mutations.push(AgentTimelineMutationV1::CancelPending {
                    request_id: route.request_id,
                    reason: "provider_cleared".into(),
                    canceled_at_ms: observed_at_ms,
                });
            }
            "turn/started" => {
                if let Some(provider_turn_id) = params.pointer("/turn/id").and_then(Value::as_str)
                    && let Some(turn) = self.active_turn.lock().await.as_mut()
                {
                    turn.provider_turn_id = Some(provider_turn_id.to_owned());
                }
                let provider_turn =
                    notification_turn_id(method, params).and_then(provider_turn_identity);
                mutations.push(AgentTimelineMutationV1::Append {
                    item: self.item(
                        "turn-started",
                        AgentTimelineItemBodyV1::Lifecycle {
                            state: AgentTimelineLifecycleStateV1::TurnStarted,
                            detail: None,
                        },
                        turn_id.clone(),
                        client_message_id.clone(),
                        provider_turn.clone(),
                        observed_at_ms,
                    )?,
                });
                mutations.extend(self.turn_start_settings_mutation(observed_at_ms)?);
                if let (Some(turn_id), Some(client_message_id)) =
                    (turn_id.as_ref(), client_message_id.as_ref())
                {
                    projection
                        .turn_by_client_message
                        .insert(client_message_id.as_str().into(), turn_id.clone());
                    projection.observe_turn_lifecycle(
                        turn_id,
                        AgentTimelineLifecycleStateV1::TurnStarted,
                        provider_turn.as_ref(),
                    );
                }
            }
            "turn/completed" => {
                if let (Some(turn), Some(turn_id), Some(client_message_id)) = (
                    params.get("turn"),
                    turn_id.as_ref(),
                    client_message_id.as_ref(),
                ) {
                    let completed_at_ms =
                        provider_timestamp_ms(turn, "completedAt")?.unwrap_or(observed_at_ms);
                    let context = CodexTurnContext {
                        turn_id: turn_id.clone(),
                        client_message_id: client_message_id.clone(),
                        observed_at_ms: completed_at_ms,
                    };
                    for item in turn
                        .get("items")
                        .and_then(Value::as_array)
                        .into_iter()
                        .flatten()
                    {
                        mutations.extend(self.reconcile_history_item(
                            item,
                            &context,
                            true,
                            &mut projection,
                        )?);
                    }
                }
                let state = match params.pointer("/turn/status").and_then(Value::as_str) {
                    Some("completed") => AgentTimelineLifecycleStateV1::TurnCompleted,
                    Some("interrupted") => AgentTimelineLifecycleStateV1::TurnCanceled,
                    _ => AgentTimelineLifecycleStateV1::TurnFailed,
                };
                projection.compacting = None;
                usage_boundary = Some("turn");
                // A failed turn keeps why it failed as the shared reason token;
                // the composer keys its recovery on this, never on prose.
                let failure_reason = params.get("turn").and_then(turn_failure_reason);
                let provider_turn =
                    notification_turn_id(method, params).and_then(provider_turn_identity);
                // A turn stopped at a limit keeps when that limit resets, for
                // backend recovery; the failure row is unchanged.
                if failure_reason.and_then(AgentTurnFailureReasonV1::account_recovery_cause)
                    == Some(dure_app::AccountRecoveryCauseV1::Limit)
                    && let Some(resets_at_ms) =
                        active.as_ref().and_then(|turn| turn.limit_resets_at_ms)
                {
                    mutations.push(AgentTimelineMutationV1::Append {
                        item: self.item(
                            "usage-limit-reset",
                            AgentTimelineItemBodyV1::ProviderEvidence {
                                namespace: "provider.codex".into(),
                                kind: dure_app::AGENT_USAGE_LIMIT_RESET_EVIDENCE_KIND_V1.into(),
                                value: json!({ "resetsAtMs": resets_at_ms }),
                            },
                            turn_id.clone(),
                            client_message_id.clone(),
                            None,
                            observed_at_ms,
                        )?,
                    });
                }
                // A fault that passes keeps why, for backend recovery too.
                if let Some(cause) = params.get("turn").and_then(passing_failure_cause) {
                    mutations.push(AgentTimelineMutationV1::Append {
                        item: self.item(
                            "turn-failure-cause",
                            cause.into_body("provider.codex"),
                            turn_id.clone(),
                            client_message_id.clone(),
                            None,
                            observed_at_ms,
                        )?,
                    });
                }
                mutations.push(AgentTimelineMutationV1::Append {
                    item: self.item(
                        "turn-completed",
                        AgentTimelineItemBodyV1::Lifecycle {
                            state: state.clone(),
                            detail: failure_reason.map(|reason| reason.as_token().into()),
                        },
                        turn_id.clone(),
                        client_message_id,
                        provider_turn.clone(),
                        observed_at_ms,
                    )?,
                });
                if let Some(turn_id) = turn_id.as_ref() {
                    projection.observe_turn_lifecycle(turn_id, state, provider_turn.as_ref());
                }
                mutations.extend(
                    self.turn_end_settings_mutation(recorded_turn_settings, observed_at_ms)?,
                );
            }
            method if TEXT_DELTA_METHODS.contains(&method) => {
                let item_id = field_string(params, "itemId")?;
                let provider_message_id = provider_message_id(item_id)?;
                let provider_key = provider_message_id.as_str().to_owned();
                let kind = if method == "item/agentMessage/delta" {
                    AgentTimelineTextKindV1::Assistant
                } else {
                    AgentTimelineTextKindV1::Reasoning
                };
                projection.remember_text_provider(turn_id.as_ref(), &provider_message_id);
                if matches!(
                    projection.text.get(&provider_key),
                    Some(ProjectedText::Completed { .. })
                ) {
                    return Ok(());
                }
                let fragment = AgentTimelineTextFragmentV1 {
                    stream_id: timeline_stream_id(item_id, method)?,
                    item_id: timeline_item_id(item_id, method)?,
                    kind,
                    fragment: field_string(params, "delta")?.into(),
                    turn_id,
                    client_message_id,
                    provider_message_id,
                    observed_at_ms,
                };
                mutations.push(AgentTimelineMutationV1::AppendText {
                    fragment: fragment.clone(),
                });
                let streams = match projection.text.entry(provider_key.clone()) {
                    std::collections::btree_map::Entry::Occupied(entry) => match entry.into_mut() {
                        ProjectedText::Live(streams) => streams,
                        ProjectedText::Completed { .. } => unreachable!("handled above"),
                    },
                    std::collections::btree_map::Entry::Vacant(entry) => {
                        let ProjectedText::Live(streams) =
                            entry.insert(ProjectedText::Live(BTreeMap::new()))
                        else {
                            unreachable!("inserted a live projection")
                        };
                        streams
                    }
                };
                if let Some(live) = streams.get_mut(fragment.stream_id.as_str()) {
                    if live.item_id != fragment.item_id
                        || live.kind != fragment.kind
                        || live.turn_id != fragment.turn_id
                        || live.client_message_id != fragment.client_message_id
                        || live.provider_message_id != fragment.provider_message_id
                    {
                        return Err(history_conflict(
                            "Codex text stream metadata changed after hydration",
                        ));
                    }
                    live.text.push_str(&fragment.fragment);
                    live.updated_at_ms = live.updated_at_ms.max(observed_at_ms);
                } else {
                    streams.insert(
                        fragment.stream_id.as_str().into(),
                        AgentTimelineLiveTextV1 {
                            stream_id: fragment.stream_id,
                            item_id: fragment.item_id,
                            kind: fragment.kind,
                            text: fragment.fragment,
                            turn_id: fragment.turn_id,
                            client_message_id: fragment.client_message_id,
                            provider_message_id: fragment.provider_message_id,
                            updated_at_ms: fragment.observed_at_ms,
                        },
                    );
                }
                projection.provider_items.insert(provider_key);
            }
            "turn/plan/updated" => {
                mutations.push(AgentTimelineMutationV1::Append {
                    item: self.item(
                        "plan-updated",
                        AgentTimelineItemBodyV1::Plan {
                            value: json!({
                                "explanation": params.get("explanation"),
                                "steps": params.get("plan"),
                            }),
                        },
                        turn_id,
                        client_message_id,
                        None,
                        observed_at_ms,
                    )?,
                });
            }
            "item/started" => {
                if params.pointer("/item/type").and_then(Value::as_str) == Some("contextCompaction")
                {
                    projection.context_usage = None;
                    projection.compacting = params
                        .pointer("/item/id")
                        .and_then(Value::as_str)
                        .map(str::to_owned);
                }
                if let Some(item) = params.get("item")
                    && is_tool_item(item)
                {
                    let provider_key = provider_message_id(field_string(item, "id")?)?
                        .as_str()
                        .to_owned();
                    let candidate = self.tool_item(
                        item,
                        AgentTimelineToolStateV1::Running,
                        turn_id,
                        client_message_id,
                        observed_at_ms,
                    )?;
                    if should_append_tool_snapshot(
                        projection.tools.get(&provider_key),
                        &candidate.body,
                    )? {
                        projection.provider_items.insert(provider_key.clone());
                        projection
                            .tools
                            .insert(provider_key, ProjectedTool::from_body(&candidate.body));
                        mutations.push(AgentTimelineMutationV1::Append { item: candidate });
                    }
                }
            }
            "item/completed" => {
                if let Some(item) = params.get("item") {
                    let item_type = item.get("type").and_then(Value::as_str).unwrap_or_default();
                    let item_id = item.get("id").and_then(Value::as_str).unwrap_or_default();
                    match item_type {
                        "agentMessage" | "reasoning" => {
                            if let (Some(turn_id), Some(client_message_id)) =
                                (turn_id.as_ref(), client_message_id.as_ref())
                            {
                                let context = CodexTurnContext {
                                    turn_id: turn_id.clone(),
                                    client_message_id: client_message_id.clone(),
                                    observed_at_ms,
                                };
                                mutations.extend(self.reconcile_text_snapshot(
                                    item_id,
                                    item_type,
                                    completed_text(item).unwrap_or_default(),
                                    &context,
                                    true,
                                    &mut projection,
                                )?);
                            }
                        }
                        "contextCompaction" => {
                            // Codex can send the recomputed count just before
                            // ending this item. Publish it after the summary.
                            if projection.compacting.take().as_deref() == Some(item_id) {
                                usage_boundary = Some(item_id);
                            } else {
                                projection.context_usage = None;
                            }
                            // Codex compacts by itself as a turn starts with
                            // more context than its limit; Chat never asks it
                            // to. The app-server keeps the summary to itself.
                            let summary = AgentConversationSummaryV1 {
                                markdown: String::new(),
                                trigger: Some(AgentCompactionTriggerV1::Auto),
                                command: None,
                            };
                            mutations.push(AgentTimelineMutationV1::Append {
                                item: self.item(
                                    item_id,
                                    summary.into_body("provider.codex"),
                                    turn_id,
                                    client_message_id,
                                    None,
                                    observed_at_ms,
                                )?,
                            });
                        }
                        "plan" => {
                            mutations.push(AgentTimelineMutationV1::Append {
                                item: self.item(
                                    item_id,
                                    AgentTimelineItemBodyV1::Plan {
                                        value: item.clone(),
                                    },
                                    turn_id,
                                    client_message_id,
                                    None,
                                    observed_at_ms,
                                )?,
                            });
                        }
                        _ if is_tool_item(item) => {
                            let provider_key = provider_message_id(field_string(item, "id")?)?
                                .as_str()
                                .to_owned();
                            let candidate = self.tool_item(
                                item,
                                snapshot_tool_state(item, true)?,
                                turn_id,
                                client_message_id,
                                observed_at_ms,
                            )?;
                            if should_append_tool_snapshot(
                                projection.tools.get(&provider_key),
                                &candidate.body,
                            )? {
                                projection.provider_items.insert(provider_key.clone());
                                projection.tools.insert(
                                    provider_key,
                                    ProjectedTool::from_body(&candidate.body),
                                );
                                mutations.push(AgentTimelineMutationV1::Append { item: candidate });
                            }
                        }
                        _ => {}
                    }
                }
            }
            "error" => {
                let message = params
                    .pointer("/error/message")
                    .and_then(Value::as_str)
                    .unwrap_or("Codex app-server error");
                // The row's code is the classified reason when the app-server
                // provided one, so the transcript and the turn footer agree.
                let code = params
                    .get("error")
                    .and_then(codex_error_reason)
                    .map_or("codex_app_server_error", |reason| reason.as_token());
                mutations.push(AgentTimelineMutationV1::Append {
                    item: self.item(
                        "error",
                        AgentTimelineItemBodyV1::Error {
                            code: code.into(),
                            message: message.into(),
                        },
                        turn_id,
                        client_message_id,
                        None,
                        observed_at_ms,
                    )?,
                });
            }
            _ => return Ok(()),
        }
        if let Some(boundary) = usage_boundary
            && let Some((id, used, capacity)) = projection.context_usage.take()
            && notification_turn_id(method, params) == Some(id.as_str())
            && let Some(turn) = active
        {
            mutations.push(AgentTimelineMutationV1::Append {
                item: self.item(
                    &format!("context-usage:{id}:{boundary}"),
                    AgentTimelineItemBodyV1::ProviderEvidence {
                        namespace: "provider.codex".into(),
                        kind: "context_usage".into(),
                        value: json!({ "usedTokens": used, "capacityTokens": capacity }),
                    },
                    Some(turn.turn_id),
                    Some(turn.client_message_id),
                    None,
                    observed_at_ms,
                )?,
            });
        }
        if mutations.is_empty() {
            return Ok(());
        }
        // Committing wakes the queue. A start woken by this completion
        // must see the turn released before it checks for a busy provider.
        if method == "turn/completed" {
            let mut active = self.active_turn.lock().await;
            self.commit(method, params, mutations).await?;
            active.take();
            self.replies.ended.send_replace(());
        } else {
            self.commit(method, params, mutations).await?;
        }
        Ok(())
    }
}

/// The backend log's line for what the Chat's driver refused for its size
/// (`UPSTREAM_REFUSED_METHOD`): never what the message held.
fn refused_message_event(
    agent: &str,
    runtime: &str,
    params: &Value,
) -> Option<crate::backend_log::event::Event> {
    use crate::backend_log::event::{
        AgentRef, CodexMethod, Count, RefusedMessage, RuntimeRef, chat_message_refused,
    };
    Some(chat_message_refused(
        AgentRef::of(agent),
        RuntimeRef::of(runtime),
        RefusedMessage::of(params.get("kind")?.as_str()?)?,
        params
            .get("method")
            .and_then(Value::as_str)
            .map(CodexMethod::of),
        params.get("id").and_then(Value::as_u64).map(Count),
        Count(params.get("bytes")?.as_u64()?),
    ))
}

#[cfg(test)]
mod refused_message_tests {
    use super::*;

    #[test]
    fn a_refused_message_is_logged_by_its_kind_method_id_and_size() {
        const AGENT: &str = "agent-0123456789abcdef0123456789abcdef";
        const RUNTIME: &str = "codex-runtime-0123456789abcdef01234567";
        let logged = |params: Value| refused_message_event(AGENT, RUNTIME, &params);
        let line = |kind, method, id: Option<u64>, size| {
            crate::backend_log::event::chat_message_refused(
                crate::backend_log::event::AgentRef::of(AGENT),
                crate::backend_log::event::RuntimeRef::of(RUNTIME),
                kind,
                method,
                id.map(crate::backend_log::event::Count),
                crate::backend_log::event::Count(size),
            )
        };
        use crate::backend_log::event::{CodexMethod, RefusedMessage};

        let reply = logged(json!({"kind": "reply", "method": null, "id": 7, "bytes": 70_000_000}));
        assert!(
            reply
                .unwrap()
                .repeats(&line(RefusedMessage::Reply, None, Some(7), 70_000_000))
        );
        let asked = logged(json!({
            "kind": "request", "method": "item/tool/call", "id": 900, "bytes": 67_108_865,
        }));
        assert!(asked.unwrap().repeats(&line(
            RefusedMessage::Request,
            Some(CodexMethod::ToolCall),
            Some(900),
            67_108_865,
        )));
        // A method the Chat doesn't read is named only as other.
        let told = logged(json!({
            "kind": "notification", "method": "secret/words", "id": null, "bytes": 67_108_865,
        }));
        assert!(told.unwrap().repeats(&line(
            RefusedMessage::Notification,
            Some(CodexMethod::Other),
            None,
            67_108_865,
        )));
        assert!(logged(json!({"kind": "anything", "bytes": 1})).is_none());
        assert!(crate::backend_log::event::AgentRef::of(AGENT).is_some());
        assert!(crate::backend_log::event::RuntimeRef::of(RUNTIME).is_some());
    }
}
