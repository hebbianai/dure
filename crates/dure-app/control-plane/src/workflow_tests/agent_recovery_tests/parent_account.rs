use super::*;

struct Pool {
    _root: TempDir,
    _repo: TempDir,
    state: Arc<ServiceState>,
    runtime: Arc<RecoveryRuntime>,
    accounts: Vec<ProviderRecoveryAccountV1>,
}

impl Pool {
    async fn new() -> Self {
        // Deliberately put the less familiar logins in reverse alphabetical order.
        let accounts = ["west", "east", "shared", "full"];
        let (root, state, runtime, _) = recovery_pool_fixture(&accounts, &[], |_, home| {
            let now = now_ms().unwrap() / 1000;
            let snapshots = accounts.map(|id| {
                json!({
                    "credentialId":id, "capturedAt":now-30, "attemptedAt":now-30, "error":null,
                    "rateLimits":[{"limitId":"codex", "usedPercent":if id == "full" {100} else {20},
                        "resetsAt":now+600}]
                })
            });
            fs::write(
                home.join("codex-usage-snapshots.json"),
                json!({"schemaVersion":1,"snapshots":snapshots}).to_string(),
            )
            .unwrap();
            false
        })
        .await;
        let repo = super::super::child_result_delivery_tests::register_child_project(&state).await;
        let policy = state
            .store
            .provider_recovery_policy(&ProviderIdV1::new("codex").unwrap())
            .await
            .unwrap()
            .unwrap();
        Self {
            _root: root,
            _repo: repo,
            state,
            runtime,
            accounts: policy.accounts,
        }
    }

    async fn start(
        &self,
        key: &str,
        parent: Option<&AgentIdV1>,
        source: usize,
        choice: &str,
    ) -> Value {
        let link = json!({"parentAgent":parent.map(|agent| json!({"agentId":agent}))});
        self.preview(key, link, source, choice).await
    }

    async fn preview(&self, key: &str, link: Value, source: usize, choice: &str) -> Value {
        let mut wire = orchestration_backend_request(&self.state, "start", "", Value::Null);
        wire.operation = crate::agent_start::OPERATION.into();
        wire.expected.required_capabilities = vec![
            crate::agent_start::CAPABILITY.into(),
            "agent_spawn.account_choice.v1".into(),
        ];
        wire.body = json!({"schemaVersion":1,"idempotencyKey":key,"note":"Check the changes",
            "providerId":"codex","place":{"kind":"project","projectId":"child-result-project"},
            "worktree":{"kind":"project_root"},"prepareOnly":true,
            "executionProfile":self.accounts[source].execution_profile(),"accountChoice":choice});
        wire.body
            .as_object_mut()
            .unwrap()
            .extend(link.as_object().unwrap().clone());
        dispatch(&self.state, &wire).await.unwrap()
    }

    async fn chat(
        &self,
        key: &str,
        parent: Option<&AgentIdV1>,
        account: usize,
    ) -> AgentInteractionBindingV1 {
        let plan = self.start(key, parent, account, "fixed").await;
        let id = AgentIdV1::new(plan["receipt"]["plan"]["agentId"].as_str().unwrap()).unwrap();
        let provider = ProviderIdV1::new("codex").unwrap();
        self.state
            .store
            .upsert_agent(&AgentRecordV1 {
                agent_id: id.clone(),
                workspace_id: WorkspaceIdV1::new("workspace-1").unwrap(),
                provider_id: provider.clone(),
                display_name: key.into(),
                created_at_ms: 3,
                updated_at_ms: 3,
            })
            .await
            .unwrap();
        let (_, binding) = initialize_structured_source_as(
            &self.state,
            id,
            provider,
            Some(key),
            None,
            self.accounts[account].execution_profile(),
            key,
        )
        .await;
        self.runtime
            .registry
            .register(binding.clone(), self.runtime.commands.clone())
            .unwrap();
        binding
    }

    async fn fill_others(&self) {
        for account in &self.accounts[..2] {
            self.state
                .store
                .observe_provider_recovery_usage(&dure_app::ProviderRecoveryUsageV1 {
                    profile: account.profile.clone(),
                    used_percent: Some(100.0),
                    observed_at_ms: now_ms().unwrap(),
                })
                .await
                .unwrap();
        }
    }
}

fn chosen(start: &Value) -> &str {
    start["receipt"]["plan"]["request"]["executionProfile"]["reference_id"]
        .as_str()
        .unwrap()
}

#[tokio::test]
async fn start_avoids_the_parent_then_keeps_policy_order_and_replays_after_a_move() {
    let pool = Pool::new().await;
    let lead = pool.chat("lead", None, 2).await;
    let parent = Some(&lead.agent_id);
    let first = pool.start("first", parent, 3, "app_selected").await;
    assert_eq!(chosen(&first), "west");
    switch_to_first_account(&pool.state, &lead.agent_id, "move-lead").await;
    assert_eq!(
        chosen(&pool.start("second", parent, 3, "app_selected").await),
        "shared"
    );
    let replay = pool.start("first", parent, 3, "app_selected").await;
    assert_eq!(chosen(&replay), "west");
    assert_eq!(replay["accountNotice"]["reason"], "planned");
}

#[tokio::test]
async fn start_uses_the_parent_when_only_it_has_room_and_warns() {
    let pool = Pool::new().await;
    let lead = pool.chat("lead", None, 2).await;
    pool.fill_others().await;
    let start = pool
        .start("only", Some(&lead.agent_id), 3, "app_selected")
        .await;
    assert_eq!(chosen(&start), "shared");
    let check = crate::agent_spawn_host_check::read(
        &pool.state,
        &json!({"schemaVersion":1,"operationId":start["receipt"]["operationId"]}),
    )
    .await
    .unwrap();
    assert!(
        check["warnings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|w| w["code"] == "parent_account"),
        "{check}"
    );
}

#[tokio::test]
async fn only_the_direct_parent_matters_and_a_chosen_or_available_login_stays() {
    let pool = Pool::new().await;
    let grand = pool.chat("grand", None, 2).await;
    let parent = Some(&grand.agent_id);
    for choice in ["fixed", "app_selected"] {
        let kept = pool.start(choice, parent, 2, choice).await;
        assert_eq!(chosen(&kept), "shared");
        assert!(kept["accountNotice"].is_null());
    }
    assert_eq!(
        chosen(&pool.start("alone", None, 3, "app_selected").await),
        "shared"
    );
    let remote = json!({"parentClient":{"agentId":grand.agent_id,
        "clientId":super::super::client_outbox_tests::COMPUTER}});
    assert_eq!(
        chosen(&pool.preview("remote", remote, 3, "app_selected").await),
        "shared"
    );
    let lead = pool.chat("lead", parent, 0).await;
    assert_eq!(
        chosen(
            &pool
                .start("child", Some(&lead.agent_id), 3, "app_selected")
                .await
        ),
        "shared"
    );
}

#[tokio::test]
async fn recovery_avoids_the_direct_parent_at_prepare_and_after_reselection() {
    let pool = Pool::new().await;
    let lead = pool.chat("lead", None, 2).await;
    let child = pool.chat("child", Some(&lead.agent_id), 3).await;
    let id = child.agent_id.clone();
    fail_chat(&pool.state, child, None, now_ms().unwrap()).await;
    let attempt = pool
        .state
        .store
        .prepare_agent_recovery(&id, now_ms().unwrap(), None)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(attempt.target().unwrap().profile.reference_id, "west");
    crate::agent_recovery::advance(&pool.state, &id)
        .await
        .unwrap();
    assert_eq!(selected_reference(&pool.state, &id).await, "west");
}

#[tokio::test]
async fn recovery_shares_only_as_a_fallback_and_explains_it_without_changing_the_retry() {
    let pool = Pool::new().await;
    let lead = pool.chat("lead", None, 2).await;
    let child = pool.chat("child", Some(&lead.agent_id), 3).await;
    pool.fill_others().await;
    fail_chat(&pool.state, child.clone(), None, now_ms().unwrap()).await;
    crate::agent_recovery::advance(&pool.state, &child.agent_id)
        .await
        .unwrap();
    assert_eq!(
        selected_reference(&pool.state, &child.agent_id).await,
        "shared"
    );
    assert_eq!(
        pool.runtime.commands.inputs.lock().unwrap()[0].input,
        "Create the requested marketing draft"
    );
    let dure_app::AgentTimelineReadV1::Page { page } = pool
        .state
        .store
        .read_agent_timeline(&dure_app::AgentTimelineReadRequestV1 {
            schema_version: 1,
            interaction_session_id: child.interaction_session_id,
            direction: dure_app::AgentTimelineReadDirectionV1::Tail,
            cursor: None,
            limit: 128,
        })
        .await
        .unwrap()
    else {
        panic!("expected the recovery timeline")
    };
    assert!(page.rows.iter().any(|row| matches!(&row.item.body,
        dure_app::AgentTimelineItemBodyV1::Notice {markdown, ..} if markdown == "Dure used the lead’s account because no other eligible account had room.")));
}

#[tokio::test]
async fn recovery_pin_keeps_a_child_on_its_account() {
    let pool = Pool::new().await;
    let lead = pool.chat("lead", None, 2).await;
    let child = pool.chat("child", Some(&lead.agent_id), 3).await;
    pool.state
        .store
        .put_agent_recovery_pin(&child.agent_id, true, now_ms().unwrap())
        .await
        .unwrap();
    fail_chat(&pool.state, child.clone(), None, now_ms().unwrap()).await;
    assert_eq!(
        crate::agent_recovery::advance(&pool.state, &child.agent_id).await,
        Err("agent_recovery_accounts_exhausted")
    );
    assert_eq!(pool.runtime.opens.load(Ordering::SeqCst), 0);
    assert_eq!(
        selected_reference(&pool.state, &child.agent_id).await,
        "full"
    );
    assert!(recovery_record(&pool.state, &child.agent_id).await.pinned);
}

#[tokio::test]
async fn an_ended_or_unknown_parent_has_no_preference() {
    let pool = Pool::new().await;
    let lead = pool.chat("lead", None, 2).await;
    let parent = Some(&lead.agent_id);
    assert_eq!(
        chosen(&pool.start("before", parent, 3, "app_selected").await),
        "west"
    );
    super::super::child_result_delivery_tests::ChatConversation {
        binding: lead.clone(),
        sequence: 0,
    }
    .stop(&pool.state)
    .await;
    assert_eq!(
        chosen(&pool.start("after", parent, 3, "app_selected").await),
        "shared"
    );
    let unknown = AgentIdV1::new("unknown").unwrap();
    assert_eq!(
        chosen(
            &pool
                .start("unknown", Some(&unknown), 3, "app_selected")
                .await
        ),
        "shared"
    );
}

#[tokio::test]
async fn another_providers_parent_does_not_own_the_same_account_id() {
    let pool = Pool::new().await;
    let lead = AgentIdV1::new("other").unwrap();
    let provider = ProviderIdV1::new("claude").unwrap();
    pool.state
        .store
        .upsert_agent(&AgentRecordV1 {
            agent_id: lead.clone(),
            workspace_id: WorkspaceIdV1::new("workspace-1").unwrap(),
            provider_id: provider.clone(),
            display_name: "Other".into(),
            created_at_ms: 3,
            updated_at_ms: 3,
        })
        .await
        .unwrap();
    initialize_structured_source_as(
        &pool.state,
        lead.clone(),
        provider,
        None,
        None,
        pool.accounts[0].execution_profile(),
        "other",
    )
    .await;
    assert_eq!(
        chosen(&pool.start("child", Some(&lead), 3, "app_selected").await),
        "west"
    );
}

#[tokio::test]
async fn a_recovery_rechecks_the_parents_login_before_switching() {
    let pool = Pool::new().await;
    let lead = pool.chat("lead", None, 2).await;
    let child = pool.chat("child", Some(&lead.agent_id), 3).await;
    fail_chat(&pool.state, child.clone(), None, now_ms().unwrap()).await;
    pool.state
        .store
        .prepare_agent_recovery(&child.agent_id, now_ms().unwrap(), None)
        .await
        .unwrap()
        .unwrap();
    switch_to_first_account(&pool.state, &lead.agent_id, "move-lead").await;
    crate::agent_recovery::advance(&pool.state, &child.agent_id)
        .await
        .unwrap();
    assert_eq!(
        selected_reference(&pool.state, &child.agent_id).await,
        "shared"
    );
}
