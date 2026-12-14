//! An owner's removal of a member, a person's own leave, and signing again
//! their own changes a host that went back lost, as the app's full windows
//! ask for them (contract D0 4.3, 4.1 rule 4): typed commands behind
//! `caller()`. Who may is judged on the log this app read just before, and
//! every change goes through the person's prompt.

use dure_team::id::PrincipalId;
use serde::Serialize;
use tauri::{AppHandle, Runtime, Webview};

use super::super::sign_again::{SignedAgain, Stopped, Unsigned};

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

/// What signing again came to, as a window is told.
#[derive(Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct TeamSignedAgain {
    /// How many changes went to the host.
    signed: usize,
    /// The host's log moved again while it was given them: the next reading
    /// says what is left.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    moved: bool,
    /// Nothing could be signed when it was worked out: why.
    #[serde(skip_serializing_if = "Option::is_none")]
    unsigned: Option<TeamUnsigned>,
    /// It stopped partway, after `signed`: why (the lead's review of #1904).
    #[serde(skip_serializing_if = "Option::is_none")]
    stopped: Option<TeamError>,
}

#[derive(Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) enum TeamUnsigned {
    Unread,
    NotAnOwner,
    Nothing,
}

/// Signs again the person's own changes that `organization`'s host lost when
/// it went back to an older copy (PR 4 of #1402), as the restore notice's
/// sheet asks at the person's press: one system prompt for each batch, which
/// names every change it signs. Only a window reaches it, never the CLI's
/// control server nor anything that runs on its own.
#[tauri::command]
pub(super) async fn sign_again<R: Runtime>(
    app: AppHandle<R>,
    webview: Webview<R>,
    organization: String,
) -> Result<TeamSignedAgain, TeamError> {
    caller(&webview)?;
    let organization = organization_id(&organization)?;
    blocking(app, move |state| {
        let _flight = state.take_off(&organization)?;
        let device = state.device()?;
        let kept = device.kept(organization.as_str())?;
        let mut fresh = || fresh_client_id().map_err(Failed::from);
        let signed = match device.client.sign_again(&kept, &mut fresh) {
            Ok(signed) => signed,
            Err(Stopped { signed: 0, failed }) => return Err(standing(&device, &kept, failed)),
            // What went is said with why the rest did not.
            Err(Stopped { signed, failed }) => {
                return Ok(TeamSignedAgain {
                    signed,
                    moved: false,
                    unsigned: None,
                    stopped: Some(standing(&device, &kept, failed)),
                })
            }
        };
        Ok(match signed {
            SignedAgain::Done { signed } => TeamSignedAgain {
                signed,
                moved: false,
                unsigned: None,
                stopped: None,
            },
            SignedAgain::Moved { signed } => TeamSignedAgain {
                signed,
                moved: true,
                unsigned: None,
                stopped: None,
            },
            SignedAgain::Unsigned { signed, why } => TeamSignedAgain {
                signed,
                moved: false,
                unsigned: Some(match why {
                    Unsigned::Unread => TeamUnsigned::Unread,
                    Unsigned::NotAnOwner => TeamUnsigned::NotAnOwner,
                    Unsigned::Nothing => TeamUnsigned::Nothing,
                }),
                stopped: None,
            },
        })
    })
    .await
}
