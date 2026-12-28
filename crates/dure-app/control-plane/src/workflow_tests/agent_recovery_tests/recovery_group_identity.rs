use super::*;
use dure_app::ProviderCredentialProfileStore;

fn write_claude_account(
    home: &Path,
    directory: Option<&str>,
    account_uuid: Option<&str>,
    organization: &str,
    plan: &str,
) {
    let dir = match directory {
        Some(directory) => {
            let accounts_dir = home.join("accounts");
            fs::create_dir_all(&accounts_dir).unwrap();
            let dir = accounts_dir.join(directory);
            if !dir.exists() {
                dure_private_files::create_private_directory(&dir).unwrap();
            }
            dir
        }
        None => {
            fs::create_dir_all(home).unwrap();
            home.to_path_buf()
        }
    };
    let mut oauth = serde_json::Map::new();
    if let Some(account_uuid) = account_uuid {
        oauth.insert("accountUuid".into(), json!(account_uuid));
    }
    oauth.insert("organizationUuid".into(), json!(organization));
    oauth.insert(
        "organizationName".into(),
        json!(format!("Organization {organization}")),
    );
    oauth.insert("organizationType".into(), json!(plan));
    fs::write(
        dir.join(".claude.json"),
        json!({ "oauthAccount": oauth }).to_string(),
    )
    .unwrap();
}

/// A login signed in to the same provider account as a recovery-group member
/// counts as that member — both the provider's own login (`default`) and a
/// separate registered profile folder with its own generation (#4643).
#[tokio::test]
async fn same_provider_account_counts_as_group_member_for_default_and_separate_folder() {
    let provider = ProviderIdV1::new("claude").unwrap();

    // 1. `default` signed in to the same provider account as `acc-a`, while
    //    only `["acc-a", "acc-b"]` is grouped and `acc-c` is listed first.
    let (_root, state, _runtime, agent_id) = recovery_pool_fixture_on(
        "claude",
        None,
        &["acc-c", "acc-a", "acc-b"],
        &[],
        |state, home| {
            logins_signed_in(state, home);
            write_claude_account(home, None, Some("acct-shared-a"), "org-a", "claude_max");
            write_claude_account(
                home,
                Some("claude-acc-a"),
                Some("acct-shared-a"),
                "org-a",
                "claude_max",
            );
            write_claude_account(
                home,
                Some("claude-acc-b"),
                Some("acct-b"),
                "org-b",
                "claude_max",
            );
            write_claude_account(
                home,
                Some("claude-acc-c"),
                Some("acct-c"),
                "org-c",
                "claude_max",
            );
            false
        },
        None,
    )
    .await;
    let policy = state
        .store
        .provider_recovery_policy(&provider)
        .await
        .unwrap()
        .unwrap();
    state
        .store
        .put_provider_recovery_policy(
            &ProviderRecoveryPolicyPutV1 {
                schema_version: 1,
                provider_id: provider.clone(),
                expected_revision: policy.revision,
                idempotency_key: "group-a-b-default-matches-a".into(),
                enabled: true,
                accounts: policy.accounts,
                continue_after_reset: false,
                groups: vec![dure_app::ProviderRecoveryGroupV1 {
                    name: "Client X".into(),
                    accounts: vec!["acc-a".into(), "acc-b".into()],
                }],
                go_on_with: None,
            },
            policy.updated_at_ms,
        )
        .await
        .unwrap();

    crate::agent_recovery::advance(&state, &agent_id)
        .await
        .unwrap();
    let selection = state
        .store
        .agent_runtime_selection(&agent_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        selection.execution_profile.reference_id(),
        Some("acc-b"),
        "default signed in as acc-a must move to group mate acc-b, never outside acc-c"
    );

    // 2. When `acc-b` is off the recovery list, `default` (signed in as
    //    `acc-a`) stays held as `outside_group` with `acc-c` refused and
    //    `acc-b` reported `not_listed` (not listing its own account `acc-a`).
    let (_root2, state2, _runtime2, agent_id2) = recovery_pool_fixture_on(
        "claude",
        None,
        &["acc-c", "acc-a"],
        &[],
        |state, home| {
            logins_signed_in(state, home);
            write_claude_account(home, None, Some("acct-shared-a"), "org-a", "claude_max");
            write_claude_account(
                home,
                Some("claude-acc-a"),
                Some("acct-shared-a"),
                "org-a",
                "claude_max",
            );
            write_claude_account(
                home,
                Some("claude-acc-c"),
                Some("acct-c"),
                "org-c",
                "claude_max",
            );
            false
        },
        None,
    )
    .await;
    let policy2 = state2
        .store
        .provider_recovery_policy(&provider)
        .await
        .unwrap()
        .unwrap();
    state2
        .store
        .put_provider_recovery_policy(
            &ProviderRecoveryPolicyPutV1 {
                schema_version: 1,
                provider_id: provider.clone(),
                expected_revision: policy2.revision,
                idempotency_key: "group-a-b-unlisted-mate".into(),
                enabled: true,
                accounts: policy2.accounts,
                continue_after_reset: false,
                groups: vec![dure_app::ProviderRecoveryGroupV1 {
                    name: "Client X".into(),
                    accounts: vec!["acc-a".into(), "acc-b".into()],
                }],
                go_on_with: None,
            },
            policy2.updated_at_ms,
        )
        .await
        .unwrap();

    assert_eq!(
        crate::agent_recovery::advance(&state2, &agent_id2).await,
        Err("agent_recovery_accounts_exhausted")
    );
    let read = provider_recovery_api::invoke(
        &state2,
        "agent_recovery.read",
        &json!({ "schemaVersion": 1, "agentId": agent_id2 }),
    )
    .await
    .unwrap();
    assert_eq!(read["held"], "outside_group", "{read}");
    assert_eq!(
        read["heldDetail"]["refused"],
        json!([{
            "account": "Shared account acc-c",
            "reason": "Shared account acc-c isn't in a group with default."
        }]),
        "{read}"
    );
    assert_eq!(
        read["heldDetail"]["groupAccounts"],
        json!([{ "accountId": "acc-b", "account": "acc-b", "needs": "not_listed" }]),
        "{read}"
    );

    // 3. A separate registered folder `acc-a2` (distinct generation) signed
    //    in to the same provider account as `acc-a` also counts as inside
    //    `["acc-a", "acc-b"]`: `acc-a2` moves to `acc-b` (never `acc-c`), and
    //    outside `acc-c` cannot move onto `acc-a2`.
    let (_root3, state3, _runtime3, _default_agent) = recovery_pool_fixture_on(
        "claude",
        None,
        &["acc-a2", "acc-c", "acc-a", "acc-b"],
        &[],
        |state, home| {
            logins_signed_in(state, home);
            write_claude_account(
                home,
                Some("claude-acc-a2"),
                Some("acct-shared-a"),
                "org-a",
                "claude_max",
            );
            write_claude_account(
                home,
                Some("claude-acc-a"),
                Some("acct-shared-a"),
                "org-a",
                "claude_max",
            );
            write_claude_account(
                home,
                Some("claude-acc-b"),
                Some("acct-b"),
                "org-b",
                "claude_max",
            );
            write_claude_account(
                home,
                Some("claude-acc-c"),
                Some("acct-c"),
                "org-c",
                "claude_max",
            );
            false
        },
        None,
    )
    .await;
    let registered3 = state3
        .store
        .provider_credential_profiles(&provider)
        .await
        .unwrap();
    let acc_a2 = registered3
        .iter()
        .find(|p| p.reference_id == "acc-a2")
        .unwrap();
    let acc_c = registered3
        .iter()
        .find(|p| p.reference_id == "acc-c")
        .unwrap();
    let policy3 = state3
        .store
        .provider_recovery_policy(&provider)
        .await
        .unwrap()
        .unwrap();
    let listed_for_a2: Vec<_> = policy3
        .accounts
        .iter()
        .filter(|a| a.profile.reference_id != "acc-a2")
        .cloned()
        .collect();
    let updated_policy3 = state3
        .store
        .put_provider_recovery_policy(
            &ProviderRecoveryPolicyPutV1 {
                schema_version: 1,
                provider_id: provider.clone(),
                expected_revision: policy3.revision,
                idempotency_key: "group-a-b-separate-folder".into(),
                enabled: true,
                accounts: listed_for_a2,
                continue_after_reset: false,
                groups: vec![dure_app::ProviderRecoveryGroupV1 {
                    name: "Client X".into(),
                    accounts: vec!["acc-a".into(), "acc-b".into()],
                }],
                go_on_with: None,
            },
            policy3.updated_at_ms,
        )
        .await
        .unwrap();
    let forward_pool = crate::agent_recovery::observe_pool(
        &state3,
        &updated_policy3,
        (&updated_policy3, &acc_a2.execution_profile()),
        None,
        now_ms().unwrap(),
        false,
    )
    .await
    .unwrap();
    assert!(
        forward_pool.set_aside.other_organization.contains(acc_c),
        "separate folder acc-a2 signed in as acc-a must set outside acc-c aside"
    );
    let acc_b = registered3
        .iter()
        .find(|p| p.reference_id == "acc-b")
        .unwrap();
    assert!(
        !forward_pool.set_aside.other_organization.contains(acc_b)
            && !forward_pool.set_aside.unusable.contains(acc_b),
        "separate folder acc-a2 signed in as acc-a must allow group mate acc-b"
    );

    let policy_only_a2 = dure_app::ProviderRecoveryPolicyV1 {
        accounts: vec![ProviderRecoveryAccountV1 {
            profile: acc_a2.clone(),
            name: "Shared account acc-a2".into(),
        }],
        ..updated_policy3
    };
    let reverse_pool = crate::agent_recovery::observe_pool(
        &state3,
        &policy_only_a2,
        (&policy_only_a2, &acc_c.execution_profile()),
        None,
        now_ms().unwrap(),
        false,
    )
    .await
    .unwrap();
    assert!(
        reverse_pool.set_aside.other_organization.contains(acc_a2),
        "outside acc-c must not move onto acc-a2 (same provider account as grouped acc-a)"
    );
}

/// When a login's provider account cannot be known (missing `accountUuid` in
/// the login record), it does not count as inside a recovery group — even if
/// its organization and personal plan are present (#4643).
#[tokio::test]
async fn unknown_provider_account_does_not_count_as_inside_recovery_group() {
    let provider = ProviderIdV1::new("claude").unwrap();
    let (_root, state, _runtime, agent_id) = recovery_pool_fixture_on(
        "claude",
        None,
        &["acc-b"],
        &[],
        |state, home| {
            logins_signed_in(state, home);
            // `default` has no `accountUuid`: its provider account is unknown.
            write_claude_account(home, None, None, "org-a", "claude_max");
            write_claude_account(
                home,
                Some("claude-acc-b"),
                Some("acct-b"),
                "org-b",
                "claude_max",
            );
            false
        },
        None,
    )
    .await;
    // Register `acc-a` with a known accountUuid so the group names a real
    // registered account, while `default` remains unknown.
    let home = state
        .descriptor
        .database_path
        .parent()
        .unwrap()
        .to_path_buf();
    write_claude_account(
        &home,
        Some("claude-acc-a"),
        Some("acct-a"),
        "org-a",
        "claude_max",
    );
    state
        .credential_profiles
        .register(
            provider_credential_profile::RegisterProviderCredentialProfileBodyV1 {
                schema_version: 1,
                provider_id: "claude".into(),
                reference_id: "acc-a".into(),
                profile_directory_name: "claude-acc-a".into(),
            },
        )
        .await
        .unwrap();
    let policy = state
        .store
        .provider_recovery_policy(&provider)
        .await
        .unwrap()
        .unwrap();
    state
        .store
        .put_provider_recovery_policy(
            &ProviderRecoveryPolicyPutV1 {
                schema_version: 1,
                provider_id: provider.clone(),
                expected_revision: policy.revision,
                idempotency_key: "group-a-b-unknown-default".into(),
                enabled: true,
                accounts: policy.accounts,
                continue_after_reset: false,
                groups: vec![dure_app::ProviderRecoveryGroupV1 {
                    name: "Client X".into(),
                    accounts: vec!["acc-a".into(), "acc-b".into()],
                }],
                go_on_with: None,
            },
            policy.updated_at_ms,
        )
        .await
        .unwrap();

    assert_eq!(
        crate::agent_recovery::advance(&state, &agent_id).await,
        Err("agent_recovery_accounts_exhausted")
    );
    let selection = state
        .store
        .agent_runtime_selection(&agent_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        selection.execution_profile,
        AgentExecutionProfileV1::ProviderDefault,
        "default with unknown accountUuid must not move into grouped acc-b"
    );
    let read = provider_recovery_api::invoke(
        &state,
        "agent_recovery.read",
        &json!({ "schemaVersion": 1, "agentId": agent_id }),
    )
    .await
    .unwrap();
    assert_eq!(read["held"], "outside_group", "{read}");
    assert_eq!(
        read["heldDetail"]["refused"],
        json!([{
            "account": "Shared account acc-b",
            "reason": "Shared account acc-b isn't in a group with default."
        }]),
        "{read}"
    );
}

fn write_codex_account(
    home: &Path,
    directory: Option<&str>,
    workspace_id: &str,
    user_id: Option<&str>,
    plan: &str,
) {
    use base64::Engine as _;
    let dir = match directory {
        Some(directory) => {
            let accounts_dir = home.join("accounts");
            fs::create_dir_all(&accounts_dir).unwrap();
            let dir = accounts_dir.join(directory);
            if !dir.exists() {
                dure_private_files::create_private_directory(&dir).unwrap();
            }
            dir
        }
        None => {
            let dir = home.join(".codex");
            fs::create_dir_all(&dir).unwrap();
            dir
        }
    };
    let mut auth_claims = serde_json::Map::new();
    auth_claims.insert("chatgpt_plan_type".into(), json!(plan));
    if let Some(user_id) = user_id {
        auth_claims.insert("chatgpt_user_id".into(), json!(user_id));
    }
    let claims = json!({ "https://api.openai.com/auth": auth_claims });
    let token = format!(
        "header.{}.signature",
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(claims.to_string())
    );
    fs::write(
        dir.join("auth.json"),
        json!({ "tokens": { "account_id": workspace_id, "id_token": token } }).to_string(),
    )
    .unwrap();
}

async fn record_usage_limit_failure(
    state: &Arc<ServiceState>,
    agent_id: &AgentIdV1,
    sequence: u64,
) {
    let binding = state
        .store
        .agent_interaction_for_agent(agent_id)
        .await
        .unwrap()
        .unwrap();
    let service = AgentConversationService::new(Arc::clone(&state.store));
    let failed_at = now_ms().unwrap() + sequence as i64;
    let turn_id = dure_app::AgentTurnIdV1::new(format!("group-limit-turn-{sequence}")).unwrap();
    let client_id =
        dure_app::AgentClientMessageIdV1::new(format!("group-limit-input-{sequence}")).unwrap();
    state
        .store
        .record_agent_turn_intent(
            &AgentStartTurnIntentV1 {
                schema_version: 1,
                interaction_session_id: binding.interaction_session_id.clone(),
                runtime: binding.runtime.clone(),
                turn_id: turn_id.clone(),
                client_message_id: client_id.clone(),
                input: "Continue work".into(),
                requested_at_ms: failed_at,
            },
            None,
        )
        .await
        .unwrap();
    service
        .commit_provider_event(&dure_app::AgentProviderEventCommitV1 {
            schema_version: 1,
            interaction_session_id: binding.interaction_session_id,
            event: dure_app::AgentProviderEventIdentityV1 {
                runtime: binding.runtime,
                sequence,
            },
            source_fingerprint: format!("group-limit-fixture-{sequence}"),
            recorded_at_ms: failed_at,
            mutations: vec![dure_app::AgentTimelineMutationV1::Append {
                item: dure_app::AgentTimelineItemDraftV1 {
                    item_id: dure_app::AgentTimelineItemIdV1::new(format!(
                        "group-limit-failure-{sequence}"
                    ))
                    .unwrap(),
                    turn_id: Some(turn_id),
                    client_message_id: Some(client_id),
                    provider_message_id: None,
                    body: dure_app::AgentTimelineItemBodyV1::Lifecycle {
                        state: dure_app::AgentTimelineLifecycleStateV1::TurnFailed,
                        detail: Some("usage_limit".into()),
                    },
                    created_at_ms: failed_at,
                },
            }],
        })
        .await
        .unwrap();
}

/// One person's Claude `accountUuid` in a personal plan must never count as
/// their company-organization login inside a recovery group: company work on
/// `work-2` stays on `work-2` with `held: "outside_group"` instead of moving
/// onto `personal-1` (#4643).
#[tokio::test]
async fn claude_same_account_different_organization_stays_outside_group() {
    let provider = ProviderIdV1::new("claude").unwrap();
    let (_root, state, _runtime, agent_id) = recovery_pool_fixture_on(
        "claude",
        None,
        &["work-2", "work-1", "personal-1"],
        &[],
        |state, home| {
            logins_signed_in(state, home);
            // Same company org on default so the initial setup move onto
            // `work-2` succeeds before the group policy is applied.
            write_claude_account(
                home,
                None,
                Some("setup-default"),
                "org-company",
                "claude_enterprise",
            );
            write_claude_account(
                home,
                Some("claude-work-1"),
                Some("person-1"),
                "org-company",
                "claude_enterprise",
            );
            write_claude_account(
                home,
                Some("claude-work-2"),
                Some("person-2"),
                "org-company",
                "claude_enterprise",
            );
            // Same `accountUuid` as `work-1`, but on a personal plan / org.
            write_claude_account(
                home,
                Some("claude-personal-1"),
                Some("person-1"),
                "org-personal",
                "claude_max",
            );
            false
        },
        None,
    )
    .await;

    let initial = state
        .store
        .provider_recovery_policy(&provider)
        .await
        .unwrap()
        .unwrap();
    let work_2 = initial
        .accounts
        .iter()
        .find(|a| a.profile.reference_id == "work-2")
        .unwrap()
        .clone();
    let personal_1 = initial
        .accounts
        .iter()
        .find(|a| a.profile.reference_id == "personal-1")
        .unwrap()
        .clone();

    // Move the agent onto `work-2` before applying the group policy.
    let setup_policy = state
        .store
        .put_provider_recovery_policy(
            &ProviderRecoveryPolicyPutV1 {
                schema_version: 1,
                provider_id: provider.clone(),
                expected_revision: initial.revision,
                idempotency_key: "setup-move-to-work-2".into(),
                enabled: true,
                accounts: vec![work_2],
                continue_after_reset: false,
                groups: Vec::new(),
                go_on_with: None,
            },
            initial.updated_at_ms,
        )
        .await
        .unwrap();
    crate::agent_recovery::advance(&state, &agent_id)
        .await
        .unwrap();
    assert_eq!(
        state
            .store
            .agent_runtime_selection(&agent_id)
            .await
            .unwrap()
            .unwrap()
            .execution_profile
            .reference_id(),
        Some("work-2")
    );

    // Group `[work-1, work-2]`, with only `personal-1` on the recovery list.
    state
        .store
        .put_provider_recovery_policy(
            &ProviderRecoveryPolicyPutV1 {
                schema_version: 1,
                provider_id: provider.clone(),
                expected_revision: setup_policy.revision,
                idempotency_key: "group-work-1-work-2-personal-listed".into(),
                enabled: true,
                accounts: vec![personal_1],
                continue_after_reset: false,
                groups: vec![dure_app::ProviderRecoveryGroupV1 {
                    name: "Company".into(),
                    accounts: vec!["work-1".into(), "work-2".into()],
                }],
                go_on_with: None,
            },
            setup_policy.updated_at_ms + 1,
        )
        .await
        .unwrap();
    record_usage_limit_failure(&state, &agent_id, 10).await;

    assert_eq!(
        crate::agent_recovery::advance(&state, &agent_id).await,
        Err("agent_recovery_accounts_exhausted")
    );
    assert_eq!(
        state
            .store
            .agent_runtime_selection(&agent_id)
            .await
            .unwrap()
            .unwrap()
            .execution_profile
            .reference_id(),
        Some("work-2"),
        "company work on work-2 must never move to personal-1 even when accountUuid matches work-1"
    );
    let read = provider_recovery_api::invoke(
        &state,
        "agent_recovery.read",
        &json!({ "schemaVersion": 1, "agentId": agent_id }),
    )
    .await
    .unwrap();
    assert_eq!(read["held"], "outside_group", "{read}");
}

/// Two different Codex users (`chatgpt_user_id`) in one ChatGPT workspace
/// (`tokens.account_id`) must never count as the same account in a recovery
/// group, while the same workspace + user does match and a missing
/// `chatgpt_user_id` stays unknown (#4643).
#[tokio::test]
async fn codex_two_users_in_one_workspace_do_not_share_recovery_group() {
    let provider = ProviderIdV1::new("codex").unwrap();

    // 1. Two users of one workspace (`ws-shared`): `seat-1` is `user-1` and
    //    `outsider` is `user-3`. An agent on `seat-2` (grouped with `seat-1`)
    //    must stay on `seat-2` with `outside_group` rather than moving to
    //    `outsider`.
    let (_root, state, _runtime, agent_id) = recovery_pool_fixture_on(
        "codex",
        None,
        &["seat-2", "seat-1", "outsider"],
        &[],
        |state, home| {
            logins_signed_in(state, home);
            write_codex_account(home, None, "ws-setup", Some("setup-user"), "plus");
            write_codex_account(
                home,
                Some("codex-seat-1"),
                "ws-shared",
                Some("user-1"),
                "team",
            );
            write_codex_account(
                home,
                Some("codex-seat-2"),
                "ws-other",
                Some("user-2"),
                "plus",
            );
            write_codex_account(
                home,
                Some("codex-outsider"),
                "ws-shared",
                Some("user-3"),
                "team",
            );
            false
        },
        None,
    )
    .await;

    let initial = state
        .store
        .provider_recovery_policy(&provider)
        .await
        .unwrap()
        .unwrap();
    let seat_2 = initial
        .accounts
        .iter()
        .find(|a| a.profile.reference_id == "seat-2")
        .unwrap()
        .clone();
    let outsider = initial
        .accounts
        .iter()
        .find(|a| a.profile.reference_id == "outsider")
        .unwrap()
        .clone();

    let setup_policy = state
        .store
        .put_provider_recovery_policy(
            &ProviderRecoveryPolicyPutV1 {
                schema_version: 1,
                provider_id: provider.clone(),
                expected_revision: initial.revision,
                idempotency_key: "setup-move-to-seat-2".into(),
                enabled: true,
                accounts: vec![seat_2],
                continue_after_reset: false,
                groups: Vec::new(),
                go_on_with: None,
            },
            initial.updated_at_ms,
        )
        .await
        .unwrap();
    crate::agent_recovery::advance(&state, &agent_id)
        .await
        .unwrap();
    assert_eq!(
        state
            .store
            .agent_runtime_selection(&agent_id)
            .await
            .unwrap()
            .unwrap()
            .execution_profile
            .reference_id(),
        Some("seat-2")
    );

    state
        .store
        .put_provider_recovery_policy(
            &ProviderRecoveryPolicyPutV1 {
                schema_version: 1,
                provider_id: provider.clone(),
                expected_revision: setup_policy.revision,
                idempotency_key: "group-seat-1-seat-2-outsider-listed".into(),
                enabled: true,
                accounts: vec![outsider],
                continue_after_reset: false,
                groups: vec![dure_app::ProviderRecoveryGroupV1 {
                    name: "Team".into(),
                    accounts: vec!["seat-1".into(), "seat-2".into()],
                }],
                go_on_with: None,
            },
            setup_policy.updated_at_ms + 1,
        )
        .await
        .unwrap();
    record_usage_limit_failure(&state, &agent_id, 10).await;

    assert_eq!(
        crate::agent_recovery::advance(&state, &agent_id).await,
        Err("agent_recovery_accounts_exhausted")
    );
    assert_eq!(
        state
            .store
            .agent_runtime_selection(&agent_id)
            .await
            .unwrap()
            .unwrap()
            .execution_profile
            .reference_id(),
        Some("seat-2"),
        "a different user in seat-1's Codex workspace must not count as inside seat-1's group"
    );
    let read = provider_recovery_api::invoke(
        &state,
        "agent_recovery.read",
        &json!({ "schemaVersion": 1, "agentId": agent_id }),
    )
    .await
    .unwrap();
    assert_eq!(read["held"], "outside_group", "{read}");

    // 2. Same workspace AND same `chatgpt_user_id` on `default` DOES match
    //    `seat-1`, moving `default` to `seat-2` and skipping `outsider`.
    let (_root2, state2, _runtime2, agent_id2) = recovery_pool_fixture_on(
        "codex",
        None,
        &["outsider", "seat-1", "seat-2"],
        &[],
        |state, home| {
            logins_signed_in(state, home);
            write_codex_account(home, None, "ws-shared", Some("user-1"), "team");
            write_codex_account(
                home,
                Some("codex-seat-1"),
                "ws-shared",
                Some("user-1"),
                "team",
            );
            write_codex_account(
                home,
                Some("codex-seat-2"),
                "ws-other",
                Some("user-2"),
                "team",
            );
            write_codex_account(
                home,
                Some("codex-outsider"),
                "ws-outside",
                Some("user-3"),
                "team",
            );
            false
        },
        None,
    )
    .await;
    let policy2 = state2
        .store
        .provider_recovery_policy(&provider)
        .await
        .unwrap()
        .unwrap();
    state2
        .store
        .put_provider_recovery_policy(
            &ProviderRecoveryPolicyPutV1 {
                schema_version: 1,
                provider_id: provider.clone(),
                expected_revision: policy2.revision,
                idempotency_key: "codex-same-workspace-and-user".into(),
                enabled: true,
                accounts: policy2.accounts,
                continue_after_reset: false,
                groups: vec![dure_app::ProviderRecoveryGroupV1 {
                    name: "Team".into(),
                    accounts: vec!["seat-1".into(), "seat-2".into()],
                }],
                go_on_with: None,
            },
            policy2.updated_at_ms,
        )
        .await
        .unwrap();
    crate::agent_recovery::advance(&state2, &agent_id2)
        .await
        .unwrap();
    assert_eq!(
        state2
            .store
            .agent_runtime_selection(&agent_id2)
            .await
            .unwrap()
            .unwrap()
            .execution_profile
            .reference_id(),
        Some("seat-2"),
        "default signed in to the same Codex workspace and user as seat-1 must move to seat-2"
    );

    // 3. Same workspace without `chatgpt_user_id` is unknown and stays
    //    outside the group.
    let (_root3, state3, _runtime3, agent_id3) = recovery_pool_fixture_on(
        "codex",
        None,
        &["seat-1", "seat-2"],
        &[],
        |state, home| {
            logins_signed_in(state, home);
            write_codex_account(home, None, "ws-shared", None, "team");
            write_codex_account(
                home,
                Some("codex-seat-1"),
                "ws-shared",
                Some("user-1"),
                "team",
            );
            write_codex_account(
                home,
                Some("codex-seat-2"),
                "ws-other",
                Some("user-2"),
                "team",
            );
            false
        },
        None,
    )
    .await;
    let policy3 = state3
        .store
        .provider_recovery_policy(&provider)
        .await
        .unwrap()
        .unwrap();
    let seat_2_only: Vec<_> = policy3
        .accounts
        .iter()
        .filter(|a| a.profile.reference_id == "seat-2")
        .cloned()
        .collect();
    state3
        .store
        .put_provider_recovery_policy(
            &ProviderRecoveryPolicyPutV1 {
                schema_version: 1,
                provider_id: provider.clone(),
                expected_revision: policy3.revision,
                idempotency_key: "codex-missing-user-id".into(),
                enabled: true,
                accounts: seat_2_only,
                continue_after_reset: false,
                groups: vec![dure_app::ProviderRecoveryGroupV1 {
                    name: "Team".into(),
                    accounts: vec!["seat-1".into(), "seat-2".into()],
                }],
                go_on_with: None,
            },
            policy3.updated_at_ms,
        )
        .await
        .unwrap();
    assert_eq!(
        crate::agent_recovery::advance(&state3, &agent_id3).await,
        Err("agent_recovery_accounts_exhausted")
    );
    assert_eq!(
        state3
            .store
            .agent_runtime_selection(&agent_id3)
            .await
            .unwrap()
            .unwrap()
            .execution_profile,
        AgentExecutionProfileV1::ProviderDefault,
        "Codex login missing chatgpt_user_id must not count as inside a recovery group"
    );
    let read3 = provider_recovery_api::invoke(
        &state3,
        "agent_recovery.read",
        &json!({ "schemaVersion": 1, "agentId": agent_id3 }),
    )
    .await
    .unwrap();
    assert_eq!(read3["held"], "outside_group", "{read3}");
}
