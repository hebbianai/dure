use dure_app::{
    CURRENT_STORE_SCHEMA_VERSION, DomainStoreErrorV1,
    PROVIDER_CREDENTIAL_PROFILE_SCHEMA_VERSION_V1, ProviderCredentialProfileDirectoryNameV1,
    ProviderCredentialProfileRegistrationV1, ProviderCredentialProfileStore,
    ProviderCredentialProfileV1, ProviderIdV1,
};
use sqlx::{Connection, SqliteConnection};
use tempfile::TempDir;

use super::SqliteDomainStore;
use super::schema::{downgrade_workflow_launch_fixture_to_v31, writable_connect_options};

fn registration() -> ProviderCredentialProfileRegistrationV1 {
    ProviderCredentialProfileRegistrationV1 {
        profile: ProviderCredentialProfileV1 {
            schema_version: PROVIDER_CREDENTIAL_PROFILE_SCHEMA_VERSION_V1,
            provider_id: ProviderIdV1::new("claude").unwrap(),
            reference_id: "acc-profile-a".into(),
            credential_generation: "credential-v1-first".into(),
        },
        profile_directory_name: ProviderCredentialProfileDirectoryNameV1::new(
            &ProviderIdV1::new("claude").unwrap(),
            "claude-work",
        )
        .unwrap(),
        profile_device: 10,
        profile_inode: 20,
    }
}

#[tokio::test]
async fn credential_profile_survives_reopen_and_converges_on_replacement() {
    let temporary = TempDir::new().unwrap();
    let path = temporary.path().join("domain.sqlite");
    let store = SqliteDomainStore::open(&path).await.unwrap();
    let original = registration();
    assert_eq!(
        store
            .register_provider_credential_profile(None, &original)
            .await
            .unwrap(),
        original
    );
    for launch_reference in ["acc-profile-a", "claude-work"] {
        assert_eq!(
            store
                .provider_credential_profile_for_launch_reference(
                    &ProviderIdV1::new("claude").unwrap(),
                    launch_reference,
                )
                .await
                .unwrap(),
            Some(original.clone())
        );
    }
    assert_eq!(
        store
            .register_provider_credential_profile(
                Some(original.profile.credential_generation.as_str()),
                &original,
            )
            .await
            .unwrap(),
        original
    );
    store.close().await;

    let reopened = SqliteDomainStore::open(&path).await.unwrap();
    assert_eq!(
        reopened
            .provider_credential_profile(&ProviderIdV1::new("claude").unwrap(), "acc-profile-a",)
            .await
            .unwrap(),
        Some(original.clone())
    );

    let mut remounted = original.clone();
    remounted.profile_device = 11;
    assert_eq!(
        reopened
            .register_provider_credential_profile(
                Some(original.profile.credential_generation.as_str()),
                &remounted,
            )
            .await
            .unwrap(),
        remounted
    );

    let mut conflicting = remounted.clone();
    conflicting.profile.credential_generation = "credential-v1-conflicting".into();
    assert!(matches!(
        reopened
            .register_provider_credential_profile(
                Some(remounted.profile.credential_generation.as_str()),
                &conflicting,
            )
            .await,
        Err(DomainStoreErrorV1::IdentityConflict { .. })
    ));

    let mut replacement = remounted.clone();
    replacement.profile.credential_generation = "credential-v1-replacement".into();
    replacement.profile_inode = 21;
    assert_eq!(
        reopened
            .register_provider_credential_profile(
                Some(remounted.profile.credential_generation.as_str()),
                &replacement,
            )
            .await
            .unwrap(),
        replacement
    );

    let mut stale_replacement = remounted.clone();
    stale_replacement.profile.credential_generation = "credential-v1-stale-writer".into();
    stale_replacement.profile_inode = 22;
    assert!(matches!(
        reopened
            .register_provider_credential_profile(
                Some(remounted.profile.credential_generation.as_str()),
                &stale_replacement,
            )
            .await,
        Err(DomainStoreErrorV1::IdentityConflict { .. })
    ));
    assert_eq!(
        reopened
            .provider_credential_profile(&ProviderIdV1::new("claude").unwrap(), "acc-profile-a",)
            .await
            .unwrap(),
        Some(replacement.clone())
    );

    let mut remapped = replacement.clone();
    remapped.profile_directory_name = ProviderCredentialProfileDirectoryNameV1::new(
        &remapped.profile.provider_id,
        "claude-personal",
    )
    .unwrap();
    assert!(matches!(
        reopened
            .register_provider_credential_profile(
                Some(replacement.profile.credential_generation.as_str()),
                &remapped,
            )
            .await,
        Err(DomainStoreErrorV1::IdentityConflict { .. })
    ));
}

#[tokio::test]
async fn schema_50_migration_preserves_profile_and_admits_client_alias() {
    let temporary = TempDir::new().unwrap();
    let path = temporary.path().join("domain.sqlite");
    let store = SqliteDomainStore::open(&path).await.unwrap();
    let original = registration();
    store
        .register_provider_credential_profile(None, &original)
        .await
        .unwrap();
    sqlx::query("DROP TABLE provider_credential_profile_aliases")
        .execute(&store.pool)
        .await
        .unwrap();
    sqlx::query("UPDATE store_metadata SET schema_version = 50 WHERE singleton = 1")
        .execute(&store.pool)
        .await
        .unwrap();
    store.close().await;
    let migrated = SqliteDomainStore::open(&path).await.unwrap();
    assert_eq!(
        migrated.schema_info.schema_version,
        CURRENT_STORE_SCHEMA_VERSION
    );
    assert_eq!(
        migrated
            .provider_credential_profile(
                &original.profile.provider_id,
                &original.profile.reference_id
            )
            .await
            .unwrap(),
        Some(original.clone())
    );
    let mut alias = original.clone();
    alias.profile.reference_id = "acc-migrated-client".into();
    migrated
        .register_provider_credential_profile(None, &alias)
        .await
        .unwrap();
    assert_eq!(
        migrated
            .provider_credential_profiles(&original.profile.provider_id)
            .await
            .unwrap()
            .len(),
        2
    );
    let owners: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM provider_credential_profiles")
        .fetch_one(&migrated.pool)
        .await
        .unwrap();
    assert_eq!(owners, 1);
}

#[tokio::test]
async fn credential_alias_retains_canonical_identity_and_rejects_remapping() {
    let temporary = TempDir::new().unwrap();
    let path = temporary.path().join("domain.sqlite");
    let store = SqliteDomainStore::open(&path).await.unwrap();
    let original = registration();
    store
        .register_provider_credential_profile(None, &original)
        .await
        .unwrap();
    let mut alias = original.clone();
    alias.profile.reference_id = "acc-other-client".into();
    assert_eq!(
        store
            .register_provider_credential_profile(None, &alias)
            .await
            .unwrap(),
        alias
    );
    assert_eq!(
        store
            .provider_credential_profile_for_launch_reference(
                &original.profile.provider_id,
                "claude-work"
            )
            .await
            .unwrap(),
        Some(original.clone())
    );
    assert_eq!(
        store
            .provider_credential_profile_for_launch_reference(
                &original.profile.provider_id,
                &alias.profile.reference_id
            )
            .await
            .unwrap(),
        Some(alias.clone())
    );
    let mut remapped = alias.clone();
    remapped.profile_directory_name = ProviderCredentialProfileDirectoryNameV1::new(
        &original.profile.provider_id,
        "claude-different",
    )
    .unwrap();
    assert!(matches!(
        store
            .register_provider_credential_profile(
                Some(&alias.profile.credential_generation),
                &remapped
            )
            .await,
        Err(DomainStoreErrorV1::IdentityConflict { .. })
    ));
    let mut stale_alias = original.clone();
    stale_alias.profile.reference_id = "acc-stale-client".into();
    stale_alias.profile.credential_generation = "credential-v1-stale".into();
    assert!(matches!(
        store
            .register_provider_credential_profile(None, &stale_alias)
            .await,
        Err(DomainStoreErrorV1::IdentityConflict { .. })
    ));
    store.close().await;
    let reopened = SqliteDomainStore::open(&path).await.unwrap();
    assert_eq!(
        reopened
            .provider_credential_profile(&original.profile.provider_id, &alias.profile.reference_id)
            .await
            .unwrap(),
        Some(alias)
    );
    assert_eq!(
        reopened
            .provider_credential_profile(
                &original.profile.provider_id,
                &original.profile.reference_id
            )
            .await
            .unwrap(),
        Some(original)
    );
}

#[tokio::test]
async fn credential_alias_keeps_public_and_directory_namespaces_unambiguous() {
    let temporary = TempDir::new().unwrap();
    let store = SqliteDomainStore::open(temporary.path().join("domain.sqlite"))
        .await
        .unwrap();
    let mut original = registration();
    original.profile.reference_id = original.profile_directory_name.as_str().into();
    store
        .register_provider_credential_profile(None, &original)
        .await
        .unwrap();
    let mut alias = original.clone();
    alias.profile.reference_id = "claude-client-reference".into();
    store
        .register_provider_credential_profile(None, &alias)
        .await
        .unwrap();
    // A legacy canonical reference equal to its own directory remains usable.
    store
        .register_provider_credential_profile(
            Some(&original.profile.credential_generation),
            &original,
        )
        .await
        .unwrap();
    assert_eq!(
        store
            .provider_credential_profile_for_launch_reference(
                &original.profile.provider_id,
                "claude-work"
            )
            .await
            .unwrap(),
        Some(original.clone())
    );
    let mut collision = original.clone();
    collision.profile.reference_id = "acc-new-profile".into();
    collision.profile_directory_name = ProviderCredentialProfileDirectoryNameV1::new(
        &original.profile.provider_id,
        "claude-client-reference",
    )
    .unwrap();
    assert!(matches!(
        store
            .register_provider_credential_profile(None, &collision)
            .await,
        Err(DomainStoreErrorV1::IdentityConflict { .. })
    ));
    let mut remapped = original.clone();
    remapped.profile.reference_id = alias.profile.reference_id.clone();
    remapped.profile_directory_name = ProviderCredentialProfileDirectoryNameV1::new(
        &original.profile.provider_id,
        "claude-other",
    )
    .unwrap();
    assert!(matches!(
        store
            .register_provider_credential_profile(
                Some(&alias.profile.credential_generation),
                &remapped
            )
            .await,
        Err(DomainStoreErrorV1::IdentityConflict { .. })
    ));
}

#[tokio::test]
async fn credential_launch_reference_rejects_new_and_legacy_alias_collisions() {
    let temporary = TempDir::new().unwrap();
    let store = SqliteDomainStore::open(temporary.path().join("domain.sqlite"))
        .await
        .unwrap();
    let original = registration();
    store
        .register_provider_credential_profile(None, &original)
        .await
        .unwrap();
    let mut collision = original.clone();
    collision.profile.reference_id = "claude-work".into();
    collision.profile.credential_generation = "credential-v1-collision".into();
    collision.profile_directory_name = ProviderCredentialProfileDirectoryNameV1::new(
        &collision.profile.provider_id,
        "claude-collision",
    )
    .unwrap();
    collision.profile_inode = 21;
    assert!(matches!(
        store
            .register_provider_credential_profile(None, &collision)
            .await,
        Err(DomainStoreErrorV1::IdentityConflict { .. })
    ));
    sqlx::query(
        r#"
        INSERT INTO provider_credential_profiles (
            schema_version, provider_id, reference_id, profile_directory_name,
            credential_generation, profile_device, profile_inode
        ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
        "#,
    )
    .bind(i64::from(collision.profile.schema_version))
    .bind(collision.profile.provider_id.as_str())
    .bind(&collision.profile.reference_id)
    .bind(collision.profile_directory_name.as_str())
    .bind(&collision.profile.credential_generation)
    .bind(collision.profile_device.to_string())
    .bind(collision.profile_inode.to_string())
    .execute(&store.pool)
    .await
    .unwrap();

    assert!(matches!(
        store
            .provider_credential_profile_for_launch_reference(
                &ProviderIdV1::new("claude").unwrap(),
                "claude-work",
            )
            .await,
        Err(DomainStoreErrorV1::IdentityConflict { .. })
    ));
}

#[tokio::test]
async fn schema_23_migrates_additively_to_credential_profiles() {
    let temporary = TempDir::new().unwrap();
    let path = temporary.path().join("domain.sqlite");
    let store = SqliteDomainStore::open(&path).await.unwrap();
    store.close().await;

    let mut connection = SqliteConnection::connect_with(&writable_connect_options(&path))
        .await
        .unwrap();
    sqlx::query("DROP TABLE provider_credential_profiles")
        .execute(&mut connection)
        .await
        .unwrap();
    downgrade_workflow_launch_fixture_to_v31(&mut connection)
        .await
        .unwrap();
    crate::migration_test_support::remove_post_v32_dispatch_stop_storage(&mut connection).await;
    sqlx::query(
        "UPDATE store_metadata SET schema_version = 23, min_reader_version = 1, min_writer_version = 1 WHERE singleton = 1",
    )
    .execute(&mut connection)
    .await
    .unwrap();
    connection.close().await.unwrap();

    let migrated = SqliteDomainStore::open(&path).await.unwrap();
    assert_eq!(
        migrated.schema_info.schema_version,
        CURRENT_STORE_SCHEMA_VERSION
    );
    migrated
        .register_provider_credential_profile(None, &registration())
        .await
        .unwrap();
}

#[tokio::test]
async fn unregistering_a_directory_forgets_it_with_its_aliases_and_nothing_else() {
    let temporary = TempDir::new().unwrap();
    let store = SqliteDomainStore::open(&temporary.path().join("domain.sqlite"))
        .await
        .unwrap();
    let original = registration();
    let provider_id = original.profile.provider_id.clone();
    store
        .register_provider_credential_profile(None, &original)
        .await
        .unwrap();
    let mut alias = original.clone();
    alias.profile.reference_id = "acc-other-client".into();
    store
        .register_provider_credential_profile(None, &alias)
        .await
        .unwrap();
    let mut other = registration();
    other.profile.reference_id = "acc-profile-b".into();
    other.profile_directory_name =
        ProviderCredentialProfileDirectoryNameV1::new(&provider_id, "claude-home").unwrap();
    other.profile_inode = 21;
    store
        .register_provider_credential_profile(None, &other)
        .await
        .unwrap();

    assert_eq!(
        store
            .unregister_provider_credential_profile_directory(
                &provider_id,
                &original.profile_directory_name
            )
            .await
            .unwrap(),
        2
    );
    let left = store
        .provider_credential_profiles(&provider_id)
        .await
        .unwrap();
    assert_eq!(left, vec![other.profile.clone()]);
    for reference in ["acc-profile-a", "acc-other-client", "claude-work"] {
        assert_eq!(
            store
                .provider_credential_profile_for_launch_reference(&provider_id, reference)
                .await
                .unwrap(),
            None,
            "{reference}"
        );
    }
    // Forgetting it again changes nothing, and the folder can be registered anew.
    assert_eq!(
        store
            .unregister_provider_credential_profile_directory(
                &provider_id,
                &original.profile_directory_name
            )
            .await
            .unwrap(),
        0
    );
    store
        .register_provider_credential_profile(None, &original)
        .await
        .unwrap();
}

/// The store with `claude-work` registered under its own ID `acc-profile-a`
/// and the aliases `others`, named "Work".
async fn named_login_with(others: &[&str]) -> (TempDir, SqliteDomainStore) {
    let temporary = TempDir::new().unwrap();
    let store = SqliteDomainStore::open(&temporary.path().join("domain.sqlite"))
        .await
        .unwrap();
    let original = registration();
    store
        .register_provider_credential_profile(None, &original)
        .await
        .unwrap();
    for other in others {
        let mut alias = original.clone();
        alias.profile.reference_id = (*other).into();
        store
            .register_provider_credential_profile(None, &alias)
            .await
            .unwrap();
    }
    store
        .rename_provider_account(
            &original.profile.provider_id,
            "acc-profile-a",
            &dure_app::ProviderAccountNameInputV1::new("Work").unwrap(),
        )
        .await
        .unwrap();
    (temporary, store)
}

async fn canonical_ids(store: &SqliteDomainStore) -> Vec<String> {
    sqlx::query_scalar(
        "SELECT reference_id FROM provider_credential_profiles ORDER BY reference_id",
    )
    .fetch_all(&store.pool)
    .await
    .unwrap()
}

async fn names(store: &SqliteDomainStore) -> Vec<String> {
    store
        .provider_account_names(&registration().profile.provider_id)
        .await
        .unwrap()
        .into_iter()
        .map(|name| name.name)
        .collect()
}

#[tokio::test]
async fn forgetting_an_alias_keeps_the_folder_under_its_other_ids() {
    let (_temporary, store) = named_login_with(&["acc-other-client"]).await;
    let original = registration();
    let provider_id = &original.profile.provider_id;
    assert!(
        store
            .forget_provider_credential_profile_reference(provider_id, "acc-other-client")
            .await
            .unwrap()
    );
    assert_eq!(
        store
            .provider_credential_profile(provider_id, "acc-other-client")
            .await
            .unwrap(),
        None
    );
    assert_eq!(
        store
            .provider_credential_profile_for_launch_reference(provider_id, "claude-work")
            .await
            .unwrap(),
        Some(original.clone())
    );
    assert_eq!(
        store
            .provider_credential_profiles(provider_id)
            .await
            .unwrap(),
        vec![original.profile.clone()]
    );
    assert_eq!(names(&store).await, ["Work"]);
}

#[tokio::test]
async fn forgetting_the_canonical_id_hands_the_folder_to_the_next_id_with_its_generation_and_name()
{
    let (_temporary, store) = named_login_with(&["acc-zeta-client", "acc-beta-client"]).await;
    let original = registration();
    let provider_id = &original.profile.provider_id;
    assert!(
        store
            .forget_provider_credential_profile_reference(provider_id, "acc-profile-a")
            .await
            .unwrap()
    );
    assert_eq!(
        store
            .provider_credential_profile(provider_id, "acc-profile-a")
            .await
            .unwrap(),
        None
    );
    // The lowest other ID owns the folder now; the rest name it.
    assert_eq!(canonical_ids(&store).await, ["acc-beta-client"]);
    for reference_id in ["acc-beta-client", "acc-zeta-client"] {
        let mut expected = original.clone();
        expected.profile.reference_id = reference_id.into();
        assert_eq!(
            store
                .provider_credential_profile(provider_id, reference_id)
                .await
                .unwrap(),
            Some(expected),
            "{reference_id}"
        );
    }
    let mut heir = original.clone();
    heir.profile.reference_id = "acc-beta-client".into();
    assert_eq!(
        store
            .provider_credential_profile_for_launch_reference(provider_id, "claude-work")
            .await
            .unwrap(),
        Some(heir.clone())
    );
    assert_eq!(names(&store).await, ["Work"]);
    // The forgotten ID registers again as another ID of the same login.
    store
        .register_provider_credential_profile(None, &original)
        .await
        .unwrap();
    assert_eq!(canonical_ids(&store).await, ["acc-beta-client"]);
    assert_eq!(
        store
            .provider_credential_profile_for_launch_reference(provider_id, "claude-work")
            .await
            .unwrap(),
        Some(heir)
    );
}

#[tokio::test]
async fn forgetting_the_last_id_drops_the_folder_and_its_name() {
    let (_temporary, store) = named_login_with(&[]).await;
    let original = registration();
    let provider_id = &original.profile.provider_id;
    assert!(
        store
            .forget_provider_credential_profile_reference(provider_id, "acc-profile-a")
            .await
            .unwrap()
    );
    assert!(canonical_ids(&store).await.is_empty());
    assert!(names(&store).await.is_empty());
    assert_eq!(
        store
            .provider_credential_profile_for_launch_reference(provider_id, "claude-work")
            .await
            .unwrap(),
        None
    );
    // Forgetting it again finds nothing, and the folder can be registered anew.
    assert!(
        !store
            .forget_provider_credential_profile_reference(provider_id, "acc-profile-a")
            .await
            .unwrap()
    );
    store
        .register_provider_credential_profile(None, &original)
        .await
        .unwrap();
}

#[tokio::test]
async fn forgetting_an_unknown_id_or_a_folder_name_changes_nothing() {
    let (_temporary, store) = named_login_with(&["acc-other-client"]).await;
    let original = registration();
    let provider_id = &original.profile.provider_id;
    let before = store
        .provider_credential_profiles(provider_id)
        .await
        .unwrap();
    for (provider_id, reference_id) in [
        (provider_id.clone(), "acc-unknown"),
        // The folder name selects the login as a launch reference, but it
        // is no ID of it.
        (provider_id.clone(), "claude-work"),
        (ProviderIdV1::new("codex").unwrap(), "acc-profile-a"),
    ] {
        assert!(
            !store
                .forget_provider_credential_profile_reference(&provider_id, reference_id)
                .await
                .unwrap(),
            "{reference_id}"
        );
    }
    assert_eq!(
        store
            .provider_credential_profiles(provider_id)
            .await
            .unwrap(),
        before
    );
    assert_eq!(canonical_ids(&store).await, ["acc-profile-a"]);
    assert_eq!(names(&store).await, ["Work"]);
}

/// The ID named for its folder, forgotten while the folder passed to another
/// of its IDs, registers again as the folder's own ID; the other one stays
/// an alias, and the folder keeps its generation, device, inode and name
/// (#3202). Another generation is another login, which it can't take.
#[tokio::test]
async fn a_folder_named_id_registered_again_owns_its_folder_again() {
    let temporary = TempDir::new().unwrap();
    let store = SqliteDomainStore::open(&temporary.path().join("domain.sqlite"))
        .await
        .unwrap();
    let mut own = registration();
    own.profile.reference_id = own.profile_directory_name.as_str().into();
    let provider_id = own.profile.provider_id.clone();
    let mut alias = own.clone();
    alias.profile.reference_id = "acc-x".into();
    for registration in [&own, &alias] {
        store
            .register_provider_credential_profile(None, registration)
            .await
            .unwrap();
    }
    store
        .rename_provider_account(
            &provider_id,
            "claude-work",
            &dure_app::ProviderAccountNameInputV1::new("Work").unwrap(),
        )
        .await
        .unwrap();
    assert!(
        store
            .forget_provider_credential_profile_reference(&provider_id, "claude-work")
            .await
            .unwrap()
    );
    assert_eq!(canonical_ids(&store).await, ["acc-x"]);

    assert_eq!(
        store
            .register_provider_credential_profile(None, &own)
            .await
            .unwrap(),
        own
    );
    assert_eq!(canonical_ids(&store).await, ["claude-work"]);
    assert_eq!(
        store
            .provider_credential_profile_for_launch_reference(&provider_id, "claude-work")
            .await
            .unwrap(),
        Some(own.clone())
    );
    assert_eq!(
        store
            .provider_credential_profile(&provider_id, "acc-x")
            .await
            .unwrap(),
        Some(alias)
    );
    assert_eq!(names(&store).await, ["Work"]);

    assert!(
        store
            .forget_provider_credential_profile_reference(&provider_id, "claude-work")
            .await
            .unwrap()
    );
    let mut another_login = own.clone();
    another_login.profile.credential_generation = "credential-v1-another".into();
    assert!(matches!(
        store
            .register_provider_credential_profile(None, &another_login)
            .await,
        Err(DomainStoreErrorV1::IdentityConflict { .. })
    ));
    assert_eq!(canonical_ids(&store).await, ["acc-x"]);
}

/// `registration()`'s login moved to `folder`, under the own ID `own`.
fn login_at(
    folder: &str,
    own: &str,
    generation: &str,
    inode: u64,
) -> ProviderCredentialProfileRegistrationV1 {
    let mut login = registration();
    login.profile.reference_id = own.into();
    login.profile.credential_generation = generation.into();
    login.profile_directory_name =
        ProviderCredentialProfileDirectoryNameV1::new(&login.profile.provider_id, folder).unwrap();
    login.profile_inode = inode;
    login
}

const READ_AT_MS: i64 = 2_000_000_000_000;

/// What the store says of the login registered under one of its IDs: its
/// name; whether the recovery policy lists it, and groups it, under an ID it
/// still has; whether an app selected it; whether a sign-out report sets it
/// aside; and whether recovery, ranking the policy's accounts by their usage
/// readings, moves an Agent onto it.
#[derive(Debug, PartialEq)]
struct LoginReading {
    name: Option<String>,
    listed: bool,
    grouped: bool,
    selected: bool,
    signed_out: bool,
    chosen: bool,
}

async fn reading(store: &SqliteDomainStore, reference_id: &str) -> LoginReading {
    let provider_id = registration().profile.provider_id;
    let generation_of = async |id: &str| {
        store
            .provider_credential_profile(&provider_id, id)
            .await
            .unwrap()
            .map(|registration| registration.profile.credential_generation)
    };
    let generation = generation_of(reference_id).await.expect(reference_id);
    let its = async |ids: Vec<String>| {
        for id in ids {
            if generation_of(&id).await.as_ref() == Some(&generation) {
                return true;
            }
        }
        false
    };
    let policy = dure_app::ProviderRecoveryStore::provider_recovery_policy(store, &provider_id)
        .await
        .unwrap()
        .unwrap();
    let listed = its(policy
        .accounts
        .iter()
        .filter(|account| account.profile.credential_generation == generation)
        .map(|account| account.profile.reference_id.clone())
        .collect())
    .await;
    let grouped = its(policy
        .groups
        .iter()
        .flat_map(|group| group.accounts.clone())
        .collect())
    .await;
    let selected = its(store
        .app_selected_accounts(&provider_id)
        .await
        .unwrap()
        .into_iter()
        .map(|selection| selection.reference_id)
        .collect())
    .await;
    let signed_out =
        dure_app::ProviderRecoveryStore::provider_recovery_signed_out(store, &provider_id)
            .await
            .unwrap()
            .iter()
            .any(|login| login.profile.credential_generation == generation);
    let mut connection = store.pool.acquire().await.unwrap();
    let source = super::provider_credential_profiles::RegisteredLogin::read_on(
        &mut connection,
        &provider_id,
        &dure_app::AgentExecutionProfileV1::ProviderDefault,
    )
    .await
    .unwrap();
    let chosen = super::provider_recovery_usage::select_on(
        &mut connection,
        &policy.accounts,
        &source,
        &[],
        READ_AT_MS,
    )
    .await
    .unwrap()
    .is_some_and(|account| account.profile.credential_generation == generation);
    LoginReading {
        name: store
            .provider_account_names(&provider_id)
            .await
            .unwrap()
            .into_iter()
            .find(|name| name.credential_generation == generation)
            .map(|name| name.name),
        listed,
        grouped,
        selected,
        signed_out,
        chosen,
    }
}

/// The Dure lead's condition on #3495 (#3202): a login's name, its usage and
/// the recovery policy, a sign-out that sets it aside included, read the
/// same through every ID it has left after its own ID hands the folder on,
/// and again after the folder-named ID takes the folder back. Work is ranked
/// by its usage reading (40% against Home's 60%), and Out, the least used,
/// is set aside by a sign-out reported under its other ID.
#[tokio::test]
async fn name_usage_and_policy_read_the_same_through_every_id_left() {
    let temporary = TempDir::new().unwrap();
    let store = SqliteDomainStore::open(&temporary.path().join("domain.sqlite"))
        .await
        .unwrap();
    let provider_id = registration().profile.provider_id;
    let work = registration();
    let out = login_at("claude-out", "acc-out", "credential-v1-out", 21);
    let home = login_at("claude-home", "acc-home", "credential-v1-home", 22);
    for (login, others, name) in [
        (&work, &["acc-beta-client", "acc-zeta-client"][..], "Work"),
        (&out, &["acc-out-client"][..], "Out"),
        (&home, &[][..], "Home"),
    ] {
        store
            .register_provider_credential_profile(None, login)
            .await
            .unwrap();
        for other in others {
            let mut alias = login.clone();
            alias.profile.reference_id = (*other).into();
            store
                .register_provider_credential_profile(None, &alias)
                .await
                .unwrap();
        }
        store
            .rename_provider_account(
                &provider_id,
                &login.profile.reference_id,
                &dure_app::ProviderAccountNameInputV1::new(name).unwrap(),
            )
            .await
            .unwrap();
    }
    for (login, used_percent) in [(&work, 40.0), (&out, 10.0), (&home, 60.0)] {
        dure_app::ProviderRecoveryStore::observe_provider_recovery_usage(
            &store,
            &dure_app::ProviderRecoveryUsageV1 {
                profile: login.profile.clone(),
                used_percent: Some(used_percent),
                observed_at_ms: READ_AT_MS - 60_000,
            },
        )
        .await
        .unwrap();
    }
    {
        let mut connection = store.pool.acquire().await.unwrap();
        let signed_out = super::provider_credential_profiles::RegisteredLogin::read_on(
            &mut connection,
            &provider_id,
            &dure_app::AgentExecutionProfileV1::CredentialReference {
                reference_id: "acc-out-client".into(),
                credential_generation: None,
            },
        )
        .await
        .unwrap();
        super::provider_recovery_usage::report_on(
            &mut connection,
            &provider_id,
            &signed_out,
            dure_app::AccountRecoveryCauseV1::SignedOut,
            READ_AT_MS - 30_000,
        )
        .await
        .unwrap();
    }
    let policy = dure_app::ProviderRecoveryStore::put_provider_recovery_policy(
        &store,
        &dure_app::ProviderRecoveryPolicyPutV1 {
            schema_version: 1,
            provider_id: provider_id.clone(),
            expected_revision: 0,
            idempotency_key: "policy-1".into(),
            enabled: true,
            accounts: [&work, &out, &home]
                .into_iter()
                .map(|login| dure_app::ProviderRecoveryAccountV1 {
                    profile: login.profile.clone(),
                    name: login.profile.reference_id.clone(),
                })
                .collect(),
            continue_after_reset: false,
            groups: vec![dure_app::ProviderRecoveryGroupV1 {
                name: "Team".into(),
                accounts: vec!["acc-profile-a".into(), "acc-out".into()],
            }],
            go_on_with: None,
            terminals_go_on_with: None,
        },
        READ_AT_MS - 90_000,
    )
    .await
    .unwrap();
    store
        .put_app_selected_accounts(&dure_app::AppSelectedAccountsV1 {
            schema_version: 1,
            app_channel: "stable".into(),
            accounts: [(provider_id.clone(), "acc-profile-a".into())].into(),
        })
        .await
        .unwrap();

    let read_work = reading(&store, "acc-profile-a").await;
    let read_out = reading(&store, "acc-out").await;
    assert_eq!(
        read_work,
        LoginReading {
            name: Some("Work".into()),
            listed: true,
            grouped: true,
            selected: true,
            signed_out: false,
            chosen: true,
        }
    );
    assert_eq!(
        read_out,
        LoginReading {
            name: Some("Out".into()),
            listed: true,
            grouped: true,
            selected: false,
            signed_out: true,
            chosen: false,
        }
    );
    let read_through = async |ids: &[&str], expected: &LoginReading, step: &str| {
        for id in ids {
            assert_eq!(&reading(&store, id).await, expected, "{step}: {id}");
        }
    };
    read_through(
        &["acc-beta-client", "acc-zeta-client"],
        &read_work,
        "before",
    )
    .await;
    read_through(&["acc-out-client"], &read_out, "before").await;

    // The folders' own IDs hand them on.
    for own in ["acc-profile-a", "acc-out"] {
        assert!(
            store
                .forget_provider_credential_profile_reference(&provider_id, own)
                .await
                .unwrap()
        );
    }
    read_through(
        &["acc-beta-client", "acc-zeta-client"],
        &read_work,
        "hand-on",
    )
    .await;
    read_through(&["acc-out-client"], &read_out, "hand-on").await;
    // The policy changed under its readers: one that read it before must
    // read it again before it writes.
    assert!(
        dure_app::ProviderRecoveryStore::provider_recovery_policy(&store, &provider_id)
            .await
            .unwrap()
            .unwrap()
            .revision
            > policy.revision
    );

    // The folder-named IDs take the folders back.
    for login in [&work, &out] {
        let mut own = login.clone();
        own.profile.reference_id = login.profile_directory_name.as_str().into();
        store
            .register_provider_credential_profile(None, &own)
            .await
            .unwrap();
    }
    assert_eq!(
        canonical_ids(&store).await,
        ["acc-home", "claude-out", "claude-work"]
    );
    read_through(
        &["claude-work", "acc-beta-client", "acc-zeta-client"],
        &read_work,
        "reclaim",
    )
    .await;
    read_through(&["claude-out", "acc-out-client"], &read_out, "reclaim").await;
}
