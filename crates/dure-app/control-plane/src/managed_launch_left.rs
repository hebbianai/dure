//! What a managed launch left behind when nothing recorded its outcome
//! (#3532). A failed launch leaves its record unfinished until Hmux proves
//! that nothing of it runs, so an unfinished one is settled first.

use std::path::Path;

use hmux_client::recovery_journal::managed_create_ledger::{
    ManagedCreateSuccessorChainResolution as Chain, resolve_successor_chain,
};
use hmux_client::{ManagedCreateReconcileRequest, ManagedSessionCreator};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum LaunchLeft {
    Nothing,
    Session,
    /// Nothing proves either yet.
    Unknown,
}

/// Reads `launch` and every successor its retries started. It starts and
/// stops nothing, and a later retry of the launch goes on as before.
pub(crate) async fn left_by(
    runtime: &Path,
    discovery_root: &Path,
    launch: ManagedCreateReconcileRequest,
) -> LaunchLeft {
    let creator = ManagedSessionCreator::new(runtime).with_discovery_root(discovery_root);
    let discovery_root = discovery_root.to_owned();
    tokio::task::spawn_blocking(move || {
        read(&discovery_root, &launch, |unfinished| {
            // What it settled, if anything, is read again from the record.
            let _ = creator.reconcile_identity(unfinished);
        })
    })
    .await
    .unwrap_or(LaunchLeft::Unknown)
}

fn read(
    discovery_root: &Path,
    launch: &ManagedCreateReconcileRequest,
    mut settle: impl FnMut(ManagedCreateReconcileRequest),
) -> LaunchLeft {
    let mut settled = None;
    loop {
        let unfinished = match resolve_successor_chain(discovery_root, launch) {
            // An unborn successor has no record, so nothing of it started.
            Ok(
                Chain::NotFound
                | Chain::TerminalWithoutSuccessor { .. }
                | Chain::UnbornSuccessor { .. },
            ) => return LaunchLeft::Nothing,
            Ok(Chain::Completed { .. } | Chain::Retiring { .. }) => return LaunchLeft::Session,
            Ok(Chain::Pending { chain }) => chain.effective().clone(),
            Err(_) => return LaunchLeft::Unknown,
        };
        if settled.as_ref() == Some(&unfinished) {
            return LaunchLeft::Unknown;
        }
        settle(unfinished.clone());
        settled = Some(unfinished);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hmux_client::recovery_journal::managed_create_ledger::{
        ManagedCreateLedgerState, ManagedCreateReconcileLedgerState, reconcile_identity, reserve,
    };

    #[test]
    fn a_launch_that_failed_before_it_was_ready_left_nothing_once_hmux_settles_it() {
        let root = crate::fixture_files::private_root();
        let root = dunce::canonicalize(root.path()).unwrap();
        let launch = ManagedCreateReconcileRequest::new("key", "session", "workspace").unwrap();
        assert_eq!(read(&root, &launch, |_| ()), LaunchLeft::Nothing);

        // Hmux puts a launch whose Host exited early back to this state.
        let ManagedCreateLedgerState::Prepared(reservation) =
            reserve(&root, "workspace", "session", "key", &"a".repeat(64)).unwrap()
        else {
            panic!("the launch must begin prepared")
        };
        drop(reservation);
        assert_eq!(read(&root, &launch, |_| ()), LaunchLeft::Unknown);

        let mut asked = 0;
        let left = read(&root, &launch, |unfinished| {
            asked += 1;
            let ManagedCreateReconcileLedgerState::PreSpawnAbsenceUnverified(mut reservation) =
                reconcile_identity(&root, &unfinished).unwrap()
            else {
                panic!("the launch is unfinished")
            };
            reservation.checkpoint_pre_spawn_absence().unwrap();
            reservation.abandon_before_completion().unwrap();
        });
        assert_eq!((left, asked), (LaunchLeft::Nothing, 1));
    }
}
