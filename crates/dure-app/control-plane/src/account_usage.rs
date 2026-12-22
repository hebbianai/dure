//! The backend's own check of its Claude accounts' usage (#3202). A build
//! whose capability list says [`CAPABILITY`] (the Linux build, through the
//! manifest's `platformCapabilities`) checks the accounts of its Dure home
//! while it is the authority, as the app does on macOS, and the app beside it
//! defers to it (`src-tauri/src/account_usage_collector.rs`). The check runs
//! in the shared engine (`dure_provider_profile::usage_check`); this module
//! gives it the backend's home, catalog and authority.

mod claude_host;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use dure_app::ProviderIdV1;
use dure_provider_profile::usage_check::collector::{
    AccountUsageReader, ProviderAccounts, UsageAccount, UsageHome, credential_key,
};
use tokio::sync::watch;
use tokio::time::Instant;

use crate::ServiceState;
use claude_host::ClaudeUsage;

/// What a backend that checks its Claude accounts says.
pub(crate) const CAPABILITY: &str = "account_usage.collect.claude.v1";

/// How often the backend looks again whether it is the authority, as the
/// phone hub does, and reads its registry again: nothing tells it of a
/// change.
const PACES: Paces = Paces {
    authority: Duration::from_secs(2),
    catalog: Duration::from_secs(30),
};

#[derive(Clone, Copy)]
struct Paces {
    authority: Duration,
    catalog: Duration,
}

type Catalog = BTreeMap<String, UsageAccount>;

/// Whether this build checks its Claude accounts: exactly when its own
/// capability list says so.
pub(crate) fn checks() -> bool {
    crate::control_plane_capabilities()
        .iter()
        .any(|capability| capability == CAPABILITY)
}

/// The backend's Dure home, where the app beside it reads the readings.
struct BackendHome(PathBuf);

impl UsageHome for BackendHome {
    fn root(&self) -> Result<PathBuf, String> {
        Ok(self.0.clone())
    }

    fn keep_private(&self, root: &Path) -> std::io::Result<()> {
        dure_session_runtime::application_home::ensure_application_home(root)?;
        Ok(())
    }
}

/// The accounts a round reads: every account registered here, keyed by its
/// ID as the app keys it, with its folder (`None` for one that is gone), and
/// the person's own login in `home`.
fn catalog_of<R: AccountUsageReader>(
    registered: Vec<(String, Option<PathBuf>)>,
    home: Option<&Path>,
) -> Catalog {
    let mut catalog: Catalog = registered
        .into_iter()
        .map(|(credential_id, directory)| {
            (
                credential_key(Some(&credential_id)),
                UsageAccount {
                    credential_id: Some(credential_id),
                    directory,
                },
            )
        })
        .collect();
    if R::READS_DEFAULT_LOGIN {
        catalog.insert(
            credential_key(None),
            UsageAccount {
                credential_id: None,
                directory: home.map(R::default_directory),
            },
        );
    }
    catalog
}

/// The registry's Claude accounts, or `None` when it can't be read: a
/// catalog read as empty would drop every reading.
async fn claude_catalog(state: &ServiceState) -> Option<Catalog> {
    let provider = ProviderIdV1::new("claude").ok()?;
    let registered = state
        .credential_profiles
        .registered_folders(&provider)
        .await
        .ok()?;
    let home = std::env::var_os("HOME").map(PathBuf::from);
    Some(catalog_of::<ClaudeUsage>(registered, home.as_deref()))
}

/// Checks the Claude accounts while this backend is the authority, until
/// `closing` says to stop. Not among the tasks that are cut off: it is told to
/// close and ends after the round under way, so a login renewal it began is
/// never cut.
pub(crate) async fn check_when_active(state: Arc<ServiceState>, closing: watch::Receiver<bool>) {
    if !checks() {
        return;
    }
    let accounts = ProviderAccounts::<ClaudeUsage>::new(Arc::new(BackendHome(state.home.clone())));
    follow(
        &accounts,
        || {
            let state = Arc::clone(&state);
            async move { claude_catalog(&state).await }
        },
        || state.is_mutation_authority(),
        closing,
        PACES,
    )
    .await;
}

/// Runs `accounts`' schedule, checking while `current` says this backend is
/// the authority and syncing the catalog first and then each
/// `paces.catalog`. One look that says it is not changes nothing: it lets go
/// on the second, as the phone hub does. Once `closing` says so it stops
/// checking and returns after the round under way.
async fn follow<R: AccountUsageReader, Read: Future<Output = Option<Catalog>>>(
    accounts: &ProviderAccounts<R>,
    catalog: impl Fn() -> Read,
    current: impl Fn() -> bool,
    mut closing: watch::Receiver<bool>,
    paces: Paces,
) {
    // A schedule starts out checking; this one checks once it is the
    // authority, from a catalog it has read.
    accounts.check_here(false);
    let providers = [accounts.signals()];
    let run = accounts.run(&providers);
    tokio::pin!(run);
    let watching = async {
        let mut was_current = false;
        let mut synced_at: Option<Instant> = None;
        while !*closing.borrow_and_update() {
            let is_current = current();
            let starting = is_current && !accounts.checks_here();
            if starting || synced_at.is_none_or(|at| at.elapsed() >= paces.catalog) {
                if let Some(catalog) = catalog().await {
                    let (changed, persisted) = accounts.sync(catalog);
                    if let Err(error) = persisted {
                        eprintln!("[account-usage] Could not keep the readings: {error}");
                    }
                    // A host that starts checking checks at once: a wake now
                    // would run a second round right after that one.
                    if changed && accounts.checks_here() {
                        accounts.wake();
                    }
                }
                synced_at = Some(Instant::now());
            }
            if is_current {
                accounts.check_here(true);
            } else if !was_current {
                accounts.check_here(false);
            }
            was_current = is_current;
            tokio::select! {
                () = tokio::time::sleep(paces.authority) => {}
                _ = closing.changed() => {}
            }
        }
    };
    tokio::select! {
        () = &mut run => {}
        () = watching => {}
    }
    accounts.check_here(false);
    tokio::select! {
        () = &mut run => {}
        () = accounts.settled() => {}
    }
}

#[cfg(test)]
#[path = "account_usage/tests.rs"]
mod tests;
