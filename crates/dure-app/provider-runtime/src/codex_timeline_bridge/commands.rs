use super::*;

impl<S> AgentProviderCommands for CodexTimelineBridge<S>
where
    S: AgentTimelineStore + 'static,
{
    fn attached_idle(&self) -> bool {
        self.active_turn
            .try_lock()
            .is_ok_and(|active| active.is_none())
    }

    fn connection_open(&self) -> bool {
        self.is_connected()
    }

    fn queue_ready<'a>(
        &'a self,
        binding: &'a AgentInteractionBindingV1,
    ) -> futures_util::future::BoxFuture<'a, Result<bool, AgentProviderCommandErrorV1>> {
        Box::pin(async move {
            self.exact_binding(binding)?;
            Ok(self.is_connected() && self.accepting_turns.load(Ordering::SeqCst))
        })
    }

    fn compacting_since_ms(&self) -> Option<u64> {
        self.connected
            .load(Ordering::SeqCst)
            .then(|| self.compaction.since())
            .flatten()
    }

    fn turn_replies(&self) -> Option<(&crate::agent_conversation::TurnReplies, Duration)> {
        Some((&self.replies, self.client.request_timeout()))
    }

    fn start_turn<'a>(
        &'a self,
        binding: &'a AgentInteractionBindingV1,
        intent: &'a AgentStartTurnIntentV1,
    ) -> AgentProviderCommandFuture<'a> {
        Box::pin(async move {
            self.exact_binding(binding)?;
            {
                let mut active = self.active_turn.lock().await;
                if !self.accepting_turns.load(Ordering::SeqCst) {
                    return Err(AgentProviderCommandErrorV1::new(
                        "runtime_draining",
                        "Codex app-server is switching runtimes",
                    ));
                }
                if active.is_some() {
                    return Err(AgentProviderCommandErrorV1::new(
                        "turn_busy",
                        "Codex already has an active turn",
                    ));
                }
                self.compaction.observe(false);
                *active = Some(ActiveTurn {
                    turn_id: intent.turn_id.clone(),
                    client_message_id: intent.client_message_id.clone(),
                    provider_turn_id: None,
                    limit_resets_at_ms: None,
                });
            }
            self.timeline_projection
                .lock()
                .await
                .unanswered
                .insert(intent.client_message_id.clone());
            let response = self
                .client
                .request_once(
                    "turn/start",
                    self.settings_for_turn_start()
                        .turn_start_params(&self.thread_id, intent),
                )
                .await;
            // A lost answer ends this connection: its successor reads the
            // start from the timeline.
            self.timeline_projection
                .lock()
                .await
                .unanswered
                .remove(&intent.client_message_id);
            match response {
                Ok(response) => {
                    if let Some(provider_turn_id) =
                        response.pointer("/turn/id").and_then(Value::as_str)
                        && let Some(turn) = self.active_turn.lock().await.as_mut()
                        && turn.client_message_id == intent.client_message_id
                    {
                        turn.provider_turn_id = Some(provider_turn_id.into());
                    }
                    self.establish_thread(now_ms()?).await?;
                    Ok(response)
                }
                Err(lost) => {
                    self.active_turn
                        .lock()
                        .await
                        .take_if(|turn| turn.client_message_id == intent.client_message_id);
                    if lost.unanswered {
                        return Err(AgentProviderCommandErrorV1::new(
                            dure_app::AGENT_INPUT_UNCONFIRMED_ERROR_CODE,
                            lost.error.detail,
                        ));
                    }
                    Err(provider_client_error(lost.error))
                }
            }
        })
    }

    fn steers(&self) -> bool {
        !self.replies.starting()
    }

    fn steer_turn<'a>(
        &'a self,
        binding: &'a AgentInteractionBindingV1,
        intent: &'a AgentStartTurnIntentV1,
    ) -> AgentProviderCommandFuture<'a> {
        Box::pin(async move {
            self.exact_binding(binding)?;
            let active = self.active_turn.lock().await.clone().ok_or_else(|| {
                AgentProviderCommandErrorV1::new("turn_not_active", "Codex has no active turn")
            })?;
            if active.turn_id != intent.turn_id {
                return Err(AgentProviderCommandErrorV1::new(
                    "stale_turn",
                    "Codex active turn does not match the steering request",
                ));
            }
            let provider_turn_id = active.provider_turn_id.ok_or_else(|| {
                AgentProviderCommandErrorV1::new("turn_not_ready", "Codex turn has no provider id")
            })?;
            let mut interrupted = self.interrupted.subscribe();
            let reply = self.client.request_once(
                "turn/steer",
                json!({
                    "threadId": self.thread_id,
                    "expectedTurnId": provider_turn_id,
                    "clientUserMessageId": intent.client_message_id,
                    "input": [{ "type": "text", "text": intent.input, "text_elements": [] }],
                }),
            );
            // Prefer an answer already received, even if Stop also finished.
            tokio::select! {
                biased;
                reply = reply => reply,
                _ = interrupted.wait_for(|id| id.as_ref() == Some(&provider_turn_id)) => {
                    return Err(crate::agent_conversation::steer_unanswered("Codex"));
                }
            }
            .map_err(|lost| {
                if lost.unanswered {
                    crate::agent_conversation::steer_unanswered("Codex")
                } else {
                    provider_client_error(lost.error)
                }
            })
        })
    }

    fn answer_pending<'a>(
        &'a self,
        binding: &'a AgentInteractionBindingV1,
        intent: &'a AgentPendingAnswerIntentV1,
        request: &'a AgentPendingRequestV1,
    ) -> AgentProviderCommandFuture<'a> {
        Box::pin(async move {
            self.exact_binding(binding)?;
            let route = request
                .request
                .payload
                .get("providerRequest")
                .and_then(Value::as_object)
                .ok_or_else(|| {
                    AgentProviderCommandErrorV1::new("answer_invalid", "missing Codex route")
                })?;
            let id = route.get("id").cloned().ok_or_else(|| {
                AgentProviderCommandErrorV1::new("answer_invalid", "missing Codex request id")
            })?;
            let method = route.get("method").and_then(Value::as_str).ok_or_else(|| {
                AgentProviderCommandErrorV1::new("answer_invalid", "missing Codex method")
            })?;
            let params = route.get("params").cloned().unwrap_or_else(|| json!({}));
            let result = pending_response(method, &params, &intent.answer)?;
            let provider_key = provider_request_key(&id);
            let (delivered, delivered_receipt) = watch::channel(false);
            let (confirmed, confirmation) = oneshot::channel();
            {
                let mut routes = self.pending_routes.lock().await;
                let live = routes.get_mut(&provider_key).ok_or_else(|| {
                    AgentProviderCommandErrorV1::new(
                        "answer_stale",
                        "Codex request is not live on this connection",
                    )
                })?;
                if live.request_id != intent.request_id
                    || request.request.request_id != intent.request_id
                    || live.answer.is_some()
                {
                    return Err(AgentProviderCommandErrorV1::new(
                        "answer_stale",
                        "Codex request route does not match this answer",
                    ));
                }
                live.answer = Some(PendingAnswerFlight {
                    delivered: delivered_receipt,
                    confirmed,
                    idempotency_key: intent.idempotency_key.clone(),
                    provider_receipt: result.clone(),
                });
            }
            if let Err(error) = self
                .client
                .respond_with_delivery(id.clone(), Ok(result.clone()), Some(delivered))
                .await
            {
                let mut routes = self.pending_routes.lock().await;
                if routes.get(&provider_key).is_some_and(|route| {
                    route
                        .answer
                        .as_ref()
                        .is_some_and(|answer| answer.idempotency_key == intent.idempotency_key)
                }) {
                    routes.remove(&provider_key);
                }
                return Err(provider_client_error(error));
            }
            // The delivered answer stays on its route. A late
            // serverRequest/resolved commits it exactly as an early one.
            match timeout(PENDING_RESOLUTION_TIMEOUT, confirmation).await {
                Ok(Ok(())) => Ok(result),
                _ => Err(AgentProviderCommandErrorV1::new(
                    "answer_unconfirmed",
                    "Codex did not confirm that the request is no longer pending",
                )),
            }
        })
    }

    fn interrupt_turn<'a>(
        &'a self,
        binding: &'a AgentInteractionBindingV1,
        request: &'a AgentInterruptTurnRequestV1,
    ) -> AgentProviderCommandFuture<'a> {
        Box::pin(async move {
            self.exact_binding(binding)?;
            if !self.replies.ready(request).await {
                self.client.disconnect();
                return Err(AgentProviderCommandErrorV1::new(
                    "turn_not_ready",
                    "Codex turn has no provider id",
                ));
            }
            let active = self.active_turn.lock().await.clone().ok_or_else(|| {
                AgentProviderCommandErrorV1::new("turn_not_active", "Codex has no active turn")
            })?;
            if active.turn_id != request.turn_id
                || active.client_message_id != request.client_message_id
            {
                return Err(AgentProviderCommandErrorV1::new(
                    "stale_turn",
                    "Codex active turn does not match the interrupt",
                ));
            }
            let provider_turn_id = active.provider_turn_id.ok_or_else(|| {
                AgentProviderCommandErrorV1::new("turn_not_ready", "Codex turn has no provider id")
            })?;
            self.compaction.observe(false);
            self.client
                .request_with_timeout(
                    "turn/interrupt",
                    json!({ "threadId": self.thread_id, "turnId": provider_turn_id }),
                    self.client.request_timeout(),
                )
                .await
                .map(|reply| {
                    self.interrupted.send_replace(Some(provider_turn_id));
                    reply.result
                })
                .map_err(provider_client_error)
        })
    }
}
