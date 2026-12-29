use std::fs;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::{Arc, Mutex};

use dure_app::{
    AgentExecutionProfileV1, PROVIDER_CREDENTIAL_PROFILE_SCHEMA_VERSION_V1,
    ProviderCredentialProfileDirectoryNameV1, ProviderCredentialProfileStore,
    ProviderCredentialProfileV1, ProviderIdV1, ProviderRecoveryAccountV1, ProviderRecoveryPolicyV1,
};
use dure_app_sqlite::SqliteDomainStore;
use tempfile::TempDir;

use super::super::{
    ProviderCredentialLaunchFailureV1, ProviderCredentialProfileErrorV1,
    ProviderCredentialProfileLaunchPreparer, ProviderCredentialProfileRegistry,
    RegisterProviderCredentialProfileBodyV1, marker,
};
use super::*;

const NOW_MS: i64 = 2_000_000_000_000;

fn claude() -> ProviderIdV1 {
    ProviderIdV1::new("claude").unwrap()
}

fn owner_directory_at(path: &Path) {
    dure_private_files::create_private_directory(path).unwrap();
}

fn marker_path(folder: &Path) -> PathBuf {
    folder.join(marker::PROFILE_GENERATION_FILE_NAME.to_str().unwrap())
}

/// A Dure home whose accounts root holds `folders`, and its store.
struct Home {
    _temporary: TempDir,
    path: PathBuf,
    store: Arc<SqliteDomainStore>,
}

impl Home {
    async fn with(folders: &[&str]) -> Self {
        let temporary = tempfile::tempdir().unwrap();
        let path = dunce::canonicalize(temporary.path()).unwrap();
        owner_directory_at(&path.join("accounts"));
        for folder in folders {
            owner_directory_at(&path.join("accounts").join(folder));
        }
        let store = Arc::new(
            SqliteDomainStore::open(path.join("application-state.sqlite3"))
                .await
                .unwrap(),
        );
        Self {
            _temporary: temporary,
            path,
            store,
        }
    }

    fn folder(&self, name: &str) -> PathBuf {
        self.path.join("accounts").join(name)
    }

    fn registry(&self) -> ProviderCredentialProfileRegistry<SqliteDomainStore> {
        ProviderCredentialProfileRegistry::with_launch_preparer(
            self.path.clone(),
            Arc::clone(&self.store),
            Arc::new(Recorded::default()),
        )
    }
}

/// Notes every sign-out and folder removal it is asked for, and prepares
/// nothing.
#[derive(Default)]
struct Recorded(Mutex<Vec<String>>);

impl ProviderCredentialProfileLaunchPreparer for Recorded {
    fn prepare(
        &self,
        _provider_id: &ProviderIdV1,
        _directory: &Path,
    ) -> Result<
        dure_provider_profile::PreparedProviderProfileLaunch,
        ProviderCredentialLaunchFailureV1,
    > {
        Err(ProviderCredentialProfileErrorV1::Unavailable.into())
    }

    fn sign_out_profile_directory<'a>(
        &'a self,
        _provider_id: &'a ProviderIdV1,
        name: &'a ProviderCredentialProfileDirectoryNameV1,
    ) -> Pin<Box<dyn std::future::Future<Output = Option<bool>> + Send + 'a>> {
        self.0
            .lock()
            .unwrap()
            .push(format!("sign out {}", name.as_str()));
        Box::pin(async { Some(true) })
    }

    fn remove_profile_directory(
        &self,
        _provider_id: &ProviderIdV1,
        name: &ProviderCredentialProfileDirectoryNameV1,
    ) -> Result<bool, ProviderCredentialLaunchFailureV1> {
        self.0
            .lock()
            .unwrap()
            .push(format!("remove {}", name.as_str()));
        Ok(true)
    }
}

async fn register(
    registry: &ProviderCredentialProfileRegistry<SqliteDomainStore>,
    reference_id: &str,
    folder: &str,
) -> ProviderCredentialProfileV1 {
    registry
        .register(RegisterProviderCredentialProfileBodyV1 {
            schema_version: PROVIDER_CREDENTIAL_PROFILE_SCHEMA_VERSION_V1,
            provider_id: "claude".into(),
            reference_id: reference_id.into(),
            profile_directory_name: folder.into(),
        })
        .await
        .unwrap()
}

async fn forget(
    registry: &ProviderCredentialProfileRegistry<SqliteDomainStore>,
    reference_id: &str,
) -> ForgottenProviderCredentialProfileV1 {
    registry
        .forget(ForgetProviderCredentialProfileBodyV1 {
            schema_version: PROVIDER_CREDENTIAL_PROFILE_SCHEMA_VERSION_V1,
            provider_id: "claude".into(),
            reference_id: reference_id.into(),
        })
        .await
        .unwrap()
}

/// What an Agent started on `profile` is bound to.
fn bound(profile: &ProviderCredentialProfileV1) -> AgentExecutionProfileV1 {
    AgentExecutionProfileV1::CredentialReference {
        reference_id: profile.reference_id.clone(),
        credential_generation: Some(profile.credential_generation.clone()),
    }
}

/// Why an Agent bound to `profile` finds no account to launch on.
async fn bound_refusal(
    registry: &ProviderCredentialProfileRegistry<SqliteDomainStore>,
    profile: &ProviderCredentialProfileV1,
) -> ProviderCredentialLaunchFailureV1 {
    registry
        .prepare_for_launch_found(&claude(), &bound(profile), AccountLookup::Bound)
        .await
        .err()
        .expect("the bound lookup refuses")
}

#[tokio::test]
async fn forgetting_keeps_the_folder_and_never_signs_out() {
    let home = Home::with(&["claude-work"]).await;
    let preparer = Arc::new(Recorded::default());
    let registry = ProviderCredentialProfileRegistry::with_launch_preparer(
        home.path.clone(),
        Arc::clone(&home.store),
        Arc::clone(&preparer) as Arc<dyn ProviderCredentialProfileLaunchPreparer>,
    );
    register(&registry, "acc-work", "claude-work").await;
    let marker = fs::read_to_string(marker_path(&home.folder("claude-work"))).unwrap();

    assert_eq!(
        forget(&registry, "acc-work").await,
        ForgottenProviderCredentialProfileV1 {
            provider_id: "claude".into(),
            reference_id: "acc-work".into(),
            registered: true,
        }
    );
    assert!(preparer.0.lock().unwrap().is_empty());
    assert_eq!(
        fs::read_to_string(marker_path(&home.folder("claude-work"))).unwrap(),
        marker
    );
    assert!(
        home.store
            .provider_credential_profiles(&claude())
            .await
            .unwrap()
            .is_empty()
    );
    // Forgetting it again forgets nothing and says so.
    assert!(!forget(&registry, "acc-work").await.registered);

    for (schema_version, provider_id, reference_id) in [
        (2, "claude", "acc-work"),
        (1, "", "acc-work"),
        (1, "claude", ""),
        (1, "claude", "acc work"),
    ] {
        assert_eq!(
            registry
                .forget(ForgetProviderCredentialProfileBodyV1 {
                    schema_version,
                    provider_id: provider_id.into(),
                    reference_id: reference_id.into(),
                })
                .await
                .err(),
            Some(ProviderCredentialProfileErrorV1::RequestInvalid),
            "{schema_version} {provider_id} {reference_id}"
        );
    }
}

#[tokio::test]
async fn an_agent_on_a_forgotten_account_resolves_by_its_generation() {
    let home = Home::with(&["claude-work"]).await;
    let registry = home.registry();
    let profile = register(&registry, "acc-work", "claude-work").await;
    forget(&registry, "acc-work").await;

    let resolved = registry
        .resolve_bound(&claude(), &bound(&profile))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(resolved.profile(), &profile);
    assert_eq!(resolved.directory(), home.folder("claude-work"));
    assert_eq!(
        registry.bound_folder(&claude(), &bound(&profile)).await,
        Some(home.folder("claude-work"))
    );
    // An ID alone names no generation to find the folder by, and another
    // generation is no folder's.
    let unclaimed = AgentExecutionProfileV1::CredentialReference {
        reference_id: profile.reference_id.clone(),
        credential_generation: None,
    };
    assert_eq!(
        registry.resolve_bound(&claude(), &unclaimed).await.err(),
        Some(ProviderCredentialProfileErrorV1::StaleGeneration)
    );
    let mut other = profile.clone();
    other.credential_generation = format!("credential-v2-{}", "e".repeat(64));
    assert_eq!(
        bound_refusal(&registry, &other).await.check_code(),
        FORGOTTEN
    );
}

#[tokio::test]
async fn a_forgotten_account_cannot_start_a_new_agent() {
    let home = Home::with(&["claude-work"]).await;
    let registry = home.registry();
    let profile = register(&registry, "acc-work", "claude-work").await;
    forget(&registry, "acc-work").await;

    assert_eq!(
        registry.resolve(&claude(), &bound(&profile)).await.err(),
        Some(ProviderCredentialProfileErrorV1::Unavailable)
    );
    // A Run's check before it takes a workspace, and the preparation a
    // start and a switch's target make, find no registered account.
    let links = registry
        .check_launch_links(&claude(), &bound(&profile))
        .await
        .unwrap_err();
    let prepared = registry
        .prepare_for_launch_with_detail(&claude(), &bound(&profile))
        .await
        .err()
        .unwrap();
    for refusal in [links, prepared] {
        assert_eq!(refusal.error, ProviderCredentialProfileErrorV1::Unavailable);
        assert!(
            refusal
                .detail
                .as_deref()
                .is_some_and(|detail| detail.contains("is not registered on this backend")),
            "{refusal:?}"
        );
        assert_eq!(
            crate::agent_spawn_apply::spawn_preparation_error(&refusal),
            "provider_credential_profile_unavailable"
        );
    }
}

#[tokio::test]
async fn two_folders_with_one_generation_are_refused() {
    let home = Home::with(&["claude-work", "claude-copy"]).await;
    let registry = home.registry();
    let profile = register(&registry, "acc-work", "claude-work").await;
    forget(&registry, "acc-work").await;
    let copy = marker_path(&home.folder("claude-copy"));
    crate::fixture_files::write_private(
        &copy,
        fs::read(marker_path(&home.folder("claude-work"))).unwrap(),
    );

    let refusal = bound_refusal(&registry, &profile).await;
    assert_eq!(refusal.error, ProviderCredentialProfileErrorV1::Unavailable);
    assert_eq!(refusal.check_code(), FORGOTTEN);
    assert_eq!(
        refusal.check_message(),
        Some(
            "claude account acc-work was forgotten on this backend, and more than one account \
             folder here is marked as the one this agent runs on; add the account again, or move \
             the agent to another account"
        )
    );
    assert!(!refusal.detail.as_deref().unwrap().contains("claude-work"));
    assert_eq!(
        registry.bound_folder(&claude(), &bound(&profile)).await,
        None
    );
    // A switch off the account can't tell which folder has its conversation.
    assert_eq!(
        registry
            .forgotten_folder(&claude(), &bound(&profile))
            .await
            .unwrap_err(),
        refusal
    );
}

#[tokio::test]
async fn a_folder_without_the_marker_is_refused() {
    let home = Home::with(&["claude-work"]).await;
    let registry = home.registry();
    let profile = register(&registry, "acc-work", "claude-work").await;
    forget(&registry, "acc-work").await;
    fs::remove_file(marker_path(&home.folder("claude-work"))).unwrap();

    let refusal = bound_refusal(&registry, &profile).await;
    assert_eq!(refusal.error, ProviderCredentialProfileErrorV1::Unavailable);
    assert_eq!(refusal.check_code(), FORGOTTEN);
    assert_eq!(
        refusal.check_message(),
        Some(
            "claude account acc-work was forgotten on this backend, and no account folder here \
             is marked as the one this agent runs on; move the agent to another account, since \
             adding the account again makes it a new login"
        )
    );
    // A start, a switch and a move name the refusal as it is.
    assert!(
        refusal
            .public_check()
            .is_some_and(|check| check.starts_with(FORGOTTEN)),
        "{refusal:?}"
    );
    assert_eq!(
        registry.bound_folder(&claude(), &bound(&profile)).await,
        None
    );
    // A switch off the account takes its conversation as the person's.
    assert_eq!(
        registry
            .forgotten_folder(&claude(), &bound(&profile))
            .await
            .unwrap(),
        None
    );
}

#[cfg(unix)]
#[tokio::test]
async fn a_linked_folder_is_never_found() {
    let home = Home::with(&["claude-work"]).await;
    let registry = home.registry();
    let profile = register(&registry, "acc-work", "claude-work").await;
    forget(&registry, "acc-work").await;

    let elsewhere = home.path.join("elsewhere");
    fs::rename(home.folder("claude-work"), &elsewhere).unwrap();
    std::os::unix::fs::symlink(&elsewhere, home.folder("claude-work")).unwrap();
    assert_eq!(
        bound_refusal(&registry, &profile).await.check_code(),
        FORGOTTEN
    );
    assert_eq!(
        registry.bound_folder(&claude(), &bound(&profile)).await,
        None
    );

    // Nor is a folder other users can open, until it is closed again.
    fs::remove_file(home.folder("claude-work")).unwrap();
    fs::rename(&elsewhere, home.folder("claude-work")).unwrap();
    fs::set_permissions(
        home.folder("claude-work"),
        fs::Permissions::from_mode(0o750),
    )
    .unwrap();
    assert_eq!(
        bound_refusal(&registry, &profile).await.check_code(),
        FORGOTTEN
    );
    fs::set_permissions(
        home.folder("claude-work"),
        fs::Permissions::from_mode(0o700),
    )
    .unwrap();
    assert!(
        registry
            .resolve_bound(&claude(), &bound(&profile))
            .await
            .unwrap()
            .is_some()
    );
}

#[tokio::test]
async fn a_forgotten_policy_account_is_never_a_recovery_target() {
    let home = Home::with(&["claude-work", "claude-home"]).await;
    let registry = home.registry();
    let work = register(&registry, "acc-work", "claude-work").await;
    let home_login = register(&registry, "acc-home", "claude-home").await;
    let policy = ProviderRecoveryPolicyV1 {
        schema_version: 1,
        provider_id: claude(),
        revision: 1,
        enabled: true,
        accounts: [&work, &home_login]
            .into_iter()
            .map(|profile| ProviderRecoveryAccountV1 {
                profile: profile.clone(),
                name: profile.reference_id.clone(),
            })
            .collect(),
        continue_after_reset: false,
        groups: Vec::new(),
        go_on_with: Vec::new(),
        terminals_go_on_with: Vec::new(),
        terminals_go_on_since_ms: None,
        activated_at_ms: Some(1),
        updated_at_ms: 1,
    };
    let observe = async || {
        registry
            .observe_recovery_pool(
                (&policy, &AgentExecutionProfileV1::ProviderDefault),
                None,
                None,
                (&policy, &dure_app::EffectiveAccountSetV1::Unrestricted),
                NOW_MS,
                true,
            )
            .await
            .unwrap()
    };
    assert!(observe().await.set_aside.unusable.is_empty());

    forget(&registry, "acc-work").await;
    let pool = observe().await;
    // The policy still lists the account, which takes no Agent now.
    assert_eq!(pool.set_aside.unusable, vec![work.clone()]);
    assert!(!pool.set_aside.other_organization.contains(&work));
    assert!(pool.usage.iter().all(|usage| usage.profile != work));
}

/// When the recovery policy names groups and registered accounts cannot be
/// read, `observe_recovery_pool` cannot recognize aliases of grouped logins
/// and must fail the look rather than poisoning the attempt (#4643).
#[tokio::test]
async fn unreadable_registered_accounts_fail_the_look_when_groups_exist() {
    let home = Home::with(&["claude-a", "claude-b", "claude-c"]).await;
    let registry = home.registry();
    let acc_a = register(&registry, "acc-a", "claude-a").await;
    let acc_b = register(&registry, "acc-b", "claude-b").await;
    let acc_c = register(&registry, "acc-c", "claude-c").await;
    let policy = ProviderRecoveryPolicyV1 {
        schema_version: 1,
        provider_id: claude(),
        revision: 1,
        enabled: true,
        accounts: [&acc_a, &acc_b, &acc_c]
            .into_iter()
            .map(|profile| ProviderRecoveryAccountV1 {
                profile: profile.clone(),
                name: profile.reference_id.clone(),
            })
            .collect(),
        continue_after_reset: false,
        groups: vec![dure_app::ProviderRecoveryGroupV1 {
            name: "Org X".into(),
            accounts: vec!["acc-a".into(), "acc-b".into()],
        }],
        activated_at_ms: Some(1),
        updated_at_ms: 1,
        go_on_with: Vec::new(),
        terminals_go_on_with: Vec::new(),
        terminals_go_on_since_ms: None,
    };

    let options = sqlx::sqlite::SqliteConnectOptions::new().filename(home.store.database_path());
    let mut conn = <sqlx::SqliteConnection as sqlx::Connection>::connect_with(&options)
        .await
        .unwrap();
    sqlx::query("PRAGMA foreign_keys = OFF")
        .execute(&mut conn)
        .await
        .unwrap();
    sqlx::query("DROP TABLE provider_credential_profiles")
        .execute(&mut conn)
        .await
        .unwrap();
    sqlx::Connection::close(conn).await.unwrap();

    let source_a = AgentExecutionProfileV1::CredentialReference {
        reference_id: acc_a.reference_id.clone(),
        credential_generation: Some(acc_a.credential_generation.clone()),
    };
    assert_eq!(
        registry
            .observe_recovery_pool(
                (&policy, &source_a),
                None,
                None,
                (&policy, &dure_app::EffectiveAccountSetV1::Unrestricted),
                NOW_MS,
                true,
            )
            .await
            .unwrap_err(),
        "agent_recovery_store_failed"
    );
    assert_eq!(
        registry
            .observe_recovery_pool(
                (&policy, &AgentExecutionProfileV1::ProviderDefault),
                None,
                None,
                (&policy, &dure_app::EffectiveAccountSetV1::Unrestricted),
                NOW_MS,
                true,
            )
            .await
            .unwrap_err(),
        "agent_recovery_store_failed"
    );

    let ungrouped_policy = ProviderRecoveryPolicyV1 {
        groups: Vec::new(),
        ..policy
    };
    assert!(
        registry
            .observe_recovery_pool(
                (&ungrouped_policy, &source_a),
                None,
                None,
                (
                    &ungrouped_policy,
                    &dure_app::EffectiveAccountSetV1::Unrestricted,
                ),
                NOW_MS,
                true,
            )
            .await
            .is_ok()
    );
}

/// The lead's condition (3) on #3202: forgetting an account and adding the
/// same one again leaves an Agent on its old generation no worse off than
/// the generation fence leaves it today. The folder's marker keeps its
/// generation, so registering that folder again, under its ID or another,
/// gives it the generation it had and the Agent resolves as if nothing had
/// happened. An ID registered again for another folder gets that folder's
/// generation, and the Agent meets the fence an ID whose login changed meets
/// today: `StaleGeneration`.
#[tokio::test]
async fn forgetting_then_adding_the_account_again_keeps_the_agents_generation() {
    let home = Home::with(&["claude-work", "claude-new"]).await;
    let registry = home.registry();
    let first = register(&registry, "acc-work", "claude-work").await;
    let agent = bound(&first);
    forget(&registry, "acc-work").await;

    let again = register(&registry, "acc-work", "claude-work").await;
    assert_eq!(again, first);
    assert_eq!(
        registry
            .resolve(&claude(), &agent)
            .await
            .unwrap()
            .unwrap()
            .directory(),
        home.folder("claude-work")
    );

    forget(&registry, "acc-work").await;
    let other = register(&registry, "acc-other", "claude-work").await;
    assert_eq!(other.credential_generation, first.credential_generation);
    assert_eq!(
        registry
            .resolve_bound(&claude(), &agent)
            .await
            .unwrap()
            .unwrap()
            .directory(),
        home.folder("claude-work")
    );
    // A new Agent picks the account by its new ID only.
    assert_eq!(
        registry.resolve(&claude(), &agent).await.err(),
        Some(ProviderCredentialProfileErrorV1::Unavailable)
    );

    let moved = register(&registry, "acc-work", "claude-new").await;
    assert_ne!(moved.credential_generation, first.credential_generation);
    for resolved in [
        registry.resolve(&claude(), &agent).await,
        registry.resolve_bound(&claude(), &agent).await,
    ] {
        assert_eq!(
            resolved.err(),
            Some(ProviderCredentialProfileErrorV1::StaleGeneration)
        );
    }
}

/// Forgetting the ID named for a folder that has another ID passes the
/// folder to that one. Registering the folder under its own name again, as
/// `dure accounts register claude --dir claude-work` does, brings the ID
/// back as the folder's own, with the folder's generation, so an Agent
/// started on it resolves again (#3202).
#[tokio::test]
async fn a_folder_named_id_can_be_registered_again_after_its_folder_passed_on() {
    let home = Home::with(&["claude-work"]).await;
    let registry = home.registry();
    let own = register(&registry, "claude-work", "claude-work").await;
    register(&registry, "acc-x", "claude-work").await;
    assert!(forget(&registry, "claude-work").await.registered);

    assert_eq!(register(&registry, "claude-work", "claude-work").await, own);
    assert_eq!(
        home.store
            .provider_credential_profile_for_launch_reference(&claude(), "claude-work")
            .await
            .unwrap()
            .map(|registration| registration.profile.reference_id),
        Some("claude-work".into())
    );
    assert!(
        home.store
            .provider_credential_profile(&claude(), "acc-x")
            .await
            .unwrap()
            .is_some()
    );
    assert_eq!(
        registry
            .resolve(&claude(), &bound(&own))
            .await
            .unwrap()
            .map(|profile| profile.directory().to_path_buf()),
        Some(home.folder("claude-work"))
    );
}
