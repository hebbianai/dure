//! An owner's removal of a member and a person's own leave, as the app's
//! full windows ask for them (contract D0 4.3): typed commands behind
//! `caller()`. Who may is judged on the log this app read just before, and
//! every change goes through the person's prompt.

use dure_team::id::PrincipalId;
use tauri::{AppHandle, Runtime, Webview};

use super::super::pending::fresh_client_id;
use super::{
    blocking, caller, now_ms, organization_id, standing, Failed, TeamError, TeamReplied,
    NOT_ALLOWED,
};

/// Removes `principal` from `organization`, as an owner, once the person
/// confirmed it at the system's prompt.
#[tauri::command]
pub(super) async fn remove_member<R: Runtime>(
    app: AppHandle<R>,
    webview: Webview<R>,
    organization: String,
    principal: String,
) -> Result<TeamReplied, TeamError> {
    caller(&webview)?;
    let organization = organization_id(&organization)?;
    let principal = PrincipalId::new(principal).map_err(|_| TeamError::code(NOT_ALLOWED))?;
    blocking(app, move |state| {
        let _flight = state.take_off(&organization)?;
        let device = state.device()?;
        let kept = device.kept(organization.as_str())?;
        let client_id = fresh_client_id().map_err(|error| TeamError::from(Failed::from(error)))?;
        let replied = device
            .client
            .remove_member(&kept, principal, now_ms(), &client_id)
            .map_err(|failed| standing(&device, &kept, failed))?;
        Ok(TeamReplied {
            reply: replied.document,
            key_use: replied.key_use.into(),
        })
    })
    .await
}

/// Leaves `organization`, once the person confirmed it at the system's
/// prompt. The organization is then gone for this device.
#[tauri::command]
pub(super) async fn leave<R: Runtime>(
    app: AppHandle<R>,
    webview: Webview<R>,
    organization: String,
) -> Result<(), TeamError> {
    caller(&webview)?;
    let organization = organization_id(&organization)?;
    blocking(app, move |state| {
        let _flight = state.take_off(&organization)?;
        let device = state.device()?;
        let kept = device.kept(organization.as_str())?;
        let client_id = fresh_client_id().map_err(|error| TeamError::from(Failed::from(error)))?;
        device
            .client
            .leave(&kept, now_ms(), &client_id)
            .map_err(|failed| standing(&device, &kept, failed))?;
        state.left_here(organization.as_str());
        Ok(())
    })
    .await
}
