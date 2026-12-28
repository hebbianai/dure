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
