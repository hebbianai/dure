//! The backend's own check of its Claude accounts' usage (#3202). A build
//! whose capability list says [`CAPABILITY`] checks the accounts registered
//! in its Dure home, and the person's own login, while it is the authority,
//! as the app checks its own, and the app beside it defers to it
//! (`src-tauri/src/account_usage_collector.rs`). The check runs
//! in the shared engine (`dure_provider_profile::usage_check`); this module
//! gives it the backend's home, catalog and authority.

mod claude_host;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use dure_app::ProviderIdV1;
use dure_provider_profile::usage_check::collector::{
    AccountUsageReader, MAX_PROFILES, ProviderAccounts, UsageAccount, UsageHome, credential_key,
};
use tokio::sync::watch;
use tokio::time::Instant;

use crate::ServiceState;
use crate::backend_log::{
    self,
    event::{FileStep, OwnFile, own_file_failed},
};
pub(crate) use claude_host::BackendHttp;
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

/// The backend's Dure home, where the app beside it reads the readings, and
/// the person's home it was started with (`ServeOptions::person_home`).
struct BackendHome {
    root: PathBuf,
    person: Option<PathBuf>,
}

impl UsageHome for BackendHome {
    fn root(&self) -> Result<PathBuf, String> {
        Ok(self.root.clone())
    }

    fn person_home(&self) -> Option<PathBuf> {
        self.person.clone()
    }

    fn keep_private(&self, root: &Path) -> std::io::Result<()> {
        dure_session_runtime::application_home::ensure_application_home(root)?;
        Ok(())
    }
}

/// The accounts a round reads: those registered here, the one list of a
/// backend's accounts, and the person's own login in `home`. Without a
/// `home` that login is still listed, with no folder, as it always is: a
/// check with no person's home reads none of them. A folder is
/// read once, under the first ID registered for it, however many there
/// are: whoever reads a reading finds it by the folder it names (#2859).
/// An account whose folder is gone is kept under its own ID. At most
/// [`MAX_PROFILES`] in all, as the app's catalog.
fn catalog_of<R: AccountUsageReader>(
    registered: Vec<(String, Option<PathBuf>)>,
    home: Option<&Path>,
) -> Catalog {
    let mut by_folder: BTreeMap<PathBuf, UsageAccount> = BTreeMap::new();
    let mut gone = Vec::new();
    for (credential_id, directory) in registered {
        let account = UsageAccount {
            credential_id: Some(credential_id),
            directory: directory.clone(),
        };
        match directory {
            Some(folder) => {
                let kept = by_folder.entry(folder).or_insert_with(|| account.clone());
                if account.credential_id < kept.credential_id {
                    *kept = account;
                }
            }
            None => gone.push(account),
        }
    }
    let room = MAX_PROFILES - usize::from(R::READS_DEFAULT_LOGIN);
    let mut catalog: Catalog = by_folder
        .into_values()
        .chain(gone)
        .take(room)
        .map(|account| (credential_key(account.credential_id.as_deref()), account))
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

/// The registry's Claude accounts and the login in `person_home`, or `None`
/// when the registry can't be read: a catalog read as empty would drop every
/// reading.
async fn claude_catalog(state: Arc<ServiceState>, person_home: Option<&Path>) -> Option<Catalog> {
    let provider = ProviderIdV1::new("claude").ok()?;
    let registered = state
        .credential_profiles
        .registered_folders(&provider)
        .await
        .ok()?;
    Some(catalog_of::<ClaudeUsage>(registered, person_home))
}

/// Checks the Claude accounts, the login in `person_home` among them, while
/// this backend is the authority, until `closing` says to stop. With no
/// `person_home` each account reads as the home unavailable. Not among the
/// tasks that are cut off: it is told to close and ends once a login renewal
/// under way has, so a renewal it began is never cut.
pub(crate) async fn check_when_active(
    state: Arc<ServiceState>,
    person_home: Option<PathBuf>,
    closing: watch::Receiver<bool>,
) {
    if !checks() {
        return;
    }
    let accounts = ProviderAccounts::<ClaudeUsage>::new(Arc::new(BackendHome {
        root: state.home.clone(),
        person: person_home.clone(),
    }));
    follow(
        &accounts,
        || claude_catalog(Arc::clone(&state), person_home.as_deref()),
        || state.is_mutation_authority(),
        closing,
        PACES,
    )
    .await;
}

/// Runs `accounts`' schedule, checking while `current` says this backend is
/// the authority, from the catalog read as it starts and then each
/// `paces.catalog` while it checks. One look that says it is not changes
/// nothing: it lets go on the second, as the phone hub does. Once `closing`
/// says so it stops checking, and returns once a renewal under way has
/// ended; a read under way is dropped.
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
            let due = synced_at.is_none_or(|at| at.elapsed() >= paces.catalog);
            if starting || (is_current && due) {
                if let Some(catalog) = catalog().await {
                    let (changed, persisted) = accounts.sync(catalog);
                    if persisted.is_err() {
                        backend_log::record(own_file_failed(
                            OwnFile::AccountUsage,
                            FileStep::Write,
                            None,
                        ));
                    }
                    // A host about to start checking goes on from this catalog
                    // and the file's readings: a wake would only cut short
                    // what they hold for.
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
        () = accounts.renewal_ended() => {}
    }
}

#[cfg(test)]
#[path = "account_usage/tests.rs"]
mod tests;
