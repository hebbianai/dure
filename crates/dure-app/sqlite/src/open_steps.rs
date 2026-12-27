//! The steps of opening the store, as [`crate::SqliteDomainStore::open_observed`]
//! tells whoever measures them. This crate only names them: it keeps no time.

use dure_app::DomainStoreErrorV1;
use sqlx::SqlitePool;

use crate::{agent_spawn, operations, plugin_apply, plugin_native_target_binding};

/// A step that begins. It ends where the next one begins, and the last where
/// the open returns.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum OpenStep {
    /// Reading an existing store's schema, before anything may write to it.
    Inspect,
    /// Creating the store, or bringing it from the schema version that was
    /// found to the one of this build, with the copy that some upgrades take
    /// first. A store at that version already only has it checked. `from` is
    /// `None` for a store that is new.
    Migrate {
        from: Option<u32>,
        to: u32,
    },
    /// Opening the connections the store then runs on, and removing upgrade
    /// copies that are no longer needed.
    Connect,
    /// Checking and folding each journal again.
    RebuildOperations,
    RebuildAgentStarts,
    RebuildPluginChanges,
    RebuildPluginTargets,
    RebuildPluginOwnership,
}

/// Is told each [`OpenStep`] as it begins.
pub type OnOpenStep<'a> = &'a (dyn Fn(OpenStep) + Send + Sync);

/// Checks each journal and folds it into its receipts again, one after the
/// other. The first damaged one refuses the store.
pub(crate) async fn rebuild(
    pool: &SqlitePool,
    on_step: OnOpenStep<'_>,
) -> Result<(), DomainStoreErrorV1> {
    on_step(OpenStep::RebuildOperations);
    operations::rebuild_receipts(pool).await?;
    on_step(OpenStep::RebuildAgentStarts);
    agent_spawn::rebuild_receipts(pool).await?;
    on_step(OpenStep::RebuildPluginChanges);
    plugin_apply::rebuild_receipts(pool).await?;
    on_step(OpenStep::RebuildPluginTargets);
    plugin_native_target_binding::rebuild_bindings(pool).await?;
    on_step(OpenStep::RebuildPluginOwnership);
    plugin_apply::rebuild_ownership(pool).await?;
    Ok(())
}

#[cfg(test)]
mod tests;
