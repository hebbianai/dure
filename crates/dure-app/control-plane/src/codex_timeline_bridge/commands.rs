use super::*;

impl<S> AgentProviderCommands for CodexTimelineBridge<S>
where
    S: AgentTimelineStore + 'static,
{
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
                *active = Some(ActiveTurn {
                    turn_id: intent.turn_id.clone(),
                    client_message_id: intent.client_message_id.clone(),
                    provider_turn_id: None,
                    limit_resets_at_ms: None,
                });
            }
            let response = self
                .client
                .request(
                    "turn/start",
                    self.settings_for_turn_start()
                        .turn_start_params(&self.thread_id, intent),
                )
                .await;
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
                Err(error) => {
                    if error.code == "request_timeout" {
                        self.start_checks.check(&intent.client_message_id);
                    } else {
                        self.active_turn
                            .lock()
                            .await
                            .take_if(|turn| turn.client_message_id == intent.client_message_id);
                    }
                    Err(provider_client_error(error))
                }
            }
        })
    }

    fn steers(&self) -> bool {
        true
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
            self.client
                .request(
                    "turn/steer",
                    json!({
                        "threadId": self.thread_id,
                        "expectedTurnId": provider_turn_id,
                        "clientUserMessageId": intent.client_message_id,
                        "input": [{ "type": "text", "text": intent.input, "text_elements": [] }],
                    }),
                )
                .await
                .map_err(provider_client_error)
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
            let mut confirmation_guard = PendingConfirmationGuard::new(&self.client);
            if let Err(error) = self
                .client
                .respond_with_delivery(id.clone(), Ok(result.clone()), Some(delivered))
                .await
            {
                if error.code == "response_timeout" {
                    confirmation_guard.disarm();
                    return Err(provider_client_error(error));
                }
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
            let mut confirmation = confirmation;
            match timeout(PENDING_RESOLUTION_TIMEOUT, &mut confirmation).await {
                Ok(Ok(())) => {
                    confirmation_guard.disarm();
                    Ok(result)
                }
                Ok(Err(_)) => Err(AgentProviderCommandErrorV1::new(
                    "answer_unconfirmed",
                    "Codex request confirmation was interrupted",
                )),
                Err(_) => {
                    // The route still owns the answer. A later serverRequest/resolved
                    // can confirm it and must not race a second submission.
                    confirmation_guard.disarm();
                    Err(AgentProviderCommandErrorV1::new(
                        "request_timeout",
                        "Codex did not confirm that the request is no longer pending",
                    ))
                }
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
                // There is no address for an interrupt yet. Stop the provider
                // through the manager's existing connection-loss path.
                self.client.disconnect();
                AgentProviderCommandErrorV1::new("turn_not_ready", "Codex turn has no provider id")
            })?;
            self.client
                .request(
                    "turn/interrupt",
                    json!({ "threadId": self.thread_id, "turnId": provider_turn_id }),
                )
                .await
                .inspect_err(|error| {
                    if error.code == "request_timeout" {
                        self.client.disconnect();
                    }
                })
                .map_err(provider_client_error)
        })
    }
}
