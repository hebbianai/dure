//! Giving the files this computer saved for a session to the session's
//! program, where that program reads them (`hmux_client::session_files`):
//! the same paths while it runs here, a copy of its own on the other machine
//! once its terminal runs SSH there.
//!
//! One route for every file a phone hands a session: the pictures of a
//! prompt (`prompt_images`, through `conversation`) and a picture pasted into
//! its terminal (`session_file`). Each is fenced to the provider process the
//! phone was looking at.

use crate::permission::PhonePermission;
use dure_hub_conversation::paste::NotRouted;
use hmux_client::LocalSessionCatalog;

/// Only advertise file delivery where Hmux can also copy across SSH.
/// On Windows Hmux checks the local session but refuses an SSH terminal.
pub(crate) const OFFERS_ROUTED_FILES: bool = cfg!(unix);

/// The paths `paths` are read by in the session's program, for the provider
/// process `terminal_epoch` names, or why the route did not take them, in the
/// shared classes (`dure_hub_conversation::paste::NotRouted`).
pub(crate) fn route_files(
    catalog: &LocalSessionCatalog,
    workspace_id: &str,
    session_id: &str,
    terminal_epoch: &str,
    paths: Vec<String>,
    permission: &PhonePermission,
) -> Result<Vec<String>, NotRouted> {
    route(
        catalog,
        workspace_id,
        session_id,
        terminal_epoch,
        paths,
        permission,
    )
    .map_err(|error| NotRouted::from_route_error(&error))
}

/// A route's error for a phone that was removed meanwhile.
pub(crate) const NOT_PAIRED: &str = "session_file_phone_removed";

/// As [`route_files`], with the route's own error.
pub(crate) fn route(
    catalog: &LocalSessionCatalog,
    workspace_id: &str,
    session_id: &str,
    terminal_epoch: &str,
    paths: Vec<String>,
    permission: &PhonePermission,
) -> Result<Vec<String>, String> {
    permission.to_write().map_err(|_| NOT_PAIRED)?;
    hmux_client::session_files::route_files_while(
        catalog,
        &hmux_client::SessionSelector::new(session_id, Some(workspace_id.to_string())),
        terminal_epoch,
        paths,
        || permission.holds(),
    )
}
