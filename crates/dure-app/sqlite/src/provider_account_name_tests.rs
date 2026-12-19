use dure_app::{
    CURRENT_STORE_SCHEMA_VERSION, DomainStore, PROVIDER_CREDENTIAL_PROFILE_SCHEMA_VERSION_V1,
    ProviderCredentialProfileDirectoryNameV1, ProviderCredentialProfileRegistrationV1,
    ProviderCredentialProfileStore, ProviderCredentialProfileV1, ProviderIdV1,
};
use tempfile::TempDir;

use super::*;

fn provider(id: &str) -> ProviderIdV1 {
    ProviderIdV1::new(id).unwrap()
}

/// The login in `directory` of `provider_id`, registered under `reference_id`.
fn registration(
    provider_id: &str,
    reference_id: &str,
    directory: &str,
    inode: u64,
) -> ProviderCredentialProfileRegistrationV1 {
    ProviderCredentialProfileRegistrationV1 {
        profile: ProviderCredentialProfileV1 {
            schema_version: PROVIDER_CREDENTIAL_PROFILE_SCHEMA_VERSION_V1,
            provider_id: provider(provider_id),
            reference_id: reference_id.into(),
            credential_generation: format!("credential-v1-{directory}"),
        },
        profile_directory_name: ProviderCredentialProfileDirectoryNameV1::new(
            &provider(provider_id),
            directory,
        )
        .unwrap(),
        profile_device: 1,
        profile_inode: inode,
    }
}

fn name(text: &str) -> ProviderAccountNameInputV1 {
    ProviderAccountNameInputV1::new(text).unwrap()
}

fn named(directory: &str, text: &str) -> ProviderAccountNameV1 {
    ProviderAccountNameV1 {
        credential_generation: format!("credential-v1-{directory}"),
        name: text.into(),
    }
}

/// A store with Claude's `claude-work` (under `acc-work`, and under another
/// app's ID `acc-work-laptop`), Claude's `claude-home` and Codex's `codex-work`.
async fn store(root: &TempDir) -> SqliteDomainStore {
    let store = SqliteDomainStore::open(root.path().join("store.sqlite"))
        .await
        .unwrap();
    for registration in [
        registration("claude", "acc-work", "claude-work", 1),
        registration("claude", "acc-work-laptop", "claude-work", 1),
        registration("claude", "acc-home", "claude-home", 2),
        registration("codex", "acc-codex", "codex-work", 3),
    ] {
        let current = store
            .provider_credential_profile(
                &registration.profile.provider_id,
                &registration.profile.reference_id,
            )
            .await
            .unwrap();
        store
            .register_provider_credential_profile(
                current
                    .as_ref()
                    .map(|current| current.profile.credential_generation.as_str()),
                &registration,
            )
            .await
            .unwrap();
    }
    store
}

#[tokio::test]
async fn every_id_of_a_login_names_it_and_the_last_name_holds() {
    let root = TempDir::new().unwrap();
    let store = store(&root).await;
    let claude = provider("claude");
    assert!(
        store
            .provider_account_names(&claude)
            .await
            .unwrap()
            .is_empty()
    );

    assert_eq!(
        store
            .rename_provider_account(&claude, "acc-work", &name(" Work "))
            .await
            .unwrap(),
        ProviderAccountRenameV1::Renamed(named("claude-work", "Work"))
    );
    // Another app's ID of the login names the same login.
    assert_eq!(
        store
            .rename_provider_account(&claude, "acc-work-laptop", &name("Office"))
            .await
            .unwrap(),
        ProviderAccountRenameV1::Renamed(named("claude-work", "Office"))
    );
    assert_eq!(
        store.provider_account_names(&claude).await.unwrap(),
        [named("claude-work", "Office")]
    );
    // A login may change only the case of its own name.
    assert_eq!(
        store
            .rename_provider_account(&claude, "acc-work", &name("OFFICE"))
            .await
            .unwrap(),
        ProviderAccountRenameV1::Renamed(named("claude-work", "OFFICE"))
    );
}

#[tokio::test]
async fn two_logins_of_one_provider_never_share_a_name() {
    let root = TempDir::new().unwrap();
    let store = store(&root).await;
    let claude = provider("claude");
    store
        .rename_provider_account(&claude, "acc-work", &name("Work"))
        .await
        .unwrap();
    assert_eq!(
        store
            .rename_provider_account(&claude, "acc-home", &name("work"))
            .await
            .unwrap(),
        ProviderAccountRenameV1::Taken
    );
    // Another provider's login may.
    assert_eq!(
        store
            .rename_provider_account(&provider("codex"), "acc-codex", &name("Work"))
            .await
            .unwrap(),
        ProviderAccountRenameV1::Renamed(named("codex-work", "Work"))
    );
    assert_eq!(
        store.provider_account_names(&claude).await.unwrap(),
        [named("claude-work", "Work")]
    );
}

#[tokio::test]
async fn an_unregistered_id_names_nothing_and_a_removed_login_loses_its_name() {
    let root = TempDir::new().unwrap();
    let store = store(&root).await;
    let claude = provider("claude");
    for reference_id in ["acc-unknown", "acc-codex"] {
        assert_eq!(
            store
                .rename_provider_account(&claude, reference_id, &name("Work"))
                .await
                .unwrap(),
            ProviderAccountRenameV1::Unregistered
        );
    }
    store
        .rename_provider_account(&claude, "acc-work", &name("Work"))
        .await
        .unwrap();
    store
        .unregister_provider_credential_profile_directory(
            &claude,
            &ProviderCredentialProfileDirectoryNameV1::new(&claude, "claude-work").unwrap(),
        )
        .await
        .unwrap();
    assert!(
        store
            .provider_account_names(&claude)
            .await
            .unwrap()
            .is_empty()
    );
    // Its name is free for another login now.
    assert_eq!(
        store
            .rename_provider_account(&claude, "acc-home", &name("Work"))
            .await
            .unwrap(),
        ProviderAccountRenameV1::Renamed(named("claude-home", "Work"))
    );
}

/// A store from before names gains their table, and its registered logins
/// can be named.
#[tokio::test]
async fn schema_eighty_four_gains_account_names() {
    let root = TempDir::new().unwrap();
    let path = root.path().join("store.sqlite");
    let store = store(&root).await;
    let mut connection = store.pool.acquire().await.unwrap();
    for statement in [
        "DROP TABLE provider_credential_profile_names",
        "UPDATE store_metadata SET schema_version = 84, min_reader_version = 84, \
        min_writer_version = 84",
    ] {
        sqlx::query(statement)
            .execute(&mut *connection)
            .await
            .unwrap();
    }
    drop(connection);
    store.close().await;

    let migrated = SqliteDomainStore::open(&path).await.unwrap();
    assert_eq!(
        migrated.schema_info().schema_version,
        CURRENT_STORE_SCHEMA_VERSION
    );
    assert_eq!(
        migrated
            .rename_provider_account(&provider("claude"), "acc-work", &name("Work"))
            .await
            .unwrap(),
        ProviderAccountRenameV1::Renamed(named("claude-work", "Work"))
    );
}
